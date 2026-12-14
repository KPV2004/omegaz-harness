use std::collections::HashSet;
use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;
use serde_json::Value;
use tokio::time::timeout;

use crate::config::ProviderSettings;

const DEFAULT_OLLAMA_HOST: &str = "http://localhost:11434";

/// คืนชื่อ environment variable มาตรฐานสำหรับ API key ของแต่ละ provider
pub fn default_api_key_env(provider: &str) -> &'static str {
    match provider {
        "gemini" => "GEMINI_API_KEY",
        "anthropic" => "ANTHROPIC_API_KEY",
        "openai" => "OPENAI_API_KEY",
        _ => "",
    }
}

/// ดึงรายการ models ที่ใช้ได้สำหรับแต่ละ provider (รองรับ Live Discovery พร้อม fallback)
pub async fn list_models_for_provider(
    provider: &str,
    settings: Option<&ProviderSettings>,
) -> Vec<String> {
    match provider {
        "agy-cli" => discover_agy_models().await,
        "opencode" => discover_opencode_models().await,
        "gemini-cli" => discover_gemini_cli_models().await,
        "ollama" => discover_ollama_models(settings).await,
        "claude-code" => vec![
            "auto".to_string(),
            "sonnet".to_string(),
            "opus".to_string(),
            "haiku".to_string(),
        ],
        "gemini" => vec![
            "gemini-2.5-flash".to_string(),
            "gemini-2.5-pro".to_string(),
            "gemini-2.5-flash-lite".to_string(),
        ],
        "anthropic" => vec![
            "claude-sonnet-4-6".to_string(),
            "claude-opus-4-6".to_string(),
            "claude-haiku-4-5".to_string(),
            "claude-sonnet-4-5".to_string(),
        ],
        "openai" => vec![
            "gpt-4.1-mini".to_string(),
            "gpt-4.1".to_string(),
            "gpt-5-mini".to_string(),
            "o4-mini".to_string(),
            "gpt-4o-mini".to_string(),
        ],
        _ => vec!["auto".to_string()],
    }
}

async fn run_cli_with_timeout(binary: &str, args: &[&str], secs: u64) -> Option<String> {
    let mut cmd = crate::platform::tokio_command(binary);
    cmd.args(args).kill_on_drop(true);
    let fut = cmd.output();
    let output = timeout(Duration::from_secs(secs), fut).await.ok()?.ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).into_owned())
}

async fn discover_agy_models() -> Vec<String> {
    if let Some(raw) = run_cli_with_timeout("agy", &["models"], 5).await {
        let models = parse_agy_models_output(&raw);
        if models.len() > 1 {
            return models;
        }
    }
    vec!["auto".to_string()]
}

async fn discover_opencode_models() -> Vec<String> {
    if let Some(raw) = run_cli_with_timeout("opencode", &["models"], 5).await {
        let models = parse_opencode_models_output(&raw);
        if models.len() > 1 {
            return models;
        }
    }
    vec!["auto".to_string()]
}

async fn discover_gemini_cli_models() -> Vec<String> {
    if let Some(raw) = run_cli_with_timeout("gemini", &["models", "-o", "json"], 5).await {
        let models = parse_gemini_models_json(&raw);
        if models.len() > 1 {
            return models;
        }
    }
    vec![
        "auto".to_string(),
        "gemini-2.5-pro".to_string(),
        "gemini-3.5-flash".to_string(),
        "gemini-3.1-flash-lite".to_string(),
    ]
}

#[derive(Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagModel>,
}

#[derive(Deserialize)]
struct OllamaTagModel {
    name: String,
}

fn resolve_ollama_host(settings: Option<&ProviderSettings>) -> String {
    if let Some(url) = settings
        .and_then(|s| s.base_url.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return url.trim_end_matches('/').to_string();
    }
    if let Ok(env_host) = std::env::var("OLLAMA_HOST") {
        let trimmed = env_host.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_end_matches('/').to_string();
        }
    }
    DEFAULT_OLLAMA_HOST.to_string()
}

async fn fetch_ollama_tags(host: &str, timeout_secs: u64) -> Option<Vec<String>> {
    let client = Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .build()
        .ok()?;
    let url = format!("{}/api/tags", host.trim_end_matches('/'));
    let resp = client.get(&url).send().await.ok()?;
    if !resp.status().is_success() {
        return None;
    }
    let parsed: OllamaTagsResponse = resp.json().await.ok()?;
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for m in parsed.models {
        let name = m.name.trim();
        if !name.is_empty() && seen.insert(name.to_string()) {
            models.push(name.to_string());
        }
    }
    if models.is_empty() {
        None
    } else {
        Some(models)
    }
}

fn parse_ollama_list_output(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut models = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some(token) = trimmed.split_whitespace().next() else {
            continue;
        };
        if token.eq_ignore_ascii_case("NAME") {
            continue;
        }
        if seen.insert(token.to_string()) {
            models.push(token.to_string());
        }
    }
    models
}

async fn discover_ollama_models(settings: Option<&ProviderSettings>) -> Vec<String> {
    let host = resolve_ollama_host(settings);
    if let Some(models) = fetch_ollama_tags(&host, 2).await {
        return models;
    }

    if let Some(raw) = run_cli_with_timeout("ollama", &["list"], 2).await {
        let models = parse_ollama_list_output(&raw);
        if !models.is_empty() {
            return models;
        }
    }

    vec![
        "llama3.2".to_string(),
        "qwen2.5-coder".to_string(),
        "deepseek-r1".to_string(),
    ]
}

/// Strip simple ANSI CSI escape sequences (`\x1b[...<letter>`)
fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            i += 2;
            while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                i += 1;
            }
            if i < bytes.len() {
                i += 1;
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_valid_agy_model_token(token: &str) -> bool {
    if !token.contains('-') {
        return false;
    }
    if token.starts_with('-') || token.ends_with('-') {
        return false;
    }
    if !token.chars().any(|c| c.is_ascii_alphanumeric()) {
        return false;
    }
    if !token
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/' | ':'))
    {
        return false;
    }
    let lower = token.to_ascii_lowercase();
    const IGNORED_PREFIXES: &[&str] = &[
        "loading",
        "fetching",
        "available",
        "model-",
        "header-",
        "error",
        "warning",
        "usage",
    ];
    if IGNORED_PREFIXES.iter().any(|p| lower.starts_with(p)) {
        return false;
    }
    true
}

/// Parse stdout จาก `agy models`: ลบ `\r` spinner, ดึง token แรกของบรรทัด model ID, deduplicate และใส่ `"auto"` นำหน้า
pub fn parse_agy_models_output(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut models = vec!["auto".to_string()];
    seen.insert("auto".to_string());

    for line in raw.lines() {
        let stripped = strip_ansi(line);
        let segment = stripped
            .split('\r')
            .rev()
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or("");
        let Some(token) = segment.split_whitespace().next() else {
            continue;
        };
        if is_valid_agy_model_token(token) && seen.insert(token.to_string()) {
            models.push(token.to_string());
        }
    }

    models
}

/// Parse stdout จาก `opencode models`: ดึงบรรทัดที่มี `/` (`provider/model`) และใส่ `"auto"` นำหน้า
pub fn parse_opencode_models_output(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut models = vec!["auto".to_string()];
    seen.insert("auto".to_string());

    for line in raw.lines() {
        let trimmed = strip_ansi(line).trim().to_string();
        if trimmed.is_empty() {
            continue;
        }
        let Some(token) = trimmed.split_whitespace().next() else {
            continue;
        };
        if token.contains("://") {
            continue;
        }
        if let Some((prov, model)) = token.split_once('/') {
            if !prov.is_empty() && !model.is_empty() && seen.insert(token.to_string()) {
                models.push(token.to_string());
            }
        }
    }

    models
}

fn collect_gemini_model_ids(val: &Value, seen: &mut HashSet<String>, out: &mut Vec<String>) {
    match val {
        Value::Array(items) => {
            for item in items {
                collect_gemini_model_ids(item, seen, out);
            }
        }
        Value::Object(map) => {
            for key in ["id", "modelId"] {
                if let Some(s) = map.get(key).and_then(Value::as_str) {
                    let cleaned = s.trim().strip_prefix("models/").unwrap_or(s.trim());
                    if !cleaned.is_empty() && seen.insert(cleaned.to_string()) {
                        out.push(cleaned.to_string());
                    }
                }
            }
            for child in map.values() {
                if child.is_array() || child.is_object() {
                    collect_gemini_model_ids(child, seen, out);
                }
            }
        }
        _ => {}
    }
}

/// Parse JSON output จาก `gemini models -o json`: ดึง `id` / `modelId` และให้ `"auto"` อยู่ตัวแรกเสมอ
pub fn parse_gemini_models_json(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut models = vec!["auto".to_string()];
    seen.insert("auto".to_string());

    let Ok(val) = serde_json::from_str::<Value>(raw) else {
        return models;
    };

    collect_gemini_model_ids(&val, &mut seen, &mut models);
    models
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_api_key_env_maps_known_providers() {
        assert_eq!(default_api_key_env("gemini"), "GEMINI_API_KEY");
        assert_eq!(default_api_key_env("anthropic"), "ANTHROPIC_API_KEY");
        assert_eq!(default_api_key_env("openai"), "OPENAI_API_KEY");
        assert_eq!(default_api_key_env("ollama"), "");
        assert_eq!(default_api_key_env("agy-cli"), "");
    }

    #[test]
    fn parse_agy_models_strips_spinner_headers_and_dedups() {
        let raw = "\
⠋ Loading models...\r⠙ Fetching models...\rAvailable models:\n\
NAME                     DESCRIPTION\n\
-----------------------  -----------------\n\
gemini-2.5-pro           Gemini 2.5 Pro\n\
\x1b[32mclaude-sonnet-4-6\x1b[0m        Claude Sonnet 4.6\n\
gemini-2.5-pro           Duplicate entry\n\
gpt-4.1-mini             OpenAI mini\n\
";
        let models = parse_agy_models_output(raw);
        assert_eq!(
            models,
            vec![
                "auto",
                "gemini-2.5-pro",
                "claude-sonnet-4-6",
                "gpt-4.1-mini"
            ]
        );
    }

    #[test]
    fn parse_opencode_models_extracts_provider_slash_model() {
        let raw = "\
Available models:
anthropic/claude-sonnet-4-6
openai/gpt-4.1-mini
anthropic/claude-sonnet-4-6
not-a-slash-model
https://example.com/ignore
google/gemini-2.5-pro
";
        let models = parse_opencode_models_output(raw);
        assert_eq!(
            models,
            vec![
                "auto",
                "anthropic/claude-sonnet-4-6",
                "openai/gpt-4.1-mini",
                "google/gemini-2.5-pro"
            ]
        );
    }

    #[test]
    fn parse_gemini_models_json_handles_id_and_model_id_with_auto_first() {
        let raw = r#"{
            "models": [
                { "id": "gemini-2.5-pro", "displayName": "Gemini 2.5 Pro" },
                { "modelId": "models/gemini-2.5-flash" },
                { "id": "auto" },
                { "id": "gemini-2.5-pro" },
                { "modelId": "gemini-3.5-flash" }
            ]
        }"#;
        let models = parse_gemini_models_json(raw);
        assert_eq!(
            models,
            vec![
                "auto",
                "gemini-2.5-pro",
                "gemini-2.5-flash",
                "gemini-3.5-flash"
            ]
        );
    }
}
