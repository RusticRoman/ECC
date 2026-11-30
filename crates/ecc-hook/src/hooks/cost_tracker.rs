use std::collections::HashMap;
use std::path::Path;

use crate::hooks::cost_snapshot::{append_row, bridge_sanitize, warn_failure};
use crate::hooks::js_json::{js_trim, node_tmpdir, now_ms, read_text_lossy, Json};
use crate::output::write_stderr;
use crate::root;
use crate::{HookCtx, HookResult};

const HARNESS_COST_MAX_AGE_SECONDS: f64 = 300.0;

#[derive(Clone, Copy)]
struct Rates {
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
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

fn to_number(value: Option<&Json>) -> f64 {
    clamp(value.map_or(f64::NAN, Json::to_number))
}

fn clamp(n: f64) -> f64 {
    if n.is_finite() && n >= 0.0 {
        n
    } else {
        0.0
    }
}

fn get_rates(model: &Json, usage: &Json) -> Rates {
    let m = if model.truthy() {
        model.to_js_string().to_lowercase()
    } else {
        String::new()
    };
    if m.contains("fable") || m.contains("mythos") {
        return FABLE;
    }
    if has_token(&m, "haiku-5-5") {
        let prompt = to_number(usage.get("input_tokens"))
            + to_number(usage.get("cache_creation_input_tokens"))
            + to_number(usage.get("cache_read_input_tokens"));
        return if prompt > 100_000.0 {
            HAIKU55_LONG
        } else {
            HAIKU55
        };
    }
    if m.contains("haiku") {
        return HAIKU;
    }
    if has_token(&m, "sonnet-5-5") {
        return SONNET55;
    }
    if has_token(&m, "sonnet-5") {
        return SONNET5;
    }
    if is_legacy_opus(&m) {
        return OPUS_LEGACY;
    }
    if has_token(&m, "opus-5-5") {
        return OPUS55;
    }
    if m.contains("opus") {
        return OPUS;
    }
    SONNET
}

struct Totals {
    input: f64,
    output: f64,
    cache_write: f64,
    cache_read: f64,
    model: Json,
    cost: f64,
}

fn is_known_model(model: Option<&Json>) -> bool {
    model.is_some_and(|m| m.truthy() && m.as_str() != Some("unknown"))
}

enum Usage {
    Unreadable,
    Abort,
    Totals(Totals),
}

fn sum_usage(path: &Path) -> Usage {
    let Ok(content) = read_text_lossy(path) else {
        return Usage::Unreadable;
    };
    let mut order: Vec<(Json, Option<Json>)> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut synthetic = 0u64;
    let mut model = Json::Str("unknown".to_string());
    for line in content.split('\n') {
        if js_trim(line).is_empty() {
            continue;
        }
        let Some(entry) = Json::parse(line) else {
            continue;
        };
        if entry == Json::Null {
            return Usage::Abort;
        }
        if entry.get("type").and_then(Json::as_str) != Some("assistant") {
            continue;
        }
        let Some(msg) = entry.get("message").filter(|m| m.truthy()) else {
            continue;
        };
        let Some(usage) = msg.get("usage").filter(|u| u.truthy()) else {
            continue;
        };
        let key = match msg.get("id").and_then(Json::as_str) {
            Some(id) if !id.is_empty() => id.to_string(),
            _ => {
                synthetic += 1;
                format!("__line_{synthetic}")
            }
        };
        let msg_model = msg.get("model");
        let request_model = if is_known_model(msg_model) {
            msg_model.cloned()
        } else {
            index.get(&key).and_then(|i| order[*i].1.clone())
        };
        match index.get(&key) {
            Some(i) => order[*i] = (usage.clone(), request_model),
            None => {
                index.insert(key, order.len());
                order.push((usage.clone(), request_model));
            }
        }
        if let Some(m) = msg_model.filter(|_| is_known_model(msg_model)) {
            model = m.clone();
        }
    }
    let (mut input, mut output, mut cache_write, mut cache_read, mut cost) =
        (0.0, 0.0, 0.0, 0.0, 0.0);
    for (usage, request_model) in &order {
        let chosen = match request_model {
            Some(m) if is_known_model(Some(m)) => m,
            _ => &model,
        };
        let r = get_rates(chosen, usage);
        let i = to_number(usage.get("input_tokens"));
        let o = to_number(usage.get("output_tokens"));
        let w = to_number(usage.get("cache_creation_input_tokens"));
        let c = to_number(usage.get("cache_read_input_tokens"));
        input += i;
        output += o;
        cache_write += w;
        cache_read += c;
        cost += (i * r.input + o * r.output + w * r.cache_write + c * r.cache_read) / 1e6;
    }
    Usage::Totals(Totals {
        input: clamp(input),
        output: clamp(output),
        cache_write: clamp(cache_write),
        cache_read: clamp(cache_read),
        model,
        cost: clamp(cost),
    })
}

fn read_harness_cost(session_id: &str, env: &crate::Env) -> Option<f64> {
    let path = node_tmpdir(env).join(format!("harness-cost-{session_id}.json"));
    if !path.exists() {
        return None;
    }
    let obj = Json::parse(&read_text_lossy(&path).ok()?)?;
    let field = |key: &str| {
        if obj.truthy() {
            obj.get(key).map_or(f64::NAN, Json::to_number)
        } else {
            obj.to_number()
        }
    };
    let ts = field("ts");
    let cost = field("cost_usd");
    if !ts.is_finite() || !cost.is_finite() || cost < 0.0 {
        return None;
    }
    let age = (now_ms() / 1000.0).floor() - ts;
    if !(0.0..=HARNESS_COST_MAX_AGE_SECONDS).contains(&age) {
        return None;
    }
    Some(cost)
}

fn round6(n: f64) -> f64 {
    (n * 1e6).round() / 1e6
}

fn iso_now() -> String {
    let ms = now_ms() as i64;
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{:03}Z",
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000
    )
}

fn env_session(ctx: &HookCtx, key: &str) -> Option<String> {
    ctx.env.get(key).and_then(|v| bridge_sanitize(v))
}

fn track(ctx: &HookCtx) {
    let input = if js_trim(ctx.raw).is_empty() {
        Json::Obj(Vec::new())
    } else {
        match Json::parse(ctx.raw) {
            Some(Json::Null) | None => return,
            Some(value) => value,
        }
    };
    let transcript_path = match input.get("transcript_path").and_then(Json::as_str) {
        Some(p) if !p.is_empty() => Some(p.to_string()),
        _ => ctx
            .env
            .get("CLAUDE_TRANSCRIPT_PATH")
            .filter(|v| !v.is_empty())
            .cloned(),
    };
    let session_id = input
        .get("session_id")
        .and_then(Json::as_str)
        .and_then(bridge_sanitize)
        .or_else(|| env_session(ctx, "ECC_SESSION_ID"))
        .or_else(|| env_session(ctx, "CLAUDE_SESSION_ID"))
        .unwrap_or_else(|| "default".to_string());
    let totals = match transcript_path.as_deref().map(Path::new) {
        Some(path) if path.exists() => match sum_usage(path) {
            Usage::Abort => return,
            Usage::Unreadable => None,
            Usage::Totals(t) => Some(t),
        },
        _ => None,
    };
    let transcript_cost = round6(totals.as_ref().map_or(0.0, |t| t.cost));
    let estimated = read_harness_cost(&session_id, ctx.env)
        .map(round6)
        .unwrap_or(transcript_cost);
    let mut warnings = String::new();
    let metrics_dir = root::resolve_agent_data_home(ctx.env, &mut warnings).join("metrics");
    write_stderr(&warnings);
    if !metrics_dir.exists() && std::fs::create_dir_all(&metrics_dir).is_err() {
        return;
    }
    let field = |f: fn(&Totals) -> f64| Json::Num(totals.as_ref().map_or(0.0, f));
    let row = Json::Obj(vec![
        ("timestamp".to_string(), Json::Str(iso_now())),
        ("session_id".to_string(), Json::Str(session_id.clone())),
        (
            "transcript_path".to_string(),
            Json::Str(transcript_path.unwrap_or_default()),
        ),
        (
            "model".to_string(),
            totals
                .as_ref()
                .map_or(Json::Str("unknown".to_string()), |t| t.model.clone()),
        ),
        ("input_tokens".to_string(), field(|t| t.input)),
        ("output_tokens".to_string(), field(|t| t.output)),
        ("cache_write_tokens".to_string(), field(|t| t.cache_write)),
        ("cache_read_tokens".to_string(), field(|t| t.cache_read)),
        ("estimated_cost_usd".to_string(), Json::Num(estimated)),
    ]);
    if let Err(error) = append_row(&metrics_dir, &session_id, &row, ctx.env) {
        let _ = warn_failure("publication", &metrics_dir, &session_id, &error, ctx.env);
    }
}

pub fn run(ctx: &HookCtx) -> HookResult {
    track(ctx);
    HookResult::Text(ctx.raw.to_string())
}
