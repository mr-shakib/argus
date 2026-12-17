//! Speech to text: local Whisper for English, Sarvam (saaras:v4) for Bangla and other Indic speech.
use crate::config::Config;
use anyhow::{Context, Result};
use std::path::Path;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

pub struct Heard {
    pub text: String,
    /// Language Whisper detected ("en", "bn", ...).
    pub detected: String,
    /// Which engine produced `text`.
    pub engine: &'static str,
}

pub struct Stt {
    ctx: WhisperContext,
    sarvam_key: Option<String>,
    http: reqwest::Client,
}

impl Stt {
    pub fn load(cfg: &Config) -> Result<Self> {
        whisper_rs::install_logging_hooks(); // routes whisper.cpp's chatter into `log` (silent: no logger installed)
        let path = cfg.whisper_model_path();
        let mut cp = WhisperContextParameters::default();
        cp.flash_attn(true);
        let ctx = WhisperContext::new_with_params(&path, cp)
            .with_context(|| format!("loading Whisper model {}", path.display()))?;
        Ok(Self { ctx, sarvam_key: cfg.sarvam_api_key.clone(), http: reqwest::Client::new() })
    }

    fn whisper(&self, samples: &[f32]) -> Result<(String, String)> {
        let mut st = self.ctx.create_state()?;
        let mut p = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        p.set_language(Some("auto"));
        p.set_n_threads(std::thread::available_parallelism().map(|n| n.get().min(8) as i32).unwrap_or(4));
        p.set_print_progress(false);
        p.set_print_realtime(false);
        p.set_print_special(false);
        p.set_print_timestamps(false);
        p.set_no_timestamps(true);
        p.set_single_segment(true);
        // Whisper encodes a fixed 30 s window (audio_ctx 1500) even for a 3 s command.
        // Shrinking it to the clip length makes short commands several times faster on CPU.
        let secs = samples.len() as f32 / 16000.0;
        p.set_audio_ctx(((secs * 50.0).ceil() as i32 + 64).clamp(256, 1500));
        st.full(p, samples)?;
        let lang = whisper_rs::get_lang_str(st.full_lang_id_from_state()).unwrap_or("en").to_string();
        let mut text = String::new();
        for i in 0..st.full_n_segments() {
            if let Some(seg) = st.get_segment(i) {
                text.push_str(&seg.to_str_lossy().map(|c| c.to_string()).unwrap_or_default());
            }
        }
        Ok((text.trim().to_string(), lang))
    }

    async fn sarvam(&self, key: &str, wav: &Path) -> Result<String> {
        let bytes = tokio::fs::read(wav).await?;
        let form = reqwest::multipart::Form::new()
            .part("file", reqwest::multipart::Part::bytes(bytes).file_name("speech.wav").mime_str("audio/wav")?)
            .text("model", "saaras:v4")
            .text("language_code", "unknown");
        let resp = self.http.post("https://api.sarvam.ai/speech-to-text")
            .header("api-subscription-key", key)
            .multipart(form)
            .timeout(std::time::Duration::from_secs(30))
            .send().await.context("Sarvam request failed")?;
        let status = resp.status();
        let v: serde_json::Value = resp.json().await.context("Sarvam returned non-JSON")?;
        anyhow::ensure!(status.is_success(), "Sarvam error {status}: {v}");
        Ok(v["transcript"].as_str().unwrap_or("").trim().to_string())
    }

    /// English stays on this machine; anything else goes to Sarvam when a key is set.
    pub async fn transcribe(&self, wav: &Path) -> Result<Heard> {
        let samples = crate::audio::load_wav(wav)?;
        let s2 = samples.clone();
        let ctx: &Stt = self;
        // Whisper is CPU-heavy: run it off the async threads.
        let (text, detected) = tokio::task::block_in_place(|| ctx.whisper(&s2))?;
        if detected != "en" {
            if let Some(k) = &self.sarvam_key {
                match self.sarvam(k, wav).await {
                    Ok(t) if !t.is_empty() => return Ok(Heard { text: t, detected, engine: "sarvam" }),
                    Ok(_) => {}
                    Err(e) => eprintln!("Sarvam failed, using Whisper's text: {e:#}"),
                }
            }
        }
        Ok(Heard { text, detected, engine: "whisper" })
    }
}
