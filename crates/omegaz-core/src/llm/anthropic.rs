use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::{LlmProvider, LlmResponse, Message, Role, Usage};

const ANTHROPIC_API_URL: &str = "https://api.anthropic.com/v1/messages";
const ANTHROPIC_VERSION: &str = "2023-06-01";
const DEFAULT_ANTHROPIC_MODEL: &str = "claude-sonnet-4-5";
const DEFAULT_MAX_TOKENS: u32 = 4096;

pub struct AnthropicProvider {
    client: Client,
    api_key: String,
    model: String,
    max_tokens: u32,
}

impl AnthropicProvider {
    pub fn new(api_key: String, model: String) -> Self {
        let resolved_model = if model.trim().is_empty() || model == "auto" {
            DEFAULT_ANTHROPIC_MODEL.to_string()
        } else {
            model
        };
        Self {
            client: Client::new(),
            api_key,
            model: resolved_model,
            max_tokens: DEFAULT_MAX_TOKENS,
        }
    }

    fn build_request<'a>(
        &'a self,
        system_prompt: &'a str,
        messages: &'a [Message],
        stream: bool,
    ) -> AnthropicRequest<'a> {
        let system = if system_prompt.trim().is_empty() {
            None
        } else {
            Some(vec![AnthropicSystemBlock {
                block_type: "text",
                text: system_prompt,
                cache_control: AnthropicCacheControl {
                    cache_type: "ephemeral",
                },
            }])
        };

        let req_messages = messages
            .iter()
            .map(|msg| {
                let content = if msg.images.is_empty() || matches!(msg.role, Role::Assistant) {
                    AnthropicContent::Text(msg.content.as_str())
                } else {
                    let mut blocks = Vec::new();
                    if !msg.content.is_empty() {
                        blocks.push(AnthropicContentBlockIn::Text {
                            text: msg.content.as_str(),
                        });
                    }
                    for img in &msg.images {
                        blocks.push(AnthropicContentBlockIn::Image {
                            source: AnthropicImageSource {
                                source_type: "base64",
                                media_type: img.media_type.as_str(),
                                data: img.data_base64.as_str(),
                            },
                        });
                    }
                    AnthropicContent::Blocks(blocks)
                };
                AnthropicMessage {
                    role: match msg.role {
                        Role::User => "user",
                        Role::Assistant => "assistant",
                    },
                    content,
                }
            })
            .collect();

        AnthropicRequest {
            model: &self.model,
            max_tokens: self.max_tokens,
            system,
            messages: req_messages,
            stream,
        }
    }
}

#[derive(Serialize)]
struct AnthropicRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<Vec<AnthropicSystemBlock<'a>>>,
    messages: Vec<AnthropicMessage<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
}

#[derive(Serialize)]
struct AnthropicSystemBlock<'a> {
    #[serde(rename = "type")]
    block_type: &'static str,
    text: &'a str,
    cache_control: AnthropicCacheControl,
}

#[derive(Serialize)]
struct AnthropicCacheControl {
    #[serde(rename = "type")]
    cache_type: &'static str,
}

#[derive(Serialize)]
struct AnthropicMessage<'a> {
    role: &'a str,
    content: AnthropicContent<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum AnthropicContent<'a> {
    Text(&'a str),
    Blocks(Vec<AnthropicContentBlockIn<'a>>),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum AnthropicContentBlockIn<'a> {
    Text { text: &'a str },
    Image { source: AnthropicImageSource<'a> },
}

#[derive(Serialize)]
struct AnthropicImageSource<'a> {
    #[serde(rename = "type")]
    source_type: &'static str,
    media_type: &'a str,
    data: &'a str,
}

#[derive(Deserialize)]
struct AnthropicResponse {
    #[serde(default)]
    content: Vec<AnthropicContentBlock>,
    usage: Option<AnthropicUsage>,
}

#[derive(Deserialize)]
struct AnthropicContentBlock {
    #[serde(rename = "type", default)]
    block_type: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize, Default)]
struct AnthropicUsage {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
    #[serde(default)]
    cache_read_input_tokens: u32,
    #[serde(default)]
    cache_creation_input_tokens: u32,
}

impl From<AnthropicUsage> for Usage {
    fn from(u: AnthropicUsage) -> Self {
        Self {
            prompt_tokens: u
                .input_tokens
                .saturating_add(u.cache_read_input_tokens)
                .saturating_add(u.cache_creation_input_tokens),
            output_tokens: u.output_tokens,
            cached_tokens: u.cache_read_input_tokens,
        }
    }
}

#[derive(Deserialize)]
struct AnthropicSseEvent {
    #[serde(rename = "type", default)]
    event_type: String,
    #[serde(default)]
    delta: Option<AnthropicSseDelta>,
    #[serde(default)]
    message: Option<AnthropicSseMessage>,
    #[serde(default)]
    usage: Option<AnthropicUsage>,
    #[serde(default)]
    error: Option<AnthropicSseError>,
}

#[derive(Deserialize)]
struct AnthropicSseDelta {
    #[serde(rename = "type", default)]
    delta_type: String,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
struct AnthropicSseMessage {
    #[serde(default)]
    usage: Option<AnthropicUsage>,
}

#[derive(Deserialize)]
struct AnthropicSseError {
    #[serde(default)]
    message: String,
}

#[async_trait]
impl LlmProvider for AnthropicProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        let body = self.build_request(system_prompt, messages, false);

        let response = self
            .client
            .post(ANTHROPIC_API_URL)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body)
            .send()
            .await
            .context("ส่ง HTTP request ไปหา Anthropic API ไม่สำเร็จ")?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("Anthropic API ตอบกลับ error ({status}): {err_text}");
        }

        let parsed: AnthropicResponse = response
            .json()
            .await
            .context("แปลง JSON response จาก Anthropic ไม่สำเร็จ")?;

        let text = parsed
            .content
            .into_iter()
            .filter(|b| b.block_type == "text")
            .filter_map(|b| b.text)
            .collect::<Vec<_>>()
            .join("");

        let usage = parsed.usage.map(Usage::from);

        Ok(LlmResponse { text, usage })
    }

    async fn chat_stream(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    ) -> Result<LlmResponse> {
        let body = self.build_request(system_prompt, messages, true);

        let response = self
            .client
            .post(ANTHROPIC_API_URL)
            .header("x-api-key", &self.api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&body)
            .send()
            .await
            .context("ส่ง streaming HTTP request ไปหา Anthropic API ไม่สำเร็จ")?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("Anthropic API ตอบกลับ error ({status}): {err_text}");
        }

        let mut stream = response.bytes_stream().eventsource();
        let mut full_text = String::new();
        let mut usage: Option<Usage> = None;

        while let Some(event_res) = stream.next().await {
            let event = event_res.context("อ่าน SSE stream จาก Anthropic ไม่สำเร็จ")?;
            let data = event.data.trim();
            if data.is_empty() {
                continue;
            }

            let parsed: AnthropicSseEvent = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) => continue,
            };

            match parsed.event_type.as_str() {
                "message_start" => {
                    if let Some(msg) = parsed.message {
                        if let Some(u) = msg.usage {
                            usage = Some(Usage::from(u));
                        }
                    }
                }
                "content_block_delta" => {
                    if let Some(delta) = parsed.delta {
                        if delta.delta_type == "text_delta" {
                            if let Some(text) = delta.text {
                                if !text.is_empty() {
                                    on_chunk(&text);
                                    full_text.push_str(&text);
                                }
                            }
                        }
                    }
                }
                "message_delta" => {
                    if let Some(u) = parsed.usage {
                        if let Some(ref mut existing) = usage {
                            if u.output_tokens > 0 {
                                existing.output_tokens = u.output_tokens;
                            }
                        } else {
                            usage = Some(Usage::from(u));
                        }
                    }
                }
                "error" => {
                    let msg = parsed
                        .error
                        .map(|e| e.message)
                        .unwrap_or_else(|| "unknown streaming error".to_string());
                    bail!("Anthropic streaming error: {msg}");
                }
                _ => {}
            }
        }

        Ok(LlmResponse {
            text: full_text,
            usage,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_payload_includes_image_block() {
        let provider = AnthropicProvider::new("test-key".into(), "auto".into());
        let messages = vec![Message {
            role: Role::User,
            content: "describe".into(),
            images: vec![super::super::MessageImage {
                media_type: "image/jpeg".into(),
                data_base64: "QUJD".into(),
            }],
        }];
        let req = provider.build_request("", &messages, false);
        let json = serde_json::to_value(&req).unwrap();
        let blocks = &json["messages"][0]["content"];
        assert_eq!(blocks[0]["type"], "text");
        assert_eq!(blocks[1]["type"], "image");
        assert_eq!(blocks[1]["source"]["type"], "base64");
        assert_eq!(blocks[1]["source"]["media_type"], "image/jpeg");
        assert_eq!(blocks[1]["source"]["data"], "QUJD");
    }

    #[test]
    fn request_payload_includes_ephemeral_cache_control() {
        let provider = AnthropicProvider::new("test-key".into(), "auto".into());
        assert_eq!(provider.model, "claude-sonnet-4-5");

        let messages = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "Summarize the project".into(),
        }];

        let req = provider.build_request("You are omegaZ.", &messages, false);
        let json = serde_json::to_value(&req).unwrap();

        assert_eq!(json["model"], "claude-sonnet-4-5");
        assert_eq!(json["system"][0]["type"], "text");
        assert_eq!(json["system"][0]["text"], "You are omegaZ.");
        assert_eq!(
            json["system"][0]["cache_control"],
            serde_json::json!({ "type": "ephemeral" })
        );
        assert_eq!(json["messages"][0]["role"], "user");
        assert_eq!(json["messages"][0]["content"], "Summarize the project");
    }

    #[test]
    fn parses_cache_read_input_tokens_into_usage() {
        let raw = r#"{
            "content": [{"type": "text", "text": "Hello!"}],
            "usage": {
                "input_tokens": 120,
                "output_tokens": 45,
                "cache_read_input_tokens": 800,
                "cache_creation_input_tokens": 0
            }
        }"#;
        let parsed: AnthropicResponse = serde_json::from_str(raw).unwrap();
        let usage = Usage::from(parsed.usage.unwrap());
        assert_eq!(usage.cached_tokens, 800);
        assert_eq!(usage.prompt_tokens, 920);
        assert_eq!(usage.output_tokens, 45);
    }
}
