use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::observability::TurnMetrics;

/// Estimate USD cost for a single LLM turn based on provider, model, and token counts.
///
/// Local and CLI subscription providers return `0.0`.
/// Cached prompt tokens receive a 90% discount relative to uncached input tokens.
pub fn estimate_cost_usd(
    provider: &str,
    model: &str,
    prompt_tokens: u32,
    cached_tokens: u32,
    output_tokens: u32,
) -> f64 {
    let p = provider.trim().to_ascii_lowercase();
    let m = model.trim().to_ascii_lowercase();

    let (input_per_1m, output_per_1m) = match p.as_str() {
        "ollama" | "agy-cli" | "claude-code" | "opencode" | "gemini-cli" => return 0.0,
        "anthropic" => {
            if m.contains("opus") {
                (15.0, 75.0)
            } else if m.contains("haiku") {
                (0.80, 4.0)
            } else {
                // sonnet and default anthropic models
                (3.0, 15.0)
            }
        }
        "openai" => {
            if m.contains("o3") || m.contains("o4-mini") {
                (1.10, 4.40)
            } else if m.contains("gpt-4.1-mini")
                || m.contains("gpt-4o-mini")
                || m.contains("gpt-5-mini")
                || m.contains("mini")
            {
                (0.40, 1.60)
            } else {
                // gpt-4.1, gpt-4o, gpt-5 and default openai models
                (2.50, 10.0)
            }
        }
        "gemini" => {
            if m.contains("flash") {
                (0.15, 0.60)
            } else {
                // pro and default gemini models
                (1.25, 5.0)
            }
        }
        _ => return 0.0,
    };

    let cached = cached_tokens.min(prompt_tokens) as f64;
    let uncached = prompt_tokens.saturating_sub(cached_tokens.min(prompt_tokens)) as f64;
    let output = output_tokens as f64;

    let input_cost = (uncached * input_per_1m + cached * input_per_1m * 0.10) / 1_000_000.0;
    let output_cost = (output * output_per_1m) / 1_000_000.0;
    input_cost + output_cost
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyUsageSummary {
    pub date: String,
    pub profile: String,
    pub turns: usize,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub total_cost_usd: f64,
    pub avg_latency_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileUsageTotals {
    pub profile: String,
    pub turns: usize,
    pub total_tokens: u64,
    pub cached_tokens: u64,
    pub total_cost_usd: f64,
    pub avg_latency_ms: u64,
}

/// One provider's usage over a time window, with a per-model breakdown.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderUsageTotals {
    pub provider: String,
    pub turns: usize,
    pub prompt_tokens: u64,
    pub cached_tokens: u64,
    pub output_tokens: u64,
    pub total_cost_usd: f64,
    pub avg_latency_ms: u64,
    /// unix seconds of the most recent turn
    pub last_used_at: i64,
    /// turns that reported no token counts (some CLI agents don't)
    pub turns_without_tokens: usize,
    pub models: Vec<ModelUsageTotals>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageTotals {
    pub model: String,
    pub turns: usize,
    pub prompt_tokens: u64,
    pub output_tokens: u64,
    pub total_cost_usd: f64,
    pub avg_latency_ms: u64,
}

/// Tokens / cost per provider per day, for a stacked daily chart.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyProviderUsage {
    pub date: String,
    pub provider: String,
    pub turns: usize,
    pub total_tokens: u64,
    pub total_cost_usd: f64,
}

pub struct UsageStore {
    conn: Connection,
}

impl UsageStore {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)
                .with_context(|| format!("failed to create directory {}", parent.display()))?;
        }

        let conn = Connection::open(db_path)
            .with_context(|| format!("failed to open usage db at {}", db_path.display()))?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS usage_events (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                date TEXT NOT NULL,
                profile TEXT NOT NULL,
                provider TEXT NOT NULL,
                model TEXT NOT NULL,
                prompt_tokens INTEGER NOT NULL,
                cached_tokens INTEGER NOT NULL,
                output_tokens INTEGER NOT NULL,
                latency_ms INTEGER NOT NULL,
                cost_usd REAL NOT NULL,
                created_at INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_usage_events_date_profile
                ON usage_events(date, profile);",
        )
        .context("failed to initialize usage_events table")?;

        Ok(Self { conn })
    }

    pub fn record_turn(&self, profile: &str, metrics: &TurnMetrics) -> Result<()> {
        let now = unix_timestamp_secs();
        let date = utc_date_from_unix_secs(now);
        self.record_turn_at(&date, now, profile, metrics)
    }

    fn record_turn_at(
        &self,
        date: &str,
        created_at: i64,
        profile: &str,
        metrics: &TurnMetrics,
    ) -> Result<()> {
        self.conn
            .execute(
                "INSERT INTO usage_events (
                    date, profile, provider, model,
                    prompt_tokens, cached_tokens, output_tokens,
                    latency_ms, cost_usd, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    date,
                    profile,
                    metrics.provider,
                    metrics.model,
                    metrics.prompt_tokens as i64,
                    metrics.cached_tokens as i64,
                    metrics.output_tokens as i64,
                    metrics.latency_ms as i64,
                    metrics.estimated_cost_usd,
                    created_at,
                ],
            )
            .with_context(|| format!("failed to record usage turn for profile '{profile}'"))?;
        Ok(())
    }

    pub fn daily_summary(&self, limit_days: usize) -> Result<Vec<DailyUsageSummary>> {
        if limit_days == 0 {
            return Ok(Vec::new());
        }

        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    date,
                    profile,
                    COUNT(*) AS turns,
                    COALESCE(SUM(prompt_tokens), 0) AS prompt_tokens,
                    COALESCE(SUM(cached_tokens), 0) AS cached_tokens,
                    COALESCE(SUM(output_tokens), 0) AS output_tokens,
                    COALESCE(SUM(cost_usd), 0.0) AS total_cost_usd,
                    CAST(ROUND(COALESCE(AVG(latency_ms), 0.0)) AS INTEGER) AS avg_latency_ms
                 FROM usage_events
                 WHERE date IN (
                     SELECT DISTINCT date
                     FROM usage_events
                     ORDER BY date DESC
                     LIMIT ?1
                 )
                 GROUP BY date, profile
                 ORDER BY date DESC, profile ASC",
            )
            .context("failed to prepare daily_summary query")?;

        let rows = stmt
            .query_map(params![limit_days as i64], |row| {
                let turns: i64 = row.get(2)?;
                let prompt_tokens: i64 = row.get(3)?;
                let cached_tokens: i64 = row.get(4)?;
                let output_tokens: i64 = row.get(5)?;
                let avg_latency_ms: i64 = row.get(7)?;
                Ok(DailyUsageSummary {
                    date: row.get(0)?,
                    profile: row.get(1)?,
                    turns: turns.max(0) as usize,
                    prompt_tokens: prompt_tokens.max(0) as u64,
                    cached_tokens: cached_tokens.max(0) as u64,
                    output_tokens: output_tokens.max(0) as u64,
                    total_cost_usd: row.get(6)?,
                    avg_latency_ms: avg_latency_ms.max(0) as u64,
                })
            })
            .context("failed to query daily_summary")?;

        let mut summaries = Vec::new();
        for row in rows {
            summaries.push(row?);
        }
        Ok(summaries)
    }

    pub fn profile_totals(&self) -> Result<Vec<ProfileUsageTotals>> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    profile,
                    COUNT(*) AS turns,
                    COALESCE(SUM(prompt_tokens + output_tokens), 0) AS total_tokens,
                    COALESCE(SUM(cached_tokens), 0) AS cached_tokens,
                    COALESCE(SUM(cost_usd), 0.0) AS total_cost_usd,
                    CAST(ROUND(COALESCE(AVG(latency_ms), 0.0)) AS INTEGER) AS avg_latency_ms
                 FROM usage_events
                 GROUP BY profile
                 ORDER BY profile ASC",
            )
            .context("failed to prepare profile_totals query")?;

        let rows = stmt
            .query_map([], |row| {
                let turns: i64 = row.get(1)?;
                let total_tokens: i64 = row.get(2)?;
                let cached_tokens: i64 = row.get(3)?;
                let avg_latency_ms: i64 = row.get(5)?;
                Ok(ProfileUsageTotals {
                    profile: row.get(0)?,
                    turns: turns.max(0) as usize,
                    total_tokens: total_tokens.max(0) as u64,
                    cached_tokens: cached_tokens.max(0) as u64,
                    total_cost_usd: row.get(4)?,
                    avg_latency_ms: avg_latency_ms.max(0) as u64,
                })
            })
            .context("failed to query profile_totals")?;

        let mut totals = Vec::new();
        for row in rows {
            totals.push(row?);
        }
        Ok(totals)
    }

    /// Per-provider (and per-model) totals over the last `days` days, busiest first.
    /// `days == 0` means all time. `profile` narrows it to one profile.
    pub fn provider_totals(
        &self,
        days: u32,
        profile: Option<&str>,
    ) -> Result<Vec<ProviderUsageTotals>> {
        let since = window_start(days);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT
                    provider,
                    model,
                    COUNT(*),
                    COALESCE(SUM(prompt_tokens), 0),
                    COALESCE(SUM(cached_tokens), 0),
                    COALESCE(SUM(output_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0),
                    COALESCE(SUM(latency_ms), 0),
                    COALESCE(MAX(created_at), 0),
                    COALESCE(SUM(CASE WHEN prompt_tokens + output_tokens = 0 THEN 1 ELSE 0 END), 0)
                 FROM usage_events
                 WHERE created_at >= ?1 AND (?2 IS NULL OR profile = ?2)
                 GROUP BY provider, model",
            )
            .context("failed to prepare provider_totals query")?;
        let rows = stmt
            .query_map(params![since, profile], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?.max(0) as u64,
                    row.get::<_, i64>(3)?.max(0) as u64,
                    row.get::<_, i64>(4)?.max(0) as u64,
                    row.get::<_, i64>(5)?.max(0) as u64,
                    row.get::<_, f64>(6)?,
                    row.get::<_, i64>(7)?.max(0) as u64,
                    row.get::<_, i64>(8)?,
                    row.get::<_, i64>(9)?.max(0) as u64,
                ))
            })
            .context("failed to query provider_totals")?;

        let mut by_provider: Vec<(ProviderUsageTotals, u64)> = Vec::new();
        for row in rows {
            let (
                provider,
                model,
                turns,
                prompt,
                cached,
                output,
                cost,
                latency_sum,
                last,
                no_tokens,
            ) = row?;
            let idx = match by_provider.iter().position(|(p, _)| p.provider == provider) {
                Some(i) => i,
                None => {
                    by_provider.push((
                        ProviderUsageTotals {
                            provider: provider.clone(),
                            turns: 0,
                            prompt_tokens: 0,
                            cached_tokens: 0,
                            output_tokens: 0,
                            total_cost_usd: 0.0,
                            avg_latency_ms: 0,
                            last_used_at: 0,
                            turns_without_tokens: 0,
                            models: Vec::new(),
                        },
                        0,
                    ));
                    by_provider.len() - 1
                }
            };
            let (entry, latency_total) = &mut by_provider[idx];
            entry.turns += turns as usize;
            entry.prompt_tokens += prompt;
            entry.cached_tokens += cached;
            entry.output_tokens += output;
            entry.total_cost_usd += cost;
            entry.last_used_at = entry.last_used_at.max(last);
            entry.turns_without_tokens += no_tokens as usize;
            *latency_total += latency_sum;
            entry.models.push(ModelUsageTotals {
                model: if model.trim().is_empty() {
                    "default".to_string()
                } else {
                    model
                },
                turns: turns as usize,
                prompt_tokens: prompt,
                output_tokens: output,
                total_cost_usd: cost,
                avg_latency_ms: if turns > 0 { latency_sum / turns } else { 0 },
            });
        }

        let mut totals: Vec<ProviderUsageTotals> = by_provider
            .into_iter()
            .map(|(mut p, latency_total)| {
                p.avg_latency_ms = if p.turns > 0 {
                    latency_total / p.turns as u64
                } else {
                    0
                };
                p.models
                    .sort_by(|a, b| b.turns.cmp(&a.turns).then(a.model.cmp(&b.model)));
                p
            })
            .collect();
        totals.sort_by(|a, b| b.turns.cmp(&a.turns).then(a.provider.cmp(&b.provider)));
        Ok(totals)
    }

    /// Daily tokens / cost split by provider over the last `days` days (oldest first).
    pub fn daily_by_provider(
        &self,
        days: u32,
        profile: Option<&str>,
    ) -> Result<Vec<DailyProviderUsage>> {
        let since = window_start(days);
        let mut stmt = self
            .conn
            .prepare(
                "SELECT date, provider, COUNT(*),
                        COALESCE(SUM(prompt_tokens + output_tokens), 0),
                        COALESCE(SUM(cost_usd), 0.0)
                 FROM usage_events
                 WHERE created_at >= ?1 AND (?2 IS NULL OR profile = ?2)
                 GROUP BY date, provider
                 ORDER BY date ASC, provider ASC",
            )
            .context("failed to prepare daily_by_provider query")?;
        let rows = stmt
            .query_map(params![since, profile], |row| {
                Ok(DailyProviderUsage {
                    date: row.get(0)?,
                    provider: row.get(1)?,
                    turns: row.get::<_, i64>(2)?.max(0) as usize,
                    total_tokens: row.get::<_, i64>(3)?.max(0) as u64,
                    total_cost_usd: row.get(4)?,
                })
            })
            .context("failed to query daily_by_provider")?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .context("failed to read daily_by_provider rows")
    }

    pub fn today_totals(&self) -> Result<(u64, f64)> {
        let today = utc_date_from_unix_secs(unix_timestamp_secs());
        let (total_tokens, total_cost_usd): (i64, f64) = self
            .conn
            .query_row(
                "SELECT
                    COALESCE(SUM(prompt_tokens + output_tokens), 0),
                    COALESCE(SUM(cost_usd), 0.0)
                 FROM usage_events
                 WHERE date = ?1",
                params![today],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .context("failed to query today_totals")?;

        Ok((total_tokens.max(0) as u64, total_cost_usd))
    }
}

/// Start of a `days`-day window (UTC midnight, today counts as day 1); 0 = all time.
fn window_start(days: u32) -> i64 {
    if days == 0 {
        return 0;
    }
    let today_start = unix_timestamp_secs().div_euclid(86_400) * 86_400;
    today_start - (days as i64 - 1) * 86_400
}

fn unix_timestamp_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Convert Unix epoch seconds to a UTC `YYYY-MM-DD` string using Howard Hinnant's civil calendar formula.
pub fn utc_date_from_unix_secs(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;
    use crate::llm::Usage;

    static TEST_DB_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_db_path(label: &str) -> PathBuf {
        let id = TEST_DB_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "omegaz_usage_test_{}_{}_{}.db",
            std::process::id(),
            label,
            id
        ))
    }

    #[test]
    fn estimate_cost_usd_pricing_and_cache_discount() {
        // Local and CLI providers are free
        for provider in ["ollama", "agy-cli", "claude-code", "opencode", "gemini-cli"] {
            assert_eq!(
                estimate_cost_usd(provider, "any-model", 100_000, 50_000, 20_000),
                0.0
            );
        }

        // Anthropic Sonnet: $3/1M input, $15/1M output, 90% cache discount
        // 1M prompt with 500k cached -> 500k * $3 + 500k * $0.30 = $1.50 + $0.15 = $1.65
        // 100k output -> 0.1 * $15 = $1.50 => total $3.15
        let sonnet = estimate_cost_usd(
            "anthropic",
            "claude-sonnet-4-5",
            1_000_000,
            500_000,
            100_000,
        );
        assert!((sonnet - 3.15).abs() < 1e-9, "sonnet cost was {sonnet}");

        // Anthropic Opus: $15/$75
        let opus = estimate_cost_usd("anthropic", "claude-opus-4", 1_000_000, 0, 1_000_000);
        assert!((opus - 90.0).abs() < 1e-9, "opus cost was {opus}");

        // Anthropic Haiku: $0.80/$4
        let haiku = estimate_cost_usd("anthropic", "claude-3-5-haiku", 1_000_000, 0, 1_000_000);
        assert!((haiku - 4.80).abs() < 1e-9, "haiku cost was {haiku}");

        // OpenAI o4-mini must match o3/o4-mini ($1.10/$4.40), not gpt-mini
        let o4_mini = estimate_cost_usd("openai", "o4-mini", 1_000_000, 0, 1_000_000);
        assert!((o4_mini - 5.50).abs() < 1e-9, "o4-mini cost was {o4_mini}");

        // OpenAI gpt-4.1-mini: $0.40/$1.60
        let mini = estimate_cost_usd("openai", "gpt-4.1-mini", 1_000_000, 0, 1_000_000);
        assert!((mini - 2.00).abs() < 1e-9, "mini cost was {mini}");

        // OpenAI gpt-5: $2.50/$10
        let gpt5 = estimate_cost_usd("openai", "gpt-5", 1_000_000, 0, 1_000_000);
        assert!((gpt5 - 12.50).abs() < 1e-9, "gpt5 cost was {gpt5}");

        // Gemini Pro: $1.25/$5, Flash: $0.15/$0.60
        let gem_pro = estimate_cost_usd("gemini", "gemini-2.5-pro", 1_000_000, 0, 1_000_000);
        assert!((gem_pro - 6.25).abs() < 1e-9, "gem_pro cost was {gem_pro}");

        let gem_flash = estimate_cost_usd("gemini", "gemini-2.5-flash", 1_000_000, 0, 1_000_000);
        assert!(
            (gem_flash - 0.75).abs() < 1e-9,
            "gem_flash cost was {gem_flash}"
        );
    }

    #[test]
    fn utc_date_conversion_handles_epoch_and_leap_years() {
        assert_eq!(utc_date_from_unix_secs(0), "1970-01-01");
        // 2024-02-29T00:00:00Z = 1709164800
        assert_eq!(utc_date_from_unix_secs(1_709_164_800), "2024-02-29");
        // 2025-03-01T12:30:00Z = 1740832200
        assert_eq!(utc_date_from_unix_secs(1_740_832_200), "2025-03-01");
    }

    #[test]
    fn record_turn_daily_summary_and_profile_totals_compare_company_vs_personal() {
        let db_path = temp_db_path("profiles");
        let store = UsageStore::open(&db_path).expect("open usage store");

        let company_usage_1 = Usage {
            prompt_tokens: 1_000_000,
            cached_tokens: 500_000,
            output_tokens: 100_000,
        };
        let company_m1 = TurnMetrics::new(
            "anthropic",
            "claude-sonnet-4-5",
            400,
            Some(&company_usage_1),
            1,
        );

        let company_usage_2 = Usage {
            prompt_tokens: 500_000,
            cached_tokens: 0,
            output_tokens: 100_000,
        };
        let company_m2 = TurnMetrics::new("openai", "gpt-4.1", 600, Some(&company_usage_2), 0);

        let personal_usage = Usage {
            prompt_tokens: 200_000,
            cached_tokens: 100_000,
            output_tokens: 50_000,
        };
        let personal_m =
            TurnMetrics::new("gemini", "gemini-2.5-flash", 200, Some(&personal_usage), 0);

        // Record across two days plus today
        store
            .record_turn_at("2025-01-10", 1_736_467_200, "company", &company_m1)
            .expect("record company day1");
        store
            .record_turn_at("2025-01-11", 1_736_553_600, "company", &company_m2)
            .expect("record company day2");
        store
            .record_turn_at("2025-01-11", 1_736_553_700, "personal", &personal_m)
            .expect("record personal day2");

        // Daily summary limited to 1 most recent day should return both profiles on 2025-01-11
        let latest_day = store.daily_summary(1).expect("daily summary 1");
        assert_eq!(latest_day.len(), 2);
        assert_eq!(latest_day[0].date, "2025-01-11");
        assert_eq!(latest_day[0].profile, "company");
        assert_eq!(latest_day[0].turns, 1);
        assert_eq!(latest_day[0].prompt_tokens, 500_000);
        assert_eq!(latest_day[0].output_tokens, 100_000);
        assert_eq!(latest_day[0].avg_latency_ms, 600);

        assert_eq!(latest_day[1].date, "2025-01-11");
        assert_eq!(latest_day[1].profile, "personal");
        assert_eq!(latest_day[1].turns, 1);
        assert_eq!(latest_day[1].cached_tokens, 100_000);

        // Daily summary for 7 days should return all 3 rows ordered date DESC, profile ASC
        let all_days = store.daily_summary(7).expect("daily summary 7");
        assert_eq!(all_days.len(), 3);
        assert_eq!(all_days[2].date, "2025-01-10");
        assert_eq!(all_days[2].profile, "company");

        // Profile totals comparing company vs personal
        let totals = store.profile_totals().expect("profile totals");
        assert_eq!(totals.len(), 2);

        let company = &totals[0];
        assert_eq!(company.profile, "company");
        assert_eq!(company.turns, 2);
        assert_eq!(company.total_tokens, 1_700_000);
        assert_eq!(company.cached_tokens, 500_000);
        assert_eq!(company.avg_latency_ms, 500);
        assert!(company.total_cost_usd > 0.0);

        let personal = &totals[1];
        assert_eq!(personal.profile, "personal");
        assert_eq!(personal.turns, 1);
        assert_eq!(personal.total_tokens, 250_000);
        assert_eq!(personal.cached_tokens, 100_000);
        assert_eq!(personal.avg_latency_ms, 200);
        assert!(company.total_cost_usd > personal.total_cost_usd);

        // record_turn + today_totals
        store
            .record_turn("personal", &personal_m)
            .expect("record today turn");
        let (today_tokens, today_cost) = store.today_totals().expect("today totals");
        assert_eq!(today_tokens, 250_000);
        assert!((today_cost - personal_m.estimated_cost_usd).abs() < 1e-9);

        let _ = fs::remove_file(&db_path);
    }

    #[test]
    fn provider_totals_groups_by_provider_and_model() {
        let path = temp_db_path("providers");
        let store = UsageStore::open(&path).unwrap();
        let now = unix_timestamp_secs();
        let today = utc_date_from_unix_secs(now);
        let usage = Usage {
            prompt_tokens: 100,
            output_tokens: 50,
            cached_tokens: 10,
        };
        let a = TurnMetrics::new("anthropic", "claude-sonnet-4-5", 200, Some(&usage), 0);
        let b = TurnMetrics::new("anthropic", "claude-haiku-4-5", 100, Some(&usage), 0);
        let c = TurnMetrics::new("agy-cli", "auto", 400, None, 0);
        store.record_turn_at(&today, now, "work", &a).unwrap();
        store.record_turn_at(&today, now, "work", &a).unwrap();
        store.record_turn_at(&today, now, "home", &b).unwrap();
        store.record_turn_at(&today, now, "work", &c).unwrap();
        // outside a 7-day window
        store
            .record_turn_at("2000-01-01", 946_684_800, "work", &c)
            .unwrap();

        let all = store.provider_totals(7, None).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].provider, "anthropic");
        assert_eq!(all[0].turns, 3);
        assert_eq!(all[0].prompt_tokens, 300);
        assert_eq!(all[0].output_tokens, 150);
        assert_eq!(all[0].avg_latency_ms, 166);
        assert_eq!(all[0].models[0].model, "claude-sonnet-4-5");
        assert_eq!(all[0].models[0].turns, 2);
        assert_eq!(all[1].provider, "agy-cli");
        assert_eq!(all[1].turns_without_tokens, 1);

        let work = store.provider_totals(7, Some("work")).unwrap();
        assert_eq!(work[0].turns, 2);
        assert_eq!(store.provider_totals(0, None).unwrap()[1].turns, 2);

        let daily = store.daily_by_provider(7, None).unwrap();
        assert_eq!(daily.len(), 2);
        assert!(daily.iter().all(|d| d.date == today));

        let _ = std::fs::remove_file(&path);
    }
}
