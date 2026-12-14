# omegaZ Harness — Implementation Plan & Roadmap (Post-v0.5.2)

เอกสารนี้สรุปแผนพัฒนา (Implementation Plan) เพื่อยกระดับ `omegaz-harness` จากสถานะปัจจุบัน (`v0.5.2`, ต่อยอดจาก [harness-enhancement-design.md](harness-enhancement-design.md)) ให้เทียบเท่าและโดดเด่นกว่า AI coding agent harness ยุคใหม่ โดยแบ่งงานออกเป็นเฟสตามความคุ้มค่า (Impact), ความเสี่ยง (Risk), และความต่อเนื่องทางสถาปัตยกรรม

---

## 1. สถานะปัจจุบันและช่องว่างหลัก (Baseline & Key Gaps)

จากโครงสร้างโค้ดปัจจุบันใน `crates/omegaz-core`, `crates/omegaz-cli`, `apps/desktop/src-tauri` และ `apps/desktop/src`:

1. **Agent Loop & Tooling (`llm/mod.rs`, `agent.rs`, `tools.rs`, `dev_tools.rs`):**
   - `LlmProvider::chat` / `chat_stream` รับ-ส่งเฉพาะ `Message { role, content: String }` และ `agent.rs` ใช้การ parse `<tool_call>{...}</tool_call>` จากข้อความดิบ แทน Native Function Calling (`tool_use` / `tool_calls`) ของแต่ละ API
   - `dev_tools.rs` มีเฉพาะเครื่องมือ read-only (`read_file_range`, `search_code`, `git_status`, `git_diff`, `git_log`) ทำให้ Model APIs (Anthropic, OpenAI, Gemini, Ollama) ยังแก้ไฟล์หรือรันคำสั่งทดสอบเองไม่ได้ถ้าไม่พึ่ง Mod tools
   - ยังไม่มีระบบ Context Compaction / Auto-summarization เมื่อประวัติสนทนายาวเกินงบ token
2. **Sandbox & Execution (`cowork/sandbox.rs`, `cowork/verify.rs`, `permissions.rs`):**
   - Cowork sandbox ใช้การคัดลอก workspace + bare git repo (`work/` + `git/`) และ `PermissionPolicy` แต่ในระดับ `Full` ยังไม่มี OS-level sandbox (`sandbox-exec` บน macOS / `bwrap` บน Linux) ครอบ CLI agents
   - การรัน tool ใน `agent.rs` เป็นแบบ sequential ทีละขั้น ยังไม่รองรับ parallel read-only tool calls หรือ isolated sub-workers
3. **Observability & Evaluation (`observability.rs`, `usage.rs`):**
   - `observability.rs` มีเพียง `TurnMetrics` (`tracing::info!`) และ `usage.rs` เก็บสถิติค่าใช้จ่ายรายเทิร์น แต่ยังไม่มี persistent trace/span log สำหรับดู `AgentStep` ย้อนหลัง, replay session, หรือ eval suite สำหรับวัดคุณภาพ harness
4. **Memory & Context Engineering (`learning.rs`, `rag.rs`, `mods.rs`):**
   - `learning.rs` สกัด `LearningNote` ได้ แต่ยังไม่ถูกดึงกลับมาฉีดเข้า context อัตโนมัติ (auto-recall) ตามบริบทงานปัจจุบัน และยังไม่มีกลไกโหลด `SKILL.md` / rules แบบ on-demand
5. **UX & Safety Polish (`apps/desktop/src/`):**
   - ยังมีช่องว่างด้านการแสดงข้อมูลที่กำลังจะถูกส่งออกนอกเครื่อง (data-egress preview) ต่อ provider และพฤติกรรมปุ่ม `Esc` ใน Chat ระหว่างมี PermissionCard ค้างอยู่

---

## 2. แผนการพัฒนาแบบแบ่งเฟส (Phased Implementation Plan)

### Phase 1: Core Agent Loop & Native Tooling Foundation (สัปดาห์ที่ 1–2)
**เป้าหมาย:** ทำให้ Model APIs ทำงานได้เทียบเท่า CLI agents ในด้านความแม่นยำของการเรียก tool และสามารถแก้ไขโค้ด/รันคำสั่งผ่าน permission gate ได้

| งาน (Workstream) | ขอบเขตงาน (Scope) | ไฟล์หลักที่เกี่ยวข้อง |
| :--- | :--- | :--- |
| **1.1 Native Tool Calling** | เพิ่ม structured `ToolDefinition` และ `ToolCallPart` / `ToolResultPart` ใน `llm/mod.rs`; implement native tool-use protocol ใน `anthropic.rs`, `openai.rs`, `gemini.rs`, `ollama.rs` และคง `<tool_call>` XML fallback ไว้สำหรับโมเดลที่ไม่รองรับ | `crates/omegaz-core/src/llm/{mod,anthropic,openai,gemini,ollama}.rs`, `agent.rs` |
| **1.2 Write & Shell Built-in Tools** | เพิ่ม `write_file`, `edit_file` (search-and-replace หรือ line-range), และ `run_command` ใน `dev_tools.rs` โดยทุก write/exec call ต้องผ่าน `PermissionHandler` + `PermissionPolicy` และถูกจำกัดขอบเขตไว้ใน root/sandbox เท่านั้น | `crates/omegaz-core/src/dev_tools.rs`, `tools.rs`, `apps/desktop/src-tauri/src/permissions.rs` |
| **1.3 Context Compaction** | เพิ่มกลไกคำนวณ token budget และ auto-summarize ประวัติข้อความเก่า + tool outputs ที่ผ่านไปแล้วเมื่อใกล้ถึง limit เพื่อป้องกัน context overflow | `crates/omegaz-core/src/agent.rs`, `sessions.rs`, `config.rs` |

**Definition of Done (Phase 1):**
- Model API provider (mocked ใน test) สามารถเรียก native `tool_use` -> แก้ไฟล์ใน sandbox -> รัน `cargo test` ผ่าน `PermissionHandler` ได้ครบ loop
- `config.toml` เก่ายังโหลดได้ปกติ (field ใหม่ทุกตัวมี `#[serde(default)]`)

---

### Phase 2: Sandbox Hardening, Parallelism & Verification (สัปดาห์ที่ 3–4)
**เป้าหมาย:** ยกระดับความปลอดภัยของโหมด `Full`, เพิ่มความเร็วในการสำรวจโค้ด, และทำให้ verification gate ฉลาดขึ้น

| งาน (Workstream) | ขอบเขตงาน (Scope) | ไฟล์หลักที่เกี่ยวข้อง |
| :--- | :--- | :--- |
| **2.1 OS-Level Sandbox (Opt-in / Full Mode)** | ออกแบบ wrapper สำหรับ macOS (`sandbox-exec` profile ที่อนุญาต write เฉพาะ `work_dir` + temp/agent cache dirs) และ Linux (`bwrap` ถ้ามีในเครื่อง) พร้อม fallback เป็น `Half` + warning หากสภาพแวดล้อมไม่รองรับ | `crates/omegaz-core/src/cowork/sandbox.rs`, `apps/desktop/src-tauri/src/cowork_runner.rs`, `permissions.rs` |
| **2.2 Parallel Read-Only Tool Execution** | รองรับการประมวลผลหลาย tool calls ใน 1 assistant turn โดยรัน read-only tools (`read_file_range`, `search_code`, `git_*`) แบบ concurrent (`futures_util::future::join_all`) และ serialize เฉพาะ write/exec tools | `crates/omegaz-core/src/agent.rs`, `dev_tools.rs` |
| **2.3 Verification Gate Enhancements** | อ่านผล exit code + structured failure summary (เช่น failed test names / compiler error lines) ส่งเข้า `CoworkStep.detail` และข้ามการรันซ้ำถ้า hash ของ changeset ไม่เปลี่ยน | `crates/omegaz-core/src/cowork/verify.rs`, `apps/desktop/src-tauri/src/commands.rs` |

**Definition of Done (Phase 2):**
- Read-only tool batch รันขนานได้จริงและรักษาลำดับ `AgentStep` ที่ deterministic
- OS sandbox profile มี integration test ยืนยันว่าเขียนไฟล์นอก `work_dir` ไม่ได้ (skip gracefully บนแพลตฟอร์มที่ไม่รองรับ)

---

### Phase 3: Observability, Tracing & Harness Evals (สัปดาห์ที่ 5–6)
**เป้าหมาย:** มองเห็นทุกขั้นตอนการทำงานของ agent และวัดผลก่อน-หลังการปรับปรุง harness ได้เชิงตัวเลข

| งาน (Workstream) | ขอบเขตงาน (Scope) | ไฟล์หลักที่เกี่ยวข้อง |
| :--- | :--- | :--- |
| **3.1 Persistent Trace & Span Store** | ขยาย `observability.rs` ให้บันทึก `TurnTrace` และ `AgentStep` (provider, model, latency, tokens, cache ratio, redactions, tool inputs/outputs) ลง SQLite ต่อ profile (`traces.db` หรือตารางใหม่ใน `usage.db`) พร้อม retention policy | `crates/omegaz-core/src/observability.rs`, `usage.rs`, `config.rs` |
| **3.2 Desktop Trace Inspector UI** | เพิ่มมุมมอง Trace Timeline ใน Desktop UI เพื่อดู step duration, token breakdown, และ tool output เต็มรูปแบบ (ที่ยังไม่ถูก `truncate_middle`) รวมถึง export JSON สำหรับ debug | `apps/desktop/src-tauri/src/commands.rs`, `apps/desktop/src/components/`, `ipc.ts`, `types.ts` |
| **3.3 Offline Harness Eval Suite** | สร้าง test/eval runner ที่ใช้ recorded fixtures / mock providers วัดอัตราผ่านของ loop, จำนวน repeated calls, และ token efficiency หลังแก้ prompt หรือ compaction | `crates/omegaz-core/tests/` (หรือ crate/module แยกสำหรับ evals) |

**Definition of Done (Phase 3):**
- ทุก agent turn และ cowork step ถูกบันทึกลง local SQLite โดยไม่กระทบความเร็วหลัก และดูย้อนหลังได้ใน UI
- `scripts/check.sh` รันผ่านทั้งหมดโดยไม่มีการยิง real LLM API

---

### Phase 4: Memory, Context Engineering & UX Polish (สัปดาห์ที่ 7–8)
**เป้าหมาย:** ลด token สูญเปล่าจากการโหลดบริบทเกินจำเป็น, นำความจำข้าม session กลับมาใช้จริง, และปิดช่องว่าง UX ที่ค้างอยู่

| งาน (Workstream) | ขอบเขตงาน (Scope) | ไฟล์หลักที่เกี่ยวข้อง |
| :--- | :--- | :--- |
| **4.1 On-Demand Skills & Scoped Context** | รองรับการค้นพบและโหลด `SKILL.md` / `.omegaz/rules/*.md` เฉพาะส่วนที่ตรงกับ task หรือไฟล์ที่กำลังแก้ (progressive disclosure) แทนการยัด system prompt ทั้งหมดทุกเทิร์น | `crates/omegaz-core/src/mods.rs`, `dev_tools.rs`, `coding.rs` |
| **4.2 Auto-Recall Memory (`learning.rs` + `rag.rs`)** | ดึง `LearningNote` ที่เกี่ยวข้องกับ workspace/query ปัจจุบันมาแนบแบบกระชับตอนเริ่ม session และตรวจจับ note ที่เก่า/ขัดแย้งกับโค้ดปัจจุบัน | `crates/omegaz-core/src/learning.rs`, `rag.rs`, `apps/desktop/src-tauri/src/knowledge.rs` |
| **4.3 UX & Safety Ergonomics** | 1) แก้ conflict ปุ่ม `Esc` ใน Chat (ให้ `Esc` ปฏิเสธ PermissionCard ก่อน ถ้าไม่มี card ค่อยหยุด turn) <br>2) เพิ่ม Data-Egress Summary badge ก่อนส่งข้อความแรกว่าข้อมูลใดออกจากเครื่องบ้างตาม privacy mode <br>3) ปรับปรุงการจัดการ profile rename migration (optional) | `apps/desktop/src/App.tsx`, `apps/desktop/src/components/`, `crates/omegaz-core/src/privacy.rs` |

**Definition of Done (Phase 4):**
- ระบบโหลด context เฉพาะส่วนที่เกี่ยวข้อง ลด prompt tokens เฉลี่ยต่อเทิร์นใน session ยาว
- ปุ่ม `Esc` และ Data-Egress indicator ทำงานสอดคล้องกับ WCAG contrast และ keyboard navigation เดิม

---

## 3. ข้อจำกัดและแนวทางปฏิบัติระหว่างพัฒนา (Guardrails)

- **Backward Compatibility:** ทุกการเพิ่ม field ใน `Config`, `ProfileConfig`, `CoworkTask`, หรือ `TurnMetrics` ต้องใส่ `#[serde(default)]` เพื่อไม่ให้ไฟล์ `config.toml` / DB เดิมของ user พัง
- **Testing Discipline:** ห้ามเรียก LLM API จริงหรืออ่าน `~/.omegaz` ใน tests; ใช้ mock `LlmProvider` และ temp dirs พร้อม unique counter เสมอ
- **Privacy First:** ข้อความจาก user (goal, steer, edited plan, tool input ที่มาจาก user) ต้องผ่าน `privacy::redact_secrets` ก่อนส่งออกและก่อนบันทึกลง trace store
- **Verification Gate:** ก่อนจบแต่ละเฟสต้องรัน `cargo fmt --all` และ `./scripts/check.sh` (fmt, frontend build, clippy, workspace tests) ให้ผ่านครบทุกขั้น
