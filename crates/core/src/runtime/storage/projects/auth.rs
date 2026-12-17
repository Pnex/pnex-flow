//! Upstream `projects/git/authCache.js`, `authServer.js` and `authWriter.js`: the credentials of
//! the git remotes, and how they reach git without a file or an argument.
//!
//! git asks the `askpass` program for each credential (`GIT_ASKPASS`, `SSH_ASKPASS`). That program
//! is the runtime binary itself ([`askpass_main`]): it sends the first word of the prompt to a
//! [`ResponseServer`] on a Unix socket in a private directory, and prints the answer.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

use serde_json::Value;

use crate::runtime::storage::SResult;

/// The environment variable that holds the socket of the [`ResponseServer`].
pub const SOCK_PATH_ENV: &str = "PNEX_FLOW_GIT_SOCK_PATH";

/// The credentials of a remote: a user name and a password, or an SSH key and its passphrase.
#[derive(Clone, Default)]
pub struct Auth {
    pub username: Option<String>,
    pub password: Option<String>,
    pub key_path: Option<String>,
    pub passphrase: Option<String>,
}

impl std::fmt::Debug for Auth {
    /// The secrets are never printed (upstream hides `pass*` values in its trace).
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Auth")
            .field("username", &self.username)
            .field("password", &self.password.as_ref().map(|_| "[hidden]"))
            .field("key_path", &self.key_path)
            .field("passphrase", &self.passphrase.as_ref().map(|_| "[hidden]"))
            .finish()
    }
}

impl Auth {
    pub fn from_value(value: &Value) -> Auth {
        let s = |k: &str| value.get(k).and_then(Value::as_str).map(str::to_owned);
        Auth { username: s("username"), password: s("password"), key_path: s("key_path"), passphrase: s("passphrase") }
    }

    /// The credentials of an admin API request: the key `keyFile` of the user, that `key_path`
    /// resolves, or a user name and a password. The path of a key file is never taken from it.
    pub fn from_request(value: &Value, key_path: impl FnOnce(&str) -> Option<PathBuf>) -> Auth {
        let auth = Auth::from_value(value);
        match value.get("keyFile").and_then(Value::as_str).filter(|k| !k.is_empty()) {
            Some(key) => Auth {
                key_path: key_path(key).map(|k| k.to_string_lossy().into_owned()),
                passphrase: auth.passphrase,
                ..Default::default()
            },
            None => Auth { key_path: None, passphrase: None, ..auth },
        }
    }
}

type Users = HashMap<String, Auth>;

/// Upstream `authCache`: the credentials by project, remote URL and user. They stay in memory only.
#[derive(Default)]
pub struct AuthCache {
    cache: Mutex<HashMap<String, HashMap<String, Users>>>,
}

impl AuthCache {
    pub fn init(&self) {
        self.cache.lock().expect("auth cache").clear();
    }

    /// Clear the user of a remote, all users of a remote, or the whole project.
    pub fn clear(&self, project: &str, remote: Option<&str>, user: Option<&str>) {
        let mut cache = self.cache.lock().expect("auth cache");
        match (remote, user) {
            (Some(remote), Some(user)) => {
                if let Some(users) = cache.get_mut(project).and_then(|p| p.get_mut(remote)) {
                    users.remove(user);
                }
            }
            (Some(remote), None) => {
                if let Some(p) = cache.get_mut(project) {
                    p.remove(remote);
                }
            }
            _ => {
                cache.remove(project);
            }
        }
    }

    pub fn set(&self, project: &str, remote: &str, user: &str, auth: Auth) {
        let mut cache = self.cache.lock().expect("auth cache");
        cache.entry(project.into()).or_default().entry(remote.into()).or_default().insert(user.into(), auth);
    }

    pub fn get(&self, project: &str, remote: &str, user: &str) -> Option<Auth> {
        self.cache.lock().expect("auth cache").get(project)?.get(remote)?.get(user).cloned()
    }
}

/// The program that git runs as `askpass`: the runtime binary, unless an embedder sets another one.
static ASKPASS_PROGRAM: RwLock<Option<PathBuf>> = RwLock::new(None);

/// Set the program that answers the git prompts. It must call [`askpass_main`] at its start.
pub fn set_askpass_program(path: PathBuf) {
    *ASKPASS_PROGRAM.write().expect("askpass program") = Some(path);
}

#[cfg(unix)]
fn askpass_program() -> SResult<PathBuf> {
    if let Some(path) = ASKPASS_PROGRAM.read().expect("askpass program").clone() {
        return Ok(path);
    }
    Ok(std::env::current_exe()?)
}

/// Upstream `ResponseServer` / `ResponseSSHServer`: a socket that answers the prompts of the
/// `askpass` program. `Username` and `Password` get the user name and the password; `The` (the
/// host key question) gets `yes`; `Enter` (the key passphrase) gets the passphrase. The server
/// stops after it sends the password.
pub struct ResponseServer {
    path: PathBuf,
    dir: PathBuf,
    stop: Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

#[cfg(unix)]
impl ResponseServer {
    pub fn start(auth: Auth) -> SResult<ResponseServer> {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::fs::DirBuilderExt;
        use std::sync::atomic::Ordering;
        // A directory that only this user can enter: no other user can connect to the socket.
        let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        let seed: [u8; 8] = rand::random();
        let dir = base.join(format!("pnex-flow-git-askpass-{}", hex::encode(seed)));
        std::fs::DirBuilder::new().mode(0o700).create(&dir)?;
        let path = dir.join("sock");
        let listener = std::os::unix::net::UnixListener::bind(&path)?;
        listener.set_nonblocking(true)?;
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            while !stopped.load(Ordering::SeqCst) {
                let mut stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                        continue;
                    }
                    Err(_) => break,
                };
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(10)));
                let mut line = String::new();
                if BufReader::new(&stream).read_line(&mut line).is_err() || !line.ends_with('\n') {
                    continue;
                }
                let answer = match line.trim_end_matches('\n') {
                    "Username" => auth.username.clone(),
                    "Password" => {
                        stopped.store(true, Ordering::SeqCst);
                        auth.password.clone()
                    }
                    "The" => Some("yes".to_owned()),
                    "Enter" => auth.passphrase.clone(),
                    _ => None,
                };
                if let Some(answer) = answer {
                    let _ = stream.write_all(answer.as_bytes());
                }
            }
        });
        Ok(ResponseServer { path, dir, stop, thread: Some(thread) })
    }

    /// The socket of the server.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The environment of a git command that uses the server.
    pub fn env(&self) -> Vec<(String, String)> {
        let program = askpass_program().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        vec![
            ("GIT_ASKPASS".into(), program.clone()),
            ("SSH_ASKPASS".into(), program),
            ("SSH_ASKPASS_REQUIRE".into(), "force".into()),
            ("DISPLAY".into(), "dummy:0".into()),
            (SOCK_PATH_ENV.into(), self.path.to_string_lossy().into_owned()),
        ]
    }

    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        let _ = std::fs::remove_file(&self.path);
        let _ = std::fs::remove_dir(&self.dir);
    }
}

#[cfg(not(unix))]
impl ResponseServer {
    pub fn start(_auth: Auth) -> SResult<ResponseServer> {
        Err(crate::runtime::storage::StorageError::coded(
            "not_supported",
            "git remote authentication needs Unix sockets: use a remote without credentials on this platform",
        ))
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn env(&self) -> Vec<(String, String)> {
        vec![]
    }

    pub fn close(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let _ = (&self.dir, &self.stop, self.thread.take());
    }
}

impl Drop for ResponseServer {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Upstream `authWriter.js`, run as the `askpass` program: when the socket variable is set, send
/// the first word of the prompt to the socket, print the answer and return the exit code. Returns
/// `None` when the process is not an `askpass` call. A binary calls it first in `main`.
pub fn askpass_main() -> Option<i32> {
    let sock = std::env::var_os(SOCK_PATH_ENV)?;
    let prompt: Vec<String> = std::env::args().skip(1).collect();
    // The shell script of upstream splits the prompt in words and sends the first one.
    let word = prompt.join(" ").split_whitespace().next().unwrap_or_default().to_owned();
    Some(match write_prompt(std::path::Path::new(&sock), &word) {
        Ok(answer) => {
            println!("{answer}");
            0
        }
        Err(e) => {
            eprintln!("askpass: {e}");
            1
        }
    })
}

/// Send a prompt line to the socket and read the answer until the server closes it.
pub fn write_prompt(sock: &std::path::Path, prompt: &str) -> SResult<String> {
    #[cfg(unix)]
    {
        use std::io::{Read, Write};
        let mut stream = std::os::unix::net::UnixStream::connect(sock)?;
        stream.write_all(format!("{prompt}\n").as_bytes())?;
        let mut answer = String::new();
        stream.read_to_string(&mut answer)?;
        Ok(answer)
    }
    #[cfg(not(unix))]
    {
        let _ = (sock, prompt);
        Err(crate::runtime::storage::StorageError::coded(
            "not_supported",
            "git remote authentication needs Unix sockets",
        ))
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_request_cannot_give_the_path_of_a_key() {
        let resolve = |name: &str| (name == "mine").then(|| PathBuf::from("/keys/mine"));
        let request = |v: Value| Auth::from_request(&v, resolve);
        let auth = request(serde_json::json!({"username": "u", "password": "p", "key_path": "/etc/key"}));
        assert_eq!((auth.username.as_deref(), auth.password.as_deref(), auth.key_path), (Some("u"), Some("p"), None));
        let auth = request(serde_json::json!({"keyFile": "mine", "passphrase": "s", "key_path": "/etc/key"}));
        assert_eq!((auth.key_path.as_deref(), auth.passphrase.as_deref()), (Some("/keys/mine"), Some("s")));
        let auth = request(serde_json::json!({"keyFile": "other", "key_path": "/etc/key"}));
        assert_eq!(auth.key_path, None);
    }

    #[test]
    fn answers_the_prompts() {
        let auth = Auth { username: Some("u".into()), password: Some("p".into()), ..Default::default() };
        let server = ResponseServer::start(auth).unwrap();
        assert_eq!(write_prompt(server.path(), "Username").unwrap(), "u");
        assert_eq!(write_prompt(server.path(), "Password").unwrap(), "p");
        let dir = server.dir.clone();
        server.close();
        assert!(!dir.exists());
    }
}
