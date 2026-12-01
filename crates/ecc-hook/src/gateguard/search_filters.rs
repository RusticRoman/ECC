use std::collections::BTreeSet;
use std::sync::OnceLock;

use regex::Regex;

use crate::common::js::{js_trim, utf16_len};
use crate::common::project::regex;

pub const POWERSHELL_SEARCHES: [&str; 4] = ["get-childitem", "gci", "select-string", "sls"];

pub fn is_powershell_search(kind: &str) -> bool {
    POWERSHELL_SEARCHES.contains(&kind)
}

const VALUE_FLAGS: &[&str] = &[
    "-e",
    "-f",
    "-g",
    "-t",
    "-T",
    "-m",
    "-A",
    "-B",
    "-C",
    "--regexp",
    "--file",
    "--type",
    "--type-not",
    "--type-add",
    "--type-clear",
    "--glob",
    "--iglob",
    "--include",
    "--exclude",
    "--exclude-dir",
    "--exclude-from",
    "--ignore-file",
    "--max-count",
    "--replace",
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-type",
    "-maxdepth",
    "-mindepth",
    "-newer",
    "-regex",
    "-size",
    "-user",
    "-group",
    "-perm",
];

const LS_VALUE_FLAGS: &[&str] = &["-I", "--ignore", "--hide"];

const TREE_VALUE_FLAGS: &[&str] = &["-L", "-P", "-I", "-o"];

const RG_TYPE_GLOBS: &[(&str, &[&str])] = &[
    ("c", &["*.[chH]", "*.[chH].in", "*.cats"]),
    ("cmake", &["*.cmake", "CMakeLists.txt"]),
    ("config", &["*.cfg", "*.conf", "*.config", "*.ini"]),
    (
        "cpp",
        &[
            "*.[ChH]",
            "*.[ChH].in",
            "*.[ch]pp",
            "*.[ch]pp.in",
            "*.[ch]xx",
            "*.[ch]xx.in",
            "*.cc",
            "*.cc.in",
            "*.hh",
            "*.hh.in",
            "*.inl",
        ],
    ),
    ("cs", &["*.cs"]),
    ("csharp", &["*.cs"]),
    ("css", &["*.css", "*.scss"]),
    ("csv", &["*.csv"]),
    ("dart", &["*.dart"]),
    ("docker", &["*Dockerfile*"]),
    (
        "elixir",
        &["*.eex", "*.ex", "*.exs", "*.heex", "*.leex", "*.livemd"],
    ),
    ("erlang", &["*.erl", "*.hrl"]),
    ("go", &["*.go"]),
    ("graphql", &["*.graphql", "*.graphqls"]),
    ("h", &["*.h", "*.hh", "*.hpp"]),
    ("html", &["*.ejs", "*.htm", "*.html"]),
    ("java", &["*.java", "*.jsp", "*.jspx", "*.properties"]),
    ("js", &["*.cjs", "*.js", "*.jsx", "*.mjs", "*.vue"]),
    ("json", &["*.json", "*.sarif", "composer.lock"]),
    ("jsonl", &["*.jsonl"]),
    ("kotlin", &["*.kt", "*.kts"]),
    ("lua", &["*.lua"]),
    (
        "make",
        &[
            "*.mak",
            "*.mk",
            "[Gg][Nn][Uu]makefile",
            "[Gg][Nn][Uu]makefile.am",
            "[Gg][Nn][Uu]makefile.in",
            "[Mm]akefile",
            "[Mm]akefile.am",
            "[Mm]akefile.in",
        ],
    ),
    (
        "markdown",
        &[
            "*.markdown",
            "*.md",
            "*.mdown",
            "*.mdwn",
            "*.mdx",
            "*.mkd",
            "*.mkdn",
        ],
    ),
    (
        "md",
        &[
            "*.markdown",
            "*.md",
            "*.mdown",
            "*.mdwn",
            "*.mdx",
            "*.mkd",
            "*.mkdn",
        ],
    ),
    (
        "php",
        &[
            "*.php", "*.php3", "*.php4", "*.php5", "*.php7", "*.php8", "*.pht", "*.phtml",
        ],
    ),
    ("protobuf", &["*.proto"]),
    ("ps", &["*.cdxml", "*.ps1", "*.ps1xml", "*.psd1", "*.psm1"]),
    ("py", &["*.py", "*.pyi"]),
    ("python", &["*.py", "*.pyi"]),
    (
        "ruby",
        &[
            "*.gemspec",
            "*.rb",
            "*.rbw",
            ".irbrc",
            "Gemfile",
            "Rakefile",
            "config.ru",
        ],
    ),
    ("rust", &["*.rs"]),
    ("scala", &["*.sbt", "*.scala"]),
    (
        "sh",
        &[
            "*.bash",
            "*.bashrc",
            "*.csh",
            "*.cshrc",
            "*.ksh",
            "*.kshrc",
            "*.sh",
            "*.tcsh",
            "*.zsh",
            ".bash_login",
            ".bash_logout",
            ".bash_profile",
            ".bashrc",
            ".cshrc",
            ".kshrc",
            ".login",
            ".logout",
            ".profile",
            ".tcshrc",
            ".zlogin",
            ".zlogout",
            ".zprofile",
            ".zshenv",
            ".zshrc",
            "bash_login",
            "bash_logout",
            "bash_profile",
            "bashrc",
            "profile",
            "zlogin",
            "zlogout",
            "zprofile",
            "zshenv",
            "zshrc",
        ],
    ),
    ("sql", &["*.psql", "*.sql"]),
    ("svelte", &["*.svelte"]),
    ("swift", &["*.swift"]),
    ("toml", &["*.toml", "Cargo.lock"]),
    ("ts", &["*.cts", "*.mts", "*.ts", "*.tsx"]),
    ("txt", &["*.txt"]),
    ("typescript", &["*.cts", "*.mts", "*.ts", "*.tsx"]),
    ("vue", &["*.vue"]),
    (
        "xml",
        &[
            "*.dtd",
            "*.rng",
            "*.sch",
            "*.xhtml",
            "*.xjb",
            "*.xml",
            "*.xml.dist",
            "*.xsd",
            "*.xsl",
            "*.xslt",
        ],
    ),
    ("yaml", &["*.yaml", "*.yml"]),
];

pub fn rg_type_globs(name: &str) -> Option<&'static [&'static str]> {
    RG_TYPE_GLOBS
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, globs)| *globs)
}

const POWERSHELL_FILTER_PARAMS: [&str; 3] = ["filter", "include", "exclude"];

const POWERSHELL_COMMON_PARAMS: &[&str] = &[
    "verbose",
    "debug",
    "erroraction",
    "warningaction",
    "informationaction",
    "progressaction",
    "errorvariable",
    "warningvariable",
    "informationvariable",
    "outvariable",
    "outbuffer",
    "pipelinevariable",
];

const POWERSHELL_CHILDITEM_PARAMS: &[&str] = &[
    "path",
    "literalpath",
    "filter",
    "include",
    "exclude",
    "recurse",
    "depth",
    "force",
    "name",
    "attributes",
    "directory",
    "file",
    "hidden",
    "readonly",
    "system",
    "followsymlink",
];

const POWERSHELL_SELECTSTRING_PARAMS: &[&str] = &[
    "pattern",
    "path",
    "literalpath",
    "inputobject",
    "simplematch",
    "casesensitive",
    "quiet",
    "list",
    "noemphasis",
    "include",
    "exclude",
    "notmatch",
    "allmatches",
    "encoding",
    "context",
    "raw",
    "culture",
];

const POWERSHELL_PARAM_ALIASES: &[&str] = &[
    "s", "ad", "d", "af", "ah", "h", "ar", "as", "lp", "pspath", "vb", "db", "ea", "wa", "infa",
    "proga", "ev", "wv", "iv", "ov", "ob", "pv",
];

pub fn is_inside_dir(target_key: &str, dir_key: &str) -> bool {
    if dir_key.ends_with('/') {
        target_key.starts_with(dir_key)
    } else {
        target_key.starts_with(&format!("{dir_key}/"))
    }
}

pub fn is_value_flag(kind: &str, flag: &str) -> bool {
    match kind {
        "ls" | "git ls-files" => LS_VALUE_FLAGS.contains(&flag),
        "tree" => TREE_VALUE_FLAGS.contains(&flag),
        "fd" => VALUE_FLAGS.contains(&flag) || matches!(flag, "-E" | "--extension"),
        _ => VALUE_FLAGS.contains(&flag),
    }
}

const MAX_FILTER_GLOB_CHARS: usize = 256;
const MAX_BRACE_ALTERNATIVES: usize = 32;
const MAX_FILTERS_PER_SEARCH: usize = 32;
const FIND_NAME_FLAGS: [&str; 8] = [
    "-name",
    "-iname",
    "-path",
    "-ipath",
    "-wholename",
    "-iwholename",
    "-regex",
    "-iregex",
];
const FIND_BASENAME_FLAGS: [&str; 2] = ["-name", "-iname"];
const OPAQUE_FILTER_FLAGS: [&str; 3] =
    ["--exclude-from", "--ignore-file", "--exclude-per-directory"];
const EXCLUDE_LONG_FLAGS: [&str; 4] = ["--exclude", "--exclude-dir", "--ignore", "--hide"];
const LS_ONLY_EXCLUDE_FLAGS: [&str; 2] = ["--ignore", "--hide"];

fn git_exclude_pathspec() -> &'static Regex {
    static CELL: OnceLock<Regex> = OnceLock::new();
    regex(&CELL, r"^:(?:[!^]|\([^)]*(?-u:\b)exclude(?-u:\b)[^)]*\))")
}

pub(crate) fn is_redirect_arg(arg: &str) -> bool {
    matches!(
        arg.trim_start_matches(|c: char| c.is_ascii_digit())
            .chars()
            .next(),
        Some('<' | '>')
    )
}

pub(crate) fn has_glob_chars(text: &str) -> bool {
    text.contains(['*', '?', '[', '{'])
}

fn split_top_level_commas(value: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut current = String::new();
    for ch in value.chars() {
        if ch == '{' {
            depth += 1;
        } else if ch == '}' && depth > 0 {
            depth -= 1;
        }
        if ch == ',' && depth == 0 {
            parts.push(std::mem::take(&mut current));
        } else {
            current.push(ch);
        }
    }
    parts.push(current);
    parts
        .iter()
        .map(|part| js_trim(part).to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

fn expand_braces(glob: &str) -> Option<Vec<String>> {
    let chars: Vec<char> = glob.chars().collect();
    let Some(open) = chars.iter().position(|&c| c == '{') else {
        return Some(vec![glob.to_string()]);
    };
    let mut depth = 0usize;
    for i in open..chars.len() {
        if chars[i] == '{' {
            depth += 1;
        } else if chars[i] == '}' {
            depth -= 1;
            if depth == 0 {
                let head: String = chars[..open].iter().collect();
                let tail: String = chars[i + 1..].iter().collect();
                let inner: String = chars[open + 1..i].iter().collect();
                let mut options = split_top_level_commas(&inner);
                if chars.get(open + 1) == Some(&',') {
                    options.push(String::new());
                }
                let mut results = Vec::new();
                for option in options {
                    results.extend(expand_braces(&format!("{head}{option}{tail}"))?);
                    if results.len() > MAX_BRACE_ALTERNATIVES {
                        return None;
                    }
                }
                return Some(results);
            }
        }
    }
    Some(vec![glob.to_string()])
}

enum Token {
    Lit(char),
    One,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Star,
    Deep,
    Dirs,
}

fn glob_tokens(glob: &[char]) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < glob.len() {
        let ch = glob[i];
        if ch == '*' && glob.get(i + 1) == Some(&'*') {
            let dirs = glob.get(i + 2) == Some(&'/');
            tokens.push(if dirs { Token::Dirs } else { Token::Deep });
            i += if dirs { 2 } else { 1 };
        } else if ch == '*' {
            tokens.push(Token::Star);
        } else if ch == '?' {
            tokens.push(Token::One);
        } else if ch == '[' {
            let (token, end) = bracket_class(glob, i)?;
            tokens.push(token);
            i = end;
        } else {
            tokens.push(Token::Lit(ch));
        }
        i += 1;
    }
    Some(tokens)
}

fn bracket_class(glob: &[char], open: usize) -> Option<(Token, usize)> {
    let mut i = open + 1;
    let negated = matches!(glob.get(i), Some('!' | '^'));
    if negated {
        i += 1;
    }
    let mut ranges = Vec::new();
    let mut first = true;
    while i < glob.len() && (first || glob[i] != ']') {
        if glob.get(i + 1) == Some(&'-') && i + 2 < glob.len() && glob[i + 2] != ']' {
            ranges.push((glob[i], glob[i + 2]));
            i += 3;
        } else {
            ranges.push((glob[i], glob[i]));
            i += 1;
        }
        first = false;
    }
    if i >= glob.len() {
        return None;
    }
    Some((Token::Class { negated, ranges }, i))
}

fn class_matches(negated: bool, ranges: &[(char, char)], ch: char, case_sensitive: bool) -> bool {
    if ch == '/' {
        return false;
    }
    let in_ranges = |form: &str| {
        let mut chars = form.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => ranges.iter().any(|&(lo, hi)| c >= lo && c <= hi),
            _ => ranges
                .iter()
                .any(|(lo, hi)| form >= lo.to_string().as_str() && form <= hi.to_string().as_str()),
        }
    };
    let member = in_ranges(ch.encode_utf8(&mut [0; 4]))
        || (!case_sensitive
            && (in_ranges(&ch.to_lowercase().collect::<String>())
                || in_ranges(&ch.to_uppercase().collect::<String>())));
    member != negated
}

fn wildcard_match(tokens: &[Token], text: &str, case_sensitive: bool) -> bool {
    let text: Vec<char> = text.chars().collect();
    let n = text.len();
    let mut next = vec![false; n + 1];
    let mut row = vec![false; n + 1];
    next[n] = true;
    for token in tokens.iter().rev() {
        let mut after_slash = false;
        for j in (0..=n).rev() {
            row[j] = match token {
                Token::Lit(ch) => j < n && text[j] == *ch && next[j + 1],
                Token::One => j < n && text[j] != '/' && next[j + 1],
                Token::Class { negated, ranges } => {
                    j < n && class_matches(*negated, ranges, text[j], case_sensitive) && next[j + 1]
                }
                Token::Star => next[j] || (j < n && text[j] != '/' && row[j + 1]),
                Token::Deep => next[j] || (j < n && row[j + 1]),
                Token::Dirs => {
                    if j < n && text[j] == '/' && next[j + 1] {
                        after_slash = true;
                    }
                    next[j] || after_slash
                }
            };
        }
        std::mem::swap(&mut next, &mut row);
    }
    next[0]
}

fn normalize_filter_glob(glob: &str) -> String {
    let lowered = glob.to_lowercase().replace('\\', "/");
    let mut rest = lowered.as_str();
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    rest.trim_start_matches('/')
        .trim_end_matches('/')
        .to_string()
}

type CompiledGlob = Vec<Option<Vec<Token>>>;

fn compile_glob(glob: &str) -> Option<CompiledGlob> {
    if utf16_len(glob) > MAX_FILTER_GLOB_CHARS {
        return None;
    }
    let alternatives = expand_braces(glob)?;
    Some(
        alternatives
            .iter()
            .map(|alternative| glob_tokens(&alternative.chars().collect::<Vec<_>>()))
            .collect(),
    )
}

fn compiled_matches(
    compiled: &CompiledGlob,
    text: &str,
    malformed: bool,
    case_sensitive: bool,
) -> bool {
    compiled.iter().any(|tokens| {
        tokens.as_ref().map_or(malformed, |tokens| {
            wildcard_match(tokens, text, case_sensitive)
        })
    })
}

fn glob_matches(glob: &str, text: &str, malformed: bool, case_sensitive: bool) -> Option<bool> {
    compile_glob(glob).map(|compiled| compiled_matches(&compiled, text, malformed, case_sensitive))
}

pub fn contains_word(text: &str, word: &str) -> bool {
    let is_word =
        |ch: Option<char>| ch.is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if word.is_empty() {
        return false;
    }
    let mut from = 0;
    while let Some(found) = text[from..].find(word) {
        let at = from + found;
        let before = text[..at].chars().next_back();
        let after = text[at + word.len()..].chars().next();
        if !is_word(before) && !is_word(after) {
            return true;
        }
        from = at + text[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub type ResolveDir = Box<dyn Fn(&[String]) -> String>;

pub struct SearchCtx {
    pub target_key: String,
    pub resolve_dir: ResolveDir,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PathPattern {
    pub root: Vec<String>,
    pub glob: String,
    pub cross_segments: bool,
    pub ancestors: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filters {
    pub positives: Vec<String>,
    pub includes: Vec<String>,
    pub include_type_count: usize,
    pub exclusions: Vec<String>,
    pub exclusion_type_count: usize,
    pub opaque: bool,
    pub dropped: BTreeSet<usize>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SearchItem {
    pub filters: Filters,
    pub scopes: Option<Vec<Vec<String>>>,
    pub scope: Option<Vec<String>>,
    pub scope_patterns: Vec<Option<PathPattern>>,
    pub path_pattern: Option<PathPattern>,
    pub path_includes: bool,
}

fn target_segments(ctx: &SearchCtx) -> Vec<String> {
    ctx.target_key
        .to_lowercase()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

fn exclusion_covers_target(exclusion: &str, segments: &[String], stem: Option<&str>) -> bool {
    let glob = normalize_filter_glob(exclusion);
    if glob.is_empty() {
        return true;
    }
    if stem.is_some_and(|stem| contains_word(&glob, stem)) {
        return true;
    }
    let Some(compiled) = compile_glob(&glob) else {
        return !segments.is_empty();
    };
    (0..segments.len()).any(|start| {
        (start + 1..=segments.len())
            .any(|end| compiled_matches(&compiled, &segments[start..end].join("/"), true, false))
    })
}

pub fn filters_admit_target(item: &SearchItem, ctx: &SearchCtx, stem: Option<&str>) -> bool {
    let filters = &item.filters;
    if filters.opaque {
        return false;
    }
    let exclusions = &filters.exclusions;
    if exclusions.is_empty() {
        return true;
    }
    if exclusions.len() > MAX_FILTERS_PER_SEARCH {
        return false;
    }
    let type_start = exclusions
        .len()
        .saturating_sub(filters.exclusion_type_count);
    let segments = target_segments(ctx);
    !exclusions.iter().enumerate().any(|(index, exclusion)| {
        if index >= type_start {
            type_glob_matches_target(exclusion, ctx, true) != Some(false)
        } else {
            exclusion_covers_target(exclusion, &segments, stem)
        }
    })
}

fn type_glob_matches_target(glob: &str, ctx: &SearchCtx, exclusion: bool) -> Option<bool> {
    static WINDOWS_KEY: OnceLock<Regex> = OnceLock::new();
    let name = ctx.target_key.rsplit('/').next().unwrap_or("");
    if regex(&WINDOWS_KEY, r"(?i)^[a-z]:/|^//").is_match(&ctx.target_key) {
        return if exclusion {
            glob_matches(
                &normalize_filter_glob(glob),
                &name.to_lowercase(),
                true,
                false,
            )
        } else {
            None
        };
    }
    glob_matches(glob, name, false, true)
}

fn scope_relative_segments(item: &SearchItem, ctx: &SearchCtx) -> Vec<Vec<String>> {
    let scopes: Vec<&Vec<String>> = match (&item.scopes, &item.scope) {
        (Some(scopes), _) => scopes.iter().collect(),
        (None, Some(scope)) => vec![scope],
        (None, None) => Vec::new(),
    };
    let mut relatives = Vec::new();
    for parts in scopes {
        let scope = (ctx.resolve_dir)(parts);
        if is_inside_dir(&ctx.target_key, &scope) {
            let cut = scope.trim_end_matches('/').len() + 1;
            relatives.push(
                ctx.target_key[cut..]
                    .to_lowercase()
                    .split('/')
                    .map(str::to_string)
                    .collect(),
            );
        }
    }
    relatives
}

fn strip_leading_deep_dirs(glob: &str, any_slash: bool) -> &str {
    let mut rest = glob;
    loop {
        let next = rest.strip_prefix("**/").or_else(|| {
            if any_slash {
                rest.strip_prefix("**\\")
            } else {
                None
            }
        });
        match next {
            Some(stripped) => rest = stripped,
            None => return rest,
        }
    }
}

fn include_admits_target(include: &str, item: &SearchItem, ctx: &SearchCtx) -> bool {
    let glob = normalize_filter_glob(include);
    let unanchored = strip_leading_deep_dirs(&glob, false);
    if unanchored.is_empty() {
        return false;
    }
    if is_basename_glob(unanchored) {
        let segments = target_segments(ctx);
        return glob_matches(
            unanchored,
            segments.last().map_or("", String::as_str),
            false,
            false,
        ) == Some(true);
    }
    if !item.path_includes {
        return false;
    }
    scope_relative_segments(item, ctx).iter().any(|segments| {
        let starts = if unanchored == glob {
            1
        } else {
            segments.len()
        };
        (0..starts).any(|start| {
            glob_matches(unanchored, &segments[start..].join("/"), false, false) == Some(true)
        })
    })
}

pub fn includes_admit_target(item: &SearchItem, ctx: &SearchCtx) -> bool {
    if item
        .path_pattern
        .as_ref()
        .is_some_and(|pattern| !path_pattern_admits_target(pattern, ctx))
    {
        return false;
    }
    if !operand_patterns_admit_target(item, ctx) {
        return false;
    }
    let includes = &item.filters.includes;
    if includes.is_empty() {
        return true;
    }
    if includes.len() > MAX_FILTERS_PER_SEARCH {
        return false;
    }
    if item.filters.include_type_count > 0 {
        return includes
            .iter()
            .any(|glob| type_glob_matches_target(glob, ctx, false) == Some(true));
    }
    includes
        .iter()
        .any(|include| include_admits_target(include, item, ctx))
}

fn is_basename_glob(glob: &str) -> bool {
    !strip_leading_deep_dirs(glob, true).contains(['/', '\\'])
}

pub fn path_pattern_for(
    root: &[String],
    pattern: &str,
    cross_segments: bool,
    ancestors: bool,
) -> Option<PathPattern> {
    let segments: Vec<&str> = pattern.split(['/', '\\']).collect();
    let first_glob = segments
        .iter()
        .position(|segment| has_glob_chars(segment))?;
    let mut literal = segments[..first_glob].join("/");
    if literal.is_empty() && first_glob > 0 {
        literal = "/".to_string();
    }
    let mut root = root.to_vec();
    if !literal.is_empty() {
        root.push(literal);
    }
    Some(PathPattern {
        root,
        glob: segments[first_glob..].join("/"),
        cross_segments,
        ancestors,
    })
}

fn path_pattern_admits_target(pattern: &PathPattern, ctx: &SearchCtx) -> bool {
    static STARS: OnceLock<Regex> = OnceLock::new();
    let resolved = (ctx.resolve_dir)(&pattern.root);
    let root = resolved.trim_end_matches('/');
    if !is_inside_dir(&ctx.target_key, root) {
        return false;
    }
    let rel = ctx.target_key[root.len() + 1..].to_lowercase();
    let mut glob = normalize_filter_glob(&pattern.glob);
    if pattern.cross_segments {
        glob = regex(&STARS, r"\*+").replace_all(&glob, "**").into_owned();
    }
    let mut candidates = vec![rel.as_str()];
    if pattern.ancestors {
        let mut at = rel.rfind('/');
        while let Some(end) = at.filter(|&a| a > 0) {
            candidates.push(&rel[..end]);
            at = rel[..end].rfind('/');
        }
    }
    candidates
        .iter()
        .any(|text| glob_matches(&glob, text, false, false) == Some(true))
}

fn operand_patterns_admit_target(item: &SearchItem, ctx: &SearchCtx) -> bool {
    let patterns = &item.scope_patterns;
    let Some(scopes) = &item.scopes else {
        return true;
    };
    if !patterns.iter().any(Option::is_some) {
        return true;
    }
    scopes.iter().enumerate().any(|(index, parts)| {
        if let Some(Some(pattern)) = patterns.get(index) {
            return path_pattern_admits_target(pattern, ctx);
        }
        let scope = (ctx.resolve_dir)(parts);
        scope == ctx.target_key || is_inside_dir(&ctx.target_key, &scope)
    })
}

fn literal_basename(glob: &str) -> Option<String> {
    let normalized = normalize_filter_glob(glob);
    let last = normalized.rsplit('/').next().unwrap_or("");
    (!last.is_empty() && !has_glob_chars(last)).then(|| last.to_string())
}

pub fn confined_to_target_name(item: &SearchItem, ctx: &SearchCtx) -> bool {
    let name = ctx
        .target_key
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_lowercase();
    let names_only = |globs: &[&str]| {
        !globs.is_empty()
            && globs
                .iter()
                .all(|glob| literal_basename(glob).is_some_and(|base| base == name))
    };
    let includes: Vec<&str> = item.filters.includes.iter().map(String::as_str).collect();
    if names_only(&includes) {
        return true;
    }
    if item
        .path_pattern
        .as_ref()
        .is_some_and(|pattern| names_only(&[pattern.glob.as_str()]))
    {
        return true;
    }
    let patterns = &item.scope_patterns;
    if patterns.is_empty() || !patterns.iter().all(Option::is_some) {
        return false;
    }
    let globs: Vec<&str> = patterns.iter().flatten().map(|p| p.glob.as_str()).collect();
    names_only(&globs)
}

#[derive(Default)]
struct Builder {
    filters: Filters,
    type_includes: Vec<String>,
    type_exclusions: Vec<String>,
}

impl Builder {
    fn exclude(&mut self, value: &str, indexes: &[usize], separator: Option<char>) {
        let globs: Vec<&str> = match separator {
            Some(sep) => value.split(sep).collect(),
            None => vec![value],
        };
        for glob in globs {
            if !glob.is_empty() {
                self.filters.exclusions.push(glob.to_string());
            }
        }
        self.filters.dropped.extend(indexes);
    }

    fn include(&mut self, value: &str) {
        if !value.is_empty() {
            self.filters.includes.push(value.to_string());
        }
    }

    fn rg_type(&mut self, name: &str, indexes: &[usize], excluded: bool) {
        match rg_type_globs(name) {
            None => self.filters.opaque = true,
            Some(globs) if excluded => {
                self.type_exclusions
                    .extend(globs.iter().map(|g| g.to_string()));
                self.filters.dropped.extend(indexes);
            }
            Some(globs) => self
                .type_includes
                .extend(globs.iter().map(|g| g.to_string())),
        }
    }

    fn extension(&mut self, value: &str) {
        if value.is_empty() {
            return;
        }
        let ext = value.strip_prefix('.').unwrap_or(value);
        self.include(&format!("*.{ext}"));
    }

    fn resolve(self) -> Filters {
        let Builder {
            mut filters,
            type_includes,
            type_exclusions,
        } = self;
        if filters.includes.is_empty() {
            filters.include_type_count = type_includes.len();
            filters.includes = type_includes;
            filters.exclusion_type_count = type_exclusions.len();
            filters.exclusions.extend(type_exclusions);
        }
        filters
    }
}

pub fn grep_tool_filters(glob: Option<&str>, type_name: Option<&str>) -> Filters {
    let mut b = Builder::default();
    if let Some(name) = type_name.filter(|t| !t.is_empty()) {
        match rg_type_globs(name) {
            Some(globs) => b.type_includes = globs.iter().map(|g| g.to_string()).collect(),
            None => b.filters.opaque = true,
        }
    }
    if let Some(glob) = glob.filter(|g| !g.is_empty()) {
        for part in split_top_level_commas(glob) {
            match part.strip_prefix('!') {
                Some(excluded) => b.filters.exclusions.push(excluded.to_string()),
                None => {
                    b.filters.positives.push(part.clone());
                    b.filters.includes.push(part);
                }
            }
        }
    }
    b.resolve()
}

pub fn shell_search_filters(kind: &str, args: &[String]) -> Filters {
    let mut b = Builder::default();
    if kind == "find" {
        find_search_filters(args, &mut b.filters);
        return b.filters;
    }
    if is_powershell_search(kind) {
        powershell_search_filters(kind, args, &mut b.filters);
        return b.filters;
    }
    let mut i = 0;
    while i < args.len() {
        if is_redirect_arg(&args[i]) {
            break;
        }
        i += apply_shell_filter_arg(kind, args, i, &mut b) + 1;
    }
    b.resolve()
}

fn is_short_flag(arg: &str) -> bool {
    let mut chars = arg.chars();
    chars.next() == Some('-') && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
}

fn apply_shell_filter_arg(kind: &str, args: &[String], i: usize, b: &mut Builder) -> usize {
    let arg = args[i].as_str();
    if kind.starts_with("git ") && git_exclude_pathspec().is_match(arg) {
        let value = git_exclude_pathspec().replacen(arg, 1, "");
        b.exclude(&value, &[i], None);
        return 0;
    }
    if arg.starts_with("--") {
        let eq = arg.find('=').filter(|&e| e > 0);
        let name = eq.map_or(arg, |e| &arg[..e]);
        let has_next = eq.is_none() && i + 1 < args.len();
        let value = match eq {
            Some(e) => &arg[e + 1..],
            None if has_next => args[i + 1].as_str(),
            None => "",
        };
        let indexes: Vec<usize> = if has_next { vec![i, i + 1] } else { vec![i] };
        return if apply_long_filter(kind, name, value, &indexes, b) {
            indexes.len() - 1
        } else {
            0
        };
    }
    if !is_short_flag(arg) {
        return 0;
    }
    let letters = short_filter_letters(kind);
    let chars: Vec<char> = arg.chars().collect();
    for k in 1..chars.len() {
        let letter = chars[k];
        if !letters.contains(&letter) {
            if is_value_flag(kind, &format!("-{letter}")) {
                return usize::from(k == chars.len() - 1);
            }
            continue;
        }
        let attached: String = chars[k + 1..].iter().collect();
        let value = if !attached.is_empty() {
            attached.clone()
        } else {
            args.get(i + 1).cloned().unwrap_or_default()
        };
        let indexes: Vec<usize> = if !attached.is_empty() || i + 1 >= args.len() {
            vec![i]
        } else {
            vec![i, i + 1]
        };
        apply_short_filter(kind, letter, &value, &indexes, b);
        return indexes.len() - 1;
    }
    0
}

fn apply_long_filter(
    kind: &str,
    name: &str,
    value: &str,
    indexes: &[usize],
    b: &mut Builder,
) -> bool {
    if OPAQUE_FILTER_FLAGS.contains(&name)
        || (kind == "rg" && (name == "--type-add" || name == "--type-clear"))
    {
        b.filters.opaque = true;
    } else if kind == "rg" && (name == "--type" || name == "--type-not") {
        b.rg_type(value, indexes, name == "--type-not");
    } else if kind == "fd" && name == "--extension" {
        b.extension(value);
    } else if name == "--glob" || name == "--iglob" {
        match value.strip_prefix('!') {
            Some(excluded) => b.exclude(excluded, indexes, None),
            None => b.include(value),
        }
    } else if name == "--include" {
        b.include(value);
    } else if EXCLUDE_LONG_FLAGS.contains(&name)
        && (kind == "ls" || !LS_ONLY_EXCLUDE_FLAGS.contains(&name))
    {
        b.exclude(value, indexes, None);
    } else {
        return false;
    }
    true
}

fn short_filter_letters(kind: &str) -> &'static [char] {
    match kind {
        "rg" => &['g', 't', 'T'],
        "fd" => &['E', 'e'],
        "ls" => &['I'],
        "tree" => &['I', 'P'],
        "git ls-files" => &['x', 'X'],
        _ => &[],
    }
}

fn apply_short_filter(kind: &str, letter: char, value: &str, indexes: &[usize], b: &mut Builder) {
    if kind == "rg" && (letter == 't' || letter == 'T') {
        b.rg_type(value, indexes, letter == 'T');
    } else if kind == "fd" && letter == 'e' {
        b.extension(value);
    } else if kind == "rg" {
        match value.strip_prefix('!') {
            Some(excluded) => b.exclude(excluded, indexes, None),
            None => b.include(value),
        }
    } else if kind == "tree" && letter == 'P' {
        for part in value.split('|') {
            b.include(part);
        }
    } else if kind == "git ls-files" && letter == 'X' {
        b.filters.opaque = true;
    } else {
        b.exclude(value, indexes, (kind == "tree").then_some('|'));
    }
}

fn find_search_filters(args: &[String], filters: &mut Filters) {
    let mut negate_next = false;
    let mut negated_depth = 0usize;
    let mut depth = 0usize;
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if is_redirect_arg(arg) {
            break;
        }
        if arg == "-not" || arg == "!" {
            negate_next = true;
            filters.dropped.insert(i);
            i += 1;
            continue;
        }
        if arg == "(" {
            depth += 1;
            if negate_next && negated_depth == 0 {
                negated_depth = depth;
            }
            negate_next = false;
            i += 1;
            continue;
        }
        if arg == ")" {
            if negated_depth == depth {
                negated_depth = 0;
            }
            depth = depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if FIND_NAME_FLAGS.contains(&arg) && i + 1 < args.len() {
            let value = &args[i + 1];
            if negate_next || negated_depth > 0 || args.get(i + 2).is_some_and(|a| a == "-prune") {
                filters.exclusions.push(value.clone());
                filters.dropped.insert(i);
                filters.dropped.insert(i + 1);
            } else if FIND_BASENAME_FLAGS.contains(&arg) {
                filters.includes.push(value.clone());
            }
            i += 1;
        }
        negate_next = false;
        i += 1;
    }
}

fn powershell_param(kind: &str, arg: &str) -> (Option<&'static str>, Option<String>) {
    let colon = arg.find(':');
    let spelled = colon.map_or(&arg[1..], |c| &arg[1..c]).to_lowercase();
    let inline = colon.map(|c| arg[c + 1..].to_string());
    let own = if kind == "get-childitem" || kind == "gci" {
        POWERSHELL_CHILDITEM_PARAMS
    } else {
        POWERSHELL_SELECTSTRING_PARAMS
    };
    let params = || own.iter().chain(POWERSHELL_COMMON_PARAMS.iter()).copied();
    if spelled.is_empty() {
        return (None, inline);
    }
    if let Some(exact) = params()
        .chain(POWERSHELL_PARAM_ALIASES.iter().copied())
        .find(|p| *p == spelled)
    {
        return (Some(exact), inline);
    }
    let matches: Vec<&'static str> = params()
        .filter(|param| param.starts_with(&spelled))
        .collect();
    (
        if matches.len() == 1 {
            Some(matches[0])
        } else {
            None
        },
        inline,
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct PowershellFilter {
    pub name: &'static str,
    pub globs: Vec<String>,
    pub end: usize,
}

pub fn powershell_filter_arg(kind: &str, args: &[String], i: usize) -> Option<PowershellFilter> {
    if !is_short_flag(&args[i]) {
        return None;
    }
    let (name, inline) = powershell_param(kind, &args[i]);
    let name = name.filter(|n| POWERSHELL_FILTER_PARAMS.contains(n))?;
    let inline = inline.filter(|s| !s.is_empty());
    let first = if inline.is_some() { i } else { i + 1 };
    if first >= args.len() {
        return Some(PowershellFilter {
            name,
            globs: Vec::new(),
            end: i,
        });
    }
    let mut end = first;
    while end + 1 < args.len() && (args[end].ends_with(',') || args[end + 1].starts_with(',')) {
        end += 1;
    }
    let mut parts = vec![inline.unwrap_or_else(|| args[first].clone())];
    parts.extend(args[first + 1..=end].iter().cloned());
    Some(PowershellFilter {
        name,
        globs: split_top_level_commas(&parts.join(",")),
        end,
    })
}

fn powershell_search_filters(kind: &str, args: &[String], filters: &mut Filters) {
    let mut i = 0;
    while i < args.len() {
        if let Some(filter) = powershell_filter_arg(kind, args, i) {
            if filter.name == "exclude" {
                filters.exclusions.extend(filter.globs);
                filters.dropped.extend(i..=filter.end);
            } else {
                filters
                    .includes
                    .extend(filter.globs.into_iter().filter(|g| !g.is_empty()));
            }
            i = filter.end;
        } else if is_short_flag(&args[i]) && powershell_param(kind, &args[i]).0.is_none() {
            filters.dropped.insert(i);
            if !args[i].contains(':') && i + 1 < args.len() && !args[i + 1].starts_with('-') {
                filters.dropped.insert(i + 1);
            }
        }
        i += 1;
    }
}
