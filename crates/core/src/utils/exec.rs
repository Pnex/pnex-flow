//! Upstream `@node-red/util/exec` (`RED.util.exec`): run a system command and collect its output.
//! With an event-log receiver, each output chunk is also an upstream `event-log` event.

use std::path::PathBuf;
use std::process::Stdio;

use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::mpsc;

/// The options of upstream `child_process.spawn` that have a meaning here.
#[derive(Debug, Clone, Default)]
pub struct ExecOptions {
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// Run the command line through the shell (`sh -c`, `cmd /C`), the arguments joined with spaces.
    pub shell: bool,
}

/// Upstream `{code, stdout, stderr}`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExecResult {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// The receiver of the upstream `event-log` events (`{id, payload: {ts, data, type?, end?}}`).
pub type EventLog<'a> = &'a (dyn Fn(Value) + Send + Sync);

/// Upstream `exec.run(command, args, options, emit)`: `Ok` when the exit code is 0, else `Err`.
/// A command that cannot start gives the spawn error in `stderr` and a negative code, as Node.js.
pub async fn run(
    command: &str,
    args: &[String],
    options: &ExecOptions,
    emit: Option<EventLog<'_>>,
) -> Result<ExecResult, ExecResult> {
    let id = super::generate_str_uid();
    let now = || chrono::Utc::now().timestamp_millis();
    let log = |payload: Value| {
        if let Some(emit) = emit {
            emit(json!({"id": id, "payload": payload}));
        }
    };
    if let Some(emit) = emit {
        let line = std::iter::once(command.to_owned()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
        emit(json!({"ts": now(), "id": id, "payload": {"ts": now(), "data": line}}));
    }

    let mut cmd = if options.shell {
        let line = std::iter::once(command.to_owned()).chain(args.iter().cloned()).collect::<Vec<_>>().join(" ");
        let (shell, flag) = if cfg!(windows) { ("cmd", "/C") } else { ("sh", "-c") };
        let mut cmd = Command::new(shell);
        cmd.arg(flag).arg(line);
        cmd
    } else {
        let mut cmd = Command::new(command);
        cmd.args(args);
        cmd
    };
    if let Some(cwd) = &options.cwd {
        cmd.current_dir(cwd);
    }
    cmd.envs(options.env.iter().map(|(k, v)| (k, v)));
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);

    let mut result = ExecResult::default();
    match cmd.spawn() {
        Err(e) => {
            result.stderr = format!("Error: spawn {command} {e}");
            log(json!({"ts": now(), "data": result.stderr, "type": "err"}));
            result.code = e.raw_os_error().map(|n| -n).unwrap_or(-1);
        }
        Ok(mut child) => {
            let (tx, mut rx) = mpsc::unbounded_channel();
            if let Some(out) = child.stdout.take() {
                tokio::spawn(forward(out, false, tx.clone()));
            }
            if let Some(err) = child.stderr.take() {
                tokio::spawn(forward(err, true, tx));
            }
            while let Some((is_err, chunk)) = rx.recv().await {
                let text = String::from_utf8_lossy(&chunk);
                if is_err {
                    result.stderr += &text;
                } else {
                    result.stdout += &text;
                }
                log(json!({"ts": now(), "data": text, "type": if is_err { "err" } else { "out" }}));
            }
            match child.wait().await {
                // A command killed by a signal has no code (Node.js `null`).
                Ok(status) => result.code = status.code().unwrap_or(-1),
                Err(e) => {
                    result.stderr = format!("Error: {e}");
                    log(json!({"ts": now(), "data": result.stderr, "type": "err"}));
                    result.code = -1;
                }
            }
        }
    }
    log(json!({"ts": now(), "data": format!("rc={}", result.code), "end": true}));
    if result.code == 0 { Ok(result) } else { Err(result) }
}

/// Send each chunk read from a pipe of the child, until its end.
async fn forward(mut pipe: impl AsyncRead + Unpin, is_err: bool, tx: mpsc::UnboundedSender<(bool, Vec<u8>)>) {
    let mut buf = vec![0u8; 8192];
    while let Ok(n) = pipe.read(&mut buf).await {
        if n == 0 || tx.send((is_err, buf[..n].to_vec())).is_err() {
            break;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[tokio::test]
    async fn run_collects_the_output_and_the_events() {
        let events = Mutex::new(Vec::new());
        let emit = |ev: Value| events.lock().unwrap().push(ev);
        let args = vec!["-c".to_owned(), "printf 12; printf ab >&2; exit 3".to_owned()];
        let err = run("sh", &args, &ExecOptions::default(), Some(&emit)).await.unwrap_err();
        assert_eq!((err.code, err.stdout.as_str(), err.stderr.as_str()), (3, "12", "ab"));
        let events = events.into_inner().unwrap();
        assert_eq!(events.first().unwrap()["payload"]["data"], "sh -c printf 12; printf ab >&2; exit 3");
        assert_eq!(events.last().unwrap()["payload"]["data"], "rc=3");
    }
}
