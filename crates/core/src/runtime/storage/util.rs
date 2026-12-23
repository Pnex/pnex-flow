//! Upstream `storage/localfilesystem/util.js`: the file helpers of the `localfilesystem` storage.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde_json::Value;

use crate::runtime::red_log;

/// Upstream `parseJSON`: `JSON.parse` that ignores a leading byte order mark.
pub fn parse_json(data: &str) -> serde_json::Result<Value> {
    serde_json::from_str(data.strip_prefix('\u{feff}').unwrap_or(data))
}

/// One lock for each path: the writes to one file run one after the other (upstream `writeFileLocks`).
static WRITE_LOCKS: LazyLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = LazyLock::new(Default::default);

/// The number of `fsync` calls of [`write_file`], for the spec of `should fsync the flows file`.
pub static FSYNC_CALLS: AtomicUsize = AtomicUsize::new(0);
/// When set, each `fsync` of [`write_file`] fails, for the spec of `should log fsync errors and continue`.
#[doc(hidden)]
pub static FAIL_FSYNC: AtomicBool = AtomicBool::new(false);

fn fsync(file: &std::fs::File) -> std::io::Result<()> {
    FSYNC_CALLS.fetch_add(1, Ordering::SeqCst);
    if FAIL_FSYNC.load(Ordering::SeqCst) {
        return Err(std::io::Error::other("fsync failed"));
    }
    file.sync_all()
}

/// Upstream `writeFile(path, content, backupPath)`: copy the file to `backup` when it exists,
/// write the content to `<path>.$$$`, flush it to disk, then rename it to `path`. A failed flush is
/// logged and the write goes on, as upstream. Only the owner can read the file and its backup.
pub fn write_file(path: &Path, content: &str, backup: Option<&Path>) -> std::io::Result<()> {
    let lock = WRITE_LOCKS.lock().expect("write locks").entry(path.to_owned()).or_default().clone();
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(backup) = backup
        && path.exists()
    {
        std::fs::copy(path, backup)?;
        // The copy has the mode of the source.
        #[cfg(unix)]
        std::fs::set_permissions(backup, std::os::unix::fs::PermissionsExt::from_mode(0o600))?;
        red_log::trace(format!("utils.writeFile - copied {} TO {}", path.display(), backup.display()));
    }
    if let Some(dir) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let mut temp = path.as_os_str().to_owned();
    temp.push(".$$$");
    let temp = PathBuf::from(temp);
    let fail = |path: &Path, e: &std::io::Error| {
        red_log::warn(format!("Flushing file {} to disk failed : {e}", path.display()));
    };
    {
        let mut file = crate::utils::create_private_file(&temp).inspect_err(|e| fail(&temp, e))?;
        file.write_all(content.as_bytes()).inspect_err(|e| fail(&temp, e))?;
        if let Err(e) = fsync(&file) {
            fail(&temp, &e);
        }
    }
    std::fs::rename(&temp, path).inspect_err(|e| fail(path, e))
}

/// Upstream `readFile(path, backupPath, emptyResponse, type)`: the JSON content of a file. An empty
/// file is replaced by its backup when the backup has content. A missing or invalid file gives
/// `empty`.
pub fn read_file(path: &Path, backup: &Path, empty: Value, kind: &str) -> Value {
    match std::fs::read_to_string(path) {
        Ok(data) if data.is_empty() => {
            red_log::warn(format!("Existing {kind} file is empty"));
            match std::fs::metadata(backup) {
                Ok(meta) if meta.len() > 0 => {
                    red_log::warn(format!("Restoring {kind} file backup : {}", backup.display()));
                    match std::fs::copy(backup, path) {
                        Ok(_) => read_file(path, backup, empty, kind),
                        Err(e) => {
                            red_log::warn(format!("Restoring {kind} file backup failed : {e}"));
                            Value::Array(vec![])
                        }
                    }
                }
                _ => empty,
            }
        }
        Ok(data) => parse_json(&data).unwrap_or_else(|_| {
            red_log::warn(format!("Existing {kind} file is not valid json"));
            empty
        }),
        Err(_) => {
            if kind == "flow" {
                red_log::info(format!("Creating new {kind} file"));
            }
            empty
        }
    }
}

/// Upstream `getBackupFilename`: `<dir>/.<name>.backup`.
pub fn backup_filename(path: &Path) -> PathBuf {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    path.with_file_name(format!(".{name}.backup"))
}

/// Write a JSON file of the user directory: a backup of the old file, and nothing with `readOnly`.
pub fn write_user_json(path: &Path, value: &Value, read_only: bool, pretty: bool) -> crate::Result<()> {
    if read_only {
        return Ok(());
    }
    let text = if pretty { to_json_pretty(value) } else { value.to_string() };
    Ok(write_file(path, &text, Some(&backup_filename(path)))?)
}

/// The credentials file of a flows file: `<dir>/<base>_cred<ext>`.
pub fn credentials_filename(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    path.with_file_name(format!("{stem}_cred{ext}"))
}

/// `JSON.stringify(value, null, 4)`.
pub fn to_json_pretty(value: &Value) -> String {
    let mut text = Vec::new();
    let mut ser =
        serde_json::Serializer::with_formatter(&mut text, serde_json::ser::PrettyFormatter::with_indent(b"    "));
    serde::Serialize::serialize(value, &mut ser).expect("JSON value");
    String::from_utf8(text).expect("UTF-8 JSON")
}

/// Node.js `path.join`: segments joined with the separator, then normalised (`.` and `..` resolved
/// lexically). An absolute segment after the first one does not replace the path, unlike
/// [`Path::join`].
pub fn node_join(base: &Path, rel: &str) -> PathBuf {
    let mut joined = base.as_os_str().to_owned();
    joined.push("/");
    joined.push(rel);
    normalize(Path::new(&joined))
}

/// Node.js `path.normalize`: resolve `.` and `..` without the file system.
pub fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match out.components().next_back() {
                Some(Component::Normal(_)) => {
                    out.pop();
                }
                Some(Component::RootDir | Component::Prefix(_)) => {}
                _ => out.push(".."),
            },
            other => out.push(other),
        }
    }
    out
}

/// Whether `path` is inside `dir` (upstream `!/^\.\./.test(path.relative(dir, path))`), both
/// normalised. `dir` itself counts as inside.
pub fn is_inside(dir: &Path, path: &Path) -> bool {
    normalize(path).starts_with(normalize(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_as_node() {
        assert_eq!(node_join(Path::new("/a/b"), "../c"), PathBuf::from("/a/c"));
        assert_eq!(node_join(Path::new("/a/b"), "/abs/x"), PathBuf::from("/a/b/abs/x"));
        assert!(!is_inside(Path::new("/p/x"), &node_join(Path::new("/p/x"), "../../e")));
        assert!(is_inside(Path::new("/p/x"), &node_join(Path::new("/p/x"), "a/../b")));
    }

    #[test]
    fn names_backup_and_credentials_files() {
        assert_eq!(backup_filename(Path::new("/a/flows.json")), PathBuf::from("/a/.flows.json.backup"));
        assert_eq!(credentials_filename(Path::new("/a/flows.json")), PathBuf::from("/a/flows_cred.json"));
    }
}
