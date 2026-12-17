//! DeepSeek (OpenAI-compatible) client for choosing the next action.
use crate::config::Config;
use anyhow::{Context, Result};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};

/// Accepts 7, 7.0 or "7" (the model is not always consistent).
fn lenient<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where D: serde::Deserializer<'de>, T: std::str::FromStr + TryFrom<i64> {
    let v: Option<Value> = Option::deserialize(d)?;
    Ok(match v {
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)).and_then(|i| T::try_from(i).ok()),
        Some(Value::String(s)) => s.trim().trim_start_matches('[').trim_end_matches(']').parse().ok(),
        _ => None,
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct Decision {
    #[serde(default)]
    pub thought: String,
    pub action: String,
    #[serde(default, deserialize_with = "lenient")]
    pub element: Option<usize>,
    #[serde(default, deserialize_with = "lenient")]
    pub x: Option<i32>,
    #[serde(default, deserialize_with = "lenient")]
    pub y: Option<i32>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub keys: Option<String>,
    #[serde(default)]
    pub direction: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub amount: Option<i32>,
    #[serde(default, deserialize_with = "lenient")]
    pub window_id: Option<u32>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub seconds: Option<f32>,
    #[serde(default)]
    pub irreversible: bool,
    #[serde(default)]
    pub description: String,
}

#[derive(Debug, Default, Clone, Copy)]
pub struct Usage { pub prompt: u64, pub completion: u64, pub calls: u32 }

impl Usage {
    pub fn add(&mut self, o: Usage) { self.prompt += o.prompt; self.completion += o.completion; self.calls += o.calls; }
}

pub struct Llm {
    http: reqwest::Client,
    url: String,
    key: String,
    model: String,
    reasoning_effort: Option<String>,
}

impl Llm {
    pub fn new(cfg: &Config) -> Result<Self> {
        Ok(Self {
            // A local model may need to load into memory on the first call.
            http: reqwest::Client::builder().timeout(std::time::Duration::from_secs(if cfg.is_local() { 300 } else { 90 })).build()?,
            url: format!("{}/chat/completions", cfg.base_url.trim_end_matches('/')),
            key: cfg.api_key()?.to_string(),
            model: cfg.model.clone(),
            reasoning_effort: cfg.reasoning_effort.clone(),
        })
    }

    /// One decision; retries once when the reply is cut off or not a valid action.
    pub async fn decide(&self, system: &str, user_text: &str, jpeg: Option<&[u8]>) -> Result<(Decision, Usage)> {
        let mut total = Usage::default();
        let mut last_err = None;
        for _attempt in 0..2 {
            match self.decide_once(system, user_text, jpeg).await {
                Ok((d, u)) => { total.add(u); return Ok((d, total)); }
                Err((e, u)) => { total.add(u); last_err = Some(e); }
            }
        }
        Err(last_err.unwrap())
    }

    async fn decide_once(&self, system: &str, user_text: &str, jpeg: Option<&[u8]>) -> std::result::Result<(Decision, Usage), (anyhow::Error, Usage)> {
        self.call(system, user_text, jpeg).await
    }

    async fn call(&self, system: &str, user_text: &str, jpeg: Option<&[u8]>) -> std::result::Result<(Decision, Usage), (anyhow::Error, Usage)> {
        let none = Usage::default();
        let mut content = vec![json!({"type": "text", "text": user_text})];
        if let Some(bytes) = jpeg {
            let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
            content.push(json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{b64}"), "detail": "high"}}));
        }
        let mut body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": content}
            ],
            "response_format": {"type": "json_object"},
            "temperature": 0,
            // deepseek-flash reasons before answering and those tokens count here (700 was too few).
            "max_tokens": 4000
        });
        if let Some(r) = &self.reasoning_effort { body["reasoning_effort"] = json!(r); }
        let resp = self.http.post(&self.url).bearer_auth(&self.key).json(&body).send().await
            .context("model request failed").map_err(|e| (e, none))?;
        let status = resp.status();
        let v: Value = resp.json().await.context("model server returned non-JSON").map_err(|e| (e, none))?;
        if !status.is_success() {
            return Err((anyhow::anyhow!("model server error {status}: {}", v.get("error").map(|e| e.to_string()).unwrap_or_else(|| v.to_string())), none));
        }
        let usage = Usage {
            prompt: v["usage"]["prompt_tokens"].as_u64().unwrap_or(0),
            completion: v["usage"]["completion_tokens"].as_u64().unwrap_or(0),
            calls: 1,
        };
        let finish = v["choices"][0]["finish_reason"].as_str().unwrap_or("");
        let mut text = v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string();
        if text.trim().is_empty() {
            // Sometimes the model writes its JSON only inside its reasoning; take the last action object there.
            let reasoning = v["choices"][0]["message"]["reasoning_content"].as_str().unwrap_or("");
            match last_action_json(reasoning) {
                Some(j) => text = j,
                None => return Err((anyhow::anyhow!("empty model reply (finish_reason={finish})"), usage)),
            }
        }
        let text = text.as_str();
        let cleaned = text.trim().trim_start_matches("```json").trim_start_matches("```").trim_end_matches("```").trim();
        // The model sometimes plans ahead and sends several objects; act on the first, then look again.
        match serde_json::Deserializer::from_str(cleaned).into_iter::<Decision>().next() {
            Some(Ok(mut d)) => { d.normalise(); Ok((d, usage)) }
            Some(Err(e)) => Err((anyhow::anyhow!("model reply was not a valid action ({e}, finish_reason={finish}): {text}"), usage)),
            None => Err((anyhow::anyhow!("empty model reply"), usage)),
        }
    }
}

impl Decision {
    /// Small models put the argument inside "action": "click {43}", "type {hello}", "key ctrl+l".
    pub fn normalise(&mut self) {
        let raw = self.action.trim().to_string();
        let Some((name, rest)) = raw.split_once(|c: char| c.is_whitespace() || c == '{' || c == '(' || c == '[') else {
            self.action = raw.to_lowercase();
            return;
        };
        let arg = rest.trim().trim_end_matches(['}', ')', ']']).trim().trim_matches(['"', '\'']).to_string();
        self.action = name.trim().to_lowercase();
        if arg.is_empty() { return; }
        match self.action.as_str() {
            "type" if self.text.is_none() => self.text = Some(arg),
            "key" if self.keys.is_none() => self.keys = Some(arg),
            "open_app" if self.app.is_none() => self.app = Some(arg),
            "save_as" if self.path.is_none() => self.path = Some(arg),
            _ if self.element.is_none() => self.element = arg.parse().ok(),
            _ => {}
        }
    }
}

/// Finds the last JSON object containing an "action" field inside free text.
fn last_action_json(text: &str) -> Option<String> {
    let mut found = None;
    for (i, _) in text.match_indices('{') {
        let mut it = serde_json::Deserializer::from_str(&text[i..]).into_iter::<Value>();
        if let Some(Ok(v)) = it.next() {
            if v.get("action").is_some() { found = Some(v.to_string()); }
        }
    }
    found
}
