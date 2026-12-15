//! User-picked / pasted attachments for Chat, Cowork and Research.
//!
//! Files are copied into `<profile>/attachments/` so they survive the picker, can be
//! re-read for every LLM call, and never point the model at an arbitrary path chosen by
//! the renderer. Only the id + metadata travel through the frontend; the backend always
//! resolves files inside the profile's own attachment folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

pub use omegaz_core::attachments::AttachmentDto;

use crate::commands::{load_config_or_default, resolve_profile_from_config};

pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;
pub const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
pub const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
/// How much text from attached text/PDF files is injected into a prompt.
pub const MAX_ATTACHMENT_TEXT_CHARS: usize = 20_000;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

pub fn profile_attachments_dir(home: &Path, profile: &str) -> Result<PathBuf, String> {
    let cfg = load_config_or_default(home)?;
    let (active_name, _) = resolve_profile_from_config(&cfg, profile)?;
    Ok(home.join("profiles").join(active_name).join("attachments"))
}

/// Reduce an arbitrary user file name to a safe final component (no traversal, no
/// control characters, bounded length).
fn safe_name(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut out = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-' | ' ') {
            out.push(ch);
        } else if !ch.is_control() {
            out.push('_');
        }
        if out.len() >= 120 {
            break;
        }
    }
    let out = out.trim().trim_start_matches('.').trim().to_string();
    if out.is_empty() {
        "attachment".to_string()
    } else {
        out
    }
}

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default()
}

fn canonical_image_mime(ext: &str) -> Option<&'static str> {
    match ext {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        _ => None,
    }
}

fn is_allowed_file_ext(ext: &str) -> bool {
    matches!(
        ext,
        "txt"
            | "md"
            | "markdown"
            | "rs"
            | "ts"
            | "tsx"
            | "js"
            | "jsx"
            | "json"
            | "yaml"
            | "yml"
            | "toml"
            | "csv"
            | "tsv"
            | "log"
            | "html"
            | "htm"
            | "css"
            | "scss"
            | "xml"
            | "pdf"
            | "py"
            | "sh"
            | "bash"
            | "zsh"
            | "sql"
            | "go"
            | "java"
            | "c"
            | "h"
            | "cpp"
            | "hpp"
            | "rb"
            | "php"
            | "swift"
            | "kt"
            | "gradle"
            | "ini"
            | "cfg"
            | "conf"
    )
}

fn decode_data_base64(raw: &str) -> Result<(String, Vec<u8>), String> {
    let trimmed = raw.trim();
    // Accept either raw base64 or a data URL (`data:image/png;base64,...`).
    if let Some((prefix, body)) = trimmed.split_once(',') {
        let mime = prefix
            .strip_prefix("data:")
            .and_then(|p| p.split(';').next())
            .unwrap_or("")
            .trim()
            .to_string();
        let bytes = STANDARD
            .decode(body.trim())
            .map_err(|e| format!("attachment data is not valid base64: {e}"))?;
        return Ok((mime, bytes));
    }
    let bytes = STANDARD
        .decode(trimmed)
        .map_err(|e| format!("attachment data is not valid base64: {e}"))?;
    Ok((String::new(), bytes))
}

/// Store a picked/pasted attachment for `profile`. `data_base64` may be raw base64 or a
/// full `data:<mime>;base64,...` URL.
pub fn save_attachment_in_home(
    home: &Path,
    profile: &str,
    name: &str,
    mime: &str,
    data_base64: &str,
) -> Result<AttachmentDto, String> {
    let dir = profile_attachments_dir(home, profile)?;
    fs::create_dir_all(&dir).map_err(|e| format!("failed to create attachment folder: {e}"))?;

    let (data_mime, bytes) = decode_data_base64(data_base64)?;
    let safe = safe_name(name);
    let ext = extension(&safe);
    let declared_mime = if !mime.trim().is_empty() {
        mime.trim().to_ascii_lowercase()
    } else {
        data_mime.to_ascii_lowercase()
    };

    let (kind, canonical_mime) = if let Some(image_mime) = canonical_image_mime(&ext) {
        ("image", image_mime.to_string())
    } else if declared_mime.starts_with("image/") && canonical_image_mime(&ext).is_none() {
        // A pasted image might arrive with a generic name like "image"; infer extension
        // from the declared/data mime when possible.
        let inferred_ext = match declared_mime.as_str() {
            "image/png" => "png",
            "image/jpeg" | "image/jpg" => "jpg",
            "image/webp" => "webp",
            "image/gif" => "gif",
            _ => "",
        };
        if !inferred_ext.is_empty() {
            let final_name = if ext.is_empty() {
                format!("{safe}.{inferred_ext}")
            } else {
                safe.clone()
            };
            let final_mime = canonical_image_mime(inferred_ext).unwrap_or("image/png");
            let id = unique_id(&final_name);
            let path = dir.join(&id);
            let max = MAX_IMAGE_BYTES;
            if bytes.len() as u64 > max {
                return Err(format!("image is too large ({} MB max)", max / 1024 / 1024));
            }
            fs::write(&path, &bytes).map_err(|e| format!("failed to save attachment: {e}"))?;
            return Ok(AttachmentDto {
                id,
                name: final_name,
                path: path.display().to_string(),
                mime: final_mime.to_string(),
                kind: "image".to_string(),
                size: bytes.len() as u64,
            });
        }
        return Err(format!("unsupported image type: {declared_mime}"));
    } else if is_allowed_file_ext(&ext) {
        let mime = if declared_mime.starts_with("text/")
            || declared_mime == "application/pdf"
            || declared_mime == "application/json"
            || declared_mime == "application/x-yaml"
        {
            declared_mime
        } else if ext == "pdf" {
            "application/pdf".to_string()
        } else if ext == "json" {
            "application/json".to_string()
        } else {
            "text/plain".to_string()
        };
        ("file", mime)
    } else {
        return Err(format!(
            "unsupported attachment type: {safe}. Supported: images (png/jpeg/webp/gif), text/code files and PDF."
        ));
    };

    if kind == "image" && bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(format!(
            "image is too large ({} MB max)",
            MAX_IMAGE_BYTES / 1024 / 1024
        ));
    }
    if kind == "file" && bytes.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "file is too large ({} MB max)",
            MAX_FILE_BYTES / 1024 / 1024
        ));
    }

    let id = unique_id(&safe);
    let path = dir.join(&id);
    fs::write(&path, &bytes).map_err(|e| format!("failed to save attachment: {e}"))?;
    Ok(AttachmentDto {
        id,
        name: safe,
        path: path.display().to_string(),
        mime: canonical_mime,
        kind: kind.to_string(),
        size: bytes.len() as u64,
    })
}

fn unique_id(safe_name: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("{nanos}-{seq}-{safe_name}")
}

/// Resolve an attachment DTO to its stored file, refusing anything outside the profile's
/// attachment directory (the frontend can only reference files it was given).
pub fn resolve_attachment_path(
    home: &Path,
    profile: &str,
    attachment: &AttachmentDto,
) -> Result<PathBuf, String> {
    let dir = profile_attachments_dir(home, profile)?;
    let id = if attachment.id.trim().is_empty() {
        Path::new(&attachment.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        attachment.id.clone()
    };
    if id.is_empty() || id.contains(['/', '\\']) || id.contains("..") {
        return Err("invalid attachment id".to_string());
    }
    let path = dir.join(&id);
    if !path.is_file() {
        return Err(format!("attachment '{}' was not found", attachment.name));
    }
    let real_dir = omegaz_core::platform::canonicalize_clean(&dir).map_err(err)?;
    let real_path = omegaz_core::platform::canonicalize_clean(&path).map_err(err)?;
    if !real_path.starts_with(&real_dir) {
        return Err("attachment path is outside the profile attachment folder".to_string());
    }
    Ok(path)
}

pub fn read_attachment_bytes(
    home: &Path,
    profile: &str,
    attachment: &AttachmentDto,
) -> Result<Vec<u8>, String> {
    let path = resolve_attachment_path(home, profile, attachment)?;
    fs::read(&path).map_err(|e| format!("failed to read attachment '{}': {e}", attachment.name))
}

pub fn read_attachment_base64(
    home: &Path,
    profile: &str,
    attachment: &AttachmentDto,
) -> Result<String, String> {
    Ok(STANDARD.encode(read_attachment_bytes(home, profile, attachment)?))
}

/// Extract readable text from a text/code/PDF attachment (bounded).
pub fn read_attachment_text(
    home: &Path,
    profile: &str,
    attachment: &AttachmentDto,
    max_chars: usize,
) -> Result<String, String> {
    let path = resolve_attachment_path(home, profile, attachment)?;
    let is_pdf = extension(&attachment.name) == "pdf";
    if is_pdf {
        let chunks = omegaz_core::research::chunk_any_local_file(&path, 2_000)
            .map_err(|e| format!("failed to read PDF '{}': {e:#}", attachment.name))?;
        let joined = chunks
            .into_iter()
            .map(|c| format!("[{}]\n{}", c.location, c.excerpt))
            .collect::<Vec<_>>()
            .join("\n\n");
        return Ok(truncate_chars(&joined, max_chars));
    }
    let bytes =
        fs::read(&path).map_err(|e| format!("failed to read '{}': {e}", attachment.name))?;
    if bytes.contains(&0) {
        return Err(format!("'{}' looks like a binary file", attachment.name));
    }
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(truncate_chars(&text, max_chars))
}

pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max_chars).collect();
    out.push_str("\n\n[attachment truncated]");
    out
}

/// Copy attachments into a directory (e.g. a Cowork sandbox's work folder), returning the
/// destination paths in the same order.
pub fn copy_attachments_into_dir(
    home: &Path,
    profile: &str,
    attachments: &[AttachmentDto],
    dest_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(dest_dir).map_err(|e| format!("failed to create attachment folder: {e}"))?;
    let mut out = Vec::with_capacity(attachments.len());
    for att in attachments {
        let src = resolve_attachment_path(home, profile, att)?;
        let name = safe_name(&att.name);
        let dest = dest_dir.join(&name);
        // Avoid collisions with a second attachment of the same name.
        let dest = if dest.exists() {
            dest_dir.join(format!("{}-{}", att.id, name))
        } else {
            dest
        };
        fs::copy(&src, &dest)
            .map_err(|e| format!("failed to copy attachment '{}': {e}", att.name))?;
        out.push(dest);
    }
    Ok(out)
}

/// Tauri command: store a file/image picked or pasted in the UI.
#[tauri::command]
pub fn save_attachment(
    profile: String,
    name: String,
    mime: String,
    data_base64: String,
) -> Result<AttachmentDto, String> {
    let home = omegaz_core::config::omegaz_home().map_err(|e| e.to_string())?;
    save_attachment_in_home(&home, &profile, &name, &mime, &data_base64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "omegaz-attachments-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn save_and_read_text_and_image_attachments() {
        let home = temp_home("save");
        let text_b64 = STANDARD.encode(b"hello from a file\n");
        let text = save_attachment_in_home(
            &home,
            "personal",
            "../notes/readme.txt",
            "text/plain",
            &text_b64,
        )
        .unwrap();
        assert_eq!(text.kind, "file");
        assert_eq!(text.name, "readme.txt");
        assert!(
            text.path.starts_with(
                home.join("profiles/personal/attachments")
                    .to_string_lossy()
                    .as_ref()
            )
        );
        assert_eq!(
            read_attachment_text(&home, "personal", &text, 1000).unwrap(),
            "hello from a file\n"
        );

        let image_b64 = format!(
            "data:image/png;base64,{}",
            STANDARD.encode([137u8, 80, 78, 71])
        );
        let image = save_attachment_in_home(&home, "personal", "image", "", &image_b64).unwrap();
        assert_eq!(image.kind, "image");
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.name, "image.png");
        assert_eq!(
            read_attachment_bytes(&home, "personal", &image).unwrap(),
            vec![137, 80, 78, 71]
        );
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn rejects_traversal_ids_and_unsupported_types() {
        let home = temp_home("reject");
        let bad = AttachmentDto {
            id: "../outside.txt".into(),
            name: "outside.txt".into(),
            path: "/etc/passwd".into(),
            mime: "text/plain".into(),
            kind: "file".into(),
            size: 1,
        };
        assert!(resolve_attachment_path(&home, "personal", &bad).is_err());
        let err =
            save_attachment_in_home(&home, "personal", "evil.exe", "", &STANDARD.encode(b"x"))
                .unwrap_err();
        assert!(err.contains("unsupported") || err.contains("not valid"));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn copies_attachments_into_destination() {
        let home = temp_home("copy");
        let att = save_attachment_in_home(
            &home,
            "personal",
            "notes.md",
            "text/markdown",
            &STANDARD.encode(b"# Notes"),
        )
        .unwrap();
        let dest = temp_home("dest");
        let copies = copy_attachments_into_dir(&home, "personal", &[att], &dest).unwrap();
        assert_eq!(copies.len(), 1);
        assert_eq!(fs::read_to_string(&copies[0]).unwrap(), "# Notes");
        let _ = fs::remove_dir_all(&home);
        let _ = fs::remove_dir_all(&dest);
    }
}
