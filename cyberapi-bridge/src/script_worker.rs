//! A5b: isolated subprocess sandbox for server-side JavaScript execution
//! (`cyberapi-bridge --script-worker [--script-worker-loop]`) with cleared
//! environment, `1,000 ms` `SIGKILL` wall-clock timeout, `64 MiB` `CapAllocator`
//! heap cap, persistent framed worker reuse, and bounded stdin/stdout IPC.

use cyberapi_core::script::{
    MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT, ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput,
    ScriptScope, clip_utf8,
};
use cyberapi_script::{ScriptFuture, ScriptRunner};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};
use tokio::sync::Semaphore;

/// CLI flag selecting the sandboxed worker entrypoint before Tokio initialization.
pub const WORKER_ARG: &str = "--script-worker";
/// CLI flag enabling persistent 4-byte big-endian framed loop mode inside `--script-worker`.
pub const WORKER_LOOP_ARG: &str = "--script-worker-loop";
/// Hard heap allocation limit enforced inside `--script-worker` (64 MiB).
pub const WORKER_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
/// Hard wall-clock timeout enforced around every worker call (1,000 ms).
pub const WORKER_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Maximum serialized JSON payload read/written over worker stdin/stdout (4 MiB).
pub const MAX_WORKER_IPC_BYTES: usize = 4 * 1024 * 1024;
/// Maximum runs served by one persistent child worker before clean recycling.
pub const WORKER_RECYCLE_RUNS: usize = 64;
/// Maximum stderr bytes retained from a failing worker process.
const MAX_WORKER_STDERR_BYTES: usize = 4 * 1024;

/// Counting wrapper over [`System`] allocator that enforces an armable heap cap
/// inside `--script-worker` child processes without slowing down normal bridge runs.
pub struct CapAllocator {
    allocated: AtomicUsize,
    limit: AtomicUsize,
}

impl CapAllocator {
    pub const fn new() -> Self {
        Self {
            allocated: AtomicUsize::new(0),
            limit: AtomicUsize::new(usize::MAX),
        }
    }

    /// Arms a hard cumulative allocation ceiling for the remainder of the process.
    pub fn arm(&self, max_bytes: usize) {
        self.limit.store(max_bytes, Ordering::SeqCst);
    }

    /// Returns bytes currently tracked as live by this allocator.
    pub fn allocated_bytes(&self) -> usize {
        self.allocated.load(Ordering::Relaxed)
    }

    fn try_reserve(&self, bytes: usize) -> bool {
        let limit = self.limit.load(Ordering::Relaxed);
        if limit == usize::MAX {
            self.allocated.fetch_add(bytes, Ordering::Relaxed);
            return true;
        }
        let mut current = self.allocated.load(Ordering::Relaxed);
        loop {
            let Some(next) = current.checked_add(bytes) else {
                return false;
            };
            if next > limit {
                return false;
            }
            match self
                .allocated
                .compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return true,
                Err(actual) => current = actual,
            }
        }
    }

    fn release(&self, bytes: usize) {
        let mut current = self.allocated.load(Ordering::Relaxed);
        loop {
            let next = current.saturating_sub(bytes);
            match self
                .allocated
                .compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => return,
                Err(actual) => current = actual,
            }
        }
    }
}

impl Default for CapAllocator {
    fn default() -> Self {
        Self::new()
    }
}

unsafe impl GlobalAlloc for CapAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let size = layout.size();
        if !self.try_reserve(size) {
            return std::ptr::null_mut();
        }
        // SAFETY: delegates directly to `System` with identical validated `layout`.
        let ptr = unsafe { System.alloc(layout) };
        if ptr.is_null() {
            self.release(size);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: caller upholds `ptr` / `layout` came from this `CapAllocator`.
        unsafe { System.dealloc(ptr, layout) };
        self.release(layout.size());
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let size = layout.size();
        if !self.try_reserve(size) {
            return std::ptr::null_mut();
        }
        // SAFETY: delegates directly to `System` with identical validated `layout`.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        if ptr.is_null() {
            self.release(size);
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let old_size = layout.size();
        if new_size > old_size {
            let extra = new_size - old_size;
            if !self.try_reserve(extra) {
                return std::ptr::null_mut();
            }
            // SAFETY: delegates to `System` after reserving the positive size delta.
            let next = unsafe { System.realloc(ptr, layout, new_size) };
            if next.is_null() {
                self.release(extra);
            }
            next
        } else {
            // SAFETY: delegates to `System` when shrinking or keeping allocation size.
            let next = unsafe { System.realloc(ptr, layout, new_size) };
            if !next.is_null() {
                self.release(old_size - new_size);
            }
            next
        }
    }
}

fn execute_worker_payload(raw: &[u8]) -> Result<Vec<u8>, (i32, String)> {
    let input: ScriptPhaseInput =
        serde_json::from_slice(raw).map_err(|err| (2, format!("invalid script worker input: {err}")))?;
    let output = cyberapi_script::run_phase_in_process(input);
    let encoded =
        serde_json::to_vec(&output).map_err(|err| (3, format!("failed encoding script worker output: {err}")))?;
    if encoded.len() > MAX_WORKER_IPC_BYTES {
        return Err((
            3,
            format!("script worker output exceeds {MAX_WORKER_IPC_BYTES} B limit"),
        ));
    }
    Ok(encoded)
}

fn read_frame_sync<R: std::io::Read>(reader: &mut R) -> Result<Option<Vec<u8>>, (i32, String)> {
    let mut len_buf = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match reader.read(&mut len_buf[read..]) {
            Ok(0) if read == 0 => return Ok(None),
            Ok(0) => return Err((2, "truncated script worker frame header".to_string())),
            Ok(n) => read += n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err((2, format!("failed reading worker frame header: {err}"))),
        }
    }
    let len = u32::from_be_bytes(len_buf) as usize;
    if len == 0 || len > MAX_WORKER_IPC_BYTES {
        return Err((
            2,
            format!("script worker frame size {len} outside 1..={MAX_WORKER_IPC_BYTES} B limit"),
        ));
    }
    let mut raw = vec![0u8; len];
    reader
        .read_exact(&mut raw)
        .map_err(|err| (2, format!("failed reading worker frame payload: {err}")))?;
    Ok(Some(raw))
}

fn write_frame_sync<W: std::io::Write>(writer: &mut W, payload: &[u8]) -> Result<(), (i32, String)> {
    let len = u32::try_from(payload.len())
        .map_err(|_| (3, format!("script worker frame exceeds u32 length: {}", payload.len())))?;
    writer
        .write_all(&len.to_be_bytes())
        .and_then(|()| writer.write_all(payload))
        .and_then(|()| writer.flush())
        .map_err(|err| (3, format!("failed writing worker frame: {err}")))
}

fn run_worker_once() -> i32 {
    let mut raw = Vec::new();
    let mut stdin = std::io::stdin().take((MAX_WORKER_IPC_BYTES + 1) as u64);
    if let Err(err) = stdin.read_to_end(&mut raw) {
        let _ = writeln!(std::io::stderr(), "failed reading worker stdin: {err}");
        return 2;
    }
    if raw.len() > MAX_WORKER_IPC_BYTES {
        let _ = writeln!(
            std::io::stderr(),
            "script worker stdin exceeds {MAX_WORKER_IPC_BYTES} B limit"
        );
        return 2;
    }
    let encoded = match execute_worker_payload(&raw) {
        Ok(encoded) => encoded,
        Err((code, msg)) => {
            let _ = writeln!(std::io::stderr(), "{msg}");
            return code;
        }
    };
    drop(raw);
    let mut stdout = std::io::stdout();
    if let Err(err) = stdout.write_all(&encoded).and_then(|()| stdout.flush()) {
        let _ = writeln!(std::io::stderr(), "failed writing worker stdout: {err}");
        return 3;
    }
    0
}

fn run_worker_loop() -> i32 {
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    loop {
        let raw = match read_frame_sync(&mut stdin) {
            Ok(Some(raw)) => raw,
            Ok(None) => return 0,
            Err((code, msg)) => {
                let _ = writeln!(std::io::stderr(), "{msg}");
                return code;
            }
        };
        let encoded = execute_worker_payload(&raw);
        drop(raw);
        let encoded = match encoded {
            Ok(encoded) => encoded,
            Err((code, msg)) => {
                let _ = writeln!(std::io::stderr(), "{msg}");
                return code;
            }
        };
        if let Err((code, msg)) = write_frame_sync(&mut stdout, &encoded) {
            let _ = writeln!(std::io::stderr(), "{msg}");
            return code;
        }
    }
}

/// Entry point executed when `cyberapi-bridge` is launched with `--script-worker`.
pub fn run_worker_main(allocator: &CapAllocator) -> i32 {
    allocator.arm(WORKER_MEMORY_LIMIT_BYTES);
    if std::env::args_os().skip(1).any(|arg| arg == WORKER_LOOP_ARG) {
        run_worker_loop()
    } else {
        run_worker_once()
    }
}

#[derive(Debug)]
struct PooledWorker {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    stderr: ChildStderr,
    runs: usize,
}

/// Executes each non-empty script phase inside a bounded pool of warm
/// `--script-worker --script-worker-loop` OS processes under cleared env vars,
/// `1,000 ms` `SIGKILL` timeout, `64 MiB` `CapAllocator` heap cap, and
/// `64`-run worker recycling.
#[derive(Clone, Debug)]
pub struct SubprocessScriptRunner {
    worker_exe: PathBuf,
    capacity: usize,
    slots: Arc<Semaphore>,
    pool: Arc<Mutex<Vec<PooledWorker>>>,
    spawns: Arc<AtomicUsize>,
    recycles: Arc<AtomicUsize>,
}

#[cfg(all(target_os = "macos", debug_assertions))]
// Pre-exec once with a trivial `--script-worker` round-trip when `worker_exe`
// differs from the test binary so macOS `amfid` caches the freshly copied Mach-O
// vnode and Boa sandbox code pages are resident before timed runs start.
fn warm_macos_debug_binary(worker_exe: &std::path::Path) {
    static WARMED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if std::env::current_exe().ok().as_deref() == Some(worker_exe) {
        return;
    }
    WARMED.get_or_init(|| {
        let warmup = ScriptPhaseInput {
            layers: vec![cyberapi_core::script::ScriptLayer {
                scope: ScriptScope::Project,
                source: "1;".into(),
            }],
            ..Default::default()
        };
        let Ok(payload) = serde_json::to_vec(&warmup) else {
            return;
        };
        let Ok(mut child) = std::process::Command::new(worker_exe)
            .arg(WORKER_ARG)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        else {
            return;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(&payload);
        }
        let _ = child.wait_with_output();
    });
}

#[cfg(not(all(target_os = "macos", debug_assertions)))]
fn warm_macos_debug_binary(_worker_exe: &std::path::Path) {}

impl SubprocessScriptRunner {
    pub fn new(max_sends: usize) -> Self {
        Self::with_worker_exe(locate_worker_exe(), max_sends)
    }

    pub fn with_worker_exe(worker_exe: PathBuf, max_sends: usize) -> Self {
        warm_macos_debug_binary(&worker_exe);
        let capacity = max_sends.clamp(1, 8);
        Self {
            worker_exe,
            capacity,
            slots: Arc::new(Semaphore::new(capacity)),
            pool: Arc::new(Mutex::new(Vec::with_capacity(capacity))),
            spawns: Arc::new(AtomicUsize::new(0)),
            recycles: Arc::new(AtomicUsize::new(0)),
        }
    }

    #[cfg(test)]
    fn pool_stats(&self) -> (usize, usize, usize) {
        let idle = self.pool.lock().unwrap_or_else(|e| e.into_inner()).len();
        (
            idle,
            self.spawns.load(Ordering::Relaxed),
            self.recycles.load(Ordering::Relaxed),
        )
    }
}

/// Locates the `cyberapi-bridge` binary both in production and under `cargo test`.
pub fn locate_worker_exe() -> PathBuf {
    let bin_name = format!("cyberapi-bridge{}", std::env::consts::EXE_SUFFIX);
    if let Ok(exe) = std::env::current_exe() {
        let is_bridge = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|stem| stem.starts_with("cyberapi-bridge"));
        if is_bridge {
            return exe;
        }
        for ancestor in exe.ancestors().skip(1) {
            let candidate = ancestor.join(&bin_name);
            if candidate.is_file() {
                return candidate;
            }
            // Also check `deps/..` parent in case target dir uses classic Cargo layout.
            if ancestor.file_name().is_some_and(|n| n == "deps" || n == "build")
                && let Some(profile_dir) = ancestor.parent()
            {
                let candidate = profile_dir.join(&bin_name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        return exe;
    }
    PathBuf::from(bin_name)
}

fn passthrough_output(input: &ScriptPhaseInput, error: Option<ScriptError>) -> ScriptPhaseOutput {
    ScriptPhaseOutput {
        request: input.request.clone(),
        runtime: input.variables.runtime.clone(),
        mutations: Vec::new(),
        logs: Vec::new(),
        tests: Vec::new(),
        template_results: Vec::new(),
        error,
    }
}

fn first_scope(input: &ScriptPhaseInput) -> ScriptScope {
    input
        .layers
        .iter()
        .find(|layer| !layer.source.trim().is_empty())
        .or_else(|| input.shared_layers.last())
        .map_or(ScriptScope::Project, |layer| layer.scope.clone())
}

fn worker_error(scope: ScriptScope, kind: ScriptErrorKind, message: impl Into<String>) -> ScriptError {
    ScriptError {
        kind,
        scope,
        message: message.into(),
        line: None,
        column: None,
        stack: None,
    }
}

async fn read_bounded<R: AsyncRead + Unpin>(reader: Option<R>, max_bytes: usize) -> Result<Vec<u8>, std::io::Error> {
    let Some(reader) = reader else {
        return Ok(Vec::new());
    };
    let mut buf = Vec::new();
    let mut limited = reader.take((max_bytes + 1) as u64);
    limited.read_to_end(&mut buf).await?;
    Ok(buf)
}

fn classify_crash(status: ExitStatus, stderr: &str, scope: ScriptScope) -> ScriptError {
    let lower = stderr.to_ascii_lowercase();
    let is_oom = lower.contains("memory allocation") || lower.contains("out of memory") || killed_by_signal(&status);
    if is_oom {
        worker_error(
            scope,
            ScriptErrorKind::MemoryLimit,
            "script exceeded 64 MiB isolated worker memory limit",
        )
    } else {
        let code = status.code().map_or_else(|| "signal".to_string(), |c| c.to_string());
        let detail = stderr.trim();
        let msg = if detail.is_empty() {
            format!("script worker exited with status {code}")
        } else {
            clip_utf8(&format!("script worker failed ({code}): {detail}"), 512)
        };
        worker_error(scope, ScriptErrorKind::RuntimeLimit, msg)
    }
}

#[cfg(unix)]
fn killed_by_signal(status: &ExitStatus) -> bool {
    use std::os::unix::process::ExitStatusExt as _;
    status.signal().is_some()
}

#[cfg(not(unix))]
fn killed_by_signal(status: &ExitStatus) -> bool {
    status.code().is_none()
}

fn build_worker_command(worker_exe: &Path, loop_mode: bool) -> Command {
    let mut cmd = Command::new(worker_exe);
    cmd.arg(WORKER_ARG);
    if loop_mode {
        cmd.arg(WORKER_LOOP_ARG);
    }
    cmd.env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

enum FrameOutcome {
    Ok(Vec<u8>),
    Io(std::io::Error),
    Oversized(usize),
}

async fn exchange_frame(worker: &mut PooledWorker, payload: &[u8]) -> FrameOutcome {
    let Ok(len) = u32::try_from(payload.len()) else {
        return FrameOutcome::Oversized(payload.len());
    };
    if let Err(err) = worker.stdin.write_all(&len.to_be_bytes()).await {
        return FrameOutcome::Io(err);
    }
    if let Err(err) = worker.stdin.write_all(payload).await {
        return FrameOutcome::Io(err);
    }
    if let Err(err) = worker.stdin.flush().await {
        return FrameOutcome::Io(err);
    }
    let mut hdr = [0u8; 4];
    if let Err(err) = worker.stdout.read_exact(&mut hdr).await {
        return FrameOutcome::Io(err);
    }
    let resp_len = u32::from_be_bytes(hdr) as usize;
    if resp_len == 0 || resp_len > MAX_WORKER_IPC_BYTES {
        return FrameOutcome::Oversized(resp_len);
    }
    let mut out = vec![0u8; resp_len];
    if let Err(err) = worker.stdout.read_exact(&mut out).await {
        return FrameOutcome::Io(err);
    }
    FrameOutcome::Ok(out)
}

async fn kill_and_reap(mut worker: PooledWorker) {
    drop(worker.stdin);
    let _ = worker.child.kill().await;
    let _ = worker.child.wait().await;
}

async fn retire_worker(mut worker: PooledWorker) {
    drop(worker.stdin);
    if tokio::time::timeout(Duration::from_millis(50), worker.child.wait())
        .await
        .is_err()
    {
        let _ = worker.child.kill().await;
        let _ = worker.child.wait().await;
    }
}

async fn evict_and_classify_crash(mut worker: PooledWorker, io_err: std::io::Error, scope: ScriptScope) -> ScriptError {
    drop(worker.stdin);
    let stderr_fut = read_bounded(Some(worker.stderr), MAX_WORKER_STDERR_BYTES);
    let wait_res = tokio::time::timeout(Duration::from_millis(100), worker.child.wait()).await;
    let status = match wait_res {
        Ok(res) => res,
        Err(_) => {
            let _ = worker.child.kill().await;
            worker.child.wait().await
        }
    };
    let stderr_bytes = stderr_fut.await.unwrap_or_default();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);
    match status {
        Ok(status) if !status.success() => classify_crash(status, &stderr_text, scope),
        _ => worker_error(
            scope,
            ScriptErrorKind::RuntimeLimit,
            format!("script worker I/O failed: {io_err}"),
        ),
    }
}

fn pop_live_worker(pool: &Mutex<Vec<PooledWorker>>) -> Option<PooledWorker> {
    let mut guard = pool.lock().unwrap_or_else(|e| e.into_inner());
    while let Some(mut worker) = guard.pop() {
        if matches!(worker.child.try_wait(), Ok(None)) {
            return Some(worker);
        }
        let _ = worker.child.try_wait();
    }
    None
}

fn spawn_loop_worker(runner: &SubprocessScriptRunner) -> Result<PooledWorker, std::io::Error> {
    let mut child = build_worker_command(&runner.worker_exe, true).spawn()?;
    let Some(stdin) = child.stdin.take() else {
        return Err(std::io::Error::other("script worker stdin unavailable"));
    };
    let Some(stdout) = child.stdout.take() else {
        return Err(std::io::Error::other("script worker stdout unavailable"));
    };
    let Some(stderr) = child.stderr.take() else {
        return Err(std::io::Error::other("script worker stderr unavailable"));
    };
    runner.spawns.fetch_add(1, Ordering::Relaxed);
    Ok(PooledWorker {
        child,
        stdin,
        stdout,
        stderr,
        runs: 0,
    })
}

fn return_or_retire(
    runner: &SubprocessScriptRunner,
    worker: PooledWorker,
    output: &ScriptPhaseOutput,
) -> Option<PooledWorker> {
    let limit_tainted = output.error.as_ref().is_some_and(|err| {
        matches!(
            err.kind,
            ScriptErrorKind::MemoryLimit | ScriptErrorKind::Timeout | ScriptErrorKind::RuntimeLimit
        )
    });
    if worker.runs >= WORKER_RECYCLE_RUNS || limit_tainted {
        runner.recycles.fetch_add(1, Ordering::Relaxed);
        return Some(worker);
    }
    let mut guard = runner.pool.lock().unwrap_or_else(|e| e.into_inner());
    if guard.len() < runner.capacity {
        guard.push(worker);
        None
    } else {
        Some(worker)
    }
}

async fn run_subprocess(runner: &SubprocessScriptRunner, input: ScriptPhaseInput) -> ScriptPhaseOutput {
    let scope = first_scope(&input);
    let mut bounded = input;
    if let Some(resp) = bounded.response.as_mut()
        && resp.body.len() > MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT
    {
        resp.body.clear();
        resp.body.shrink_to_fit();
        resp.body_omitted_for_script = true;
    }

    let payload = match serde_json::to_vec(&bounded) {
        Ok(bytes) if bytes.len() <= MAX_WORKER_IPC_BYTES => bytes,
        Ok(bytes) => {
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::TooLarge,
                    format!(
                        "script worker input ({} B) exceeds {MAX_WORKER_IPC_BYTES} B limit",
                        bytes.len()
                    ),
                )),
            );
        }
        Err(err) => {
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::RuntimeLimit,
                    format!("failed to encode script input: {err}"),
                )),
            );
        }
    };

    let Ok(_permit) = runner.slots.clone().acquire_owned().await else {
        return passthrough_output(
            &bounded,
            Some(worker_error(
                scope,
                ScriptErrorKind::RuntimeLimit,
                "script worker semaphore closed",
            )),
        );
    };

    let mut worker = match pop_live_worker(&runner.pool) {
        Some(worker) => worker,
        None => match spawn_loop_worker(runner) {
            Ok(worker) => worker,
            Err(err) => {
                return passthrough_output(
                    &bounded,
                    Some(worker_error(
                        scope,
                        ScriptErrorKind::RuntimeLimit,
                        format!("failed to spawn script worker {}: {err}", runner.worker_exe.display()),
                    )),
                );
            }
        },
    };

    let stdout_bytes = match tokio::time::timeout(WORKER_TIMEOUT, exchange_frame(&mut worker, &payload)).await {
        Ok(FrameOutcome::Ok(bytes)) => bytes,
        Ok(FrameOutcome::Oversized(len)) => {
            kill_and_reap(worker).await;
            let (kind, msg) = if len == 0 {
                (ScriptErrorKind::RuntimeLimit, "script worker sent empty frame")
            } else {
                (
                    ScriptErrorKind::TooLarge,
                    "script worker output exceeded 4 MiB IPC limit",
                )
            };
            return passthrough_output(&bounded, Some(worker_error(scope, kind, msg)));
        }
        Ok(FrameOutcome::Io(err)) => {
            let err = evict_and_classify_crash(worker, err, scope).await;
            return passthrough_output(&bounded, Some(err));
        }
        Err(_) => {
            kill_and_reap(worker).await;
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::Timeout,
                    "script timed out after 1000 ms in isolated worker",
                )),
            );
        }
    };

    match serde_json::from_slice::<ScriptPhaseOutput>(&stdout_bytes) {
        Ok(output) => {
            worker.runs += 1;
            if let Some(retired) = return_or_retire(runner, worker, &output) {
                retire_worker(retired).await;
            }
            output
        }
        Err(err) => {
            kill_and_reap(worker).await;
            passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::RuntimeLimit,
                    format!("invalid script worker JSON output: {err}"),
                )),
            )
        }
    }
}

impl ScriptRunner for SubprocessScriptRunner {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        if input.layers.iter().all(|layer| layer.source.trim().is_empty()) && input.template_calls.is_empty() {
            return Box::pin(std::future::ready(passthrough_output(&input, None)));
        }
        let runner = self.clone();
        Box::pin(async move { run_subprocess(&runner, input).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cyberapi_core::script::{ScriptLayer, ScriptPhase};

    fn test_bridge_exe() -> PathBuf {
        let located = locate_worker_exe();
        if located
            .file_stem()
            .and_then(|s| s.to_str())
            .is_some_and(|s| s.starts_with("cyberapi-bridge"))
            && located.is_file()
        {
            return located;
        }
        let bin_name = format!("cyberapi-bridge{}", std::env::consts::EXE_SUFFIX);
        if let Some(target_dir) = std::env::var_os("CARGO_TARGET_DIR") {
            for profile in ["debug", "release"] {
                let candidate = PathBuf::from(&target_dir).join(profile).join(&bin_name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
        let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        for profile in ["debug", "release"] {
            let candidate = manifest_dir.join("../target").join(profile).join(&bin_name);
            if candidate.is_file() {
                return candidate;
            }
        }
        located
    }

    #[test]
    fn worker_command_clears_all_parent_env_vars() {
        let single = build_worker_command(&PathBuf::from("/tmp/cyberapi-bridge"), false);
        assert!(single.as_std().get_envs().collect::<Vec<_>>().is_empty());
        assert_eq!(single.as_std().get_args().collect::<Vec<_>>(), [WORKER_ARG]);

        let looped = build_worker_command(&PathBuf::from("/tmp/cyberapi-bridge"), true);
        let envs: Vec<_> = looped.as_std().get_envs().collect();
        assert!(envs.is_empty(), "expected env_clear(), got {envs:?}");
        assert_eq!(
            looped.as_std().get_args().collect::<Vec<_>>(),
            [WORKER_ARG, WORKER_LOOP_ARG]
        );
    }

    #[test]
    fn framed_protocol_round_trips_and_rejects_bad_frames() {
        let mut wire = Vec::new();
        write_frame_sync(&mut wire, br#"{"ok":true}"#).expect("write frame");
        write_frame_sync(&mut wire, br#"{"n":2}"#).expect("write second frame");
        assert_eq!(&wire[..4], &11u32.to_be_bytes());

        let mut cursor = std::io::Cursor::new(wire);
        assert_eq!(
            read_frame_sync(&mut cursor).expect("first frame").as_deref(),
            Some(br#"{"ok":true}"#.as_slice())
        );
        assert_eq!(
            read_frame_sync(&mut cursor).expect("second frame").as_deref(),
            Some(br#"{"n":2}"#.as_slice())
        );
        assert_eq!(read_frame_sync(&mut cursor).expect("clean eof"), None);

        let mut zero_len = std::io::Cursor::new(0u32.to_be_bytes());
        assert!(read_frame_sync(&mut zero_len).is_err());

        let mut oversized = std::io::Cursor::new(((MAX_WORKER_IPC_BYTES + 1) as u32).to_be_bytes());
        assert!(read_frame_sync(&mut oversized).is_err());

        let mut truncated_hdr = std::io::Cursor::new([0u8, 1u8]);
        assert!(read_frame_sync(&mut truncated_hdr).is_err());
    }

    #[test]
    fn single_shot_worker_mode_remains_compatible() {
        let exe = test_bridge_exe();
        assert!(
            exe.is_file(),
            "missing cyberapi-bridge test binary at {}",
            exe.display()
        );

        let input = ScriptPhaseInput {
            phase: ScriptPhase::PreRequest,
            layers: vec![ScriptLayer {
                scope: ScriptScope::Project,
                source: "pm.variables.set('single', 'ok');".to_string(),
            }],
            ..Default::default()
        };
        let payload = serde_json::to_vec(&input).expect("encode input");
        let mut child = std::process::Command::new(&exe)
            .arg(WORKER_ARG)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn single-shot worker");
        child.stdin.take().expect("stdin").write_all(&payload).expect("write");
        let out = child.wait_with_output().expect("wait");
        assert!(out.status.success(), "stderr: {}", String::from_utf8_lossy(&out.stderr));
        let parsed: ScriptPhaseOutput = serde_json::from_slice(&out.stdout).expect("decode output");
        assert_eq!(parsed.error, None);
        assert_eq!(parsed.runtime.get("single"), Some("ok"));
    }

    #[tokio::test]
    async fn pooled_runner_reuses_workers_isolates_state_and_recycles_after_64_runs() {
        let exe = test_bridge_exe();
        assert!(
            exe.is_file(),
            "missing cyberapi-bridge test binary at {}",
            exe.display()
        );
        let runner = SubprocessScriptRunner::with_worker_exe(exe, 1);

        for i in 0..WORKER_RECYCLE_RUNS {
            let source = if i == 0 {
                format!("globalThis.leakedAcrossCalls = 1; pm.variables.set('step', '{i}');")
            } else {
                format!(
                    "if (typeof leakedAcrossCalls !== 'undefined') throw new Error('state leaked'); pm.variables.set('step', '{i}');"
                )
            };
            let out = runner
                .run_phase(ScriptPhaseInput {
                    phase: ScriptPhase::PreRequest,
                    layers: vec![ScriptLayer {
                        scope: ScriptScope::Project,
                        source,
                    }],
                    ..Default::default()
                })
                .await;
            assert_eq!(out.error, None, "run {i}");
            assert_eq!(out.runtime.get("step"), Some(i.to_string().as_str()));
        }

        // First 64 runs reused 1 warm worker, and the 64th run triggered clean recycling.
        assert_eq!(runner.pool_stats(), (0, 1, 1));

        // 65th run spawns a fresh worker and keeps it warm in the pool.
        let next = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: "pm.variables.set('step', '64');".to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(next.error, None);
        assert_eq!(next.runtime.get("step"), Some("64"));
        assert_eq!(runner.pool_stats(), (1, 2, 1));
    }

    #[tokio::test]
    async fn pooled_runner_recovers_after_timeout_and_oom_kill() {
        let exe = test_bridge_exe();
        assert!(
            exe.is_file(),
            "missing cyberapi-bridge test binary at {}",
            exe.display()
        );
        let runner = SubprocessScriptRunner::with_worker_exe(exe, 1);

        // Warm the pool first.
        let warm = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: "pm.variables.set('ok', '1');".to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(warm.error, None);
        assert_eq!(runner.pool_stats(), (1, 1, 0));

        // Catastrophic regex triggers timeout and evicts the worker.
        let timed_out = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: r#"/(a+)+$/.test("a".repeat(29) + "!");"#.to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(timed_out.error.as_ref().map(|e| e.kind), Some(ScriptErrorKind::Timeout));
        assert_eq!(runner.pool_stats().0, 0);

        // Next call automatically spawns a healthy replacement worker.
        let recovered_after_timeout = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: "pm.variables.set('ok', '2');".to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(recovered_after_timeout.error, None);
        assert_eq!(recovered_after_timeout.runtime.get("ok"), Some("2"));
        assert_eq!(runner.pool_stats(), (1, 2, 1));

        // Memory bomb hits 64 MiB cap and evicts the worker.
        let oom = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: r#"let s = "x".repeat(1024); for (let i = 0; i < 20; i++) { s = s + s; }"#.to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(oom.error.as_ref().map(|e| e.kind), Some(ScriptErrorKind::MemoryLimit));
        assert_eq!(runner.pool_stats().0, 0);

        // Next call recovers automatically on a brand-new worker.
        let recovered_after_oom = runner
            .run_phase(ScriptPhaseInput {
                phase: ScriptPhase::PreRequest,
                layers: vec![ScriptLayer {
                    scope: ScriptScope::Project,
                    source: "pm.variables.set('ok', '3');".to_string(),
                }],
                ..Default::default()
            })
            .await;
        assert_eq!(recovered_after_oom.error, None);
        assert_eq!(recovered_after_oom.runtime.get("ok"), Some("3"));
        assert_eq!(runner.pool_stats(), (1, 3, 2));
    }
}
