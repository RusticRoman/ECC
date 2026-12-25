#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rates {
    pub input: f64,
    pub output: f64,
    pub cache_write: f64,
    pub cache_read: f64,
}

const fn rates(input: f64, output: f64, cache_write: f64, cache_read: f64) -> Rates {
    Rates {
        input,
        output,
        cache_write,
        cache_read,
    }
}

const HAIKU: Rates = rates(1.00, 5.0, 1.25, 0.10);
const HAIKU55: Rates = rates(0.10, 0.5, 0.125, 0.01);
const HAIKU55_LONG: Rates = rates(0.50, 2.5, 0.625, 0.05);
const SONNET: Rates = rates(3.00, 15.0, 3.75, 0.30);
const SONNET5: Rates = rates(2.00, 10.0, 2.50, 0.20);
const SONNET55: Rates = rates(2.00, 10.0, 2.50, 0.10);
const OPUS: Rates = rates(5.00, 25.0, 6.25, 0.50);
const OPUS55: Rates = rates(4.00, 20.0, 5.00, 0.20);
const OPUS_LEGACY: Rates = rates(15.00, 75.0, 18.75, 1.50);
const FABLE: Rates = rates(10.00, 50.0, 12.50, 1.00);

fn has_token(model: &str, token: &str) -> bool {
    let bytes = model.as_bytes();
    let boundary =
        |b: Option<&u8>| b.is_none_or(|b| !b.is_ascii_lowercase() && !b.is_ascii_digit());
    model.match_indices(token).any(|(i, _)| {
        let before = if i == 0 { None } else { bytes.get(i - 1) };
        boundary(before) && boundary(bytes.get(i + token.len()))
    })
}

fn not_followed_by_digit(model: &str, token: &str) -> bool {
    let bytes = model.as_bytes();
    model
        .match_indices(token)
        .any(|(i, _)| !bytes.get(i + token.len()).is_some_and(u8::is_ascii_digit))
}

fn is_legacy_opus(model: &str) -> bool {
    if model.contains("3-opus")
        || not_followed_by_digit(model, "opus-4-0")
        || not_followed_by_digit(model, "opus-4-1")
    {
        return true;
    }
    let bytes = model.as_bytes();
    model.match_indices("opus-4").any(|(i, _)| {
        let rest = &bytes[i + 6..];
        rest.len() >= 9
            && (rest[0] == b'-' || rest[0] == b'@')
            && rest[1..9].iter().all(u8::is_ascii_digit)
    })
}

pub fn rates_for(model: &str, long_context: bool) -> Rates {
    let m = model.to_lowercase();
    if m.contains("fable") || m.contains("mythos") {
        return FABLE;
    }
    if has_token(&m, "haiku-5-5") {
        return if long_context { HAIKU55_LONG } else { HAIKU55 };
    }
    if m.contains("haiku") {
        return HAIKU;
    }
    if has_token(&m, "sonnet-5-5") || has_token(&m, "sonnet-5-6") {
        return SONNET55;
    }
    if has_token(&m, "sonnet-5") {
        return SONNET5;
    }
    if is_legacy_opus(&m) {
        return OPUS_LEGACY;
    }
    if has_token(&m, "opus-5-5") || has_token(&m, "opus-5-6") {
        return OPUS55;
    }
    if m.contains("opus") {
        return OPUS;
    }
    SONNET
}
