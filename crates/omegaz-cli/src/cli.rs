use clap::{Parser, Subcommand};

/// omegaZ (Ωz) — Modular AI Agent Harness
#[derive(Parser, Debug)]
#[command(name = "omegaz", version, about)]
pub struct Cli {
    /// Profile ที่ต้องการใช้งาน (เช่น company, personal, study)
    #[arg(short, long, global = true)]
    pub profile: Option<String>,

    /// คำสั่งย่อย (ถ้าไม่ระบุจะเข้าสู่โหมด interactive REPL)
    #[command(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
pub enum Commands {
    /// สร้างโฟลเดอร์ ~/.omegaz และไฟล์ config.toml เริ่มต้น
    Init,
    /// ตรวจสอบความพร้อมของ config, profile และเครื่องมือในเครื่อง
    Doctor,
    /// แสดงรายการ Mods ที่โหลดจาก ~/.omegaz/mods/ (หรือดูรายละเอียดด้วย --inspect)
    Mods {
        /// ชื่อ mod ที่ต้องการดูรายละเอียดและ CAG prompt preview
        #[arg(long)]
        inspect: Option<String>,
    },
    /// จัดการ Mods: list, link, unlink, enable, disable
    Mod {
        #[command(subcommand)]
        action: ModAction,
    },
    /// ถาม AI แบบ one-shot (ใช้ร่วมกับ --mod, --provider และ --profile ได้)
    Ask {
        /// ข้อความหรือคำถามที่จะส่งให้ AI
        prompt: String,

        /// ชื่อ mod ที่ต้องการใช้เป็น Layer-1 system prompt (เช่น tutor, coder)
        #[arg(short = 'm', long = "mod")]
        mod_name: Option<String>,

        /// สลับ provider ชั่วคราวโดยไม่ต้องแก้ config.toml (เช่น agy-cli, claude-code, opencode, gemini-cli)
        #[arg(long)]
        provider: Option<String>,
    },
    /// สแกนหา Provider CLI ที่ติดตั้งอยู่ในเครื่อง (เช่น agy, claude, opencode, gemini, ollama)
    Providers {
        /// แสดงผลเป็น JSON (เหมาะสำหรับส่งต่อให้ GUI หรือ script)
        #[arg(long)]
        json: bool,
    },
    /// เปิดโหมด Interactive REPL (สามารถระบุ --mod และ --provider เริ่มต้นได้)
    Chat {
        /// ชื่อ mod เริ่มต้น (เช่น tutor, coder)
        #[arg(short = 'm', long = "mod")]
        mod_name: Option<String>,

        /// สลับ provider ชั่วคราวโดยไม่ต้องแก้ config.toml
        #[arg(long)]
        provider: Option<String>,
    },
    /// ตรวจสอบ SQL ว่าปลอดภัยแบบ read-only หรือไม่ (exit 0 = ผ่าน, non-zero = ถูกบล็อก)
    SqlCheck {
        /// คำสั่ง SQL ที่ต้องการตรวจสอบ
        sql: String,
    },
    /// ค้นหาข้อความใน repository ปัจจุบัน (เคารพ .gitignore)
    Search {
        /// คำที่ต้องการค้นหา
        query: String,

        /// จำนวนผลลัพธ์สูงสุด (ค่าเริ่มต้น 20)
        #[arg(long, default_value_t = 20)]
        max: usize,
    },
    /// บันทึกโน้ตความรู้ลงใน knowledge_dir ของ profile ปัจจุบัน
    Learn {
        /// หัวข้อของโน้ต
        title: String,

        /// เนื้อหาของโน้ต
        content: String,

        /// แท็กเพิ่มเติม (ระบุซ้ำได้ เช่น --tag rust --tag memory)
        #[arg(short = 't', long = "tag")]
        tags: Vec<String>,
    },
    /// Sync the profile's knowledge: refresh index.md, (re)index changed files, drop
    /// deleted ones, and embed with Ollama when it is running (keyword-only otherwise)
    RagIndex,
    /// ค้นหาความรู้จากดัชนี SQLite FTS5 RAG ของ profile ปัจจุบัน
    RagSearch {
        /// คำค้นหา
        query: String,

        /// จำนวนผลลัพธ์สูงสุด (ค่าเริ่มต้น 5)
        #[arg(long, default_value_t = 5)]
        limit: usize,
    },
    /// รันคำสั่ง SQL แบบ read-only บนไฟล์ SQLite (ผ่าน AST guard ก่อนรันเสมอ)
    SqlRun {
        /// พาธไปยังไฟล์ฐานข้อมูล SQLite
        db_path: String,

        /// คำสั่ง SQL แบบ read-only
        sql: String,

        /// จำนวนแถวสูงสุดที่แสดงผล (ค่าเริ่มต้น 50)
        #[arg(long, default_value_t = 50)]
        max_rows: usize,
    },
    /// สรุปเนื้อหาจากไฟล์หรือ URL พร้อมอ้างอิงเลข [1], [2]
    Summarize {
        /// พาธไฟล์ในเครื่อง หรือ URL (http:// / https://)
        source: String,

        /// คำถามหรือหัวข้อที่ต้องการให้สรุป
        #[arg(short = 'q', long)]
        question: Option<String>,

        /// สลับ provider ชั่วคราวโดยไม่ต้องแก้ config.toml
        #[arg(long)]
        provider: Option<String>,

        /// แสดง citation prompt โดยไม่เรียก LLM
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Subcommand, Debug)]
pub enum ModAction {
    /// แสดง mod ทั้งหมดพร้อมสถานะ (source, enabled, profiles)
    List {
        /// แสดงผลเป็น JSON
        #[arg(long)]
        json: bool,
    },
    /// link โฟลเดอร์ mod ภายนอกเพื่อพัฒนา (ไม่ copy ไฟล์ แก้แล้วเห็นผลทันที)
    Link {
        /// พาธโฟลเดอร์ที่มี omegaz-mod.toml (หรือ mod.toml)
        path: std::path::PathBuf,

        /// จำกัดให้ใช้ได้เฉพาะ profile เหล่านี้ (เช่น --only personal,study)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,
    },
    /// ยกเลิก link (ไม่ลบไฟล์ต้นทาง)
    Unlink {
        /// id หรือ name ของ mod
        id: String,
    },
    /// เปิดใช้ mod (และกำหนด profile ที่อนุญาตได้)
    Enable {
        /// id หรือ name ของ mod
        id: String,

        /// อนุญาตเฉพาะ profile เหล่านี้ (เช่น --only personal,study)
        #[arg(long, value_delimiter = ',', conflicts_with = "all_profiles")]
        only: Vec<String>,

        /// อนุญาตทุก profile (ล้างข้อจำกัดเดิม)
        #[arg(long)]
        all_profiles: bool,
    },
    /// ปิด mod (ไม่ลบไฟล์)
    Disable {
        /// id หรือ name ของ mod
        id: String,
    },
    /// ติดตั้ง (หรืออัปเดต) mod จาก git: owner/repo[/subdir][@ref]
    Install {
        /// เช่น kpv/omegaz-sql, kpv/omegaz-sql/mods/pg@v1.2.0
        source: String,

        /// pin branch / tag / commit
        #[arg(long = "ref")]
        git_ref: Option<String>,

        /// อนุญาตเฉพาะ profile เหล่านี้ (เช่น --only personal,study)
        #[arg(long, value_delimiter = ',')]
        only: Vec<String>,

        /// ข้ามหน้ายืนยัน (ใช้ใน script — อ่านโค้ดของ mod ก่อนเสมอ)
        #[arg(short, long)]
        yes: bool,
    },
    /// ค้นหา mod บน GitHub (repo ที่ติด topic `omegaz-mod`)
    Search {
        /// คำค้น (ว่าง = แสดงทั้งหมด)
        query: Option<String>,

        /// เรียงตาม: stars, updated, relevance
        #[arg(long, default_value = "stars")]
        sort: String,

        /// จำนวน repo สูงสุดที่อ่าน manifest (ค่าเริ่มต้น 10)
        #[arg(long, default_value_t = 10)]
        limit: usize,

        /// ไม่ใช้ cache (ดึงใหม่จาก GitHub)
        #[arg(long)]
        refresh: bool,

        /// แสดงผลเป็น JSON
        #[arg(long)]
        json: bool,
    },
    /// ถอนการติดตั้ง mod ที่ติดตั้งจาก git (อ้างด้วย id หรือ owner/repo[/subdir])
    Uninstall { id: String },
    /// อนุญาตให้ tool ของ mod จาก git รันได้โดยไม่ต้องถามทุกครั้ง
    Trust {
        /// id หรือ name ของ mod
        id: String,
        /// ชื่อ tool
        tool: String,
    },
    /// เพิกถอน trust — tool จะกลับไปต้องขออนุมัติทุกครั้ง
    Untrust {
        /// id หรือ name ของ mod
        id: String,
        /// ชื่อ tool
        tool: String,
    },
}
