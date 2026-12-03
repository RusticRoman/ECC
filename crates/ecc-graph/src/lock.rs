use std::fs::{File, OpenOptions};
use std::io::{Seek, Write};
use std::os::fd::{AsRawFd, FromRawFd, RawFd};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::manifest::index_dir;

pub(crate) const LOCK_FD_ENV: &str = "ECC_GRAPH_LOCK_FD";

pub(crate) struct RebuildLock {
    file: File,
}

fn lock_path(git_root: &Path) -> PathBuf {
    index_dir(git_root).join("rebuild.lock")
}

fn try_flock(file: &File) -> std::io::Result<bool> {
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
        return Ok(true);
    }
    let err = std::io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
        Ok(false)
    } else {
        Err(err)
    }
}

fn set_cloexec(fd: RawFd, on: bool) -> bool {
    let flag = if on { libc::FD_CLOEXEC } else { 0 };
    unsafe { libc::fcntl(fd, libc::F_SETFD, flag) == 0 }
}

impl RebuildLock {
    pub(crate) fn try_take(git_root: &Path) -> std::io::Result<Option<RebuildLock>> {
        std::fs::create_dir_all(index_dir(git_root))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path(git_root))?;
        if !try_flock(&file)? {
            return Ok(None);
        }
        let mut lock = RebuildLock { file };
        lock.write_pid(std::process::id())?;
        Ok(Some(lock))
    }

    pub(crate) fn inherited(git_root: &Path) -> Option<RebuildLock> {
        let fd: RawFd = std::env::var(LOCK_FD_ENV).ok()?.parse().ok()?;
        let on_disk = std::fs::metadata(lock_path(git_root)).ok()?;
        let held = unsafe {
            let mut st: libc::stat = std::mem::zeroed();
            (libc::fstat(fd, &mut st) == 0).then_some(st)
        }?;
        if held.st_dev as u64 != on_disk.dev() || held.st_ino as u64 != on_disk.ino() {
            return None;
        }
        let file = unsafe { File::from_raw_fd(fd) };
        if !try_flock(&file).ok()? || !set_cloexec(fd, true) {
            return None;
        }
        let mut lock = RebuildLock { file };
        lock.write_pid(std::process::id()).ok()?;
        Some(lock)
    }

    pub(crate) fn holder(git_root: &Path) -> i32 {
        std::fs::read_to_string(lock_path(git_root))
            .ok()
            .and_then(|s| s.trim().parse().ok())
            .unwrap_or(0)
    }

    pub(crate) fn held_secs(git_root: &Path) -> u64 {
        std::fs::metadata(lock_path(git_root))
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .map_or(0, |d| d.as_secs())
    }

    pub(crate) fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }

    pub(crate) fn write_pid(&mut self, pid: u32) -> std::io::Result<()> {
        self.file.set_len(0)?;
        self.file.rewind()?;
        write!(self.file, "{pid}")
    }
}

pub(crate) fn keep_open_across_exec(fd: RawFd) -> std::io::Result<()> {
    if set_cloexec(fd, false) {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}
