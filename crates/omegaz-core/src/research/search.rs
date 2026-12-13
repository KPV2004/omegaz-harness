//! Keyless web search discovery for deep research, backed by DuckDuckGo HTML search.
//! No API key or account is required. Set `search_provider = "none"` under `[research]`
//! in `config.toml` to disable web search.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::config::ResearchSettings;

const SEARCH_TIMEOUT_SECS: u64 = 20;
const MAX_RESULTS_CAP: usize = 20;
const DEFAULT_DDG_HTML_URL: &str = "https://html.duckduckgo.com/html/";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[async_trait]
pub trait SearchProvider: Send + Sync {
    /// Provider id ("duckduckgo"), for logs and the UI.
    fn id(&self) -> &'static str;
    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>>;
}

/// Resolve the active web search provider. Defaults to keyless DuckDuckGo unless
/// `[research] search_provider = "none"`.
pub fn resolve_search_provider(
    settings: &ResearchSettings,
) -> Result<Option<Box<dyn SearchProvider>>> {
    let chosen = settings
        .search_provider
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match chosen {
        Some("none") => Ok(None),
        // Accept legacy provider names gracefully so old config.toml files keep working.
        None | Some("duckduckgo" | "tavily" | "brave" | "exa") => {
            Ok(Some(Box::new(DuckDuckGoSearch::new(None))))
        }
        Some(other) => bail!("unknown search provider '{other}' (known: duckduckgo, none)"),
    }
}

fn client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(SEARCH_TIMEOUT_SECS))
        .user_agent("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36")
        .build()
        .context("failed to build the HTTP client for web search")
}

fn keep_valid(hits: Vec<SearchHit>, max: usize) -> Vec<SearchHit> {
    let mut seen = std::collections::HashSet::new();
    hits.into_iter()
        .filter(|h| h.url.starts_with("http") && seen.insert(h.url.clone()))
        .take(max)
        .collect()
}

pub struct DuckDuckGoSearch {
    endpoint: String,
}

impl DuckDuckGoSearch {
    pub fn new(endpoint: Option<String>) -> Self {
        Self {
            endpoint: endpoint.unwrap_or_else(|| DEFAULT_DDG_HTML_URL.to_string()),
        }
    }
}

#[async_trait]
impl SearchProvider for DuckDuckGoSearch {
    fn id(&self) -> &'static str {
        "duckduckgo"
    }

    async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>> {
        let max = max_results.clamp(1, MAX_RESULTS_CAP);
        let resp = client()?
            .post(&self.endpoint)
            .header("Accept", "text/html,application/xhtml+xml")
            .form(&[("q", query)])
            .send()
            .await
            .context("DuckDuckGo search request failed")?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            let detail: String = body.chars().take(300).collect();
            bail!("DuckDuckGo search failed ({status}): {detail}");
        }
        let hits = parse_duckduckgo_html(&body);
        Ok(keep_valid(hits, max))
    }
}

fn parse_duckduckgo_html(html: &str) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let mut positions = Vec::new();
    let mut search_from = 0;

    while let Some(rel) = html[search_from..].find("result__a") {
        let idx = search_from + rel;
        if let Some(tag_start) = html[..idx].rfind('<') {
            let tag_slice = &html[tag_start..idx];
            if tag_slice.starts_with("<a") || tag_slice.starts_with("<A") {
                positions.push(tag_start);
            }
        }
        search_from = idx + "result__a".len();
    }

    for (i, &start) in positions.iter().enumerate() {
        let end = positions.get(i + 1).copied().unwrap_or(html.len());
        let block = &html[start..end];

        let Some(open_end) = block.find('>') else {
            continue;
        };
        let open_tag = &block[..open_end];
        let Some(raw_href) = extract_attr(open_tag, "href") else {
            continue;
        };
        let url = decode_ddg_url(&raw_href);
        if !url.starts_with("http") {
            continue;
        }

        let after_open = &block[open_end + 1..];
        let title_raw = after_open
            .find("</a>")
            .or_else(|| after_open.find("</A>"))
            .map(|c| &after_open[..c])
            .unwrap_or("");
        let title = clean_html_text(title_raw);

        let snippet = extract_snippet(after_open);
        hits.push(SearchHit {
            title,
            url,
            snippet,
        });
    }

    hits
}

fn extract_snippet(block: &str) -> String {
    let Some(marker) = block.find("result__snippet") else {
        return String::new();
    };
    let Some(open_end_rel) = block[marker..].find('>') else {
        return String::new();
    };
    let content_start = marker + open_end_rel + 1;
    let rest = &block[content_start..];
    let close_idx = rest
        .find("</a>")
        .into_iter()
        .chain(rest.find("</div>"))
        .chain(rest.find("</span>"))
        .min()
        .unwrap_or(rest.len().min(600));
    clean_html_text(&rest[..close_idx])
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{attr}={quote}");
        if let Some(pos) = tag.find(&needle) {
            let start = pos + needle.len();
            if let Some(end) = tag[start..].find(quote) {
                return Some(tag[start..start + end].to_string());
            }
        }
    }
    None
}

fn decode_ddg_url(raw_href: &str) -> String {
    let decoded = decode_html_entities(raw_href.trim());
    if let Some(idx) = decoded.find("uddg=") {
        let after = &decoded[idx + "uddg=".len()..];
        let encoded = after.split('&').next().unwrap_or(after);
        return percent_decode(encoded);
    }
    if decoded.starts_with("//") {
        return format!("https:{decoded}");
    }
    decoded
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        if bytes[i] == b'+' {
            out.push(b' ');
        } else {
            out.push(bytes[i]);
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn clean_html_text(raw: &str) -> String {
    let mut no_tags = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => no_tags.push(ch),
            _ => {}
        }
    }
    let decoded = decode_html_entities(&no_tags);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn decode_html_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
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
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            sock.write_all(reply.as_bytes()).await.unwrap();
        });
        (format!("http://{addr}"), seen)
    }

    #[tokio::test]
    async fn duckduckgo_parses_results_decodes_uddg_and_dedups() {
        let html = r#"
            <div class="result">
              <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Frust-lang.org%2Fbook%3Fa%3D1%26b%3D2&amp;rut=abc">The <b>Rust</b> Book &amp; Guide</a>
              <a class="result__snippet">Learn <b>Rust</b> ownership &amp; lifetimes.</a>
            </div>
            <div class="result">
              <a class="result__a" href="https://rust-lang.org/book?a=1&amp;b=2">Duplicate URL</a>
              <a class="result__snippet">Should be deduplicated.</a>
            </div>
            <div class="result">
              <a class="result__a" href="https://wasi.dev/docs">WASI Docs</a>
              <div class="result__snippet">Portable WebAssembly &quot;interfaces&quot;.</div>
            </div>
        "#;
        let (endpoint, seen) = mock_server(html).await;
        let hits = DuckDuckGoSearch::new(Some(endpoint))
            .search("rust wasm", 5)
            .await
            .unwrap();

        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].url, "https://rust-lang.org/book?a=1&b=2");
        assert_eq!(hits[0].title, "The Rust Book & Guide");
        assert_eq!(hits[0].snippet, "Learn Rust ownership & lifetimes.");
        assert_eq!(hits[1].url, "https://wasi.dev/docs");
        assert_eq!(hits[1].snippet, "Portable WebAssembly \"interfaces\".");

        let req = seen.lock().unwrap();
        assert!(req.contains("q=rust+wasm") || req.contains("q=rust%20wasm"));
    }

    #[tokio::test]
    async fn http_errors_are_reported() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 4096];
            let _ = sock.read(&mut buf).await;
            let body = "rate limited";
            let _ = sock
                .write_all(
                    format!(
                        "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                )
                .await;
        });
        let err = DuckDuckGoSearch::new(Some(format!("http://{addr}")))
            .search("q", 1)
            .await
            .unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("429") && msg.contains("rate limited"), "{msg}");
    }

    #[test]
    fn provider_resolution_defaults_to_keyless_duckduckgo() {
        let default = ResearchSettings::default();
        let p = resolve_search_provider(&default).unwrap().unwrap();
        assert_eq!(p.id(), "duckduckgo");

        // Legacy config values keep working without requiring API keys.
        let legacy = ResearchSettings {
            search_provider: Some("tavily".into()),
            api_key_env: Some("TAVILY_API_KEY".into()),
        };
        let p = resolve_search_provider(&legacy).unwrap().unwrap();
        assert_eq!(p.id(), "duckduckgo");

        let off = ResearchSettings {
            search_provider: Some("none".into()),
            api_key_env: None,
        };
        assert!(resolve_search_provider(&off).unwrap().is_none());

        let unknown = ResearchSettings {
            search_provider: Some("bing".into()),
            api_key_env: None,
        };
        assert!(resolve_search_provider(&unknown).is_err());
    }
}
