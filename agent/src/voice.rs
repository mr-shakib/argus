//! Toggle-to-talk daemon. A GNOME custom shortcut runs `argus ptt`, which pokes this
//! daemon over a Unix socket: first press starts recording, second press stops it, then the
//! transcript is run as a task.
use crate::agent::{self, Agent};
use crate::bridge::Bridge;
use crate::config::Config;
use crate::{audio, stt::Stt};
use anyhow::{Context, Result};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

const MAX_RECORD_SECS: u64 = 20;

pub fn socket_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    dir.join("argus.sock")
}

/// Runs a typed task (from the command bar or `argus task`): in the listener if it is running,
/// otherwise right here with dialog prompts.
pub async fn submit_task(cfg: Config, text: &str) -> Result<()> {
    let text = text.trim();
    anyhow::ensure!(!text.is_empty(), "empty task");
    if let Ok(mut s) = UnixStream::connect(socket_path()).await {
        s.write_all(format!("task {}\n", serde_json::to_string(text)?).as_bytes()).await?;
        return Ok(());
    }
    agent::set_gui_prompts(!atty_stdin());
    let mut ag = Agent::new(cfg).await?;
    match ag.run(text).await {
        Ok(msg) => { println!("✓ {msg}"); Ok(()) }
        Err(e) => {
            if !atty_stdin() {
                let _ = std::process::Command::new("notify-send").args(["Argus stopped", &format!("{e:#}")]).status();
            }
            Err(e)
        }
    }
}

fn spawn_task(cfg: Config, text: String, busy: Arc<AtomicBool>) {
    busy.store(true, Ordering::SeqCst);
    tokio::spawn(async move {
        let res = async {
            let mut ag = Agent::new(cfg).await?;
            ag.run(&text).await
        }.await;
        match res {
            Ok(msg) => println!("✓ {msg}"),
            Err(e) => {
                eprintln!("✗ {e:#}");
                let _ = std::process::Command::new("notify-send").args(["Argus stopped", &format!("{e:#}")]).status();
            }
        }
        busy.store(false, Ordering::SeqCst);
    });
}

/// Sent by the keyboard shortcut.
pub async fn poke(cmd: &str) -> Result<()> {
    match UnixStream::connect(socket_path()).await {
        Ok(mut s) => { s.write_all(format!("{cmd}\n").as_bytes()).await?; Ok(()) }
        Err(_) => {
            let _ = std::process::Command::new("notify-send")
                .args(["Argus is not running", "Start it with: argus listen"]).status();
            anyhow::bail!("Argus listener is not running (start: argus listen)")
        }
    }
}

async fn say(bridge: &Option<Bridge>, text: &str) {
    println!("{text}");
    if let Some(b) = bridge { b.status(text).await; }
}

pub async fn listen(cfg: Config) -> Result<()> {
    agent::set_gui_prompts(!atty_stdin());
    let path = socket_path();
    if UnixStream::connect(&path).await.is_ok() { anyhow::bail!("another listener is already running"); }
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;
    println!("loading speech model {} …", cfg.whisper_model_path().display());
    let stt = Arc::new(Stt::load(&cfg)?);
    let bridge = Bridge::connect().await;
    let busy = Arc::new(AtomicBool::new(false));
    let wav = std::env::temp_dir().join(format!("argus-{}.wav", std::process::id()));
    println!("Argus is listening for the shortcut (Super+Alt+A). Ctrl+C to quit.");

    let mut rec: Option<audio::Recording> = None;
    loop {
        let deadline = async {
            match &rec {
                Some(r) => tokio::time::sleep(Duration::from_secs_f32((MAX_RECORD_SECS as f32 - r.seconds()).max(0.0))).await,
                None => std::future::pending::<()>().await,
            }
        };
        let cmd = tokio::select! {
            acc = listener.accept() => {
                let (s, _) = acc?;
                let mut line = String::new();
                let _ = BufReader::new(s).read_line(&mut line).await;
                line.trim().to_string()
            }
            _ = deadline => "toggle".to_string(),
        };
        if let Some(json) = cmd.strip_prefix("task ") {
            let Ok(text) = serde_json::from_str::<String>(json) else { continue };
            if busy.load(Ordering::SeqCst) || rec.is_some() {
                say(&bridge, "Argus is busy: move the mouse or press Ctrl+Super+Esc to stop the current task").await;
                continue;
            }
            println!("task: {text}");
            spawn_task(cfg.clone(), text, busy.clone());
            continue;
        }
        if cmd != "toggle" { continue; }

        if busy.load(Ordering::SeqCst) {
            say(&bridge, "Argus is busy with a task: move the mouse or press Ctrl+Super+Esc to stop it").await;
            continue;
        }
        match rec.take() {
            None => {
                rec = Some(audio::start(&wav)?);
                say(&bridge, "🎙 Listening… press Super+Alt+A again when done").await;
            }
            Some(r) => {
                let file = tokio::task::block_in_place(|| r.stop())?;
                say(&bridge, "… transcribing").await;
                let heard = match stt.transcribe(&file).await {
                    Ok(h) => h,
                    Err(e) => { say(&bridge, &format!("Could not transcribe: {e}")).await; continue; }
                };
                let _ = std::fs::remove_file(&file);
                let text = heard.text.trim().trim_end_matches('.').to_string();
                if text.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
                    say(&bridge, "Didn't catch that. Press Super+Alt+A and try again.").await;
                    tokio::time::sleep(Duration::from_secs(2)).await;
                    if let Some(b) = &bridge { b.hide().await; }
                    continue;
                }
                say(&bridge, &format!("Heard ({}): {text}", heard.detected)).await;
                tokio::time::sleep(Duration::from_millis(900)).await;

                spawn_task(cfg.clone(), text, busy.clone());
            }
        }
    }
}

fn atty_stdin() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal()
}

/// Adds the Super+Alt+A shortcut and an autostart entry for the listener.
pub fn setup() -> Result<()> {
    let exe = std::env::var("HOME").map(|h| format!("{h}/.local/bin/argus")).unwrap_or_else(|_| "argus".into());
    let base = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/argus/";
    let list = gsettings_get("org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings")?;
    if !list.contains(base) {
        let inner = list.trim().trim_start_matches("@as").trim().trim_start_matches('[').trim_end_matches(']').trim().to_string();
        let new = if inner.is_empty() { format!("['{base}']") } else { format!("[{inner}, '{base}']") };
        gsettings_set("org.gnome.settings-daemon.plugins.media-keys", None, "custom-keybindings", &new)?;
    }
    let schema = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
    gsettings_set(schema, Some(base), "name", "'Argus: talk'")?;
    gsettings_set(schema, Some(base), "command", &format!("'{exe} ptt'"))?;
    gsettings_set(schema, Some(base), "binding", "'<Super><Alt>a'")?;

    let autostart = PathBuf::from(std::env::var("HOME")?).join(".config/autostart");
    std::fs::create_dir_all(&autostart)?;
    std::fs::write(autostart.join("argus-listen.desktop"), format!(
        "[Desktop Entry]\nType=Application\nName=Argus listener\nComment=Voice commands for Argus (Super+Alt+A)\nExec={exe} listen\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n"))?;
    println!("shortcut Super+Alt+A → '{exe} ptt'; listener starts at login (~/.config/autostart/argus-listen.desktop)");
    Ok(())
}

fn gsettings_get(schema: &str, key: &str) -> Result<String> {
    let o = std::process::Command::new("gsettings").args(["get", schema, key]).output()?;
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn gsettings_set(schema: &str, path: Option<&str>, key: &str, value: &str) -> Result<()> {
    let target = match path { Some(p) => format!("{schema}:{p}"), None => schema.to_string() };
    let st = std::process::Command::new("gsettings").args(["set", &target, key, value]).status()?;
    anyhow::ensure!(st.success(), "gsettings set {target} {key} failed");
    Ok(())
}
