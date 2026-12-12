//! Marketplace แบบ herdr: ค้น repo บน GitHub ที่ติด topic `omegaz-mod`
//! แล้วอ่าน `omegaz-mod.toml` ทุกตัวใน repo เป็นรายการ mod ที่ติดตั้งได้
//!
//! - ไม่มี server ของเราเอง — เรียก GitHub API ตรงจากเครื่องผู้ใช้
//! - cache ผลลัพธ์ไว้ที่ `~/.omegaz/cache/market/` 30 นาที (ประหยัด rate limit)
//! - ตั้ง `GITHUB_TOKEN` / `GH_TOKEN` เพื่อเพิ่ม rate limit
//! - listing ไม่ได้ผ่านการตรวจสอบ: repo ติด topic เอง

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

use super::installed::{InstalledMods, ModSource};
use super::{MANIFEST_FILE, ModManifest};

pub const TOPIC: &str = "omegaz-mod";
pub const DEFAULT_API_BASE: &str = "https://api.github.com";
pub const DEFAULT_RAW_BASE: &str = "https://raw.githubusercontent.com";
pub const API_BASE_ENV: &str = "OMEGAZ_GITHUB_API";
pub const RAW_BASE_ENV: &str = "OMEGAZ_GITHUB_RAW";

const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// ความลึกสูงสุดของโฟลเดอร์ที่ค้นหา manifest (เท่ากับตอน install)
const MAX_MANIFEST_DEPTH: usize = 3;
const SKIP_DIRS: &[&str] = &["node_modules", "target", ".venv", ".git"];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchSort {
    /// ดาวมากสุด
    #[default]
    Stars,
    /// push ล่าสุด
    Updated,
    /// ตรงกับคำค้นมากสุด (เหมาะเมื่อมีคำค้น)
    Relevance,
}

impl SearchSort {
    fn api_param(self) -> Option<&'static str> {
        match self {
            SearchSort::Stars => Some("stars"),
            SearchSort::Updated => Some("updated"),
            SearchSort::Relevance => None,
        }
    }
}

/// repo 1 ใบในหน้า Browse
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoCard {
    pub owner: String,
    pub repo: String,
    pub description: Option<String>,
    pub stars: u64,
    pub language: Option<String>,
    pub pushed_at: Option<String>,
    pub html_url: String,
    pub default_branch: String,
}

impl RepoCard {
    pub fn full_name(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }
}

/// mod 1 ตัวใน repo (1 repo มีได้หลายตัว)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteMod {
    /// โฟลเดอร์ใน repo ("" = root)
    pub path: String,
    /// ใช้กับ `omegaz mod install <source>`
    pub source: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub category: String,
    pub tags: Vec<String>,
    pub tools: usize,
    pub has_ui: bool,
    pub has_build: bool,
    pub platforms: Vec<String>,
    pub min_omegaz_version: Option<String>,
    /// ลิงก์ไปดูโค้ดบน GitHub
    pub html_url: String,
    /// ติดตั้งอยู่ในเครื่องแล้ว (เติมด้วย [`annotate_installed`])
    #[serde(default)]
    pub installed: bool,
}

impl RemoteMod {
    /// L1 (prompt/knowledge) เสมอ, L2 ถ้ามี tools, L3 ถ้ามี UI panel
    pub fn levels(&self) -> Vec<&'static str> {
        let mut out = vec!["L1"];
        if self.tools > 0 {
            out.push("L2");
        }
        if self.has_ui {
            out.push("L3");
        }
        out
    }
}

pub struct MarketClient {
    http: reqwest::Client,
    api_base: String,
    raw_base: String,
    token: Option<String>,
    cache_dir: Option<PathBuf>,
}

impl MarketClient {
    /// สร้าง client จาก env (`OMEGAZ_GITHUB_API`, `OMEGAZ_GITHUB_RAW`, `GITHUB_TOKEN`/`GH_TOKEN`)
    /// และใช้ cache ที่ `<home>/cache/market`
    pub fn from_env(home: &Path) -> Result<Self> {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Self::new(
            env(API_BASE_ENV).unwrap_or_else(|| DEFAULT_API_BASE.into()),
            env(RAW_BASE_ENV).unwrap_or_else(|| DEFAULT_RAW_BASE.into()),
            env("GITHUB_TOKEN").or_else(|| env("GH_TOKEN")),
            Some(home.join("cache").join("market")),
        )
    }

    pub fn new(
        api_base: String,
        raw_base: String,
        token: Option<String>,
        cache_dir: Option<PathBuf>,
    ) -> Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent("omegaz-harness")
            .timeout(HTTP_TIMEOUT)
            .build()
            .context("สร้าง HTTP client ไม่สำเร็จ")?;
        Ok(Self {
            http,
            api_base: api_base.trim_end_matches('/').to_string(),
            raw_base: raw_base.trim_end_matches('/').to_string(),
            token,
            cache_dir,
        })
    }

    /// ค้น repo ที่ติด topic `omegaz-mod` (ไม่รวม fork และ archived)
    pub async fn search(
        &self,
        query: &str,
        sort: SearchSort,
        refresh: bool,
    ) -> Result<Vec<RepoCard>> {
        let query = query.trim();
        let cache_key = format!("search-{sort:?}-{query}");
        if !refresh && let Some(hit) = self.cache_get::<Vec<RepoCard>>(&cache_key) {
            return Ok(hit);
        }

        let mut q = format!("topic:{TOPIC} fork:false archived:false");
        if !query.is_empty() {
            q.push(' ');
            q.push_str(query);
        }
        let mut params = vec![("q", q), ("per_page", "30".to_string())];
        if let Some(s) = sort.api_param() {
            params.push(("sort", s.to_string()));
            params.push(("order", "desc".to_string()));
        }
        let url = format!("{}/search/repositories", self.api_base);
        let body: SearchResponse = self.get_json(&url, &params).await?;
        let cards = parse_search(body);
        self.cache_put(&cache_key, &cards);
        Ok(cards)
    }

    /// อ่าน `omegaz-mod.toml` ทุกตัวใน repo (manifest ที่ parse ไม่ได้จะถูกข้าม แบบ herdr)
    pub async fn repo_mods(&self, card: &RepoCard, refresh: bool) -> Result<Vec<RemoteMod>> {
        let cache_key = format!("repo-{}-{}-{}", card.owner, card.repo, card.default_branch);
        if !refresh && let Some(hit) = self.cache_get::<Vec<RemoteMod>>(&cache_key) {
            return Ok(hit);
        }

        let url = format!(
            "{}/repos/{}/{}/git/trees/{}",
            self.api_base, card.owner, card.repo, card.default_branch
        );
        let tree: TreeResponse = self
            .get_json(&url, &[("recursive", "1".to_string())])
            .await?;
        let paths: Vec<String> = tree.tree.into_iter().map(|e| e.path).collect();

        let mut mods = Vec::new();
        for dir in manifest_dirs(&paths) {
            let manifest_rel = join_rel(&dir, MANIFEST_FILE);
            let raw_url = format!(
                "{}/{}/{}/{}/{}",
                self.raw_base, card.owner, card.repo, card.default_branch, manifest_rel
            );
            let Ok(text) = self.get_text(&raw_url).await else {
                continue;
            };
            let has_ui = paths.iter().any(|p| *p == join_rel(&dir, "ui/index.html"));
            if let Some(m) = parse_remote_mod(card, &dir, &text, has_ui) {
                mods.push(m);
            }
        }
        self.cache_put(&cache_key, &mods);
        Ok(mods)
    }

    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        url: &str,
        params: &[(&str, String)],
    ) -> Result<T> {
        let mut req = self
            .http
            .get(url)
            .query(params)
            .header("Accept", "application/vnd.github+json");
        if let Some(token) = &self.token {
            req = req.bearer_auth(token);
        }
        let resp = req
            .send()
            .await
            .with_context(|| format!("เชื่อมต่อ {} ไม่ได้", self.api_base))?;
        let status = resp.status();
        if !status.is_success() {
            let remaining = resp
                .headers()
                .get("x-ratelimit-remaining")
                .and_then(|v| v.to_str().ok())
                .map(str::to_string);
            let text = resp.text().await.unwrap_or_default();
            if (status.as_u16() == 403 || status.as_u16() == 429)
                && (remaining.as_deref() == Some("0") || text.contains("rate limit"))
            {
                bail!("ชน rate limit ของ GitHub — รอสักครู่ หรือตั้ง GITHUB_TOKEN เพื่อเพิ่มโควตา");
            }
            bail!("GitHub ตอบ {status}: {}", truncate(&text, 200));
        }
        resp.json::<T>().await.context("อ่านผลลัพธ์จาก GitHub ไม่ได้")
    }

    async fn get_text(&self, url: &str) -> Result<String> {
        let resp = self.http.get(url).send().await?;
        if !resp.status().is_success() {
            bail!("{} → {}", url, resp.status());
        }
        Ok(resp.text().await?)
    }

    fn cache_get<T: for<'de> Deserialize<'de>>(&self, key: &str) -> Option<T> {
        let path = self.cache_path(key)?;
        let raw = std::fs::read_to_string(path).ok()?;
        let entry: CacheEntry<T> = serde_json::from_str(&raw).ok()?;
        let age = now_secs().saturating_sub(entry.fetched_at);
        (age < CACHE_TTL.as_secs()).then_some(entry.data)
    }

    fn cache_put<T: Serialize>(&self, key: &str, data: &T) {
        let Some(path) = self.cache_path(key) else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let entry = CacheEntry {
            fetched_at: now_secs(),
            data,
        };
        if let Ok(json) = serde_json::to_string(&entry) {
            let _ = std::fs::write(path, json);
        }
    }

    fn cache_path(&self, key: &str) -> Option<PathBuf> {
        let dir = self.cache_dir.as_ref()?;
        let safe: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .take(120)
            .collect();
        // กันคีย์ต่างกันแต่ sanitize แล้วชนกัน
        let hash = key.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
        Some(dir.join(format!("{safe}-{hash:016x}.json")))
    }
}

#[derive(Serialize, Deserialize)]
struct CacheEntry<T> {
    fetched_at: u64,
    data: T,
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
}

fn truncate(s: &str, max: usize) -> String {
    s.chars().take(max).collect()
}

// ---------- GitHub API shapes ----------

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    items: Vec<SearchItem>,
}

#[derive(Debug, Deserialize)]
struct SearchItem {
    name: String,
    owner: Owner,
    description: Option<String>,
    #[serde(default)]
    stargazers_count: u64,
    language: Option<String>,
    pushed_at: Option<String>,
    html_url: String,
    #[serde(default = "default_branch")]
    default_branch: String,
    #[serde(default)]
    fork: bool,
    #[serde(default)]
    archived: bool,
}

fn default_branch() -> String {
    "main".to_string()
}

#[derive(Debug, Deserialize)]
struct Owner {
    login: String,
}

#[derive(Debug, Deserialize)]
struct TreeResponse {
    #[serde(default)]
    tree: Vec<TreeEntry>,
}

#[derive(Debug, Deserialize)]
struct TreeEntry {
    path: String,
}

fn parse_search(body: SearchResponse) -> Vec<RepoCard> {
    body.items
        .into_iter()
        .filter(|i| !i.fork && !i.archived)
        .map(|i| RepoCard {
            owner: i.owner.login,
            repo: i.name,
            description: i.description,
            stars: i.stargazers_count,
            language: i.language,
            pushed_at: i.pushed_at,
            html_url: i.html_url,
            default_branch: i.default_branch,
        })
        .collect()
}

/// โฟลเดอร์ที่มี `omegaz-mod.toml` ("" = root) — ข้าม node_modules ฯลฯ และลึกไม่เกินกำหนด
fn manifest_dirs(paths: &[String]) -> Vec<String> {
    let mut dirs: Vec<String> = paths
        .iter()
        .filter_map(|p| {
            let dir = if p == MANIFEST_FILE {
                ""
            } else {
                p.strip_suffix(&format!("/{MANIFEST_FILE}"))?
            };
            let segments: Vec<&str> = if dir.is_empty() {
                Vec::new()
            } else {
                dir.split('/').collect()
            };
            if segments.len() > MAX_MANIFEST_DEPTH
                || segments
                    .iter()
                    .any(|s| SKIP_DIRS.contains(s) || s.starts_with('.'))
            {
                return None;
            }
            Some(dir.to_string())
        })
        .collect();
    dirs.sort();
    dirs
}

fn join_rel(dir: &str, file: &str) -> String {
    if dir.is_empty() {
        file.to_string()
    } else {
        format!("{dir}/{file}")
    }
}

fn parse_remote_mod(card: &RepoCard, dir: &str, text: &str, has_ui: bool) -> Option<RemoteMod> {
    let mut m: ModManifest = toml::from_str(text).ok()?;
    if m.id.trim().is_empty() {
        m.id = m.name.clone();
    }
    let source = if dir.is_empty() {
        card.full_name()
    } else {
        format!("{}/{dir}", card.full_name())
    };
    let html_url = if dir.is_empty() {
        card.html_url.clone()
    } else {
        format!("{}/tree/{}/{dir}", card.html_url, card.default_branch)
    };
    Some(RemoteMod {
        path: dir.to_string(),
        source,
        id: m.id,
        name: m.name,
        version: m.version,
        description: m.description,
        category: m.category,
        tags: m.tags,
        tools: m.tools.len(),
        has_ui: has_ui || m.ui_title.is_some(),
        has_build: !m.build.is_empty(),
        platforms: m.platforms,
        min_omegaz_version: m.min_omegaz_version,
        html_url,
        installed: false,
    })
}

/// ทำเครื่องหมาย mod ที่ติดตั้งจาก repo/subdir เดียวกันอยู่แล้ว
pub fn annotate_installed(home: &Path, mods: &mut [RemoteMod]) -> Result<()> {
    let state = InstalledMods::load(home)?;
    for m in mods.iter_mut() {
        m.installed = state.mods.values().any(|e| {
            e.source == ModSource::Github
                && e.repo.as_deref().is_some_and(|r| {
                    let loc = match &e.subdir {
                        Some(s) => format!("{r}/{s}"),
                        None => r.to_string(),
                    };
                    loc.eq_ignore_ascii_case(&m.source)
                })
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    fn card() -> RepoCard {
        RepoCard {
            owner: "kpv".into(),
            repo: "omegaz-sql".into(),
            description: None,
            stars: 3,
            language: None,
            pushed_at: None,
            html_url: "https://github.com/kpv/omegaz-sql".into(),
            default_branch: "main".into(),
        }
    }

    #[test]
    fn manifest_dirs_respects_depth_and_skips() {
        let paths: Vec<String> = [
            "omegaz-mod.toml",
            "mods/pg/omegaz-mod.toml",
            "mods/pg/ui/index.html",
            "a/b/c/d/omegaz-mod.toml",
            "node_modules/x/omegaz-mod.toml",
            ".hidden/omegaz-mod.toml",
            "mods/old/mod.toml",
            "README.md",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert_eq!(manifest_dirs(&paths), vec!["", "mods/pg"]);
    }

    #[test]
    fn parse_remote_mod_builds_source_and_levels() {
        let text = r#"
id = "kpv.pg"
name = "pg"
version = "0.2.0"
description = "Postgres"
[[build]]
command = ["make"]
[[tools]]
id = "explain"
description = "d"
command = ["./x"]
"#;
        let m = parse_remote_mod(&card(), "mods/pg", text, true).unwrap();
        assert_eq!(m.source, "kpv/omegaz-sql/mods/pg");
        assert_eq!(
            m.html_url,
            "https://github.com/kpv/omegaz-sql/tree/main/mods/pg"
        );
        assert_eq!(m.levels(), vec!["L1", "L2", "L3"]);
        assert!(m.has_build);

        let root = parse_remote_mod(
            &card(),
            "",
            "name='x'\nversion='1'\ndescription='d'\n",
            false,
        )
        .unwrap();
        assert_eq!(root.source, "kpv/omegaz-sql");
        assert_eq!(root.id, "x");
        assert_eq!(root.levels(), vec!["L1"]);

        assert!(parse_remote_mod(&card(), "", "name = [broken", false).is_none());
    }

    #[test]
    fn parse_search_drops_forks_and_archived() {
        let body: SearchResponse = serde_json::from_str(
            r#"{"items":[
              {"name":"a","owner":{"login":"o"},"description":"A","stargazers_count":5,
               "language":"Rust","pushed_at":"2026-12-01T00:00:00Z",
               "html_url":"https://github.com/o/a","default_branch":"main"},
              {"name":"f","owner":{"login":"o"},"html_url":"u","fork":true},
              {"name":"z","owner":{"login":"o"},"html_url":"u","archived":true}
            ]}"#,
        )
        .unwrap();
        let cards = parse_search(body);
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].full_name(), "o/a");
        assert_eq!(cards[0].stars, 5);
    }

    /// HTTP server ปลอมแบบง่าย: ตอบตาม prefix ของ path และนับจำนวน request
    fn fake_server(routes: Vec<(&'static str, u16, String)>) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", listener.local_addr().unwrap());
        let log = Arc::new(Mutex::new(Vec::new()));
        let log2 = log.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                if reader.read_line(&mut line).is_err() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let path = line.split_whitespace().nth(1).unwrap_or("/").to_string();
                log2.lock().unwrap().push(path.clone());
                let (status, body) = routes
                    .iter()
                    .find(|(p, _, _)| path.starts_with(p))
                    .map(|(_, s, b)| (*s, b.clone()))
                    .unwrap_or((404, "not found".into()));
                let resp = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        (addr, log)
    }

    #[tokio::test]
    async fn search_and_repo_mods_with_cache() {
        let search = r#"{"items":[{"name":"omegaz-sql","owner":{"login":"kpv"},
            "html_url":"https://github.com/kpv/omegaz-sql","default_branch":"main","stargazers_count":7}]}"#;
        let tree = r#"{"tree":[{"path":"mods/pg/omegaz-mod.toml"},{"path":"mods/bad/omegaz-mod.toml"},
            {"path":"mods/pg/ui/index.html"}]}"#;
        let (addr, log) = fake_server(vec![
            ("/search/repositories", 200, search.into()),
            ("/repos/kpv/omegaz-sql/git/trees/main", 200, tree.into()),
            (
                "/raw/kpv/omegaz-sql/main/mods/pg/omegaz-mod.toml",
                200,
                "id='kpv.pg'\nname='pg'\nversion='0.1.0'\ndescription='Postgres'\n".into(),
            ),
            (
                "/raw/kpv/omegaz-sql/main/mods/bad/omegaz-mod.toml",
                200,
                "name = [".into(),
            ),
        ]);
        let home = crate::mods::registry::tests::temp_home("market");
        let client = MarketClient::new(
            addr.clone(),
            format!("{addr}/raw"),
            None,
            Some(home.join("cache/market")),
        )
        .unwrap();

        let cards = client
            .search("sql", SearchSort::Stars, false)
            .await
            .unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].stars, 7);
        let first = log.lock().unwrap()[0].clone();
        assert!(first.contains("topic%3Aomegaz-mod"), "{first}");
        assert!(first.contains("sort=stars"));

        let mut mods = client.repo_mods(&cards[0], false).await.unwrap();
        assert_eq!(mods.len(), 1, "invalid manifest skipped");
        assert_eq!(mods[0].source, "kpv/omegaz-sql/mods/pg");
        assert!(mods[0].has_ui);

        // ครั้งที่สองมาจาก cache — ไม่ยิง request เพิ่ม
        let before = log.lock().unwrap().len();
        client
            .search("sql", SearchSort::Stars, false)
            .await
            .unwrap();
        client.repo_mods(&cards[0], false).await.unwrap();
        assert_eq!(log.lock().unwrap().len(), before);
        // refresh = ยิงใหม่
        client.search("sql", SearchSort::Stars, true).await.unwrap();
        assert_eq!(log.lock().unwrap().len(), before + 1);

        // annotate_installed
        let mut state = InstalledMods::default();
        state.mods.insert(
            "kpv.pg".into(),
            crate::mods::installed::InstalledEntry {
                source: ModSource::Github,
                repo: Some("kpv/omegaz-sql".into()),
                subdir: Some("mods/pg".into()),
                ..crate::mods::installed::InstalledEntry::local()
            },
        );
        state.save(&home).unwrap();
        annotate_installed(&home, &mut mods).unwrap();
        assert!(mods[0].installed);

        let _ = std::fs::remove_dir_all(&home);
    }

    #[tokio::test]
    async fn rate_limit_error_is_friendly() {
        let (addr, _) = fake_server(vec![(
            "/search/repositories",
            403,
            r#"{"message":"API rate limit exceeded"}"#.into(),
        )]);
        let client = MarketClient::new(addr.clone(), addr, None, None).unwrap();
        let err = client
            .search("", SearchSort::Updated, false)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("GITHUB_TOKEN"), "{err}");
    }
}
