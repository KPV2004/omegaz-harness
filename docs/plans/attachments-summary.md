# Summary: file/image attachments + clipboard image paste

## เสร็จแล้ว
- [x] Chat, Cowork และ Research แนบไฟล์/รูปได้ผ่านปุ่ม Attach + paste รูปจาก clipboard (⌘/Ctrl+V)
- [x] รองรับรูป `png/jpeg/webp/gif`, ไฟล์ข้อความ/โค้ด/Markdown/PDF, จำกัด 5 ไฟล์ต่อข้อความ (รูป ≤10 MB, ไฟล์ ≤20 MB)
- [x] เก็บไฟล์ใน `~/.omegaz/profiles/<profile>/attachments/` และตรวจ id/path ฝั่ง backend เท่านั้น
- [x] API providers ส่งรูปเป็น native multimodal part; CLI agents ได้ absolute path ของไฟล์/รูปใน prompt
- [x] Chat: attachment metadata ถูกบันทึกใน session (`messages.attachments` migration) + export markdown แสดงชื่อไฟล์
- [x] Cowork: task เก็บ attachments, copy เข้า sandbox `.omegaz/attachments/`, exclude จาก changeset/Review, planner/step prompt อ้าง path
- [x] Research: ไฟล์/PDF กลายเป็น local citation sources ใน pipeline; รูปส่งเข้า model แบบ multimodal (API providers)
- [x] `./scripts/check.sh` ผ่านทั้งหมด

## สิ่งที่ทำไป
- `Cargo.toml`, `apps/desktop/src-tauri/Cargo.toml`, `Cargo.lock` — เพิ่ม `base64 0.22`
- `crates/omegaz-core/src/attachments.rs` (ใหม่) — `AttachmentDto` metadata ร่วมกัน
- `crates/omegaz-core/src/llm/mod.rs` — `MessageImage` + `Message.images` + `Message::text`
- `crates/omegaz-core/src/llm/{openai,anthropic,gemini,ollama}.rs` — serialize native image parts; เพิ่ม tests ตรวจ JSON payload
- `crates/omegaz-core/src/agent.rs`, `learning.rs`, `crates/omegaz-cli/src/{main,repl}.rs`, `research/pipeline.rs` — อัปเดต `Message` literal ให้มี `images`
- `crates/omegaz-core/src/sessions.rs` — migration เพิ่มคอลัมน์ `attachments`, `append_message_with_attachments`, `load_messages_with_attachments`, export ชื่อไฟล์แนบ + test
- `crates/omegaz-core/src/cowork.rs` — `CoworkTask.attachments`, `build_plan_prompt_with_attachments`, แนบรายการไฟล์ใน plan/step/summary prompts + legacy compat test
- `crates/omegaz-core/src/cowork/sandbox.rs` — `add_exclude` + test ว่า attachment ไม่ปนใน changeset
- `crates/omegaz-core/src/research/pipeline.rs` — `SourceKind::LocalFile`, `with_local_sources`, `with_images`, local chunks ถูกเลือกเป็น sources + tests
- `apps/desktop/src-tauri/src/attachments.rs` (ใหม่) — `save_attachment` command, validation, path containment, text/PDF extraction, copy เข้า sandbox, tests
- `apps/desktop/src-tauri/src/lib.rs` — register module/command
- `apps/desktop/src-tauri/src/commands.rs` — Chat `prepare_ask_turn` อ่าน attachment เป็น text/image; session attachments; Cowork création/step attachments + sandbox copy/exclude; tests
- `apps/desktop/src-tauri/src/research_cmd.rs` — `DeepResearchRequest.attachments`, local chunks + images + strict privacy guard เดิม
- `apps/desktop/src/types.ts`, `ipc.ts` — `AttachmentDto`, `saveAttachment`, request DTO fields
- `apps/desktop/src/components/Attachments.tsx` (ใหม่) — `useAttachments`, paste handler, file picker, chips/thumbnails
- `apps/desktop/src/components/{ChatView,CoworkView,ResearchView}.tsx` — ปุ่ม Attach, paste, chips, แสดง attachments ในประวัติ/task
- `apps/desktop/src/App.tsx` — ส่ง attachments ผ่าน Chat flow + โหลด session attachments
- `apps/desktop/src/components/Icon.tsx` — icon `paperclip`
- `apps/desktop/src/styles.css` — styles สำหรับ chips/thumbnail/attach button/error
- `docs/plans/attachments-plan.md`, `docs/plans/attachments-summary.md`

## ตรวจสอบแล้ว
- `./scripts/check.sh` → `All checks passed.` (fmt, frontend build, clippy, workspace tests)
- Tests ใหม่ผ่าน: attachment store/security, provider multimodal payloads, session migration/export, Chat prepare turn, Cowork prompts/legacy/exclude, Research local sources, Sandbox exclude
- Frontend `npm run build` ผ่าน

## DeepSeek แก้เพิ่มหลังจาก Qwen
- ไม่ได้ใช้ Qwen ในรอบนี้ (ตามที่ผู้ใช้เลือกให้ DeepSeek ทำแทนจากปัญหา API key invalid ของ tokenme Qwen ก่อนหน้า)
- เพิ่ม hardening: ปฏิเสธ arbitrary attachment id/path นอก profile attachments dir; resolve symlink path ตอนอ่าน attachment; จำกัดขนาด/ชนิดไฟล์ทั้ง client และ server

## ค้าง / ต้องตัดสินใจต่อ
- ยังไม่ได้ push หรือเปิด PR (branch `feature/file-image-attachments` อยู่บนเครื่อง)
- ยังไม่ทำ drag/drop จาก Finder (ตาม scope รอบแรก)
- รูปแนบในประวัติ Chat แสดงเป็น chip + icon (ไม่ re-render thumbnail หลัง reload session) — เพิ่ม preview command ภายหลังได้ถ้าต้องการ
- `docs/omegaz-workbench-design/` ยัง untracked และไม่ถูกรวมเข้า branch/commit ของงานนี้
- Branch `fix/high-priority-bugs` ยังแยกอยู่ ไม่ได้ merge เข้า branch นี้
