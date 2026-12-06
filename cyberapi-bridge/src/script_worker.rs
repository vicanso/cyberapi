//! A5b: isolated short-lived subprocess sandbox for server-side JavaScript
//! execution (`cyberapi-bridge --script-worker`) with cleared environment,
//! `1,000 ms` `SIGKILL` wall-clock timeout, `64 MiB` `CapAllocator` heap cap,
//! and bounded stdin/stdout IPC.

use cyberapi_core::script::{
    MAX_BRIDGE_RESPONSE_BODY_FOR_SCRIPT, ScriptError, ScriptErrorKind, ScriptPhaseInput, ScriptPhaseOutput,
    ScriptScope, clip_utf8,
};
use cyberapi_script::{ScriptFuture, ScriptRunner};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::{Read as _, Write as _};
use std::path::PathBuf;
use std::process::{ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::process::Command;
use tokio::sync::Semaphore;

/// CLI flag selecting the sandboxed worker entrypoint before Tokio initialization.
pub const WORKER_ARG: &str = "--script-worker";
/// Hard heap allocation limit enforced inside `--script-worker` (64 MiB).
pub const WORKER_MEMORY_LIMIT_BYTES: usize = 64 * 1024 * 1024;
/// Hard wall-clock timeout enforced around every worker subprocess (1,000 ms).
pub const WORKER_TIMEOUT: Duration = Duration::from_millis(1_000);
/// Maximum serialized JSON payload read/written over worker stdin/stdout (4 MiB).
pub const MAX_WORKER_IPC_BYTES: usize = 4 * 1024 * 1024;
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

/// Entry point executed when `cyberapi-bridge` is launched with `--script-worker`.
pub fn run_worker_main(allocator: &CapAllocator) -> i32 {
    allocator.arm(WORKER_MEMORY_LIMIT_BYTES);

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
    let input: ScriptPhaseInput = match serde_json::from_slice(&raw) {
        Ok(input) => input,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "invalid script worker input: {err}");
            return 2;
        }
    };
    drop(raw);

    let output = cyberapi_script::run_phase_in_process(input);
    let encoded = match serde_json::to_vec(&output) {
        Ok(encoded) => encoded,
        Err(err) => {
            let _ = writeln!(std::io::stderr(), "failed encoding script worker output: {err}");
            return 3;
        }
    };
    if encoded.len() > MAX_WORKER_IPC_BYTES {
        let _ = writeln!(
            std::io::stderr(),
            "script worker output exceeds {MAX_WORKER_IPC_BYTES} B limit"
        );
        return 3;
    }
    let mut stdout = std::io::stdout();
    if let Err(err) = stdout.write_all(&encoded).and_then(|()| stdout.flush()) {
        let _ = writeln!(std::io::stderr(), "failed writing worker stdout: {err}");
        return 3;
    }
    0
}

/// Executes each non-empty script phase inside an ephemeral `--script-worker`
/// OS process under cleared env vars, `1,000 ms` `SIGKILL` timeout, and `64 MiB` heap cap.
#[derive(Clone, Debug)]
pub struct SubprocessScriptRunner {
    worker_exe: PathBuf,
    slots: Arc<Semaphore>,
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
            slots: Arc::new(Semaphore::new(capacity)),
        }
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

fn build_worker_command(worker_exe: &PathBuf) -> Command {
    let mut cmd = Command::new(worker_exe);
    cmd.arg(WORKER_ARG)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    cmd
}

async fn run_subprocess(worker_exe: &PathBuf, slots: &Arc<Semaphore>, input: ScriptPhaseInput) -> ScriptPhaseOutput {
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

    let Ok(_permit) = slots.clone().acquire_owned().await else {
        return passthrough_output(
            &bounded,
            Some(worker_error(
                scope,
                ScriptErrorKind::RuntimeLimit,
                "script worker semaphore closed",
            )),
        );
    };

    let mut cmd = build_worker_command(worker_exe);

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(err) => {
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::RuntimeLimit,
                    format!("failed to spawn script worker {}: {err}", worker_exe.display()),
                )),
            );
        }
    };

    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let work = async {
        let write_handle = tokio::spawn(async move {
            if let Some(mut pipe) = stdin {
                pipe.write_all(&payload).await?;
                pipe.flush().await?;
                drop(pipe);
            }
            Ok::<_, std::io::Error>(())
        });
        let (join_res, out_res, err_res, wait_res) = tokio::join!(
            write_handle,
            read_bounded(stdout, MAX_WORKER_IPC_BYTES),
            read_bounded(stderr, MAX_WORKER_STDERR_BYTES),
            child.wait(),
        );
        let write_res = match join_res {
            Ok(inner) => inner,
            Err(err) => Err(std::io::Error::other(format!("stdin writer panicked: {err}"))),
        };
        (write_res, out_res, err_res, wait_res)
    };

    let (write_res, out_res, err_res, wait_res) = match tokio::time::timeout(WORKER_TIMEOUT, work).await {
        Ok(parts) => parts,
        Err(_) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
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

    let stderr_bytes = err_res.unwrap_or_default();
    let stderr_text = String::from_utf8_lossy(&stderr_bytes);

    let status = match wait_res {
        Ok(status) => status,
        Err(err) => {
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::RuntimeLimit,
                    format!("failed awaiting script worker: {err}"),
                )),
            );
        }
    };

    if !status.success() {
        return passthrough_output(&bounded, Some(classify_crash(status, &stderr_text, scope)));
    }

    if let Err(err) = write_res {
        return passthrough_output(
            &bounded,
            Some(worker_error(
                scope,
                ScriptErrorKind::RuntimeLimit,
                format!("failed delivering input to script worker: {err}"),
            )),
        );
    }

    let stdout_bytes = match out_res {
        Ok(bytes) => bytes,
        Err(err) => {
            return passthrough_output(
                &bounded,
                Some(worker_error(
                    scope,
                    ScriptErrorKind::RuntimeLimit,
                    format!("failed reading script worker output: {err}"),
                )),
            );
        }
    };

    if stdout_bytes.len() > MAX_WORKER_IPC_BYTES {
        return passthrough_output(
            &bounded,
            Some(worker_error(
                scope,
                ScriptErrorKind::TooLarge,
                "script worker output exceeded 4 MiB IPC limit",
            )),
        );
    }

    serde_json::from_slice(&stdout_bytes).unwrap_or_else(|err| {
        passthrough_output(
            &bounded,
            Some(worker_error(
                scope,
                ScriptErrorKind::RuntimeLimit,
                format!("invalid script worker JSON output: {err}"),
            )),
        )
    })
}

impl ScriptRunner for SubprocessScriptRunner {
    fn run_phase(&self, input: ScriptPhaseInput) -> ScriptFuture {
        if input.layers.iter().all(|layer| layer.source.trim().is_empty()) && input.template_calls.is_empty() {
            return Box::pin(std::future::ready(passthrough_output(&input, None)));
        }
        let worker_exe = self.worker_exe.clone();
        let slots = self.slots.clone();
        Box::pin(async move { run_subprocess(&worker_exe, &slots, input).await })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_command_clears_all_parent_env_vars() {
        let cmd = build_worker_command(&PathBuf::from("/tmp/cyberapi-bridge"));
        let envs: Vec<_> = cmd.as_std().get_envs().collect();
        assert!(envs.is_empty(), "expected env_clear(), got {envs:?}");
        assert_eq!(cmd.as_std().get_args().collect::<Vec<_>>(), [WORKER_ARG]);
    }
}
