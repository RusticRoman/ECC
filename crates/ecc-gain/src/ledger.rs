use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::{hooks_path, write_path, Event, GRAPH_WINDOW_SECS, MAX_BYTES, SCHEMA};

const TAIL_BYTES: u64 = 64 * 1024;

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn open_options() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o
}

fn size_of(path: &Path) -> u64 {
    fs::metadata(path).map_or(0, |m| m.len())
}

#[cfg(unix)]
fn rotate(path: &Path, add: u64, max_bytes: u64) -> io::Result<()> {
    let lock = open_options().open(with_suffix(path, ".lock"))?;
    lock.lock()?;
    if size_of(path) + add > max_bytes {
        fs::rename(path, with_suffix(path, ".1"))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn rotate(path: &Path, _add: u64, _max_bytes: u64) -> io::Result<()> {
    fs::rename(path, with_suffix(path, ".1"))
}

pub fn append(path: &Path, e: &Event) -> io::Result<()> {
    append_capped(path, e, MAX_BYTES)
}

pub fn append_capped(path: &Path, e: &Event, max_bytes: u64) -> io::Result<()> {
    let mut line = serde_json::to_string(e)?;
    line.push('\n');
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let add = line.len() as u64;
    if size_of(path) + add > max_bytes {
        rotate(path, add, max_bytes)?;
    }
    open_options().open(path)?.write_all(line.as_bytes())
}

pub fn record(e: &Event, get: impl Fn(&str) -> Option<String>) {
    let Some(path) = write_path(get) else {
        return;
    };
    let target = if e.tool == "hook" {
        hooks_path(&path)
    } else {
        path
    };
    if let Err(err) = append(&target, e) {
        let _ = writeln!(io::stderr(), "[ecc-gain] {err}");
    }
}

fn parse(line: &[u8]) -> Option<Event> {
    serde_json::from_slice::<Event>(line)
        .ok()
        .filter(|e| e.v == SCHEMA)
}

fn read_file(path: &Path, each: &mut impl FnMut(Event)) -> u64 {
    let Ok(file) = File::open(path) else {
        return 0;
    };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut skipped = 0;
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let line = buf.trim_ascii();
        if line.is_empty() {
            continue;
        }
        match parse(line) {
            Some(e) => each(e),
            None => skipped += 1,
        }
    }
    skipped
}

pub fn read(path: &Path, mut each: impl FnMut(Event)) -> u64 {
    read_file(&with_suffix(path, ".1"), &mut each) + read_file(path, &mut each)
}

pub fn recent_graph_query(ledger: &Path, session_id: &str, project: &str, now: u64) -> bool {
    if session_id.is_empty() {
        return false;
    }
    let Ok(mut file) = File::open(ledger) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let start = meta.len().saturating_sub(TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut tail = Vec::new();
    if file.read_to_end(&mut tail).is_err() {
        return false;
    }
    let mut lines = tail.split(|b| *b == b'\n');
    if start > 0 {
        lines.next();
    }
    lines.filter_map(parse).any(|e| {
        e.tool == "graph"
            && e.session_id == session_id
            && e.project == project
            && now.saturating_sub(e.ts) <= GRAPH_WINDOW_SECS
    })
}
