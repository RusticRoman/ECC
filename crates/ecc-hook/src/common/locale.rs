use std::cmp::Ordering;

const PUNCTUATION: &str = "\t\n\u{b}\u{c}\r _-,;:!?.'\"()[]{}@*/\\&#%`^+<=>|~$";
const LATIN1_BASE: &str = "aaaaaaaceeeeiiiidnoooooxouuuuyty";
const LATIN1_ACCENT: [u8; 32] = [
    1, 2, 3, 4, 5, 6, 7, 8, 1, 2, 3, 5, 1, 2, 3, 5, 9, 4, 1, 2, 3, 4, 5, 0, 10, 1, 2, 3, 5, 2, 9, 5,
];

fn weights(c: char) -> Option<(u32, u8, u8)> {
    if let Some(index) = PUNCTUATION.chars().position(|p| p == c) {
        return Some((1 + index as u32, 0, 0));
    }
    if c.is_ascii_control() {
        return None;
    }
    if c.is_ascii_digit() {
        return Some((100 + c as u32 - '0' as u32, 0, 0));
    }
    let upper = u8::from(c.is_uppercase());
    if c.is_ascii_alphabetic() {
        return Some((200 + c.to_ascii_lowercase() as u32 - 'a' as u32, 0, upper));
    }
    let code = c as u32;
    if (0xC0..=0xFF).contains(&code) && code != 0xD7 && code != 0xF7 && code != 0xDF {
        let slot = (code & 0x1F) as usize;
        if let Some(base) = LATIN1_BASE.chars().nth(slot) {
            if base != 'x' {
                return Some((200 + base as u32 - 'a' as u32, LATIN1_ACCENT[slot], upper));
            }
        }
    }
    let lower = c.to_lowercase().next().unwrap_or(c);
    Some((1000 + lower as u32, 0, upper))
}

pub fn locale_compare(left: &str, right: &str) -> Ordering {
    let key = |text: &str| -> Vec<(u32, u8, u8)> { text.chars().filter_map(weights).collect() };
    let (a, b) = (key(left), key(right));
    let primary = |k: &[(u32, u8, u8)]| k.iter().map(|w| w.0).collect::<Vec<_>>();
    let secondary = |k: &[(u32, u8, u8)]| k.iter().map(|w| w.1).collect::<Vec<_>>();
    let tertiary = |k: &[(u32, u8, u8)]| k.iter().map(|w| w.2).collect::<Vec<_>>();
    primary(&a)
        .cmp(&primary(&b))
        .then_with(|| secondary(&a).cmp(&secondary(&b)))
        .then_with(|| tertiary(&a).cmp(&tertiary(&b)))
}
