use std::io::{Cursor, Read};
use std::time::Duration;

use ecc_hook::common::js::Json;
use ecc_hook::input::read_bounded;

const LONE: &str = r#"{"tool_name":"Bash\ud800","tool_input":{"command":"x\udc00y"}}"#;

struct OpenPipe(Option<Vec<u8>>);

impl Read for OpenPipe {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.0.take() {
            Some(bytes) => {
                buf[..bytes.len()].copy_from_slice(&bytes);
                Ok(bytes.len())
            }
            None => {
                std::thread::sleep(Duration::from_secs(30));
                Ok(0)
            }
        }
    }
}

#[test]
fn lone_surrogate_input_parses_like_json_parse() {
    //! Lone surrogate escapes are accepted like JSON.parse, decoding to U+FFFD, so the input is complete and parseable.
    let input = read_bounded(
        OpenPipe(Some(LONE.as_bytes().to_vec())),
        1 << 20,
        false,
        100,
        &mut |_| {},
    );
    assert!(!input.truncated);
    assert_eq!(input.context.tool_name, "Bash\u{fffd}");

    let input = read_bounded(
        Cursor::new(LONE.as_bytes().to_vec()),
        1 << 20,
        false,
        0,
        &mut |_| {},
    );
    assert!(!input.truncated);
    let parsed = Json::parse(&input.raw).expect("lone surrogate rejected");
    assert_eq!(parsed.get_str("tool_name"), Some("Bash\u{fffd}"));
    let command = parsed.get("tool_input").and_then(|t| t.get_str("command"));
    assert_eq!(command, Some("x\u{fffd}y"));

    let paired = Json::parse(&format!("{{\"a\":\"{0}ud83d{0}ude00{0}{0}ud800\"}}", '\\')).unwrap();
    assert_eq!(paired.get_str("a"), Some("\u{1f600}\\ud800"));
}
