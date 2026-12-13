//! Web search discovery for research: a small `SearchProvider` trait with Tavily, Brave
//! and Exa behind it. The API key is read from an environment variable (never stored in
//! config), and which provider to use comes from `[research]` in config.toml or, when not
//! set, from whichever key is present.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::config::ResearchSettings;

const SEARCH_TIMEOUT_SECS: u64 = 20;
const MAX_RESULTS_CAP: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[async_trait]
pub trait SearchProvider: Send + Sync {
    /// Provider id ("tavily", "brave", "exa"), for logs and the UI.
    fn id(&self) -> &'static str;
    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>>;
}

/// The providers omegaZ knows, with the env var each one's key is read from by default.
pub const SEARCH_PROVIDERS: &[(&str, &str)] = &[
    ("tavily", "TAVILY_API_KEY"),
    ("brave", "BRAVE_SEARCH_API_KEY"),
    ("exa", "EXA_API_KEY"),
];

/// The configured search provider, or the first one whose key is set. `Ok(None)` when no
/// provider is configured and no key is present (research then works from given sources).
pub fn resolve_search_provider(
    settings: &ResearchSettings,
) -> Result<Option<Box<dyn SearchProvider>>> {
    resolve_with_env(settings, |name| std::env::var(name).ok())
}

fn resolve_with_env(
    settings: &ResearchSettings,
    env: impl Fn(&str) -> Option<String>,
) -> Result<Option<Box<dyn SearchProvider>>> {
    let key_from = |var: &str| {
        env(var)
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
    };
    let chosen = settings
        .search_provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match chosen {
        Some("none") => Ok(None),
        Some(id) => {
            let default_var = SEARCH_PROVIDERS
                .iter()
                .find(|(p, _)| *p == id)
                .map(|(_, v)| *v)
                .with_context(|| {
                    format!("unknown search provider '{id}' (known: tavily, brave, exa)")
                })?;
            let var = settings
                .api_key_env
                .as_deref()
                .filter(|v| !v.trim().is_empty())
                .unwrap_or(default_var);
            let key = key_from(var).with_context(|| {
                format!("search provider '{id}' needs the {var} environment variable")
            })?;
            Ok(Some(build(id, key, None)))
        }
        None => Ok(SEARCH_PROVIDERS
            .iter()
            .find_map(|(id, var)| key_from(var).map(|key| build(id, key, None)))),
    }
}

fn build(id: &str, key: String, base_url: Option<String>) -> Box<dyn SearchProvider> {
    match id {
        "brave" => Box::new(BraveSearch::new(key, base_url)),
        "exa" => Box::new(ExaSearch::new(key, base_url)),
        _ => Box::new(TavilySearch::new(key, base_url)),
    }
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(SEARCH_TIMEOUT_SECS))
        .user_agent("omegaz-research/0.3")
        .build()
        .context("failed to build the HTTP client for web search")
}

async fn read_json(resp: reqwest::Response, provider: &str) -> Result<Value> {
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        let detail: String = body.chars().take(300).collect();
        bail!("{provider} search failed ({status}): {detail}");
    }
    serde_json::from_str(&body).with_context(|| format!("{provider} returned invalid JSON"))
}

fn text(v: &Value, key: &str) -> String {
    v.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn keep_valid(hits: Vec<SearchHit>, max: usize) -> Vec<SearchHit> {
    let mut seen = std::collections::HashSet::new();
    hits.into_iter()
        .filter(|h| h.url.starts_with("http") && seen.insert(h.url.clone()))
        .take(max)
        .collect()
}

pub struct TavilySearch {
    key: String,
    base_url: String,
}

impl TavilySearch {
    pub fn new(key: String, base_url: Option<String>) -> Self {
        Self {
            key,
            base_url: base_url.unwrap_or_else(|| "https://api.tavily.com".to_string()),
        }
    }
}

#[async_trait]
impl SearchProvider for TavilySearch {
    fn id(&self) -> &'static str {
        "tavily"
    }

    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>> {
        let max = max_results.clamp(1, MAX_RESULTS_CAP);
        let resp = client()?
            .post(format!("{}/search", self.base_url))
            .bearer_auth(&self.key)
            .json(&json!({ "query": query, "max_results": max, "search_depth": "basic" }))
            .send()
            .await
            .context("Tavily search request failed")?;
        let v = read_json(resp, "Tavily").await?;
        let hits = v
            .get("results")
            .and_then(Value::as_array)
            .map(|rs| {
                rs.iter()
                    .map(|r| SearchHit {
                        title: text(r, "title"),
                        url: text(r, "url"),
                        snippet: text(r, "content"),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(keep_valid(hits, max))
    }
}

pub struct BraveSearch {
    key: String,
    base_url: String,
}

impl BraveSearch {
    pub fn new(key: String, base_url: Option<String>) -> Self {
        Self {
            key,
            base_url: base_url.unwrap_or_else(|| "https://api.search.brave.com".to_string()),
        }
    }
}

#[async_trait]
impl SearchProvider for BraveSearch {
    fn id(&self) -> &'static str {
        "brave"
    }

    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>> {
        let max = max_results.clamp(1, MAX_RESULTS_CAP);
        let resp = client()?
            .get(format!("{}/res/v1/web/search", self.base_url))
            .header("X-Subscription-Token", &self.key)
            .header("Accept", "application/json")
            .query(&[("q", query), ("count", &max.to_string())])
            .send()
            .await
            .context("Brave search request failed")?;
        let v = read_json(resp, "Brave").await?;
        let hits = v
            .pointer("/web/results")
            .and_then(Value::as_array)
            .map(|rs| {
                rs.iter()
                    .map(|r| SearchHit {
                        title: text(r, "title"),
                        url: text(r, "url"),
                        snippet: super::extract::html_to_markdown(&text(r, "description")),
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(keep_valid(hits, max))
    }
}

pub struct ExaSearch {
    key: String,
    base_url: String,
}

impl ExaSearch {
    pub fn new(key: String, base_url: Option<String>) -> Self {
        Self {
            key,
            base_url: base_url.unwrap_or_else(|| "https://api.exa.ai".to_string()),
        }
    }
}

#[async_trait]
impl SearchProvider for ExaSearch {
    fn id(&self) -> &'static str {
        "exa"
    }

    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>> {
        let max = max_results.clamp(1, MAX_RESULTS_CAP);
        let resp = client()?
            .post(format!("{}/search", self.base_url))
            .header("x-api-key", &self.key)
            .json(&json!({
                "query": query,
                "numResults": max,
                "contents": { "highlights": { "numSentences": 2 } }
            }))
            .send()
            .await
            .context("Exa search request failed")?;
        let v = read_json(resp, "Exa").await?;
        let hits = v
            .get("results")
            .and_then(Value::as_array)
            .map(|rs| {
                rs.iter()
                    .map(|r| {
                        let snippet = r
                            .get("highlights")
                            .and_then(Value::as_array)
                            .map(|h| {
                                h.iter()
                                    .filter_map(Value::as_str)
                                    .collect::<Vec<_>>()
                                    .join(" … ")
                            })
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| text(r, "text"));
                        SearchHit {
                            title: text(r, "title"),
                            url: text(r, "url"),
                            snippet,
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(keep_valid(hits, max))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// A one-request HTTP server: answers with `body` and hands back the raw request.
    async fn mock_server(body: &'static str) -> (String, Arc<Mutex<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 16 * 1024];
            let n = sock.read(&mut buf).await.unwrap();
            *seen2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).into_owned();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
        });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn tavily_sends_the_key_and_parses_results() {
        let (base, seen) = mock_server(
            r#"{"results":[{"title":"A","url":"https://a.example","content":"alpha"},{"title":"dup","url":"https://a.example","content":"x"},{"title":"bad","url":"","content":"y"}]}"#,
        )
        .await;
        let hits = TavilySearch::new("tv-key".into(), Some(base))
            .search("rust wasm", 5)
            .await
            .unwrap();
        assert_eq!(hits.len(), 1, "duplicates and empty urls dropped");
        assert_eq!(hits[0].snippet, "alpha");
        let req = seen.lock().unwrap().to_lowercase();
        assert!(req.contains("authorization: bearer tv-key"));
        assert!(req.contains("\"query\":\"rust wasm\""));
    }

    #[tokio::test]
    async fn brave_uses_its_header_and_strips_html_from_snippets() {
        let (base, seen) = mock_server(
            r#"{"web":{"results":[{"title":"B","url":"https://b.example","description":"<strong>bold</strong> claim"}]}}"#,
        )
        .await;
        let hits = BraveSearch::new("br-key".into(), Some(base))
            .search("q", 3)
            .await
            .unwrap();
        assert_eq!(hits[0].snippet, "**bold** claim");
        let req = seen.lock().unwrap().to_lowercase();
        assert!(req.contains("x-subscription-token: br-key"));
        assert!(req.contains("count=3"));
    }

    #[tokio::test]
    async fn exa_prefers_highlights() {
        let (base, seen) = mock_server(
            r#"{"results":[{"title":"E","url":"https://e.example","highlights":["one","two"],"text":"full"}]}"#,
        )
        .await;
        let hits = ExaSearch::new("ex-key".into(), Some(base))
            .search("q", 2)
            .await
            .unwrap();
        assert_eq!(hits[0].snippet, "one … two");
        assert!(
            seen.lock()
                .unwrap()
                .to_lowercase()
                .contains("x-api-key: ex-key")
        );
    }

    #[tokio::test]
    async fn http_errors_are_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = r#"{"error":"invalid key"}"#;
            let _ = sock
                .write_all(
                    format!(
                        "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await;
        });
        let err = TavilySearch::new("k".into(), Some(format!("http://{addr}")))
            .search("q", 1)
            .await
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("401") && msg.contains("invalid key"), "{msg}");
    }

    #[test]
    fn provider_resolution() {
        let none = ResearchSettings::default();
        let empty_env = |_: &str| None;
        assert!(resolve_with_env(&none, empty_env).unwrap().is_none());

        // auto: the first provider whose key is set
        let p = resolve_with_env(&none, |v| (v == "EXA_API_KEY").then(|| "k".to_string()))
            .unwrap()
            .unwrap();
        assert_eq!(p.id(), "exa");

        // explicit provider without its key is an error that names the variable
        let brave = ResearchSettings {
            search_provider: Some("brave".into()),
            api_key_env: None,
        };
        let err = resolve_with_env(&brave, empty_env).err().unwrap();
        assert!(format!("{err:#}").contains("BRAVE_SEARCH_API_KEY"));

        // custom env var name
        let custom = ResearchSettings {
            search_provider: Some("tavily".into()),
            api_key_env: Some("MY_TAVILY".into()),
        };
        let p = resolve_with_env(&custom, |v| (v == "MY_TAVILY").then(|| "k".to_string()))
            .unwrap()
            .unwrap();
        assert_eq!(p.id(), "tavily");

        let off = ResearchSettings {
            search_provider: Some("none".into()),
            api_key_env: None,
        };
        assert!(
            resolve_with_env(&off, |_| Some("k".into()))
                .unwrap()
                .is_none()
        );
        let unknown = ResearchSettings {
            search_provider: Some("bing".into()),
            api_key_env: None,
        };
        assert!(resolve_with_env(&unknown, |_| Some("k".into())).is_err());
    }
}
