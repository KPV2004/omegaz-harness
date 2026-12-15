use std::io::{self, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use omegaz_core::agent::{AgentConfig, run_agent_turn};
use omegaz_core::config::ProfileConfig;
use omegaz_core::llm::{LlmProvider, Message, Role};
use omegaz_core::mods::ModToolSpec;
use omegaz_core::tools::{ToolCall, ToolRegistry};
use omegaz_core::{coding, learning, llm, mods, privacy, sql_guard};
use owo_colors::OwoColorize;
use rustyline::DefaultEditor;
use rustyline::error::ReadlineError;

const DEFAULT_SYSTEM_PROMPT: &str =
    "You are omegaZ (Ωz), a helpful, accurate, and concise AI assistant.";

/// เรียกใช้ Interactive REPL ของ omegaZ
pub async fn run_repl(
    home: &Path,
    profile_name: &str,
    initial_profile: ProfileConfig,
    initial_mod: Option<String>,
) -> Result<()> {
    let mut profile = initial_profile;
    privacy::check_provider_allowed(
        &profile.privacy,
        &profile.provider,
        &profile.allowed_providers,
    )?;
    let mut provider: Box<dyn LlmProvider> = llm::create_provider(&profile)?;

    let mut active_mod_name: Option<String> = None;
    let mut system_prompt = DEFAULT_SYSTEM_PROMPT.to_string();
    let mut registry = ToolRegistry::default();

    if let Some(mod_name) = initial_mod {
        let (prompt, reg) = load_mod_context(home, profile_name, &mod_name)?;
        system_prompt = prompt;
        registry = reg;
        active_mod_name = Some(mod_name);
    }

    let mut history: Vec<Message> = Vec::new();
    let agent_config = AgentConfig::default();
    let mut editor = DefaultEditor::new().context("ไม่สามารถเปิด interactive terminal ได้")?;

    println!(
        "{} {} — พิมพ์ {} เพื่อดูคำสั่งทั้งหมด หรือ {} เพื่อออก",
        "Ωz".cyan().bold(),
        "omegaZ Interactive REPL".bold(),
        "/help".yellow(),
        "/exit".yellow()
    );
    println!(
        "  {} {}  |  {} {}/{}  |  {} {}  |  {} {}\n",
        "profile:".dimmed(),
        profile_name.green(),
        "provider:".dimmed(),
        profile.provider.cyan(),
        profile.model.dimmed(),
        "mod:".dimmed(),
        active_mod_name.as_deref().unwrap_or("none").magenta(),
        "tools:".dimmed(),
        registry.list().len()
    );

    loop {
        let mod_label = active_mod_name.as_deref().unwrap_or("none");
        let prompt = format!(
            "{} [{} | {} | mod:{}] {} ",
            "Ωz".cyan().bold(),
            profile_name.green(),
            profile.provider.blue(),
            mod_label.magenta(),
            ">".yellow().bold()
        );

        match editor.readline(&prompt) {
            Ok(raw_line) => {
                let line = raw_line.trim();
                if line.is_empty() {
                    continue;
                }
                let _ = editor.add_history_entry(line);

                if line.starts_with('/') {
                    let should_exit = handle_slash_command(
                        line,
                        home,
                        profile_name,
                        &mut profile,
                        &mut provider,
                        &mut active_mod_name,
                        &mut system_prompt,
                        &mut registry,
                        &mut history,
                    )?;
                    if should_exit {
                        println!("{}", "Ωz ลาก่อนครับ!".cyan());
                        break;
                    }
                    continue;
                }

                let (redacted_line, redactions) = privacy::redact_secrets(line);
                if redactions > 0 {
                    println!(
                        "{} Redacted {} secret(s) before sending to LLM.",
                        "🔒".yellow(),
                        redactions
                    );
                }

                history.push(Message {
                    images: Vec::new(),
                    role: Role::User,
                    content: redacted_line,
                });

                match run_agent_turn(
                    provider.as_ref(),
                    &system_prompt,
                    &mut history,
                    &registry,
                    &agent_config,
                    prompt_tool_approval,
                )
                .await
                {
                    Ok(result) => {
                        println!("\n{}\n", result.final_text);
                        if !result.tools_used.is_empty() {
                            println!(
                                "{} {} ({} step{})",
                                "─ tools used:".dimmed(),
                                result.tools_used.join(", ").cyan(),
                                result.steps_taken,
                                if result.steps_taken == 1 { "" } else { "s" }
                            );
                        }
                    }
                    Err(err) => {
                        // ลบข้อความล่าสุดออกเพื่อไม่ให้ history เสียจังหวะเมื่อ provider error
                        history.pop();
                        eprintln!("{} {err:#}", "✗ Error:".red().bold());
                    }
                }
            }
            Err(ReadlineError::Interrupted) => {
                println!("{}", "(กด Ctrl-D หรือพิมพ์ /exit เพื่อออก)".dimmed());
            }
            Err(ReadlineError::Eof) => {
                println!("{}", "Ωz ลาก่อนครับ!".cyan());
                break;
            }
            Err(err) => {
                bail!("อ่านข้อความจาก terminal ไม่สำเร็จ: {err}");
            }
        }
    }

    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_slash_command(
    line: &str,
    home: &Path,
    profile_name: &str,
    profile: &mut ProfileConfig,
    provider: &mut Box<dyn LlmProvider>,
    active_mod_name: &mut Option<String>,
    system_prompt: &mut String,
    registry: &mut ToolRegistry,
    history: &mut Vec<Message>,
) -> Result<bool> {
    let mut parts = line.splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("");
    let arg = parts.next().unwrap_or("").trim();

    match cmd {
        "/help" => {
            print_help();
        }
        "/exit" | "/quit" => {
            return Ok(true);
        }
        "/clear" => {
            history.clear();
            println!("{}", "✓ ล้างประวัติการสนทนาเรียบร้อย".green());
        }
        "/mod" => {
            if arg.is_empty() {
                println!(
                    "Mod ปัจจุบัน: {} (ใช้ `/mod <name>` หรือ `/mod none`)",
                    active_mod_name.as_deref().unwrap_or("none").magenta()
                );
            } else if arg.eq_ignore_ascii_case("none") {
                *active_mod_name = None;
                *system_prompt = DEFAULT_SYSTEM_PROMPT.to_string();
                *registry = ToolRegistry::default();
                println!("{}", "✓ ปิดการใช้งาน mod (กลับสู่ค่าเริ่มต้น)".green());
            } else {
                match load_mod_context(home, profile_name, arg) {
                    Ok((prompt, reg)) => {
                        let tool_count = reg.list().len();
                        *system_prompt = prompt;
                        *registry = reg;
                        *active_mod_name = Some(arg.to_string());
                        println!(
                            "{} สลับไปยัง mod '{}' ({} tool(s))",
                            "✓".green().bold(),
                            arg.magenta(),
                            tool_count
                        );
                    }
                    Err(err) => {
                        eprintln!("{} {err:#}", "✗".red().bold());
                    }
                }
            }
        }
        "/provider" => {
            if arg.is_empty() {
                println!(
                    "Provider ปัจจุบัน: {} (รองรับ: agy-cli, claude-code, opencode, gemini-cli, ollama, gemini, anthropic, openai)",
                    profile.provider.cyan()
                );
            } else {
                let mut candidate = profile.clone();
                candidate.provider = arg.to_string();
                candidate.model = "auto".to_string();
                if let Err(err) = privacy::check_provider_allowed(
                    &candidate.privacy,
                    &candidate.provider,
                    &candidate.allowed_providers,
                ) {
                    eprintln!("{} {err:#}", "✗".red().bold());
                } else {
                    match llm::create_provider(&candidate) {
                        Ok(new_provider) => {
                            *profile = candidate;
                            *provider = new_provider;
                            println!(
                                "{} สลับ provider เป็น '{}'",
                                "✓".green().bold(),
                                profile.provider.cyan()
                            );
                        }
                        Err(err) => {
                            eprintln!("{} {err:#}", "✗".red().bold());
                        }
                    }
                }
            }
        }
        "/tools" => {
            let tools = registry.list();
            if tools.is_empty() {
                println!(
                    "{}",
                    "ไม่มี tools ใน mod ปัจจุบัน (ลอง `/mod coder` เพื่อโหลดเครื่องมือของ coder)".dimmed()
                );
            } else {
                println!("{} ({} tool(s)):", "Available Tools".bold(), tools.len());
                for t in tools {
                    let approval = if t.require_approval {
                        "approval required".yellow().to_string()
                    } else {
                        "auto-approved".green().to_string()
                    };
                    println!(
                        "  • {:<16} [{}] — {} ({} {})",
                        t.name.cyan(),
                        approval,
                        t.description,
                        t.command.dimmed(),
                        t.args.join(" ").dimmed()
                    );
                }
            }
        }
        "/learn" => {
            if let Some((raw_title, raw_content)) = arg.split_once('|') {
                let title = raw_title.trim();
                let content = raw_content.trim();
                if title.is_empty() || content.is_empty() {
                    eprintln!("{} รูปแบบ: /learn <title> | <content>", "✗".red().bold());
                } else {
                    let knowledge_dir = home.join(&profile.knowledge_dir);
                    match learning::save_learning_note(&knowledge_dir, title, &[], content) {
                        Ok(path) => {
                            println!("{} บันทึกโน้ตเรียบร้อย: {}", "✓".green().bold(), path.display());
                        }
                        Err(err) => {
                            eprintln!("{} บันทึกโน้ตไม่สำเร็จ: {err:#}", "✗".red().bold());
                        }
                    }
                }
            } else {
                eprintln!("{} รูปแบบ: /learn <title> | <content>", "✗".red().bold());
            }
        }
        "/sql" => {
            if arg.is_empty() {
                eprintln!("{} รูปแบบ: /sql <query>", "✗".red().bold());
            } else {
                match sql_guard::validate_read_only_sql(arg) {
                    Ok(report) => {
                        println!(
                            "{} Read-only SQL ({} statement: {})",
                            "PASS".green().bold(),
                            report.statement_count,
                            report.statement_kinds.join(", ")
                        );
                    }
                    Err(err) => {
                        println!("{} {err:#}", "BLOCKED".red().bold());
                    }
                }
            }
        }
        "/search" => {
            if arg.is_empty() {
                eprintln!("{} รูปแบบ: /search <query>", "✗".red().bold());
            } else {
                let cwd = std::env::current_dir().context("ไม่สามารถอ่าน current directory ได้")?;
                match coding::search_repo(&cwd, arg, 15) {
                    Ok(matches) => {
                        if matches.is_empty() {
                            println!("{}", "ไม่พบผลลัพธ์ที่ตรงกัน".dimmed());
                        } else {
                            println!(
                                "{} พบ {} รายการ (สูงสุด 15):",
                                "✓".green().bold(),
                                matches.len()
                            );
                            for m in matches {
                                let rel = m.path.strip_prefix(&cwd).unwrap_or(&m.path);
                                println!(
                                    "  {}:{}: {}",
                                    rel.display().cyan(),
                                    m.line_number.to_string().yellow(),
                                    m.line.trim()
                                );
                            }
                        }
                    }
                    Err(err) => {
                        eprintln!("{} ค้นหาไม่สำเร็จ: {err:#}", "✗".red().bold());
                    }
                }
            }
        }
        other => {
            eprintln!(
                "{} ไม่รู้จักคำสั่ง '{}' — พิมพ์ {} เพื่อดูคำสั่งทั้งหมด",
                "✗".red().bold(),
                other,
                "/help".yellow()
            );
        }
    }

    Ok(false)
}

fn load_mod_context(
    home: &Path,
    profile_name: &str,
    mod_name: &str,
) -> Result<(String, ToolRegistry)> {
    let m = mods::load_active_mod(home, Some(profile_name), mod_name)?;
    Ok((m.build_cag_prompt(), ToolRegistry::from_mod(&m)))
}

fn prompt_tool_approval(spec: &ModToolSpec, call: &ToolCall) -> bool {
    println!(
        "\n{} Tool '{}' ต้องการการอนุมัติก่อนรัน:",
        "⚠".yellow().bold(),
        spec.name.cyan().bold()
    );
    println!("  Command : {} {}", spec.command, spec.args.join(" "));
    if !call.input.is_empty() {
        println!("  Input   : {}", call.input);
    }
    print!("  อนุญาตให้รันหรือไม่? [y/N]: ");
    let _ = io::stdout().flush();

    let mut answer = String::new();
    if io::stdin().read_line(&mut answer).is_err() {
        return false;
    }
    matches!(answer.trim().to_ascii_lowercase().as_str(), "y" | "yes")
}

fn print_help() {
    println!("{}", "Ωz Slash Commands:".bold());
    println!("  {:<28} แสดงรายการคำสั่งทั้งหมด", "/help".yellow());
    println!(
        "  {:<28} สลับ mod ปัจจุบัน (โหลด CAG prompt + tools ใหม่)",
        "/mod <name|none>".yellow()
    );
    println!(
        "  {:<28} สลับ provider แบบ live (agy-cli, claude-code, opencode, gemini-cli, ollama, gemini, anthropic, openai)",
        "/provider <id>".yellow()
    );
    println!(
        "  {:<28} แสดงรายการ tools ที่พร้อมใช้ใน mod ปัจจุบัน",
        "/tools".yellow()
    );
    println!(
        "  {:<28} บันทึกโน้ตความรู้ลง knowledge_dir ของ profile ปัจจุบัน",
        "/learn <title> | <content>".yellow()
    );
    println!(
        "  {:<28} ตรวจสอบ SQL แบบ read-only ด้วย sql_guard",
        "/sql <query>".yellow()
    );
    println!(
        "  {:<28} ค้นหาข้อความใน repo ปัจจุบัน (สูงสุด 15 รายการ)",
        "/search <query>".yellow()
    );
    println!("  {:<28} ล้างประวัติการสนทนา", "/clear".yellow());
    println!("  {:<28} ออกจาก REPL", "/exit, /quit".yellow());
}
