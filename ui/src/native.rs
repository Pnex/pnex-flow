//! What the browser gives to the App on the web, for the desktop application: the address of the
//! runtime, a place for the settings, the language, the time and random numbers.

use chrono::{DateTime, Local};
use serde_json::{Map, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The user directory of the runtime, the same as for the command line.
pub fn home() -> PathBuf {
    let home = std::env::var_os("PNEX_FLOW_HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
    let home = home.unwrap_or_else(|| std::env::home_dir().unwrap_or_default().join(".pnex-flow"));
    std::path::absolute(&home).unwrap_or(home)
}

/// The files of the desktop application itself: settings, log and web data.
pub fn dir() -> PathBuf {
    home().join("desktop")
}

/// Where the runtime answers, on 127.0.0.1.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub port: u16,
    /// The `httpAdminRoot` without its last `/`: empty for `/`.
    pub root: String,
}

static SERVER: Mutex<Server> = Mutex::new(Server { port: 1888, root: String::new() });

pub fn server() -> Server {
    SERVER.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Reads the address again from the configuration files of the runtime.
#[cfg_attr(not(feature = "desktop"), allow(dead_code))]
pub fn load_server() -> Result<Server, String> {
    let env = std::env::var("PNEX_FLOW_RUN_ENV").unwrap_or_else(|_| "dev".to_owned());
    let mut texts = Vec::new();
    for path in ["pnex-flow.toml".to_owned(), format!("pnex-flow.{env}.toml")].map(|name| home().join(name)) {
        match std::fs::read_to_string(&path) {
            Ok(text) => texts.push(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
    let server = parse_server(&texts)?;
    *SERVER.lock().unwrap_or_else(|e| e.into_inner()) = server.clone();
    Ok(server)
}

/// The last file that has a setting gives it, as in the runtime.
fn parse_server(texts: &[String]) -> Result<Server, String> {
    let files: Vec<toml::Table> =
        texts.iter().map(|t| t.parse()).collect::<Result<_, toml::de::Error>>().map_err(|e| e.to_string())?;
    let get = |table: &str, key: &str| {
        files.iter().rev().find_map(|f| if table.is_empty() { f.get(key) } else { f.get(table)?.get(key) })
    };
    let port = match (get("", "bind"), get("ui-host", "port")) {
        (Some(bind), _) => {
            let bind = bind.as_str().and_then(|b| b.parse::<std::net::SocketAddr>().ok());
            bind.ok_or("`bind` is not an address")?.port()
        }
        (None, Some(port)) => {
            port.as_integer().and_then(|p| u16::try_from(p).ok()).ok_or("`ui-host.port` is not a port")?
        }
        (None, None) => 1888,
    };
    if port == 0 {
        return Err("The desktop application needs a port that does not change, not 0".to_owned());
    }
    if get("web", "https").is_some_and(|v| v.as_bool() != Some(false)) {
        return Err("The desktop application does not support `web.https`".to_owned());
    }
    let root = match (get("web", "httpAdminRoot"), get("web", "httpRoot")) {
        (Some(toml::Value::Boolean(false)), _) => {
            return Err("The desktop application needs the Admin API: `web.httpAdminRoot` is false".to_owned());
        }
        (Some(toml::Value::String(root)), _) if !root.is_empty() => root.trim_matches('/'),
        (_, Some(toml::Value::String(root))) => root.trim_matches('/'),
        _ => "",
    };
    Ok(Server { port, root: if root.is_empty() { String::new() } else { format!("/{root}") } })
}

/// The settings that the browser keeps in localStorage on the web, in one JSON object.
fn settings(dir: &Path) -> Map<String, Value> {
    let text = std::fs::read_to_string(dir.join("settings.json")).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

pub fn get_item(key: &str) -> Option<String> {
    settings(&dir()).get(key)?.as_str().map(str::to_owned)
}

/// `None` removes the setting.
pub fn set_item(key: &str, value: Option<&str>) {
    if let Err(e) = write_item(&dir(), key, value) {
        eprintln!("PNeX Flow: cannot save the settings: {e}");
    }
}

/// Only the owner can read the file: it has the token of `adminAuth`.
fn write_item(dir: &Path, key: &str, value: Option<&str>) -> std::io::Result<()> {
    let mut all = settings(dir);
    match value {
        Some(value) => all.insert(key.to_owned(), value.into()),
        None => all.remove(key),
    };
    std::fs::create_dir_all(dir)?;
    let temporary = dir.join("settings.json.tmp");
    let _ = std::fs::remove_file(&temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(&temporary)?.write_all(Value::Object(all).to_string().as_bytes())?;
    std::fs::rename(temporary, dir.join("settings.json"))
}

/// The language of the system, such as `fr-FR`.
pub fn language() -> Option<String> {
    sys_locale::get_locale()
}

pub fn random_bytes<const N: usize>() -> Option<[u8; N]> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).ok()?;
    Some(bytes)
}

/// `Date.toLocaleString` of the two languages of the App.
pub fn date_text(time: DateTime<Local>, language: &str) -> String {
    let day = if language.starts_with("fr") { "%d/%m/%Y" } else { "%-m/%-d/%Y," };
    format!("{} {}", time.format(day), time_text(time, language))
}

/// `Date.toLocaleTimeString` of the two languages of the App.
pub fn time_text(time: DateTime<Local>, language: &str) -> String {
    time.format(if language.starts_with("fr") { "%H:%M:%S" } else { "%-I:%M:%S %p" }).to_string()
}

/// Opens a web page in the browser of the system.
pub fn open_url(url: &str) -> Result<(), String> {
    if !["http://", "https://", "mailto:"].iter().any(|scheme| url.starts_with(scheme)) {
        return Err(format!("not a web address: {url}"));
    }
    webbrowser::open(url).map_err(|e| e.to_string())
}

/// Opens a file or a directory in the program of the system for it.
#[cfg(feature = "desktop")]
pub fn open_path(path: &Path) {
    let program = match std::env::consts::OS {
        "windows" => "explorer",
        "macos" => "open",
        _ => "xdg-open",
    };
    let mut command = std::process::Command::new(program);
    command.arg(path);
    // The thread waits for the program, else it stays as a zombie process.
    std::thread::spawn(move || {
        if let Err(e) = command.status() {
            eprintln!("PNeX Flow: cannot start {program}: {e}");
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn server(texts: &[&str]) -> Result<Server, String> {
        parse_server(&texts.iter().map(|t| t.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_the_address_of_the_runtime() {
        let at = |port, root: &str| Ok(Server { port, root: root.to_owned() });
        assert_eq!(server(&[]), at(1888, ""));
        assert_eq!(server(&["[ui-host]\nport = 2000"]), at(2000, ""));
        assert_eq!(server(&["bind = \"0.0.0.0:2001\"\n[ui-host]\nport = 2000"]), at(2001, ""));
        assert_eq!(server(&["[ui-host]\nport = 2000", "[ui-host]\nport = 2002"]), at(2002, ""));
        assert_eq!(server(&["[web]\nhttpAdminRoot = \"red/\""]), at(1888, "/red"));
        assert_eq!(server(&["[web]\nhttpRoot = \"/all\""]), at(1888, "/all"));
        for wrong in [
            "bind = \"x\"",
            "[ui-host]\nport = 70000",
            "[ui-host]\nport = 0",
            "[web]\nhttpAdminRoot = false",
            "[web.https]\nkey = \"k\"",
            "[",
        ] {
            assert!(server(&[wrong]).is_err(), "{wrong}");
        }
    }

    #[test]
    fn keeps_the_settings() {
        let dir = std::env::temp_dir().join(format!("pnex-flow-ui-{}", std::process::id()));
        write_item(&dir, "a", Some("1")).unwrap();
        write_item(&dir, "b", Some("2")).unwrap();
        write_item(&dir, "a", None).unwrap();
        assert_eq!(Value::Object(settings(&dir)), serde_json::json!({"b": "2"}));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join("settings.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn writes_dates_as_the_browser() {
        let time = Local.with_ymd_and_hms(2026, 12, 3, 15, 4, 5).unwrap();
        assert_eq!(date_text(time, "en-US"), "12/3/2026, 3:04:05 PM");
        assert_eq!(date_text(time, "fr-FR"), "03/12/2026 15:04:05");
    }

    #[test]
    fn opens_web_pages_only() {
        assert!(open_url("file:///etc/passwd").is_err());
        assert!(open_url("javascript:alert(1)").is_err());
    }
}
