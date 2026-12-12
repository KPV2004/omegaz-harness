//! How much of each provider's plan is left (5-hour / weekly windows).
//!
//! - Antigravity: `agy usage --json` reports per model group buckets.
//! - Claude Code: subscribers get `rate_limits` in the statusline input; a statusline
//!   script may cache them at `~/.claude/statusline/.usage-cache.json`
//!   (`{ fiveHour, fiveHourResets, sevenDay, sevenDayResets }`, percent used, reset in ms).
//! - Others have no quota omegaZ can read: they say why instead.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuotaBucket {
    /// e.g. "Gemini Models" (agy groups models that share a limit)
    pub group: Option<String>,
    /// "5h" | "weekly"
    pub window: String,
    /// 0.0 – 1.0
    pub remaining_fraction: f64,
    /// unix seconds
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QuotaStatus {
    /// buckets are filled in
    Ok,
    /// this provider has no plan quota (pay per token, local…)
    NotApplicable,
    /// it has one, but omegaZ can't read it right now
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderQuota {
    pub provider: String,
    pub status: QuotaStatus,
    pub buckets: Vec<QuotaBucket>,
    /// why there's no data, or where it came from
    pub note: Option<String>,
    /// unix seconds the data was produced (for cached readings)
    pub as_of: Option<i64>,
}

impl ProviderQuota {
    fn without(provider: &str, status: QuotaStatus, note: &str) -> Self {
        Self {
            provider: provider.to_string(),
            status,
            buckets: Vec::new(),
            note: Some(note.to_string()),
            as_of: None,
        }
    }
}

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Remaining quota for one provider id (as used in profiles: `agy-cli`, `claude-code`…).
pub async fn fetch_quota(provider: &str) -> ProviderQuota {
    match provider {
        "agy-cli" => agy_quota().await,
        "claude-code" => claude_quota(&claude_cache_path()),
        "opencode" => ProviderQuota::without(
            provider,
            QuotaStatus::NotApplicable,
            "OpenCode has no plan limit of its own; limits come from the model's provider.",
        ),
        "gemini-cli" => ProviderQuota::without(
            provider,
            QuotaStatus::Unavailable,
            "Gemini CLI only shows its quota inside its interactive /stats.",
        ),
        "ollama" => ProviderQuota::without(
            provider,
            QuotaStatus::NotApplicable,
            "Runs on this machine: no quota.",
        ),
        "anthropic" | "openai" | "gemini" => ProviderQuota::without(
            provider,
            QuotaStatus::NotApplicable,
            "Pay per token: the API has no remaining-balance endpoint. See spend above.",
        ),
        other => ProviderQuota::without(other, QuotaStatus::Unavailable, "No quota source."),
    }
}

async fn agy_quota() -> ProviderQuota {
    let mut cmd = Command::new("agy");
    cmd.arg("usage").arg("--json").kill_on_drop(true);
    let out = match tokio::time::timeout(Duration::from_secs(20), cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => out,
        Ok(Ok(out)) => {
            let err = String::from_utf8_lossy(&out.stderr);
            let last = err
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("");
            return ProviderQuota::without(
                "agy-cli",
                QuotaStatus::Unavailable,
                &format!("`agy usage` failed: {last}"),
            );
        }
        Ok(Err(_)) => {
            return ProviderQuota::without(
                "agy-cli",
                QuotaStatus::Unavailable,
                "`agy` is not installed.",
            );
        }
        Err(_) => {
            return ProviderQuota::without(
                "agy-cli",
                QuotaStatus::Unavailable,
                "`agy usage` timed out.",
            );
        }
    };
    match parse_agy_usage(&String::from_utf8_lossy(&out.stdout)) {
        Some(buckets) if !buckets.is_empty() => ProviderQuota {
            provider: "agy-cli".to_string(),
            status: QuotaStatus::Ok,
            buckets,
            note: None,
            as_of: Some(now_secs()),
        },
        _ => ProviderQuota::without(
            "agy-cli",
            QuotaStatus::Unavailable,
            "Couldn't read `agy usage --json`.",
        ),
    }
}

/// `agy usage --json` → buckets (`command.data.groups[].buckets[]`).
pub fn parse_agy_usage(raw: &str) -> Option<Vec<QuotaBucket>> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let groups = v.pointer("/command/data/groups")?.as_array()?;
    let mut out = Vec::new();
    for g in groups {
        let group = g.get("name").and_then(Value::as_str).map(str::to_string);
        for b in g
            .get("buckets")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(remaining) = b.get("remaining_fraction").and_then(Value::as_f64) else {
                continue;
            };
            let window = match b.get("window").and_then(Value::as_str) {
                Some("weekly") => "weekly",
                Some("5h") => "5h",
                Some(other) => other,
                None => "",
            }
            .to_string();
            let resets_at = b
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(parse_rfc3339_secs);
            out.push(QuotaBucket {
                group: group.clone(),
                window,
                remaining_fraction: remaining.clamp(0.0, 1.0),
                resets_at,
            });
        }
    }
    Some(out)
}

fn claude_cache_path() -> PathBuf {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_default();
    home.join(".claude")
        .join("statusline")
        .join(".usage-cache.json")
}

fn claude_quota(cache: &Path) -> ProviderQuota {
    let Ok(raw) = std::fs::read_to_string(cache) else {
        return ProviderQuota::without(
            "claude-code",
            QuotaStatus::Unavailable,
            "Claude Code shares its plan limits only with a statusline script. Set one up that saves `rate_limits` to ~/.claude/statusline/.usage-cache.json.",
        );
    };
    let as_of = std::fs::metadata(cache)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64);
    match parse_claude_cache(&raw) {
        Some(buckets) if !buckets.is_empty() => ProviderQuota {
            provider: "claude-code".to_string(),
            status: QuotaStatus::Ok,
            buckets,
            note: Some("From Claude Code's statusline, as of its last reply.".to_string()),
            as_of,
        },
        _ => ProviderQuota::without(
            "claude-code",
            QuotaStatus::Unavailable,
            "The Claude Code limits cache is empty or unreadable.",
        ),
    }
}

/// `{ fiveHour, fiveHourResets, sevenDay, sevenDayResets }` (percent used, resets in ms).
pub fn parse_claude_cache(raw: &str) -> Option<Vec<QuotaBucket>> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let mut out = Vec::new();
    for (key, reset_key, window) in [
        ("fiveHour", "fiveHourResets", "5h"),
        ("sevenDay", "sevenDayResets", "weekly"),
    ] {
        if let Some(used) = v.get(key).and_then(Value::as_f64) {
            out.push(QuotaBucket {
                group: None,
                window: window.to_string(),
                remaining_fraction: (1.0 - used / 100.0).clamp(0.0, 1.0),
                resets_at: v
                    .get(reset_key)
                    .and_then(Value::as_f64)
                    .map(|ms| (ms / 1000.0) as i64),
            });
        }
    }
    Some(out)
}

/// Minimal RFC 3339 (`2026-12-18T15:36:55Z`, optional fraction / offset) → unix seconds.
fn parse_rfc3339_secs(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, rest) = s.split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>());
    let (y, m, day) = (d.next()?.ok()?, d.next()?.ok()?, d.next()?.ok()?);
    let time_end = rest.find(['Z', '+', '-']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(time_end);
    let mut t = time.split(':');
    let hh: i64 = t.next()?.parse().ok()?;
    let mm: i64 = t.next()?.parse().ok()?;
    let ss: i64 = t.next().unwrap_or("0").split('.').next()?.parse().ok()?;
    let offset = match zone.chars().next() {
        Some(sign @ ('+' | '-')) => {
            let mut z = zone[1..].split(':');
            let oh: i64 = z.next()?.parse().ok()?;
            let om: i64 = z.next().unwrap_or("0").parse().ok()?;
            let total = oh * 3600 + om * 60;
            if sign == '+' { total } else { -total }
        }
        _ => 0,
    };
    // days from civil (Howard Hinnant)
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss - offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_agy_usage_json() {
        let raw = r#"{"status":"SUCCESS","command":{"name":"usage","data":{"groups":[{"name":"Gemini Models","buckets":[{"id":"gemini-weekly","window":"weekly","remaining_fraction":0.5271620750427246,"reset_time":"2026-12-18T15:36:55Z"},{"id":"gemini-5h","window":"5h","remaining_fraction":0.997,"reset_time":"2026-12-13T04:19:30Z"}]},{"name":"Claude and GPT models","buckets":[{"id":"3p-weekly","window":"weekly","remaining_fraction":1}]}]}}}"#;
        let b = parse_agy_usage(raw).unwrap();
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].group.as_deref(), Some("Gemini Models"));
        assert_eq!(b[0].window, "weekly");
        assert!((b[0].remaining_fraction - 0.527).abs() < 0.001);
        assert_eq!(b[0].resets_at, Some(1_797_608_215));
        assert_eq!(b[2].resets_at, None);
    }

    #[test]
    fn parses_claude_statusline_cache() {
        let raw = r#"{"sevenDay":57,"sevenDayResets":1797188400000,"fiveHour":18,"fiveHourResets":1797135000000}"#;
        let b = parse_claude_cache(raw).unwrap();
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].window, "5h");
        assert!((b[0].remaining_fraction - 0.82).abs() < 1e-9);
        assert_eq!(b[0].resets_at, Some(1_797_135_000));
        assert_eq!(b[1].window, "weekly");
        assert!((b[1].remaining_fraction - 0.43).abs() < 1e-9);
    }

    #[test]
    fn rfc3339_handles_offsets_and_fractions() {
        assert_eq!(parse_rfc3339_secs("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_rfc3339_secs("1970-01-01T01:00:00+01:00"), Some(0));
        assert_eq!(
            parse_rfc3339_secs("2026-12-18T15:36:55.123Z"),
            Some(1_797_608_215)
        );
    }

    #[test]
    fn missing_claude_cache_explains_why() {
        let q = claude_quota(Path::new("/nonexistent/omegaz/usage-cache.json"));
        assert_eq!(q.status, QuotaStatus::Unavailable);
        assert!(q.note.unwrap().contains("statusline"));
    }
}
