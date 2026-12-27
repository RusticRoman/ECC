use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

use ecc_gain::{
    append, append_capped, hooks_path, ledger_path, project_of, rates_for, read,
    recent_graph_query, record, session_id, tokens_of, write_path, Amount, Event, MAX_BYTES,
    SCHEMA,
};

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("ecc-gain-ledger")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir.canonicalize().unwrap()
}

fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
    let pairs: Vec<(String, String)> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn ev(tool: &str, kind: &str, session: &str, project: &str, ts: u64) -> Event {
    Event {
        v: SCHEMA,
        ts,
        tool: tool.into(),
        kind: kind.into(),
        project: project.into(),
        session_id: session.into(),
        measured: Amount {
            tokens: 12,
            us: 345,
            calls: 1,
        },
        tests: None,
        ok: true,
    }
}

fn read_all(path: &Path) -> (Vec<Event>, u64) {
    let mut events = Vec::new();
    let skipped = read(path, |e| events.push(e));
    (events, skipped)
}

fn line_of(e: &Event) -> String {
    serde_json::to_string(e).unwrap() + "\n"
}

#[test]
fn append_writes_one_line_mode_600() {
    let path = tmp("one_line").join("sub").join("gain.jsonl");
    let e = ev("graph", "callers", "s", "/p", 100);
    append(&path, &e).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert_eq!(text.lines().count(), 1);
    assert!(text.ends_with('\n'));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert_eq!(read_all(&path), (vec![e], 0));
}

#[test]
fn append_rotates_at_max_bytes() {
    let path = tmp("rotate").join("gain.jsonl");
    let old = vec![b'x'; (MAX_BYTES - 10) as usize];
    std::fs::write(&path, &old).unwrap();
    let e = ev("graph", "impact", "s", "/p", 1);
    append(&path, &e).unwrap();
    let rotated = PathBuf::from(format!("{}.1", path.display()));
    assert_eq!(std::fs::read(&rotated).unwrap(), old);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), line_of(&e));
}

#[test]
fn rotation_race_keeps_rotated_file() {
    let path = Arc::new(tmp("race").join("gain.jsonl"));
    let rotated = Arc::new(PathBuf::from(format!("{}.1", path.display())));
    let min = Arc::new(AtomicU64::new(u64::MAX));
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let (path, rotated, min) = (path.clone(), rotated.clone(), min.clone());
            std::thread::spawn(move || {
                for i in 0..2000 {
                    let e = ev("graph", &format!("k{t}-{i}"), "s", "/p", i);
                    append_capped(&path, &e, 4096).unwrap();
                    if let Ok(m) = std::fs::metadata(&*rotated) {
                        min.fetch_min(m.len(), Ordering::Relaxed);
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let min = min.load(Ordering::Relaxed);
    assert!(min != u64::MAX, "no rotation happened");
    assert!(min >= 4096 - 1024, "rotated file shrank to {min} bytes");
}

#[test]
fn concurrent_appends_stay_whole() {
    let path = Arc::new(tmp("concurrent").join("gain.jsonl"));
    let handles: Vec<_> = (0..8)
        .map(|t| {
            let path = path.clone();
            std::thread::spawn(move || {
                for i in 0..200 {
                    append(&path, &ev("hook", &format!("k{t}-{i}"), "s", "/p", i)).unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    let (events, skipped) = read_all(&path);
    assert_eq!(events.len(), 1600);
    assert_eq!(skipped, 0);
}

#[test]
fn read_skips_bad_lines() {
    let path = tmp("bad_lines").join("gain.jsonl");
    let (a, b) = (
        ev("graph", "a", "s", "/p", 1),
        ev("graph", "b", "s", "/p", 2),
    );
    std::fs::write(&path, line_of(&a) + "{\"ts\":\n" + &line_of(&b)).unwrap();
    assert_eq!(read_all(&path), (vec![a, b], 1));
}

#[test]
fn read_skips_unknown_version() {
    let path = tmp("version").join("gain.jsonl");
    let good = ev("graph", "a", "s", "/p", 1);
    let newer = Event {
        v: 2,
        ..ev("graph", "b", "s", "/p", 2)
    };
    std::fs::write(&path, line_of(&newer) + &line_of(&good)).unwrap();
    assert_eq!(read_all(&path), (vec![good], 1));
}

#[test]
fn read_takes_rotated_first() {
    let path = tmp("rotated_first").join("gain.jsonl");
    let (old, new) = (
        ev("graph", "old", "s", "/p", 1),
        ev("graph", "new", "s", "/p", 2),
    );
    std::fs::write(&path, line_of(&new)).unwrap();
    std::fs::write(format!("{}.1", path.display()), line_of(&old)).unwrap();
    assert_eq!(read_all(&path), (vec![old, new], 0));
    assert_eq!(read_all(&tmp("missing").join("gain.jsonl")), (vec![], 0));
}

#[test]
fn ledger_path_rules() {
    let expected = |home: &str| Some(Path::new(home).join(".claude/ecc/gain.jsonl"));
    assert_eq!(
        ledger_path(env(&[("ECC_GAIN_LEDGER", "/x/l.jsonl"), ("HOME", "/h")])),
        Some(PathBuf::from("/x/l.jsonl"))
    );
    assert_eq!(ledger_path(env(&[("HOME", "/h")])), expected("/h"));
    assert_eq!(ledger_path(env(&[("USERPROFILE", "/u")])), expected("/u"));
    assert_eq!(ledger_path(env(&[])), None);
    assert_eq!(
        ledger_path(env(&[("ECC_GAIN", "0"), ("HOME", "/h")])),
        expected("/h")
    );
}

#[test]
fn write_path_rules() {
    assert_eq!(write_path(env(&[("ECC_GAIN", "0"), ("HOME", "/h")])), None);
    assert_eq!(
        write_path(env(&[("ECC_GAIN", "0"), ("ECC_GAIN_LEDGER", "/x/l.jsonl")])),
        None
    );
    for pairs in [
        vec![("HOME", "/h")],
        vec![("ECC_GAIN", "1"), ("ECC_GAIN_LEDGER", "/x/l.jsonl")],
        vec![],
    ] {
        assert_eq!(write_path(env(&pairs)), ledger_path(env(&pairs)));
    }
}

#[test]
fn session_id_order() {
    let all = [
        ("ECC_SESSION_ID", "ecc"),
        ("CLAUDE_CODE_SESSION_ID", "code"),
        ("CLAUDE_SESSION_ID", "claude"),
    ];
    assert_eq!(session_id("payload", env(&all)), "payload");
    assert_eq!(session_id("", env(&all)), "ecc");
    assert_eq!(session_id("", env(&all[1..])), "code");
    assert_eq!(session_id("", env(&all[2..])), "claude");
    assert_eq!(session_id("", env(&[])), "");
}

#[test]
fn recent_graph_query_window() {
    let now = 10_000;
    let dir = tmp("window");
    let fresh = dir.join("fresh.jsonl");
    append(&fresh, &ev("graph", "callers", "s1", "/p", now - 599)).unwrap();
    append(&fresh, &ev("graph", "callers", "", "/p", now - 10)).unwrap();
    let old = dir.join("old.jsonl");
    append(&old, &ev("graph", "callers", "s1", "/p", now - 601)).unwrap();
    assert!(recent_graph_query(&fresh, "s1", "/p", now));
    assert!(!recent_graph_query(&old, "s1", "/p", now));
    assert!(!recent_graph_query(&fresh, "s2", "/p", now));
    assert!(!recent_graph_query(&fresh, "s1", "/q", now));
    assert!(!recent_graph_query(&fresh, "", "/p", now));
    assert!(!recent_graph_query(
        &dir.join("missing.jsonl"),
        "s1",
        "/p",
        now
    ));
}

#[test]
fn record_routes_hook_events() {
    let dir = tmp("routes");
    let ledger = dir.join("gain.jsonl");
    let get = env(&[
        ("ECC_GAIN", "1"),
        ("ECC_GAIN_LEDGER", ledger.to_str().unwrap()),
    ]);
    let hook = ev("hook", "pre:bash:dispatcher", "s", "/p", 1);
    let graph = ev("graph", "callers", "s", "/p", 2);
    record(&hook, &get).unwrap();
    record(&graph, &get).unwrap();
    assert_eq!(hooks_path(&ledger), dir.join("gain-hooks.jsonl"));
    assert_eq!(read_all(&hooks_path(&ledger)), (vec![hook.clone()], 0));
    assert_eq!(read_all(&ledger), (vec![graph.clone()], 0));

    let off = tmp("routes_off");
    let off_ledger = off.join("gain.jsonl");
    let get = env(&[
        ("ECC_GAIN", "0"),
        ("ECC_GAIN_LEDGER", off_ledger.to_str().unwrap()),
    ]);
    record(&hook, &get).unwrap();
    record(&graph, &get).unwrap();
    assert_eq!(std::fs::read_dir(&off).unwrap().count(), 0);
}

#[test]
fn record_error_is_one_stderr_line() {
    let dir = tmp("record_error");
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, "x").unwrap();
    let ledger = blocker.join("gain.jsonl");
    let get = env(&[
        ("ECC_GAIN", "1"),
        ("ECC_GAIN_LEDGER", ledger.to_str().unwrap()),
    ]);
    assert!(record(&ev("graph", "callers", "s", "/p", 1), &get).is_err());
    assert!(record(&ev("hook", "pre:bash:dispatcher", "s", "/p", 1), &get).is_err());
    assert!(blocker.is_file());
    assert!(!ledger.exists());
}

#[cfg(unix)]
#[test]
fn project_of_resolves_symlink() {
    let dir = tmp("symlink");
    let real = dir.join("real");
    std::fs::create_dir_all(real.join(".git")).unwrap();
    std::fs::create_dir_all(real.join("src")).unwrap();
    let link = dir.join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let want = real.to_string_lossy().into_owned();
    assert_eq!(project_of(&link.join("src")), want);
    assert_eq!(project_of(&real.join("src")), want);
}

#[test]
fn project_of_worktree_is_main_repo() {
    let dir = tmp("worktree");
    let main = dir.join("main");
    let admin = main.join(".git").join("worktrees").join("wt");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(admin.join("commondir"), "../..\n").unwrap();
    let wt = dir.join("wt");
    std::fs::create_dir_all(wt.join("src")).unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", admin.display())).unwrap();
    let want = main.to_string_lossy().into_owned();
    assert_eq!(project_of(&wt.join("src")), want);
    assert_eq!(project_of(&main), want);
}

#[test]
fn project_of_without_git_is_cwd() {
    let dir = std::env::temp_dir().join(format!("ecc-gain-nogit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a")).unwrap();
    let canon = dir.join("a").canonicalize().unwrap();
    let got = project_of(&dir.join("a"));
    let missing = dir.join("does-not-exist");
    let got_missing = project_of(&missing);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(got, canon.to_string_lossy());
    assert_eq!(got_missing, missing.to_string_lossy());
}

#[test]
fn tokens_of_divides_by_four() {
    assert_eq!(tokens_of(7), 1);
    assert_eq!(tokens_of(8), 2);
    assert_eq!(tokens_of(0), 0);
}

#[test]
fn rates_opus55_and_opus56() {
    for model in ["claude-opus-5-5", "claude-opus-5-6"] {
        let r = rates_for(model, false);
        assert_eq!(r.input, 4.00);
        assert_eq!(r.output, 20.0);
        assert_eq!(r.cache_write, 5.00);
        assert_eq!(r.cache_read, 0.20);
    }
    let r = rates_for("claude-sonnet-5-6", false);
    assert_eq!(r.input, 2.00);
    assert_eq!(r.output, 10.0);
    assert_eq!(r.cache_write, 2.50);
    assert_eq!(r.cache_read, 0.10);
}

#[test]
#[ignore]
fn append_p95_under_1ms() {
    let path = tmp("p95").join("gain.jsonl");
    let e = ev("hook", "pre:bash:dispatcher", "session", "/p", 1);
    let mut us: Vec<u128> = (0..1000)
        .map(|_| {
            let start = Instant::now();
            append(&path, &e).unwrap();
            start.elapsed().as_micros()
        })
        .collect();
    us.sort_unstable();
    let p95 = us[949];
    println!("p95 {p95} us");
    assert!(p95 < 1000, "p95 {p95} us");
}
