use std::time::{SystemTime, UNIX_EPOCH};

pub mod async_util;
pub mod exec;

#[allow(clippy::all)]
pub mod graph;

pub mod time;
pub mod topo;

pub fn generate_uid() -> u64 {
    let mut rng = rand::rng();
    let random_part: u64 = rand::RngCore::next_u64(&mut rng);
    let timestamp_part = SystemTime::now().duration_since(UNIX_EPOCH).expect("Time error!!!").as_nanos() as u64;

    timestamp_part ^ random_part
}

pub fn generate_str_uid() -> String {
    format!("{:016x}", generate_uid())
}

/// Create a new file that only its owner can read (upstream `flags: 'wx', mode: 0o600`). An old file
/// goes first, so a symbolic link is removed and not followed.
pub fn create_private_file(path: &std::path::Path) -> std::io::Result<std::fs::File> {
    if let Err(e) = std::fs::remove_file(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e);
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

/// Write a file through a temporary file and a rename, so a crash never leaves a part-written file.
/// Only the owner can read the file: it can hold tokens or credentials.
pub fn write_file_atomic(path: &std::path::Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    let mut file = create_private_file(&tmp)?;
    file.write_all(data)?;
    file.sync_all()?;
    std::fs::rename(&tmp, path)
}
