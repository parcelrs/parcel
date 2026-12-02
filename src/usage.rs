//! What the coding agents have cost, estimated at API rates from their own local logs: Claude Code
//! (`~/.claude/projects/**.jsonl`) and Codex (`~/.codex/sessions/**.jsonl`). Each response's token usage times the
//! model's price. Prices come from models.dev, fetched at most once a day and kept;
//! a built-in table covers models it doesn't list and the first run without a network.
//!
//! The logs grow to gigabytes, so each file is read once and kept as a small summary (spend per day and per
//! folder, per conversation) keyed by its size and modified time; later scans read only files that changed.
//! A change in the price table re-reads everything once. Summaries of logs the agents have deleted are kept.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Dollars per million tokens. `over` is the higher rate a request pays when its prompt is longer than the
/// given number of tokens (long-context pricing).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price { pub input: f64, pub output: f64, pub cache_read: f64, pub cache_write: f64, #[serde(default)] pub over: Option<(f64, [f64; 4])> }

impl Price {
    fn flat(input: f64, output: f64, cache_read: f64) -> Self { Price { input, output, cache_read, cache_write: input * 1.25, over: None } }
    /// The rates for a request whose prompt is `context` tokens long.
    fn at(&self, context: f64) -> Price {
        match self.over {
            Some((size, [i, o, r, w])) if context > size => Price { input: i, output: o, cache_read: r, cache_write: w, over: None },
            _ => *self,
        }
    }
}

/// Built-in prices, for models models.dev doesn't list (or before it has been reached once).
fn builtin(model: &str) -> Option<Price> {
    let m = model.to_lowercase();
    let has = |s: &str| m.contains(s);
    Some(if has("fable-5-1") { Price::flat(10., 50., 0.25) }
    else if has("fable") || has("mythos") { Price::flat(10., 50., 1.) }
    else if has("opus-5-5") { Price::flat(4., 20., 0.20) }
    else if has("opus-5") || has("opus-4-8") || has("opus-4-7") || has("opus-4-6") || has("opus-4-5") { Price::flat(5., 25., 0.50) }
    else if has("opus") { Price::flat(15., 75., 1.50) }
    else if has("sonnet-5-5") { Price::flat(2., 10., 0.10) }
    else if has("sonnet-5") { Price::flat(2., 10., 0.20) }
    else if has("sonnet") { Price::flat(3., 15., 0.30) }
    else if has("haiku-5") { Price { over: Some((100_000., [0.5, 2.5, 0.05, 0.625])), ..Price::flat(0.10, 0.50, 0.01) } }
    else if has("haiku-4") { Price::flat(1., 5., 0.10) }
    else if has("haiku") { Price::flat(0.80, 4., 0.08) }
    else if has("gpt-6.1-sol") { Price { cache_write: 2.5, over: Some((272_000., [4., 15., 0.2, 5.])), ..Price::flat(2., 10., 0.10) } }
    else if has("gpt-6.1-terra") { Price { cache_write: 1.25, over: Some((272_000., [2., 7.5, 0.1, 2.5])), ..Price::flat(1., 5., 0.05) } }
    else if has("gpt-6-sol") { Price { cache_write: 2.5, over: Some((272_000., [4., 15., 0.4, 5.])), ..Price::flat(2., 10., 0.20) } }
    else if has("gpt-6-astra") { Price { cache_write: 12.5, over: Some((272_000., [20., 75., 2., 25.])), ..Price::flat(10., 50., 1.) } }
    else if has("gpt-6-luna") { Price { cache_write: 0.125, over: Some((272_000., [0.2, 0.75, 0.02, 0.25])), ..Price::flat(0.10, 0.50, 0.01) } }
    else { return None })
}

/// Model id → price, from models.dev's Anthropic and OpenAI entries.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Prices { fetched: u64, models: BTreeMap<String, Price> }

impl Prices {
    /// The price for a model id as the logs write it: exact, without a date suffix (`claude-haiku-4-5-20251001`),
    /// then the longest listed id it starts with, then the built-in table.
    pub fn get(&self, model: &str) -> Option<Price> {
        let m = model.to_lowercase();
        let m = m.rsplit('/').next().unwrap_or(&m).to_string();
        if let Some(p) = self.models.get(&m) { return Some(*p); }
        let undated = match m.rsplit_once('-') { Some((head, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => head.to_string(), _ => m.clone() };
        if let Some(p) = self.models.get(&undated) { return Some(*p); }
        if let Some((_, p)) = self.models.iter().filter(|(k, _)| undated.starts_with(k.as_str())).max_by_key(|(k, _)| k.len()) { return Some(*p); }
        builtin(&m)
    }

    /// A short fingerprint of the table, so summaries priced with another table are read again.
    fn version(&self) -> String {
        let text = serde_json::to_string(&self.models).unwrap_or_default();
        let mut h: u64 = 0xcbf29ce484222325;
        for b in text.bytes() { h ^= b as u64; h = h.wrapping_mul(0x100000001b3); }
        format!("{h:016x}")
    }

    fn parse(json: &serde_json::Value) -> BTreeMap<String, Price> {
        let mut out = BTreeMap::new();
        for provider in ["anthropic", "openai"] {
            let Some(models) = json[provider]["models"].as_object() else { continue };
            for (id, m) in models {
                let c = &m["cost"];
                let (Some(input), Some(output)) = (c["input"].as_f64(), c["output"].as_f64()) else { continue };
                let read = c["cache_read"].as_f64().unwrap_or(input);
                let write = c["cache_write"].as_f64().unwrap_or(input * 1.25);
                let over = c["tiers"].as_array().and_then(|t| t.iter().find(|t| t["tier"]["type"] == "context")).and_then(|t| Some((
                    t["tier"]["size"].as_f64()?,
                    [t["input"].as_f64()?, t["output"].as_f64()?, t["cache_read"].as_f64().unwrap_or(read), t["cache_write"].as_f64().unwrap_or(write)],
                )));
                out.insert(id.to_lowercase(), Price { input, output, cache_read: read, cache_write: write, over });
            }
        }
        out
    }

    fn path() -> PathBuf { crate::store::dir().join("model-prices.json") }

    /// The kept table, refreshed from models.dev when it is a day old. Blocking; keeps the old table offline.
    pub fn load() -> Prices {
        let mut prices: Prices = std::fs::read(Self::path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if crate::store::isolated() || now.saturating_sub(prices.fetched) < 86_400 { return prices; }
        match fetch_models_dev().filter(|m| !m.is_empty()) {
            Some(models) => { prices.models = models; prices.fetched = now; }
            // Offline: the old table (or the built-in one) for now, another try in an hour.
            None => prices.fetched = now.saturating_sub(86_400 - 3600),
        }
        if let Ok(json) = serde_json::to_vec(&prices) { let _ = crate::local::write_atomic(&Self::path(), &json); }
        prices
    }
}

fn fetch_models_dev() -> Option<BTreeMap<String, Price>> {
    use std::io::Read as _;
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(std::time::Duration::from_secs(10)))
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build().into();
    let mut res = agent.get("https://models.dev/api.json").header("User-Agent", &format!("Parcel/{}", env!("CARGO_PKG_VERSION"))).call().ok()?;
    let mut bytes = vec![];
    res.body_mut().as_reader().read_to_end(&mut bytes).ok()?;
    let json: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
    Some(Prices::parse(&json))
}

/// Cost of one Claude message's usage (the `usage` object of an assistant message).
fn claude_cost(price: Price, usage: &serde_json::Value) -> f64 {
    let n = |k: &str| usage[k].as_f64().unwrap_or(0.);
    let (w5, w1h) = match usage["cache_creation"].as_object() {
        Some(c) => (c.get("ephemeral_5m_input_tokens").and_then(|v| v.as_f64()).unwrap_or(0.), c.get("ephemeral_1h_input_tokens").and_then(|v| v.as_f64()).unwrap_or(0.)),
        None => (n("cache_creation_input_tokens"), 0.),
    };
    let p = price.at(n("input_tokens") + n("cache_read_input_tokens") + w5 + w1h);
    let dollars = (n("input_tokens") * p.input + n("output_tokens") * p.output + n("cache_read_input_tokens") * p.cache_read + w5 * p.cache_write + w1h * p.input * 2.) / 1_000_000.;
    if usage["speed"].as_str() == Some("fast") { dollars * 2. } else { dollars }
}

/// Cost of one Codex response. OpenAI counts cached and cache-written tokens inside `input_tokens`, and
/// reasoning inside `output_tokens`.
fn codex_cost(price: Price, usage: &serde_json::Value) -> f64 {
    let n = |k: &str| usage[k].as_f64().unwrap_or(0.);
    let (input, cached, written) = (n("input_tokens"), n("cached_input_tokens"), n("cache_write_input_tokens"));
    let p = price.at(input);
    ((input - cached - written).max(0.) * p.input + cached * p.cache_read + written * p.cache_write + n("output_tokens") * p.output) / 1_000_000.
}

/// Cost of one Claude message at built-in prices (tests and callers without a table).
#[cfg(test)]
pub fn cost(model: &str, usage: &serde_json::Value) -> f64 { builtin(model).map(|p| claude_cost(p, usage)).unwrap_or(0.) }

/// A plan limit as an agent reports it: how much of the window is used, and when it starts over.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Limit { pub label: String, pub used: f64, pub resets_at: Option<i64>,
    /// The window's length in seconds (5 hours, a week), for pace: how much of it has gone by.
    #[serde(default)] pub window: Option<i64> }

/// One log file's spend: per day (`YYYY-MM-DD`) and folder, and per conversation.
#[derive(Clone, Default, Serialize, Deserialize)]
struct FileSummary {
    size: u64, modified: u64,
    #[serde(default)] tool: String,
    days: BTreeMap<String, BTreeMap<String, f64>>,
    sessions: BTreeMap<String, f64>,
    /// Codex writes its plan limits into the log with each turn: the last ones, and when they were written.
    #[serde(default)] limits: Option<(String, Vec<Limit>)>,
}

#[derive(Default, Serialize, Deserialize)]
struct Cache { #[serde(default)] prices: String, files: BTreeMap<String, FileSummary>,
    /// Summaries of logs that are gone (the agents delete old ones), kept so past spend doesn't disappear.
    #[serde(default)] kept: BTreeMap<String, FileSummary> }

/// Spend across all logs.
#[derive(Clone, Default)]
pub struct Usage {
    /// Day → folder → dollars.
    pub days: BTreeMap<String, BTreeMap<String, f64>>,
    /// Conversation id → dollars.
    pub sessions: HashMap<String, f64>,
    /// Agent (`Claude Code`, `Codex`) → folder → dollars, all time.
    pub tools: BTreeMap<String, BTreeMap<String, f64>>,
    /// Codex's plan limits as of its latest turn.
    pub codex_limits: Vec<Limit>,
    /// The Antigravity CLI's signed-in account and its limit, once reached.
    pub agy: Option<crate::agy::Account>,
}

impl Usage {
    /// Dollars spent in folders under `root` (a project and its worktrees' subfolders), all time.
    pub fn for_root(&self, root: &Path) -> f64 {
        self.days.values().flat_map(|f| f.iter()).filter(|(cwd, _)| Path::new(cwd).starts_with(root)).map(|(_, d)| d).sum()
    }
    /// Each agent's all-time dollars under `root`, largest first; agents without spend there are left out.
    pub fn tools_for_root(&self, root: &Path) -> Vec<(String, f64)> {
        let mut out: Vec<(String, f64)> = self.tools.iter()
            .map(|(tool, f)| (tool.clone(), f.iter().filter(|(cwd, _)| Path::new(cwd).starts_with(root)).map(|(_, d)| d).sum::<f64>()))
            .filter(|(_, d)| *d >= 0.01).collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }
    /// Dollars spent under `root` from `from` (`YYYY-MM-DD`, inclusive) on, for a goal's spend since it started.
    pub fn since(&self, root: &Path, from: &str) -> f64 {
        self.days.range(from.to_string()..).flat_map(|(_, f)| f.iter()).filter(|(cwd, _)| Path::new(cwd).starts_with(root)).map(|(_, d)| d).sum()
    }
    /// Dollars spent on one day, in every folder.
    pub fn on_day(&self, day: &str) -> f64 { self.days.get(day).map(|f| f.values().sum()).unwrap_or(0.) }
    /// Dollars per day for the last `days` days (oldest first, today last), optionally only under `root`.
    pub fn daily(&self, days: usize, root: Option<&Path>, today: &str) -> Vec<(String, f64)> {
        let sum = |f: &BTreeMap<String, f64>| f.iter().filter(|(cwd, _)| root.is_none_or(|r| Path::new(cwd).starts_with(r))).map(|(_, d)| d).sum::<f64>();
        last_days(today, days).into_iter().map(|d| { let v = self.days.get(&d).map(sum).unwrap_or(0.); (d, v) }).collect()
    }
}

/// The last `n` calendar days ending with `today` (`YYYY-MM-DD`), oldest first.
pub fn last_days(today: &str, n: usize) -> Vec<String> {
    let Some(end) = parse_day(today) else { return vec![] };
    (0..n).rev().map(|i| format_day(end - i as i64)).collect()
}

/// Days since 1970 for a `YYYY-MM-DD` day (anything after the day is ignored).
pub(crate) fn parse_day(s: &str) -> Option<i64> {
    let (y, rest) = s.split_once('-')?; let (m, d) = rest.split_once('-')?;
    let (y, m, d): (i64, i64, i64) = (y.parse().ok()?, m.parse().ok()?, d.get(..2)?.parse().ok()?);
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400); let yoe = y2 - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1; let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146097 + doe - 719468)
}

pub(crate) fn format_day(days: i64) -> String {
    let z = days + 719468; let era = z.div_euclid(146097); let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365; let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1; let m = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{:02}-{:02}", if m <= 2 { y + 1 } else { y }, m, d)
}

/// Seconds since 1970 for an ISO 8601 time (`2026-11-03T15:00:00.123+00:00`, `…Z`).
pub fn parse_time(s: &str) -> Option<i64> {
    let day = parse_day(s.get(..10)?)?;
    let t = s.get(11..)?;
    let (h, mi, sec): (i64, i64, i64) = (t.get(..2)?.parse().ok()?, t.get(3..5)?.parse().ok()?, t.get(6..8)?.parse().ok()?);
    let mut secs = day * 86_400 + h * 3600 + mi * 60 + sec;
    // A trailing offset (+03:00 / -05:00) moves it to UTC; Z or none is UTC already.
    let zone = t.get(8..).unwrap_or("");
    if let Some(i) = zone.rfind(['+', '-']) {
        let off = &zone[i + 1..];
        if let (Some(oh), Some(om)) = (off.get(..2).and_then(|v| v.parse::<i64>().ok()), off.get(off.len().saturating_sub(2)..).and_then(|v| v.parse::<i64>().ok())) {
            let o = oh * 3600 + om * 60;
            secs += if zone.as_bytes()[i] == b'+' { -o } else { o };
        }
    }
    Some(secs)
}

/// Today in UTC, as the logs' timestamps are.
pub fn today() -> String { format_day(crate::update::today() as i64) }

fn summarize_claude(path: &Path, prices: &Prices) -> FileSummary {
    let mut s = FileSummary { tool: "Claude Code".into(), ..Default::default() };
    let Ok(text) = std::fs::read_to_string(path) else { return s };
    // A streamed message is written several times with the same id; count it once.
    let mut seen: HashSet<String> = HashSet::new();
    for line in text.lines() {
        if !line.contains("\"usage\"") || !line.contains("\"assistant\"") { continue; }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        if v["type"] != "assistant" { continue; }
        let msg = &v["message"];
        let id = format!("{}:{}", msg["id"].as_str().unwrap_or_default(), v["requestId"].as_str().unwrap_or_default());
        if !seen.insert(id) { continue; }
        let Some(price) = prices.get(msg["model"].as_str().unwrap_or_default()) else { continue };
        let dollars = claude_cost(price, &msg["usage"]);
        if dollars <= 0. { continue; }
        let day = v["timestamp"].as_str().and_then(|t| t.get(..10)).unwrap_or("unknown").to_string();
        let cwd = v["cwd"].as_str().unwrap_or_default().to_string();
        *s.days.entry(day).or_default().entry(cwd).or_default() += dollars;
        if let Some(sid) = v["sessionId"].as_str() { *s.sessions.entry(sid.to_string()).or_default() += dollars; }
    }
    s
}

/// Codex's limits from a `token_count` event's `rate_limits`.
fn codex_limits(r: &serde_json::Value) -> Vec<Limit> {
    let mut out = vec![];
    for key in ["primary", "secondary"] {
        let w = &r[key];
        let Some(used) = w["used_percent"].as_f64() else { continue };
        let label = match w["window_minutes"].as_i64() { Some(300) => "5-hour".to_string(), Some(10080) => "Weekly".to_string(),
            Some(m) if m % 1440 == 0 => format!("{}-day", m / 1440), Some(m) if m % 60 == 0 => format!("{}-hour", m / 60), _ => key.to_string() };
        out.push(Limit { label, used, resets_at: w["resets_at"].as_i64(), window: w["window_minutes"].as_i64().map(|m| m * 60) });
    }
    out
}

fn summarize_codex(path: &Path, prices: &Prices) -> FileSummary {
    let mut s = FileSummary { tool: "Codex".into(), ..Default::default() };
    let Ok(text) = std::fs::read_to_string(path) else { return s };
    let (mut model, mut cwd, mut session) = (String::new(), String::new(), path.file_stem().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
    let mut seen: HashSet<String> = HashSet::new();
    // Newer logs have one `token_usage_record` per response; older ones only running totals in `token_count`.
    let (mut by_record, mut by_count): (Vec<(String, String, f64)>, Vec<(String, String, f64)>) = (vec![], vec![]);
    let mut last_total = -1.;
    for line in text.lines() {
        let interesting = line.contains("\"session_meta\"") || line.contains("\"turn_context\"") || line.contains("\"token_usage_record\"") || line.contains("\"token_count\"");
        if !interesting { continue; }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let pl = &v["payload"];
        let day = v["timestamp"].as_str().and_then(|t| t.get(..10)).unwrap_or("unknown").to_string();
        match (v["type"].as_str().unwrap_or_default(), pl["type"].as_str().unwrap_or_default()) {
            ("session_meta", _) => {
                if let Some(c) = pl["cwd"].as_str() { cwd = c.to_string(); }
                if let Some(id) = pl["id"].as_str().or(pl["session_id"].as_str()) { session = id.to_string(); }
            }
            ("turn_context", _) => {
                if let Some(m) = pl["model"].as_str() { model = m.to_string(); }
                if let Some(c) = pl["cwd"].as_str() { cwd = c.to_string(); }
            }
            ("token_usage_record", _) => {
                let id = pl["response_id"].as_str().map(str::to_string).unwrap_or_else(|| format!("{}:{}", pl["turn_id"], v["ordinal"]));
                if !seen.insert(id) { continue; }
                if let Some(price) = prices.get(&model) { by_record.push((day, cwd.clone(), codex_cost(price, &pl["usage"]))); }
            }
            ("event_msg", "token_count") => {
                if pl["rate_limits"].is_object() {
                    let limits = codex_limits(&pl["rate_limits"]);
                    if !limits.is_empty() { s.limits = Some((v["timestamp"].as_str().unwrap_or_default().to_string(), limits)); }
                }
                // The same totals are repeated when nothing new was used; count a response only when they grow.
                let total = pl["info"]["total_token_usage"]["total_tokens"].as_f64().unwrap_or(-1.);
                if total < 0. || total == last_total { continue; }
                last_total = total;
                if let Some(price) = prices.get(&model) { by_count.push((day, cwd.clone(), codex_cost(price, &pl["info"]["last_token_usage"]))); }
            }
            _ => {}
        }
    }
    for (day, cwd, dollars) in if by_record.is_empty() { by_count } else { by_record } {
        if dollars <= 0. { continue; }
        *s.days.entry(day).or_default().entry(cwd).or_default() += dollars;
        *s.sessions.entry(session.clone()).or_default() += dollars;
    }
    s
}

fn jsonl_under(root: PathBuf, out: &mut Vec<(PathBuf, bool)>, codex: bool) {
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { stack.push(p); } else if p.extension().is_some_and(|x| x == "jsonl") { out.push((p, codex)); }
        }
    }
}

/// Every log file, and whether it is Codex's.
fn logs() -> Vec<(PathBuf, bool)> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    let mut out = vec![];
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude"));
    jsonl_under(claude.join("projects"), &mut out, false);
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex"));
    jsonl_under(codex.join("sessions"), &mut out, true);
    jsonl_under(codex.join("archived_sessions"), &mut out, true);
    out
}

/// Reads the spend from all logs, re-reading only files that changed since the last scan. Blocking.
pub fn scan() -> Usage {
    let prices = Prices::load();
    let version = prices.version();
    let cache_file = crate::store::dir().join("usage-cache.json");
    let mut cache: Cache = std::fs::read(&cache_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // Summaries priced with another table are read again.
    let stale = cache.prices != version;
    let mut live = BTreeMap::new();
    let mut changed = stale;
    for (path, codex) in logs() {
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
        let key = path.display().to_string();
        // A log that comes back (a remounted folder) is read again rather than counted twice.
        if cache.kept.remove(&key).is_some() { changed = true; }
        let summary = match cache.files.remove(&key) {
            Some(s) if !stale && s.size == meta.len() && s.modified == modified => s,
            _ => {
                changed = true;
                let s = if codex { summarize_codex(&path, &prices) } else { summarize_claude(&path, &prices) };
                FileSummary { size: meta.len(), modified, ..s }
            }
        };
        live.insert(key, summary);
    }
    // Logs that are no longer on disk: keep what they cost.
    for (key, s) in std::mem::take(&mut cache.files) {
        if !s.days.is_empty() { cache.kept.insert(key, s); }
        changed = true;
    }
    if changed {
        cache.files = live.clone();
        cache.prices = version;
        if let Ok(json) = serde_json::to_vec(&cache) { let _ = crate::local::write_atomic(&cache_file, &json); }
    }
    let mut usage = Usage::default();
    let mut latest_limits = String::new();
    for s in live.values().chain(cache.kept.values()) {
        for (day, folders) in &s.days {
            for (cwd, d) in folders {
                *usage.days.entry(day.clone()).or_default().entry(cwd.clone()).or_default() += d;
                *usage.tools.entry(if s.tool.is_empty() { "Claude Code".to_string() } else { s.tool.clone() }).or_default().entry(cwd.clone()).or_default() += d;
            }
        }
        for (sid, d) in &s.sessions { *usage.sessions.entry(sid.clone()).or_default() += d; }
        if let Some((at, limits)) = &s.limits { if *at > latest_limits { latest_limits = at.clone(); usage.codex_limits = limits.clone(); } }
    }
    usage.agy = crate::agy::account();
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_messages_like_the_api() {
        let u = serde_json::json!({"input_tokens": 1_000_000, "output_tokens": 1_000_000, "cache_read_input_tokens": 1_000_000,
            "cache_creation": {"ephemeral_5m_input_tokens": 1_000_000, "ephemeral_1h_input_tokens": 0}});
        // Opus 5.5: 4 + 20 + 0.20 + 4 × 1.25
        assert!((cost("claude-opus-5-5", &u) - 29.2).abs() < 1e-9);
        let fast = serde_json::json!({"output_tokens": 1_000_000, "speed": "fast"});
        assert!((cost("claude-opus-5-5", &fast) - 40.).abs() < 1e-9);
        assert_eq!(cost("gpt-4o", &u), 0.);
    }

    #[test]
    fn reads_models_dev_and_matches_dated_ids() {
        let json = serde_json::json!({"anthropic": {"models": {
            "claude-haiku-4-5": {"cost": {"input": 1, "output": 5, "cache_read": 0.1, "cache_write": 1.25}},
            "claude-haiku-5-5": {"cost": {"input": 0.1, "output": 0.5, "cache_read": 0.01, "cache_write": 0.125,
                "tiers": [{"input": 0.5, "output": 2.5, "cache_read": 0.05, "cache_write": 0.625, "tier": {"type": "context", "size": 100000}}]}}}},
            "openai": {"models": {"gpt-6.1-sol": {"cost": {"input": 2, "output": 10, "cache_read": 0.1}}}}});
        let prices = Prices { fetched: 0, models: Prices::parse(&json) };
        assert_eq!(prices.get("claude-haiku-4-5-20251001").map(|p| p.input), Some(1.));
        assert_eq!(prices.get("openai/gpt-6.1-sol").map(|p| p.output), Some(10.));
        let haiku = prices.get("claude-haiku-5-5").unwrap();
        assert_eq!(haiku.at(50_000.).input, 0.1);
        assert_eq!(haiku.at(150_000.).input, 0.5);
        // Unlisted models fall back to the built-in table.
        assert_eq!(prices.get("claude-opus-5-5").map(|p| p.input), Some(4.));
    }

    #[test]
    fn codex_counts_cached_input_once() {
        let p = Price::flat(2., 10., 0.1);
        let u = serde_json::json!({"input_tokens": 1_000_000, "cached_input_tokens": 400_000, "output_tokens": 100_000});
        // 600k × 2 + 400k × 0.1 + 100k × 10, per million
        assert!((codex_cost(p, &u) - (1.2 + 0.04 + 1.0)).abs() < 1e-9);
    }

    #[test]
    fn calendar_days_and_times() {
        assert_eq!(last_days("2026-03-01", 3), vec!["2026-02-27", "2026-02-28", "2026-03-01"]);
        assert_eq!(format_day(parse_day("2024-12-31").unwrap() + 1), "2025-01-01");
        assert_eq!(parse_time("1970-01-02T00:00:00Z"), Some(86_400));
        assert_eq!(parse_time("1970-01-02T03:00:00.5+03:00"), Some(86_400));
    }

    #[test]
    fn counts_a_streamed_message_once() {
        let dir = std::env::temp_dir().join(format!("parcel-usage-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let line = r#"{"type":"assistant","requestId":"r1","timestamp":"2026-11-01T10:00:00Z","cwd":"/p","sessionId":"s1","message":{"id":"m1","model":"claude-sonnet-4-5","usage":{"input_tokens":1000000,"output_tokens":0}}}"#;
        std::fs::write(dir.join("a.jsonl"), format!("{line}\n{line}\n")).unwrap();
        let s = summarize_claude(&dir.join("a.jsonl"), &Prices::default());
        assert!((s.days["2026-11-01"]["/p"] - 3.).abs() < 1e-9);
        assert!((s.sessions["s1"] - 3.).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn codex_log_spend_and_limits() {
        let dir = std::env::temp_dir().join(format!("parcel-codex-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let lines = [
            r#"{"timestamp":"2026-10-25T09:25:48Z","type":"session_meta","payload":{"id":"t1","cwd":"/w"}}"#,
            r#"{"timestamp":"2026-10-25T09:25:48Z","type":"turn_context","payload":{"model":"gpt-6.1-sol","cwd":"/w"}}"#,
            r#"{"timestamp":"2026-10-25T09:25:55Z","type":"token_usage_record","payload":{"response_id":"r1","usage":{"input_tokens":100000,"cached_input_tokens":0,"output_tokens":0}}}"#,
            r#"{"timestamp":"2026-10-25T09:25:55Z","type":"token_usage_record","payload":{"response_id":"r1","usage":{"input_tokens":100000,"cached_input_tokens":0,"output_tokens":0}}}"#,
            r#"{"timestamp":"2026-10-25T09:25:57Z","type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":5},"last_token_usage":{"input_tokens":1000000}},"rate_limits":{"primary":{"used_percent":10.0,"window_minutes":300,"resets_at":100},"secondary":{"used_percent":2.0,"window_minutes":10080,"resets_at":200}}}}"#,
        ];
        std::fs::write(dir.join("c.jsonl"), lines.join("\n")).unwrap();
        let s = summarize_codex(&dir.join("c.jsonl"), &Prices::default());
        // Records win over running totals, and a repeated response counts once (100K tokens at $2 / M).
        assert!((s.days["2026-10-25"]["/w"] - 0.2).abs() < 1e-9);
        let limits = s.limits.unwrap().1;
        assert_eq!((limits[0].label.as_str(), limits[0].used, limits[1].label.as_str()), ("5-hour", 10., "Weekly"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
