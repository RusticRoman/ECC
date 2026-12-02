use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;

use crate::common::fs::node_tmpdir;
use crate::common::js::sha1_hex;
use crate::common::session::hook_session_id;
use crate::{root, Env};

pub static JS_TS_EXT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.(?:[cm]?[jt]s|[jt]sx)$").unwrap());

pub fn accumulator_file(raw: &str, env: &Env) -> PathBuf {
    let session = hook_session_id(raw, env);
    let raw_id = if session.is_empty() {
        sha1_hex(root::cwd().display().to_string().as_str())[..12].to_string()
    } else {
        session
    };
    let id: String = raw_id
        .chars()
        .flat_map(|c| {
            let keep = c.is_ascii_alphanumeric() || c == '_' || c == '-';
            let (ch, count) = if keep { (c, 1) } else { ('_', c.len_utf16()) };
            std::iter::repeat_n(ch, count)
        })
        .take(64)
        .collect();
    node_tmpdir(env).join(format!("ecc-edited-{id}.txt"))
}
