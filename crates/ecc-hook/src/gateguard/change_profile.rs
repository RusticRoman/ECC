use serde_json::Value;

use super::code_lexer::{
    at, batch_code_lines, chars, find_char, find_seq, is_ident_char, is_letter, is_space,
    normalize_shell_line, ps_code_lines, sh_code_lines, slice, split_lines, starts_at, trim_end,
    LexSpec, BLANK_SPEC,
};
use super::file_context::{
    batch_starts_fresh, c_family_starts_fresh, line_end_at, line_start_of, ps_starts_fresh,
    python_starts_fresh, sh_starts_fresh, trivial_in_file, MAX_FILE_CHARS,
};
use crate::common::js::{js_trim, utf16_len};

pub const MAX_SIDE_BYTES: usize = 64 * 1024;
pub const MAX_TOTAL_BYTES: usize = 256 * 1024;
pub const MAX_EDITS: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangeProfile {
    pub known: bool,
    pub language: Option<&'static str>,
    pub touches_public_surface: bool,
    pub touches_data: bool,
    pub trivial: bool,
}

pub const UNKNOWN_PROFILE: ChangeProfile = ChangeProfile {
    known: false,
    language: None,
    touches_public_surface: true,
    touches_data: true,
    trivial: false,
};

const LANGUAGE_BY_EXT: &[(&str, &str)] = &[
    (".js", "js"),
    (".mjs", "js"),
    (".cjs", "js"),
    (".jsx", "js"),
    (".ts", "js"),
    (".tsx", "js"),
    (".mts", "js"),
    (".cts", "js"),
    (".py", "python"),
    (".pyi", "python"),
    (".go", "go"),
    (".rs", "rust"),
    (".java", "java"),
    (".kt", "kotlin"),
    (".kts", "kotlin"),
    (".cs", "csharp"),
    (".c", "c"),
    (".h", "c"),
    (".cc", "cpp"),
    (".cpp", "cpp"),
    (".cxx", "cpp"),
    (".hpp", "cpp"),
    (".hh", "cpp"),
    (".hxx", "cpp"),
    (".sh", "shell"),
    (".bash", "shell"),
    (".zsh", "shell"),
    (".ps1", "powershell"),
    (".psm1", "powershell"),
    (".bat", "batch"),
    (".cmd", "batch"),
];

const C_CONTEXT: LexSpec = LexSpec {
    line_comment: "//",
    block_comment: true,
    quotes: "\"'",
    indent_sensitive: false,
    starts_fresh: Some(c_family_starts_fresh),
    ..BLANK_SPEC
};
const JS_SPEC: LexSpec = LexSpec {
    flavor: "js",
    forbidden_code: "`/",
    jsx: Some(true),
    ..C_CONTEXT
};
const TS_SPEC: LexSpec = LexSpec {
    jsx: Some(false),
    ..JS_SPEC
};
const TS_EXTS: &[&str] = &[".ts", ".mts", ".cts"];

fn sh_normalize(line: &str) -> Option<String> {
    normalize_shell_line(line, '\\')
}

fn ps_normalize(line: &str) -> Option<String> {
    normalize_shell_line(line, '`')
}

fn batch_normalize(line: &str) -> Option<String> {
    Some(line.to_string())
}

fn lex_spec(language: &str) -> LexSpec {
    match language {
        "js" => JS_SPEC,
        "go" => LexSpec {
            flavor: "go",
            forbidden_code: "`",
            ..C_CONTEXT
        },
        "rust" => LexSpec {
            flavor: "rust",
            quotes: "\"",
            rust_chars: true,
            raw_prefixes: "r#",
            rust_docs: true,
            ..C_CONTEXT
        },
        "java" => LexSpec {
            flavor: "java",
            triple_quotes: true,
            ..C_CONTEXT
        },
        "kotlin" => LexSpec {
            flavor: "kotlin",
            triple_quotes: true,
            no_dollar_in_strings: true,
            ..C_CONTEXT
        },
        "csharp" => LexSpec {
            flavor: "csharp",
            triple_quotes: true,
            raw_prefixes: "@$",
            ..C_CONTEXT
        },
        "c" | "cpp" => LexSpec {
            flavor: "c",
            raw_prefixes: "R",
            ..C_CONTEXT
        },
        "python" => LexSpec {
            line_comment: "#",
            quotes: "\"'",
            indent_sensitive: true,
            triple_quotes: true,
            f_strings: true,
            starts_fresh: Some(python_starts_fresh),
            ..BLANK_SPEC
        },
        "shell" => LexSpec {
            lexer: Some(sh_code_lines),
            normalize: Some(sh_normalize),
            starts_fresh: Some(sh_starts_fresh),
            ..BLANK_SPEC
        },
        "powershell" => LexSpec {
            lexer: Some(ps_code_lines),
            normalize: Some(ps_normalize),
            starts_fresh: Some(ps_starts_fresh),
            ..BLANK_SPEC
        },
        _ => LexSpec {
            lexer: Some(batch_code_lines),
            normalize: Some(batch_normalize),
            starts_fresh: Some(batch_starts_fresh),
            ..BLANK_SPEC
        },
    }
}

fn extension(base: &str) -> &str {
    base.rfind('.').map_or(base, |dot| &base[dot..])
}

fn lex_spec_for(file_path: &str, language: &str) -> LexSpec {
    if language != "js" {
        return lex_spec(language);
    }
    if TS_EXTS.contains(&extension(&base_name(file_path))) {
        TS_SPEC
    } else {
        JS_SPEC
    }
}

fn leading_word(text: &[char], word: &str) -> bool {
    starts_at(text, 0, word) && !is_ident_char(at(text, word.chars().count()))
}

fn contains_word(text: &[char], word: &str) -> bool {
    let needle = chars(word);
    let mut from = 0;
    while let Some(found) = find_seq(text, &needle, from) {
        let prev = found.checked_sub(1).and_then(|p| at(text, p));
        if !is_ident_char(prev) && !is_ident_char(at(text, found + needle.len())) {
            return true;
        }
        from = found + 1;
    }
    false
}

fn identifier_at(text: &[char], start: usize) -> String {
    let mut end = start;
    while end < text.len() && is_ident_char(at(text, end)) {
        end += 1;
    }
    slice(text, start, end)
}

fn skip_spaces(text: &[char], from: usize) -> usize {
    let mut i = from;
    while i < text.len() && is_space(at(text, i)) {
        i += 1;
    }
    i
}

fn is_upper(ch: Option<char>) -> bool {
    matches!(ch, Some('A'..='Z'))
}

fn trimmed(line: &[char]) -> &[char] {
    &line[skip_spaces(line, 0)..]
}

fn js_line_is_surface(line: &[char], _index: usize) -> bool {
    let t = trimmed(line);
    leading_word(t, "export")
        || contains_word(t, "exports")
        || leading_word(t, "public")
        || leading_word(t, "declare")
}

fn python_name_is_public(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    !name.starts_with('_')
        || (name.chars().count() > 4 && name.starts_with("__") && name.ends_with("__"))
}

fn python_line_is_surface(line: &[char], index: usize) -> bool {
    let start = skip_spaces(line, 0);
    let t = &line[start..];
    if find_seq(t, &chars("__all__"), 0).is_some() {
        return true;
    }
    for keyword in ["def", "class"] {
        if leading_word(t, keyword) {
            return python_name_is_public(&identifier_at(t, skip_spaces(t, keyword.len())));
        }
    }
    if leading_word(t, "async") {
        let rest = &t[skip_spaces(t, 5)..];
        if leading_word(rest, "def") {
            return python_name_is_public(&identifier_at(rest, skip_spaces(rest, 3)));
        }
    }
    if start != 0 {
        return false;
    }
    let name = identifier_at(t, 0);
    let rest = skip_spaces(t, name.len());
    let after = at(t, rest);
    let assigned = (after == Some('=') && at(t, rest + 1) != Some('='))
        || (after == Some(':') && skip_spaces(t, rest + 1) < t.len());
    if name.is_empty() || !is_letter(name.chars().next()) || !assigned {
        return false;
    }
    if index > 0 {
        python_name_is_public(&name)
    } else {
        name == name.to_uppercase()
    }
}

fn go_line_is_surface(line: &[char], _index: usize) -> bool {
    let t = trimmed(line);
    if is_upper(at(t, 0)) || leading_word(t, "package") {
        return true;
    }
    for keyword in ["type", "var", "const"] {
        if leading_word(t, keyword) {
            return is_upper(at(t, skip_spaces(t, keyword.len())));
        }
    }
    if !leading_word(t, "func") {
        return false;
    }
    let mut pos = skip_spaces(t, 4);
    if at(t, pos) == Some('(') {
        let Some(close) = find_char(t, ')', pos) else {
            return true;
        };
        pos = skip_spaces(t, close + 1);
    }
    is_upper(at(t, pos))
}

const RUST_SURFACE_ATTRIBUTES: &[&str] = &[
    "#[macro_export",
    "#[derive",
    "#[repr",
    "#[no_mangle",
    "#[unsafe(no_mangle",
    "#[export_name",
    "#[unsafe(export_name",
];

fn rust_line_is_surface(line: &[char], _index: usize) -> bool {
    let t = trimmed(line);
    ["pub", "impl", "trait", "extern"]
        .iter()
        .any(|w| leading_word(t, w))
        || RUST_SURFACE_ATTRIBUTES.iter().any(|a| starts_at(t, 0, a))
}

fn shell_function_name(t: &[char]) -> bool {
    let mut end = 0;
    while end < t.len() && (is_ident_char(at(t, end)) || matches!(t[end], '-' | ':' | '.')) {
        end += 1;
    }
    if end == 0 {
        return false;
    }
    let open = skip_spaces(t, end);
    at(t, open) == Some('(') && at(t, skip_spaces(t, open + 1)) == Some(')')
}

fn shell_line_is_surface(line: &[char], _index: usize) -> bool {
    let t = trimmed(line);
    if leading_word(t, "export") || leading_word(t, "function") {
        return true;
    }
    if leading_word(t, "declare") || leading_word(t, "typeset") {
        let flags = &t[skip_spaces(t, 7)..];
        return at(flags, 0) == Some('-') && identifier_at(flags, 1).contains('x');
    }
    shell_function_name(t)
}

const POWERSHELL_SURFACE_WORDS: &[&str] = &[
    "function",
    "filter",
    "workflow",
    "class",
    "enum",
    "param",
    "export-modulemember",
    "[cmdletbinding",
    "$global:",
];

fn powershell_line_is_surface(line: &[char], _index: usize) -> bool {
    let t = chars(&trimmed(line).iter().collect::<String>().to_lowercase());
    POWERSHELL_SURFACE_WORDS
        .iter()
        .any(|w| starts_at(&t, 0, w) && (w.ends_with(':') || !is_ident_char(at(&t, w.len()))))
}

type LineIsSurface = fn(&[char], usize) -> bool;

fn surface_for(language: &str) -> Option<LineIsSurface> {
    match language {
        "js" => Some(js_line_is_surface),
        "python" => Some(python_line_is_surface),
        "go" => Some(go_line_is_surface),
        "rust" => Some(rust_line_is_surface),
        "shell" => Some(shell_line_is_surface),
        "powershell" => Some(powershell_line_is_surface),
        _ => None,
    }
}

fn base_name(file_path: &str) -> String {
    file_path
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_lowercase()
}

fn whole_file_is_surface(file_path: &str, language: &str) -> bool {
    let base = base_name(file_path);
    (language == "js"
        && [".d.ts", ".d.mts", ".d.cts"]
            .iter()
            .any(|s| base.ends_with(s)))
        || (language == "python" && base == "__init__.py")
}

fn text_touches_surface(text: &str, line_is_surface: LineIsSurface) -> bool {
    let t = chars(text);
    let mut index = 0;
    let mut start = 0;
    for i in 0..=t.len() {
        if i == t.len() || matches!(t[i], '\n' | '\r') {
            if line_is_surface(&t[start..i], index) {
                return true;
            }
            index += 1;
            start = i + 1;
        }
    }
    false
}

const MAX_OPENER_SCAN: i64 = 4 * 1024 * 1024;
const JS_BODY_KINDS: &[&str] = &["function", "async"];
const JS_MEMBER_KINDS: &[&str] = &["class", "abstract"];
const JS_CONTAINER_KINDS: &[&str] = &[
    "interface",
    "enum",
    "type",
    "namespace",
    "module",
    "const",
    "let",
    "var",
    "declare",
    "{",
];
const RUST_CONTAINER_KINDS: &[&str] = &["enum", "struct", "union", "trait", "use"];

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    All,
    Members,
    Fields,
}

fn indent_of(line: &[char]) -> &[char] {
    &line[..skip_spaces(line, 0)]
}

fn line_at(text: &[char], start: usize) -> (&[char], usize) {
    let end = line_end_at(text, start);
    let crlf = at(text, end) == Some('\r') && at(text, end + 1) == Some('\n');
    (&text[start..end], end + if crlf { 2 } else { 1 })
}

fn is_comment_line(t: &[char]) -> bool {
    ["//", "/*", "*", "#", "@"]
        .iter()
        .any(|p| starts_at(t, 0, p))
}

fn is_blank_line(line: &[char]) -> bool {
    js_trim(&line.iter().collect::<String>()).is_empty()
}

fn enclosing_opener(text: &[char], from: usize, budget: &mut i64) -> Option<usize> {
    let mut end = line_start_of(text, from);
    while end > 0 {
        let mut last = end - 1;
        if text[last] == '\n' && last > 0 && text[last - 1] == '\r' {
            last -= 1;
        }
        let start = line_start_of(text, last);
        *budget -= (end - start) as i64;
        if *budget < 0 {
            return None;
        }
        let line = &text[start..last];
        end = start;
        if is_blank_line(line) || is_space(at(line, 0)) {
            continue;
        }
        if matches!(line[0], '}' | ']' | ')') {
            return None;
        }
        if is_comment_line(line) {
            continue;
        }
        return Some(start);
    }
    None
}

fn js_container_kind(opener: &[char]) -> Option<Kind> {
    let t = chars(trim_end(&opener.iter().collect::<String>()));
    let t = &t[..];
    let body_like = find_seq(t, &['=', '>'], 0).is_some() || contains_word(t, "function");
    if contains_word(t, "exports") {
        return (!body_like && matches!(t.last(), Some('{' | '[' | '('))).then_some(Kind::All);
    }
    if !leading_word(t, "export") {
        return None;
    }
    let mut rest = &t[skip_spaces(t, 6)..];
    if leading_word(rest, "default") {
        rest = &rest[skip_spaces(rest, 7)..];
    }
    if JS_BODY_KINDS.iter().any(|w| leading_word(rest, w)) {
        return None;
    }
    if JS_MEMBER_KINDS.iter().any(|w| leading_word(rest, w)) {
        return Some(Kind::Members);
    }
    if at(rest, 0) == Some('{') {
        return Some(Kind::All);
    }
    if !JS_CONTAINER_KINDS.iter().any(|w| leading_word(rest, w)) {
        return None;
    }
    (!body_like).then_some(Kind::All)
}

fn container_kind(opener: &[char], language: &str) -> Option<Kind> {
    match language {
        "js" => js_container_kind(opener),
        "python" => {
            if find_seq(opener, &chars("__all__"), 0).is_some() {
                return Some(Kind::All);
            }
            (leading_word(opener, "class")
                && python_name_is_public(&identifier_at(opener, skip_spaces(opener, 5))))
            .then_some(Kind::Fields)
        }
        "rust" if leading_word(opener, "pub") => {
            let text: String = opener.iter().collect();
            let words: Vec<&str> = text
                .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .collect();
            RUST_CONTAINER_KINDS
                .iter()
                .any(|w| words.contains(w))
                .then_some(Kind::Members)
        }
        _ => None,
    }
}

fn member_indent(text: &[char], opener_start: usize) -> Option<String> {
    let mut pos = line_at(text, opener_start).1;
    while pos < text.len() {
        let (line, next) = line_at(text, pos);
        if !is_blank_line(line) {
            return Some(indent_of(line).iter().collect());
        }
        pos = next;
    }
    None
}

fn is_member_line(line: &str, indent: Option<&str>, kind: Kind) -> bool {
    let Some(indent) = indent.filter(|i| !i.is_empty()) else {
        return false;
    };
    let line = chars(line);
    let own: String = indent_of(&line).iter().collect();
    if own != indent {
        return false;
    }
    let t = &line[indent.chars().count()..];
    if t.is_empty() || matches!(t[0], '}' | ']' | ')') || is_comment_line(t) {
        return false;
    }
    if kind != Kind::Fields {
        return true;
    }
    let name = identifier_at(t, 0);
    let skip = skip_spaces(t, name.len());
    let after = at(t, skip);
    python_name_is_public(&name)
        && is_letter(name.chars().next())
        && (after == Some(':') || (after == Some('=') && at(t, skip + 1) != Some('=')))
}

fn container_touches_surface(
    pairs: &[(String, String, bool)],
    file_text: Option<&str>,
    language: &str,
) -> bool {
    let Some(file_text) = file_text else {
        return false;
    };
    if utf16_len(file_text) > MAX_FILE_CHARS {
        return false;
    }
    let text = chars(file_text);
    let mut budget = MAX_OPENER_SCAN;
    for (old_string, new_string, _) in pairs {
        if old_string.is_empty() {
            continue;
        }
        let old = chars(old_string);
        let Some(pos) = find_seq(&text, &old, 0) else {
            continue;
        };
        let opener = enclosing_opener(&text, pos, &mut budget);
        if budget < 0 {
            return true;
        }
        let Some(opener) = opener else { continue };
        let Some(kind) = container_kind(line_at(&text, opener).0, language) else {
            continue;
        };
        if kind == Kind::All {
            return true;
        }
        let indent = member_indent(&text, opener);
        let start = line_start_of(&text, pos);
        let end = line_end_at(&text, pos + old.len());
        let before = slice(&text, start, end);
        let after = format!(
            "{}{}{}",
            slice(&text, start, pos),
            new_string,
            slice(&text, pos + old.len(), end)
        );
        let joined = format!("{before}\n{after}");
        if split_lines(&joined)
            .iter()
            .any(|line| is_member_line(line, indent.as_deref(), kind))
        {
            return true;
        }
    }
    false
}

const DATA_WORDS: &[&str] = &[
    "json",
    "jsonl",
    "ndjson",
    "yaml",
    "yml",
    "csv",
    "tsv",
    "xml",
    "toml",
    "ini",
    "parquet",
    "avro",
    "arrow",
    "pickle",
    "protobuf",
    "serde",
    "serialize",
    "serializer",
    "serialise",
    "deserialize",
    "deserializer",
    "deserialise",
    "marshal",
    "unmarshal",
    "schema",
    "schemas",
    "sql",
    "sqlite",
    "sqlite3",
    "postgres",
    "mysql",
    "mongo",
    "mongodb",
    "database",
    "db",
    "cursor",
    "migration",
    "migrations",
    "orm",
    "dataframe",
    "pandas",
    "date",
    "dates",
    "datetime",
    "timestamp",
    "timestamps",
    "strftime",
    "strptime",
    "isoformat",
    "iso",
    "iso8601",
    "timezone",
    "tz",
    "utc",
    "epoch",
    "dayjs",
    "moment",
    "luxon",
    "instant",
    "fs",
    "fopen",
    "fread",
    "fwrite",
    "fgets",
    "ioutil",
    "bufio",
    "pathlib",
    "shutil",
    "readfile",
    "writefile",
    "fstream",
    "ifstream",
    "ofstream",
    "chrono",
    "zoneinfo",
    "pytz",
    "tzinfo",
    "temporal",
    "base64",
    "encoding",
    "charset",
    "codec",
    "msgpack",
    "bson",
    "cbor",
    "xlsx",
    "storage",
    "cookie",
    "cookies",
    "redis",
    "prisma",
    "knex",
    "sequelize",
    "mongoose",
    "typeorm",
    "drizzle",
    "sqlalchemy",
    "jdbc",
    "firestore",
    "dynamodb",
];
const DATA_PAIRS: &[(&str, &str)] = &[
    ("read", "file"),
    ("write", "file"),
    ("append", "file"),
    ("open", "file"),
    ("read", "text"),
    ("write", "text"),
    ("read", "bytes"),
    ("write", "bytes"),
    ("read", "to"),
    ("read", "lines"),
    ("write", "lines"),
    ("read", "all"),
    ("file", "reader"),
    ("file", "writer"),
    ("file", "stream"),
    ("read", "csv"),
    ("to", "csv"),
    ("time", "now"),
    ("time", "parse"),
    ("time", "unix"),
    ("time", "since"),
    ("time", "format"),
    ("time", "time"),
    ("time", "duration"),
    ("time", "zone"),
    ("time", "stamp"),
    ("system", "time"),
];
const SQL_PAIRS: &[(&str, &str)] = &[
    ("select", "from"),
    ("insert", "into"),
    ("delete", "from"),
    ("create", "table"),
    ("alter", "table"),
    ("drop", "table"),
    ("update", "set"),
];
const SHELL_DATA_WORDS: &[&str] = &[
    "curl", "wget", "jq", "yq", "xmllint", "psql", "tee", "iwr", "irm", "clixml",
];
const SHELL_DATA_PAIRS: &[(&str, &str)] = &[
    ("out", "file"),
    ("get", "content"),
    ("set", "content"),
    ("add", "content"),
    ("web", "request"),
    ("rest", "method"),
];
const NULL_TARGETS: &[&str] = &["/dev/null", "/dev/stdout", "/dev/stderr", "$null", "nul"];

fn words(text: &[char]) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut prev: Option<char> = None;
    for i in 0..=text.len() {
        let ch = at(text, i);
        let alnum = ch.is_some_and(|c| c.is_ascii_alphanumeric());
        let boundary = alnum
            && !word.is_empty()
            && ((is_upper(ch) && !is_upper(prev) && !prev.is_some_and(|p| p.is_ascii_digit()))
                || (is_upper(ch)
                    && is_upper(prev)
                    && at(text, i + 1).is_some_and(|n| n.is_ascii_lowercase())));
        if !alnum || boundary {
            if !word.is_empty() {
                let call = !alnum && at(text, skip_spaces(text, i)) == Some('(');
                out.push((word.to_lowercase(), call));
            }
            word.clear();
            if let (true, Some(c)) = (alnum, ch) {
                word.push(c);
            }
        } else if let Some(c) = ch {
            word.push(c);
        }
        prev = ch;
    }
    out
}

fn redirect_target_is_file(text: &[char], from: usize) -> bool {
    let start = skip_spaces(text, from);
    if matches!(at(text, start), None | Some('\n' | '\r' | '&')) {
        return false;
    }
    let rest = chars(&slice(text, start, start + 12).to_lowercase());
    !NULL_TARGETS.iter().any(|target| {
        let n = target.len();
        starts_at(&rest, 0, target) && !is_ident_char(at(&rest, n)) && at(&rest, n) != Some('.')
    })
}

fn shell_redirects_file(text: &[char]) -> bool {
    for i in 0..text.len() {
        let prev = i.checked_sub(1).and_then(|p| at(text, p));
        match text[i] {
            '>' => {
                if matches!(prev, Some('-' | '=' | '>')) {
                    continue;
                }
                let mut pos = i + 1;
                if matches!(at(text, pos), Some('>' | '|')) {
                    pos += 1;
                }
                if matches!(at(text, pos), Some('=' | '&')) {
                    continue;
                }
                if redirect_target_is_file(text, pos) {
                    return true;
                }
            }
            '<' => {
                let next = at(text, i + 1);
                if prev == Some('<') || matches!(next, Some('<' | '(' | '&' | '#' | '=')) {
                    continue;
                }
                if redirect_target_is_file(text, i + 1) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

fn text_touches_data(text: &str, language: &str) -> bool {
    let t = chars(text);
    let shell = matches!(language, "shell" | "powershell" | "batch");
    if shell && shell_redirects_file(&t) {
        return true;
    }
    let mut seen = std::collections::HashSet::new();
    let mut previous = String::new();
    for (word, call) in words(&t) {
        let w = word.as_str();
        let pair = |pairs: &[(&str, &str)]| pairs.iter().any(|(a, b)| previous == *a && w == *b);
        if DATA_WORDS.contains(&w) {
            return true;
        }
        if shell && (SHELL_DATA_WORDS.contains(&w) || pair(SHELL_DATA_PAIRS)) {
            return true;
        }
        if (w == "open" && call) || pair(DATA_PAIRS) {
            return true;
        }
        seen.insert(word.clone());
        previous = word;
    }
    SQL_PAIRS
        .iter()
        .any(|(a, b)| seen.contains(*a) && seen.contains(*b))
}

pub fn language_for(file_path: Option<&str>) -> Option<&'static str> {
    let file_path = file_path.filter(|p| !p.is_empty())?;
    let base = base_name(file_path);
    let dot = base.rfind('.').filter(|&d| d > 0)?;
    let ext = &base[dot..];
    LANGUAGE_BY_EXT
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, lang)| *lang)
}

type Pairs = Vec<(String, String, bool)>;

fn change_texts(input: &Value) -> Option<(Vec<String>, Pairs)> {
    let tool = input.get("tool").and_then(Value::as_str);
    if tool == Some("Write") {
        let content = input.get("content")?.as_str()?;
        return Some((vec![content.to_string()], Vec::new()));
    }
    if tool != Some("Edit") {
        return None;
    }
    let edits = input.get("edits")?.as_array()?;
    if edits.is_empty() || edits.len() > MAX_EDITS {
        return None;
    }
    let mut pairs = Vec::with_capacity(edits.len());
    for entry in edits {
        let old_string = entry.get("old_string")?.as_str()?;
        let new_string = entry.get("new_string")?.as_str()?;
        let replace_all = entry.get("replace_all") == Some(&Value::Bool(true));
        pairs.push((old_string.to_string(), new_string.to_string(), replace_all));
    }
    let sides = pairs
        .iter()
        .flat_map(|(o, n, _)| [o.clone(), n.clone()])
        .collect();
    Some((sides, pairs))
}

fn within_bounds(sides: &[String]) -> bool {
    let mut total = 0;
    for side in sides {
        if side.len() > MAX_SIDE_BYTES {
            return false;
        }
        total += side.len();
        if total > MAX_TOTAL_BYTES {
            return false;
        }
    }
    true
}

pub fn profile_change(input: &Value) -> ChangeProfile {
    if !input.is_object() {
        return UNKNOWN_PROFILE;
    }
    let file_path = input.get("filePath").and_then(Value::as_str);
    let Some(language) = language_for(file_path) else {
        return UNKNOWN_PROFILE;
    };
    let file_path = file_path.unwrap_or_default();
    let Some((sides, pairs)) = change_texts(input) else {
        return UNKNOWN_PROFILE;
    };
    if !within_bounds(&sides) {
        return UNKNOWN_PROFILE;
    }
    let tool = input.get("tool").and_then(Value::as_str);
    let file_text = input.get("fileText").and_then(Value::as_str);
    let line_is_surface = surface_for(language);
    let touches_public_surface = tool == Some("Write")
        || match line_is_surface {
            None => true,
            Some(f) => {
                whole_file_is_surface(file_path, language)
                    || sides.iter().any(|side| text_touches_surface(side, f))
                    || container_touches_surface(&pairs, file_text, language)
            }
        };
    let touches_data = sides.iter().any(|side| text_touches_data(side, language));
    let trivial = tool == Some("Edit")
        && trivial_in_file(&pairs, file_text, &lex_spec_for(file_path, language));
    ChangeProfile {
        known: true,
        language: Some(language),
        touches_public_surface,
        touches_data,
        trivial,
    }
}
