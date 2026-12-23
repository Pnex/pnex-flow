//! The runtime of the desktop application: the normal `pnex-flow` program as a child process, on
//! 127.0.0.1 only. A pipe holds it: when this program ends, also by a crash, the pipe closes and
//! the runtime stops its flows (`--stop-with-stdin`).

use crate::native;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// More than the 10 s that the runtime gives to its flows.
const STOP_TIMEOUT: Duration = Duration::from_secs(12);

pub struct Engine(Child);

/// Why the runtime does not start.
pub enum StartError {
    /// This port has a PNeX Flow already.
    Running(u16),
    /// Another program uses the port.
    PortUsed(u16),
    Other(String),
}

impl Engine {
    pub async fn start() -> Result<Self, StartError> {
        let server = native::load_server().map_err(StartError::Other)?;
        let address = std::net::SocketAddr::from(([127, 0, 0, 1], server.port));
        if tokio::net::TcpStream::connect(address).await.is_ok() {
            return Err(if ready().await {
                StartError::Running(server.port)
            } else {
                StartError::PortUsed(server.port)
            });
        }
        let program = program().ok_or_else(|| StartError::Other("The runtime is not in the package".to_owned()))?;
        spawn(&program, server.port).map(Self).map_err(|e| StartError::Other(format!("{}: {e}", program.display())))
    }

    /// The runtime ended by itself.
    pub fn ended(&mut self) -> bool {
        !matches!(self.0.try_wait(), Ok(None))
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        drop(self.0.stdin.take());
        let start = Instant::now();
        while start.elapsed() < STOP_TIMEOUT {
            if self.ended() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `true` when a PNeX Flow answers at the address of the configuration.
pub async fn ready() -> bool {
    let request = crate::api::client().get(crate::api::url("/api/health")).timeout(Duration::from_secs(2));
    let Ok(response) = request.send().await else { return false };
    let health = response.json::<serde_json::Value>().await.unwrap_or_default();
    health["service"] == "pnex-flow-web"
}

pub fn log_path() -> PathBuf {
    native::dir().join("engine.log")
}

/// The last lines of the log, for the error screen.
pub fn log_end() -> String {
    let read = || {
        let mut file = std::fs::File::open(log_path())?;
        let length = file.metadata()?.len();
        file.seek(SeekFrom::Start(length.saturating_sub(4096)))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        std::io::Result::Ok(bytes)
    };
    let text = String::from_utf8_lossy(&read().unwrap_or_default()).into_owned();
    end_of(&text)
}

/// The last error and what follows it, when it is near the end. Else the last lines.
fn end_of(log: &str) -> String {
    let lines: Vec<&str> = log.lines().collect();
    let last = &lines[lines.len().saturating_sub(12)..];
    let error = last.iter().rposition(|line| line.starts_with("[ERROR]")).unwrap_or(0);
    last[error..].join("\n")
}

fn spawn(program: &Path, port: u16) -> std::io::Result<Child> {
    std::fs::create_dir_all(native::dir())?;
    // shortcut: one log for each start and the one before, add a size limit if a long run fills the disk.
    let _ = std::fs::rename(log_path(), native::dir().join("engine.old.log"));
    let log = std::fs::File::create(log_path())?;
    let mut command = Command::new(program);
    command
        .arg("--home")
        .arg(native::home())
        .args(["run", "--stop-with-stdin", "--bind", &format!("127.0.0.1:{port}")])
        .stdin(Stdio::piped())
        .stdout(log.try_clone()?)
        .stderr(log);
    if let Some(home) = std::env::home_dir().filter(|home| home.is_dir()) {
        command.current_dir(home);
    }
    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::os::windows::process::CommandExt::creation_flags(&mut command, CREATE_NO_WINDOW);
    }
    command.spawn()
}

/// The runtime in the package: beside the program on Windows, in `Resources` on macOS, in
/// `/usr/lib` or the AppImage on Linux. A debug build takes the one of `task desktop`.
fn program() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    let name = format!("engine/bin/pnex-flow{}", std::env::consts::EXE_SUFFIX);
    let mut places =
        vec![dir.join(&name), dir.join("../Resources").join(&name), dir.join("../lib/PNeX Flow").join(&name)];
    if cfg!(debug_assertions) {
        places.push(Path::new(env!("CARGO_MANIFEST_DIR")).join(&name));
    }
    places.into_iter().find(|path| path.is_file()).and_then(|path| path.canonicalize().ok())
}

#[cfg(test)]
mod tests {
    use super::end_of;

    #[test]
    fn the_error_screen_starts_at_the_error() {
        assert_eq!(end_of("[INFO]\ta\n[ERROR]\tb\nmore"), "[ERROR]\tb\nmore");
        let long: Vec<String> = (0..20).map(|n| n.to_string()).collect();
        assert_eq!(end_of(&format!("[ERROR]\told\n{}", long.join("\n"))), long[8..].join("\n"));
        assert_eq!(end_of(""), "");
    }
}
