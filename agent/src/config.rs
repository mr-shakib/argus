//! Settings and small state files under ~/.config/argus.
use anyhow::{Context, Result};
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Config {
    /// API key for the model server (DeepSeek by default). Not needed for a local server.
    #[serde(alias = "api_key")]
    pub deepseek_api_key: Option<String>,
    /// Sent as "reasoning_effort" when set, e.g. "none" to switch off thinking on local models.
    pub reasoning_effort: Option<String>,
    pub model: String,
    pub base_url: String,
    pub max_steps: usize,
    /// Keep marked screenshots of each step on disk (off by default: privacy rule P-1).
    pub save_screenshots: bool,
    /// Apps the agent must never operate (matched case-insensitively against app name / window title / wm_class).
    pub denied_apps: Vec<String>,
    /// Sarvam key for Bangla speech (optional; without it Whisper handles Bangla, poorly).
    pub sarvam_api_key: Option<String>,
    /// Whisper ggml model file; default is large-v3-turbo q5_0 in the data folder.
    pub whisper_model: Option<String>,
    /// When to send a screenshot to the model: "auto" (only when the element list is not enough),
    /// "always", or "never". Env ARGUS_VISION overrides.
    #[serde(default = "default_vision")]
    pub vision: String,
}

fn default_vision() -> String { "auto".into() }

impl Default for Config {
    fn default() -> Self {
        Self {
            deepseek_api_key: None,
            reasoning_effort: None,
            model: "deepseek-flash".into(),
            base_url: "https://api.deepseek.com".into(),
            max_steps: 25,
            save_screenshots: false,
            vision: default_vision(),
            denied_apps: ["keepass", "bitwarden", "1password", "seahorse", "passwords and keys", "bank", "bkash", "nagad"]
                .iter().map(|s| s.to_string()).collect(),
            sarvam_api_key: None,
            whisper_model: None,
        }
    }
}

pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    migrate(base.join("desktop-agent"), base.join("argus"))
}

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"));
    migrate(base.join("desktop-agent"), base.join("argus"))
}

/// The prototype was called desktop-agent: move its folder to the new name once.
fn migrate(old: PathBuf, new: PathBuf) -> PathBuf {
    if !new.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &new);
    }
    new
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = config_dir().join("config.json");
        let mut cfg: Config = if path.exists() {
            let raw = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
            serde_json::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?
        } else {
            Config::default()
        };
        if let Ok(k) = std::env::var("SARVAM_API_KEY") {
            if !k.trim().is_empty() { cfg.sarvam_api_key = Some(k.trim().to_string()); }
        }
        for (var, slot) in [("ARGUS_BASE_URL", &mut cfg.base_url), ("ARGUS_MODEL", &mut cfg.model)] {
            if let Ok(v) = std::env::var(var) { if !v.trim().is_empty() { *slot = v.trim().to_string(); } }
        }
        if let Ok(v) = std::env::var("ARGUS_REASONING_EFFORT") {
            if !v.trim().is_empty() { cfg.reasoning_effort = Some(v.trim().to_string()); }
        }
        if let Ok(v) = std::env::var("ARGUS_VISION") {
            if !v.trim().is_empty() { cfg.vision = v.trim().to_lowercase(); }
        }
        if let Ok(k) = std::env::var("DEEPSEEK_API_KEY") {
            if !k.trim().is_empty() { cfg.deepseek_api_key = Some(k.trim().to_string()); }
        }
        Ok(cfg)
    }

    pub fn whisper_model_path(&self) -> PathBuf {
        // Without a GPU build, large-v3-turbo takes ~17 s per command on this CPU; small takes ~3 s.
        let default = if cfg!(feature = "gpu") { "models/ggml-large-v3-turbo-q5_0.bin" } else { "models/ggml-small-q5_1.bin" };
        self.whisper_model.as_ref().map(PathBuf::from).unwrap_or_else(|| data_dir().join(default))
    }

    /// A model server on this machine (Ollama, llama.cpp, LM Studio): no key, more patience.
    pub fn is_local(&self) -> bool {
        let u = self.base_url.to_lowercase();
        ["://localhost", "://127.", "://[::1]", "://0.0.0.0"].iter().any(|h| u.contains(h))
    }

    pub fn api_key(&self) -> Result<&str> {
        if self.deepseek_api_key.is_none() && self.is_local() { return Ok("none"); }
        self.deepseek_api_key.as_deref().context(
            "no DeepSeek key: set DEEPSEEK_API_KEY or put \"deepseek_api_key\" in ~/.config/argus/config.json")
    }
}

fn token_path() -> PathBuf { config_dir().join("remote_desktop.token") }

pub fn load_restore_token() -> Option<String> {
    std::fs::read_to_string(token_path()).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn save_restore_token(token: &str) -> Result<()> {
    std::fs::create_dir_all(config_dir())?;
    let p = token_path();
    std::fs::write(&p, token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
