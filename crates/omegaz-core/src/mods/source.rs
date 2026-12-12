//! แหล่งที่มาของ mod จาก git: `owner/repo[/subdir...][@ref]` แล้ว fetch ด้วย git CLI

use std::path::Path;
use std::process::Command;

use anyhow::{Context, Result, bail};

/// base URL เริ่มต้นของ shorthand `owner/repo`
pub const DEFAULT_GIT_BASE: &str = "https://github.com";
/// ตั้ง env นี้เพื่อชี้ไป git server อื่น (เช่น GitHub Enterprise / Gitea ภายในบริษัท)
pub const GIT_BASE_ENV: &str = "OMEGAZ_GIT_BASE";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModSourceSpec {
    pub owner: String,
    pub repo: String,
    /// โฟลเดอร์ย่อยใน repo (เช่น `mods/sql`) — `None` = root
    pub subdir: Option<String>,
    /// branch / tag / commit SHA — `None` = default branch
    pub git_ref: Option<String>,
    /// เช่น `https://github.com`
    pub base_url: String,
}

impl ModSourceSpec {
    /// แยก `owner/repo[/subdir...][@ref]` (รับ `https://github.com/` นำหน้าและ `.git` ต่อท้ายได้)
    ///
    /// `ref_flag` คือค่าจาก `--ref` ซึ่งห้ามขัดกับ `@ref`
    pub fn parse(input: &str, ref_flag: Option<&str>) -> Result<Self> {
        let base_url = std::env::var(GIT_BASE_ENV)
            .ok()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_GIT_BASE.to_string());
        Self::parse_with_base(input, ref_flag, &base_url)
    }

    pub fn parse_with_base(input: &str, ref_flag: Option<&str>, base_url: &str) -> Result<Self> {
        let mut rest = input.trim();
        for prefix in ["https://", "http://"] {
            rest = rest.strip_prefix(prefix).unwrap_or(rest);
        }
        rest = rest.strip_prefix("github.com/").unwrap_or(rest);

        let (path, at_ref) = match rest.rsplit_once('@') {
            Some((p, r)) => (p, Some(r.trim().to_string())),
            None => (rest, None),
        };
        let git_ref = match (at_ref, ref_flag.map(str::trim)) {
            (Some(a), Some(b)) if a != b => bail!("ระบุ ref ขัดกัน: '@{a}' กับ '--ref {b}'"),
            (Some(a), _) => Some(a),
            (None, b) => b.map(ToString::to_string),
        };
        if let Some(r) = &git_ref
            && (r.is_empty() || r.starts_with('-') || r.chars().any(char::is_whitespace))
        {
            bail!("ref '{r}' ไม่ถูกต้อง");
        }

        let segments: Vec<&str> = path.trim_matches('/').split('/').collect();
        if segments.len() < 2 {
            bail!("รูปแบบต้องเป็น owner/repo[/subdir][@ref] (ได้รับ '{input}')");
        }
        let owner = segments[0].to_string();
        let repo = segments[1].trim_end_matches(".git").to_string();
        for (label, part) in [("owner", &owner), ("repo", &repo)] {
            if !is_safe_name(part) {
                bail!("{label} '{part}' ไม่ถูกต้อง");
            }
        }
        let sub: Vec<&str> = segments[2..].to_vec();
        for seg in &sub {
            if seg.is_empty() || *seg == "." || *seg == ".." || *seg == ".git" {
                bail!("subdir '{}' ไม่ถูกต้อง", sub.join("/"));
            }
        }
        let subdir = (!sub.is_empty()).then(|| sub.join("/"));

        Ok(Self {
            owner,
            repo,
            subdir,
            git_ref,
            base_url: base_url.trim_end_matches('/').to_string(),
        })
    }

    /// `owner/repo`
    pub fn repo_slug(&self) -> String {
        format!("{}/{}", self.owner, self.repo)
    }

    /// `owner/repo[/subdir]` — ใช้เทียบว่าเป็น mod ตัวเดียวกันหรือไม่
    pub fn location(&self) -> String {
        match &self.subdir {
            Some(s) => format!("{}/{s}", self.repo_slug()),
            None => self.repo_slug(),
        }
    }

    pub fn clone_url(&self) -> String {
        format!("{}/{}/{}", self.base_url, self.owner, self.repo)
    }
}

impl std::fmt::Display for ModSourceSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.location())?;
        if let Some(r) = &self.git_ref {
            write!(f, "@{r}")?;
        }
        Ok(())
    }
}

fn is_safe_name(s: &str) -> bool {
    !s.is_empty()
        && !s.starts_with('.')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// fetch แบบ shallow (depth 1) ลง `dest` ที่ ref ที่ขอ แล้วคืน commit SHA ที่ได้
pub fn fetch(spec: &ModSourceSpec, dest: &Path) -> Result<String> {
    std::fs::create_dir_all(dest)
        .with_context(|| format!("สร้างโฟลเดอร์ {} ไม่ได้", dest.display()))?;
    git(dest, &["init", "--quiet"])?;
    let target = spec.git_ref.as_deref().unwrap_or("HEAD");
    git(
        dest,
        &[
            "fetch",
            "--quiet",
            "--depth",
            "1",
            "--no-tags",
            &spec.clone_url(),
            target,
        ],
    )
    .with_context(|| format!("ดึง {} จาก {} ไม่สำเร็จ", target, spec.clone_url()))?;
    git(
        dest,
        &[
            "-c",
            "advice.detachedHead=false",
            "checkout",
            "--quiet",
            "--detach",
            "FETCH_HEAD",
        ],
    )?;
    let commit = git(dest, &["rev-parse", "HEAD"])?;
    Ok(commit.trim().to_string())
}

fn git(cwd: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        // ห้าม git ถามรหัสผ่านแล้วค้าง (repo private / ไม่มีอยู่จริง)
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .context("เรียก git ไม่ได้ — ติดตั้ง git แล้วหรือยัง?")?;
    if !output.status.success() {
        bail!(
            "git {} ล้มเหลว: {}",
            args.first().copied().unwrap_or_default(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://github.com";

    #[test]
    fn parses_shorthand_subdir_and_ref() {
        let s =
            ModSourceSpec::parse_with_base("kpv/omegaz-sql/mods/pg@v1.2.0", None, BASE).unwrap();
        assert_eq!(s.owner, "kpv");
        assert_eq!(s.repo, "omegaz-sql");
        assert_eq!(s.subdir.as_deref(), Some("mods/pg"));
        assert_eq!(s.git_ref.as_deref(), Some("v1.2.0"));
        assert_eq!(s.clone_url(), "https://github.com/kpv/omegaz-sql");
        assert_eq!(s.to_string(), "kpv/omegaz-sql/mods/pg@v1.2.0");
    }

    #[test]
    fn accepts_full_url_and_dot_git() {
        let s = ModSourceSpec::parse_with_base("https://github.com/kpv/x.git", Some("main"), BASE)
            .unwrap();
        assert_eq!(s.repo, "x");
        assert_eq!(s.subdir, None);
        assert_eq!(s.git_ref.as_deref(), Some("main"));
    }

    #[test]
    fn rejects_bad_input() {
        for bad in [
            "kpv",
            "kpv/",
            "../x/y",
            "kpv/x/../../etc",
            "kpv/x/.git",
            "kpv/x@",
            "kpv/x@-o",
        ] {
            assert!(
                ModSourceSpec::parse_with_base(bad, None, BASE).is_err(),
                "should reject {bad}"
            );
        }
        assert!(ModSourceSpec::parse_with_base("kpv/x@a", Some("b"), BASE).is_err());
        assert!(ModSourceSpec::parse_with_base("kpv/x@a", Some("a"), BASE).is_ok());
    }

    #[test]
    fn custom_base_url() {
        let s = ModSourceSpec::parse_with_base("corp/tools", None, "https://git.corp/").unwrap();
        assert_eq!(s.clone_url(), "https://git.corp/corp/tools");
    }
}
