use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

pub mod install;
pub mod installed;
pub mod manifest;
pub mod market;
pub mod registry;
pub mod source;

pub use install::{
    BuildIo, PreparedInstall, UpdateChanges, finish_install, finish_install_with, prepare_install,
    set_tool_ask, set_tool_trust, uninstall_mod,
};
pub use source::ModSourceSpec;

pub use registry::{
    Discovery, ModEntry, ModLoadError, ModSource, discover_mods, link_mod, load_active_mod,
    load_available_mods, set_mod_enabled, unlink_mod,
};

/// ชื่อไฟล์ manifest แบบใหม่ (ค้นหาบน GitHub ได้ง่าย) — ใช้ก่อนเสมอถ้ามี
pub const MANIFEST_FILE: &str = "omegaz-mod.toml";
/// ชื่อไฟล์ manifest แบบเดิม (ยังรองรับแบบ fallback)
pub const LEGACY_MANIFEST_FILE: &str = "mod.toml";

/// คืนพาธ manifest ของโฟลเดอร์ mod (omegaz-mod.toml ก่อน แล้วค่อย mod.toml)
pub fn manifest_path(mod_dir: &Path) -> Option<PathBuf> {
    [MANIFEST_FILE, LEGACY_MANIFEST_FILE]
        .iter()
        .map(|f| mod_dir.join(f))
        .find(|p| p.is_file())
}

fn default_true() -> bool {
    true
}

/// เครื่องมือแบบ declarative ที่ประกาศใน [[tools]] ของ manifest (Mod Level 2)
///
/// รองรับทั้งรูปแบบเดิม `command = "git"` + `args = [...]`
/// และรูปแบบ argv แบบ herdr `command = ["git", "status"]` (ใช้ `id` แทน `name` ได้)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(try_from = "manifest::RawToolSpec")]
pub struct ModToolSpec {
    pub name: String,
    pub description: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "default_true")]
    pub require_approval: bool,
}

/// ขั้นตอน build 1 คำสั่งใน [[build]] — argv array ไม่ผ่าน shell
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildStep {
    pub command: Vec<String>,
    /// รันเฉพาะบนแพลตฟอร์มเหล่านี้ (ว่าง = ทุกแพลตฟอร์ม)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
}

impl BuildStep {
    pub fn applies_to_current_os(&self) -> bool {
        self.platforms.is_empty() || self.platforms.iter().any(|p| p == std::env::consts::OS)
    }
}

/// แผง UI แบบ Dynamic ของ Mod (Mod Level 3) ที่โหลดจาก ui/index.html
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModUiPanel {
    pub title: String,
    pub html: String,
}

/// ข้อมูล metadata ในไฟล์ mod.toml
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModManifest {
    /// รหัสเฉพาะของ mod เช่น `kpv.sql-helper` (ถ้าไม่ระบุจะใช้ `name`)
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,

    /// เวอร์ชัน omegaZ ขั้นต่ำที่ mod ต้องการ
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_omegaz_version: Option<String>,

    /// แพลตฟอร์มที่รองรับ: "macos", "linux", "windows" (ว่าง = ไม่ระบุ)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,

    /// คำสั่ง build ที่รันครั้งเดียวตอน `omegaz mod install` (ไม่รันตอน link)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub build: Vec<BuildStep>,

    /// ประเภทสายงาน เช่น coding, data, learning
    #[serde(default)]
    pub category: String,

    /// tags เอาไว้ค้นหาหรือ trigger อัตโนมัติในอนาคต
    #[serde(default)]
    pub tags: Vec<String>,

    /// เครื่องมือแบบ declarative ของ Mod (Mod Level 2)
    #[serde(default)]
    pub tools: Vec<ModToolSpec>,

    /// ชื่อหัวข้อของแผง UI (Mod Level 3) หากมีไฟล์ ui/index.html
    #[serde(default)]
    pub ui_title: Option<String>,
}

/// เอกสารความรู้ 1 ไฟล์จาก knowledge/*.md
#[derive(Debug, Clone)]
pub struct KnowledgeDoc {
    pub filename: String,
    pub path: PathBuf,
    pub content: String,
}

/// Mod ที่โหลดจากดิสก์พร้อมใช้งาน (1 โฟลเดอร์ = 1 Mod)
#[derive(Debug, Clone)]
pub struct LoadedMod {
    pub manifest: ModManifest,
    pub system_prompt: String,
    pub knowledge: Vec<KnowledgeDoc>,
    pub root_dir: PathBuf,
    pub ui_panel: Option<ModUiPanel>,
}

impl LoadedMod {
    /// ประกอบ Layer-1 (CAG) Context Prefix จาก system.md + knowledge/*.md
    pub fn build_cag_prompt(&self) -> String {
        let mut out = self.system_prompt.clone();

        if !self.knowledge.is_empty() {
            out.push_str("\n\n---\n# Knowledge Base\n");
            for doc in &self.knowledge {
                out.push_str(&format!("\n## {}\n{}\n", doc.filename, doc.content.trim()));
            }
        }

        out
    }
}

/// โหลด Mod 1 ตัวจากโฟลเดอร์ (ต้องมี omegaz-mod.toml หรือ mod.toml และ system.md)
pub fn load_single_mod(mod_dir: &Path) -> Result<LoadedMod> {
    let manifest_path = manifest_path(mod_dir).with_context(|| {
        format!(
            "ไม่พบ {MANIFEST_FILE} หรือ {LEGACY_MANIFEST_FILE} ใน {}",
            mod_dir.display()
        )
    })?;
    let manifest_raw = fs::read_to_string(&manifest_path)
        .with_context(|| format!("อ่านไฟล์ {} ไม่ได้", manifest_path.display()))?;
    let mut manifest: ModManifest = toml::from_str(&manifest_raw)
        .with_context(|| format!("รูปแบบ manifest ใน {} ไม่ถูกต้อง", manifest_path.display()))?;
    manifest::normalize(&mut manifest, mod_dir);
    manifest::validate(&manifest)
        .with_context(|| format!("manifest ใน {} ไม่ผ่านการตรวจสอบ", manifest_path.display()))?;

    let system_path = mod_dir.join("system.md");
    let system_prompt = fs::read_to_string(&system_path)
        .with_context(|| format!("อ่านไฟล์ {} ไม่ได้", system_path.display()))?;

    let mut knowledge = Vec::new();
    let knowledge_dir = mod_dir.join("knowledge");
    if knowledge_dir.is_dir() {
        for entry in fs::read_dir(&knowledge_dir)
            .with_context(|| format!("อ่านโฟลเดอร์ {} ไม่ได้", knowledge_dir.display()))?
        {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("md") {
                let filename = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("unknown.md")
                    .to_string();
                let content = fs::read_to_string(&path)
                    .with_context(|| format!("อ่านไฟล์ {} ไม่ได้", path.display()))?;
                knowledge.push(KnowledgeDoc {
                    filename,
                    path,
                    content,
                });
            }
        }
        // เรียงชื่อไฟล์ให้คงที่ (สำคัญมากสำหรับ Prompt Caching / CAG!)
        knowledge.sort_by(|a, b| a.filename.cmp(&b.filename));
    }

    let ui_panel_path = mod_dir.join("ui/index.html");
    let ui_panel = if ui_panel_path.is_file() {
        let html = fs::read_to_string(&ui_panel_path)
            .with_context(|| format!("อ่านไฟล์ {} ไม่ได้", ui_panel_path.display()))?;
        let title = manifest
            .ui_title
            .clone()
            .unwrap_or_else(|| format!("{} Panel", manifest.name));
        Some(ModUiPanel { title, html })
    } else {
        None
    };

    Ok(LoadedMod {
        manifest,
        system_prompt,
        knowledge,
        root_dir: mod_dir.to_path_buf(),
        ui_panel,
    })
}

/// สแกนโฟลเดอร์ mods/ แล้วโหลดทุกตัวที่มี manifest (ไม่สนสถานะ enable/link)
///
/// โค้ดที่จะ "ใช้งาน" mod ควรเรียก [`load_available_mods`] แทน
/// เพื่อเคารพ installed.toml (disabled, profile) และรวม mod ที่ link ไว้
pub fn load_all_mods(mods_dir: &Path) -> Result<Vec<LoadedMod>> {
    if !mods_dir.exists() {
        return Ok(Vec::new());
    }

    let mut loaded = Vec::new();
    for entry in
        fs::read_dir(mods_dir).with_context(|| format!("อ่านโฟลเดอร์ {} ไม่ได้", mods_dir.display()))?
    {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() && manifest_path(&path).is_some() {
            loaded.push(load_single_mod(&path)?);
        }
    }

    loaded.sort_by(|a, b| a.manifest.name.cmp(&b.manifest.name));
    Ok(loaded)
}

/// ค้นหา Mod จาก slice &[LoadedMod] ด้วย `id` หรือ `name` (คืน reference ไม่ clone!)
pub fn find_mod<'a>(mods: &'a [LoadedMod], name: &str) -> Option<&'a LoadedMod> {
    mods.iter()
        .find(|m| m.manifest.id == name)
        .or_else(|| mods.iter().find(|m| m.manifest.name == name))
}

/// สร้าง Starter Mods ตัวอย่างใน ~/.omegaz/mods/ (ไม่เขียนทับถ้ามีอยู่แล้ว)
pub fn init_starter_mods(home: &Path) -> Result<usize> {
    let mods_dir = home.join("mods");
    fs::create_dir_all(&mods_dir)?;

    let mut created = 0;

    // 1) Starter Mod: tutor (สาย Learning / Feynman)
    let tutor_dir = mods_dir.join("tutor");
    if !tutor_dir.exists() {
        fs::create_dir_all(tutor_dir.join("knowledge"))?;
        fs::create_dir_all(tutor_dir.join("ui"))?;
        fs::write(
            tutor_dir.join("mod.toml"),
            r#"name = "tutor"
version = "0.1.0"
description = "โหมดช่วยเรียนแบบ Feynman — อธิบายทีละขั้นพร้อมแบบทดสอบสั้นๆ"
category = "learning"
tags = ["study", "feynman", "learn"]
ui_title = "Feynman Study Deck"
"#,
        )?;
        fs::write(
            tutor_dir.join("system.md"),
            "# Ωz Tutor Mod\n\nคุณคือติวเตอร์ที่สอนแบบ Feynman Technique:\n- อธิบายด้วยภาษาง่ายๆ ทีละขั้น\n- ยกตัวอย่างจากโค้ดหรือสถานการณ์จริง\n- ชวนผู้เรียนทบทวนด้วยคำถามสั้นๆ เสมอ\n",
        )?;
        fs::write(
            tutor_dir.join("knowledge/feynman_rules.md"),
            "- ห้ามโยนข้อมูลท่วมทีเดียว\n- เมื่อผู้เรียนตอบผิด ให้ชี้จุดที่ใกล้เคียงก่อนแล้วค่อยแก้ความเข้าใจ\n",
        )?;
        fs::write(tutor_dir.join("ui/index.html"), TUTOR_UI_PANEL_HTML)?;
        created += 1;
    }

    // 2) Starter Mod: coder (สาย Coding)
    let coder_dir = mods_dir.join("coder");
    if !coder_dir.exists() {
        fs::create_dir_all(coder_dir.join("knowledge"))?;
        fs::write(
            coder_dir.join("mod.toml"),
            r#"name = "coder"
version = "0.1.0"
description = "ผู้ช่วยเขียนโค้ด — เน้น diff เล็กๆ อ่านง่าย และรัน test ยืนยัน"
category = "coding"
tags = ["code", "rust", "refactor"]

[[tools]]
name = "git_status"
description = "ดูสถานะไฟล์ที่ถูกแก้ไขใน git repository ปัจจุบัน (read-only)"
command = "git"
args = ["status", "--short"]
require_approval = false
"#,
        )?;
        fs::write(
            coder_dir.join("system.md"),
            "# Ωz Coder Mod\n\nคุณคือ Senior Engineer ที่ช่วยออกแบบและเขียนโค้ด:\n- แก้ไขเท่าที่จำเป็น (minimal diff)\n- อธิบายเหตุผลเบื้องหลังการออกแบบ\n- ตรวจสอบด้วยการ build และ test เสมอ\n",
        )?;
        created += 1;
    }

    Ok(created)
}

const TUTOR_UI_PANEL_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1" />
  <title>Feynman Study Deck</title>
  <style>
    :root {
      color-scheme: dark;
      --bg: #111317;
      --surface: #191d24;
      --border: #2a303b;
      --text: #e6eaf0;
      --muted: #9aa4b2;
      --accent: #7aa2f7;
      --ok: #73daca;
    }
    * { box-sizing: border-box; }
    body {
      margin: 0;
      padding: 16px;
      font-family: -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, sans-serif;
      background: var(--bg);
      color: var(--text);
      line-height: 1.5;
    }
    .header {
      display: flex;
      justify-content: space-between;
      align-items: center;
      margin-bottom: 14px;
    }
    .header h2 {
      margin: 0;
      font-size: 15px;
      font-weight: 600;
    }
    .badge {
      font-size: 11px;
      color: var(--muted);
      border: 1px solid var(--border);
      border-radius: 999px;
      padding: 2px 8px;
    }
    .card {
      background: var(--surface);
      border: 1px solid var(--border);
      border-radius: 10px;
      padding: 14px;
      margin-bottom: 12px;
    }
    .flashcard {
      cursor: pointer;
      min-height: 112px;
      display: flex;
      flex-direction: column;
      justify-content: space-between;
    }
    .label {
      font-size: 11px;
      text-transform: uppercase;
      letter-spacing: 0.06em;
      color: var(--accent);
      margin-bottom: 6px;
    }
    .card-text {
      font-size: 14px;
      margin: 0 0 10px;
    }
    .controls {
      display: flex;
      gap: 8px;
      align-items: center;
      justify-content: space-between;
    }
    button {
      background: #232833;
      color: var(--text);
      border: 1px solid var(--border);
      border-radius: 6px;
      padding: 6px 10px;
      font-size: 12px;
      cursor: pointer;
    }
    button:hover { border-color: var(--accent); }
    .checklist {
      list-style: none;
      margin: 0;
      padding: 0;
      display: grid;
      gap: 8px;
    }
    .checklist label {
      display: flex;
      align-items: center;
      gap: 8px;
      font-size: 13px;
      cursor: pointer;
    }
    .checklist input:checked + span {
      text-decoration: line-through;
      color: var(--muted);
    }
    .progress {
      font-size: 12px;
      color: var(--ok);
      margin-top: 8px;
    }
  </style>
</head>
<body>
  <div class="header">
    <h2>Feynman Study Deck</h2>
    <span class="badge">Dynamic Mod UI</span>
  </div>

  <div class="card flashcard" id="flashcard" title="Click to flip">
    <div>
      <div class="label" id="card-side">Prompt</div>
      <p class="card-text" id="card-text"></p>
    </div>
    <div class="controls">
      <button type="button" id="prev-btn">Prev</button>
      <span class="badge" id="card-counter">1 / 3</span>
      <button type="button" id="flip-btn">Flip</button>
      <button type="button" id="next-btn">Next</button>
    </div>
  </div>

  <div class="card">
    <div class="label">Feynman 4-Step Checklist</div>
    <ul class="checklist" id="checklist">
      <li><label><input type="checkbox" /> <span>1. Pick one concept and state it clearly</span></label></li>
      <li><label><input type="checkbox" /> <span>2. Explain it in plain words without jargon</span></label></li>
      <li><label><input type="checkbox" /> <span>3. Spot gaps and test with a concrete example</span></label></li>
      <li><label><input type="checkbox" /> <span>4. Simplify and summarize in 3 sentences</span></label></li>
    </ul>
    <div class="progress" id="progress">0 / 4 steps completed</div>
  </div>

  <script>
    const cards = [
      {
        q: "What is the core goal of the Feynman Technique?",
        a: "Reveal gaps in understanding by explaining a concept simply, as if teaching a beginner."
      },
      {
        q: "What should you do when you get stuck explaining a step?",
        a: "Go back to the source material, close that specific gap, and re-explain without jargon."
      },
      {
        q: "How do you lock in what you learned?",
        a: "Create a concrete example or analogy and answer a short self-check question."
      }
    ];
    let idx = 0;
    let flipped = false;

    const sideEl = document.getElementById("card-side");
    const textEl = document.getElementById("card-text");
    const counterEl = document.getElementById("card-counter");

    function renderCard() {
      const c = cards[idx];
      sideEl.textContent = flipped ? "Answer" : "Prompt";
      textEl.textContent = flipped ? c.a : c.q;
      counterEl.textContent = (idx + 1) + " / " + cards.length;
    }

    document.getElementById("flip-btn").addEventListener("click", (e) => {
      e.stopPropagation();
      flipped = !flipped;
      renderCard();
    });
    document.getElementById("flashcard").addEventListener("click", () => {
      flipped = !flipped;
      renderCard();
    });
    document.getElementById("prev-btn").addEventListener("click", (e) => {
      e.stopPropagation();
      idx = (idx - 1 + cards.length) % cards.length;
      flipped = false;
      renderCard();
    });
    document.getElementById("next-btn").addEventListener("click", (e) => {
      e.stopPropagation();
      idx = (idx + 1) % cards.length;
      flipped = false;
      renderCard();
    });

    const boxes = Array.from(document.querySelectorAll('#checklist input[type="checkbox"]'));
    const progressEl = document.getElementById("progress");
    function renderProgress() {
      const done = boxes.filter((b) => b.checked).length;
      progressEl.textContent = done + " / " + boxes.length + " steps completed";
    }
    boxes.forEach((b) => b.addEventListener("change", renderProgress));

    renderCard();
    renderProgress();
  </script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_without_tools_deserializes_empty() {
        let raw = r#"
name = "tutor"
version = "0.1.0"
description = "Tutor mod"
"#;
        let manifest: ModManifest = toml::from_str(raw).expect("should parse without tools");
        assert!(manifest.tools.is_empty());
    }

    #[test]
    fn manifest_with_tools_defaults_require_approval_true() {
        let raw = r#"
name = "coder"
version = "0.1.0"
description = "Coder mod"

[[tools]]
name = "git_status"
description = "Check git status"
command = "git"
args = ["status", "--short"]
require_approval = false

[[tools]]
name = "cargo_test"
description = "Run cargo test"
command = "cargo"
args = ["test"]
"#;
        let manifest: ModManifest = toml::from_str(raw).expect("should parse with tools");
        assert_eq!(manifest.tools.len(), 2);
        assert_eq!(manifest.tools[0].name, "git_status");
        assert!(!manifest.tools[0].require_approval);
        assert_eq!(manifest.tools[1].name, "cargo_test");
        assert!(manifest.tools[1].require_approval);
    }

    #[test]
    fn load_single_mod_loads_ui_panel_when_present() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let mod_dir =
            std::env::temp_dir().join(format!("omegaz-mod-ui-{}-{}", std::process::id(), nanos));
        fs::create_dir_all(mod_dir.join("ui")).unwrap();
        fs::write(
            mod_dir.join("mod.toml"),
            r#"name = "flash"
version = "0.1.0"
description = "Flashcard mod"
ui_title = "Flash Deck"
"#,
        )
        .unwrap();
        fs::write(mod_dir.join("system.md"), "# Flash\n").unwrap();
        fs::write(mod_dir.join("ui/index.html"), "<h1>Hello Mod UI</h1>").unwrap();

        let loaded = load_single_mod(&mod_dir).expect("should load mod with ui panel");
        let panel = loaded.ui_panel.expect("ui_panel should be Some");
        assert_eq!(panel.title, "Flash Deck");
        assert_eq!(panel.html, "<h1>Hello Mod UI</h1>");

        // Also check fallback title when ui_title is omitted
        fs::write(
            mod_dir.join("mod.toml"),
            r#"name = "flash"
version = "0.1.0"
description = "Flashcard mod"
"#,
        )
        .unwrap();
        let loaded_default = load_single_mod(&mod_dir).expect("should load mod with default title");
        assert_eq!(
            loaded_default.ui_panel.as_ref().unwrap().title,
            "flash Panel"
        );

        let _ = fs::remove_dir_all(&mod_dir);
    }
}
