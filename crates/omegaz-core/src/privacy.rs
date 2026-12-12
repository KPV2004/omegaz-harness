use anyhow::{Result, bail};

use crate::config::PrivacyLevel;

/// Default allowlist of local / user-controlled providers when `PrivacyLevel::Strict`
/// is active and no explicit `allowed_providers` list is configured.
pub const DEFAULT_STRICT_PROVIDERS: &[&str] =
    &["ollama", "agy-cli", "claude-code", "gemini-cli", "opencode"];

/// Prefix-based secret token patterns (ordered longest-prefix first so `sk-ant-`
/// matches before `sk-`).
const SECRET_PREFIXES: &[&str] = &["sk-ant-", "sk-", "AIza", "ghp_", "gho_", "xoxb-"];

/// Minimum length of the token suffix following a known secret prefix.
const MIN_PREFIX_SUFFIX_LEN: usize = 12;

/// Key names for `key=value` secret patterns (matched case-insensitively).
const SECRET_KEYS: &[&str] = &["api_key", "password", "token"];

/// Verify that `provider` is permitted under the given `PrivacyLevel`.
///
/// - `PrivacyLevel::Standard`: always allowed.
/// - `PrivacyLevel::Strict`: requires `provider` to be in `allowed_providers` if non-empty,
///   otherwise in [`DEFAULT_STRICT_PROVIDERS`].
pub fn check_provider_allowed(
    privacy: &PrivacyLevel,
    provider: &str,
    allowed_providers: &[String],
) -> Result<()> {
    match privacy {
        PrivacyLevel::Standard => Ok(()),
        PrivacyLevel::Strict => {
            let is_allowed = if allowed_providers.is_empty() {
                DEFAULT_STRICT_PROVIDERS.contains(&provider)
            } else {
                allowed_providers.iter().any(|p| p == provider)
            };

            if is_allowed {
                Ok(())
            } else {
                let allowed_desc = if allowed_providers.is_empty() {
                    DEFAULT_STRICT_PROVIDERS.join(", ")
                } else {
                    allowed_providers.join(", ")
                };
                bail!(
                    "Provider '{provider}' is blocked by strict privacy policy (allowed providers: {allowed_desc})"
                );
            }
        }
    }
}

/// Redact common secrets (API keys, Bearer tokens, and `api_key=` / `password=` / `token=` values)
/// from `text`.
///
/// Returns `(redacted_text, redaction_count)`.
pub fn redact_secrets(text: &str) -> (String, usize) {
    let bytes = text.as_bytes();
    let len = bytes.len();
    let mut out = String::with_capacity(len);
    let mut count = 0usize;
    let mut i = 0usize;

    while i < len {
        // 1. Check `Bearer <token>` (case-insensitive) at a word boundary.
        if is_word_boundary_before(bytes, i) {
            if let Some((end, replacement)) = try_match_bearer(text, i) {
                out.push_str(&replacement);
                count += 1;
                i = end;
                continue;
            }
        }

        // 2. Check `key=value` patterns (`api_key`, `password`, `token`, case-insensitive).
        if is_key_boundary_before(bytes, i) {
            if let Some((end, replacement)) = try_match_key_value(text, i) {
                out.push_str(&replacement);
                count += 1;
                i = end;
                continue;
            }
        }

        // 3. Check known secret token prefixes (`sk-ant-`, `sk-`, `AIza`, `ghp_`, `gho_`, `xoxb-`).
        if is_word_boundary_before(bytes, i) {
            if let Some(end) = try_match_prefixed_token(text, i) {
                out.push_str("[REDACTED]");
                count += 1;
                i = end;
                continue;
            }
        }

        // Advance by one full UTF-8 scalar value.
        let ch = text[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    (out, count)
}

fn is_word_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !(prev.is_ascii_alphanumeric() || prev == b'_')
}

/// For `key=value`, allow an underscore immediately before the key (e.g. `OPENAI_API_KEY=...`)
/// as well as any non-alphanumeric boundary, while avoiding mid-word matches like `myapikey=`.
fn is_key_boundary_before(bytes: &[u8], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    let prev = bytes[idx - 1];
    !prev.is_ascii_alphanumeric()
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')
}

fn try_match_prefixed_token(text: &str, start: usize) -> Option<usize> {
    let rest = &text[start..];
    for prefix in SECRET_PREFIXES {
        if rest.starts_with(prefix) {
            let suffix_start = start + prefix.len();
            let bytes = text.as_bytes();
            let mut end = suffix_start;
            while end < bytes.len() && is_token_char(bytes[end]) {
                end += 1;
            }
            // Do not swallow trailing sentence punctuation `.`.
            while end > suffix_start && bytes[end - 1] == b'.' {
                end -= 1;
            }
            if end - suffix_start >= MIN_PREFIX_SUFFIX_LEN {
                return Some(end);
            }
        }
    }
    None
}

fn try_match_bearer(text: &str, start: usize) -> Option<(usize, String)> {
    const BEARER: &str = "bearer";
    let rest = &text[start..];
    if rest.len() <= BEARER.len() {
        return None;
    }
    let head = rest.get(..BEARER.len())?;
    if !head.eq_ignore_ascii_case(BEARER) {
        return None;
    }

    let bytes = text.as_bytes();
    let mut pos = start + BEARER.len();
    let ws_start = pos;
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    if pos == ws_start || pos >= bytes.len() {
        return None;
    }

    let token_start = pos;
    while pos < bytes.len() && is_value_char(bytes[pos]) {
        pos += 1;
    }
    // Strip trailing sentence punctuation if present.
    while pos > token_start && matches!(bytes[pos - 1], b'.' | b',' | b';' | b')' | b']' | b'}') {
        pos -= 1;
    }

    if pos == token_start {
        return None;
    }

    let token = &text[token_start..pos];
    if token == "[REDACTED]" {
        return None;
    }

    let prefix = &text[start..token_start];
    Some((pos, format!("{prefix}[REDACTED]")))
}

fn try_match_key_value(text: &str, start: usize) -> Option<(usize, String)> {
    let rest = &text[start..];
    let bytes = text.as_bytes();

    for key in SECRET_KEYS {
        if rest.len() <= key.len() {
            continue;
        }
        let Some(head) = rest.get(..key.len()) else {
            continue;
        };
        if !head.eq_ignore_ascii_case(key) {
            continue;
        }

        let mut pos = start + key.len();
        // Optional horizontal whitespace before '='
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() || bytes[pos] != b'=' {
            continue;
        }
        pos += 1; // consume '='
        // Optional horizontal whitespace after '='
        while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
            pos += 1;
        }
        if pos >= bytes.len() {
            continue;
        }

        let prefix = &text[start..pos];

        // Handle quoted value (`"..."` or `'...'`).
        if matches!(bytes[pos], b'"' | b'\'') {
            let quote = bytes[pos];
            let val_start = pos + 1;
            let mut end = val_start;
            while end < bytes.len() && bytes[end] != quote && !matches!(bytes[end], b'\r' | b'\n') {
                end += 1;
            }
            if end > val_start && end < bytes.len() && bytes[end] == quote {
                let inner = &text[val_start..end];
                if inner == "[REDACTED]" {
                    return None;
                }
                let q = quote as char;
                return Some((end + 1, format!("{prefix}{q}[REDACTED]{q}")));
            }
            return None;
        }

        // Handle unquoted value.
        let val_start = pos;
        while pos < bytes.len() && is_value_char(bytes[pos]) && bytes[pos] != b'&' {
            pos += 1;
        }
        while pos > val_start && matches!(bytes[pos - 1], b'.' | b',' | b';' | b')' | b']' | b'}') {
            pos -= 1;
        }
        if pos == val_start {
            return None;
        }
        let val = &text[val_start..pos];
        if val == "[REDACTED]" {
            return None;
        }
        return Some((pos, format!("{prefix}[REDACTED]")));
    }

    None
}

fn is_value_char(b: u8) -> bool {
    !b.is_ascii_whitespace() && !matches!(b, b'"' | b'\'' | b'`' | b'<' | b'>' | b',' | b';')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_privacy_allows_any_provider() {
        assert!(check_provider_allowed(&PrivacyLevel::Standard, "gemini", &[]).is_ok());
        assert!(check_provider_allowed(&PrivacyLevel::Standard, "openai", &[]).is_ok());
        assert!(
            check_provider_allowed(
                &PrivacyLevel::Standard,
                "anthropic",
                &["ollama".to_string()]
            )
            .is_ok()
        );
    }

    #[test]
    fn strict_privacy_uses_default_allowlist_when_empty() {
        for allowed in DEFAULT_STRICT_PROVIDERS {
            assert!(
                check_provider_allowed(&PrivacyLevel::Strict, allowed, &[]).is_ok(),
                "expected '{allowed}' to be allowed in default strict allowlist"
            );
        }

        let err = check_provider_allowed(&PrivacyLevel::Strict, "gemini", &[]).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("gemini"),
            "error should name blocked provider: {msg}"
        );
        assert!(
            msg.to_lowercase().contains("strict"),
            "error should mention strict privacy policy: {msg}"
        );
    }

    #[test]
    fn strict_privacy_respects_custom_allowlist() {
        let allowlist = vec!["ollama".to_string(), "company-gateway".to_string()];
        assert!(check_provider_allowed(&PrivacyLevel::Strict, "ollama", &allowlist).is_ok());
        assert!(
            check_provider_allowed(&PrivacyLevel::Strict, "company-gateway", &allowlist).is_ok()
        );

        let err = check_provider_allowed(&PrivacyLevel::Strict, "agy-cli", &allowlist).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("agy-cli"));
        assert!(msg.contains("company-gateway"));
    }

    #[test]
    fn redacts_prefixed_api_keys() {
        let input = "keys: sk-ant-api03-1234567890abcdef, sk-proj1234567890ab, \
                     AIzaSyB1234567890abcd, ghp_1234567890abcdef, \
                     gho_abcdef1234567890, xoxb-123456789012-abcdef.";
        let (redacted, count) = redact_secrets(input);
        assert_eq!(count, 6);
        assert_eq!(
            redacted,
            "keys: [REDACTED], [REDACTED], [REDACTED], [REDACTED], [REDACTED], [REDACTED]."
        );
    }

    #[test]
    fn redacts_bearer_and_key_value_secrets() {
        let input = "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig\n\
                     API_KEY=super_secret_123\n\
                     password=\"my-secret-pass\"\n\
                     token=tok_987654321";
        let (redacted, count) = redact_secrets(input);
        assert_eq!(count, 4);
        assert!(redacted.contains("Authorization: Bearer [REDACTED]"));
        assert!(redacted.contains("API_KEY=[REDACTED]"));
        assert!(redacted.contains("password=\"[REDACTED]\""));
        assert!(redacted.contains("token=[REDACTED]"));
        assert!(!redacted.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!redacted.contains("super_secret_123"));
        assert!(!redacted.contains("my-secret-pass"));
        assert!(!redacted.contains("tok_987654321"));
    }

    #[test]
    fn preserves_normal_text_and_thai_utf8() {
        let input = "สวัสดีครับ disk-1234567890123456 และ sk-short ไม่ใช่ secret";
        let (redacted, count) = redact_secrets(input);
        assert_eq!(count, 0);
        assert_eq!(redacted, input);
    }
}
