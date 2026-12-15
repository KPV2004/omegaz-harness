# Plan: file/image attachments + clipboard image paste (Chat, Cowork, Research)

## Objective
ให้ Chat, Cowork และ Research แนบไฟล์/รูปได้ (เลือกไฟล์, ลากวางถ้าเหมาะ, copy image แล้วกด ⌘/Ctrl+V วางได้) โดยเก็บไฟล์ในเครื่องและส่งให้โมเดลอย่างปลอดภัย/เหมาะกับแต่ละ provider

## Assumptions (รอยืนยันจากผู้ใช้)
- รองรับ **ไฟล์ข้อความ/โค้ด/Markdown/PDF** (ดึงข้อความเป็น context ได้) และ **รูปภาพ** `png/jpeg/webp/gif`
- เก็บไฟล์ไว้ในโปรไฟล์ก่อน: `~/.omegaz/profiles/<profile>/attachments/<id>-<safe-name>` (ไม่แตะ project workspace)
- วางรูปจาก clipboard ได้ทุก composer ผ่าน paste event (`clipboardData.items` → `getAsFile()` → ส่ง bytes ให้ backend) และมีปุ่มแนบไฟล์ (hidden `<input type="file">` + Tauri command เก็บไฟล์)
- จำกัดขนาด: รูป ≤ 10 MB, ไฟล์ ≤ 20 MB, สูงสุด 5 ไฟล์ต่อข้อความ (แสดง error ชัดเจน)
- **API providers** (OpenAI/Anthropic/Gemini/Ollama): ส่งรูปเป็น multimodal image part จริง (base64) และส่งข้อความจากไฟล์เป็น context
- **CLI providers** (Claude Code, Gemini CLI, Agy, OpenCode): แนบ absolute path ของไฟล์/รูปไว้ใน prompt ให้ agent เปิดเอง (ไม่รองรับ native image part ใน CLI prompt)
- **Research:** ไฟล์ข้อความ/PDF ถูก chunk เป็น local citation sources เข้าไปใน pipeline; รูปภาพส่งเข้า planner/writer แบบ multimodal (ถ้า provider รองรับ) + ระบุชื่อรูปใน prompt
- **Cowork:** ไฟล์/รูปถูกผูกกับ task, copy เข้า sandbox (`work/.omegaz/attachments/`) และ exclude จาก git changeset; planner/step prompt อ้าง path ใน sandbox; model API อ่านผ่าน built-in tools/vision ถ้าทำได้; CLI agent อ่าน path ใน sandbox ได้
- Drag/drop จาก Finder: ทำเพิ่มถ้าไม่ซับซ้อน (HTML5 drop + Tauri native dragdrop) — ไม่ใช่ blocker ของรอบแรก
- ข้อความที่พิมพ์ยังผ่าน `privacy::redact_secrets` เหมือนเดิม; ไฟล์แนบถือเป็นข้อมูลที่ผู้ใช้เลือกส่งเอง (ไม่ redact เนื้อหาไฟล์ แต่เตือนเรื่อง privacy ใน UI)

## วิธีทำงาน
- [ ] 1. **Attachment foundation (backend + shared UI)**
  - สร้าง `apps/desktop/src-tauri/src/attachments.rs` (หรือ module ใกล้เคียง) + commands:
    - `save_attachment(profile, name, mime, data_base64) -> AttachmentDto` (validate, sanitize filename, size limit, unique id, write under profile attachments dir)
    - `read_attachment_bytes`/helper ภายในสำหรับ provider/Research/Cowork (ไม่ expose arbitrary path)
  - โครงสร้าง `AttachmentDto { id, name, path, mime, kind: "file"|"image", size }` (serde camelCase) + TS type
  - Frontend shared: `useAttachments(profile, isTauri)` hook/components: hidden file input, paste handler (`onPaste` image/file), chips list (thumbnail/name/size/remove), errors/limits.
  - Icon `paperclip` เพิ่มใน `Icon.tsx`.
- [ ] 2. **LLM core multimodal messages**
  - `crates/omegaz-core/src/llm/mod.rs`: เพิ่ม image attachment type (`MessageImage { media_type, data_base64 }`) และ field รองรับใน `Message` (อัปเดต struct literals ทั้ง repo ให้ compile ผ่าน; helper constructor)
  - Provider request builders:
    - `openai.rs`: content parts text + `image_url` (data URL)
    - `anthropic.rs`: content blocks text + `image` base64 source
    - `gemini.rs`: parts text + `inline_data`
    - `ollama.rs`: message `images: [base64...]`
    - CLI providers: คง text; helper `format_cli_prompt`/caller เติม `[Attached image: path]` / `[Attached file: path]`
  - Unit tests ตรวจ JSON request body ไม่ยิง network จริง
- [ ] 3. **Chat**
  - `ChatMessageDto` + `AskRequestDto` + `ChatTurn` + `ChatView` composer: attachments per message; ปุ่มแนบ, paste รูป, chips, ส่งได้แม้ข้อความว่างถ้ามีไฟล์ (หรือบังคับมีข้อความ? เลือกให้ส่งรูปเดี่ยวได้)
  - `prepare_ask_turn`: image → `MessageImage` (API providers) / path note (CLI); text/PDF → extract/chunk text context (cap ~20k chars) ต่อท้าย message + metadata
  - Sessions DB: migration เพิ่ม column `attachments TEXT DEFAULT '[]'` (idempotent `ALTER TABLE` เมื่อยังไม่มี), save/load roundtrip, export markdown แสดงชื่อไฟล์
  - UI แสดง attachment chips/thumbnail ใน user message bubble (history reload ได้)
  - Tests: serialization AskRequest, prepare turn with text file/image (mock provider), session roundtrip, provider request body tests
- [ ] 4. **Cowork**
  - `CoworkTask` + `CreateCoworkTaskDto` เพิ่ม `attachments: Vec<AttachmentDto>` (`#[serde(default)]` backward compat — tasks เก็บ JSON payload)
  - `CoworkView` composer: shared attachment UI + paste image + chips; ส่ง attachments ตอน create task
  - `create_cowork_task`: include attachment names/paths in goal/plan prompt; `execute_cowork_step`: copy attachments into sandbox `work/.omegaz/attachments/` once + add to git exclude (`git/info/exclude` or DEFAULT_EXCLUDES) so Review ไม่เห็นเป็น change; step prompt อ้าง path; model API ส่งรูปแรก/รูปแนบเข้า first step ถ้าทำได้ (อย่างน้อย planner/step แจ้ง path)
  - Tests: legacy task JSON deserialize, attachment copy+exclude, prompt includes attachment paths
- [ ] 5. **Research**
  - `DeepResearchRequest` เพิ่ม `attachments: Vec<AttachmentDto>`; `DeepResearchResult`/report ยังเหมือนเดิม
  - `ResearchView` hero + active composer: shared attachment UI + paste image + chips
  - `research/pipeline.rs`: รับ local chunks จากไฟล์แนบ (เพิ่ม argument/struct) → นับเป็น sources ใน evidence graph และส่งให้ workers/writer; รูปภาพส่งเป็น `MessageImage` เข้า planner/writer (fallback เป็น note path ถ้า provider CLI)
  - Save to Knowledge บันทึก mention attachments ใน report/sources ตามเหมาะสม
  - Tests: local file chunk becomes cited source (mock pipeline), request DTO serde, strict privacy still blocks web research (attachments local ไม่ทำให้เลี่ยง strict web policy)
- [ ] 6. **Verification + polish**
  - CSS ใน `styles.css` สำหรับ chips/thumbnail/preview/attach button (light/dark/glass + responsive)
  - Keyboard/a11y: attach button label, remove chip button, paste does not hijack normal text paste, disabled state, screen-reader status
  - `cargo fmt --all`, `./scripts/check.sh`, targeted tests; no real API calls; temp dirs with unique counter/nanos
  - Update plan summary + docs if needed

## ไฟล์ที่จะแก้/สร้าง
- `apps/desktop/src-tauri/src/attachments.rs` (ใหม่) — save/validate/store attachment + helpers
- `apps/desktop/src-tauri/src/lib.rs` — register module/commands
- `apps/desktop/src-tauri/src/commands.rs` — Chat `prepare_ask_turn`, sessions attachments, Cowork task/step attachments, Research request
- `apps/desktop/src-tauri/src/research_cmd.rs` — `DeepResearchRequest.attachments`
- `apps/desktop/src/types.ts`, `apps/desktop/src/ipc.ts` — DTOs/types + new commands
- `apps/desktop/src/components/AttachmentPicker.tsx` / `useAttachments.ts` (ใหม่) — shared picker/paste/chips
- `apps/desktop/src/components/ChatView.tsx`, `CoworkView.tsx`, `ResearchView.tsx`, `App.tsx`
- `apps/desktop/src/components/Icon.tsx` — paperclip/image icons
- `apps/desktop/src/styles.css` — attachment chips/thumbnails/preview
- `crates/omegaz-core/src/llm/mod.rs` + `openai.rs`, `anthropic.rs`, `gemini.rs`, `ollama.rs` (+ CLI prompt helpers) — multimodal message support
- `crates/omegaz-core/src/sessions.rs` — attachments column migration + roundtrip
- `crates/omegaz-core/src/cowork.rs` — task attachments field + prompt building
- `crates/omegaz-core/src/research/pipeline.rs` — local attached sources + image messages
- `crates/omegaz-core/src/cowork/sandbox.rs` — copy attachment inputs/exclude support if needed
- `docs/plans/attachments-summary.md` — summary after completion

## Acceptance criteria
- [ ] Chat: แนบไฟล์ข้อความ/PDF/รูปผ่านปุ่ม และ paste รูปจาก clipboard ได้; ส่งแล้วโมเดลได้รับ context/รูป; reload session เห็น attachment เดิม; export มีชื่อไฟล์
- [ ] Cowork: แนบไฟล์/รูปตอนสร้าง task ได้; ไฟล์อยู่ใน sandbox ให้ agent อ่าน; Review ไม่แสดงไฟล์แนบเป็น change ของโปรเจกต์; task reload เห็น attachment
- [ ] Research: แนบไฟล์/รูปได้; ไฟล์ถูกใช้เป็น local sources ในรายงาน; รูปถูกส่งเข้า model ตาม provider; strict privacy ยังกัน web search ตามเดิม
- [ ] Paste รูปทำงานในทั้ง 3 composer และไม่ทำให้ paste ข้อความปกติพัง
- [ ] CLI providers ได้ path ของ attachment; API providers ได้ multimodal payload จริง (ทดสอบด้วย mock/JSON structure)
- [ ] `./scripts/check.sh` ผ่าน; tests ใหม่ทั้งหมดใช้ temp dirs/mocks ไม่มี network/real keys

## มอบหมาย
- Planner: DeepSeek (deepseek-v4.1-flash)
- Implementer: DeepSeek (ผู้ใช้เลือกให้ทำแทน Qwen เนื่องจาก Qwen tokenme ใช้ไม่ได้ — ตามที่ตกลงในงานก่อน)
- Reviewer: DeepSeek (deepseek-v4.1-flash)

## ข้อควรระวัง
- `Message` struct ถูกใช้ ~39 จุดทั้ง workspace; ต้องอัปเดตให้ compile ครบและไม่ให้ breaking กับ CLI agents
- Image base64 ใน JSON อาจใหญ่: จำกัดขนาด+จำนวน, หลีกเลี่ยง storing base64 ใน DB (เก็บ metadata + path)
- อย่าให้ path จาก renderer ถูกใช้เป็น arbitrary file read: attachment ต้องอ้าง id/path ใต้ profile attachments dir เท่านั้น
- ไฟล์แนบใน Cowork ต้องไม่หลุดเข้า changeset/Review และต้องไม่เขียนลง real workspace
- ห้ามแตะ `docs/omegaz-workbench-design/` (งานออกแบบเดิม) และห้ามรวม branch `fix/high-priority-bugs` เข้ามาโดยไม่ตั้งใจ
