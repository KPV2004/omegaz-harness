use serde::{Deserialize, Serialize};
use tracing_subscriber::EnvFilter;

use crate::llm::Usage;

/// Initialize global tracing subscriber using `OMEGAZ_LOG` environment filter
/// (defaults to `warn`). Safe to call multiple times.
pub fn init_tracing() {
    let filter = EnvFilter::try_from_env("OMEGAZ_LOG").unwrap_or_else(|_| EnvFilter::new("warn"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
}

/// Structured observability metrics captured for a single LLM turn.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TurnMetrics {
    pub provider: String,
    pub model: String,
    pub latency_ms: u64,
    pub prompt_tokens: u32,
    pub cached_tokens: u32,
    pub output_tokens: u32,
    pub cache_hit_ratio: f64,
    pub redactions: usize,
    #[serde(default)]
    pub estimated_cost_usd: f64,
}

impl TurnMetrics {
    /// Construct [`TurnMetrics`] from provider metadata, latency, optional token [`Usage`],
    /// and secret redaction count.
    pub fn new(
        provider: impl Into<String>,
        model: impl Into<String>,
        latency_ms: u64,
        usage: Option<&Usage>,
        redactions: usize,
    ) -> Self {
        let (prompt_tokens, cached_tokens, output_tokens) = match usage {
            Some(u) => (u.prompt_tokens, u.cached_tokens, u.output_tokens),
            None => (0, 0, 0),
        };
        let cache_hit_ratio = if prompt_tokens > 0 {
            cached_tokens as f64 / prompt_tokens as f64
        } else {
            0.0
        };

        let provider = provider.into();
        let model = model.into();
        let estimated_cost_usd = crate::usage::estimate_cost_usd(
            &provider,
            &model,
            prompt_tokens,
            cached_tokens,
            output_tokens,
        );

        Self {
            provider,
            model,
            latency_ms,
            prompt_tokens,
            cached_tokens,
            output_tokens,
            cache_hit_ratio,
            redactions,
            estimated_cost_usd,
        }
    }
}

/// Emit structured turn metrics via `tracing::info!`.
pub fn log_turn_metrics(metrics: &TurnMetrics) {
    tracing::info!(
        provider = %metrics.provider,
        model = %metrics.model,
        latency_ms = metrics.latency_ms,
        prompt_tokens = metrics.prompt_tokens,
        cached_tokens = metrics.cached_tokens,
        output_tokens = metrics.output_tokens,
        cache_hit_ratio = metrics.cache_hit_ratio,
        redactions = metrics.redactions,
        estimated_cost_usd = metrics.estimated_cost_usd,
        "llm_turn_completed"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_metrics_computes_cache_hit_ratio_with_usage() {
        let usage = Usage {
            prompt_tokens: 200,
            output_tokens: 50,
            cached_tokens: 150,
        };
        let metrics = TurnMetrics::new("gemini", "gemini-2.5-pro", 420, Some(&usage), 2);
        assert_eq!(metrics.provider, "gemini");
        assert_eq!(metrics.model, "gemini-2.5-pro");
        assert_eq!(metrics.latency_ms, 420);
        assert_eq!(metrics.prompt_tokens, 200);
        assert_eq!(metrics.cached_tokens, 150);
        assert_eq!(metrics.output_tokens, 50);
        assert!((metrics.cache_hit_ratio - 0.75).abs() < f64::EPSILON);
        assert_eq!(metrics.redactions, 2);
        assert!(metrics.estimated_cost_usd > 0.0);
    }

    #[test]
    fn turn_metrics_handles_missing_or_zero_prompt_tokens() {
        let m_none = TurnMetrics::new("ollama", "llama3", 100, None, 0);
        assert_eq!(m_none.prompt_tokens, 0);
        assert_eq!(m_none.cached_tokens, 0);
        assert_eq!(m_none.output_tokens, 0);
        assert_eq!(m_none.cache_hit_ratio, 0.0);

        let zero_usage = Usage {
            prompt_tokens: 0,
            output_tokens: 10,
            cached_tokens: 0,
        };
        let m_zero = TurnMetrics::new("ollama", "llama3", 50, Some(&zero_usage), 1);
        assert_eq!(m_zero.cache_hit_ratio, 0.0);
        assert_eq!(m_zero.output_tokens, 10);
        assert_eq!(m_zero.redactions, 1);
    }

    #[test]
    fn init_tracing_is_idempotent() {
        init_tracing();
        init_tracing();
    }
}
