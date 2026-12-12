use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;
use tokio::process::Command;
use tokio::task::JoinSet;
use tokio::time::timeout;

/// ข้อมูลสเปกของ Provider CLI ที่ omegaZ รู้จัก (เก็บเป็น static slice ไม่ allocate heap)
#[derive(Debug, Clone, Copy)]
pub struct CliProviderSpec {
    pub id: &'static str,
    pub display_name: &'static str,
    pub binary: &'static str,
    pub version_args: &'static [&'static str],
    pub wired_in_omegaz: bool,
}

pub const KNOWN_CLI_PROVIDERS: &[CliProviderSpec] = &[
    CliProviderSpec {
        id: "agy-cli",
        display_name: "Antigravity CLI",
        binary: "agy",
        version_args: &["--version"],
        wired_in_omegaz: true,
    },
    CliProviderSpec {
        id: "claude-code",
        display_name: "Claude Code",
        binary: "claude",
        version_args: &["--version"],
        wired_in_omegaz: true,
    },
    CliProviderSpec {
        id: "opencode",
        display_name: "OpenCode",
        binary: "opencode",
        version_args: &["--version"],
        wired_in_omegaz: true,
    },
    CliProviderSpec {
        id: "gemini-cli",
        display_name: "Gemini CLI",
        binary: "gemini",
        version_args: &["--version"],
        wired_in_omegaz: true,
    },
    CliProviderSpec {
        id: "codex-cli",
        display_name: "Codex CLI",
        binary: "codex",
        version_args: &["--version"],
        wired_in_omegaz: false,
    },
    CliProviderSpec {
        id: "ollama",
        display_name: "Ollama (Local)",
        binary: "ollama",
        version_args: &["--version"],
        wired_in_omegaz: true,
    },
];

/// ผลการสแกน Provider CLI 1 ตัวบนเครื่องผู้ใช้ (Serialize เป็น JSON ได้เพื่อส่งให้ GUI อนาคต)
#[derive(Debug, Clone, Serialize)]
pub struct DetectedCliProvider {
    pub id: String,
    pub display_name: String,
    pub binary: String,
    pub installed: bool,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    pub wired_in_omegaz: bool,
}

/// ค้นหาไฟล์ executable ใน PATH โดยไม่ต้องพึ่งคำสั่ง `which` ภายนอก
pub fn find_in_path(binary: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;

    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(binary);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
    }

    None
}

fn is_executable_file(path: &std::path::Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// ดึงบรรทัด version ที่สะอาดที่สุดจาก stdout/stderr
fn extract_version_line(stdout: &str, stderr: &str) -> Option<String> {
    for source in [stdout, stderr] {
        for line in source.lines().rev() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && !trimmed.starts_with("Warning: could not connect") {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

async fn probe_single(spec: CliProviderSpec) -> DetectedCliProvider {
    let path = find_in_path(spec.binary);

    let version = if let Some(ref bin_path) = path {
        let fut = Command::new(bin_path).args(spec.version_args).output();
        match timeout(Duration::from_secs(3), fut).await {
            Ok(Ok(output)) => {
                let stdout = String::from_utf8_lossy(&output.stdout);
                let stderr = String::from_utf8_lossy(&output.stderr);
                if output.status.success() {
                    extract_version_line(&stdout, &stderr)
                } else {
                    None
                }
            }
            _ => None,
        }
    } else {
        None
    };

    DetectedCliProvider {
        id: spec.id.to_string(),
        display_name: spec.display_name.to_string(),
        binary: spec.binary.to_string(),
        installed: path.is_some(),
        path,
        version,
        wired_in_omegaz: spec.wired_in_omegaz,
    }
}

/// สแกน Provider CLI ทั้งหมดพร้อมกันแบบขนาน (Concurrent) ด้วย tokio::task::JoinSet
pub async fn detect_all_cli_providers() -> Vec<DetectedCliProvider> {
    let mut set = JoinSet::new();

    for (idx, &spec) in KNOWN_CLI_PROVIDERS.iter().enumerate() {
        set.spawn(async move { (idx, probe_single(spec).await) });
    }

    let mut results = Vec::with_capacity(KNOWN_CLI_PROVIDERS.len());
    while let Some(joined) = set.join_next().await {
        if let Ok(item) = joined {
            results.push(item);
        }
    }

    // เรียงลำดับกลับให้ตรงกับ KNOWN_CLI_PROVIDERS เสมอ
    results.sort_by_key(|(idx, _)| *idx);
    results.into_iter().map(|(_, item)| item).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_clean_version_from_stdout() {
        assert_eq!(
            extract_version_line("1.5.29\n", ""),
            Some("1.5.29".to_string())
        );
        assert_eq!(
            extract_version_line("2.1.332 (Claude Code)\n", ""),
            Some("2.1.332 (Claude Code)".to_string())
        );
    }

    #[test]
    fn skips_ollama_connection_warning() {
        let out = "Warning: could not connect to a running Ollama instance\nWarning: client version is 0.40.8\n";
        assert_eq!(
            extract_version_line(out, ""),
            Some("Warning: client version is 0.40.8".to_string())
        );
    }
}
