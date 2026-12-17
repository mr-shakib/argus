mod a11y;
mod agent;
mod apps;
mod audio;
mod stt;
mod voice;
mod bridge;
mod config;
mod frames;
mod keys;
mod llm;
mod marks;
mod portal;
mod screen;

use anyhow::Result;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(name = "argus", about = "Argus: control your Linux desktop by voice or text")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Check portals, accessibility, bridge and API key.
    Doctor,
    /// Ask GNOME once for permission to control mouse and keyboard (saved for later runs).
    Grant,
    /// Print the focused window's accessibility elements.
    Tree {
        /// Wait this many seconds first (to switch to another window).
        #[arg(long, default_value_t = 0)]
        delay: u64,
        /// Read the window whose title contains this text instead of the focused one.
        #[arg(long)]
        window: Option<String>,
    },
    /// Play the overlay animations on the focused window (no model calls).
    Demo,
    /// Reload the bridge's overlay.js live (after copying a new version into the extension folder).
    FxReload,
    /// Save a screenshot with numbered element boxes.
    Shot {
        out: std::path::PathBuf,
        /// No element boxes, just the screen.
        #[arg(long)]
        plain: bool,
        /// Read the frame from the live screen stream (timed), not the Screenshot portal.
        #[arg(long)]
        stream: bool,
        #[arg(long, default_value_t = 0)]
        delay: u64,
    },
    /// Run an accessibility action on an element from `tree` (no mouse): press it, or insert text.
    Act {
        #[arg(long)]
        window: Option<String>,
        element: usize,
        /// "press" or "insert"
        what: String,
        text: Option<String>,
    },
    /// Voice mode: wait for the Super+Alt+A shortcut, record, transcribe, run the task.
    Listen,
    /// Toggle recording in the running listener (what the shortcut calls).
    Ptt,
    /// Run a typed task through the background listener (what the command bar calls).
    Task {
        #[arg(required = true, num_args = 1..)]
        text: Vec<String>,
    },
    /// Open the command bar (Super+Alt+Space); falls back to a dialog without the extension.
    Open,
    /// Install the Super+Alt+A shortcut and start the listener at login.
    SetupVoice,
    /// Transcribe a 16 kHz WAV file (tests speech-to-text).
    Hear { wav: std::path::PathBuf },
    /// Click at screen coordinates.
    Click { x: i32, y: i32 },
    /// Press a key combo, e.g. "ctrl+l".
    Key { combo: String },
    /// Type text.
    Type { text: String },
    /// Do a task: argus run "open Files and go to Downloads".
    Run {
        task: Vec<String>,
        /// Seconds to wait before starting (time to focus the target window).
        #[arg(long, default_value_t = 0)]
        delay: u64,
    },
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let cfg = config::Config::load()?;
    match cli.cmd {
        Cmd::Doctor => doctor(&cfg).await,
        Cmd::Grant => {
            println!("A GNOME dialog will ask to allow remote control. Choose your screen and click Share/Allow.");
            let input = portal::Input::connect().await?;
            println!("granted: screen {}x{}; permission saved, later runs will not ask again", input.size.0, input.size.1);
            Ok(())
        }
        Cmd::Tree { delay, window } => {
            sleep(delay).await;
            let br = bridge::Bridge::connect().await;
            let focus = match &br { Some(b) => b.focused_window().await?, None => None };
            let snap = a11y::A11y::connect().await?.snapshot_of(focus.as_ref(), window.as_deref()).await?;
            println!("window \"{}\" app {} boxes_known={}", snap.window_title, snap.app_name, snap.boxes_known);
            for e in &snap.elements {
                println!("{}  {:?}", e.line(), e.rect);
            }
            Ok(())
        }
        Cmd::Demo => demo().await,
        Cmd::FxReload => {
            let b = bridge::Bridge::connect().await.ok_or_else(|| anyhow::anyhow!("bridge extension not running"))?;
            println!("{}", b.reload_overlay().await?);
            Ok(())
        }
        Cmd::Shot { out, delay, plain, stream } => {
            sleep(delay).await;
            if stream {
                let t = std::time::Instant::now();
                let input = portal::Input::connect().await?;
                let mut f = input.frames().await?;
                let first = f.snap().await?;
                let t1 = t.elapsed();
                let t2 = std::time::Instant::now();
                let img = f.snap().await?;
                println!("stream: connect+first frame {:?}, next frame {:?}, {}x{}", t1, t2.elapsed(), img.width(), img.height());
                let t3 = std::time::Instant::now();
                let _ = screen::capture().await?;
                println!("screenshot portal for comparison: {:?}", t3.elapsed());
                drop(first);
                img.save(&out)?;
                println!("saved {}", out.display());
                return Ok(());
            }
            if plain {
                screen::capture().await?.save(&out)?;
                println!("saved {}", out.display());
                return Ok(());
            }
            let br = bridge::Bridge::connect().await;
            let focus = match &br { Some(b) => b.focused_window().await?, None => None };
            let snap = a11y::A11y::connect().await?.snapshot(focus.as_ref()).await?;
            let img = screen::capture().await?;
            let marked = marks::draw(&img, &snap.elements, marks::load_font().as_ref());
            marked.save(&out)?;
            println!("saved {} ({} elements, boxes_known={})", out.display(), snap.elements.len(), snap.boxes_known);
            Ok(())
        }
        Cmd::Act { window, element, what, text } => {
            let a = a11y::A11y::connect().await?;
            let snap = a.snapshot_of(None, window.as_deref()).await?;
            let el = snap.get(element).ok_or_else(|| anyhow::anyhow!("no element {element}"))?;
            println!("{}", el.line());
            let ok = match what.as_str() {
                "press" => a.do_default_action(el).await?,
                "insert" => a.insert_text(el, text.as_deref().unwrap_or_default()).await?,
                other => anyhow::bail!("unknown '{other}'"),
            };
            println!("result: {ok}");
            Ok(())
        }
        Cmd::Listen => voice::listen(cfg).await,
        Cmd::Ptt => voice::poke("toggle").await,
        Cmd::Task { text } => voice::submit_task(cfg, &text.join(" ")).await,
        Cmd::Open => {
            if let Some(b) = bridge::Bridge::connect().await {
                if b.show_launcher().await.is_ok() { return Ok(()); }
            }
            let out = std::process::Command::new("zenity")
                .args(["--entry", "--title=Argus", "--width=520", "--text=Tell Argus what to do:"]).output()?;
            let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if text.is_empty() { return Ok(()); }
            voice::submit_task(cfg, &text).await
        }
        Cmd::SetupVoice => voice::setup(),
        Cmd::Hear { wav } => {
            let t = std::time::Instant::now();
            let stt = stt::Stt::load(&cfg)?;
            let load = t.elapsed();
            let t = std::time::Instant::now();
            let h = stt.transcribe(&wav).await?;
            println!("[{} via {}, model load {:.1}s, transcribe {:.1}s] {}", h.detected, h.engine, load.as_secs_f32(), t.elapsed().as_secs_f32(), h.text);
            Ok(())
        }
        // One-shot commands: give the new portal session a moment before and after, or GNOME drops the events.
        Cmd::Click { x, y } => one_shot(|i| Box::pin(async move { i.click(x, y, portal::Button::Left, 1).await })).await,
        Cmd::Key { combo } => one_shot(|i| Box::pin(async move { i.combo(&combo).await })).await,
        Cmd::Type { text } => one_shot(|i| Box::pin(async move { i.type_text(&text).await })).await,
        Cmd::Run { task, delay } => {
            let task = task.join(" ");
            anyhow::ensure!(!task.trim().is_empty(), "give a task");
            let mut ag = agent::Agent::new(cfg).await?;
            sleep(delay).await;
            match ag.run(&task).await {
                Ok(msg) => { println!("✓ {msg}"); Ok(()) }
                Err(e) => { eprintln!("✗ {e:#}"); std::process::exit(1) }
            }
        }
    }
}

async fn one_shot<F>(f: F) -> Result<()>
where F: for<'a> FnOnce(&'a portal::Input) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<()>> + 'a>> {
    let input = portal::Input::connect().await?;
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    f(&input).await?;
    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    Ok(())
}

async fn demo() -> Result<()> {
    use std::time::Duration;
    let b = bridge::Bridge::connect().await.ok_or_else(|| anyhow::anyhow!("bridge extension not running"))?;
    anyhow::ensure!(b.animated, "bridge is older than v3: log out and in to load the animation layer");
    let w = b.focused_window().await?.map(|f| f.frame).unwrap_or((360, 200, 1200, 700));
    let (x, y, ww, hh) = w;
    let pause = |ms| tokio::time::sleep(Duration::from_millis(ms));
    b.status("🎙 Listening… press Super+Alt+A again when done").await;
    pause(2200).await;
    b.status("… transcribing").await;
    pause(1200).await;
    b.status("Heard (en): save the report").await;
    pause(1200).await;
    b.status("Looking… (step 1)").await;
    b.look(w).await;
    pause(1800).await;
    let btn = (x + ww / 2 - 60, y + hh / 3, 120, 34);
    b.status("Click the Save button").await;
    b.target(btn, "Save").await;
    b.glide(btn.0 + 60, btn.1 + 17, 300).await;
    pause(380).await;
    b.ripple(btn.0 + 60, btn.1 + 17).await;
    pause(1200).await;
    b.status("Looking… (step 2)").await;
    b.look(w).await;
    pause(1600).await;
    let field = (x + 60, y + hh / 2, ww - 120, 32);
    b.status("Type the file name").await;
    b.target(field, "File name").await;
    b.glide(field.0 + 40, field.1 + 16, 300).await;
    pause(380).await;
    b.ripple(field.0 + 40, field.1 + 16).await;
    b.typing(true).await;
    pause(1600).await;
    b.typing(false).await;
    b.status("Looking… (step 3)").await;
    b.look(w).await;
    pause(1400).await;
    b.status("Waiting for your OK: Replace the existing report.pdf").await;
    pause(2000).await;
    b.finish(true, "✓ Saved report.pdf").await;
    pause(3200).await;
    Ok(())
}

async fn sleep(s: u64) {
    if s > 0 { tokio::time::sleep(std::time::Duration::from_secs(s)).await; }
}

async fn doctor(cfg: &config::Config) -> Result<()> {
    let ok = |b: bool| if b { "ok " } else { "-- " };
    let a11y_on = atspi::connection::read_session_accessibility().await.unwrap_or(false);
    println!("{}accessibility enabled", ok(a11y_on));
    match a11y::A11y::connect().await {
        Ok(a) => {
            println!("ok accessibility bus reachable");
            match a.snapshot(None).await {
                Ok(s) => println!("ok focused window \"{}\": {} elements", s.window_title, s.elements.len()),
                Err(e) => println!("-- focused window not readable ({e}); fine if no app window is focused"),
            }
        }
        Err(e) => println!("-- accessibility bus: {e}"),
    }
    let br = bridge::Bridge::connect().await;
    println!("{}bridge extension{}", ok(br.is_some()), if br.is_none() { " (install, then log out and in once)" } else { "" });
    if cfg.is_local() {
        println!("{}local model {} at {}", ok(true), cfg.model, cfg.base_url);
    } else {
        println!("{}API key for {} ({})", ok(cfg.api_key().is_ok()), cfg.base_url, cfg.model);
    }
    println!("{}remote-desktop permission saved", ok(config::load_restore_token().is_some()));
    Ok(())
}
