# สรุปแนวทาง Enhance `omegaz-harness` (Software Dev & Deep Research)

เอกสารนี้สรุปสาระสำคัญจากบทสนทนาเรื่องการเตรียมโปรเจกต์สำหรับ AI coding skills (`pstack`), แนวโน้ม Harness Engineering ช่วงปลายปี 2026, และการออกแบบสถาปัตยกรรมเพื่อยกระดับ `omegaz-harness` ทั้งฝั่ง **Software Development** และ **Research**

---

## 1. การเตรียมโปรเจกต์สำหรับ `pstack` (OpenCode Skills)

`pstack` เป็นชุด `SKILL.md` ที่ติดตั้งให้กับตัว agent (OpenCode) ไม่ได้ติดตั้งลงในโค้ดโปรเจกต์ โดยยึดหลัก **diff เล็ก + พิสูจน์ด้วยการรันจริง** สิ่งที่โปรเจกต์ควรเตรียมมีดังนี้:

1. **ติดตั้ง Skills แบบคัดเฉพาะกลุ่ม (Subset)**
   - ติดตั้งที่ระดับโปรเจกต์ (`<repo>/.opencode/skills/`) หรือระดับเครื่อง (`~/.config/opencode/skills/`)
   - คำสั่ง: `npx skills add backnotprop/pstack`
   - กลุ่มเริ่มต้นที่แนะนำ: `poteto-mode`, `how`, `why`, `tdd`, `unslop`, `interrogate`, `blast-radius`, `create-verification-skill`, `principle-*`
2. **Git Baseline & Branching**
   - ต้องมี commit แรกเป็น baseline และตั้ง `.gitignore` ให้ครอบคลุม (`node_modules/`, `dist/`, `.DS_Store`, `*.log`, `.env*`)
   - ใช้กติกา 1 งาน = 1 branch (`git switch -c fix/xxx`) เพื่อใช้ `git diff` เทียบกับ base ได้
3. **Verification Path (คำสั่งพิสูจน์ผล)**
   - รวมคำสั่งตรวจ format, lint, test, frontend build (เช่น `cargo fmt`, `cargo clippy`, `cargo test --workspace`, `npm run build`) ไว้เป็นคำสั่งเดียว (เช่น `scripts/check.sh`) พร้อม CI
4. **ไฟล์บริบท `AGENTS.md` ที่ Root**
   - สรุปโครงสร้าง repo (`crates/omegaz-core`, `crates/omegaz-cli`, `apps/desktop`, `src-tauri/src/commands.rs`), คำสั่ง build/test/lint/run, convention, และสิ่งที่ห้ามแตะ
5. **สิทธิ์การรันคำสั่ง & การคุมค่าใช้จ่าย**
   - อนุญาตเฉพาะคำสั่งอ่าน/ทดสอบที่ปลอดภัย (`cargo *`, `git status/diff/log`, `npm run build`) และคง confirm ไว้สำหรับคำสั่งเสี่ยง (`git push`, `rm`, `npm publish`)
   - ระวัง subagent ที่รันขนาน (`arena`, `swarm`, `interrogate`) เพราะใช้ token หลายเท่า และต้องใช้ mock/fixture ในการเทส ห้ามยิง LLM API จริงหรืออ่าน API key จริงจาก `~/.omegaz`
6. **Custom Verification Skill**
   - ใช้ `/create-verification-skill` สร้าง skill เฉพาะโปรเจกต์เพื่อตรวจพฤติกรรมจริงระดับ E2E (ไม่ใช่แค่ compile ผ่าน)

---

## 2. แนวโน้ม Harness Engineering (ปลายปี 2026)

จากการสรุปบทความและรายงานในบทสนทนา:
- **Runtime/Harness เป็นจุดแข่งขันหลัก:** คุณภาพของ coding agent ขึ้นกับการออกแบบ runtime รอบโมเดลพอ ๆ กับตัวโมเดลเอง
- **Multi-agent & Parallelism:** แยก orchestrator และ worker ที่มี context ของตัวเอง และแยก workspace/worktree
- **Verification-first & Sandboxing:** เน้นรันจริง/เทสจริงก่อนจบงาน และรันใน sandbox ก่อนนำเข้าสู่ระบบจริง รวมถึงเก็บ trace/tool calls เพื่อทำ observability
- **Interoperability & Minimal Context:** มาตรฐาน `AGENTS.md` และ `SKILL.md` แพร่หลายมากขึ้น แต่มีงานวิจัยชี้ว่า `AGENTS.md` ที่ยาวเกินไปอาจเพิ่มต้นทุนกว่า 20% โดยไม่เพิ่มอัตราสำเร็จโดยเฉลี่ย จึงควรโหลด skill/context แบบ on-demand
- **ผลต่อต้นทุน:** การเปลี่ยน harness บนโมเดลเดียวกันอาจทำให้การใช้ token ต่อ task ต่างกันได้มาก

### แหล่งอ้างอิงที่กล่าวถึง
- [Anthropic 2026 agentic coding trends](https://claude.com/resources/guides/2026-agentic-coding-trends-report/capability-trends-what-agents-can-do)
- [The State of AI Harness Engineering 2026](https://marmelab.com/blog/2026/09/24/the-state-of-ai-harness-engineering-2026.html)
- [Harness Engineering: source-code study of eleven systems](https://www.alphaxiv.org/abs/2609.00006)
- [Best AI Agent Harnesses: December 2026](https://cellcog.ai/blog/best-ai-agent-harnesses/)
- [Every AI Coding Harness Compared (October 2026)](https://tech.grahammiranda.com/ai-coding-harness-comparison/)
- [Gartner's 2026 Software Engineering Trends](https://stepto.net/blog/gartner-software-engineering-trends-2026-harness-sandboxing-evals-local-ai)
- [awesome-harness-engineering](https://github.com/ai-boost/awesome-harness-engineering)
- [Daily AI Agent News Roundup — December 10, 2026](https://harness-engineering.ai/blog/daily-ai-agent-news-roundup-december-10-2026/)
- [From Picking a Model to Building a Harness (AIBase)](https://news.aibase.com/flash/871740727531322378)

---

## 3. สถานะปัจจุบันของ `omegaz-harness`

- **Software Development:** มี `agent.rs` (multi-step loop), `cowork.rs` (step-based plan + Allow/Deny permission), `cowork/sandbox.rs` (สร้าง `work/` และ bare `git/` แยกต่อ `task_id`), `coding.rs` (`search_repo`, `preview_diff`), `patch.rs` (`run_patch`), และ `tools.rs` (`ToolRegistry` ผ่าน `<tool_call>` จาก Mod)
- **Research:** มี `research.rs` (`chunk_local_file`, `chunk_pdf_file`, `fetch_url_chunks` + `strip_html_tags`, `build_citation_prompt` แบบ single-pass) และ `rag.rs` สำหรับ knowledge base

---

## 4. สถาปัตยกรรมที่ออกแบบเพื่อ Enhance ระบบ

```text
┌─────────────────────────────────────────────────────────────────────┐
│                        apps/desktop (UI + Tauri)                    │
│  CoworkRunner (cowork_runner.rs)  │  Research View / Chat           │
└───────────────┬───────────────────┴─────────────────┬───────────────┘
                │                                     │
┌───────────────▼───────────────────┐ ┌───────────────▼───────────────┐
│   Track A: Software Dev Harness   │ │   Track B: Research Harness   │
│                                   │ │                               │
│ 1. AGENTS.md Loader               │ │ 1. SearchProvider Trait       │
│ 2. Built-in Dev Tools + Truncator │ │ 2. Clean HTML/MD Extractor    │
│ 3. Loop Guard (agent.rs)          │ │ 3. Planner → Parallel Workers │
│ 4. Verification Gate (cowork)     │ │ 4. Evidence Graph + Critic    │
└───────────────┬───────────────────┘ └───────────────┬───────────────┘
                │                                     │
                └──────────────┬──────────────────────┘
                               ▼
          Sandbox (cowork/sandbox.rs) + RAG/Knowledge (rag.rs)
```

### Track A: Software Development Harness

1. **Verification Gate ใน Cowork (`cowork.rs`, `cowork_runner.rs`)**
   - อ่าน config จาก `<workspace>/.omegaz/verify.toml` (หรือ auto-detect จาก `Cargo.toml` / `package.json`):
     - `commands: Vec<String>`
     - `max_fix_attempts: usize` (default `2`)
     - `timeout_secs: u64` (default `120`)
   - เมื่อ `CoworkStep` สุดท้ายเสร็จและมีไฟล์เปลี่ยนใน `Sandbox` ให้รันคำสั่ง verify ใน `sandbox.work_dir()`
   - **ผ่าน:** emit event `VerificationPassed` → เปลี่ยนเป็น `TaskStatus::Review`
   - **ไม่ผ่าน:** ตัดเฉพาะ error summary สร้าง auto-fix step ส่งกลับเข้า agent loop (ไม่เกิน `max_fix_attempts` รอบ) ก่อนส่งเข้า `Review` หรือ `Failed`

2. **Loop Guard & Output Budgeting (`agent.rs`)**
   - ขยาย `AgentConfig` ด้วย `max_repeated_calls` (จับ signature `tool_name + input` ซ้ำเกิน N ครั้ง) และ `max_tool_output_chars` (default ~8,000 chars)
   - เพิ่ม `truncate_tool_output(stdout, stderr, limit)` โดยเก็บหัว 25% + ท้าย 75% พร้อมแจ้งจำนวนบรรทัดที่ถูกตัด เพื่อลด context rot

3. **Built-in Typed Dev Tools & `AGENTS.md` Loader (`tools.rs`, `dev_tools.rs`)**
   - ปรับ `ToolRegistry` ให้รองรับ `ToolEntry::Mod(ModToolSpec)` และ `ToolEntry::Builtin(BuiltinToolSpec)`
   - เพิ่ม built-in read-only tools (auto-approved, ทำงานใน `cwd` ของ Sandbox/Workspace):
     - `read_file_range { path, start_line, end_line }`
     - `search_code { pattern, glob? }`
     - `git_status`, `git_diff { path? }`, `git_log { limit? }`
   - โหลด `<workspace>/AGENTS.md` (จำกัดขนาด เช่น ≤ 4,000 chars) ต่อท้าย system prompt อัตโนมัติเมื่อเริ่มงานที่มี workspace

### Track B: Deep Research Harness

แตก `research.rs` เป็น submodules (`research/{mod,search,extract,pipeline}.rs`) เพื่อเปลี่ยนจาก single-pass เป็น pipeline 4 ขั้น:

1. **Search Discovery + Clean Content Extraction (`research/search.rs`, `research/extract.rs`)**
   - สร้าง `SearchProvider` trait รองรับ Search API (เช่น Tavily / Brave / Exa) คืนค่า `Vec<SearchHit>` (`title`, `url`, `snippet`)
   - อัปเกรด `fetch_url_chunks` ให้ตัด noise tags (`<nav>`, `<footer>`, `<script>`, `<style>`, `<aside>`) และแปลงโครงสร้างหัวข้อ/ลิสต์เป็น Markdown ก่อนส่งเข้า chunker

2. **Planner → Parallel Workers → Evidence Graph → Critic (`research/pipeline.rs`)**
   - **Planner:** แตกคำถามใหญ่เป็น 3–6 `SubQuestion` + search queries
   - **Parallel Workers:** รันแบบ context แยกต่อข้อย่อย (`tokio::join_all` / `JoinSet`) สกัดเป็น `Vec<EvidenceNugget>` (`sub_question_id`, `claim`, `chunk: CitationChunk`, `source_kind: SourceKind`)
   - **Evidence Graph:** รวม nuggets, deduplicate URL, ผูก claim กับ `CitationChunk`
   - **Critic / Verifier:** ตรวจหา gap หรือ claim ที่ไม่มีแหล่งอ้างอิง หากไม่ครบให้สั่งค้นเพิ่ม (1–2 รอบ) ก่อนสังเคราะห์รายงานพร้อม inline citations

3. **Persistent Research Memory**
   - เพิ่มตัวเลือก **"Save to Knowledge"** เพื่อบันทึกรายงานที่ผ่าน Critic เป็น Markdown พร้อม frontmatter ลง `knowledge/` ของ profile ปัจจุบัน ให้ `rag.rs` index ใช้งานข้าม session ได้

---

## 5. แผนการ Implement แบบ Incremental

| Phase | ขอบเขต | ไฟล์หลักที่แก้/เพิ่ม |
|---|---|---|
| **Phase 1** | Loop Guard + Output Truncation | `agent.rs`, `tools.rs` |
| **Phase 2** | Built-in Dev Tools + `AGENTS.md` Loader | `dev_tools.rs` (ใหม่), `tools.rs`, `cowork_runner.rs` |
| **Phase 3** | Verification Gate ใน Cowork | `cowork.rs`, `cowork_runner.rs`, UI แสดงผล Verify |
| **Phase 4** | Search Provider + Clean Extractor | `research.rs` → `research/{mod,search,extract}.rs`, `config.rs` |
| **Phase 5** | Deep Research Pipeline (Planner/Workers/Critic) | `research/pipeline.rs`, Tauri command + UI progress |
