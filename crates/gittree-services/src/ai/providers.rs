use gittree_core::{Error, Result};
use serde_json::{Value, json};
use std::time::Duration;
use ureq::http::Method;

use super::AiSettings;
use crate::http::{HttpClient, Request};

const TIMEOUT: Duration = Duration::from_secs(60);
const MAX_TOKENS: u32 = 1024;

pub fn openai(
    http: &dyn HttpClient,
    settings: &AiSettings,
    key: &str,
    prompt: &str,
) -> Result<String> {
    let url = format!(
        "{}/chat/completions",
        settings.base_url.trim_end_matches('/')
    );
    let request = Request::new(Method::POST, url)
        .header("authorization", format!("Bearer {key}"))
        .json(&json!({
            "model": settings.model,
            "messages": [{ "role": "user", "content": prompt }],
            "temperature": 0.3,
            "max_tokens": MAX_TOKENS,
        }));
    let answer = send(http, request)?;
    let content = answer["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or_default();
    not_empty(content.to_owned())
}

pub fn anthropic(http: &dyn HttpClient, key: &str, model: &str, prompt: &str) -> Result<String> {
    let request = Request::new(Method::POST, "https://api.anthropic.com/v1/messages")
        .header("x-api-key", key)
        .header("anthropic-version", "2023-06-01")
        .json(&json!({
            "model": model,
            "max_tokens": MAX_TOKENS,
            "messages": [{ "role": "user", "content": prompt }],
        }));
    let answer = send(http, request)?;
    let blocks = answer["content"].as_array().map_or(&[][..], Vec::as_slice);
    not_empty(
        blocks
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect(),
    )
}

fn send(http: &dyn HttpClient, mut request: Request) -> Result<Value> {
    request.timeout = TIMEOUT;
    let response = http.send(request)?;
    let data: Value = serde_json::from_str(&response.body).unwrap_or_default();
    if response.is_success() {
        return Ok(data);
    }
    let texts = [
        "/error/message",
        "/error/error/message",
        "/message",
        "/error",
    ];
    let message = texts
        .iter()
        .find_map(|pointer| data.pointer(pointer)?.as_str());
    Err(Error::rejected(match message {
        Some(message) if !message.is_empty() => message.chars().take(400).collect(),
        _ => format!("The AI provider answered with HTTP {}", response.status),
    }))
}

fn not_empty(text: String) -> Result<String> {
    if text.trim().is_empty() {
        return Err(Error::rejected("The AI provider returned an empty answer"));
    }
    Ok(text)
}
