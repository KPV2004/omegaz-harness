//! Tauri commands for the Knowledge page: see what each profile knows, add or remove
//! documents, re-index, and check / install the embedding model.

use std::fs;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use omegaz_core::config;
use omegaz_core::rag::{
    self, DocFrontmatter, DocStatus, EmbeddingHealth, KnowledgeStore, SyncReport, WikiBacklinkDto,
    WikiNodeDto,
};
use serde::Serialize;

/// Largest file copied into a knowledge folder.
const MAX_IMPORT_BYTES: u64 = 50 * 1024 * 1024;
const SUPPORTED: &[&str] = &["md", "txt", "pdf"];

#[derive(Debug, Clone, Serialize)]
pub struct KnowledgeOverviewDto {
    pub profile: String,
    pub dir: String,
    pub files: Vec<DocStatus>,
    pub embedding: EmbeddingHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct WikiOverviewDto {
    pub profile: String,
    pub dir: String,
    pub nodes: Vec<WikiNodeDto>,
    pub projects: Vec<String>,
    pub files: Vec<DocStatus>,
    pub embedding: EmbeddingHealth,
}

#[derive(Debug, Clone, Serialize)]
pub struct WikiDocDetailDto {
    pub rel_path: String,
    pub abs_path: String,
    pub frontmatter: DocFrontmatter,
    pub body: String,
    pub raw: String,
    pub is_editable: bool,
    pub backlinks: Vec<WikiBacklinkDto>,
    pub wikilinks: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportResultDto {
    /// paths (relative to the knowledge folder) that were added
    pub added: Vec<String>,
    /// "<path>: <reason>" for anything skipped
    pub skipped: Vec<String>,
}

struct ProfileKnowledge {
    name: String,
    dir: PathBuf,
    db: PathBuf,
    ollama_host: Option<String>,
}

fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

fn profile_knowledge(profile: &str) -> Result<ProfileKnowledge, String> {
    let home = config::omegaz_home().map_err(err)?;
    let cfg = config::load_config(&home).map_err(err)?;
    let name = if profile.trim().is_empty() {
        cfg.default_profile.clone()
    } else {
        profile.trim().to_string()
    };
    let p = cfg
        .get_profile(&name)
        .ok_or_else(|| format!("ไม่พบ profile '{name}'"))?;
    Ok(ProfileKnowledge {
        dir: home.join(&p.knowledge_dir),
        db: home.join("profiles").join(&name).join("rag.db"),
        ollama_host: cfg.providers.get("ollama").and_then(|s| s.base_url.clone()),
        name,
    })
}

#[tauri::command]
pub async fn knowledge_overview(profile: String) -> Result<KnowledgeOverviewDto, String> {
    let pk = profile_knowledge(&profile)?;
    let model = rag::default_embed_model();
    let embedding = rag::embedding_health(pk.ollama_host.as_deref(), &model).await;
    let (dir, db) = (pk.dir.clone(), pk.db.clone());
    let files = tauri::async_runtime::spawn_blocking(move || {
        KnowledgeStore::open(&db)?.document_status(&dir, &model)
    })
    .await
    .map_err(err)?
    .map_err(err)?;
    Ok(KnowledgeOverviewDto {
        profile: pk.name,
        dir: pk.dir.display().to_string(),
        files,
        embedding,
    })
}

/// Open native OS file/folder picker (supports multiple selections).
#[tauri::command]
pub async fn knowledge_pick_files(allow_directories: Option<bool>) -> Result<Vec<String>, String> {
    let pick_dirs = allow_directories.unwrap_or(false);

    #[cfg(target_os = "macos")]
    {
        let script = if pick_dirs {
            "set picked to choose folder with prompt \"Select Knowledge Folders\" with multiple selections allowed\n\
             set out to \"\"\n\
             repeat with p in picked\n\
               set out to out & POSIX path of p & linefeed\n\
             end repeat\n\
             return out"
        } else {
            "set picked to choose file with prompt \"Select Knowledge Files\" with multiple selections allowed\n\
             set out to \"\"\n\
             repeat with p in picked\n\
               set out to out & POSIX path of p & linefeed\n\
             end repeat\n\
             return out"
        };
        let output = tokio::process::Command::new("osascript")
            .args(["-e", script])
            .output()
            .await
            .map_err(|e| format!("Failed to open file picker: {e}"))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        return Ok(parse_picker_lines(&output.stdout));
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = tokio::process::Command::new("zenity");
        cmd.arg("--file-selection")
            .arg("--multiple")
            .arg("--separator=\n");
        if pick_dirs {
            cmd.arg("--directory")
                .arg("--title=Select Knowledge Folders");
        } else {
            cmd.arg("--title=Select Knowledge Files");
        }
        let output = cmd
            .output()
            .await
            .map_err(|e| format!("Failed to open file picker: {e}"))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        return Ok(parse_picker_lines(&output.stdout));
    }

    #[cfg(target_os = "windows")]
    {
        let script = if pick_dirs {
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.FolderBrowserDialog; \
             $d.Description = 'Select Knowledge Folder'; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { \
                 Write-Output $d.SelectedPath \
             }"
        } else {
            "[Console]::OutputEncoding = [System.Text.Encoding]::UTF8; \
             Add-Type -AssemblyName System.Windows.Forms; \
             $d = New-Object System.Windows.Forms.OpenFileDialog; \
             $d.Title = 'Select Knowledge Files'; \
             $d.Multiselect = $true; \
             if ($d.ShowDialog() -eq [System.Windows.Forms.DialogResult]::OK) { \
                 $d.FileNames | ForEach-Object { Write-Output $_ } \
             }"
        };
        let mut std_cmd = std::process::Command::new("powershell");
        std_cmd.args(["-NoProfile", "-NonInteractive", "-STA", "-Command", script]);
        omegaz_core::platform::hide_window_std(&mut std_cmd);
        let output = tokio::process::Command::from(std_cmd)
            .output()
            .await
            .map_err(|e| format!("Failed to open file picker: {e}"))?;
        if !output.status.success() {
            return Ok(Vec::new());
        }
        return Ok(parse_picker_lines(&output.stdout));
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let _ = pick_dirs;
        Err("Native file picker is not supported on this OS".to_string())
    }
}

fn parse_picker_lines(stdout: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stdout)
        .lines()
        .map(|l| l.trim_end_matches('\r').trim().to_string())
        .filter(|l| !l.is_empty())
        .collect()
}

/// Profile-scoped Wiki overview: nodes, projects, file status, and embedding health.
/// Auto-backfills `wiki_nodes` if files exist on disk but the wiki graph is empty.
#[tauri::command]
pub async fn knowledge_wiki_overview(
    profile: String,
    project_filter: Option<String>,
) -> Result<WikiOverviewDto, String> {
    let pk = profile_knowledge(&profile)?;
    let model = rag::default_embed_model();
    let embedding = rag::embedding_health(pk.ollama_host.as_deref(), &model).await;
    let (dir, db) = (pk.dir.clone(), pk.db.clone());
    let (nodes, projects, files) =
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            let mut store = KnowledgeStore::open(&db).map_err(err)?;
            let mut files = store.document_status(&dir, &model).map_err(err)?;
            if dir.exists()
                && !files.is_empty()
                && store.list_wiki_nodes(None).map_err(err)?.is_empty()
            {
                store.index_directory(&dir).map_err(err)?;
                files = store.document_status(&dir, &model).map_err(err)?;
            }
            let nodes = store
                .list_wiki_nodes(project_filter.as_deref())
                .map_err(err)?;
            let projects = store.list_projects().map_err(err)?;
            Ok((nodes, projects, files))
        })
        .await
        .map_err(err)??;

    Ok(WikiOverviewDto {
        profile: pk.name,
        dir: pk.dir.display().to_string(),
        nodes,
        projects,
        files,
        embedding,
    })
}

/// Safely resolve a relative path inside `root`, rejecting `..`, absolute paths, or symlink escapes.
fn resolve_safe_rel_path(root: &Path, rel_path: &str) -> Result<(String, PathBuf), String> {
    let trimmed = rel_path.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return Err("เส้นทางไฟล์ต้องไม่ว่าง".to_string());
    }
    let rel = Path::new(&trimmed);
    let mut clean_parts = Vec::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(part) => clean_parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(format!("เส้นทางไฟล์ไม่ถูกต้อง: {rel_path}"));
            }
        }
    }
    if clean_parts.is_empty() {
        return Err("เส้นทางไฟล์ต้องไม่ว่าง".to_string());
    }
    let norm = clean_parts.join("/");
    let abs = root.join(&norm);
    if root.exists() && abs.exists() {
        let canon_root = root.canonicalize().map_err(err)?;
        let canon_abs = abs.canonicalize().map_err(err)?;
        if !canon_abs.starts_with(&canon_root) {
            return Err("ไม่อนุญาตให้เข้าถึงไฟล์นอกโฟลเดอร์ knowledge".to_string());
        }
    }
    Ok((norm, abs))
}

fn is_editable_text(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "txt"))
}

fn build_doc_detail(
    store: &KnowledgeStore,
    rel_norm: &str,
    abs_path: &Path,
) -> Result<WikiDocDetailDto, String> {
    let abs_str = abs_path.to_string_lossy().into_owned();
    let backlinks = store.get_wiki_backlinks(rel_norm).map_err(err)?;

    if is_editable_text(abs_path) {
        let raw = fs::read_to_string(abs_path).map_err(err)?;
        let (frontmatter, body_slice) = rag::parse_frontmatter(&raw);
        let wikilinks = rag::extract_wikilinks(body_slice);
        let body = body_slice.to_string();
        Ok(WikiDocDetailDto {
            rel_path: rel_norm.to_string(),
            abs_path: abs_str,
            frontmatter,
            body,
            raw,
            is_editable: true,
            backlinks,
            wikilinks,
        })
    } else {
        let text = rag::read_document(abs_path)
            .unwrap_or_else(|| "(ไม่สามารถแยกข้อความจากไฟล์ PDF นี้ได้)".to_string());
        Ok(WikiDocDetailDto {
            rel_path: rel_norm.to_string(),
            abs_path: abs_str,
            frontmatter: DocFrontmatter::default(),
            body: text.clone(),
            raw: text,
            is_editable: false,
            backlinks,
            wikilinks: Vec::new(),
        })
    }
}

/// Read a knowledge document (`.md`, `.txt`, or `.pdf`) with parsed frontmatter, wikilinks, and backlinks.
#[tauri::command]
pub fn knowledge_read_doc(profile: String, rel_path: String) -> Result<WikiDocDetailDto, String> {
    let pk = profile_knowledge(&profile)?;
    let (rel_norm, abs_path) = resolve_safe_rel_path(&pk.dir, &rel_path)?;
    if !abs_path.is_file() || !is_supported(&abs_path) {
        return Err(format!("ไม่พบเอกสาร {rel_norm}"));
    }
    let store = KnowledgeStore::open(&pk.db).map_err(err)?;
    build_doc_detail(&store, &rel_norm, &abs_path)
}

/// Write or update a `.md` / `.txt` knowledge document, re-index it, and return refreshed detail.
#[tauri::command]
pub fn knowledge_write_doc(
    profile: String,
    rel_path: String,
    frontmatter: DocFrontmatter,
    body: String,
) -> Result<WikiDocDetailDto, String> {
    let pk = profile_knowledge(&profile)?;
    let (rel_norm, abs_path) = resolve_safe_rel_path(&pk.dir, &rel_path)?;
    if !is_editable_text(&abs_path) {
        return Err("แก้ไขได้เฉพาะไฟล์ .md หรือ .txt เท่านั้น".to_string());
    }
    if let Some(parent) = abs_path.parent() {
        fs::create_dir_all(parent).map_err(err)?;
    }
    let raw = rag::render_frontmatter(&frontmatter, &body);
    fs::write(&abs_path, &raw).map_err(err)?;

    let updated_at = fs::metadata(&abs_path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut store = KnowledgeStore::open(&pk.db).map_err(err)?;
    store
        .upsert_wiki_node_and_edges(&rel_norm, &raw, updated_at)
        .map_err(err)?;
    refresh_wiki_index(&pk.dir);
    store.index_directory(&pk.dir).map_err(err)?;

    build_doc_detail(&store, &rel_norm, &abs_path)
}

/// Re-index new/changed files, drop deleted ones, embed what is missing.
#[tauri::command]
pub async fn knowledge_sync(profile: String) -> Result<SyncReport, String> {
    let pk = profile_knowledge(&profile)?;
    fs::create_dir_all(&pk.dir).map_err(err)?;
    // pages may have been added outside the app: keep the index current before indexing
    refresh_wiki_index(&pk.dir);
    let handle = tokio::runtime::Handle::current();
    tauri::async_runtime::spawn_blocking(move || {
        handle.block_on(async move {
            let mut store = KnowledgeStore::open(&pk.db)?;
            store
                .sync_directory(
                    &pk.dir,
                    pk.ollama_host.as_deref(),
                    &rag::default_embed_model(),
                )
                .await
        })
    })
    .await
    .map_err(err)?
    .map_err(err)
}

fn resolve_target_dir(root: &Path, target_subdir: Option<&str>) -> Result<PathBuf, String> {
    let Some(sub) = target_subdir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(root.to_path_buf());
    };
    let (_, dest) = resolve_safe_rel_path(root, sub)?;
    Ok(dest)
}

/// Copy files or folders (md / txt / pdf) into the profile's knowledge folder (or optional relative `target_subdir`).
#[tauri::command]
pub fn knowledge_add_paths(
    profile: String,
    paths: Vec<String>,
    target_subdir: Option<String>,
) -> Result<ImportResultDto, String> {
    let pk = profile_knowledge(&profile)?;
    fs::create_dir_all(&pk.dir).map_err(err)?;
    let dest_root = resolve_target_dir(&pk.dir, target_subdir.as_deref())?;
    fs::create_dir_all(&dest_root).map_err(err)?;

    let mut result = ImportResultDto {
        added: Vec::new(),
        skipped: Vec::new(),
    };
    for raw in paths {
        let src = expand_home(raw.trim());
        if src.is_dir() {
            let folder = src
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "imported".to_string());
            import_dir(&src, &dest_root.join(folder), &pk.dir, &mut result);
        } else {
            import_file(&src, &dest_root, &pk.dir, &mut result);
        }
    }
    if !result.added.is_empty() {
        refresh_wiki_index(&pk.dir);
        if let Ok(mut store) = KnowledgeStore::open(&pk.db) {
            let _ = store.index_directory(&pk.dir);
        }
    }
    Ok(result)
}

/// `~/notes` → `/Users/me/notes`
fn expand_home(raw: &str) -> PathBuf {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match (raw.strip_prefix('~'), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(raw),
    }
}

fn is_supported(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| SUPPORTED.contains(&e.to_ascii_lowercase().as_str()))
}

fn import_dir(src: &Path, dest: &Path, root: &Path, result: &mut ImportResultDto) {
    let Ok(entries) = fs::read_dir(src) else {
        result
            .skipped
            .push(format!("{}: unreadable folder", src.display()));
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        if ft.is_symlink() || name.to_string_lossy().starts_with('.') {
            continue;
        }
        if ft.is_dir() {
            if matches!(name.to_str(), Some("node_modules" | "target")) {
                continue;
            }
            import_dir(&path, &dest.join(&name), root, result);
        } else if is_supported(&path) {
            import_file(&path, dest, root, result);
        }
    }
}

fn import_file(src: &Path, dest_dir: &Path, root: &Path, result: &mut ImportResultDto) {
    let label = src.display().to_string();
    if !src.is_file() {
        result.skipped.push(format!("{label}: not found"));
        return;
    }
    if !is_supported(src) {
        result
            .skipped
            .push(format!("{label}: only .md, .txt and .pdf are supported"));
        return;
    }
    if fs::metadata(src).map(|m| m.len()).unwrap_or(0) > MAX_IMPORT_BYTES {
        result.skipped.push(format!("{label}: larger than 50 MB"));
        return;
    }
    if let Err(e) = fs::create_dir_all(dest_dir) {
        result.skipped.push(format!("{label}: {e}"));
        return;
    }
    let target = unique_target(dest_dir, src);
    match fs::copy(src, &target) {
        Ok(_) => result.added.push(
            target
                .strip_prefix(root)
                .unwrap_or(&target)
                .to_string_lossy()
                .replace('\\', "/"),
        ),
        Err(e) => result.skipped.push(format!("{label}: {e}")),
    }
}

/// `notes.md` → `notes-2.md` if it already exists, so imports never overwrite.
fn unique_target(dest_dir: &Path, src: &Path) -> PathBuf {
    let name = src.file_name().map(PathBuf::from).unwrap_or_default();
    let candidate = dest_dir.join(&name);
    if !candidate.exists() {
        return candidate;
    }
    let stem = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let ext = src.extension().map(|e| e.to_string_lossy().into_owned());
    (2..)
        .map(|n| match &ext {
            Some(ext) => dest_dir.join(format!("{stem}-{n}.{ext}")),
            None => dest_dir.join(format!("{stem}-{n}")),
        })
        .find(|p| !p.exists())
        .unwrap_or(candidate)
}

/// Delete one document (path relative to the knowledge folder) and remove its index/wiki node.
#[tauri::command]
pub fn knowledge_delete(profile: String, path: String) -> Result<(), String> {
    let pk = profile_knowledge(&profile)?;
    let root = pk.dir.canonicalize().map_err(err)?;
    let target = root
        .join(path.trim())
        .canonicalize()
        .map_err(|_| format!("ไม่พบไฟล์ {path}"))?;
    if !target.starts_with(&root) || !target.is_file() || !is_supported(&target) {
        return Err("ลบได้เฉพาะเอกสารในโฟลเดอร์ knowledge ของ profile นี้".to_string());
    }
    let rel_path = target
        .strip_prefix(&root)
        .unwrap_or(&target)
        .to_string_lossy()
        .replace('\\', "/");
    let abs_path = target.to_string_lossy().into_owned();
    fs::remove_file(&target).map_err(err)?;
    if let Ok(store) = KnowledgeStore::open(&pk.db) {
        let _ = store.remove_document(&abs_path, &rel_path);
    }
    refresh_wiki_index(&pk.dir);
    Ok(())
}

/// Keeps the knowledge folder's generated `index.md` current. A failure only means a
/// stale index, so it is logged, not reported.
fn refresh_wiki_index(dir: &Path) {
    if let Err(e) = rag::wiki_index::refresh_index(dir) {
        tracing::warn!("updating the knowledge index failed: {e:#}");
    }
}

/// `ollama pull <embedding model>` so vector search works (about 1.2 GB for bge-m3).
#[tauri::command]
pub async fn knowledge_pull_embed_model() -> Result<String, String> {
    let model = rag::default_embed_model();
    let output = omegaz_core::platform::tokio_command("ollama")
        .arg("pull")
        .arg(&model)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|_| "เรียก `ollama` ไม่ได้ — ติดตั้ง Ollama ก่อน (https://ollama.com)".to_string())?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let last = stderr
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or_default();
        return Err(format!("ollama pull {model} ล้มเหลว: {last}"));
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let d = std::env::temp_dir().join(format!("omegaz-kimport-{tag}-{nanos}"));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn import_copies_supported_files_without_overwriting() {
        let src = temp("src");
        fs::write(src.join("a.md"), "# A").unwrap();
        fs::write(src.join("skip.exe"), "x").unwrap();
        fs::create_dir_all(src.join("sub/node_modules")).unwrap();
        fs::write(src.join("sub/b.txt"), "b").unwrap();
        fs::write(src.join("sub/node_modules/c.md"), "c").unwrap();
        let kb = temp("kb");

        let mut r = ImportResultDto {
            added: vec![],
            skipped: vec![],
        };
        import_file(&src.join("a.md"), &kb, &kb, &mut r);
        import_file(&src.join("a.md"), &kb, &kb, &mut r);
        import_file(&src.join("skip.exe"), &kb, &kb, &mut r);
        import_dir(&src.join("sub"), &kb.join("sub"), &kb, &mut r);

        assert_eq!(r.added, vec!["a.md", "a-2.md", "sub/b.txt"]);
        assert_eq!(r.skipped.len(), 1);
        assert!(!kb.join("sub/node_modules").exists());
        let _ = fs::remove_dir_all(&src);
        let _ = fs::remove_dir_all(&kb);
    }

    #[test]
    fn resolve_safe_rel_path_rejects_traversal_and_absolute() {
        let kb = temp("safe-rel");
        assert!(resolve_safe_rel_path(&kb, "../secret.md").is_err());
        assert!(resolve_safe_rel_path(&kb, "wiki/../../secret.md").is_err());
        assert!(resolve_safe_rel_path(&kb, "/etc/passwd").is_err());
        assert!(resolve_safe_rel_path(&kb, "   ").is_err());

        let (norm, abs) = resolve_safe_rel_path(&kb, "wiki\\rust-async.md").unwrap();
        assert_eq!(norm, "wiki/rust-async.md");
        assert_eq!(abs, kb.join("wiki/rust-async.md"));

        assert_eq!(resolve_target_dir(&kb, None).unwrap(), kb);
        assert_eq!(resolve_target_dir(&kb, Some("  ")).unwrap(), kb);
        assert_eq!(
            resolve_target_dir(&kb, Some("sources")).unwrap(),
            kb.join("sources")
        );
        assert!(resolve_target_dir(&kb, Some("../escape")).is_err());
        let _ = fs::remove_dir_all(&kb);
    }

    #[test]
    fn parse_picker_lines_trims_and_skips_empty() {
        let raw = b"/Users/me/a.md\r\n\n/Users/me/b.pdf\n  \n";
        assert_eq!(
            parse_picker_lines(raw),
            vec!["/Users/me/a.md", "/Users/me/b.pdf"]
        );
    }

    #[test]
    fn build_doc_detail_reads_frontmatter_wikilinks_and_backlinks() {
        let kb = temp("doc-detail");
        let db = kb.join("rag.db");
        let a_path = kb.join("wiki/alpha.md");
        let b_path = kb.join("wiki/beta.md");
        fs::create_dir_all(kb.join("wiki")).unwrap();

        let a_raw =
            "---\ntitle: Alpha\nprojects: [omegaz]\ntags: [rust]\n---\nSee [[Beta]] for details.\n";
        let b_raw = "---\ntitle: Beta\n---\n# Beta\nTarget page.\n";
        fs::write(&a_path, a_raw).unwrap();
        fs::write(&b_path, b_raw).unwrap();

        let mut store = KnowledgeStore::open(&db).unwrap();
        store.index_directory(&kb).unwrap();

        let b_detail = build_doc_detail(&store, "wiki/beta.md", &b_path).unwrap();
        assert!(b_detail.is_editable);
        assert_eq!(b_detail.frontmatter.title.as_deref(), Some("Beta"));
        assert_eq!(b_detail.backlinks.len(), 1);
        assert_eq!(b_detail.backlinks[0].src_path, "wiki/alpha.md");

        let a_detail = build_doc_detail(&store, "wiki/alpha.md", &a_path).unwrap();
        assert_eq!(a_detail.wikilinks, vec!["Beta"]);

        let _ = fs::remove_dir_all(&kb);
    }
}
