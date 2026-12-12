//! `omegaz mod <action>` — จัดการ mod ในเครื่อง (list / link / unlink / enable / disable)

use std::io::{IsTerminal, Write};
use std::path::Path;

use anyhow::{Result, bail};
use omegaz_core::config;
use omegaz_core::mods::installed::InstalledMods;
use omegaz_core::mods::market::{self, MarketClient, SearchSort};
use omegaz_core::mods::{self, ModEntry, ModSource, ModSourceSpec, PreparedInstall};
use owo_colors::OwoColorize;
use serde_json::json;

use crate::cli::ModAction;

pub async fn run(home: &Path, action: ModAction) -> Result<()> {
    match action {
        ModAction::Search {
            query,
            sort,
            limit,
            refresh,
            json,
        } => {
            search(
                home,
                query.as_deref().unwrap_or(""),
                &sort,
                limit,
                refresh,
                json,
            )
            .await
        }
        ModAction::List { json } => list(home, json),
        ModAction::Link { path, only } => {
            check_profiles(home, &only)?;
            let entry = mods::link_mod(home, &path, only)?;
            println!(
                "{} linked {} → {}",
                "✓".green().bold(),
                entry.id().cyan().bold(),
                entry.loaded.root_dir.display()
            );
            print_warnings(&entry);
            Ok(())
        }
        ModAction::Unlink { id } => {
            let id = mods::unlink_mod(home, &id)?;
            println!(
                "{} unlinked {} (ไฟล์ต้นทางยังอยู่ครบ)",
                "✓".green().bold(),
                id.cyan()
            );
            Ok(())
        }
        ModAction::Enable {
            id,
            only,
            all_profiles,
        } => {
            check_profiles(home, &only)?;
            let profiles = if all_profiles {
                Some(Vec::new())
            } else if only.is_empty() {
                None
            } else {
                Some(only)
            };
            let entry = mods::set_mod_enabled(home, &id, true, profiles)?;
            println!(
                "{} enabled {} [{}]",
                "✓".green().bold(),
                entry.id().cyan().bold(),
                profiles_label(&entry)
            );
            Ok(())
        }
        ModAction::Disable { id } => {
            let entry = mods::set_mod_enabled(home, &id, false, None)?;
            println!(
                "{} disabled {}",
                "✓".green().bold(),
                entry.id().cyan().bold()
            );
            Ok(())
        }
        ModAction::Install {
            source,
            git_ref,
            only,
            yes,
        } => install(home, &source, git_ref.as_deref(), only, yes),
        ModAction::Uninstall { id } => {
            let id = mods::uninstall_mod(home, &id)?;
            println!("{} uninstalled {}", "✓".green().bold(), id.cyan().bold());
            Ok(())
        }
        ModAction::Trust { id, tool } => {
            let id = mods::set_tool_trust(home, &id, &tool, true)?;
            println!(
                "{} {}.{} จะรันได้โดยไม่ต้องถามอีก (เพิกถอนด้วย `omegaz mod untrust {id} {tool}`)",
                "✓".green().bold(),
                id.cyan(),
                tool.cyan().bold()
            );
            Ok(())
        }
        ModAction::Untrust { id, tool } => {
            let id = mods::set_tool_trust(home, &id, &tool, false)?;
            println!(
                "{} {}.{} กลับไปต้องขออนุมัติทุกครั้ง",
                "✓".green().bold(),
                id.cyan(),
                tool.cyan().bold()
            );
            Ok(())
        }
    }
}

async fn search(
    home: &Path,
    query: &str,
    sort: &str,
    limit: usize,
    refresh: bool,
    as_json: bool,
) -> Result<()> {
    let sort = match sort {
        "stars" => SearchSort::Stars,
        "updated" => SearchSort::Updated,
        "relevance" => SearchSort::Relevance,
        other => bail!("--sort ต้องเป็น stars, updated หรือ relevance (ได้รับ '{other}')"),
    };
    let client = MarketClient::from_env(home)?;
    let cards = client.search(query, sort, refresh).await?;

    let mut results = Vec::new();
    for card in cards.into_iter().take(limit) {
        let mods = match client.repo_mods(&card, refresh).await {
            Ok(mut mods) => {
                market::annotate_installed(home, &mut mods)?;
                Ok(mods)
            }
            Err(err) => Err(format!("{err:#}")),
        };
        results.push((card, mods));
    }

    if as_json {
        let out: Vec<_> = results
            .iter()
            .map(|(card, mods)| match mods {
                Ok(m) => json!({ "repo": card, "mods": m }),
                Err(e) => json!({ "repo": card, "mods": [], "error": e }),
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&out)?);
        return Ok(());
    }

    if results.is_empty() {
        println!(
            "Ωz ไม่พบ mod{} — repo ต้องติด topic `{}` และมี {}",
            if query.is_empty() {
                String::new()
            } else {
                format!(" สำหรับ '{query}'")
            },
            market::TOPIC,
            mods::MANIFEST_FILE
        );
        return Ok(());
    }

    for (card, mods) in &results {
        println!(
            "\n{}  ★ {}  {}  {}",
            card.full_name().bold(),
            card.stars,
            card.language.as_deref().unwrap_or("—").dimmed(),
            card.pushed_at
                .as_deref()
                .map(|p| format!("pushed {}", &p[..p.len().min(10)]))
                .unwrap_or_default()
                .dimmed()
        );
        if let Some(desc) = &card.description {
            println!("  {desc}");
        }
        match mods {
            Ok(list) if list.is_empty() => {
                println!(
                    "  {}",
                    format!("(ไม่มี {} ที่ใช้ได้)", mods::MANIFEST_FILE).dimmed()
                )
            }
            Ok(list) => {
                for m in list {
                    let status = if m.installed {
                        "✓ installed".green().to_string()
                    } else {
                        format!("omegaz mod install {}", m.source)
                            .dimmed()
                            .to_string()
                    };
                    println!(
                        "  ├ {:<18} v{:<7} [{}]  {}",
                        m.name.cyan(),
                        m.version,
                        m.levels().join(" "),
                        status
                    );
                }
            }
            Err(e) => println!("  {} {}", "✗".red(), e.red()),
        }
    }
    println!("\n{} ไม่ได้ผ่านการตรวจสอบ — อ่านโค้ดก่อนติดตั้งเสมอ", "⚠".yellow());
    Ok(())
}

fn install(
    home: &Path,
    source: &str,
    git_ref: Option<&str>,
    only: Vec<String>,
    yes: bool,
) -> Result<()> {
    check_profiles(home, &only)?;
    let spec = ModSourceSpec::parse(source, git_ref)?;
    println!("Ωz กำลังดึง {} …", spec.to_string().cyan());
    let prepared = mods::prepare_install(home, spec)?;

    if prepared.up_to_date {
        println!(
            "{} {} ติดตั้งอยู่แล้วที่ commit {} — ไม่มีอะไรเปลี่ยน",
            "✓".green().bold(),
            prepared.id().cyan().bold(),
            prepared.short_commit()
        );
        return Ok(());
    }

    // ค่าเริ่มต้น: ไม่เปิดให้ profile ที่ privacy = strict จนกว่าจะระบุ --only เอง
    let (profiles, blocked) = default_profiles(home, &prepared, only);
    print_preview(&prepared, profiles.as_deref(), &blocked);

    if !yes {
        if !std::io::stdin().is_terminal() {
            bail!("ต้องยืนยันการติดตั้ง — รันใน terminal หรือใส่ --yes");
        }
        print!("\nติดตั้ง {}? [y/N] ", prepared.id());
        std::io::stdout().flush()?;
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("ยกเลิก — ไม่มีอะไรถูกติดตั้ง");
            return Ok(());
        }
    }

    let has_build = !prepared.build_steps().is_empty();
    if has_build {
        println!("\n{} รัน build …", "🔨".yellow());
    }
    let entry = mods::finish_install(prepared, profiles)?;
    println!(
        "{} installed {} v{} [{}]",
        "✓".green().bold(),
        entry.id().cyan().bold(),
        entry.loaded.manifest.version,
        profiles_label(&entry)
    );
    if !entry.loaded.manifest.tools.is_empty() {
        println!(
            "  tool ของ mod นี้จะขออนุมัติทุกครั้ง — อนุญาตถาวรด้วย `omegaz mod trust {} <tool>`",
            entry.id()
        );
    }
    print_warnings(&entry);
    Ok(())
}

/// คืน (profiles ที่จะบันทึก, profile strict ที่ถูกกันไว้)
///
/// - ระบุ `--only` → ใช้ตามนั้น
/// - อัปเดต mod เดิม → `None` (คงค่าเดิม)
/// - ติดตั้งใหม่และมี profile strict → เปิดเฉพาะ profile ที่ไม่ strict
fn default_profiles(
    home: &Path,
    prepared: &PreparedInstall,
    only: Vec<String>,
) -> (Option<Vec<String>>, Vec<String>) {
    if !only.is_empty() {
        return (Some(only), Vec::new());
    }
    if prepared.previous.is_some() {
        return (None, Vec::new());
    }
    let Ok(cfg) = config::load_config(home) else {
        return (None, Vec::new());
    };
    let (open, strict) = mods::install::split_profiles_by_privacy(&cfg);
    if strict.is_empty() {
        return (None, Vec::new());
    }
    (Some(open), strict)
}

fn print_preview(p: &PreparedInstall, profiles: Option<&[String]>, blocked: &[String]) {
    let man = &p.loaded.manifest;
    let action = match &p.previous {
        Some(prev) => format!(
            "update {} → {}",
            prev.commit
                .as_deref()
                .map(|c| &c[..c.len().min(7)])
                .unwrap_or("?"),
            p.short_commit()
        ),
        None => "new install".to_string(),
    };
    println!();
    println!(
        "┌ {} {} v{}  ({action})",
        "Install".bold(),
        man.id.cyan().bold(),
        man.version
    );
    println!("│ {}", man.description);
    println!(
        "│ Source   {} @ {}{}",
        p.spec.clone_url(),
        p.short_commit(),
        p.spec
            .git_ref
            .as_deref()
            .map(|r| format!("  (ref: {r})"))
            .unwrap_or_default()
    );
    println!(
        "│ {} ไม่ได้ผ่านการตรวจสอบ — อ่านโค้ดก่อน: {}/tree/{}{}",
        "⚠".yellow(),
        p.spec.clone_url(),
        p.commit,
        p.spec
            .subdir
            .as_deref()
            .map(|s| format!("/{s}"))
            .unwrap_or_default()
    );
    println!("│");

    let steps = p.build_steps();
    if steps.is_empty() {
        println!("│ 🔨 Build      none");
    } else {
        println!(
            "│ 🔨 Build      {} (รันทันทีหลังยืนยัน ด้วยสิทธิ์ของคุณ)",
            "!".red().bold()
        );
        for step in steps {
            println!("│    {}", step.command.join(" ").yellow());
        }
    }

    println!(
        "│ 🧠 Knowledge  system.md + {} file(s) · {:.1} KB",
        p.loaded.knowledge.len(),
        p.knowledge_bytes as f64 / 1024.0
    );

    if man.tools.is_empty() {
        println!("│ 🛠  Tools      none");
    } else {
        println!("│ 🛠  Tools      (LLM เรียกได้ — ต้องอนุมัติทุกครั้ง)");
        for tool in &man.tools {
            println!(
                "│    {:<14} → {}",
                tool.name.cyan(),
                p.display_command(tool)
            );
        }
    }

    match &p.loaded.ui_panel {
        Some(panel) => println!("│ 🖼  Panel      {} (sandboxed iframe)", panel.title),
        None => println!("│ 🖼  Panel      none"),
    }

    println!("│");
    match profiles {
        Some([]) => println!("│ Profiles   {}", "(none)".red()),
        Some(list) => println!("│ Profiles   {}", list.join(", ").green()),
        None if p.previous.is_some() => println!("│ Profiles   (คงค่าเดิม)"),
        None => println!("│ Profiles   all"),
    }
    if !blocked.is_empty() {
        println!(
            "│            🔒 {} (privacy strict) — เปิดด้วย --only หรือ `omegaz mod enable {} --only …`",
            blocked.join(", "),
            man.id
        );
    }
    for w in manifest_warnings(p) {
        println!("│ {} {}", "⚠".yellow(), w.yellow());
    }
    println!("└");
}

fn manifest_warnings(p: &PreparedInstall) -> Vec<String> {
    mods::manifest::warnings(&p.loaded.manifest)
}

fn list(home: &Path, as_json: bool) -> Result<()> {
    let discovery = mods::discover_mods(home)?;
    let state = InstalledMods::load(home)?;

    if as_json {
        let mods: Vec<_> = discovery
            .mods
            .iter()
            .map(|m| {
                let man = &m.loaded.manifest;
                let installed = state.mods.get(&man.id);
                json!({
                    "id": man.id,
                    "name": man.name,
                    "version": man.version,
                    "description": man.description,
                    "source": m.source,
                    "path": m.loaded.root_dir,
                    "enabled": m.enabled,
                    "profiles": m.profiles,
                    "tools": man.tools.len(),
                    "knowledge": m.loaded.knowledge.len(),
                    "ui_panel": m.loaded.ui_panel.is_some(),
                    "warnings": m.warnings,
                    "repo": installed.and_then(|e| e.repo.clone()),
                    "subdir": installed.and_then(|e| e.subdir.clone()),
                    "ref": installed.and_then(|e| e.git_ref.clone()),
                    "commit": installed.and_then(|e| e.commit.clone()),
                    "granted_tools": installed.map(|e| e.granted_tools.clone()).unwrap_or_default(),
                })
            })
            .collect();
        let errors: Vec<_> = discovery
            .errors
            .iter()
            .map(|e| json!({ "path": e.path, "message": e.message }))
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "mods": mods, "errors": errors }))?
        );
        return Ok(());
    }

    if discovery.mods.is_empty() && discovery.errors.is_empty() {
        println!("Ωz ยังไม่มี mods — ลอง `omegaz init` หรือ `omegaz mod link <path>`");
        return Ok(());
    }

    println!("Ωz Mods ({}):", discovery.mods.len());
    for m in &discovery.mods {
        let man = &m.loaded.manifest;
        let status = if m.enabled {
            "●".green().to_string()
        } else {
            "○".dimmed().to_string()
        };
        println!(
            "  {status} {:<20} v{:<7} {:<6} [{}]  {} — {}",
            man.id,
            man.version,
            m.source.to_string(),
            profiles_label(m),
            levels(m).dimmed(),
            man.description
        );
        match m.source {
            ModSource::Link => println!("      ↳ {}", m.loaded.root_dir.display().dimmed()),
            ModSource::Github => {
                if let Some(e) = state.mods.get(&man.id) {
                    let loc = match &e.subdir {
                        Some(s) => format!("{}/{s}", e.repo.as_deref().unwrap_or("?")),
                        None => e.repo.clone().unwrap_or_default(),
                    };
                    let commit = e
                        .commit
                        .as_deref()
                        .map(|c| &c[..c.len().min(7)])
                        .unwrap_or("?");
                    let pinned = e
                        .git_ref
                        .as_deref()
                        .map(|r| format!(" (ref {r})"))
                        .unwrap_or_default();
                    println!("      ↳ {}", format!("{loc} @ {commit}{pinned}").dimmed());
                    if !e.granted_tools.is_empty() {
                        println!("      ↳ trusted: {}", e.granted_tools.join(", ").dimmed());
                    }
                }
            }
            ModSource::Local => {}
        }
        print_warnings(m);
    }
    for e in &discovery.errors {
        println!(
            "  {} {} — {}",
            "✗".red().bold(),
            e.path.display(),
            e.message.red()
        );
    }
    Ok(())
}

/// สรุประดับของ mod: L1 (prompt/knowledge) L2 (tools) L3 (UI panel)
fn levels(m: &ModEntry) -> String {
    let mut out = vec!["L1"];
    if !m.loaded.manifest.tools.is_empty() {
        out.push("L2");
    }
    if m.loaded.ui_panel.is_some() {
        out.push("L3");
    }
    out.join(" ")
}

fn profiles_label(m: &ModEntry) -> String {
    if m.profiles.is_empty() {
        "all profiles".to_string()
    } else {
        m.profiles.join(",")
    }
}

fn print_warnings(m: &ModEntry) {
    for w in &m.warnings {
        println!("      {} {}", "⚠".yellow(), w.yellow());
    }
}

/// ตรวจว่า profile ที่ระบุมีอยู่จริงใน config.toml (ถ้ายังไม่มี config ก็ข้ามไป)
fn check_profiles(home: &Path, profiles: &[String]) -> Result<()> {
    if profiles.is_empty() {
        return Ok(());
    }
    let Ok(cfg) = config::load_config(home) else {
        return Ok(());
    };
    let unknown: Vec<_> = profiles
        .iter()
        .filter(|p| cfg.get_profile(p).is_none())
        .map(String::as_str)
        .collect();
    if !unknown.is_empty() {
        let known: Vec<_> = cfg.profiles.keys().map(String::as_str).collect();
        bail!(
            "ไม่รู้จัก profile: {} (มี: {})",
            unknown.join(", "),
            known.join(", ")
        );
    }
    Ok(())
}
