use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::{LlmProvider, LlmResponse, Message, Role, Usage};

const DEFAULT_OPENAI_URL: &str = "https://api.openai.com/v1/chat/completions";
const DEFAULT_OPENAI_MODEL: &str = "gpt-4o-mini";

pub struct OpenAiProvider {
    client: Client,
    api_key: String,
    base_url: String,
    model: String,
}

impl OpenAiProvider {
    pub fn new(api_key: String, model: String) -> Self {
        let base_url = std::env::var("OPENAI_BASE_URL")
            .ok()
            .map(|u| u.trim().to_string())
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| DEFAULT_OPENAI_URL.to_string());
        Self::with_base_url(api_key, base_url, model)
    }

    pub fn with_base_url(api_key: String, base_url: String, model: String) -> Self {
        let resolved_model = if model.trim().is_empty() || model == "auto" {
            DEFAULT_OPENAI_MODEL.to_string()
        } else {
            model
        };
        Self {
            client: Client::new(),
            api_key,
            base_url,
            model: resolved_model,
        }
    }

    fn build_request<'a>(
        &'a self,
        system_prompt: &'a str,
        messages: &'a [Message],
        stream: bool,
    ) -> OpenAiRequest<'a> {
        let mut req_messages = Vec::with_capacity(messages.len() + 1);
        if !system_prompt.trim().is_empty() {
            req_messages.push(OpenAiMessage {
                role: "system",
                content: OpenAiContent::Text(system_prompt),
            });
        }
        for msg in messages {
            let role = match msg.role {
                Role::User => "user",
                Role::Assistant => "assistant",
            };
            let content = if msg.images.is_empty() || matches!(msg.role, Role::Assistant) {
                OpenAiContent::Text(msg.content.as_str())
            } else {
                let mut parts = Vec::new();
                if !msg.content.is_empty() {
                    parts.push(OpenAiContentPart::Text {
                        text: msg.content.as_str(),
                    });
                }
                for img in &msg.images {
                    parts.push(OpenAiContentPart::ImageUrl {
                        image_url: OpenAiImageUrl {
                            url: format!("data:{};base64,{}", img.media_type, img.data_base64),
                        },
                    });
                }
                OpenAiContent::Parts(parts)
            };
            req_messages.push(OpenAiMessage { role, content });
        }

        OpenAiRequest {
            model: &self.model,
            messages: req_messages,
            stream,
            stream_options: if stream {
                Some(OpenAiStreamOptions {
                    include_usage: true,
                })
            } else {
                None
            },
        }
    }
}

#[derive(Serialize)]
struct OpenAiRequest<'a> {
    model: &'a str,
    messages: Vec<OpenAiMessage<'a>>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<OpenAiStreamOptions>,
}

#[derive(Serialize)]
struct OpenAiStreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct OpenAiMessage<'a> {
    role: &'a str,
    content: OpenAiContent<'a>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum OpenAiContent<'a> {
    Text(&'a str),
    Parts(Vec<OpenAiContentPart<'a>>),
}

#[derive(Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum OpenAiContentPart<'a> {
    Text { text: &'a str },
    ImageUrl { image_url: OpenAiImageUrl },
}

#[derive(Serialize)]
struct OpenAiImageUrl {
    url: String,
}

#[derive(Deserialize)]
struct OpenAiResponse {
    #[serde(default)]
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Deserialize)]
struct OpenAiChoice {
    message: Option<OpenAiResponseMessage>,
}

#[derive(Deserialize)]
struct OpenAiResponseMessage {
    content: Option<String>,
}

#[derive(Deserialize)]
struct OpenAiUsage {
    #[serde(default)]
    prompt_tokens: u32,
    #[serde(default)]
    completion_tokens: u32,
    #[serde(default)]
    prompt_tokens_details: Option<OpenAiPromptTokensDetails>,
}

#[derive(Deserialize)]
struct OpenAiPromptTokensDetails {
    #[serde(default)]
    cached_tokens: u32,
}

impl From<OpenAiUsage> for Usage {
    fn from(u: OpenAiUsage) -> Self {
        Self {
            prompt_tokens: u.prompt_tokens,
            output_tokens: u.completion_tokens,
            cached_tokens: u
                .prompt_tokens_details
                .map(|d| d.cached_tokens)
                .unwrap_or(0),
        }
    }
}

#[derive(Deserialize)]
struct OpenAiStreamChunk {
    #[serde(default)]
    choices: Vec<OpenAiStreamChoice>,
    #[serde(default)]
    usage: Option<OpenAiUsage>,
}

#[derive(Deserialize)]
struct OpenAiStreamChoice {
    #[serde(default)]
    delta: Option<OpenAiStreamDelta>,
}

#[derive(Deserialize)]
struct OpenAiStreamDelta {
    #[serde(default)]
    content: Option<String>,
}

#[async_trait]
impl LlmProvider for OpenAiProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        let body = self.build_request(system_prompt, messages, false);

        let response = self
            .client
            .post(&self.base_url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("ส่ง HTTP request ไปหา OpenAI API ไม่สำเร็จ")?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("OpenAI API ตอบกลับ error ({status}): {err_text}");
        }

        let parsed: OpenAiResponse = response
            .json()
            .await
            .context("แปลง JSON response จาก OpenAI ไม่สำเร็จ")?;

        let text = parsed
            .choices
            .into_iter()
            .next()
            .and_then(|c| c.message)
            .and_then(|m| m.content)
            .unwrap_or_default();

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
            .post(&self.base_url)
            .bearer_auth(&self.api_key)
            .json(&body)
            .send()
            .await
            .context("ส่ง streaming HTTP request ไปหา OpenAI API ไม่สำเร็จ")?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("OpenAI API ตอบกลับ error ({status}): {err_text}");
        }

        let mut stream = response.bytes_stream().eventsource();
        let mut full_text = String::new();
        let mut usage: Option<Usage> = None;

        while let Some(event_res) = stream.next().await {
            let event = event_res.context("อ่าน SSE stream จาก OpenAI ไม่สำเร็จ")?;
            let data = event.data.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }

            let parsed: OpenAiStreamChunk = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) => continue,
            };

            if let Some(chunk_text) = parsed
                .choices
                .into_iter()
                .next()
                .and_then(|c| c.delta)
                .and_then(|d| d.content)
            {
                if !chunk_text.is_empty() {
                    on_chunk(&chunk_text);
                    full_text.push_str(&chunk_text);
                }
            }

            if let Some(u) = parsed.usage {
                usage = Some(Usage::from(u));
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
    fn resolves_auto_model_to_gpt4o_mini() {
        let p = OpenAiProvider::with_base_url(
            "sk-test".into(),
            DEFAULT_OPENAI_URL.into(),
            "auto".into(),
        );
        assert_eq!(p.model, "gpt-4o-mini");
    }

    #[test]
    fn builds_multimodal_openai_request_with_image_parts() {
        let p = OpenAiProvider::with_base_url(
            "sk-test".into(),
            DEFAULT_OPENAI_URL.into(),
            "auto".into(),
        );
        let msgs = vec![Message {
            role: Role::User,
            content: "describe".into(),
            images: vec![super::super::MessageImage {
                media_type: "image/png".into(),
                data_base64: "QUJD".into(),
            }],
        }];
        let val = serde_json::to_value(p.build_request("", &msgs, false)).unwrap();
        let content = &val["messages"][0]["content"];
        assert_eq!(content[0]["type"], "text");
        assert_eq!(content[0]["text"], "describe");
        assert_eq!(content[1]["type"], "image_url");
        assert_eq!(content[1]["image_url"]["url"], "data:image/png;base64,QUJD");
    }

    #[test]
    fn builds_openai_request_and_parses_stream_chunk() {
        let p = OpenAiProvider::with_base_url(
            "sk-test".into(),
            DEFAULT_OPENAI_URL.into(),
            "auto".into(),
        );
        let msgs = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "ping".into(),
        }];
        let req = p.build_request("sys", &msgs, true);
        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(val["model"], "gpt-4o-mini");
        assert_eq!(val["stream"], true);
        assert_eq!(val["messages"][0]["role"], "system");
        assert_eq!(val["messages"][1]["role"], "user");

        let chunk: OpenAiStreamChunk = serde_json::from_str(
            r#"{"choices":[{"delta":{"content":"pong"}}],"usage":{"prompt_tokens":10,"completion_tokens":2,"prompt_tokens_details":{"cached_tokens":4}}}"#,
        )
        .unwrap();
        assert_eq!(
            chunk.choices[0].delta.as_ref().unwrap().content.as_deref(),
            Some("pong")
        );
        let u = Usage::from(chunk.usage.unwrap());
        assert_eq!(u.prompt_tokens, 10);
        assert_eq!(u.output_tokens, 2);
        assert_eq!(u.cached_tokens, 4);
    }
}
