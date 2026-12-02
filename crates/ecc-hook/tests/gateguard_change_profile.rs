use ecc_hook::gateguard::change_profile::{
    language_for, profile_change, ChangeProfile, MAX_SIDE_BYTES, UNKNOWN_PROFILE,
};
use serde_json::json;
use std::time::Instant;

const BUILD_SLOWDOWN: f64 = if cfg!(debug_assertions) { 10.0 } else { 1.0 };

/// Supported extensions map to a language; others do not.
#[test]
fn supported_extensions_map_to_a_language_others_do_not() {
    assert_eq!(language_for(Some("a.js")), Some("js"), "{}", "a.js");
    assert_eq!(language_for(Some("a.mjs")), Some("js"), "{}", "a.mjs");
    assert_eq!(language_for(Some("a.cjs")), Some("js"), "{}", "a.cjs");
    assert_eq!(language_for(Some("a.jsx")), Some("js"), "{}", "a.jsx");
    assert_eq!(language_for(Some("a.ts")), Some("js"), "{}", "a.ts");
    assert_eq!(language_for(Some("a.tsx")), Some("js"), "{}", "a.tsx");
    assert_eq!(language_for(Some("a.mts")), Some("js"), "{}", "a.mts");
    assert_eq!(language_for(Some("a.cts")), Some("js"), "{}", "a.cts");
    assert_eq!(language_for(Some("a.py")), Some("python"), "{}", "a.py");
    assert_eq!(language_for(Some("a.pyi")), Some("python"), "{}", "a.pyi");
    assert_eq!(language_for(Some("a.go")), Some("go"), "{}", "a.go");
    assert_eq!(language_for(Some("a.rs")), Some("rust"), "{}", "a.rs");
    assert_eq!(language_for(Some("a.java")), Some("java"), "{}", "a.java");
    assert_eq!(language_for(Some("a.kt")), Some("kotlin"), "{}", "a.kt");
    assert_eq!(language_for(Some("a.kts")), Some("kotlin"), "{}", "a.kts");
    assert_eq!(language_for(Some("a.cs")), Some("csharp"), "{}", "a.cs");
    assert_eq!(language_for(Some("a.c")), Some("c"), "{}", "a.c");
    assert_eq!(language_for(Some("a.h")), Some("c"), "{}", "a.h");
    assert_eq!(language_for(Some("a.cc")), Some("cpp"), "{}", "a.cc");
    assert_eq!(language_for(Some("a.cpp")), Some("cpp"), "{}", "a.cpp");
    assert_eq!(language_for(Some("a.cxx")), Some("cpp"), "{}", "a.cxx");
    assert_eq!(language_for(Some("a.hpp")), Some("cpp"), "{}", "a.hpp");
    assert_eq!(language_for(Some("a.hh")), Some("cpp"), "{}", "a.hh");
    assert_eq!(
        language_for(Some("SRC\\A.PY")),
        Some("python"),
        "{}",
        "SRC\\A.PY"
    );
    assert_eq!(language_for(Some("a.sh")), Some("shell"), "{}", "a.sh");
    assert_eq!(language_for(Some("a.bash")), Some("shell"), "{}", "a.bash");
    assert_eq!(language_for(Some("a.zsh")), Some("shell"), "{}", "a.zsh");
    assert_eq!(
        language_for(Some("a.ps1")),
        Some("powershell"),
        "{}",
        "a.ps1"
    );
    assert_eq!(
        language_for(Some("a.psm1")),
        Some("powershell"),
        "{}",
        "a.psm1"
    );
    assert_eq!(language_for(Some("a.bat")), Some("batch"), "{}", "a.bat");
    assert_eq!(language_for(Some("a.cmd")), Some("batch"), "{}", "a.cmd");
    assert_eq!(language_for(Some("B.CMD")), Some("batch"), "{}", "B.CMD");
    assert_eq!(language_for(Some("a.rb")), None, "{}", "a.rb");
    assert_eq!(language_for(Some("a.fish")), None, "{}", "a.fish");
    assert_eq!(language_for(Some("a.psd1")), None, "{}", "a.psd1");
    assert_eq!(language_for(Some("Makefile")), None, "{}", "Makefile");
    assert_eq!(language_for(Some("a.mk")), None, "{}", "a.mk");
    assert_eq!(language_for(Some("a.yaml")), None, "{}", "a.yaml");
    assert_eq!(language_for(Some("a.md")), None, "{}", "a.md");
    assert_eq!(language_for(Some("a")), None, "{}", "a");
    assert_eq!(language_for(Some("a.swift")), None, "{}", "a.swift");
    assert_eq!(language_for(Some("")), None, "{}", "");
    assert_eq!(language_for(None), None, "{}", "null");
}

/// Unknown language, bad shapes, and over-bound input give the unknown profile.
#[test]
fn unknown_language_bad_shapes_and_over_bound_input_give_the_unknown_profile() {
    let p0 = profile_change(
        &json!({"filePath": "a.rb", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b"}], "fileText": "# a"}),
    );
    assert_eq!(p0, UNKNOWN_PROFILE, "{}", "case 0");
    let p1 = profile_change(
        &json!({"filePath": "Makefile", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b"}], "fileText": "# a"}),
    );
    assert_eq!(p1, UNKNOWN_PROFILE, "{}", "case 1");
    let p2 = profile_change(&json!({"filePath": "a.js", "tool": "Edit", "edits": []}));
    assert_eq!(p2, UNKNOWN_PROFILE, "{}", "case 2");
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": 1, "new_string": "x"}]}),
    );
    assert_eq!(p3, UNKNOWN_PROFILE, "{}", "case 3");
    let p4 = profile_change(&json!({"filePath": "a.js", "tool": "Edit", "edits": "nope"}));
    assert_eq!(p4, UNKNOWN_PROFILE, "{}", "case 4");
    let p5 = profile_change(&json!({"filePath": "a.js", "tool": "Write", "content": 42}));
    assert_eq!(p5, UNKNOWN_PROFILE, "{}", "case 5");
    let p6 = profile_change(&json!({"filePath": "a.js", "tool": "Read", "content": "x"}));
    assert_eq!(p6, UNKNOWN_PROFILE, "{}", "case 6");
    let p7 = profile_change(&json!(null));
    assert_eq!(p7, UNKNOWN_PROFILE, "{}", "case 7");
    let p8 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": (vec![json!({"old_string": "a", "new_string": "b"}); 65])}),
    );
    assert_eq!(p8, UNKNOWN_PROFILE, "{}", "case 8");
    let p9 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": ("x".repeat(65537)), "new_string": "// x"}], "fileText": ("x".repeat(65537))}),
    );
    assert_eq!(p9, UNKNOWN_PROFILE, "{}", "case 9");
    let p10 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// x", "new_string": ("x".repeat(65537))}], "fileText": "// x"}),
    );
    assert_eq!(p10, UNKNOWN_PROFILE, "{}", "case 10");
    let p11 = profile_change(
        &json!({"filePath": "a.js", "tool": "Write", "content": ("x".repeat(65537))}),
    );
    assert_eq!(p11, UNKNOWN_PROFILE, "{}", "case 11");
    let p12 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": ("\u{e9}".repeat(32769)), "new_string": "x"}], "fileText": ("\u{e9}".repeat(32769))}),
    );
    assert_eq!(p12, UNKNOWN_PROFILE, "{}", "case 12");
    assert_eq!(
        UNKNOWN_PROFILE,
        ChangeProfile {
            known: false,
            language: None,
            touches_public_surface: true,
            touches_data: true,
            trivial: false
        }
    );
}

/// A combined MultiEdit over the total bound is unknown.
#[test]
fn a_combined_multiedit_over_the_total_bound_is_unknown() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": ("y".repeat(65520)), "new_string": ("y".repeat(65520))}, {"old_string": ("y".repeat(65520)), "new_string": ("y".repeat(65520))}, {"old_string": ("y".repeat(65520)), "new_string": ("y".repeat(65520))}, {"old_string": ("y".repeat(65520)), "new_string": ("y".repeat(65520))}, {"old_string": ("y".repeat(65520)), "new_string": ("y".repeat(65520))}]}),
    );
    assert_eq!(p0, UNKNOWN_PROFILE);
}

/// JS/TS.
#[test]
fn js_ts() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "export function f(a) {", "new_string": "export function f(a, b) {"}], "fileText": "export function f(a) {"}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "const x = 1;", "new_string": "export const x = 1;"}], "fileText": "const x = 1;"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "module.exports = { a };", "new_string": "module.exports = { a, b };"}], "fileText": "module.exports = { a };"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "exports.a = a;", "new_string": "exports.a = b;"}], "fileText": "exports.a = a;"}),
    );
    assert!(p3.touches_public_surface);
    let p4 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  public run(): void {", "new_string": "  public run(x: number): void {"}], "fileText": "  public run(): void {"}),
    );
    assert!(p4.touches_public_surface);
    let p5 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "export default class A {}", "new_string": "export default class B {}"}], "fileText": "export default class A {}"}),
    );
    assert!(p5.touches_public_surface);
    let p6 = profile_change(
        &json!({"filePath": "types.d.ts", "tool": "Edit", "edits": [{"old_string": "type A = string;", "new_string": "type A = number;"}], "fileText": "type A = string;"}),
    );
    assert!(
        p6.touches_public_surface,
        "{}",
        "declaration files are all surface"
    );
}

/// JS/TS.
#[test]
fn js_ts_2() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  return a + 1;", "new_string": "  return a + 2;"}], "fileText": "  return a + 1;"}),
    );
    assert!(!p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const exported = 1;", "new_string": "const exported = 2;"}], "fileText": "const exported = 1;"}),
    );
    assert!(!p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "function exporter() {}", "new_string": "function exporter(a) {}"}], "fileText": "function exporter() {}"}),
    );
    assert!(!p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const publicKey = k;", "new_string": "const publicKey = j;"}], "fileText": "const publicKey = k;"}),
    );
    assert!(!p3.touches_public_surface);
}

/// Python.
#[test]
fn python() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "def load(path):", "new_string": "def load(path, strict):"}], "fileText": "def load(path):"}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    async def fetch(self):", "new_string": "    async def fetch(self, x):"}], "fileText": "    async def fetch(self):"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "class Loader:", "new_string": "class Loader(Base):"}], "fileText": "class Loader:"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    def __init__(self):", "new_string": "    def __init__(self, x):"}], "fileText": "    def __init__(self):"}),
    );
    assert!(p3.touches_public_surface);
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "__all__ = ['a']", "new_string": "__all__ = ['a', 'b']"}], "fileText": "__all__ = ['a']"}),
    );
    assert!(p4.touches_public_surface);
    let p5 = profile_change(
        &json!({"filePath": "pkg/__init__.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "x = 2"}], "fileText": "x = 1"}),
    );
    assert!(
        p5.touches_public_surface,
        "{}",
        "__init__.py is all surface"
    );
    let p6 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1\nLIMIT = 3", "new_string": "x = 1\nLIMIT = 4"}], "fileText": "x = 1\nLIMIT = 3"}),
    );
    assert!(p6.touches_public_surface, "{}", "module-level public name");
}

/// Python.
#[test]
fn python_2() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "BASE = \"https://a.test/#home\"", "new_string": "BASE = \"https://a.test/#admin\""}], "fileText": "BASE = \"https://a.test/#home\""}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "MAX_RETRIES = 3", "new_string": "MAX_RETRIES = 4"}], "fileText": "MAX_RETRIES = 3"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "TIMEOUT: float = 1.5", "new_string": "TIMEOUT: float = 2.5"}], "fileText": "TIMEOUT: float = 1.5"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1\nretries = 3", "new_string": "x = 1\nretries = 4"}], "fileText": "x = 1\nretries = 3"}),
    );
    assert!(
        p3.touches_public_surface,
        "{}",
        "public name after the first line"
    );
}

/// Python.
#[test]
fn python_3() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "_BASE = 1", "new_string": "_BASE = 2"}], "fileText": "_BASE = 1"}),
    );
    assert!(!p0.touches_public_surface, "{}", "private constant");
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    LIMIT = 3", "new_string": "    LIMIT = 4"}], "fileText": "    LIMIT = 3"}),
    );
    assert!(!p1.touches_public_surface, "{}", "indented");
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "result = compute(a)", "new_string": "result = compute(b)"}], "fileText": "result = compute(a)"}),
    );
    assert!(
        !p2.touches_public_surface,
        "{}",
        "first line may start mid-line"
    );
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "LIMIT == 3", "new_string": "LIMIT == 4"}], "fileText": "LIMIT == 3"}),
    );
    assert!(!p3.touches_public_surface, "{}", "comparison");
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "X1 = 1", "new_string": "X1 = 2"}], "fileText": "X1 = 1"}),
    );
    assert!(
        p4.touches_public_surface,
        "{}",
        "digits allowed after the first letter"
    );
}

/// Python.
#[test]
fn python_4() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "def _helper(a):", "new_string": "def _helper(a, b):"}], "fileText": "def _helper(a):"}),
    );
    assert!(!p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    return a + 1", "new_string": "    return a + 2"}], "fileText": "    return a + 1"}),
    );
    assert!(!p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    x = 1", "new_string": "    x = 2"}], "fileText": "    x = 1"}),
    );
    assert!(!p2.touches_public_surface, "{}", "indented assignment");
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1\n_limit = 3", "new_string": "x = 1\n_limit = 4"}], "fileText": "x = 1\n_limit = 3"}),
    );
    assert!(
        !p3.touches_public_surface,
        "{}",
        "module-level private name"
    );
}

/// Go.
#[test]
fn go() {
    let p0 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "func Load(p string) error {", "new_string": "func Load(p string, s bool) error {"}], "fileText": "func Load(p string) error {"}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "func (s *Store) Get(k string) {", "new_string": "func (s *Store) Get(k int) {"}], "fileText": "func (s *Store) Get(k string) {"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "type Config struct {", "new_string": "type Config struct { // x"}], "fileText": "type Config struct {"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "\tName string", "new_string": "\tName int"}], "fileText": "\tName string"}),
    );
    assert!(p3.touches_public_surface, "{}", "exported field");
    let p4 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "func load(p string) {", "new_string": "func load(p int) {"}], "fileText": "func load(p string) {"}),
    );
    assert!(!p4.touches_public_surface);
    let p5 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "func (s *store) get() {", "new_string": "func (s *store) get(k int) {"}], "fileText": "func (s *store) get() {"}),
    );
    assert!(!p5.touches_public_surface);
    let p6 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "\treturn x + 1", "new_string": "\treturn x + 2"}], "fileText": "\treturn x + 1"}),
    );
    assert!(!p6.touches_public_surface);
}

/// Rust.
#[test]
fn rust() {
    let p0 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "pub fn load() {", "new_string": "pub fn load(x: u8) {"}], "fileText": "pub fn load() {"}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "pub(crate) fn load() {", "new_string": "pub(crate) fn load(x: u8) {"}], "fileText": "pub(crate) fn load() {"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "impl Display for A {", "new_string": "impl Debug for A {"}], "fileText": "impl Display for A {"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "#[macro_export]\nmacro_rules! m {", "new_string": "#[macro_export]\nmacro_rules! n {"}], "fileText": "#[macro_export]\nmacro_rules! m {"}),
    );
    assert!(p3.touches_public_surface);
    let p4 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "fn load() {", "new_string": "fn load(x: u8) {"}], "fileText": "fn load() {"}),
    );
    assert!(!p4.touches_public_surface);
    let p5 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    x + 1", "new_string": "    x + 2"}], "fileText": "    x + 1"}),
    );
    assert!(!p5.touches_public_surface);
    let p6 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "let publish = 1;", "new_string": "let publish = 2;"}], "fileText": "let publish = 1;"}),
    );
    assert!(!p6.touches_public_surface);
}

/// Rust.
#[test]
fn rust_2() {
    let p0 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "#[derive(Clone)]", "new_string": "#[derive(Clone, Copy)]"}], "fileText": "#[derive(Clone)]"}),
    );
    assert!(p0.touches_public_surface);
    let p1 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "#[repr(C)]", "new_string": "#[repr(packed)]"}], "fileText": "#[repr(C)]"}),
    );
    assert!(p1.touches_public_surface);
    let p2 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "#[no_mangle]", "new_string": "#[export_name = \"f\"]"}], "fileText": "#[no_mangle]"}),
    );
    assert!(p2.touches_public_surface);
    let p3 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "extern \"C\" fn f() {}", "new_string": "extern \"C\" fn f(x: i32) {}"}], "fileText": "extern \"C\" fn f() {}"}),
    );
    assert!(p3.touches_public_surface);
    let p4 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "#[inline]", "new_string": "#[inline(always)]"}], "fileText": "#[inline]"}),
    );
    assert!(!p4.touches_public_surface);
}

/// Members of exported containers touch the surface when the file shows the container.
#[test]
fn members_of_exported_containers_touch_the_surface_when_the_file_shows_the_container() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  format,\n", "new_string": ""}], "fileText": "module.exports = {\n  parse,\n  format,\n};\n"}),
    );
    assert!(p0.touches_public_surface, "{}", "a.js: \"  format,\\n\"");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  retries: 3,", "new_string": "  retries: 5,"}], "fileText": "exports.defaults = {\n  retries: 3,\n};\n"}),
    );
    assert!(p1.touches_public_surface, "{}", "a.js: \"  retries: 3,\"");
    let p2 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  timeout: number;", "new_string": "  timeout?: number;"}], "fileText": "export interface Options {\n  timeout: number;\n}\n"}),
    );
    assert!(
        p2.touches_public_surface,
        "{}",
        "a.ts: \"  timeout: number;\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  Green,\n", "new_string": ""}], "fileText": "export enum Color {\n  Red,\n  Green,\n}\n"}),
    );
    assert!(p3.touches_public_surface, "{}", "a.ts: \"  Green,\\n\"");
    let p4 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  | \"b\";", "new_string": "  | \"c\";"}], "fileText": "export type Mode =\n  | \"a\"\n  | \"b\";\n"}),
    );
    assert!(p4.touches_public_surface, "{}", "a.ts: \"  | \\\"b\\\";\"");
    let p5 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  const x: number;", "new_string": "  const x: string;"}], "fileText": "export declare namespace N {\n  const x: number;\n}\n"}),
    );
    assert!(
        p5.touches_public_surface,
        "{}",
        "a.ts: \"  const x: number;\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  retries: 3,", "new_string": "  retries: 5,"}], "fileText": "export const defaults = {\n  retries: 3,\n};\n"}),
    );
    assert!(p6.touches_public_surface, "{}", "a.js: \"  retries: 3,\"");
    let p7 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  format,\n", "new_string": ""}], "fileText": "export {\n  parse,\n  format,\n};\n"}),
    );
    assert!(p7.touches_public_surface, "{}", "a.js: \"  format,\\n\"");
    let p8 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  get(path: string) {", "new_string": "  get(path: string, opts?: object) {"}], "fileText": "export class Client {\n  constructor(private url: string) {}\n\n  get(path: string) {\n    return 1;\n  }\n}\n"}),
    );
    assert!(
        p8.touches_public_surface,
        "{}",
        "a.ts: \"  get(path: string) {\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "  static retries = 3;", "new_string": "  static retries = 5;"}], "fileText": "export default class Client {\n  static retries = 3;\n}\n"}),
    );
    assert!(
        p9.touches_public_surface,
        "{}",
        "a.ts: \"  static retries = 3;\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    \"b\",\n", "new_string": ""}], "fileText": "__all__ = [\n    \"a\",\n    \"b\",\n]\n"}),
    );
    assert!(
        p10.touches_public_surface,
        "{}",
        "a.py: \"    \\\"b\\\",\\n\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    timeout: int = 5", "new_string": "    timeout: float = 5.0"}], "fileText": "@dataclass\nclass Options:\n    timeout: int = 5\n"}),
    );
    assert!(
        p11.touches_public_surface,
        "{}",
        "a.py: \"    timeout: int = 5\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    retries = 3", "new_string": "    retries = 5"}], "fileText": "class Options:\n    \"\"\"Doc.\"\"\"\n    retries = 3\n"}),
    );
    assert!(
        p12.touches_public_surface,
        "{}",
        "a.py: \"    retries = 3\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    B,\n", "new_string": ""}], "fileText": "pub enum E {\n    A,\n    B,\n}\n"}),
    );
    assert!(p13.touches_public_surface, "{}", "a.rs: \"    B,\\n\"");
    let p14 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    a: u8,", "new_string": "    a: u16,"}], "fileText": "pub struct S {\n    a: u8,\n}\n"}),
    );
    assert!(p14.touches_public_surface, "{}", "a.rs: \"    a: u8,\"");
    let p15 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    fn f(&self);", "new_string": "    fn f(&self, x: u8);"}], "fileText": "pub trait T {\n    fn f(&self);\n}\n"}),
    );
    assert!(
        p15.touches_public_surface,
        "{}",
        "a.rs: \"    fn f(&self);\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    b,\n", "new_string": ""}], "fileText": "pub use crate::{\n    a,\n    b,\n};\n"}),
    );
    assert!(p16.touches_public_surface, "{}", "a.rs: \"    b,\\n\"");
    let p17 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  return 1;", "new_string": "  return 2;"}], "fileText": "export function f() {\n  return 1;\n}\n"}),
    );
    assert!(!p17.touches_public_surface, "{}", "a.js: \"  return 1;\"");
    let p18 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  return 1;", "new_string": "  return 2;"}], "fileText": "export const handler = async (req) => {\n  return 1;\n};\n"}),
    );
    assert!(!p18.touches_public_surface, "{}", "a.js: \"  return 1;\"");
    let p19 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  return x;", "new_string": "  return x + 1;"}], "fileText": "module.exports = function (x) {\n  return x;\n};\n"}),
    );
    assert!(!p19.touches_public_surface, "{}", "a.js: \"  return x;\"");
    let p20 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "    return 1;", "new_string": "    return 2;"}], "fileText": "export class Client {\n  get(path: string) {\n    return 1;\n  }\n}\n"}),
    );
    assert!(!p20.touches_public_surface, "{}", "a.ts: \"    return 1;\"");
    let p21 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  return 1;", "new_string": "  return 2;"}], "fileText": "function local() {\n  return 1;\n}\nmodule.exports = { local };\n"}),
    );
    assert!(!p21.touches_public_surface, "{}", "a.js: \"  return 1;\"");
    let p22 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "        x = 1", "new_string": "        x = 2"}], "fileText": "class Options:\n    def run(self):\n        x = 1\n"}),
    );
    assert!(!p22.touches_public_surface, "{}", "a.py: \"        x = 1\"");
    let p23 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    x = 1", "new_string": "    x = 2"}], "fileText": "class _Private:\n    x = 1\n"}),
    );
    assert!(!p23.touches_public_surface, "{}", "a.py: \"    x = 1\"");
    let p24 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "    x = 1", "new_string": "    x = 2"}], "fileText": "def f():\n    x = 1\n"}),
    );
    assert!(!p24.touches_public_surface, "{}", "a.py: \"    x = 1\"");
    let p25 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "    x();", "new_string": "    y();"}], "fileText": "pub struct S {\n    a: u8,\n}\n\nfn f() {\n    x();\n}\n"}),
    );
    assert!(!p25.touches_public_surface, "{}", "a.rs: \"    x();\"");
    let p26 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "        x();", "new_string": "        y();"}], "fileText": "impl S {\n    fn helper(&self) {\n        x();\n    }\n}\n"}),
    );
    assert!(!p26.touches_public_surface, "{}", "a.rs: \"        x();\"");
}

/// Java, Kotlin, C#, C and C++ always count as touching the surface.
#[test]
fn java_kotlin_c_c_and_c_always_count_as_touching_the_surface() {
    let p0 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "x = 1;", "new_string": "x = 2;"}], "fileText": "x = 1;"}),
    );
    assert!(p0.known, "{}", "a.java");
    assert!(p0.touches_public_surface, "{}", "a.java");
    let p1 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "x = 1;", "new_string": "x = 2;"}], "fileText": "x = 1;"}),
    );
    assert!(p1.known, "{}", "a.kt");
    assert!(p1.touches_public_surface, "{}", "a.kt");
    let p2 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "x = 1;", "new_string": "x = 2;"}], "fileText": "x = 1;"}),
    );
    assert!(p2.known, "{}", "a.cs");
    assert!(p2.touches_public_surface, "{}", "a.cs");
    let p3 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "x = 1;", "new_string": "x = 2;"}], "fileText": "x = 1;"}),
    );
    assert!(p3.known, "{}", "a.c");
    assert!(p3.touches_public_surface, "{}", "a.c");
    let p4 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "x = 1;", "new_string": "x = 2;"}], "fileText": "x = 1;"}),
    );
    assert!(p4.known, "{}", "a.cpp");
    assert!(p4.touches_public_surface, "{}", "a.cpp");
}

/// Write always touches the surface.
#[test]
fn write_always_touches_the_surface() {
    let p0 =
        profile_change(&json!({"filePath": "a.js", "tool": "Write", "content": "const x = 1;\n"}));
    assert!(p0.known);
    assert!(p0.touches_public_surface);
    assert!(!p0.trivial);
}

/// Shell.
#[test]
fn shell() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "deploy() {", "new_string": "deploy() {\n  set -e"}], "fileText": "deploy() {"}),
    );
    assert!(p0.touches_public_surface, "{}", "a.sh: deploy() {");
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "function deploy {", "new_string": "function deploy_all {"}], "fileText": "function deploy {"}),
    );
    assert!(p1.touches_public_surface, "{}", "a.sh: function deploy {");
    let p2 = profile_change(
        &json!({"filePath": "a.bash", "tool": "Edit", "edits": [{"old_string": "function deploy() {", "new_string": "function deploy(){"}], "fileText": "function deploy() {"}),
    );
    assert!(
        p2.touches_public_surface,
        "{}",
        "a.bash: function deploy() {"
    );
    let p3 = profile_change(
        &json!({"filePath": "a.zsh", "tool": "Edit", "edits": [{"old_string": "my-helper () {", "new_string": "my-helper () { :"}], "fileText": "my-helper () {"}),
    );
    assert!(p3.touches_public_surface, "{}", "a.zsh: my-helper () {");
    let p4 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "export PATH=\"$HOME/bin:$PATH\"", "new_string": "export PATH=\"$HOME/.local/bin:$PATH\""}], "fileText": "export PATH=\"$HOME/bin:$PATH\""}),
    );
    assert!(
        p4.touches_public_surface,
        "{}",
        "a.sh: export PATH=\"$HOME/bin:$PATH\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "declare -x MODE=a", "new_string": "declare -x MODE=b"}], "fileText": "declare -x MODE=a"}),
    );
    assert!(p5.touches_public_surface, "{}", "a.sh: declare -x MODE=a");
    let p6 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "function Get-Item2 {", "new_string": "function Get-Item2 { param($x)"}], "fileText": "function Get-Item2 {"}),
    );
    assert!(
        p6.touches_public_surface,
        "{}",
        "a.ps1: function Get-Item2 {"
    );
    let p7 = profile_change(
        &json!({"filePath": "a.psm1", "tool": "Edit", "edits": [{"old_string": "Export-ModuleMember -Function Get-A", "new_string": "Export-ModuleMember -Function Get-A, Get-B"}], "fileText": "Export-ModuleMember -Function Get-A"}),
    );
    assert!(
        p7.touches_public_surface,
        "{}",
        "a.psm1: Export-ModuleMember -Function Get-A"
    );
    let p8 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "param([string]$Path)", "new_string": "param([string]$Path, [switch]$Force)"}], "fileText": "param([string]$Path)"}),
    );
    assert!(
        p8.touches_public_surface,
        "{}",
        "a.ps1: param([string]$Path)"
    );
    let p9 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "[CmdletBinding()]", "new_string": "[CmdletBinding(SupportsShouldProcess)]"}], "fileText": "[CmdletBinding()]"}),
    );
    assert!(p9.touches_public_surface, "{}", "a.ps1: [CmdletBinding()]");
    let p10 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "FILTER Only-Odd { }", "new_string": "FILTER Only-Odd { $_ }"}], "fileText": "FILTER Only-Odd { }"}),
    );
    assert!(
        p10.touches_public_surface,
        "{}",
        "a.ps1: FILTER Only-Odd { }"
    );
    let p11 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "set X=1", "new_string": "set X=2"}], "fileText": "set X=1"}),
    );
    assert!(p11.touches_public_surface, "{}", "a.bat: set X=1");
}

/// Shell.
#[test]
fn shell_2() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "  echo \"building\"", "new_string": "  echo \"building all\""}], "fileText": "  echo \"building\""}),
    );
    assert!(
        !p0.touches_public_surface,
        "{}",
        "a.sh:   echo \"building\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "  local dir=$1", "new_string": "  local dir=$2"}], "fileText": "  local dir=$1"}),
    );
    assert!(!p1.touches_public_surface, "{}", "a.sh:   local dir=$1");
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "count=1", "new_string": "count=2"}], "fileText": "count=1"}),
    );
    assert!(!p2.touches_public_surface, "{}", "a.sh: count=1");
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "  exporter --run", "new_string": "  exporter --run --fast"}], "fileText": "  exporter --run"}),
    );
    assert!(!p3.touches_public_surface, "{}", "a.sh:   exporter --run");
    let p4 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "  Write-Output $x", "new_string": "  Write-Output $y"}], "fileText": "  Write-Output $x"}),
    );
    assert!(!p4.touches_public_surface, "{}", "a.ps1:   Write-Output $x");
    let p5 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "  $functionName = 1", "new_string": "  $functionName = 2"}], "fileText": "  $functionName = 1"}),
    );
    assert!(
        !p5.touches_public_surface,
        "{}",
        "a.ps1:   $functionName = 1"
    );
}

/// Shell.
#[test]
fn shell_3() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "echo \"$line\" >> \"$OUT\""}], "fileText": "x=1"}),
    );
    assert!(p0.touches_data, "{}", "a.sh: echo \"$line\" >> \"$OUT\"");
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "sort < input.txt"}], "fileText": "x=1"}),
    );
    assert!(p1.touches_data, "{}", "a.sh: sort < input.txt");
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "cmd &> run.log"}], "fileText": "x=1"}),
    );
    assert!(p2.touches_data, "{}", "a.sh: cmd &> run.log");
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "curl -s \"$URL\""}], "fileText": "x=1"}),
    );
    assert!(p3.touches_data, "{}", "a.sh: curl -s \"$URL\"");
    let p4 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "wget -q \"$URL\""}], "fileText": "x=1"}),
    );
    assert!(p4.touches_data, "{}", "a.sh: wget -q \"$URL\"");
    let p5 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "jq -r '.items[]'"}], "fileText": "x=1"}),
    );
    assert!(p5.touches_data, "{}", "a.sh: jq -r '.items[]'");
    let p6 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "cut -d, -f2 report.csv"}], "fileText": "x=1"}),
    );
    assert!(p6.touches_data, "{}", "a.sh: cut -d, -f2 report.csv");
    let p7 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "$r = Invoke-RestMethod $u"}], "fileText": "x=1"}),
    );
    assert!(p7.touches_data, "{}", "a.ps1: $r = Invoke-RestMethod $u");
    let p8 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "Get-Content $p | Out-File out.txt"}], "fileText": "x=1"}),
    );
    assert!(
        p8.touches_data,
        "{}",
        "a.ps1: Get-Content $p | Out-File out.txt"
    );
    let p9 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "Import-Csv rows.csv"}], "fileText": "x=1"}),
    );
    assert!(p9.touches_data, "{}", "a.ps1: Import-Csv rows.csv");
    let p10 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "Set-Content -Path $p -Value $v"}], "fileText": "x=1"}),
    );
    assert!(
        p10.touches_data,
        "{}",
        "a.ps1: Set-Content -Path $p -Value $v"
    );
    let p11 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "type a.txt > b.txt"}], "fileText": "x=1"}),
    );
    assert!(p11.touches_data, "{}", "a.bat: type a.txt > b.txt");
}

/// Shell.
#[test]
fn shell_4() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "make build 2>&1"}], "fileText": "x=1"}),
    );
    assert!(!p0.touches_data, "{}", "a.sh: make build 2>&1");
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "command -v git >/dev/null 2>&1"}], "fileText": "x=1"}),
    );
    assert!(
        !p1.touches_data,
        "{}",
        "a.sh: command -v git >/dev/null 2>&1"
    );
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "echo \"done\" >&2"}], "fileText": "x=1"}),
    );
    assert!(!p2.touches_data, "{}", "a.sh: echo \"done\" >&2");
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "if [ \"$a\" -gt 1 ]; then echo hi; fi"}], "fileText": "x=1"}),
    );
    assert!(
        !p3.touches_data,
        "{}",
        "a.sh: if [ \"$a\" -gt 1 ]; then echo hi; fi"
    );
    let p4 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "git fetch > $null"}], "fileText": "x=1"}),
    );
    assert!(!p4.touches_data, "{}", "a.ps1: git fetch > $null");
    let p5 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "Write-Output ($a -gt 1)"}], "fileText": "x=1"}),
    );
    assert!(!p5.touches_data, "{}", "a.ps1: Write-Output ($a -gt 1)");
    let p6 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "x=1", "new_string": "del tmp >nul 2>&1"}], "fileText": "x=1"}),
    );
    assert!(!p6.touches_data, "{}", "a.bat: del tmp >nul 2>&1");
}

/// Shell.
#[test]
fn shell_5() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# build\n", "new_string": "# Build all targets.\n"}], "fileText": "# build\n"}),
    );
    assert!(
        p0.trivial,
        "{}",
        "a.sh: \"# build\\n\" -> \"# Build all targets.\\n\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "make all  # old", "new_string": "make all  # new"}], "fileText": "make all  # old"}),
    );
    assert!(
        p1.trivial,
        "{}",
        "a.sh: \"make all  # old\" -> \"make all  # new\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "make   all", "new_string": "make all"}], "fileText": "make   all"}),
    );
    assert!(p2.trivial, "{}", "a.sh: \"make   all\" -> \"make all\"");
    let p3 = profile_change(
        &json!({"filePath": "a.bash", "tool": "Edit", "edits": [{"old_string": "n=${#arr[@]} # old", "new_string": "n=${#arr[@]} # new"}], "fileText": "n=${#arr[@]} # old"}),
    );
    assert!(
        p3.trivial,
        "{}",
        "a.bash: \"n=${#arr[@]} # old\" -> \"n=${#arr[@]} # new\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"$#\" ; # old", "new_string": "echo \"$#\" ; # new"}], "fileText": "echo \"$#\" ; # old"}),
    );
    assert!(
        p4.trivial,
        "{}",
        "a.sh: \"echo \\\"$#\\\" ; # old\" -> \"echo \\\"$#\\\" ; # new\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"${name}\" # old", "new_string": "echo \"${name}\" # new"}], "fileText": "echo \"${name}\" # old"}),
    );
    assert!(
        p5.trivial,
        "{}",
        "a.sh: \"echo \\\"${name}\\\" # old\" -> \"echo \\\"${name}\\\" # new\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.zsh", "tool": "Edit", "edits": [{"old_string": "if true; then\n  x\nfi", "new_string": "if true; then\n    x\nfi"}], "fileText": "if true; then\n  x\nfi"}),
    );
    assert!(
        p6.trivial,
        "{}",
        "a.zsh: \"if true; then\\n  x\\nfi\" -> \"if true; then\\n    x\\nfi\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# old\nGet-Item a", "new_string": "# new\nGet-Item a"}], "fileText": "# old\nGet-Item a"}),
    );
    assert!(
        p7.trivial,
        "{}",
        "a.ps1: \"# old\\nGet-Item a\" -> \"# new\\nGet-Item a\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "<# old\nhelp #>\nGet-Item a", "new_string": "<# new\nhelp #>\nGet-Item a"}], "fileText": "<# old\nhelp #>\nGet-Item a"}),
    );
    assert!(
        p8.trivial,
        "{}",
        "a.ps1: \"<# old\\nhelp #>\\nGet-Item a\" -> \"<# new\\nhelp #>\\nGet-Item a\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output 'a''b' # old", "new_string": "Write-Output 'a''b' # new"}], "fileText": "Write-Output 'a''b' # old"}),
    );
    assert!(
        p9.trivial,
        "{}",
        "a.ps1: \"Write-Output 'a''b' # old\" -> \"Write-Output 'a''b' # new\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM old\necho a", "new_string": "REM new\necho a"}], "fileText": "REM old\necho a"}),
    );
    assert!(
        p10.trivial,
        "{}",
        "a.bat: \"REM old\\necho a\" -> \"REM new\\necho a\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.cmd", "tool": "Edit", "edits": [{"old_string": "@rem old\necho a", "new_string": "@REM new\necho a"}], "fileText": "@rem old\necho a"}),
    );
    assert!(
        p11.trivial,
        "{}",
        "a.cmd: \"@rem old\\necho a\" -> \"@REM new\\necho a\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "echo a\n\necho b", "new_string": "echo a\necho b"}], "fileText": "echo a\n\necho b"}),
    );
    assert!(
        p12.trivial,
        "{}",
        "a.bat: \"echo a\\n\\necho b\" -> \"echo a\\necho b\""
    );
}

/// Shell.
#[test]
fn shell_6() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"a # b\"", "new_string": "echo \"a # c\""}], "fileText": "echo \"a # b\""}),
    );
    assert!(
        !p0.trivial,
        "{}",
        "a.sh: \"echo \\\"a # b\\\"\" -> \"echo \\\"a # c\\\"\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo 'a # b'", "new_string": "echo 'a # c'"}], "fileText": "echo 'a # b'"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.sh: \"echo 'a # b'\" -> \"echo 'a # c'\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a#b", "new_string": "echo a#c"}], "fileText": "echo a#b"}),
    );
    assert!(!p2.trivial, "{}", "a.sh: \"echo a#b\" -> \"echo a#c\"");
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "x=#old", "new_string": "x=#new"}], "fileText": "x=#old"}),
    );
    assert!(!p3.trivial, "{}", "a.sh: \"x=#old\" -> \"x=#new\"");
    let p4 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "cat <<EOF\n# a\nEOF", "new_string": "cat <<EOF\n# b\nEOF"}], "fileText": "cat <<EOF\n# a\nEOF"}),
    );
    assert!(
        !p4.trivial,
        "{}",
        "a.sh: \"cat <<EOF\\n# a\\nEOF\" -> \"cat <<EOF\\n# b\\nEOF\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "cat <<-EOF\n\t# a\n\tEOF", "new_string": "cat <<-EOF\n\t# b\n\tEOF"}], "fileText": "cat <<-EOF\n\t# a\n\tEOF"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.sh: \"cat <<-EOF\\n\\t# a\\n\\tEOF\" -> \"cat <<-EOF\\n\\t# b\\n\\tEOF\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "cat <<'EOF'\n# a\nEOF", "new_string": "cat <<'EOF'\n# b\nEOF"}], "fileText": "cat <<'EOF'\n# a\nEOF"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.sh: \"cat <<'EOF'\\n# a\\nEOF\" -> \"cat <<'EOF'\\n# b\\nEOF\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.bash", "tool": "Edit", "edits": [{"old_string": "grep x <<< \"# a\"", "new_string": "grep x <<< \"# b\""}], "fileText": "grep x <<< \"# a\""}),
    );
    assert!(
        !p7.trivial,
        "{}",
        "a.bash: \"grep x <<< \\\"# a\\\"\" -> \"grep x <<< \\\"# b\\\"\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"$(printf \" #a\")\"", "new_string": "echo \"$(printf \" #b\")\""}], "fileText": "echo \"$(printf \" #a\")\""}),
    );
    assert!(
        !p8.trivial,
        "{}",
        "a.sh: \"echo \\\"$(printf \\\" #a\\\")\\\"\" -> \"echo \\\"$(printf \\\" #b\\\")\\\"\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"${x:-\" #a\"}\"", "new_string": "echo \"${x:-\" #b\"}\""}], "fileText": "echo \"${x:-\" #a\"}\""}),
    );
    assert!(
        !p9.trivial,
        "{}",
        "a.sh: \"echo \\\"${x:-\\\" #a\\\"}\\\"\" -> \"echo \\\"${x:-\\\" #b\\\"}\\\"\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo `echo #a`", "new_string": "echo `echo #b`"}], "fileText": "echo `echo #a`"}),
    );
    assert!(
        !p10.trivial,
        "{}",
        "a.sh: \"echo `echo #a`\" -> \"echo `echo #b`\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.bash", "tool": "Edit", "edits": [{"old_string": "echo $'it\\'s' # a", "new_string": "echo $'it\\'s' # b"}], "fileText": "echo $'it\\'s' # a"}),
    );
    assert!(
        !p11.trivial,
        "{}",
        "a.bash: \"echo $'it\\\\'s' # a\" -> \"echo $'it\\\\'s' # b\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo 'a\\' '  x  '", "new_string": "echo 'a\\' ' x '"}], "fileText": "echo 'a\\' '  x  '"}),
    );
    assert!(
        !p12.trivial,
        "{}",
        "a.sh: \"echo 'a\\\\' '  x  '\" -> \"echo 'a\\\\' ' x '\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a\\  b", "new_string": "echo a\\ b"}], "fileText": "echo a\\  b"}),
    );
    assert!(
        !p13.trivial,
        "{}",
        "a.sh: \"echo a\\\\  b\" -> \"echo a\\\\ b\""
    );
    let p14 = profile_change(
        &json!({"filePath": "a.zsh", "tool": "Edit", "edits": [{"old_string": "print -l *(#q.) # a", "new_string": "print -l *(#q.) # b"}], "fileText": "print -l *(#q.) # a"}),
    );
    assert!(
        !p14.trivial,
        "{}",
        "a.zsh: \"print -l *(#q.) # a\" -> \"print -l *(#q.) # b\""
    );
    let p15 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo \"multi\n# a\"", "new_string": "echo \"multi\n# b\""}], "fileText": "echo \"multi\n# a\""}),
    );
    assert!(
        !p15.trivial,
        "{}",
        "a.sh: \"echo \\\"multi\\n# a\\\"\" -> \"echo \\\"multi\\n# b\\\"\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output \"a # b\"", "new_string": "Write-Output \"a # c\""}], "fileText": "Write-Output \"a # b\""}),
    );
    assert!(
        !p16.trivial,
        "{}",
        "a.ps1: \"Write-Output \\\"a # b\\\"\" -> \"Write-Output \\\"a # c\\\"\""
    );
    let p17 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output 'a # b'", "new_string": "Write-Output 'a # c'"}], "fileText": "Write-Output 'a # b'"}),
    );
    assert!(
        !p17.trivial,
        "{}",
        "a.ps1: \"Write-Output 'a # b'\" -> \"Write-Output 'a # c'\""
    );
    let p18 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output a#b", "new_string": "Write-Output a#c"}], "fileText": "Write-Output a#b"}),
    );
    assert!(
        !p18.trivial,
        "{}",
        "a.ps1: \"Write-Output a#b\" -> \"Write-Output a#c\""
    );
    let p19 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "$s = @\"\n# a\n\"@", "new_string": "$s = @\"\n# b\n\"@"}], "fileText": "$s = @\"\n# a\n\"@"}),
    );
    assert!(
        !p19.trivial,
        "{}",
        "a.ps1: \"$s = @\\\"\\n# a\\n\\\"@\" -> \"$s = @\\\"\\n# b\\n\\\"@\""
    );
    let p20 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "$s = @'\n# a\n'@", "new_string": "$s = @'\n# b\n'@"}], "fileText": "$s = @'\n# a\n'@"}),
    );
    assert!(
        !p20.trivial,
        "{}",
        "a.ps1: \"$s = @'\\n# a\\n'@\" -> \"$s = @'\\n# b\\n'@\""
    );
    let p21 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output \"$(Get-X \" #a\")\"", "new_string": "Write-Output \"$(Get-X \" #b\")\""}], "fileText": "Write-Output \"$(Get-X \" #a\")\""}),
    );
    assert!(!p21.trivial, "{}", "a.ps1: \"Write-Output \\\"$(Get-X \\\" #a\\\")\\\"\" -> \"Write-Output \\\"$(Get-X \\\" #b\\\")\\\"\"");
    let p22 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output \u{201c}a # b\u{201d}", "new_string": "Write-Output \u{201c}a # c\u{201d}"}], "fileText": "Write-Output \u{201c}a # b\u{201d}"}),
    );
    assert!(
        !p22.trivial,
        "{}",
        "a.ps1: \"Write-Output \u{201c}a # b\u{201d}\" -> \"Write-Output \u{201c}a # c\u{201d}\""
    );
}

/// Shell.
#[test]
fn shell_7() {
    let p0 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "#!/bin/bash\nset -e", "new_string": "#!/bin/sh\nset -e"}], "fileText": "#!/bin/bash\nset -e"}),
    );
    assert!(
        !p0.trivial,
        "{}",
        "a.sh: \"#!/bin/bash\\nset -e\" -> \"#!/bin/sh\\nset -e\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "make \\\n  all", "new_string": "make \\\n# note\n  all"}], "fileText": "make \\\n  all"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.sh: \"make \\\\\\n  all\" -> \"make \\\\\\n# note\\n  all\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a  # old", "new_string": "echo a\\ # new"}], "fileText": "echo a  # old"}),
    );
    assert!(
        !p2.trivial,
        "{}",
        "a.sh: \"echo a  # old\" -> \"echo a\\\\ # new\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "#Requires -Version 5\nGet-Item a", "new_string": "#Requires -Version 7\nGet-Item a"}], "fileText": "#Requires -Version 5\nGet-Item a"}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.ps1: \"#Requires -Version 5\\nGet-Item a\" -> \"#Requires -Version 7\\nGet-Item a\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "#requires -RunAsAdministrator", "new_string": "# requires nothing"}], "fileText": "#requires -RunAsAdministrator"}),
    );
    assert!(
        !p4.trivial,
        "{}",
        "a.ps1: \"#requires -RunAsAdministrator\" -> \"# requires nothing\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Get-Item `\n  a", "new_string": "Get-Item `\n# note\n  a"}], "fileText": "Get-Item `\n  a"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.ps1: \"Get-Item `\\n  a\" -> \"Get-Item `\\n# note\\n  a\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "<# a <# b #> #>", "new_string": "<# a <# c #> #>"}], "fileText": "<# a <# b #> #>"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.ps1: \"<# a <# b #> #>\" -> \"<# a <# c #> #>\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Get-Item a <# old #>", "new_string": "Get-Item a<# new #>"}], "fileText": "Get-Item a <# old #>"}),
    );
    assert!(
        !p7.trivial,
        "{}",
        "a.ps1: \"Get-Item a <# old #>\" -> \"Get-Item a<# new #>\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "echo a  b", "new_string": "echo a b"}], "fileText": "echo a  b"}),
    );
    assert!(!p8.trivial, "{}", "a.bat: \"echo a  b\" -> \"echo a b\"");
    let p9 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": ":: old\necho a", "new_string": ":: new\necho a"}], "fileText": ":: old\necho a"}),
    );
    assert!(
        !p9.trivial,
        "{}",
        "a.bat: \":: old\\necho a\" -> \":: new\\necho a\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM 100%\necho a", "new_string": "REM 50%\necho a"}], "fileText": "REM 100%\necho a"}),
    );
    assert!(
        !p10.trivial,
        "{}",
        "a.bat: \"REM 100%\\necho a\" -> \"REM 50%\\necho a\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "echo a ^\nREM old", "new_string": "echo a ^\nREM new"}], "fileText": "echo a ^\nREM old"}),
    );
    assert!(
        !p11.trivial,
        "{}",
        "a.bat: \"echo a ^\\nREM old\" -> \"echo a ^\\nREM new\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "echo a & REM old", "new_string": "echo a & REM new"}], "fileText": "echo a & REM old"}),
    );
    assert!(
        !p12.trivial,
        "{}",
        "a.bat: \"echo a & REM old\" -> \"echo a & REM new\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REMARK old", "new_string": "REMARK new"}], "fileText": "REMARK old"}),
    );
    assert!(
        !p13.trivial,
        "{}",
        "a.bat: \"REMARK old\" -> \"REMARK new\""
    );
    let p14 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a\r#b", "new_string": "echo a\r#c"}], "fileText": "echo a\r#b"}),
    );
    assert!(
        !p14.trivial,
        "{}",
        "a.sh: \"echo a\\r#b\" -> \"echo a\\r#c\""
    );
    let p15 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a\u{b}b", "new_string": "echo a b"}], "fileText": "echo a\u{b}b"}),
    );
    assert!(
        !p15.trivial,
        "{}",
        "a.sh: \"echo a\\u000bb\" -> \"echo a b\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Write-Output a\u{a0}#b", "new_string": "Write-Output a\u{a0}#c"}], "fileText": "Write-Output a\u{a0}#b"}),
    );
    assert!(
        !p16.trivial,
        "{}",
        "a.ps1: \"Write-Output a\u{a0}#b\" -> \"Write-Output a\u{a0}#c\""
    );
    let p17 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "\u{b}REM old\necho a", "new_string": "\u{b}REM new\necho a"}], "fileText": "\u{b}REM old\necho a"}),
    );
    assert!(
        !p17.trivial,
        "{}",
        "a.bat: \"\\u000bREM old\\necho a\" -> \"\\u000bREM new\\necho a\""
    );
    let p18 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "(\n  REM old)\n  echo a\n)", "new_string": "(\n  REM new)\n  echo a\n)"}], "fileText": "(\n  REM old)\n  echo a\n)"}),
    );
    assert!(
        !p18.trivial,
        "{}",
        "a.bat: \"(\\n  REM old)\\n  echo a\\n)\" -> \"(\\n  REM new)\\n  echo a\\n)\""
    );
    let p19 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM a > b", "new_string": "REM a > c"}], "fileText": "REM a > b"}),
    );
    assert!(!p19.trivial, "{}", "a.bat: \"REM a > b\" -> \"REM a > c\"");
}

/// File I/O, serialisation, SQL, schema and date handling touch data.
#[test]
fn file_i_o_serialisation_sql_schema_and_date_handling_touch_data() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const cfg = JSON.parse(raw);\n"}], "fileText": "x = 1"}),
    );
    assert!(p0.touches_data, "{}", "a.js: const cfg = JSON.parse(raw);");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const text = fs.readFileSync(p, 'utf8');\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p1.touches_data,
        "{}",
        "a.js: const text = fs.readFileSync(p, 'utf8');"
    );
    let p2 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "await writeFile(out, body);\n"}], "fileText": "x = 1"}),
    );
    assert!(p2.touches_data, "{}", "a.ts: await writeFile(out, body);");
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "with open(path) as fh:\n"}], "fileText": "x = 1"}),
    );
    assert!(p3.touches_data, "{}", "a.py: with open(path) as fh:");
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "rows = csv.reader(fh)\n"}], "fileText": "x = 1"}),
    );
    assert!(p4.touches_data, "{}", "a.py: rows = csv.reader(fh)");
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "doc = yaml.safe_load(fh)\n"}], "fileText": "x = 1"}),
    );
    assert!(p5.touches_data, "{}", "a.py: doc = yaml.safe_load(fh)");
    let p6 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "stamp = datetime.now().strftime('%Y')\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p6.touches_data,
        "{}",
        "a.py: stamp = datetime.now().strftime('%Y')"
    );
    let p7 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const when = new Date(ts).toISOString();\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p7.touches_data,
        "{}",
        "a.js: const when = new Date(ts).toISOString();"
    );
    let p8 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "err := json.Unmarshal(b, &v)\n"}], "fileText": "x = 1"}),
    );
    assert!(p8.touches_data, "{}", "a.go: err := json.Unmarshal(b, &v)");
    let p9 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "f, err := os.Open(p)\n"}], "fileText": "x = 1"}),
    );
    assert!(p9.touches_data, "{}", "a.go: f, err := os.Open(p)");
    let p10 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "let s = std::fs::read_to_string(p)?;\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p10.touches_data,
        "{}",
        "a.rs: let s = std::fs::read_to_string(p)?;"
    );
    let p11 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "let v: T = serde_json::from_str(&s)?;\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p11.touches_data,
        "{}",
        "a.rs: let v: T = serde_json::from_str(&s)?;"
    );
    let p12 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "rs = stmt.executeQuery(\"select id from users\");\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p12.touches_data,
        "{}",
        "a.java: rs = stmt.executeQuery(\"select id from users\");"
    );
    let p13 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "cur.execute(\"INSERT INTO t VALUES (1)\")\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p13.touches_data,
        "{}",
        "a.py: cur.execute(\"INSERT INTO t VALUES (1)\")"
    );
    let p14 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const schema = z.object({});\n"}], "fileText": "x = 1"}),
    );
    assert!(p14.touches_data, "{}", "a.ts: const schema = z.object({});");
    let p15 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "df = pd.read_parquet(p)\n"}], "fileText": "x = 1"}),
    );
    assert!(p15.touches_data, "{}", "a.py: df = pd.read_parquet(p)");
    let p16 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "var created = DateTime.UtcNow;\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p16.touches_data,
        "{}",
        "a.cs: var created = DateTime.UtcNow;"
    );
    let p17 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "val ts = Instant.now().toEpochMilli() // timestamp\n"}], "fileText": "x = 1"}),
    );
    assert!(
        p17.touches_data,
        "{}",
        "a.kt: val ts = Instant.now().toEpochMilli() // timestamp"
    );
}

/// Clock reads, encodings, browser storage and data stores touch data.
#[test]
fn clock_reads_encodings_browser_storage_and_data_stores_touch_data() {
    let p0 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "t := time.Now()"}], "fileText": "x = 1"}),
    );
    assert!(p0.touches_data, "{}", "a.go: t := time.Now()");
    let p1 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "d, err := time.ParseDuration(s)"}], "fileText": "x = 1"}),
    );
    assert!(
        p1.touches_data,
        "{}",
        "a.go: d, err := time.ParseDuration(s)"
    );
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "started = time.time()"}], "fileText": "x = 1"}),
    );
    assert!(p2.touches_data, "{}", "a.py: started = time.time()");
    let p3 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "let now = SystemTime::now();"}], "fileText": "x = 1"}),
    );
    assert!(p3.touches_data, "{}", "a.rs: let now = SystemTime::now();");
    let p4 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "let t = chrono::Local::now();"}], "fileText": "x = 1"}),
    );
    assert!(p4.touches_data, "{}", "a.rs: let t = chrono::Local::now();");
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "zone = ZoneInfo(\"UTC\")"}], "fileText": "x = 1"}),
    );
    assert!(p5.touches_data, "{}", "a.py: zone = ZoneInfo(\"UTC\")");
    let p6 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const raw = Buffer.from(s, \"base64\");"}], "fileText": "x = 1"}),
    );
    assert!(
        p6.touches_data,
        "{}",
        "a.js: const raw = Buffer.from(s, \"base64\");"
    );
    let p7 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "localStorage.setItem(\"k\", v);"}], "fileText": "x = 1"}),
    );
    assert!(
        p7.touches_data,
        "{}",
        "a.js: localStorage.setItem(\"k\", v);"
    );
    let p8 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "document.cookie = v;"}], "fileText": "x = 1"}),
    );
    assert!(p8.touches_data, "{}", "a.js: document.cookie = v;");
    let p9 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "packed = msgpack.packb(v)"}], "fileText": "x = 1"}),
    );
    assert!(p9.touches_data, "{}", "a.py: packed = msgpack.packb(v)");
    let p10 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "await prisma.user.findMany();"}], "fileText": "x = 1"}),
    );
    assert!(
        p10.touches_data,
        "{}",
        "a.js: await prisma.user.findMany();"
    );
    let p11 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "engine = sqlalchemy.create_engine(url)"}], "fileText": "x = 1"}),
    );
    assert!(
        p11.touches_data,
        "{}",
        "a.py: engine = sqlalchemy.create_engine(url)"
    );
    let p12 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const text = new TextDecoder(encoding).decode(bytes);"}], "fileText": "x = 1"}),
    );
    assert!(
        p12.touches_data,
        "{}",
        "a.js: const text = new TextDecoder(encoding).decode(bytes);"
    );
    let p13 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "setTimeout(run, 10);"}], "fileText": "x = 1"}),
    );
    assert!(!p13.touches_data, "{}", "a.js: setTimeout(run, 10);");
    let p14 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "ctx, cancel := context.WithTimeout(ctx, d)"}], "fileText": "x = 1"}),
    );
    assert!(
        !p14.touches_data,
        "{}",
        "a.go: ctx, cancel := context.WithTimeout(ctx, d)"
    );
    let p15 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "runtime = compute()"}], "fileText": "x = 1"}),
    );
    assert!(!p15.touches_data, "{}", "a.py: runtime = compute()");
}

/// Ordinary logic and look-alike words do not touch data.
#[test]
fn ordinary_logic_and_look_alike_words_do_not_touch_data() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "return a + b;"}], "fileText": "x = 1"}),
    );
    assert!(!p0.touches_data, "{}", "a.js: return a + b;");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "const updated = validate(candidate);"}], "fileText": "x = 1"}),
    );
    assert!(
        !p1.touches_data,
        "{}",
        "a.js: const updated = validate(candidate);"
    );
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "total = sum(values) / count"}], "fileText": "x = 1"}),
    );
    assert!(!p2.touches_data, "{}", "a.py: total = sum(values) / count");
    let p3 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "if n > limit { return errTooMany }"}], "fileText": "x = 1"}),
    );
    assert!(
        !p3.touches_data,
        "{}",
        "a.go: if n > limit { return errTooMany }"
    );
    let p4 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "let reopened = retry(opener);"}], "fileText": "x = 1"}),
    );
    assert!(
        !p4.touches_data,
        "{}",
        "a.rs: let reopened = retry(opener);"
    );
    let p5 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "button.opened = true;"}], "fileText": "x = 1"}),
    );
    assert!(!p5.touches_data, "{}", "a.js: button.opened = true;");
}

/// Data is judged on both sides of an Edit and on Write content.
#[test]
fn data_is_judged_on_both_sides_of_an_edit_and_on_write_content() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "JSON.parse(x)", "new_string": "parse(x)"}], "fileText": "JSON.parse(x)"}),
    );
    assert!(p0.touches_data, "{}", "removed data handling still counts");
    let p1 =
        profile_change(&json!({"filePath": "a.py", "tool": "Write", "content": "import json\n"}));
    assert!(p1.touches_data);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Write", "content": "def f():\n    return 1\n"}),
    );
    assert!(!p2.touches_data);
}

/// Comment-only and whitespace-only edits are trivial in every supported language.
#[test]
fn comment_only_and_whitespace_only_edits_are_trivial_in_every_supported_language() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// old note\nfoo();", "new_string": "// new note\nfoo();"}], "fileText": "// old note\nfoo();"}),
    );
    assert!(
        p0.trivial,
        "{}",
        "a.js: \"// old note\\nfoo();\" -> \"// new note\\nfoo();\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo(); // old", "new_string": "foo(); // new"}], "fileText": "foo(); // old"}),
    );
    assert!(
        p1.trivial,
        "{}",
        "a.js: \"foo(); // old\" -> \"foo(); // new\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "/* a\n * b\n */\nfoo();", "new_string": "/* a\n * c\n */\nfoo();"}], "fileText": "/* a\n * b\n */\nfoo();"}),
    );
    assert!(
        p2.trivial,
        "{}",
        "a.js: \"/* a\\n * b\\n */\\nfoo();\" -> \"/* a\\n * c\\n */\\nfoo();\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "if (x) {\n  foo();\n}", "new_string": "if (x) {\n    foo();\n}"}], "fileText": "if (x) {\n  foo();\n}"}),
    );
    assert!(
        p3.trivial,
        "{}",
        "a.js: \"if (x) {\\n  foo();\\n}\" -> \"if (x) {\\n    foo();\\n}\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo(a,  b);", "new_string": "foo(a, b);   "}], "fileText": "foo(a,  b);"}),
    );
    assert!(
        p4.trivial,
        "{}",
        "a.js: \"foo(a,  b);\" -> \"foo(a, b);   \""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo();\n\nbar();", "new_string": "foo();\nbar();"}], "fileText": "foo();\n\nbar();"}),
    );
    assert!(
        p5.trivial,
        "{}",
        "a.js: \"foo();\\n\\nbar();\" -> \"foo();\\nbar();\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo();", "new_string": "// added\nfoo();"}], "fileText": "foo();"}),
    );
    assert!(
        p6.trivial,
        "{}",
        "a.js: \"foo();\" -> \"// added\\nfoo();\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "const s = 'x'; // why", "new_string": "const s = 'x'; // because"}], "fileText": "const s = 'x'; // why"}),
    );
    assert!(
        p7.trivial,
        "{}",
        "a.ts: \"const s = 'x'; // why\" -> \"const s = 'x'; // because\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# old\nx = 1", "new_string": "# new\nx = 1"}], "fileText": "# old\nx = 1"}),
    );
    assert!(
        p8.trivial,
        "{}",
        "a.py: \"# old\\nx = 1\" -> \"# new\\nx = 1\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1  # old", "new_string": "x = 1  # new"}], "fileText": "x = 1  # old"}),
    );
    assert!(
        p9.trivial,
        "{}",
        "a.py: \"x = 1  # old\" -> \"x = 1  # new\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "s = 'a#b'  # old", "new_string": "s = 'a#b'  # new"}], "fileText": "s = 'a#b'  # old"}),
    );
    assert!(
        p10.trivial,
        "{}",
        "a.py: \"s = 'a#b'  # old\" -> \"s = 'a#b'  # new\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "\t// Load loads.\n\treturn nil", "new_string": "\t// Load reads.\n\treturn nil"}], "fileText": "\t// Load loads.\n\treturn nil"}),
    );
    assert!(
        p11.trivial,
        "{}",
        "a.go: \"\\t// Load loads.\\n\\treturn nil\" -> \"\\t// Load reads.\\n\\treturn nil\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "fn f<'a>(x: &'a str) {} // old", "new_string": "fn f<'a>(x: &'a str) {} // new"}], "fileText": "fn f<'a>(x: &'a str) {} // old"}),
    );
    assert!(
        p12.trivial,
        "{}",
        "a.rs: \"fn f<'a>(x: &'a str) {} // old\" -> \"fn f<'a>(x: &'a str) {} // new\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "let c = '\"'; // old", "new_string": "let c = '\"'; // new"}], "fileText": "let c = '\"'; // old"}),
    );
    assert!(
        p13.trivial,
        "{}",
        "a.rs: \"let c = '\\\"'; // old\" -> \"let c = '\\\"'; // new\""
    );
    let p14 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "int x = 1; // old", "new_string": "int x = 1; // new"}], "fileText": "int x = 1; // old"}),
    );
    assert!(
        p14.trivial,
        "{}",
        "a.java: \"int x = 1; // old\" -> \"int x = 1; // new\""
    );
    let p15 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "val x = \"a\" // old", "new_string": "val x = \"a\" // new"}], "fileText": "val x = \"a\" // old"}),
    );
    assert!(
        p15.trivial,
        "{}",
        "a.kt: \"val x = \\\"a\\\" // old\" -> \"val x = \\\"a\\\" // new\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "var x = \"a\"; // old", "new_string": "var x = \"a\"; // new"}], "fileText": "var x = \"a\"; // old"}),
    );
    assert!(
        p16.trivial,
        "{}",
        "a.cs: \"var x = \\\"a\\\"; // old\" -> \"var x = \\\"a\\\"; // new\""
    );
    let p17 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "#include <stdio.h>\n/* old */", "new_string": "#include <stdio.h>\n/* new */"}], "fileText": "#include <stdio.h>\n/* old */"}),
    );
    assert!(
        p17.trivial,
        "{}",
        "a.c: \"#include <stdio.h>\\n/* old */\" -> \"#include <stdio.h>\\n/* new */\""
    );
    let p18 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "char c = 'x'; // old", "new_string": "char c = 'x'; // new"}], "fileText": "char c = 'x'; // old"}),
    );
    assert!(
        p18.trivial,
        "{}",
        "a.cpp: \"char c = 'x'; // old\" -> \"char c = 'x'; // new\""
    );
}

/// A comment change that also edits code is not trivial.
#[test]
fn a_comment_change_that_also_edits_code_is_not_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// old\nfoo(1);", "new_string": "// new\nfoo(2);"}], "fileText": "// old\nfoo(1);"}),
    );
    assert!(!p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1  # old", "new_string": "x = 2  # new"}], "fileText": "x = 1  # old"}),
    );
    assert!(!p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo();", "new_string": "foo();\nbar();"}], "fileText": "foo();"}),
    );
    assert!(!p2.trivial);
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "foo(); bar();", "new_string": "foo();\nbar();"}], "fileText": "foo(); bar();"}),
    );
    assert!(!p3.trivial, "{}", "line structure is code");
}

/// Whitespace inside strings and between tokens is code.
#[test]
fn whitespace_inside_strings_and_between_tokens_is_code() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "s = 'a b';", "new_string": "s = 'a  b';"}], "fileText": "s = 'a b';"}),
    );
    assert!(!p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = a+b;", "new_string": "x = a + b;"}], "fileText": "x = a+b;"}),
    );
    assert!(!p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = f\"a\"", "new_string": "x = f \"a\""}], "fileText": "x = f\"a\""}),
    );
    assert!(!p2.trivial);
    let p3 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "int x;", "new_string": "intx;"}], "fileText": "int x;"}),
    );
    assert!(!p3.trivial);
    let p4 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "a/* c */b", "new_string": "ab"}], "fileText": "a/* c */b"}),
    );
    assert!(!p4.trivial);
}

/// Indentation changes are never trivial in Python.
#[test]
fn indentation_changes_are_never_trivial_in_python() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "if x:\n    y()", "new_string": "if x:\n        y()"}], "fileText": "if x:\n    y()"}),
    );
    assert!(!p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "if x:\n    y()", "new_string": "if x:\n\ty()"}], "fileText": "if x:\n    y()"}),
    );
    assert!(!p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "if x:\n    y()\n    # note", "new_string": "if x:\n    y()\n        # note moved"}], "fileText": "if x:\n    y()\n    # note"}),
    );
    assert!(p2.trivial, "{}", "comment lines carry no indentation");
}

/// C preprocessor lines are code.
#[test]
fn c_preprocessor_lines_are_code() {
    let p0 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "#define LIMIT 1", "new_string": "#define LIMIT 2"}], "fileText": "#define LIMIT 1"}),
    );
    assert!(!p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.h", "tool": "Edit", "edits": [{"old_string": "#include \"a.h\"", "new_string": "#include \"b.h\""}], "fileText": "#include \"a.h\""}),
    );
    assert!(!p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "#if 0\nx();\n#endif", "new_string": "#if 1\nx();\n#endif"}], "fileText": "#if 0\nx();\n#endif"}),
    );
    assert!(!p2.trivial);
}

/// Multi-line strings, templates and raw strings are never trivial.
#[test]
fn multi_line_strings_templates_and_raw_strings_are_never_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const s = `\n// a\n`;", "new_string": "const s = `\n// b\n`;"}], "fileText": "const s = `\n// a\n`;"}),
    );
    assert!(!p0.trivial, "{}", "a.js: \"const s = `\\n// a\\n`;\"");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a\n`;", "new_string": "// b\n`;"}], "fileText": "// a\n`;"}),
    );
    assert!(!p1.trivial, "{}", "a.js: \"// a\\n`;\"");
    let p2 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "q := `\n// a\n`", "new_string": "q := `\n// b\n`"}], "fileText": "q := `\n// a\n`"}),
    );
    assert!(!p2.trivial, "{}", "a.go: \"q := `\\n// a\\n`\"");
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = \"\"\"\n# a\n\"\"\"", "new_string": "x = \"\"\"\n# b\n\"\"\""}], "fileText": "x = \"\"\"\n# a\n\"\"\""}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.py: \"x = \\\"\\\"\\\"\\n# a\\n\\\"\\\"\\\"\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = '''# a'''", "new_string": "x = '''# b'''"}], "fileText": "x = '''# a'''"}),
    );
    assert!(!p4.trivial, "{}", "a.py: \"x = '''# a'''\"");
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = f\"{d[\"#\"]}\"  # old", "new_string": "x = f\"{d[\"#\"]}\"  # new"}], "fileText": "x = f\"{d[\"#\"]}\"  # old"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.py: \"x = f\\\"{d[\\\"#\\\"]}\\\"  # old\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "String s = \"\"\"\n// a\n\"\"\";", "new_string": "String s = \"\"\"\n// b\n\"\"\";"}], "fileText": "String s = \"\"\"\n// a\n\"\"\";"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.java: \"String s = \\\"\\\"\\\"\\n// a\\n\\\"\\\"\\\";\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "val s = \"${m[\"//\"]}\" // a", "new_string": "val s = \"${m[\"//\"]}\" // b"}], "fileText": "val s = \"${m[\"//\"]}\" // a"}),
    );
    assert!(
        !p7.trivial,
        "{}",
        "a.kt: \"val s = \\\"${m[\\\"//\\\"]}\\\" // a\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "var s = @\"a\n// a\";", "new_string": "var s = @\"a\n// b\";"}], "fileText": "var s = @\"a\n// a\";"}),
    );
    assert!(!p8.trivial, "{}", "a.cs: \"var s = @\\\"a\\n// a\\\";\"");
    let p9 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "var s = $\"{d[\"//\"]}\"; // a", "new_string": "var s = $\"{d[\"//\"]}\"; // b"}], "fileText": "var s = $\"{d[\"//\"]}\"; // a"}),
    );
    assert!(
        !p9.trivial,
        "{}",
        "a.cs: \"var s = $\\\"{d[\\\"//\\\"]}\\\"; // a\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "let s = r#\"// a\"#;", "new_string": "let s = r#\"// b\"#;"}], "fileText": "let s = r#\"// a\"#;"}),
    );
    assert!(!p10.trivial, "{}", "a.rs: \"let s = r#\\\"// a\\\"#;\"");
    let p11 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "let s = \"line\n// a\";", "new_string": "let s = \"line\n// b\";"}], "fileText": "let s = \"line\n// a\";"}),
    );
    assert!(!p11.trivial, "{}", "a.rs: \"let s = \\\"line\\n// a\\\";\"");
    let p12 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "auto s = R\"(// a)\";", "new_string": "auto s = R\"(// b)\";"}], "fileText": "auto s = R\"(// a)\";"}),
    );
    assert!(!p12.trivial, "{}", "a.cpp: \"auto s = R\\\"(// a)\\\";\"");
    let p13 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "char *s = \"a\\\n// a\";", "new_string": "char *s = \"a\\\n// b\";"}], "fileText": "char *s = \"a\\\n// a\";"}),
    );
    assert!(
        !p13.trivial,
        "{}",
        "a.c: \"char *s = \\\"a\\\\\\n// a\\\";\""
    );
}

/// Ambiguous JS syntax is never trivial.
#[test]
fn ambiguous_js_syntax_is_never_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = /'/; y = '//'", "new_string": "x = /'/; y = '//x'"}], "fileText": "x = /'/; y = '//'"}),
    );
    assert!(!p0.trivial, "{}", "regex literal");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = a / b; // old", "new_string": "x = a / b; // new"}], "fileText": "x = a / b; // old"}),
    );
    assert!(!p1.trivial, "{}", "division");
    let p2 = profile_change(
        &json!({"filePath": "a.jsx", "tool": "Edit", "edits": [{"old_string": "<p>// old</p>", "new_string": "<p>// new</p>"}], "fileText": "<p>// old</p>"}),
    );
    assert!(!p2.trivial, "{}", "JSX text");
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x = 1;\n--> old", "new_string": "x = 1;\n--> new"}], "fileText": "x = 1;\n--> old"}),
    );
    assert!(!p3.trivial, "{}", "HTML close comment");
}

/// Comment tricks that can hide code are never trivial.
#[test]
fn comment_tricks_that_can_hide_code_are_never_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "// note\nx();", "new_string": "// note \\\nx();"}], "fileText": "// note\nx();"}),
    );
    assert!(!p0.trivial, "{}", "backslash continues a C line comment");
    let p1 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "// note\nx();", "new_string": "// note ??/\nx();"}], "fileText": "// note\nx();"}),
    );
    assert!(!p1.trivial, "{}", "trigraph continuation");
    let p2 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "/* a /* b */ */", "new_string": "/* a /* c */ */"}], "fileText": "/* a /* b */ */"}),
    );
    assert!(!p2.trivial, "{}", "nested block comment");
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "/* open", "new_string": "/* still open"}], "fileText": "/* open"}),
    );
    assert!(!p3.trivial, "{}", "unterminated block comment");
    let p4 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "s = 'open", "new_string": "s = 'open2"}], "fileText": "s = 'open"}),
    );
    assert!(!p4.trivial, "{}", "unterminated string");
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = a \\\n  + b", "new_string": "x = a \\  \n  + b"}], "fileText": "x = a \\\n  + b"}),
    );
    assert!(!p5.trivial, "{}", "whitespace after a line continuation");
}

/// A code line ending in a line continuation is never trivial.
#[test]
fn a_code_line_ending_in_a_line_continuation_is_never_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "#define A 1 \\\n// c\nint x;", "new_string": "#define A 1 \\\nint x;"}], "fileText": "#define A 1 \\\n// c\nint x;"}),
    );
    assert!(
        !p0.trivial,
        "{}",
        "a.c: \"#define A 1 \\\\\\n// c\\nint x;\" -> \"#define A 1 \\\\\\nint x;\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "#define A 1 \\\nint x;", "new_string": "#define A 1 \\\n// c\nint x;"}], "fileText": "#define A 1 \\\nint x;"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.c: \"#define A 1 \\\\\\nint x;\" -> \"#define A 1 \\\\\\n// c\\nint x;\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "#define F(x) \\\n  /* a */ (x)", "new_string": "#define F(x) \\\n  /* b */ (x)"}], "fileText": "#define F(x) \\\n  /* a */ (x)"}),
    );
    assert!(
        !p2.trivial,
        "{}",
        "a.cpp: \"#define F(x) \\\\\\n  /* a */ (x)\" -> \"#define F(x) \\\\\\n  /* b */ (x)\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.h", "tool": "Edit", "edits": [{"old_string": "int x; \\", "new_string": "int x; \\ "}], "fileText": "int x; \\"}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.h: \"int x; \\\\\" -> \"int x; \\\\ \""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "y = 1 + \\\n    2\n# c", "new_string": "y = 1 + \\\n    2"}], "fileText": "y = 1 + \\\n    2\n# c"}),
    );
    assert!(
        !p4.trivial,
        "{}",
        "a.py: \"y = 1 + \\\\\\n    2\\n# c\" -> \"y = 1 + \\\\\\n    2\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "y = 1 + \\", "new_string": "y = 1 +  \\"}], "fileText": "y = 1 + \\"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.py: \"y = 1 + \\\\\" -> \"y = 1 +  \\\\\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "s = 'a' + \\\n// c", "new_string": "s = 'a' + \\\n// d"}], "fileText": "s = 'a' + \\\n// c"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.js: \"s = 'a' + \\\\\\n// c\" -> \"s = 'a' + \\\\\\n// d\""
    );
}

/// Directive comments are code.
#[test]
fn directive_comments_are_code() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "#!/usr/bin/env python3\nprint(1)", "new_string": "#!/usr/bin/env -S python3 -X dev\nprint(1)"}], "fileText": "#!/usr/bin/env python3\nprint(1)"}),
    );
    assert!(!p0.trivial, "{}", "a.py: \"#!/usr/bin/env python3\\nprint(1)\" -> \"#!/usr/bin/env -S python3 -X dev\\nprint(1)\"");
    let p1 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# -*- coding: utf-8 -*-\ns = 1", "new_string": "# -*- coding: latin-1 -*-\ns = 1"}], "fileText": "# -*- coding: utf-8 -*-\ns = 1"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.py: \"# -*- coding: utf-8 -*-\\ns = 1\" -> \"# -*- coding: latin-1 -*-\\ns = 1\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# vim: set fileencoding=utf-8 :\ns = 1", "new_string": "# vim: set fileencoding=latin-1 :\ns = 1"}], "fileText": "# vim: set fileencoding=utf-8 :\ns = 1"}),
    );
    assert!(!p2.trivial, "{}", "a.py: \"# vim: set fileencoding=utf-8 :\\ns = 1\" -> \"# vim: set fileencoding=latin-1 :\\ns = 1\"");
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = f()  # type: ignore", "new_string": "x = f()  # ok"}], "fileText": "x = f()  # type: ignore"}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.py: \"x = f()  # type: ignore\" -> \"x = f()  # ok\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "import os  # noqa: F401", "new_string": "import os  # unused"}], "fileText": "import os  # noqa: F401"}),
    );
    assert!(
        !p4.trivial,
        "{}",
        "a.py: \"import os  # noqa: F401\" -> \"import os  # unused\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1  # pylint: disable=invalid-name", "new_string": "x = 1  # fine"}], "fileText": "x = 1  # pylint: disable=invalid-name"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.py: \"x = 1  # pylint: disable=invalid-name\" -> \"x = 1  # fine\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "call(cmd, shell=True)  # nosec", "new_string": "call(cmd, shell=True)  # reviewed"}], "fileText": "call(cmd, shell=True)  # nosec"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.py: \"call(cmd, shell=True)  # nosec\" -> \"call(cmd, shell=True)  # reviewed\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "def f():  # pragma: no cover\n    pass", "new_string": "def f():  # rarely hit\n    pass"}], "fileText": "def f():  # pragma: no cover\n    pass"}),
    );
    assert!(!p7.trivial, "{}", "a.py: \"def f():  # pragma: no cover\\n    pass\" -> \"def f():  # rarely hit\\n    pass\"");
    let p8 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "x = 1", "new_string": "x = 1  # fmt: skip"}], "fileText": "x = 1"}),
    );
    assert!(
        !p8.trivial,
        "{}",
        "a.py: \"x = 1\" -> \"x = 1  # fmt: skip\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "// @ts-expect-error\nconst n: number = s;", "new_string": "// expected\nconst n: number = s;"}], "fileText": "// @ts-expect-error\nconst n: number = s;"}),
    );
    assert!(!p9.trivial, "{}", "a.ts: \"// @ts-expect-error\\nconst n: number = s;\" -> \"// expected\\nconst n: number = s;\"");
    let p10 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "const n = s; // @ts-ignore", "new_string": "const n = s; // ignore"}], "fileText": "const n = s; // @ts-ignore"}),
    );
    assert!(
        !p10.trivial,
        "{}",
        "a.ts: \"const n = s; // @ts-ignore\" -> \"const n = s; // ignore\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "/// <reference types=\"node\" />\nx();", "new_string": "/// <reference types=\"deno\" />\nx();"}], "fileText": "/// <reference types=\"node\" />\nx();"}),
    );
    assert!(!p11.trivial, "{}", "a.ts: \"/// <reference types=\\\"node\\\" />\\nx();\" -> \"/// <reference types=\\\"deno\\\" />\\nx();\"");
    let p12 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "/* eslint-disable no-eval */\neval(x);", "new_string": "/* note */\neval(x);"}], "fileText": "/* eslint-disable no-eval */\neval(x);"}),
    );
    assert!(
        !p12.trivial,
        "{}",
        "a.js: \"/* eslint-disable no-eval */\\neval(x);\" -> \"/* note */\\neval(x);\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "eval(x); // eslint-disable-line", "new_string": "eval(x); // reviewed"}], "fileText": "eval(x); // eslint-disable-line"}),
    );
    assert!(
        !p13.trivial,
        "{}",
        "a.js: \"eval(x); // eslint-disable-line\" -> \"eval(x); // reviewed\""
    );
    let p14 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const m = import(/* webpackChunkName: \"a\" */ \"./a\");", "new_string": "const m = import(/* webpackChunkName: \"b\" */ \"./a\");"}], "fileText": "const m = import(/* webpackChunkName: \"a\" */ \"./a\");"}),
    );
    assert!(!p14.trivial, "{}", "a.js: \"const m = import(/* webpackChunkName: \\\"a\\\" */ \\\"./a\\\");\" -> \"const m = import(/* webpackChunkName: \\\"b\\\" */ \\\"./a\\\");\"");
    let p15 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const v = /*#__PURE__*/ make();", "new_string": "const v = /* pure */ make();"}], "fileText": "const v = /*#__PURE__*/ make();"}),
    );
    assert!(
        !p15.trivial,
        "{}",
        "a.js: \"const v = /*#__PURE__*/ make();\" -> \"const v = /* pure */ make();\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// @flow\nx();", "new_string": "// flow\nx();"}], "fileText": "// @flow\nx();"}),
    );
    assert!(
        !p16.trivial,
        "{}",
        "a.js: \"// @flow\\nx();\" -> \"// flow\\nx();\""
    );
    let p17 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "/** @type {number} */\nlet n;", "new_string": "/** @type {string} */\nlet n;"}], "fileText": "/** @type {number} */\nlet n;"}),
    );
    assert!(
        !p17.trivial,
        "{}",
        "a.js: \"/** @type {number} */\\nlet n;\" -> \"/** @type {string} */\\nlet n;\""
    );
    let p18 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "/* global jQuery */\njQuery();", "new_string": "/* jQuery */\njQuery();"}], "fileText": "/* global jQuery */\njQuery();"}),
    );
    assert!(
        !p18.trivial,
        "{}",
        "a.js: \"/* global jQuery */\\njQuery();\" -> \"/* jQuery */\\njQuery();\""
    );
    let p19 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x(); // istanbul ignore next", "new_string": "x(); // rarely"}], "fileText": "x(); // istanbul ignore next"}),
    );
    assert!(
        !p19.trivial,
        "{}",
        "a.js: \"x(); // istanbul ignore next\" -> \"x(); // rarely\""
    );
    let p20 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x(); // prettier-ignore", "new_string": "x(); // keep"}], "fileText": "x(); // prettier-ignore"}),
    );
    assert!(
        !p20.trivial,
        "{}",
        "a.js: \"x(); // prettier-ignore\" -> \"x(); // keep\""
    );
    let p21 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "//go:build linux\n\npackage o", "new_string": "//go:build ignore\n\npackage o"}], "fileText": "//go:build linux\n\npackage o"}),
    );
    assert!(
        !p21.trivial,
        "{}",
        "a.go: \"//go:build linux\\n\\npackage o\" -> \"//go:build ignore\\n\\npackage o\""
    );
    let p22 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "// +build linux\n\npackage o", "new_string": "// +build ignore\n\npackage o"}], "fileText": "// +build linux\n\npackage o"}),
    );
    assert!(
        !p22.trivial,
        "{}",
        "a.go: \"// +build linux\\n\\npackage o\" -> \"// +build ignore\\n\\npackage o\""
    );
    let p23 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "//go:embed a.txt\nvar s string", "new_string": "//go:embed b.txt\nvar s string"}], "fileText": "//go:embed a.txt\nvar s string"}),
    );
    assert!(
        !p23.trivial,
        "{}",
        "a.go: \"//go:embed a.txt\\nvar s string\" -> \"//go:embed b.txt\\nvar s string\""
    );
    let p24 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "//go:generate stringer -type=A\ntype A int", "new_string": "//go:generate rm -rf .\ntype A int"}], "fileText": "//go:generate stringer -type=A\ntype A int"}),
    );
    assert!(!p24.trivial, "{}", "a.go: \"//go:generate stringer -type=A\\ntype A int\" -> \"//go:generate rm -rf .\\ntype A int\"");
    let p25 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "//export Add\nfunc Add() {}", "new_string": "// Add adds\nfunc Add() {}"}], "fileText": "//export Add\nfunc Add() {}"}),
    );
    assert!(
        !p25.trivial,
        "{}",
        "a.go: \"//export Add\\nfunc Add() {}\" -> \"// Add adds\\nfunc Add() {}\""
    );
    let p26 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "x := f() //nolint:errcheck", "new_string": "x := f() // fine"}], "fileText": "x := f() //nolint:errcheck"}),
    );
    assert!(
        !p26.trivial,
        "{}",
        "a.go: \"x := f() //nolint:errcheck\" -> \"x := f() // fine\""
    );
    let p27 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "// Code generated by protoc. DO NOT EDIT.\npackage p", "new_string": "// Written by hand.\npackage p"}], "fileText": "// Code generated by protoc. DO NOT EDIT.\npackage p"}),
    );
    assert!(!p27.trivial, "{}", "a.go: \"// Code generated by protoc. DO NOT EDIT.\\npackage p\" -> \"// Written by hand.\\npackage p\"");
    let p28 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "/// ```\n/// assert!(true);\n/// ```\nfn f() {}", "new_string": "/// ```\n/// assert!(false);\n/// ```\nfn f() {}"}], "fileText": "/// ```\n/// assert!(true);\n/// ```\nfn f() {}"}),
    );
    assert!(!p28.trivial, "{}", "a.rs: \"/// ```\\n/// assert!(true);\\n/// ```\\nfn f() {}\" -> \"/// ```\\n/// assert!(false);\\n/// ```\\nfn f() {}\"");
    let p29 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "//! assert!(true);\nfn f() {}", "new_string": "//! assert!(false);\nfn f() {}"}], "fileText": "//! assert!(true);\nfn f() {}"}),
    );
    assert!(
        !p29.trivial,
        "{}",
        "a.rs: \"//! assert!(true);\\nfn f() {}\" -> \"//! assert!(false);\\nfn f() {}\""
    );
    let p30 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "/** assert!(true); */\nfn f() {}", "new_string": "/** assert!(false); */\nfn f() {}"}], "fileText": "/** assert!(true); */\nfn f() {}"}),
    );
    assert!(
        !p30.trivial,
        "{}",
        "a.rs: \"/** assert!(true); */\\nfn f() {}\" -> \"/** assert!(false); */\\nfn f() {}\""
    );
    let p31 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "case 1: x(); /* fallthrough */\ncase 2: y();", "new_string": "case 1: x(); /* next */\ncase 2: y();"}], "fileText": "case 1: x(); /* fallthrough */\ncase 2: y();"}),
    );
    assert!(!p31.trivial, "{}", "a.c: \"case 1: x(); /* fallthrough */\\ncase 2: y();\" -> \"case 1: x(); /* next */\\ncase 2: y();\"");
    let p32 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "int x = f(); // NOLINT", "new_string": "int x = f(); // ok"}], "fileText": "int x = f(); // NOLINT"}),
    );
    assert!(
        !p32.trivial,
        "{}",
        "a.cpp: \"int x = f(); // NOLINT\" -> \"int x = f(); // ok\""
    );
    let p33 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "int x = f(); // NOSONAR", "new_string": "int x = f(); // ok"}], "fileText": "int x = f(); // NOSONAR"}),
    );
    assert!(
        !p33.trivial,
        "{}",
        "a.java: \"int x = f(); // NOSONAR\" -> \"int x = f(); // ok\""
    );
    let p34 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "var x = f(); // ReSharper disable once All", "new_string": "var x = f(); // ok"}], "fileText": "var x = f(); // ReSharper disable once All"}),
    );
    assert!(
        !p34.trivial,
        "{}",
        "a.cs: \"var x = f(); // ReSharper disable once All\" -> \"var x = f(); // ok\""
    );
    let p35 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "val x = f() // ktlint-disable", "new_string": "val x = f() // ok"}], "fileText": "val x = f() // ktlint-disable"}),
    );
    assert!(
        !p35.trivial,
        "{}",
        "a.kt: \"val x = f() // ktlint-disable\" -> \"val x = f() // ok\""
    );
    let p36 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# shellcheck disable=SC2086\necho $x", "new_string": "# quoting is fine\necho $x"}], "fileText": "# shellcheck disable=SC2086\necho $x"}),
    );
    assert!(
        !p36.trivial,
        "{}",
        "a.sh: \"# shellcheck disable=SC2086\\necho $x\" -> \"# quoting is fine\\necho $x\""
    );
    let p37 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "echo a\n#!/bin/sh", "new_string": "echo a\n#!/bin/bash"}], "fileText": "echo a\n#!/bin/sh"}),
    );
    assert!(
        !p37.trivial,
        "{}",
        "a.sh: \"echo a\\n#!/bin/sh\" -> \"echo a\\n#!/bin/bash\""
    );
    let p38 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# PSScriptAnalyzer suppression\nGet-Item a", "new_string": "# note\nGet-Item a"}], "fileText": "# PSScriptAnalyzer suppression\nGet-Item a"}),
    );
    assert!(
        !p38.trivial,
        "{}",
        "a.ps1: \"# PSScriptAnalyzer suppression\\nGet-Item a\" -> \"# note\\nGet-Item a\""
    );
    let p39 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM vim: set ff=dos :\necho a", "new_string": "REM note\necho a"}], "fileText": "REM vim: set ff=dos :\necho a"}),
    );
    assert!(
        !p39.trivial,
        "{}",
        "a.bat: \"REM vim: set ff=dos :\\necho a\" -> \"REM note\\necho a\""
    );
    let p40 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "API_KEY = load()  # pragma: allowlist secret", "new_string": "API_KEY = load()  # loaded"}], "fileText": "API_KEY = load()  # pragma: allowlist secret"}),
    );
    assert!(
        !p40.trivial,
        "{}",
        "a.py: \"API_KEY = load()  # pragma: allowlist secret\" -> \"API_KEY = load()  # loaded\""
    );
    let p41 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "const k = \"x\"; // gitleaks:allow", "new_string": "const k = \"x\"; // ok"}], "fileText": "const k = \"x\"; // gitleaks:allow"}),
    );
    assert!(
        !p41.trivial,
        "{}",
        "a.js: \"const k = \\\"x\\\"; // gitleaks:allow\" -> \"const k = \\\"x\\\"; // ok\""
    );
    let p42 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "fmt.Println(42)\n// Output: 42", "new_string": "fmt.Println(42)\n// Output: 43"}], "fileText": "fmt.Println(42)\n// Output: 42"}),
    );
    assert!(
        !p42.trivial,
        "{}",
        "a.go: \"fmt.Println(42)\\n// Output: 42\" -> \"fmt.Println(42)\\n// Output: 43\""
    );
    let p43 = profile_change(
        &json!({"filePath": "a.zsh", "tool": "Edit", "edits": [{"old_string": "#compdef _git git\nx", "new_string": "#compdef _hg hg\nx"}], "fileText": "#compdef _git git\nx"}),
    );
    assert!(
        !p43.trivial,
        "{}",
        "a.zsh: \"#compdef _git git\\nx\" -> \"#compdef _hg hg\\nx\""
    );
}

/// An unchanged directive does not stop a nearby comment edit from being trivial.
#[test]
fn an_unchanged_directive_does_not_stop_a_nearby_comment_edit_from_being_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "#!/usr/bin/env python3\n# old\nx = 1", "new_string": "#!/usr/bin/env python3\n# new\nx = 1"}], "fileText": "#!/usr/bin/env python3\n# old\nx = 1"}),
    );
    assert!(p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "// @ts-check\n// old\nx();", "new_string": "// @ts-check\n// new\nx();"}], "fileText": "// @ts-check\n// old\nx();"}),
    );
    assert!(p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "#!/bin/sh\n# old\nmake", "new_string": "#!/bin/sh\n# new\nmake"}], "fileText": "#!/bin/sh\n# old\nmake"}),
    );
    assert!(p2.trivial);
}

/// Write, unknown languages and MultiEdit with any non-trivial entry are not trivial.
#[test]
fn write_unknown_languages_and_multiedit_with_any_non_trivial_entry_are_not_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Write", "content": "// only a comment\n"}),
    );
    assert!(!p0.trivial);
    let p1 = profile_change(
        &json!({"filePath": "a.rb", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b"}], "fileText": "# a"}),
    );
    assert!(!p1.trivial);
    let p2 = profile_change(
        &json!({"filePath": "a.fish", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b"}], "fileText": "# a"}),
    );
    assert!(!p2.trivial);
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}, {"old_string": "// c", "new_string": "// d"}], "fileText": "// a\nfoo();\n// c\nf(1);\n"}),
    );
    assert!(p3.trivial);
    let p4 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}, {"old_string": "f(1)", "new_string": "f(2)"}], "fileText": "// a\nfoo();\n// c\nf(1);\n"}),
    );
    assert!(!p4.trivial);
}

/// An edit is trivial only against the file it applies to.
#[test]
fn an_edit_is_trivial_only_against_the_file_it_applies_to() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}]}),
    );
    assert!(!p0.trivial, "{}", "no file text");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}], "fileText": null}),
    );
    assert!(!p1.trivial, "{}", "unreadable file");
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}], "fileText": "x();\n"}),
    );
    assert!(!p2.trivial, "{}", "old_string not in the file");
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}], "fileText": "// a\n// a\n"}),
    );
    assert!(!p3.trivial, "{}", "ambiguous without replace_all");
    let p4 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b"}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(p4.trivial);
    let p5 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "", "new_string": "// a", "replace_all": false}], "fileText": "x();\n"}),
    );
    assert!(!p5.trivial, "{}", "empty old_string");
    let p6 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": true}], "fileText": "// a\n// a\n"}),
    );
    assert!(p6.trivial, "{}", "replace_all over comments");
    let p7 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "// a\nx();\nx();\nx();\nx();\nx();\nx();\nx();\nx();\nx();\nx();\n"}),
    );
    assert!(p7.trivial);
    let p8 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": (["// a\n", "x".repeat(2097152).as_str()].concat())}),
    );
    assert!(!p8.trivial, "{}", "file over the bound");
    let p9 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $'", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p9.trivial, "{}", "replacement pattern $'");
    let p10 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $`", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p10.trivial, "{}", "replacement pattern $`");
    let p11 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $&", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p11.trivial, "{}", "replacement pattern $&");
    let p12 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $$", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p12.trivial, "{}", "replacement pattern $$");
    let p13 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $1", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p13.trivial, "{}", "replacement pattern $1");
    let p14 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b $<a>", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p14.trivial, "{}", "replacement pattern $<a>");
    let p15 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// costs $5 or $x", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(!p15.trivial, "{}", "a dollar digit reads as a pattern");
    let p16 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// costs $ x", "replace_all": false}], "fileText": "x();\n// a\ny();\n"}),
    );
    assert!(p16.trivial);
}

/// Comment-looking text inside a multi-line construct of the file is not trivial.
#[test]
fn comment_looking_text_inside_a_multi_line_construct_of_the_file_is_not_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  // hint", "new_string": "  // other", "replace_all": false}], "fileText": "const q = `\n  // hint\n  SELECT 1\n`;\n"}),
    );
    assert!(
        !p0.trivial,
        "{}",
        "a.js: \"const q = `\\n  // hint\\n  SELECT 1\\n`;\\n\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "  // a", "new_string": "  // b", "replace_all": false}], "fileText": "const q = html`\n  <p>${x}</p>\n  // a\n`;\n"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.js: \"const q = html`\\n  <p>${x}</p>\\n  // a\\n`;\\n\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a';", "new_string": "// b';", "replace_all": false}], "fileText": "const s = 'a\\\n// a';\n"}),
    );
    assert!(!p2.trivial, "{}", "a.js: \"const s = 'a\\\\\\n// a';\\n\"");
    let p3 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// q\"", "new_string": "// r\"", "replace_all": false}], "fileText": "const s = \"abc // q\";\n"}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.js: \"const s = \\\"abc // q\\\";\\n\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": true}], "fileText": "x = \"// a\"; // a\n"}),
    );
    assert!(!p4.trivial, "{}", "a.js: \"x = \\\"// a\\\"; // a\\n\"");
    let p5 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "x(1)", "new_string": "x(2)", "replace_all": false}], "fileText": "/* start\nmiddle\n// a */ x(1);\n"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.js: \"/* start\\nmiddle\\n// a */ x(1);\\n\""
    );
    let p6 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "const t = `\n${a}\n// a\n`;\n"}),
    );
    assert!(
        !p6.trivial,
        "{}",
        "a.ts: \"const t = `\\n${a}\\n// a\\n`;\\n\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# limit 10", "new_string": "# limit 99", "replace_all": false}], "fileText": "Q = \"\"\"\n# limit 10\nSELECT 1\n\"\"\"\n"}),
    );
    assert!(
        !p7.trivial,
        "{}",
        "a.py: \"Q = \\\"\\\"\\\"\\n# limit 10\\nSELECT 1\\n\\\"\\\"\\\"\\n\""
    );
    let p8 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b", "replace_all": false}], "fileText": "Q = f'''\n{x}\n# a\n'''\n"}),
    );
    assert!(!p8.trivial, "{}", "a.py: \"Q = f'''\\n{x}\\n# a\\n'''\\n\"");
    let p9 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b", "replace_all": false}], "fileText": "Q = (\n    \"a\"\n)\nS = \"\"\"x\ny\n# a\n\"\"\"\n"}),
    );
    assert!(
        !p9.trivial,
        "{}",
        "a.py: \"Q = (\\n    \\\"a\\\"\\n)\\nS = \\\"\\\"\\\"x\\ny\\n# a\\n\\\"\\\"\\\"\\n\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "var q = `\nfirst\n// a\n`\n"}),
    );
    assert!(
        !p10.trivial,
        "{}",
        "a.go: \"var q = `\\nfirst\\n// a\\n`\\n\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "// a\";", "new_string": "// b\";", "replace_all": false}], "fileText": "let s = \"line\nnext\n// a\";\n"}),
    );
    assert!(
        !p11.trivial,
        "{}",
        "a.rs: \"let s = \\\"line\\nnext\\n// a\\\";\\n\""
    );
    let p12 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "let s = r#\"\nx\n// a\n\"#;\n"}),
    );
    assert!(
        !p12.trivial,
        "{}",
        "a.rs: \"let s = r#\\\"\\nx\\n// a\\n\\\"#;\\n\""
    );
    let p13 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "y(1)", "new_string": "y(2)", "replace_all": false}], "fileText": "/* a /* b */\nx\n// c */ y(1);\n"}),
    );
    assert!(
        !p13.trivial,
        "{}",
        "a.rs: \"/* a /* b */\\nx\\n// c */ y(1);\\n\""
    );
    let p14 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "auto s = R\"x(\nfirst\n// a\n)x\";\n"}),
    );
    assert!(
        !p14.trivial,
        "{}",
        "a.cpp: \"auto s = R\\\"x(\\nfirst\\n// a\\n)x\\\";\\n\""
    );
    let p15 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "// a\";", "new_string": "// b\";", "replace_all": false}], "fileText": "var s = @\"\nfirst\n// a\";\n"}),
    );
    assert!(
        !p15.trivial,
        "{}",
        "a.cs: \"var s = @\\\"\\nfirst\\n// a\\\";\\n\""
    );
    let p16 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "String s = \"\"\"\nfirst\n// a\n\"\"\";\n"}),
    );
    assert!(
        !p16.trivial,
        "{}",
        "a.java: \"String s = \\\"\\\"\\\"\\nfirst\\n// a\\n\\\"\\\"\\\";\\n\""
    );
    let p17 = profile_change(
        &json!({"filePath": "a.kt", "tool": "Edit", "edits": [{"old_string": "// a", "new_string": "// b", "replace_all": false}], "fileText": "val s = \"\"\"\nfirst\n// a\n\"\"\"\n"}),
    );
    assert!(
        !p17.trivial,
        "{}",
        "a.kt: \"val s = \\\"\\\"\\\"\\nfirst\\n// a\\n\\\"\\\"\\\"\\n\""
    );
    let p18 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "#00ff00", "new_string": "#0000ff", "replace_all": false}], "fileText": "cat > colors.txt <<EOF\n#ff0000\n#00ff00\nEOF\n"}),
    );
    assert!(
        !p18.trivial,
        "{}",
        "a.sh: \"cat > colors.txt <<EOF\\n#ff0000\\n#00ff00\\nEOF\\n\""
    );
    let p19 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# a'", "new_string": "# b'", "replace_all": false}], "fileText": "echo 'multi\nline\n# a'\n"}),
    );
    assert!(!p19.trivial, "{}", "a.sh: \"echo 'multi\\nline\\n# a'\\n\"");
    let p20 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# a\"", "new_string": "# b\"", "replace_all": false}], "fileText": "x=\"\nfirst\n# a\"\n"}),
    );
    assert!(!p20.trivial, "{}", "a.sh: \"x=\\\"\\nfirst\\n# a\\\"\\n\"");
    let p21 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# a", "new_string": "# b", "replace_all": false}], "fileText": "$s = @\"\nfirst\n# a\n\"@\n"}),
    );
    assert!(
        !p21.trivial,
        "{}",
        "a.ps1: \"$s = @\\\"\\nfirst\\n# a\\n\\\"@\\n\""
    );
    let p22 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# a'", "new_string": "# b'", "replace_all": false}], "fileText": "$s = 'multi\nline\n# a'\n"}),
    );
    assert!(
        !p22.trivial,
        "{}",
        "a.ps1: \"$s = 'multi\\nline\\n# a'\\n\""
    );
    let p23 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "Get-Item a", "new_string": "Remove-Item a", "replace_all": false}], "fileText": "<# help\nfirst\n# a #> Get-Item a\n"}),
    );
    assert!(
        !p23.trivial,
        "{}",
        "a.ps1: \"<# help\\nfirst\\n# a #> Get-Item a\\n\""
    );
}

/// An edit next to a continued line is not trivial.
#[test]
fn an_edit_next_to_a_continued_line_is_not_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "// c\n", "new_string": "", "replace_all": false}], "fileText": "#define A 1 \\\n// c\nint x;\n"}),
    );
    assert!(
        !p0.trivial,
        "{}",
        "a.c: \"#define A 1 \\\\\\n// c\\nint x;\\n\""
    );
    let p1 = profile_change(
        &json!({"filePath": "a.c", "tool": "Edit", "edits": [{"old_string": "// c", "new_string": "// d", "replace_all": false}], "fileText": "#define A(x) \\\n  (x) + \\\n  1\n// c\n"}),
    );
    assert!(
        !p1.trivial,
        "{}",
        "a.c: \"#define A(x) \\\\\\n  (x) + \\\\\\n  1\\n// c\\n\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# c\n", "new_string": "", "replace_all": false}], "fileText": "y = 1 + \\\n    2\n# c\nz()\n"}),
    );
    assert!(
        !p2.trivial,
        "{}",
        "a.py: \"y = 1 + \\\\\\n    2\\n# c\\nz()\\n\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# c\n", "new_string": "", "replace_all": false}], "fileText": "make \\\n  all\n# c\nrm x\n"}),
    );
    assert!(
        !p3.trivial,
        "{}",
        "a.sh: \"make \\\\\\n  all\\n# c\\nrm x\\n\""
    );
    let p4 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# c\n", "new_string": "", "replace_all": false}], "fileText": "Get-Item `\n  a\n# c\nRemove-Item b\n"}),
    );
    assert!(
        !p4.trivial,
        "{}",
        "a.ps1: \"Get-Item `\\n  a\\n# c\\nRemove-Item b\\n\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM c\n", "new_string": "", "replace_all": false}], "fileText": "echo a ^\nb\nREM c\necho d\n"}),
    );
    assert!(
        !p5.trivial,
        "{}",
        "a.bat: \"echo a ^\\nb\\nREM c\\necho d\\n\""
    );
}

/// An edit that joins or splits a line across the snippet boundary is not trivial.
#[test]
fn an_edit_that_joins_or_splits_a_line_across_the_snippet_boundary_is_not_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// c\n", "new_string": "// c ", "replace_all": false}], "fileText": "a();\n// c\nb();\n"}),
    );
    assert!(!p0.trivial, "{}", "next line joins the comment");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "\nb();", "new_string": " b();", "replace_all": false}], "fileText": "a(); // x\nb();\n"}),
    );
    assert!(!p1.trivial, "{}", "line joins the previous comment");
    let p2 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# c\n", "new_string": "# c", "replace_all": false}], "fileText": "x = 1\n# c\nimport os\n"}),
    );
    assert!(!p2.trivial);
    let p3 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# c\n", "new_string": "# c ", "replace_all": false}], "fileText": "echo a\n# c\nrm -rf b\n"}),
    );
    assert!(!p3.trivial);
}

/// Comment edits after closed multi-line constructs stay trivial.
#[test]
fn comment_edits_after_closed_multi_line_constructs_stay_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "const q = `a\n${b}\nc`;\nconst r = /[/\"]+/g;\nconst d = x / 2;\n\n// old\nfoo();\n"}),
    );
    assert!(p0.trivial, "{}", "a.js: \"const q = `a\\n${b}\\nc`;\\nconst r = /[/\\\"]+/g;\\nconst d = x / 2;\\n\\n// old\\nfoo();\\n\"");
    let p1 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "#!/usr/bin/env node\nconst s = \"a // b\";\n\n// old\nfoo();\n"}),
    );
    assert!(
        p1.trivial,
        "{}",
        "a.js: \"#!/usr/bin/env node\\nconst s = \\\"a // b\\\";\\n\\n// old\\nfoo();\\n\""
    );
    let p2 = profile_change(
        &json!({"filePath": "a.ts", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "function f<T>(x: Array<T>): T {\n  return x[0];\n}\n\n// old\nfoo();\n"}),
    );
    assert!(
        p2.trivial,
        "{}",
        "a.ts: \"function f<T>(x: Array<T>): T {\\n  return x[0];\\n}\\n\\n// old\\nfoo();\\n\""
    );
    let p3 = profile_change(
        &json!({"filePath": "a.py", "tool": "Edit", "edits": [{"old_string": "# old", "new_string": "# new", "replace_all": false}], "fileText": "def f():\n    \"\"\"Doc with # hash\n    and more.\n    \"\"\"\n    return f\"{x!r}\"\n\n# old\nfoo()\n"}),
    );
    assert!(p3.trivial, "{}", "a.py: \"def f():\\n    \\\"\\\"\\\"Doc with # hash\\n    and more.\\n    \\\"\\\"\\\"\\n    return f\\\"{x!r}\\\"\\n\\n# old\\nfoo()\\n\"");
    let p4 = profile_change(
        &json!({"filePath": "a.go", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "var q = `raw\nstring`\n\n// old\nfunc f() {}\n"}),
    );
    assert!(
        p4.trivial,
        "{}",
        "a.go: \"var q = `raw\\nstring`\\n\\n// old\\nfunc f() {}\\n\""
    );
    let p5 = profile_change(
        &json!({"filePath": "a.rs", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "fn f<'a>(s: &'a str) -> char {\n    let r = r#\"raw \" quote\"#;\n    '\"'\n}\n\n// old\nfn g() {}\n"}),
    );
    assert!(p5.trivial, "{}", "a.rs: \"fn f<'a>(s: &'a str) -> char {\\n    let r = r#\\\"raw \\\" quote\\\"#;\\n    '\\\"'\\n}\\n\\n// old\\nfn g() {}\\n\"");
    let p6 = profile_change(
        &json!({"filePath": "a.cpp", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "auto s = R\"x(\nraw )\" still\n)x\";\n\n// old\nint y;\n"}),
    );
    assert!(
        p6.trivial,
        "{}",
        "a.cpp: \"auto s = R\\\"x(\\nraw )\\\" still\\n)x\\\";\\n\\n// old\\nint y;\\n\""
    );
    let p7 = profile_change(
        &json!({"filePath": "a.cs", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "var s = @\"a\n\"\"b\"\"\";\nvar t = $\"{name} is {age:D2}\";\n\n// old\nint y;\n"}),
    );
    assert!(p7.trivial, "{}", "a.cs: \"var s = @\\\"a\\n\\\"\\\"b\\\"\\\"\\\";\\nvar t = $\\\"{name} is {age:D2}\\\";\\n\\n// old\\nint y;\\n\"");
    let p8 = profile_change(
        &json!({"filePath": "a.java", "tool": "Edit", "edits": [{"old_string": "// old", "new_string": "// new", "replace_all": false}], "fileText": "String s = \"\"\"\ntext\n\"\"\";\n\n// old\nint y;\n"}),
    );
    assert!(
        p8.trivial,
        "{}",
        "a.java: \"String s = \\\"\\\"\\\"\\ntext\\n\\\"\\\"\\\";\\n\\n// old\\nint y;\\n\""
    );
    let p9 = profile_change(
        &json!({"filePath": "a.sh", "tool": "Edit", "edits": [{"old_string": "# old", "new_string": "# new", "replace_all": false}], "fileText": "cat <<'EOF'\n# body\nEOF\necho 'a\nb'\n\n# old\nmake\n"}),
    );
    assert!(
        p9.trivial,
        "{}",
        "a.sh: \"cat <<'EOF'\\n# body\\nEOF\\necho 'a\\nb'\\n\\n# old\\nmake\\n\""
    );
    let p10 = profile_change(
        &json!({"filePath": "a.ps1", "tool": "Edit", "edits": [{"old_string": "# old", "new_string": "# new", "replace_all": false}], "fileText": "$s = @\"\nbody # x\n\"@\n<# help\n#>\n\n# old\nGet-Item a\n"}),
    );
    assert!(
        p10.trivial,
        "{}",
        "a.ps1: \"$s = @\\\"\\nbody # x\\n\\\"@\\n<# help\\n#>\\n\\n# old\\nGet-Item a\\n\""
    );
    let p11 = profile_change(
        &json!({"filePath": "a.bat", "tool": "Edit", "edits": [{"old_string": "REM old", "new_string": "REM new", "replace_all": false}], "fileText": "echo a ^\nb\n\nREM old\necho c\n"}),
    );
    assert!(
        p11.trivial,
        "{}",
        "a.bat: \"echo a ^\\nb\\n\\nREM old\\necho c\\n\""
    );
}

/// Comments that mention exports or data do not stop an edit from being trivial.
#[test]
fn comments_that_mention_exports_or_data_do_not_stop_an_edit_from_being_trivial() {
    let p0 = profile_change(
        &json!({"filePath": "a.js", "tool": "Edit", "edits": [{"old_string": "// export JSON later\nfoo();", "new_string": "// export JSON soon\nfoo();"}], "fileText": "// export JSON later\nfoo();"}),
    );
    assert!(p0.trivial);
    assert!(p0.known);
}

fn in_file(file: &str, text: &str, before: &str, after: &str, all: bool) -> bool {
    let edits = json!([{"old_string": before, "new_string": after, "replace_all": all}]);
    profile_change(&json!({"filePath": file, "tool": "Edit", "edits": edits, "fileText": text}))
        .trivial
}

fn edit(file: &str, before: &str, after: &str) -> ChangeProfile {
    profile_change(
        &json!({"filePath": file, "tool": "Edit", "edits": [{"old_string": before, "new_string": after}], "fileText": before}),
    )
}

fn write(file: &str, content: &str) -> ChangeProfile {
    profile_change(&json!({"filePath": file, "tool": "Write", "content": content}))
}

/// File context work stays linear on hostile files.
#[test]
fn file_context_work_stays_linear_on_hostile_files() {
    let size = 512 * 1024;
    let texts = [
        "`".repeat(size),
        "/*".repeat(size / 2),
        "\"\\".repeat(size / 2),
        "<<a\n".repeat(size / 4),
        "r#'".repeat(size / 3),
        "${".repeat(size / 2),
        "\\\n".repeat(size / 2),
    ];
    for (index, text) in texts.iter().enumerate() {
        for file in [
            "a.js", "a.py", "a.rs", "a.cpp", "a.cs", "a.sh", "a.ps1", "a.bat",
        ] {
            let start = Instant::now();
            in_file(file, &format!("{text}\n// a\n"), "// a", "// b", false);
            in_file(
                file,
                &format!("{}{text}", "// a\n".repeat(1000)),
                "// a",
                "// b",
                true,
            );
            let ms = start.elapsed().as_secs_f64() * 1e3;
            assert!(
                ms < 500.0 * BUILD_SLOWDOWN,
                "text {index} in {file} took {ms:.1} ms"
            );
        }
    }
}

/// 64 KiB adversarial inputs profile in linear time.
#[test]
fn adversarial_inputs_profile_in_linear_time() {
    let size = MAX_SIDE_BYTES;
    let inputs = [
        "/*".repeat(size / 2),
        "//".repeat(size / 2),
        "'".repeat(size),
        "\"\\".repeat(size / 2),
        "\\\n".repeat(size / 2),
        "a".repeat(size),
        " ".repeat(size - 1) + "x",
        "\n".repeat(size),
        "export ".repeat(size / 7),
        "def _".repeat(size / 5),
        "aA".repeat(size / 2),
        "# \\".repeat(size / 3),
        "func (".repeat(size / 6),
        "select from ".repeat(size / 12),
        "\"${".repeat(size / 3) + "}",
        "<# ".repeat(size / 3),
        "'' ".repeat(size / 3),
        "> ".repeat(size / 2),
    ];
    for (index, input) in inputs.iter().enumerate() {
        for file in [
            "a.js", "a.py", "a.go", "a.rs", "a.c", "a.sh", "a.ps1", "a.bat",
        ] {
            let start = Instant::now();
            edit(file, input, &format!("{input} "));
            write(file, input);
            let ms = start.elapsed().as_secs_f64() * 1e3;
            assert!(
                ms < 250.0 * BUILD_SLOWDOWN,
                "input {index} in {file} took {ms:.1} ms"
            );
        }
    }
}

/// Never throws on hostile shapes.
#[test]
fn never_panics_on_hostile_shapes() {
    let hostile = [
        json!({"filePath": "a.js", "tool": "Edit", "edits": [null, {"old_string": "a", "new_string": "b"}]}),
        json!({"filePath": {"toString": "x"}, "tool": "Edit", "edits": []}),
    ];
    for input in &hostile {
        assert_eq!(profile_change(input), UNKNOWN_PROFILE);
    }
}
