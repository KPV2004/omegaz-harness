use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Serialize};

use super::{LlmProvider, LlmResponse, Message, Role, Usage};

const DEFAULT_OLLAMA_HOST: &str = "http://localhost:11434";
const DEFAULT_OLLAMA_MODEL: &str = "llama3.2";

pub struct OllamaProvider {
    client: Client,
    host: String,
    model: String,
    auto_resolve: bool,
}

impl OllamaProvider {
    pub fn new(model: String) -> Self {
        Self::with_host(None, model)
    }

    pub fn with_host(host: Option<String>, model: String) -> Self {
        let resolved_host = host
            .map(|h| h.trim().to_string())
            .filter(|h| !h.is_empty())
            .or_else(|| {
                std::env::var("OLLAMA_HOST")
                    .ok()
                    .map(|h| h.trim().to_string())
                    .filter(|h| !h.is_empty())
            })
            .unwrap_or_else(|| DEFAULT_OLLAMA_HOST.to_string());

        let trimmed_model = model.trim();
        let auto_resolve = trimmed_model.is_empty() || trimmed_model == "auto";
        let resolved_model = if auto_resolve {
            DEFAULT_OLLAMA_MODEL.to_string()
        } else {
            trimmed_model.to_string()
        };

        Self {
            client: Client::new(),
            host: resolved_host.trim_end_matches('/').to_string(),
            model: resolved_model,
            auto_resolve,
        }
    }

    async fn resolve_model(&self) -> String {
        if !self.auto_resolve {
            return self.model.clone();
        }

        let url = format!("{}/api/tags", self.host);
        let resp = self
            .client
            .get(&url)
            .timeout(Duration::from_secs(1))
            .send()
            .await;

        if let Ok(r) = resp {
            if r.status().is_success() {
                if let Ok(tags) = r.json::<OllamaTagsResponse>().await {
                    if let Some(first) = tags
                        .models
                        .into_iter()
                        .map(|m| m.name.trim().to_string())
                        .find(|n| !n.is_empty())
                    {
                        return first;
                    }
                }
            }
        }

        self.model.clone()
    }

    fn build_request<'a>(
        model: &'a str,
        system_prompt: &'a str,
        messages: &'a [Message],
        stream: bool,
    ) -> OllamaRequest<'a> {
        let mut req_messages = Vec::with_capacity(messages.len() + 1);
        if !system_prompt.trim().is_empty() {
            req_messages.push(OllamaMessage {
                role: "system",
                content: system_prompt,
                images: Vec::new(),
            });
        }
        for msg in messages {
            let images = if matches!(msg.role, Role::User) {
                msg.images
                    .iter()
                    .map(|img| img.data_base64.as_str())
                    .collect()
            } else {
                Vec::new()
            };
            req_messages.push(OllamaMessage {
                role: match msg.role {
                    Role::User => "user",
                    Role::Assistant => "assistant",
                },
                content: msg.content.as_str(),
                images,
            });
        }

        OllamaRequest {
            model,
            messages: req_messages,
            stream,
        }
    }
}

#[derive(Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagEntry>,
}

#[derive(Deserialize)]
struct OllamaTagEntry {
    name: String,
}

#[derive(Serialize)]
struct OllamaRequest<'a> {
    model: &'a str,
    messages: Vec<OllamaMessage<'a>>,
    stream: bool,
}

#[derive(Serialize)]
struct OllamaMessage<'a> {
    role: &'a str,
    content: &'a str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    images: Vec<&'a str>,
}

#[derive(Deserialize)]
struct OllamaResponse {
    message: Option<OllamaResponseMessage>,
    #[serde(default)]
    prompt_eval_count: Option<u32>,
    #[serde(default)]
    eval_count: Option<u32>,
}

#[derive(Deserialize)]
struct OllamaResponseMessage {
    #[serde(default)]
    content: String,
}

fn extract_usage(resp: &OllamaResponse) -> Option<Usage> {
    if resp.prompt_eval_count.is_some() || resp.eval_count.is_some() {
        Some(Usage {
            prompt_tokens: resp.prompt_eval_count.unwrap_or(0),
            output_tokens: resp.eval_count.unwrap_or(0),
            cached_tokens: 0,
        })
    } else {
        None
    }
}

fn process_ndjson_line(
    line: &str,
    full_text: &mut String,
    usage: &mut Option<Usage>,
    on_chunk: &mut (dyn FnMut(&str) + Send),
) -> Result<()> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let parsed: OllamaResponse =
        serde_json::from_str(trimmed).context("แปลง NDJSON chunk จาก Ollama ไม่สำเร็จ")?;

    if let Some(ref msg) = parsed.message {
        if !msg.content.is_empty() {
            on_chunk(&msg.content);
            full_text.push_str(&msg.content);
        }
    }

    if let Some(u) = extract_usage(&parsed) {
        *usage = Some(u);
    }

    Ok(())
}

#[async_trait]
impl LlmProvider for OllamaProvider {
    async fn chat(&self, system_prompt: &str, messages: &[Message]) -> Result<LlmResponse> {
        let url = format!("{}/api/chat", self.host);
        let model = self.resolve_model().await;
        let body = Self::build_request(&model, system_prompt, messages, false);

        let response = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .with_context(|| {
                format!("เชื่อมต่อ Ollama ที่ {url} ไม่สำเร็จ — ตรวจสอบว่า `ollama serve` กำลังทำงานอยู่")
            })?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("Ollama API ตอบกลับ error ({status}): {err_text}");
        }

        let parsed: OllamaResponse = response
            .json()
            .await
            .context("แปลง JSON response จาก Ollama ไม่สำเร็จ")?;

        let usage = extract_usage(&parsed);
        let text = parsed.message.map(|m| m.content).unwrap_or_default();

        Ok(LlmResponse { text, usage })
    }

    async fn chat_stream(
        &self,
        system_prompt: &str,
        messages: &[Message],
        on_chunk: &mut (dyn for<'a> FnMut(&'a str) + Send),
    ) -> Result<LlmResponse> {
        let url = format!("{}/api/chat", self.host);
        let model = self.resolve_model().await;
        let body = Self::build_request(&model, system_prompt, messages, true);

        let response = self
            .client
            .post(&url)
            .json(&body)
            .send()
            .await
            .with_context(|| {
                format!("เชื่อมต่อ Ollama ที่ {url} ไม่สำเร็จ — ตรวจสอบว่า `ollama serve` กำลังทำงานอยู่")
            })?;

        let status = response.status();
        if !status.is_success() {
            let err_text = response.text().await.unwrap_or_default();
            bail!("Ollama API ตอบกลับ error ({status}): {err_text}");
        }

        let mut stream = response.bytes_stream();
        let mut buffer = String::new();
        let mut full_text = String::new();
        let mut usage = None;

        while let Some(chunk_res) = stream.next().await {
            let bytes = chunk_res.context("อ่าน stream chunk จาก Ollama ไม่สำเร็จ")?;
            buffer.push_str(&String::from_utf8_lossy(&bytes));

            while let Some(newline_idx) = buffer.find('\n') {
                let line = buffer[..newline_idx].to_string();
                buffer.drain(..=newline_idx);
                process_ndjson_line(&line, &mut full_text, &mut usage, on_chunk)?;
            }
        }

        if !buffer.trim().is_empty() {
            process_ndjson_line(&buffer, &mut full_text, &mut usage, on_chunk)?;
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
    fn resolves_auto_model_to_llama32() {
        let p = OllamaProvider::with_host(Some("http://localhost:11434/".into()), "auto".into());
        assert_eq!(p.model, "llama3.2");
        assert!(p.auto_resolve);
        assert_eq!(p.host, "http://localhost:11434");

        let custom =
            OllamaProvider::with_host(Some("http://127.0.0.1:11434".into()), "qwen2.5".into());
        assert_eq!(custom.model, "qwen2.5");
        assert!(!custom.auto_resolve);
    }

    #[test]
    fn builds_ollama_request_payload() {
        let p = OllamaProvider::with_host(Some("http://localhost:11434".into()), "auto".into());
        let mut msgs = vec![Message {
            images: Vec::new(),
            role: Role::User,
            content: "hello".into(),
        }];
        let req = OllamaProvider::build_request(&p.model, "be helpful", &msgs, true);
        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(val["model"], "llama3.2");
        assert_eq!(val["stream"], true);
        assert_eq!(val["messages"][0]["role"], "system");
        assert_eq!(val["messages"][0]["content"], "be helpful");
        assert_eq!(val["messages"][1]["role"], "user");
        assert_eq!(val["messages"][1]["content"], "hello");
        assert!(val["messages"][1].get("images").is_none());

        msgs[0].images.push(super::super::MessageImage {
            media_type: "image/png".into(),
            data_base64: "QUJD".into(),
        });
        let req = OllamaProvider::build_request(&p.model, "be helpful", &msgs, false);
        let val = serde_json::to_value(&req).unwrap();
        assert_eq!(val["messages"][1]["images"][0], "QUJD");
    }

    #[test]
    fn parses_ndjson_stream_lines() {
        let mut full = String::new();
        let mut usage = None;
        let mut chunks = Vec::new();
        let mut cb = |c: &str| chunks.push(c.to_string());

        process_ndjson_line(
            r#"{"message":{"role":"assistant","content":"Hi "},"done":false}"#,
            &mut full,
            &mut usage,
            &mut cb,
        )
        .unwrap();
        process_ndjson_line(
            r#"{"message":{"role":"assistant","content":"there"},"done":true,"prompt_eval_count":12,"eval_count":5}"#,
            &mut full,
            &mut usage,
            &mut cb,
        )
        .unwrap();

        assert_eq!(chunks, vec!["Hi ", "there"]);
        assert_eq!(full, "Hi there");
        let u = usage.unwrap();
        assert_eq!(u.prompt_tokens, 12);
        assert_eq!(u.output_tokens, 5);
    }
}
