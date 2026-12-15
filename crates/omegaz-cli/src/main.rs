mod cli;
mod mod_cmd;
mod repl;

use anyhow::{Context, Result, bail};
use clap::Parser;
use cli::{Cli, Commands};
use omegaz_core::llm::{Message, Role};
use omegaz_core::observability::{self, TurnMetrics};
use omegaz_core::rag::KnowledgeStore;
use omegaz_core::{coding, config, learning, llm, mods, privacy, research, sql_guard, sql_runner};
use owo_colors::OwoColorize;
use std::io::Write;
use std::path::Path;
use std::time::Instant;

#[tokio::main]
async fn main() -> Result<()> {
    observability::init_tracing();
    let args = Cli::parse();
    let home = config::omegaz_home()?;

    match args.command {
        Some(Commands::Init) => {
            // ส่ง &home (ยืมเป็น &Path) แทนการ move PathBuf
            let (path, created) = config::init_config(&home)?;
            if created {
                println!("Ωz สร้างไฟล์ config เริ่มต้นเรียบร้อย: {}", path.display());
            } else {
                println!("Ωz มีไฟล์ config อยู่แล้ว (ไม่เขียนทับ): {}", path.display());
            }

            let created_mods = mods::init_starter_mods(&home)?;
            if created_mods > 0 {
                println!(
                    "Ωz สร้าง starter mods เพิ่ม {created_mods} ตัวใน {}",
                    home.join("mods").display()
                );
            }
        }
        Some(Commands::Doctor) => {
            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);

            let Some(profile) = cfg.get_profile(active_name) else {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            };

            let knowledge_path = home.join(&profile.knowledge_dir);
            let key_is_set = std::env::var(&profile.api_key_env).is_ok();
            let discovery = mods::discover_mods(&home)?;
            let available = discovery
                .mods
                .iter()
                .filter(|m| m.available_for(Some(active_name)))
                .count();

            println!("Ωz omegaZ Doctor");
            println!("  Home          : {}", home.display());
            println!("  Profile       : {active_name}");
            println!("  Provider      : {}", profile.provider);
            println!("  Model         : {}", profile.model);
            println!("  Privacy       : {:?}", profile.privacy);
            match profile.provider.as_str() {
                "agy-cli" | "claude-code" | "opencode" | "gemini-cli" => {
                    println!(
                        "  Auth          : {} (ใช้ session ของ CLI ในเครื่อง)",
                        profile.provider
                    );
                }
                "ollama" => {
                    println!("  Auth          : ollama (local server — ไม่ต้องใช้ API key)");
                }
                _ => {
                    println!(
                        "  API Key Env   : {} ({})",
                        profile.api_key_env,
                        if key_is_set { "✓ set" } else { "✗ not set" }
                    );
                }
            }
            println!(
                "  Knowledge Dir : {} ({})",
                knowledge_path.display(),
                if knowledge_path.exists() {
                    "✓ exists"
                } else {
                    "✗ missing"
                }
            );
            println!(
                "  Mods          : {available} available in '{active_name}' / {} installed{}",
                discovery.mods.len(),
                if discovery.errors.is_empty() {
                    String::new()
                } else {
                    format!(
                        " ({} failed to load — see `omegaz mod list`)",
                        discovery.errors.len()
                    )
                }
            );
        }
        Some(Commands::Mod { action }) => mod_cmd::run(&home, action).await?,
        Some(Commands::Mods { inspect }) => {
            let discovery = mods::discover_mods(&home)?;
            let loaded_mods: Vec<_> = discovery.mods.iter().map(|m| m.loaded.clone()).collect();

            if let Some(target_name) = inspect.as_deref() {
                let Some(entry) = discovery.find(target_name) else {
                    bail!("ไม่พบ mod '{target_name}' — ดูรายการด้วย `omegaz mod list`");
                };
                let m = &entry.loaded;
                println!(
                    "Ωz Mod: {} (v{}) [{}]",
                    m.manifest.name, m.manifest.version, m.manifest.category
                );
                println!("  Path      : {}", m.root_dir.display());
                println!("  Knowledge : {} file(s)", m.knowledge.len());
                for doc in &m.knowledge {
                    println!("    - {} ({})", doc.filename, doc.path.display());
                }
                println!("  Tools     : {} tool(s)", m.manifest.tools.len());
                for tool in &m.manifest.tools {
                    let approval = if tool.require_approval {
                        "approval required"
                    } else {
                        "auto-approved"
                    };
                    println!(
                        "    - {} [{}] — {} (`{} {}`)",
                        tool.name,
                        approval,
                        tool.description,
                        tool.command,
                        tool.args.join(" ")
                    );
                }
                println!(
                    "\n--- Layer-1 CAG Prompt Preview ---\n{}",
                    m.build_cag_prompt()
                );
            } else if loaded_mods.is_empty() {
                println!("Ωz ยังไม่มี mods — ลองรัน `omegaz init` เพื่อสร้าง starter mods ก่อนนะครับ");
            } else {
                println!("Ωz Installed Mods ({}):", loaded_mods.len());
                for m in &loaded_mods {
                    println!(
                        "  • {:<10} v{:<6} ({} knowledge, {} tools) — {}",
                        m.manifest.name,
                        m.manifest.version,
                        m.knowledge.len(),
                        m.manifest.tools.len(),
                        m.manifest.description
                    );
                }
            }
        }
        Some(Commands::Ask {
            prompt,
            mod_name,
            provider: provider_override,
        }) => {
            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);
            let Some(profile_ref) = cfg.get_profile(active_name) else {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            };

            // clone เฉพาะตอนต้องการแก้ provider ชั่วคราวจาก --provider flag
            let mut profile = profile_ref.clone();
            if let Some(p) = provider_override {
                profile.provider = p;
                profile.model = "auto".to_string();
            }

            privacy::check_provider_allowed(
                &profile.privacy,
                &profile.provider,
                &profile.allowed_providers,
            )?;

            let (redacted_prompt, redactions) = privacy::redact_secrets(&prompt);
            if redactions > 0 {
                println!(
                    "{} Redacted {} secret(s) before sending to LLM.",
                    "🔒".yellow(),
                    redactions
                );
            }

            let system_prompt = if let Some(name) = mod_name.as_deref() {
                mods::load_active_mod(&home, Some(active_name), name)?.build_cag_prompt()
            } else {
                "You are omegaZ (Ωz), a helpful and concise AI assistant.".to_string()
            };

            let provider = llm::create_provider(&profile)?;
            let messages = vec![Message {
                images: Vec::new(),
                role: Role::User,
                content: redacted_prompt,
            }];

            println!(
                "Ωz [{active_name} | {}/{}]{}...\n",
                profile.provider,
                profile.model,
                mod_name
                    .as_deref()
                    .map(|m| format!(" (mod: {m})"))
                    .unwrap_or_default()
            );

            let started = Instant::now();
            let reply = provider
                .chat_stream(&system_prompt, &messages, &mut |chunk| {
                    print!("{chunk}");
                    let _ = std::io::stdout().flush();
                })
                .await?;
            println!("\n");

            let metrics = TurnMetrics::new(
                &profile.provider,
                &profile.model,
                started.elapsed().as_millis() as u64,
                reply.usage.as_ref(),
                redactions,
            );
            observability::log_turn_metrics(&metrics);

            if let Some(u) = reply.usage {
                println!(
                    "─ tokens: in={} (cached={}) | out={} | {}ms",
                    u.prompt_tokens, u.cached_tokens, u.output_tokens, metrics.latency_ms
                );
            }
        }
        Some(Commands::Providers { json }) => {
            let detected = llm::detect::detect_all_cli_providers().await;

            if json {
                println!("{}", serde_json::to_string_pretty(&detected)?);
            } else {
                let found_count = detected.iter().filter(|p| p.installed).count();
                println!(
                    "Ωz Local Provider CLIs ({found_count}/{} found):\n",
                    detected.len()
                );

                for p in &detected {
                    let icon = if p.installed { "✓" } else { "✗" };
                    let status = if !p.installed {
                        "not installed".to_string()
                    } else if p.wired_in_omegaz {
                        "ready".to_string()
                    } else {
                        "detected (adapter soon)".to_string()
                    };

                    let ver = p.version.as_deref().unwrap_or("-");
                    let path_str = p
                        .path
                        .as_deref()
                        .map(|path| path.display().to_string())
                        .unwrap_or_else(|| "-".to_string());

                    println!(
                        "  {icon} {:<12} {:<16} [{}]  ver: {}  ({})",
                        p.id, p.display_name, status, ver, path_str
                    );
                }
            }
        }
        Some(Commands::Chat {
            mod_name,
            provider: provider_override,
        }) => {
            launch_repl(&home, args.profile.as_deref(), mod_name, provider_override).await?;
        }
        Some(Commands::SqlCheck { sql }) => match sql_guard::validate_read_only_sql(&sql) {
            Ok(report) => {
                println!(
                    "{} Read-only SQL ({} statement: {})",
                    "PASS".green().bold(),
                    report.statement_count,
                    report.statement_kinds.join(", ")
                );
            }
            Err(err) => {
                eprintln!("{} {err:#}", "BLOCKED".red().bold());
                bail!("SQL ไม่ผ่านการตรวจสอบ read-only");
            }
        },
        Some(Commands::Search { query, max }) => {
            let cwd = std::env::current_dir().context("ไม่สามารถอ่าน current directory ได้")?;
            let matches = coding::search_repo(&cwd, &query, max)?;
            if matches.is_empty() {
                println!("ไม่พบผลลัพธ์สำหรับ '{query}'");
            } else {
                println!("Ωz Search '{query}' ({} match(es)):", matches.len());
                for m in matches {
                    let rel = m.path.strip_prefix(&cwd).unwrap_or(&m.path);
                    println!("{}:{}: {}", rel.display(), m.line_number, m.line.trim());
                }
            }
        }
        Some(Commands::Learn {
            title,
            content,
            tags,
        }) => {
            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);
            let Some(profile) = cfg.get_profile(active_name) else {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            };

            let knowledge_dir = home.join(&profile.knowledge_dir);
            let saved_path = learning::save_learning_note(&knowledge_dir, &title, &tags, &content)?;
            println!(
                "{} บันทึกโน้ตลง profile '{}' เรียบร้อย: {}",
                "✓".green().bold(),
                active_name,
                saved_path.display()
            );
        }
        Some(Commands::RagIndex) => {
            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);
            let Some(profile) = cfg.get_profile(active_name) else {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            };

            let knowledge_dir = home.join(&profile.knowledge_dir);
            let rag_db_path = home.join("profiles").join(active_name).join("rag.db");
            std::fs::create_dir_all(&knowledge_dir)?;
            // same sync as the desktop app: index.md, keyword index and embeddings
            if omegaz_core::rag::wiki_index::refresh_index(&knowledge_dir)? {
                println!("{} Updated index.md", "✓".green().bold());
            }
            let ollama_host = cfg.providers.get("ollama").and_then(|s| s.base_url.clone());
            let model = omegaz_core::rag::default_embed_model();
            let mut store = KnowledgeStore::open(&rag_db_path)?;
            let report = store
                .sync_directory(&knowledge_dir, ollama_host.as_deref(), &model)
                .await?;
            println!(
                "{} {} document(s) in {}: {} indexed, {} unchanged, {} removed",
                "✓".green().bold(),
                report.total,
                knowledge_dir.display(),
                report.indexed,
                report.unchanged,
                report.removed
            );
            match &report.embed_error {
                None => println!(
                    "{} Semantic search: {}/{} document(s) embedded with {model} ({} chunk(s) this run)",
                    "✓".green().bold(),
                    report.embedded_total,
                    report.total,
                    report.chunks
                ),
                Some(e) => println!("{} Keyword search only: {e}", "!".yellow().bold()),
            }
        }
        Some(Commands::RagSearch { query, limit }) => {
            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);
            if cfg.get_profile(active_name).is_none() {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            }

            let rag_db_path = home.join("profiles").join(active_name).join("rag.db");
            let store = KnowledgeStore::open(&rag_db_path)?;
            let hits = store.search(&query, limit)?;
            if hits.is_empty() {
                println!(
                    "ไม่พบผลลัพธ์สำหรับ '{query}' ใน profile '{active_name}' (ลองรัน `omegaz rag-index` ก่อน)"
                );
            } else {
                println!(
                    "Ωz RAG Search '{query}' [{active_name}] ({} hit(s)):",
                    hits.len()
                );
                for (idx, hit) in hits.iter().enumerate() {
                    println!(
                        "\n[{}] {} (score: {:.3})\n    {}\n    {}",
                        idx + 1,
                        hit.title.bold(),
                        hit.score,
                        hit.path,
                        hit.snippet
                    );
                }
            }
        }
        Some(Commands::SqlRun {
            db_path,
            sql,
            max_rows,
        }) => {
            let result = sql_runner::run_read_only_sqlite(Path::new(&db_path), &sql, max_rows)?;
            print_query_table(&result);
        }
        Some(Commands::Summarize {
            source,
            question,
            provider: provider_override,
            dry_run,
        }) => {
            const DEFAULT_CHUNK_CHARS: usize = 1_800;
            let chunks = if source.starts_with("http://") || source.starts_with("https://") {
                research::fetch_url_chunks(&source, DEFAULT_CHUNK_CHARS).await?
            } else {
                research::chunk_any_local_file(Path::new(&source), DEFAULT_CHUNK_CHARS)?
            };

            let prompt_question = question
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("Summarize the key points clearly and cite sources inline with [n].");

            let citation_prompt = research::build_citation_prompt(prompt_question, &chunks);

            if dry_run {
                println!("{citation_prompt}");
                return Ok(());
            }

            let cfg = config::load_config(&home)?;
            let active_name = args.profile.as_deref().unwrap_or(&cfg.default_profile);
            let Some(profile_ref) = cfg.get_profile(active_name) else {
                bail!("ไม่พบ profile '{active_name}' ใน config.toml");
            };

            let mut profile = profile_ref.clone();
            if let Some(p) = provider_override {
                profile.provider = p;
                profile.model = "auto".to_string();
            }

            privacy::check_provider_allowed(
                &profile.privacy,
                &profile.provider,
                &profile.allowed_providers,
            )?;

            let provider = llm::create_provider(&profile)?;
            let system_prompt = "You are omegaZ (Ωz), a careful research assistant. Answer using only the provided numbered sources and cite them inline as [1], [2], etc.";
            let messages = vec![Message {
                images: Vec::new(),
                role: Role::User,
                content: citation_prompt,
            }];

            println!(
                "Ωz Summarize [{active_name} | {}/{}] ({} chunk(s))...",
                profile.provider,
                profile.model,
                chunks.len()
            );

            let reply = provider.chat(system_prompt, &messages).await?;
            println!("\n{}\n", reply.text);
        }
        None => {
            launch_repl(&home, args.profile.as_deref(), None, None).await?;
        }
    }

    Ok(())
}

async fn launch_repl(
    home: &std::path::Path,
    profile_override: Option<&str>,
    mod_name: Option<String>,
    provider_override: Option<String>,
) -> Result<()> {
    let cfg = config::load_config(home)?;
    let active_name = profile_override.unwrap_or(&cfg.default_profile);
    let Some(profile_ref) = cfg.get_profile(active_name) else {
        bail!("ไม่พบ profile '{active_name}' ใน config.toml");
    };

    let mut profile = profile_ref.clone();
    if let Some(p) = provider_override {
        profile.provider = p;
        profile.model = "auto".to_string();
    }

    repl::run_repl(home, active_name, profile, mod_name).await
}

fn print_query_table(result: &sql_runner::QueryResult) {
    if result.columns.is_empty() {
        println!("(0 columns, {} row(s))", result.row_count);
        return;
    }

    let mut widths: Vec<usize> = result
        .columns
        .iter()
        .map(|col| col.chars().count())
        .collect();

    for row in &result.rows {
        for (idx, cell) in row.iter().enumerate() {
            if let Some(w) = widths.get_mut(idx) {
                let len = cell.chars().count();
                if len > *w {
                    *w = len;
                }
            }
        }
    }

    let header: Vec<String> = result
        .columns
        .iter()
        .enumerate()
        .map(|(i, col)| format!("{:<width$}", col, width = widths[i]))
        .collect();
    let sep: Vec<String> = widths.iter().map(|w| "─".repeat(*w)).collect();

    println!("{}", header.join(" │ ").bold());
    println!("{}", sep.join("─┼─"));

    for row in &result.rows {
        let formatted: Vec<String> = widths
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let val = row.get(i).map(String::as_str).unwrap_or("");
                format!("{:<width$}", val, width = *w)
            })
            .collect();
        println!("{}", formatted.join(" │ "));
    }

    if result.truncated {
        println!(
            "({} row(s) shown; truncated at max-rows limit)",
            result.row_count
        );
    } else {
        println!("({} row(s))", result.row_count);
    }
}
