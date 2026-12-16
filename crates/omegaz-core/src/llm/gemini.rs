use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::{LlmProvider, LlmResponse, Message, Role, Usage};

const DEFAULT_GEMINI_MODEL: &str = "gemini-2.5-flash";

pub struct GeminiProvider {
    client: Client,
    api_key: String,
    model: String,
}

impl GeminiProvider {
    pub fn new(api_key: String, model: String) -> Self {
        let trimmed = model.trim();
        let resolved_model = if trimmed.is_empty() || trimmed == "auto" {
            DEFAULT_GEMINI_MODEL.to_string()
        } else {
            trimmed.to_string()
        };
        Self {
            client: Client::new(),
            api_key,
            model: resolved_model,
        }
    }
}

// --- Structs สำหรับแปลง Request / Response เป็น JSON ของ Gemini API ---

#[derive(Serialize)]
struct GeminiRequest<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<GeminiContent<'a>>,
    contents: Vec<GeminiContent<'a>>,
}

#[derive(Serialize)]
struct GeminiContent<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    role: Option<&'a str>,
    parts: Vec<GeminiPart<'a>>,
}

#[derive(Serialize)]
struct GeminiPart<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none", rename = "inline_data")]
    inline_data: Option<GeminiInlineData<'a>>,
}

#[derive(Serialize)]
struct GeminiInlineData<'a> {
    mime_type: &'a str,
    data: &'a str,
}

#[derive(Deserialize)]
struct GeminiResponse {
    #[serde(default)]
    candidates: Vec<GeminiCandidate>,
    #[serde(rename = "usageMetadata")]
    usage_metadata: Option<GeminiUsageMetadata>,
}

#[derive(Deserialize)]
struct GeminiCandidate {
    content: Option<GeminiResponseContent>,
}

#[derive(Deserialize)]
struct GeminiResponseContent {
    #[serde(default)]
    parts: Vec<GeminiResponsePart>,
}

#[derive(Deserialize)]
struct GeminiResponsePart {
    text: Option<String>,
}

#[derive(Deserialize)]
struct GeminiUsageMetadata {
    #[serde(rename = "promptTokenCount", default)]
    prompt_token_count: u32,
    #[serde(rename = "candidatesTokenCount", default)]
    candidates_token_count: u32,
    #[serde(rename = "cachedContentTokenCount", default)]
    cached_content_token_count: u32,
}

#[async_trait]
impl LlmProvider for GeminiProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        let url = format!(
            "https://generativelanguage.googleapis.com/v1beta/models/{}:generateContent",
            self.model
        );

        let system_instruction = if system_prompt.trim().is_empty() {
            None
        } else {
            Some(GeminiContent {
                role: None,
                parts: vec![GeminiPart {
                    text: Some(system_prompt),
                    inline_data: None,
                }],
            })
        };

        // ยืมข้อความ (&str) จาก messages โดยตรง ไม่ต้อง clone String!
        let contents: Vec<GeminiContent<'_>> = messages
            .iter()
            .map(|msg| {
                let mut parts = Vec::new();
                if !msg.content.is_empty() || msg.images.is_empty() {
                    parts.push(GeminiPart {
                        text: Some(msg.content.as_str()),
                        inline_data: None,
                    });
                }
                if matches!(msg.role, Role::User) {
                    for img in &msg.images {
                        parts.push(GeminiPart {
                            text: None,
                            inline_data: Some(GeminiInlineData {
                                mime_type: img.media_type.as_str(),
                                data: img.data_base64.as_str(),
                            }),
                        });
                    }
                }
                GeminiContent {
                    role: Some(match msg.role {
                        Role::User => "user",
                        Role::Assistant => "model",
                    }),
                    parts,
                }
            })
            .collect();

        let body = GeminiRequest {
            system_instruction,
            contents,
        };

        let response = self
            .client
            .post(&url)
            .header("x-goog-api-key", &self.api_key)
            .json(&body)
            .send()
            .await
            .context("ส่ง HTTP request ไปหา Gemini API ไม่สำเร็จ")?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("Gemini API ตอบกลับ error ({status}): {err_text}");
        }

        let parsed: GeminiResponse = response
            .json()
            .await
            .context("แปลง JSON response จาก Gemini ไม่สำเร็จ")?;

        let text = parsed
            .candidates
            .into_iter()
            .next()
            .and_then(|c| c.content)
            .map(|c| {
                c.parts
                    .into_iter()
                    .filter_map(|p| p.text)
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();

        let usage = parsed.usage_metadata.map(|u| Usage {
            prompt_tokens: u.prompt_token_count,
            output_tokens: u.candidates_token_count,
            cached_tokens: u.cached_content_token_count,
        });

        Ok(LlmResponse { text, usage })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_empty_or_auto_model_to_gemini_2_5_flash() {
        let p_auto = GeminiProvider::new("key".into(), "auto".into());
        assert_eq!(p_auto.model, "gemini-2.5-flash");

        let p_empty = GeminiProvider::new("key".into(), "".into());
        assert_eq!(p_empty.model, "gemini-2.5-flash");

        let p_blank = GeminiProvider::new("key".into(), "   ".into());
        assert_eq!(p_blank.model, "gemini-2.5-flash");

        let p_explicit = GeminiProvider::new("key".into(), "gemini-2.5-pro".into());
        assert_eq!(p_explicit.model, "gemini-2.5-pro");
    }

    #[test]
    fn gemini_part_serializes_inline_image_data() {
        let part = GeminiPart {
            text: None,
            inline_data: Some(GeminiInlineData {
                mime_type: "image/png",
                data: "QUJD",
            }),
        };
        let json = serde_json::to_value(&part).unwrap();
        assert_eq!(json["inline_data"]["mime_type"], "image/png");
        assert_eq!(json["inline_data"]["data"], "QUJD");
        assert!(json.get("text").is_none());
    }
}
