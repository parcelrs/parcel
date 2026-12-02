//! How plan limits moved over time, for the Limits tab's pace chart: each read of a provider's limits adds a
//! sample (time, share used) per limit, kept for eight days in `limit-history.json` in Parcel's data folder.
//! Blocking file IO: call from the background.
use crate::usage::Limit;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Samples by "provider|label": (seconds since 1970, percent used).
pub type History = BTreeMap<String, Vec<(i64, f32)>>;

#[derive(Default, Serialize, Deserialize)]
struct File { #[serde(default)] samples: History }

const KEEP_SECS: i64 = 8 * 86_400;
/// A new sample is kept at most this often, unless the value moved.
const MIN_GAP_SECS: i64 = 4 * 60;

fn path() -> std::path::PathBuf { crate::store::dir().join("limit-history.json") }

pub fn key(provider: &str, label: &str) -> String { format!("{provider}|{label}") }

/// Everything recorded so far.
pub fn load() -> History {
    std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<File>(&t).ok()).map(|f| f.samples).unwrap_or_default()
}

/// Adds `limits` as read now to `history` (dropping what's older than eight days). True when it changed.
pub fn add(history: &mut History, provider: &str, limits: &[Limit], now: i64) -> bool {
    let mut changed = false;
    for l in limits {
        let list = history.entry(key(provider, &l.label)).or_default();
        let used = l.used.clamp(0., 100.) as f32;
        let fresh = match list.last() { Some(&(t, v)) => now - t >= MIN_GAP_SECS || (v - used).abs() >= 0.5, None => true };
        if fresh && list.last().is_none_or(|&(t, _)| now > t) { list.push((now, used)); changed = true; }
    }
    for list in history.values_mut() {
        let before = list.len();
        list.retain(|&(t, _)| now - t <= KEEP_SECS);
        changed |= list.len() != before;
    }
    let before = history.len();
    history.retain(|_, v| !v.is_empty());
    changed | (history.len() != before)
}

/// Records `limits` read now and returns the whole history.
pub fn record(provider: &str, limits: &[Limit]) -> History {
    let mut history = load();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    if add(&mut history, provider, limits, now) {
        if let Ok(text) = serde_json::to_string(&File { samples: history.clone() }) {
            let _ = std::fs::create_dir_all(crate::store::dir());
            let _ = crate::local::write_atomic(&path(), text.as_bytes());
        }
    }
    history
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim(label: &str, used: f64) -> Limit { Limit { label: label.into(), used, resets_at: None, window: None } }

    #[test]
    fn samples_are_spaced_kept_for_eight_days_and_moves_always_count() {
        let mut h = History::new();
        assert!(add(&mut h, "claude", &[lim("5-hour", 10.)], 1_000));
        // Same value a minute later: skipped. A move: kept.
        assert!(!add(&mut h, "claude", &[lim("5-hour", 10.)], 1_060));
        assert!(add(&mut h, "claude", &[lim("5-hour", 12.)], 1_120));
        assert_eq!(h[&key("claude", "5-hour")].len(), 2);
        // Nine days on, the old ones go.
        add(&mut h, "claude", &[lim("5-hour", 1.)], 1_000 + 9 * 86_400);
        assert_eq!(h[&key("claude", "5-hour")], vec![(1_000 + 9 * 86_400, 1.)]);
    }
}
