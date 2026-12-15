//! One conversation format, sent to Anthropic, OpenAI or Gemini over plain HTTPS.
//!
//! Each assistant turn keeps the provider's raw reply and sends it back unchanged on the next
//! request to the same provider (Anthropic thinking blocks and Gemini thought signatures must be
//! returned as they came). Switching providers mid-conversation rebuilds those turns from the
//! plain text and tool calls.

use std::io::{BufRead, BufReader};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{anyhow, bail, Context as _, Result};
use serde_json::{json, Value};

use crate::config::AiProvider;

#[derive(Clone, Debug)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub args: Value,
}

#[derive(Clone, Debug)]
pub struct ToolResult {
    pub id: String,
    pub name: String,
    pub content: String,
    pub is_error: bool,
}

#[derive(Clone, Debug)]
pub enum Turn {
    /// `shown` is what the user typed; `full` adds the terminal snapshot sent with it.
    User { shown: String, full: String },
    Assistant { provider: AiProvider, raw: Value, text: String, calls: Vec<ToolCall> },
    Results(Vec<ToolResult>),
}

pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON Schema for the arguments: `{"type": "object", "properties": {...}, "required": [...]}`.
    pub schema: Value,
}

fn agent() -> ureq::Agent {
    agent_for(Duration::from_secs(300))
}

/// Waits up to `idle` for each piece of the reply, not for the whole of it: a long answer streams for
/// as long as it takes.
fn agent_for(idle: Duration) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(15)).timeout_read(idle).timeout_write(idle).user_agent(concat!("s-term/", env!("CARGO_PKG_VERSION"))).build()
}

/// Turns an HTTP error into a short message, using the API's own error text when there is one.
fn http_err(e: ureq::Error, who: &str) -> anyhow::Error {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"]["message"].as_str().map(String::from).or_else(|| v["error"].as_str().map(String::from)))
                .unwrap_or_else(|| body.chars().take(300).collect());
            let mut msg = msg.trim().to_string();
            if !msg.ends_with(['.', '!', '?']) {
                msg.push('.');
            }
            let bad_key = matches!(code, 401 | 403) || msg.contains("API key not valid");
            let hint = if bad_key {
                " Check the API key in Settings → Assistant."
            } else if code == 429 {
                " Rate limited or out of credit."
            } else {
                ""
            };
            anyhow!("{who} returned {code}: {msg}{hint}")
        }
        ureq::Error::Transport(t) => anyhow!("Couldn't reach {who}: {t}"),
    }
}

fn post_stream(url: &str, headers: &[(&str, &str)], body: &Value, who: &str) -> Result<Box<dyn std::io::Read + Send + Sync>> {
    let mut req = agent().post(url).set("content-type", "application/json").set("accept", "text/event-stream");
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let resp = req.send_json(body).map_err(|e| http_err(e, who))?;
    Ok(resp.into_reader())
}

fn get(url: &str, headers: &[(&str, &str)], who: &str) -> Result<Value> {
    let mut req = agent().get(url);
    for (k, v) in headers {
        req = req.set(k, v);
    }
    let resp = req.call().map_err(|e| http_err(e, who))?;
    resp.into_json::<Value>().with_context(|| format!("{who} sent a reply S-term couldn't read"))
}

/// What a reply that ends without the API saying it has finished fails with.
const CUT_OFF: &str = "The reply was cut off: the connection closed before it finished.";

/// Iterates SSE `data: ...` payloads from `reader` (`[DONE]` included), stopping early if `stop` is set.
fn read_sse(reader: impl std::io::Read, stop: &AtomicBool, mut on_data: impl FnMut(&str) -> Result<()>) -> Result<()> {
    let mut br = BufReader::new(reader);
    let mut line = String::new();
    loop {
        if stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        line.clear();
        if br.read_line(&mut line)? == 0 {
            return Ok(());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(data) = trimmed.strip_prefix("data:") {
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            on_data(data)?;
        }
    }
}

/// Sends the conversation and returns the assistant's next turn.
#[allow(dead_code)]
pub fn send(p: AiProvider, key: &str, model: &str, system: &str, history: &[Turn], tools: &[ToolDef]) -> Result<Turn> {
    let never = AtomicBool::new(false);
    send_stream(p, key, model, system, history, tools, &never, &|_| {})
}

/// Sends the conversation with SSE streaming, calling `on_delta` for each text chunk as it arrives.
#[allow(clippy::too_many_arguments)]
pub fn send_stream(
    p: AiProvider,
    key: &str,
    model: &str,
    system: &str,
    history: &[Turn],
    tools: &[ToolDef],
    stop: &AtomicBool,
    on_delta: &dyn Fn(&str),
) -> Result<Turn> {
    match p {
        AiProvider::Anthropic => anthropic(key, model, system, history, tools, stop, on_delta),
        AiProvider::OpenAi => openai(key, model, system, history, tools, stop, on_delta),
        AiProvider::Gemini => gemini(key, model, system, history, tools, stop, on_delta),
    }
}

/// Models the key can use, best guesses first.
pub fn list_models(p: AiProvider, key: &str) -> Result<Vec<String>> {
    match p {
        AiProvider::Anthropic => {
            let v = get("https://api.anthropic.com/v1/models?limit=100", &[("x-api-key", key), ("anthropic-version", ANTHROPIC_VERSION)], "Anthropic")?;
            // Newest first, as the API returns them.
            Ok(v["data"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect())
        }
        AiProvider::OpenAi => {
            let v = get("https://api.openai.com/v1/models", &[("authorization", &format!("Bearer {key}"))], "OpenAI")?;
            let skip = ["audio", "realtime", "tts", "transcribe", "image", "search", "embedding", "moderation", "instruct", "dall-e", "whisper", "codex", "babbage", "davinci", "computer-use", "deep-research"];
            let mut ms: Vec<(i64, String)> = v["data"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|m| Some((m["created"].as_i64().unwrap_or(0), m["id"].as_str()?.to_string())))
                .filter(|(_, id)| (id.starts_with("gpt-") || id.starts_with('o')) && !skip.iter().any(|s| id.contains(s)))
                .collect();
            ms.sort_by_key(|m| std::cmp::Reverse(m.0));
            Ok(ms.into_iter().map(|(_, id)| id).collect())
        }
        AiProvider::Gemini => {
            let v = get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=200", &[("x-goog-api-key", key)], "Gemini")?;
            let mut ms: Vec<String> = v["models"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|m| m["supportedGenerationMethods"].as_array().is_some_and(|a| a.iter().any(|x| x == "generateContent")))
                .filter_map(|m| m["name"].as_str().map(|n| n.trim_start_matches("models/").to_string()))
                .filter(|n| n.starts_with("gemini-") && !n.contains("embedding") && !n.contains("image") && !n.contains("tts") && !n.contains("audio"))
                .collect();
            // Higher version numbers first; "pro" before "flash" within a version.
            ms.sort_by(|a, b| version_key(b).partial_cmp(&version_key(a)).unwrap_or(std::cmp::Ordering::Equal));
            Ok(ms)
        }
    }
}

/// `gemini-3.5-pro` -> (3.5, 2): version, then tier.
fn version_key(id: &str) -> (f32, u8, bool) {
    let rest = id.trim_start_matches("gemini-");
    let ver = rest.split('-').next().and_then(|v| v.parse::<f32>().ok()).unwrap_or(0.0);
    let tier = if rest.contains("pro") { 3 } else if rest.contains("flash-lite") { 1 } else if rest.contains("flash") { 2 } else { 0 };
    // Stable releases (no "preview"/"exp") rank above previews of the same version.
    (ver, tier, !(rest.contains("preview") || rest.contains("exp")))
}

// ------------------------------------------------------------------------------------- Anthropic

const ANTHROPIC_VERSION: &str = "2026-10-21";

/// Models that support server-side refusal fallbacks.
fn has_fallbacks(model: &str) -> bool {
    ["claude-fable-5", "claude-mythos-5", "claude-opus-5", "claude-sonnet-5-5"].iter().any(|p| model.starts_with(p))
}

fn anthropic(key: &str, model: &str, system: &str, history: &[Turn], tools: &[ToolDef], stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut messages = Vec::new();
    for t in history {
        match t {
            Turn::User { full, .. } => messages.push(json!({"role": "user", "content": full})),
            Turn::Assistant { provider: AiProvider::Anthropic, raw, .. } => messages.push(json!({"role": "assistant", "content": raw})),
            Turn::Assistant { text, calls, .. } => {
                let mut content = Vec::new();
                if !text.is_empty() {
                    content.push(json!({"type": "text", "text": text}));
                }
                for c in calls {
                    content.push(json!({"type": "tool_use", "id": safe_id(&c.id), "name": c.name, "input": c.args}));
                }
                messages.push(json!({"role": "assistant", "content": content}));
            }
            Turn::Results(rs) => {
                let content: Vec<Value> = rs.iter().map(|r| json!({"type": "tool_result", "tool_use_id": safe_id(&r.id), "content": r.content, "is_error": r.is_error})).collect();
                messages.push(json!({"role": "user", "content": content}));
            }
        }
    }
    let tools: Vec<Value> = tools.iter().map(|t| json!({"name": t.name, "description": t.description, "input_schema": t.schema})).collect();
    let mut body = json!({
        "model": model,
        "max_tokens": 16000,
        "stream": true,
        "system": [{"type": "text", "text": system}],
        "tools": tools,
        "messages": messages,
        // Caches the stable prefix (tools, system prompt, earlier turns) between requests.
        "cache_control": {"type": "ephemeral"},
    });
    let mut headers = vec![("x-api-key", key), ("anthropic-version", ANTHROPIC_VERSION)];
    if has_fallbacks(model) {
        body["fallbacks"] = json!("default");
        headers.push(("anthropic-beta", "server-side-fallback-2026-07-01"));
    }
    let reader = post_stream("https://api.anthropic.com/v1/messages", &headers, &body, "Anthropic")?;
    parse_anthropic_sse(reader, stop, on_delta)
}

fn parse_anthropic_sse(reader: impl std::io::Read, stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut blocks: Vec<Value> = Vec::new();
    let mut tool_json: Vec<String> = Vec::new();
    let mut stop_reason: Option<String> = None;
    let mut ended = false;

    read_sse(reader, stop, |data| {
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        match v["type"].as_str() {
            Some("message_stop") => ended = true,
            Some("error") => {
                let msg = v["error"]["message"].as_str().unwrap_or("Stream error");
                bail!("Anthropic: {msg}");
            }
            Some("content_block_start") => {
                let idx = v["index"].as_u64().unwrap_or(blocks.len() as u64) as usize;
                while blocks.len() <= idx {
                    blocks.push(Value::Null);
                    tool_json.push(String::new());
                }
                blocks[idx] = v["content_block"].clone();
                if blocks[idx]["type"].as_str() == Some("text") {
                    if let Some(t) = blocks[idx]["text"].as_str().filter(|t| !t.is_empty()) {
                        on_delta(t);
                    }
                }
            }
            Some("content_block_delta") => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                if let Some(b) = blocks.get_mut(idx) {
                    let d = &v["delta"];
                    match d["type"].as_str() {
                        Some("text_delta") => {
                            if let Some(t) = d["text"].as_str() {
                                let cur = b["text"].as_str().unwrap_or("").to_string();
                                b["text"] = json!(format!("{cur}{t}"));
                                on_delta(t);
                            }
                        }
                        Some("input_json_delta") => {
                            if let Some(pj) = d["partial_json"].as_str() {
                                tool_json[idx].push_str(pj);
                            }
                        }
                        Some("thinking_delta") => {
                            if let Some(t) = d["thinking"].as_str() {
                                let cur = b["thinking"].as_str().unwrap_or("").to_string();
                                b["thinking"] = json!(format!("{cur}{t}"));
                            }
                        }
                        Some("signature_delta") => {
                            if let Some(sig) = d["signature"].as_str() {
                                let cur = b["signature"].as_str().unwrap_or("").to_string();
                                b["signature"] = json!(format!("{cur}{sig}"));
                            }
                        }
                        _ => {}
                    }
                }
            }
            Some("content_block_stop") => {
                let idx = v["index"].as_u64().unwrap_or(0) as usize;
                if let (Some(b), Some(raw_json)) = (blocks.get_mut(idx), tool_json.get(idx)) {
                    if b["type"].as_str() == Some("tool_use") && !raw_json.is_empty() {
                        if let Ok(parsed) = serde_json::from_str::<Value>(raw_json) {
                            b["input"] = parsed;
                        }
                    }
                }
            }
            Some("message_delta") => {
                if let Some(r) = v["delta"]["stop_reason"].as_str() {
                    stop_reason = Some(r.to_string());
                }
            }
            _ => {}
        }
        Ok(())
    })?;

    let mut text = String::new();
    let mut calls = Vec::new();
    for b in &blocks {
        match b["type"].as_str() {
            Some("text") => {
                if !text.is_empty() {
                    text.push_str("\n\n");
                }
                text.push_str(b["text"].as_str().unwrap_or(""));
            }
            Some("tool_use") => calls.push(ToolCall {
                id: b["id"].as_str().unwrap_or("").into(),
                name: b["name"].as_str().unwrap_or("").into(),
                args: b["input"].clone(),
            }),
            _ => {}
        }
    }
    if !ended && !stop.load(Ordering::Relaxed) {
        bail!(CUT_OFF);
    }
    match stop_reason.as_deref() {
        Some("refusal") => bail!("The model declined this request."),
        Some("max_tokens") if !calls.is_empty() => bail!("The reply was cut off before the model finished a tool call."),
        _ => {}
    }
    Ok(Turn::Assistant { provider: AiProvider::Anthropic, raw: Value::Array(blocks), text, calls })
}

/// Anthropic tool ids must match `[a-zA-Z0-9_-]+`.
fn safe_id(id: &str) -> String {
    let s: String = id.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if s.is_empty() { "call".into() } else { s }
}

// ---------------------------------------------------------------------------------------- OpenAI

fn openai(key: &str, model: &str, system: &str, history: &[Turn], tools: &[ToolDef], stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut messages = vec![json!({"role": "system", "content": system})];
    for t in history {
        match t {
            Turn::User { full, .. } => messages.push(json!({"role": "user", "content": full})),
            Turn::Assistant { provider, raw, text, calls } => {
                let tool_calls: Vec<Value> = if *provider == AiProvider::OpenAi && raw["tool_calls"].is_array() {
                    raw["tool_calls"].as_array().cloned().unwrap_or_default()
                } else {
                    calls.iter().map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.args.to_string()}})).collect()
                };
                let mut m = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }});
                if !tool_calls.is_empty() {
                    m["tool_calls"] = json!(tool_calls);
                }
                messages.push(m);
            }
            Turn::Results(rs) => {
                for r in rs {
                    messages.push(json!({"role": "tool", "tool_call_id": r.id, "content": r.content}));
                }
            }
        }
    }
    let tools: Vec<Value> = tools.iter().map(|t| json!({"type": "function", "function": {"name": t.name, "description": t.description, "parameters": t.schema}})).collect();
    let body = json!({"model": model, "stream": true, "messages": messages, "tools": tools, "tool_choice": "auto"});
    let auth = format!("Bearer {key}");
    let reader = post_stream("https://api.openai.com/v1/chat/completions", &[("authorization", &auth)], &body, "OpenAI")?;
    parse_openai_sse(reader, stop, on_delta)
}

fn parse_openai_sse(reader: impl std::io::Read, stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut text = String::new();
    let mut refusal = String::new();
    let mut tc_acc: Vec<(String, String, String)> = Vec::new(); // (id, name, arguments)
    let mut ended = false;

    read_sse(reader, stop, |data| {
        ended |= data == "[DONE]";
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        ended |= v["choices"][0]["finish_reason"].is_string();
        if let Some(msg) = v["error"]["message"].as_str() {
            bail!("OpenAI: {msg}");
        }
        let d = &v["choices"][0]["delta"];
        if let Some(s) = d["content"].as_str() {
            text.push_str(s);
            on_delta(s);
        }
        if let Some(r) = d["refusal"].as_str() {
            refusal.push_str(r);
        }
        for tc in d["tool_calls"].as_array().into_iter().flatten() {
            let idx = tc["index"].as_u64().unwrap_or(tc_acc.len() as u64) as usize;
            while tc_acc.len() <= idx {
                tc_acc.push((String::new(), String::new(), String::new()));
            }
            if let Some(id) = tc["id"].as_str() {
                tc_acc[idx].0.push_str(id);
            }
            if let Some(n) = tc["function"]["name"].as_str() {
                tc_acc[idx].1.push_str(n);
            }
            if let Some(a) = tc["function"]["arguments"].as_str() {
                tc_acc[idx].2.push_str(a);
            }
        }
        Ok(())
    })?;

    if !refusal.is_empty() {
        bail!("The model declined: {refusal}");
    }
    if !ended && !stop.load(Ordering::Relaxed) {
        bail!(CUT_OFF);
    }
    let raw_tcs: Vec<Value> = tc_acc
        .iter()
        .map(|(id, name, args)| json!({"id": id, "type": "function", "function": {"name": name, "arguments": args}}))
        .collect();
    let mut msg = json!({"role": "assistant", "content": if text.is_empty() { Value::Null } else { json!(text) }});
    if !raw_tcs.is_empty() {
        msg["tool_calls"] = json!(raw_tcs);
    }
    let calls = tc_acc
        .into_iter()
        .map(|(id, name, args)| ToolCall { id, name, args: serde_json::from_str(&args).unwrap_or(json!({})) })
        .collect();
    Ok(Turn::Assistant { provider: AiProvider::OpenAi, raw: msg, text, calls })
}

// ---------------------------------------------------------------------------------------- Gemini

fn gemini(key: &str, model: &str, system: &str, history: &[Turn], tools: &[ToolDef], stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut contents = Vec::new();
    for t in history {
        match t {
            Turn::User { full, .. } => contents.push(json!({"role": "user", "parts": [{"text": full}]})),
            Turn::Assistant { provider: AiProvider::Gemini, raw, .. } => contents.push(json!({"role": "model", "parts": raw})),
            Turn::Assistant { text, calls, .. } => {
                let mut parts = Vec::new();
                if !text.is_empty() {
                    parts.push(json!({"text": text}));
                }
                for c in calls {
                    parts.push(json!({"functionCall": {"name": c.name, "args": c.args}}));
                }
                contents.push(json!({"role": "model", "parts": parts}));
            }
            Turn::Results(rs) => {
                let parts: Vec<Value> = rs
                    .iter()
                    .map(|r| {
                        let key = if r.is_error { "error" } else { "result" };
                        json!({"functionResponse": {"name": r.name, "response": {key: r.content}}})
                    })
                    .collect();
                contents.push(json!({"role": "user", "parts": parts}));
            }
        }
    }
    let decls: Vec<Value> = tools
        .iter()
        .map(|t| {
            // Gemini rejects an object schema with no properties: leave `parameters` out instead.
            if t.schema["properties"].as_object().is_some_and(|p| p.is_empty()) {
                json!({"name": t.name, "description": t.description})
            } else {
                json!({"name": t.name, "description": t.description, "parameters": t.schema})
            }
        })
        .collect();
    let body = json!({
        "systemInstruction": {"parts": [{"text": system}]},
        "contents": contents,
        "tools": [{"functionDeclarations": decls}],
    });
    let url = format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse");
    let reader = post_stream(&url, &[("x-goog-api-key", key)], &body, "Gemini")?;
    parse_gemini_sse(reader, stop, on_delta)
}

fn parse_gemini_sse(reader: impl std::io::Read, stop: &AtomicBool, on_delta: &dyn Fn(&str)) -> Result<Turn> {
    let mut parts: Vec<Value> = Vec::new();
    let mut text = String::new();
    let mut calls = Vec::new();
    let mut finish_reason: Option<String> = None;
    let mut block_reason: Option<String> = None;

    read_sse(reader, stop, |data| {
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        if let Some(why) = v["promptFeedback"]["blockReason"].as_str() {
            block_reason = Some(why.to_string());
        }
        let cand = &v["candidates"][0];
        if let Some(why) = cand["finishReason"].as_str() {
            finish_reason = Some(why.to_string());
        }
        for p in cand["content"]["parts"].as_array().into_iter().flatten() {
            let is_thought = p["thought"].as_bool() == Some(true);
            if !is_thought {
                if let Some(t) = p["text"].as_str() {
                    text.push_str(t);
                    on_delta(t);
                }
                if let Some(fc) = p.get("functionCall") {
                    let id = fc["id"].as_str().map(String::from).unwrap_or_else(|| format!("g{}", calls.len()));
                    calls.push(ToolCall { id, name: fc["name"].as_str().unwrap_or("").into(), args: fc["args"].clone() });
                }
            }
            // Merge adjacent plain text parts (without thoughtSignature) so `raw` stays compact.
            let can_merge = p.get("text").is_some()
                && p.get("thoughtSignature").is_none()
                && p.get("functionCall").is_none()
                && parts.last().is_some_and(|prev| {
                    prev.get("text").is_some()
                        && prev.get("thoughtSignature").is_none()
                        && prev.get("functionCall").is_none()
                        && (prev["thought"].as_bool() == Some(true)) == is_thought
                });
            if can_merge {
                if let (Some(prev), Some(t)) = (parts.last_mut(), p["text"].as_str()) {
                    let cur = prev["text"].as_str().unwrap_or("").to_string();
                    prev["text"] = json!(format!("{cur}{t}"));
                }
            } else {
                parts.push(p.clone());
            }
        }
        Ok(())
    })?;

    if finish_reason.is_none() && block_reason.is_none() && !stop.load(Ordering::Relaxed) {
        bail!(CUT_OFF);
    }
    if text.is_empty() && calls.is_empty() && !stop.load(Ordering::Relaxed) {
        let why = block_reason.or(finish_reason).unwrap_or_else(|| "empty reply".into());
        bail!("Gemini returned no answer ({why}).");
    }
    Ok(Turn::Assistant { provider: AiProvider::Gemini, raw: Value::Array(parts), text, calls })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gemini_versions_sort_newest_pro_first() {
        let mut v = vec!["gemini-2.5-flash", "gemini-3-pro-preview", "gemini-2.5-pro", "gemini-3-flash"];
        v.sort_by(|a, b| version_key(b).partial_cmp(&version_key(a)).unwrap());
        assert_eq!(v, ["gemini-3-pro-preview", "gemini-3-flash", "gemini-2.5-pro", "gemini-2.5-flash"]);
    }

    /// Hits the real APIs with an invalid key: checks URLs, headers and error parsing.
    /// Run with `cargo test -- --ignored live_`.
    #[test]
    #[ignore]
    fn live_bad_key_errors_are_readable() {
        let tools = vec![ToolDef { name: "list_panes", description: "List panes.", schema: json!({"type": "object", "properties": {}, "required": []}) }];
        let history = vec![Turn::User { shown: "hi".into(), full: "hi".into() }];
        for (p, model) in [(AiProvider::Anthropic, "claude-opus-5-5"), (AiProvider::OpenAi, "gpt-5"), (AiProvider::Gemini, "gemini-2.5-flash")] {
            let e = send(p, "invalid-key-for-test", model, "test", &history, &tools).unwrap_err().to_string();
            println!("{p:?} send: {e}");
            assert!(e.contains(p.name()), "{e}");
            let e = list_models(p, "invalid-key-for-test").unwrap_err().to_string();
            println!("{p:?} models: {e}");
        }
    }

    #[test]
    fn anthropic_ids_are_sanitized() {
        assert_eq!(safe_id("call_abc-1"), "call_abc-1");
        assert_eq!(safe_id("g:0"), "g_0");
        assert_eq!(safe_id(""), "call");
    }

    #[test]
    fn sse_parsers_stream_text_and_tools() {
        let stop = AtomicBool::new(false);
        let chunks = std::cell::RefCell::new(String::new());

        // Anthropic
        let a_sse = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello \"}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"world\"}}\n",
            "data: {\"type\":\"content_block_start\",\"index\":1,\"content_block\":{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"list_panes\",\"input\":{}}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":1,\"delta\":{\"type\":\"input_json_delta\",\"partial_json\":\"{}\"}}\n",
            "data: {\"type\":\"content_block_stop\",\"index\":1}\n",
            "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"tool_use\"}}\n",
            "data: {\"type\":\"message_stop\"}\n",
        );
        let Turn::Assistant { text, calls, .. } = parse_anthropic_sse(a_sse.as_bytes(), &stop, &|s| chunks.borrow_mut().push_str(s)).unwrap() else { panic!() };
        assert_eq!(text, "Hello world");
        assert_eq!(chunks.borrow().as_str(), "Hello world");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "list_panes");

        // OpenAI
        chunks.borrow_mut().clear();
        let o_sse = concat!(
            "data: {\"choices\":[{\"delta\":{\"content\":\"Hi \"}}]}\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"there\"}}]}\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n",
            "data: [DONE]\n",
        );
        let Turn::Assistant { text, .. } = parse_openai_sse(o_sse.as_bytes(), &stop, &|s| chunks.borrow_mut().push_str(s)).unwrap() else { panic!() };
        assert_eq!((text.as_str(), chunks.borrow().as_str()), ("Hi there", "Hi there"));

        // Gemini
        chunks.borrow_mut().clear();
        let g_sse = concat!(
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"One \"}]}}]}\n",
            "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"two\"}]},\"finishReason\":\"STOP\"}]}\n",
        );
        let Turn::Assistant { text, .. } = parse_gemini_sse(g_sse.as_bytes(), &stop, &|s| chunks.borrow_mut().push_str(s)).unwrap() else { panic!() };
        assert_eq!((text.as_str(), chunks.borrow().as_str()), ("One two", "One two"));
    }

    /// A connection that closes in the middle of a reply (a proxy, a dropped network, a server
    /// restart) ends the stream like a finished one. Each API says when it has finished; without
    /// that the reply is an error, so the message goes back to the input box, not into the
    /// conversation as if the model had said only that much.
    #[test]
    fn a_reply_cut_off_before_its_end_is_an_error_not_an_answer() {
        let stop = AtomicBool::new(false);
        let none = |_: &str| {};
        let a = concat!(
            "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n",
            "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"First, delete\"}}\n",
        );
        let o = "data: {\"choices\":[{\"delta\":{\"content\":\"First, delete\"}}]}\n";
        let g = "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"First, delete\"}]}}]}\n";
        let cut = |r: Result<Turn>| r.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(cut(parse_anthropic_sse(a.as_bytes(), &stop, &none)).contains("cut off"), "Anthropic took a cut stream as the answer");
        assert!(cut(parse_openai_sse(o.as_bytes(), &stop, &none)).contains("cut off"), "OpenAI took a cut stream as the answer");
        assert!(cut(parse_gemini_sse(g.as_bytes(), &stop, &none)).contains("cut off"), "Gemini took a cut stream as the answer");
        // Either a finish reason or [DONE] ends an OpenAI stream, and a refused Gemini prompt ends with its reason.
        assert!(parse_openai_sse(format!("{o}data: [DONE]\n").as_bytes(), &stop, &none).is_ok());
        let finished = format!("{o}data: {{\"choices\":[{{\"delta\":{{}},\"finish_reason\":\"length\"}}]}}\n");
        assert!(parse_openai_sse(finished.as_bytes(), &stop, &none).is_ok());
        let blocked = parse_gemini_sse("data: {\"promptFeedback\":{\"blockReason\":\"SAFETY\"}}\n".as_bytes(), &stop, &none);
        assert!(cut(blocked).contains("SAFETY"));
        // Stopped by the user: not an error.
        stop.store(true, Ordering::Relaxed);
        assert!(parse_anthropic_sse(a.as_bytes(), &stop, &none).is_ok());
        assert!(parse_openai_sse(o.as_bytes(), &stop, &none).is_ok());
        assert!(parse_gemini_sse(g.as_bytes(), &stop, &none).is_ok());
    }

    /// A long reply streams for as long as it takes; only a connection that goes quiet fails.
    /// (`agent()` gives up after 5 minutes of silence; here the same agent waits 400 ms.)
    #[test]
    fn a_long_reply_is_not_cut_at_a_fixed_time_but_a_silent_one_is() {
        use std::io::{Read, Write};
        let serve = |pause: u64, chunks: usize| {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let url = format!("http://{}/", l.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut s, _) = l.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n");
                for i in 0..chunks {
                    std::thread::sleep(Duration::from_millis(pause));
                    let _ = s.write_all(format!("data: {i}\n").as_bytes());
                }
            });
            url
        };
        let read = |url: String| -> std::io::Result<String> {
            let mut body = String::new();
            agent_for(Duration::from_millis(400)).get(&url).call().map_err(std::io::Error::other)?.into_reader().read_to_string(&mut body)?;
            Ok(body)
        };
        // 12 pieces, 150 ms apart: 1.8 s in all, never quiet for 400 ms.
        let body = read(serve(150, 12)).expect("a reply that kept coming was cut off");
        assert_eq!(body.lines().count(), 12);
        // Quiet for 1.2 s after the headers: given up.
        assert!(read(serve(1200, 1)).is_err(), "a silent connection was waited on");
    }
}
