// Ported from t3boat (https://github.com/paukraft/t3boat), MIT License,
// Copyright (c) 2026 Pau Kraft. See NOTICE in src-tauri/src/t3proxy.

//! Files the proxy keeps on this computer: written so only their owner can read them.

use anyhow::Result;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Atomic write of a file only its owner can read, never readable by others even briefly.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    write(path, bytes, false)
}

/// `write_private`, on the disk before it takes the place of the old file, so a power loss leaves
/// the old file or the new one. That is slow, so it is for a file that nothing can make again.
pub fn write_private_synced(path: &Path, bytes: &[u8]) -> Result<()> {
    write(path, bytes, true)
}

fn write(path: &Path, bytes: &[u8], synced: bool) -> Result<()> {
    use std::io::Write;
    std::fs::create_dir_all(path.parent().expect("path has a parent"))?;
    let tmp = path.with_extension("tmp");
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(&tmp)?;
    file.write_all(bytes)?;
    if synced {
        file.sync_all()?;
    }
    drop(file);
    std::fs::rename(&tmp, path)?;
    // The new name is on the disk once its folder is. Not every file system can do that, and the
    // file is in its place either way. Windows has no such call.
    #[cfg(unix)]
    if synced && let Some(dir) = path.parent() {
        let _ = std::fs::File::open(dir).and_then(|d| d.sync_all());
    }
    Ok(())
}

/// Removes everything in `dir` but `keep`, whatever an interrupted write left behind included.
pub fn sweep(dir: &Path, keep: &HashSet<PathBuf>) {
    let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
    for path in entries.map(|e| e.path()).filter(|p| !keep.contains(p)) {
        let _ = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
    }
}
