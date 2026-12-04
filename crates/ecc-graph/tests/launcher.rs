use std::path::Path;
use std::process::Command;

/// Launcher with no built binary prints the build hint on stderr and exits 0.
#[test]
fn launcher_without_binary_prints_hint_and_exits_zero() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ecc-graph-launcher");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../bin/ecc-graph");
    let launcher = dir.join("bin/ecc-graph");
    std::fs::copy(&src, &launcher).unwrap();
    let out = Command::new("sh")
        .arg(&launcher)
        .args(["defs", "cost"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "[ecc-graph] native binary missing; run: cargo build --release -p ecc-graph\n"
    );
}
