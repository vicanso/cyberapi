//! R10: desktop 1Password CLI (`op read --no-newline <ref>`) secret reader.
//!
//! Spawns `op` directly without a shell, bounds execution by a timeout,
//! augments `PATH` from [`crate::shell_env::effective_path`] for Finder/Dock
//! launches, and caches resolved values only in session RAM (never persisted
//! to disk).

use crate::shell_env;
use cyberapi_core::template::{Op, OpReader, is_valid_op_ref};
use std::collections::HashMap;
use std::io::Read as _;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Maximum time one `op read` invocation may take (allows biometric prompt).
const WAIT: Duration = Duration::from_secs(10);

/// Session RAM-only cache of resolved `op://` secrets (never written to disk).
static CACHE: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

pub struct OpCli;

impl OpReader for OpCli {
    fn read(&self, refs: &[String]) -> Op {
        read_with(&CACHE, refs, |reference| {
            let path = if op_in_process_path() {
                None
            } else {
                shell_env::effective_path()
            };
            run_op_cli(reference, path.as_deref())
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CliOutcome {
    Value(String),
    Missing,
    Unread(String),
}

pub(crate) fn read_with(
    cache: &Mutex<Option<HashMap<String, String>>>,
    refs: &[String],
    runner: impl Fn(&str) -> CliOutcome,
) -> Op {
    let mut read = HashMap::with_capacity(refs.len());
    for reference in refs {
        if !is_valid_op_ref(reference) {
            read.insert(reference.clone(), None);
            continue;
        }
        if let Some(cached) = cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .and_then(|map| map.get(reference).cloned())
        {
            read.insert(reference.clone(), Some(cached));
            continue;
        }
        match runner(reference) {
            CliOutcome::Value(secret) => {
                let mut guard = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                guard
                    .get_or_insert_with(HashMap::new)
                    .insert(reference.clone(), secret.clone());
                read.insert(reference.clone(), Some(secret));
            }
            CliOutcome::Missing => {
                read.insert(reference.clone(), None);
            }
            CliOutcome::Unread(reason) => return Op::Unread(reason),
        }
    }
    Op::Read(read)
}

fn op_in_process_path() -> bool {
    let bin = if cfg!(windows) { "op.exe" } else { "op" };
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(bin).is_file()))
}

fn run_op_cli(reference: &str, path_override: Option<&std::ffi::OsStr>) -> CliOutcome {
    run_program("op", &["read", "--no-newline", reference], path_override, WAIT)
}

pub(crate) fn run_program(
    program: &str,
    args: &[&str],
    path_override: Option<&std::ffi::OsStr>,
    timeout: Duration,
) -> CliOutcome {
    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(path) = path_override {
        cmd.env("PATH", path);
    }
    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return CliOutcome::Unread("1Password CLI (`op`) was not found in PATH".into());
        }
        Err(error) => return CliOutcome::Unread(format!("failed to start `{program}`: {error}")),
    };
    let mut stdout = child.stdout.take().expect("piped");
    let mut stderr = child.stderr.take().expect("piped");
    let (out_tx, out_rx) = std::sync::mpsc::channel();
    let (err_tx, err_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stdout.read_to_end(&mut bytes);
        let _ = out_tx.send(bytes);
    });
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        let _ = err_tx.send(bytes);
    });

    let deadline = Instant::now() + timeout;
    let Ok(out_bytes) = out_rx.recv_timeout(timeout) else {
        let _ = child.kill();
        let _ = child.wait();
        return CliOutcome::Unread(format!("1Password CLI (`op`) timed out after {}s", timeout.as_secs()));
    };
    let remaining = deadline.saturating_duration_since(Instant::now());
    let Ok(err_bytes) = err_rx.recv_timeout(remaining) else {
        let _ = child.kill();
        let _ = child.wait();
        return CliOutcome::Unread(format!("1Password CLI (`op`) timed out after {}s", timeout.as_secs()));
    };
    let status = match child.wait() {
        Ok(status) => status,
        Err(error) => return CliOutcome::Unread(format!("failed waiting for `{program}`: {error}")),
    };
    if status.success() {
        return match String::from_utf8(out_bytes) {
            Ok(text) if text.is_empty() => CliOutcome::Missing,
            Ok(text) => CliOutcome::Value(text),
            Err(_) => CliOutcome::Unread("1Password secret is not valid UTF-8".into()),
        };
    }
    let stderr_text = String::from_utf8_lossy(&err_bytes).trim().to_string();
    if is_missing_secret_stderr(&stderr_text) {
        CliOutcome::Missing
    } else if stderr_text.is_empty() {
        CliOutcome::Unread(format!("1Password CLI (`op`) exited with status {status}"))
    } else {
        CliOutcome::Unread(stderr_text)
    }
}

fn is_missing_secret_stderr(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("could not be found")
        || lower.contains("could not find")
        || lower.contains("isn't an item")
        || lower.contains("is not an item")
        || lower.contains("does not exist")
        || lower.contains("no such field")
        || (lower.contains("not found") && !lower.contains("command not found"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn caches_resolved_secrets_in_ram_and_does_not_cache_failures() {
        let cache = Mutex::new(None);
        let calls = AtomicUsize::new(0);

        let first = read_with(&cache, &["op://Vault/Item/key".into()], |r| {
            calls.fetch_add(1, Ordering::Relaxed);
            assert_eq!(r, "op://Vault/Item/key");
            CliOutcome::Value("secret-1".into())
        });
        assert_eq!(
            first,
            Op::Read(HashMap::from([("op://Vault/Item/key".into(), Some("secret-1".into()))]))
        );

        // Second call uses RAM cache without invoking runner.
        let second = read_with(&cache, &["op://Vault/Item/key".into()], |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            CliOutcome::Value("different".into())
        });
        assert_eq!(first, second);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        // Unread/Missing failures are NOT cached so subsequent retries succeed.
        let err = read_with(&cache, &["op://Vault/Item/new".into()], |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            CliOutcome::Unread("not signed in".into())
        });
        assert_eq!(err, Op::Unread("not signed in".into()));
        let missing = read_with(&cache, &["op://Vault/Item/new".into()], |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            CliOutcome::Missing
        });
        assert_eq!(missing, Op::Read(HashMap::from([("op://Vault/Item/new".into(), None)])));
        let recovered = read_with(&cache, &["op://Vault/Item/new".into()], |_| {
            calls.fetch_add(1, Ordering::Relaxed);
            CliOutcome::Value("secret-2".into())
        });
        assert_eq!(
            recovered,
            Op::Read(HashMap::from([("op://Vault/Item/new".into(), Some("secret-2".into()))]))
        );
        assert_eq!(calls.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn classifies_missing_stderr_and_timeouts_cleanly() {
        assert!(is_missing_secret_stderr("[ERROR] 2026/01/01 \"Item\" isn't an item"));
        assert!(is_missing_secret_stderr("could not find item Foo in vault Bar"));
        assert!(!is_missing_secret_stderr("account is locked; please sign in"));

        assert_eq!(
            run_program(
                "cyberapi-nonexistent-op-binary-9f2c",
                &["read"],
                None,
                Duration::from_secs(1)
            ),
            CliOutcome::Unread("1Password CLI (`op`) was not found in PATH".into())
        );

        #[cfg(unix)]
        {
            let timed_out = run_program("sleep", &["2"], None, Duration::from_millis(50));
            assert!(
                matches!(timed_out, CliOutcome::Unread(ref msg) if msg.contains("timed out")),
                "{timed_out:?}"
            );
        }
    }
}
