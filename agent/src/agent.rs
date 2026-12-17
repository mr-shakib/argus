//! The plan → act → verify loop.
use crate::a11y::{truncate, A11y, Element, Snapshot};
use crate::bridge::{Bridge, WindowInfo};
use crate::config::{data_dir, Config};
use crate::llm::{Decision, Llm, Usage};
use crate::portal::{Button, Input};
use crate::{keys, marks, screen};
use anyhow::{bail, Context, Result};
use std::io::Write;
use std::time::{Duration, Instant};

const SYSTEM: &str = r#"You control a Linux desktop (GNOME) for the user, one action at a time.
Each turn you get: the task, what you already did, the focused window's accessibility elements
(numbered [id] with role, name, states) and the open windows. When the element list is not enough you
also get a screenshot where interactive elements are outlined and labelled with the same numbers.

Reply with exactly ONE JSON object (one action only; you will see the result before the next one), no prose:
{"thought": "<short reasoning>", "action": "<action>", ...fields..., "description": "<what this step does, for the user>", "irreversible": false}

Actions and fields:
- click {element} | click {x, y}           left click (prefer element ids; x,y are screenshot pixels)
- double_click / right_click {element} or {x, y}
- type {text, element?}                    type text; if element given it is clicked first. Works for Bangla too.
- key {keys}                               e.g. "Return", "ctrl+l", "ctrl+shift+t", "alt+F4", "Tab"
- scroll {direction: "up"|"down", amount: 1-10, element? or x,y}
- focus_window {window_id}                 bring an open window to the front
- open_app {app}                           launch an application by name
- save_as {path}                           save the current document to a full path ("~/folder/name.ext"):
                                           opens Save As itself, fills the dialog, confirms, and checks the
                                           file is on disk
- wait {seconds}                           let something load (max 5)
- done {description}                       task finished; description = result for the user
- fail {description}                       impossible or stuck; say why
- ask_user {text}                          you need information only the user has
- look                                     you need to SEE the screen (no screenshot this step, and the
                                           element list does not show what you need); you get one next step

Examples of complete replies (each field separate; never put values inside "action"):
{"thought": "Save is the button I need", "action": "click", "element": 7, "description": "Click Save", "irreversible": false}
{"thought": "The name field is [3]", "action": "type", "text": "Ada", "element": 3, "description": "Type the name", "irreversible": false}
{"thought": "Focus the address bar", "action": "key", "keys": "ctrl+l", "description": "Focus the address bar", "irreversible": false}
{"thought": "Calculator is not open", "action": "open_app", "app": "Calculator", "description": "Open Calculator", "irreversible": false}
{"thought": "Text is written; save it", "action": "save_as", "path": "~/notes/today.txt", "description": "Save as today.txt", "irreversible": false}

Rules:
- To open an application use open_app (it launches it directly). Do not search for apps in the overview.
- In document editors (Writer, Text Editor) a new document already has the cursor in it: just type.
- To save under a name or in a folder, use save_as with the full path. Never operate Save dialogs by hand;
  if one is already open, save_as replaces it with a fresh one.
- Use element ids whenever the target is in the list. Use x,y only for things not in the list, and only
  when you have a screenshot this step (otherwise use look first).
- Set "irreversible": true for sending messages/emails, posting, purchasing or paying, deleting,
  submitting forms, closing unsaved work, or anything that cannot be undone.
- Never use a terminal or shell commands to do a task unless the TASK itself asks for the terminal. If an
  app does not open or a step keeps failing, reply fail and say why; do not improvise with a shell.
- Never type passwords, OTPs, PINs or card numbers. If a login or payment field is needed, use ask_user.
- After each action you will see the new state; check that your last action worked before moving on.
- If the same action failed twice, try a different approach (keyboard shortcut, another element).
- Write "description" in the same language as the TASK (English task → English, Bangla task → Bangla).
- Finish with done as soon as the task is complete. Do not do extra things the user did not ask for.
- Trust the element list for state: a ComboBox/dropdown whose name is the wanted value, a CheckBox marked
  (checked), or a field whose value is the wanted text IS done. Do not re-open menus just to double-check."#;

const RISKY_WORDS: &[&str] = &[
    "send", "delete", "remove", "submit", "pay", "buy", "purchase", "post", "publish", "confirm", "trash",
    "erase", "format", "uninstall", "checkout", "transfer", "replace", "overwrite", "পাঠান", "মুছুন", "মুছে", "জমা",
];

pub struct Agent {
    cfg: Config,
    llm: Llm,
    input: Input,
    a11y: A11y,
    bridge: Option<Bridge>,
    frames: Option<tokio::sync::Mutex<crate::frames::Frames>>,
    font: Option<ab_glyph::FontArc>,
    log_dir: std::path::PathBuf,
}

struct StepRecord { text: String }

impl Agent {
    pub async fn new(cfg: Config) -> Result<Self> {
        let llm = Llm::new(&cfg)?;
        let bridge = Bridge::connect().await;
        if bridge.is_none() {
            eprintln!("note: bridge extension not running; window positions unknown, using fallbacks (log out/in once after install)");
        }
        let input = Input::connect().await?;
        let frames = match input.frames().await {
            Ok(f) => Some(tokio::sync::Mutex::new(f)),
            Err(e) => { eprintln!("note: live screen stream unavailable ({e:#}); using the Screenshot portal"); None }
        };
        let a11y = A11y::connect().await?;
        let stamp = chrono_stamp();
        let log_dir = data_dir().join("runs").join(stamp);
        std::fs::create_dir_all(&log_dir)?;
        Ok(Self { cfg, llm, input, a11y, bridge, frames, font: marks::load_font(), log_dir })
    }

    async fn status(&self, s: &str) {
        println!("» {s}");
        if let Some(b) = &self.bridge { b.status(s).await; }
    }

    pub async fn run(&mut self, task: &str) -> Result<String> {
        if let Some(b) = &self.bridge { b.begin_control().await; }
        let res = self.run_inner(task).await;
        if let Some(b) = &self.bridge {
            b.end_control().await;
            let took_over = b.takeover().await;
            match (&res, took_over) {
                (_, true) => {} // the bridge already shows "Paused"
                (Ok(msg), _) => b.finish(true, &format!("✓ {}", truncate(msg, 90))).await,
                (Err(e), _) => b.finish(false, &format!("✕ {}", truncate(&format!("{e:#}"), 90))).await,
            }
            if !b.animated {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                b.hide().await;
            }
        }
        res
    }

    async fn run_inner(&mut self, task: &str) -> Result<String> {
        let started = Instant::now();
        let mut history: Vec<StepRecord> = Vec::new();
        let mut usage = Usage::default();
        let (mut last_sig, mut repeats): (Option<String>, u32) = (None, 0);
        let (mut want_look, mut last_failed, mut shots) = (false, false, 0usize);

        // Local router: trivial commands need no model call (FR-13).
        if let Some(app) = local_open_app(task) {
            self.status(&format!("Opening {app}")).await;
            self.open_app(&app).await?;
            return Ok(format!("Opened {app}"));
        }

        for step in 1..=self.cfg.max_steps {
            if self.takeover().await { bail!("stopped: you took over"); }

            let focus = match &self.bridge { Some(b) => b.focused_window().await.ok().flatten(), None => None };
            let windows: Vec<WindowInfo> = match &self.bridge { Some(b) => b.windows().await.unwrap_or_default(), None => vec![] };
            let snap = match self.a11y.snapshot(focus.as_ref()).await {
                Ok(s) => s,
                Err(e) => Snapshot { app_name: "?".into(), window_title: format!("(tree unavailable: {e})"), elements: vec![], boxes_known: false },
            };
            self.guard_denied(&snap, focus.as_ref().map(|f| f.wm_class.as_str()).unwrap_or(""))?;

            let wm_class = focus.as_ref().map(|f| f.wm_class.as_str()).unwrap_or("");
            let why = self.vision_reason(&snap, wm_class, want_look, last_failed, repeats);
            want_look = false;
            let mut jpeg = None;
            let mut size = None;
            if let Some(why) = why {
                // Our overlay must not appear in what the model sees.
                if let Some(b) = &self.bridge { b.overlay(false).await; }
                tokio::time::sleep(Duration::from_millis(70)).await;
                let shot = self.grab().await;
                if let Some(b) = &self.bridge { b.overlay(true).await; }
                let shot = shot?;
                let marked = marks::draw(&shot, &snap.elements, self.font.as_ref());
                let bytes = marks::to_jpeg(&marked, 80)?;
                if self.cfg.save_screenshots {
                    let _ = std::fs::write(self.log_dir.join(format!("step-{step:02}.jpg")), &bytes);
                }
                println!("  (screenshot: {why})");
                size = Some((shot.width(), shot.height()));
                jpeg = Some(bytes);
                shots += 1;
            }

            let prompt = build_prompt(task, &history, &snap, &windows, step, size);
            self.status(&format!("Looking… (step {step})")).await;
            if let (Some(b), Some(f)) = (&self.bridge, &focus) { b.look(f.frame).await; }
            let t = Instant::now();
            let (d, u) = match self.llm.decide(SYSTEM, &prompt, jpeg.as_deref()).await {
                Ok(x) => x,
                Err(e) => { self.summary(started, step, usage); return Err(e); }
            };
            usage.add(u);
            let think_ms = t.elapsed().as_millis();
            self.log_step(step, &prompt, &d, think_ms, jpeg.is_some());

            let desc = if d.description.is_empty() { d.action.clone() } else { d.description.clone() };
            match d.action.as_str() {
                "look" => {
                    want_look = self.cfg.vision != "never";
                    history.push(StepRecord { text: if want_look { "look (asked to see the screen)".into() }
                        else { "look refused: screenshots are disabled, decide from the element list".into() } });
                    continue;
                }
                "done" => {
                    self.summary(started, step, usage);
                    println!("— screenshots sent: {shots} of {step} step(s)");
                    return Ok(desc);
                }
                "fail" => { self.summary(started, step, usage); bail!("agent gave up: {desc}"); }
                "ask_user" => {
                    let q = d.text.clone().unwrap_or(desc.clone());
                    let answer = prompt_line(&format!("Agent asks: {q}\nYour answer (empty = stop): "))?;
                    if answer.trim().is_empty() { self.summary(started, step, usage); bail!("stopped at agent question"); }
                    history.push(StepRecord { text: format!("asked user \"{q}\" → user answered \"{}\"", answer.trim()) });
                    continue;
                }
                _ => {}
            }

            // Save shortcuts open the dialog the model then gets lost in: steer it to save_as.
            // Ctrl+S on a document that already has a name just saves it, so only Save As and
            // never-saved documents are steered.
            let untitled = { let t = snap.window_title.to_lowercase(); t.contains("untitled") || t.contains("new document") };
            if d.action == "key" && d.keys.as_deref().map(|k| {
                let k = k.to_lowercase().replace(' ', "");
                k == "ctrl+shift+s" || ((k == "ctrl+s" || k == "ctrl+alt+s") && untitled)
            }).unwrap_or(false) {
                history.push(StepRecord { text: format!("{} → not pressed: use save_as with the full path instead (it opens and fills the dialog itself)", d.keys.as_deref().unwrap_or("")) });
                continue;
            }
            // Typing into a terminal runs commands: only when the task is about the terminal.
            if is_terminal(&snap, wm_class) && matches!(d.action.as_str(), "type" | "key") && !task_wants_terminal(task) {
                let harmless_key = d.action == "key" && d.keys.as_deref().map(|k| {
                    let k = k.to_lowercase();
                    !(k.ends_with("return") || k.ends_with("enter") || k.contains("ctrl+v") || k.contains("ctrl+shift+v"))
                }).unwrap_or(true);
                if !harmless_key {
                    history.push(StepRecord { text: format!("{} → REFUSED: the focused window is a terminal and this task is not about the terminal. Do not use a shell; use the app (open_app / focus_window) or reply fail.", action_summary(&d, &snap)) });
                    continue;
                }
            }
            if d.action == "save_as" && is_terminal(&snap, wm_class) {
                history.push(StepRecord { text: "save_as refused: the focused window is a terminal, not a document. Focus the document window first.".into() });
                continue;
            }
            if self.needs_confirmation(&d, &snap, wm_class) {
                if let Some(b) = &self.bridge { b.status(&format!("Waiting for your OK: {desc}")).await; }
                let ok = prompt_line(&format!("⚠ The agent wants to: {desc}\nAllow? [y/N] "))?;
                if !matches!(ok.trim(), "y" | "Y" | "yes") {
                    history.push(StepRecord { text: format!("user REFUSED: {desc}. Do not retry it.") });
                    continue;
                }
            }

            self.status(&desc).await;
            let outcome = if d.action == "save_as" {
                match self.save_as(d.path.as_deref().or(d.text.as_deref()).unwrap_or("")).await {
                    Ok(m) => format!("ok: {m}"),
                    Err(e) => format!("FAILED: {e:#}"),
                }
            } else {
                match self.execute(&d, &snap).await {
                    Ok(()) => "ok".to_string(),
                    Err(e) => format!("FAILED: {e}"),
                }
            };
            last_failed = !outcome.starts_with("ok");
            let sig = action_summary(&d, &snap);
            repeats = if last_sig.as_deref() == Some(sig.as_str()) { repeats + 1 } else { 1 };
            last_sig = Some(sig.clone());
            history.push(StepRecord { text: format!("{sig} → {outcome}") });
            if repeats == 3 {
                history.push(StepRecord { text: "WARNING: you did exactly the same action 3 times in a row. It is not working. Choose a DIFFERENT action (keyboard shortcut, another element, or just type if the cursor is already in place).".into() });
            }
            if repeats >= 5 {
                self.summary(started, step, usage);
                bail!("stuck: repeated the same action {repeats} times ({sig})");
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        self.summary(started, self.cfg.max_steps, usage);
        bail!("step limit ({}) reached", self.cfg.max_steps)
    }

    fn summary(&self, started: Instant, steps: usize, u: Usage) {
        // deepseek-flash, cache-miss peak prices (upper bound): $0.30/M in, $1.20/M out.
        let cost = u.prompt as f64 * 0.30e-6 + u.completion as f64 * 1.20e-6;
        println!("— {steps} step(s), {:.1}s, {} in / {} out tokens, ≤ ${cost:.4}", started.elapsed().as_secs_f32(), u.prompt, u.completion);
        println!("— log: {}", self.log_dir.display());
    }

    fn log_step(&self, step: usize, prompt: &str, d: &Decision, ms: u128, image: bool) {
        let entry = serde_json::json!({
            "step": step, "think_ms": ms, "image": image, "prompt": prompt,
            "decision": {"thought": d.thought, "action": d.action, "element": d.element, "x": d.x, "y": d.y,
                          "text": d.text.as_ref().map(|t| if t.len() > 200 { truncate(t, 200) } else { t.clone() }),
                          "keys": d.keys, "app": d.app, "path": d.path, "irreversible": d.irreversible, "description": d.description}
        });
        let _ = std::fs::OpenOptions::new().create(true).append(true).open(self.log_dir.join("steps.jsonl"))
            .and_then(|mut f| writeln!(f, "{entry}"));
    }

    /// Why this step needs a screenshot, or None when the element list is enough.
    fn vision_reason(&self, snap: &Snapshot, wm_class: &str, asked: bool, last_failed: bool, repeats: u32) -> Option<&'static str> {
        match self.cfg.vision.as_str() {
            "always" => return Some("vision=always"),
            "never" => return None,
            _ => {}
        }
        if asked { return Some("model asked to look"); }
        if last_failed { return Some("last action failed"); }
        if repeats >= 2 { return Some("same action repeated"); }
        if !snap.boxes_known { return Some("element positions unknown"); }
        if snap.elements.len() < 4 { return Some("few readable elements"); }
        let hay = format!("{} {} {}", snap.app_name, wm_class, snap.window_title).to_lowercase();
        // Web pages, Electron apps and games describe themselves poorly or not at all.
        const VISUAL: &[&str] = &["brave", "firefox", "chrom", "electron", "code", "discord", "slack", "steam",
                                  "wine", ".exe", "obsidian", "spotify", "gimp", "inkscape", "krita", "blender"];
        if VISUAL.iter().any(|v| hay.contains(v)) { return Some("app needs pixels (browser/canvas)"); }
        None
    }

    /// Newest frame from the live stream; the Screenshot portal if the stream is unavailable.
    async fn grab(&self) -> Result<image::RgbImage> {
        if let Some(f) = &self.frames {
            match f.lock().await.snap().await {
                Ok(img) => return Ok(img),
                Err(e) => eprintln!("note: live frame failed ({e:#}); using the Screenshot portal"),
            }
        }
        screen::capture().await
    }

    async fn takeover(&self) -> bool {
        match &self.bridge { Some(b) => b.takeover().await, None => false }
    }

    fn guard_denied(&self, snap: &Snapshot, wm_class: &str) -> Result<()> {
        let hay = format!("{} {} {}", snap.app_name, snap.window_title, wm_class).to_lowercase();
        if let Some(d) = self.cfg.denied_apps.iter().find(|d| hay.contains(&d.to_lowercase())) {
            bail!("stopped: '{}' is on the denied-apps list ({d})", snap.window_title);
        }
        Ok(())
    }

    fn needs_confirmation(&self, d: &Decision, snap: &Snapshot, wm_class: &str) -> bool {
        if d.irreversible { return true; }
        // In a terminal, Enter runs a command: always ask.
        if is_terminal(snap, wm_class) {
            let enter_key = d.action == "key" && d.keys.as_deref().map(|k| {
                let k = k.to_lowercase();
                k.ends_with("return") || k.ends_with("enter") || k.ends_with("kp_enter")
            }).unwrap_or(false);
            let enter_text = d.action == "type" && d.text.as_deref().map(|t| t.contains('\n') || t.contains('\r')).unwrap_or(false);
            if enter_key || enter_text { return true; }
        }
        // Saving over an existing file replaces it.
        if d.action == "save_as" {
            if let Ok(p) = expand_path(d.path.as_deref().or(d.text.as_deref()).unwrap_or("")) {
                if p.exists() { return true; }
            }
        }
        let target = d.element.and_then(|id| snap.get(id)).map(|e| e.name.to_lowercase()).unwrap_or_default();
        let clicky = matches!(d.action.as_str(), "click" | "double_click");
        if clicky && RISKY_WORDS.iter().any(|w| target.split(|c: char| !c.is_alphanumeric()).any(|t| t == *w) || target.contains(&format!("{w} "))) {
            return true;
        }
        // Enter in a chat/compose box usually sends.
        if d.action == "key" && d.keys.as_deref().map(|k| k.eq_ignore_ascii_case("return") || k.eq_ignore_ascii_case("enter")).unwrap_or(false) {
            let title = snap.window_title.to_lowercase();
            if ["whatsapp", "messenger", "telegram", "slack", "discord", "gmail", "compose", "chat"].iter().any(|w| title.contains(w)) {
                return true;
            }
        }
        false
    }

    async fn point_for(&self, d: &Decision, snap: &Snapshot) -> Result<Option<(i32, i32)>> {
        if let Some(id) = d.element {
            let el = snap.get(id).with_context(|| format!("no element {id}"))?;
            return Ok(el.center());
        }
        match (d.x, d.y) {
            (Some(x), Some(y)) => Ok(Some((x, y))),
            _ => bail!("action needs an element or x,y"),
        }
    }

    /// Brackets lock onto the target and the ghost cursor glides there before the real action.
    async fn show_target(&self, d: &Decision, snap: &Snapshot, x: i32, y: i32) {
        let Some(br) = &self.bridge else { return };
        if !br.animated { return; }
        let el = d.element.and_then(|id| snap.get(id));
        let rect = el.and_then(|e| e.rect).unwrap_or((x - 18, y - 18, 36, 36));
        let label = el.map(|e| if e.name.is_empty() { e.role.clone() } else { e.name.clone() })
            .unwrap_or_else(|| truncate(&d.description, 40));
        br.target(rect, &label).await;
        br.glide(x, y, 300).await;
        tokio::time::sleep(Duration::from_millis(330)).await;
    }

    async fn move_click(&self, x: i32, y: i32, b: Button, n: u32) -> Result<()> {
        if let Some(br) = &self.bridge { br.expect_pointer(x, y).await; }
        self.input.click(x, y, b, n).await?;
        if let Some(br) = &self.bridge { br.ripple(x, y).await; }
        Ok(())
    }

    async fn execute(&self, d: &Decision, snap: &Snapshot) -> Result<()> {
        match d.action.as_str() {
            "click" | "double_click" | "right_click" => {
                let (b, n) = match d.action.as_str() { "double_click" => (Button::Left, 2), "right_click" => (Button::Right, 1), _ => (Button::Left, 1) };
                match self.point_for(d, snap).await? {
                    Some((x, y)) => {
                        self.show_target(d, snap, x, y).await;
                        self.move_click(x, y, b, n).await
                    }
                    None => {
                        // No box (bridge missing): use the accessibility action instead of the pointer.
                        let el = snap.get(d.element.unwrap()).unwrap();
                        if d.action == "right_click" { bail!("right-click needs a screen position"); }
                        self.a11y.do_default_action(el).await.map(|_| ())
                    }
                }
            }
            "type" => {
                let text = d.text.as_deref().context("type needs text")?;
                let target: Option<&Element> = d.element.and_then(|id| snap.get(id));
                if let Some(el) = target {
                    if el.is_password() { bail!("refused: will not type into a password field"); }
                    match el.center() {
                        Some((x, y)) => {
                            self.show_target(d, snap, x, y).await;
                            self.move_click(x, y, Button::Left, 1).await?
                        }
                        None => { let _ = self.a11y.grab_focus(el).await; }
                    }
                    tokio::time::sleep(Duration::from_millis(150)).await;
                } else if snap.focused().map(|e| e.is_password()).unwrap_or(false) {
                    bail!("refused: focused field is a password field");
                } else if let Some((x, y)) = snap.focused().and_then(|e| e.center()) {
                    // Typing into the already-focused field: still show where it goes.
                    self.show_target(&Decision { element: snap.focused().map(|e| e.id), ..d.clone() }, snap, x, y).await;
                }
                if let Some(b) = &self.bridge { b.typing(true).await; }
                let res = self.type_text(text, target.or(snap.focused()), snap).await;
                if let Some(b) = &self.bridge { b.typing(false).await; }
                res
            }
            "key" => self.input.combo(d.keys.as_deref().context("key needs keys")?).await,
            "scroll" => {
                if let Ok(Some((x, y))) = self.point_for(d, snap).await {
                    if let Some(br) = &self.bridge { br.expect_pointer(x, y).await; }
                    self.input.move_to(x, y).await?;
                }
                let amt = d.amount.unwrap_or(3).clamp(1, 15);
                let steps = if d.direction.as_deref() == Some("up") { -amt } else { amt };
                self.input.scroll(steps).await
            }
            "focus_window" => {
                let id = d.window_id.context("focus_window needs window_id")?;
                let b = self.bridge.as_ref().context("focus_window needs the bridge extension")?;
                if !b.activate(id).await? { bail!("no window {id}"); }
                Ok(())
            }
            "open_app" => self.open_app(d.app.as_deref().or(d.text.as_deref()).context("open_app needs app")?).await,
            "wait" => { tokio::time::sleep(Duration::from_secs_f32(d.seconds.unwrap_or(1.0).clamp(0.2, 5.0))).await; Ok(()) }
            other => bail!("unknown action '{other}'"),
        }
    }

    /// Saves the focused document to `raw` (absolute or ~/ path) through its Save As dialog,
    /// then checks the file on disk. Handles the GNOME 50 Files-based portal dialog (name field
    /// rejects '/', so: name, Ctrl+L folder, Save) and GTK3/LibreOffice dialogs (full path + Enter).
    async fn save_as(&self, raw: &str) -> Result<String> {
        let path = expand_path(raw)?;
        let dir = path.parent().context("path has no folder")?.to_path_buf();
        let name = path.file_name().and_then(|n| n.to_str()).context("path has no file name")?.to_string();
        let mut note = String::new();
        if !dir.is_dir() {
            // Create only the last folder; a missing parent usually means a wrong path.
            match dir.parent() {
                Some(parent) if parent.is_dir() => {
                    std::fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
                    note = format!(" (created folder {})", dir.display());
                }
                _ => bail!("folder {} does not exist and neither does its parent", dir.display()),
            }
        }
        let b = self.bridge.as_ref().context("save_as needs the bridge extension")?;
        let before = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let pause = |ms: u64| tokio::time::sleep(Duration::from_millis(ms));

        // Start from a fresh dialog: one left open may be half edited.
        for _ in 0..3 {
            match b.focused_window().await.ok().flatten() {
                Some(f) if is_save_dialog(&f.title) => { self.input.combo("Escape").await?; pause(400).await; }
                _ => break,
            }
        }
        let mut dlg = None;
        for keys in ["ctrl+shift+s", "ctrl+s"] {
            self.input.combo(keys).await?;
            let t = Instant::now();
            while t.elapsed() < Duration::from_secs(4) {
                pause(150).await;
                if let Some(f) = b.focused_window().await.ok().flatten() {
                    if is_save_dialog(&f.title) { dlg = Some(f); break; }
                }
            }
            if dlg.is_some() { break; }
        }
        let dlg = dlg.context("no Save dialog appeared after Ctrl+Shift+S or Ctrl+S")?;
        pause(450).await;
        if dlg.wm_class.to_lowercase().contains("nautilus") {
            // The dialog can take a moment to build its widgets: wait for the focused name field,
            // type the name, and check it took before going on (else it saves under the default name).
            let mut named = false;
            for _attempt in 0..2 {
                let t = Instant::now();
                while t.elapsed() < Duration::from_secs(3) {
                    let focus = b.focused_window().await.ok().flatten();
                    if let Ok(snap) = self.a11y.snapshot(focus.as_ref()).await {
                        if snap.elements.iter().any(|e| e.role == "EditableText" && e.states.contains(&"focused")) { break; }
                    }
                    pause(150).await;
                }
                self.input.combo("ctrl+a").await?;
                self.type_plain(&name).await?;
                pause(250).await;
                let focus = b.focused_window().await.ok().flatten();
                let snap = self.a11y.snapshot(focus.as_ref()).await?;
                if snap.elements.iter().any(|e| e.role == "EditableText" && e.value.as_deref() == Some(name.as_str())) {
                    named = true;
                    break;
                }
            }
            if !named {
                self.input.combo("Escape").await?;
                bail!("the Save dialog did not take the file name; nothing was saved");
            }
            self.input.combo("ctrl+l").await?;
            pause(350).await;
            self.type_plain(&format!("{}/", dir.display())).await?;
            pause(100).await;
            self.input.combo("Return").await?;
            pause(800).await;
            let focus = b.focused_window().await.ok().flatten();
            let snap = self.a11y.snapshot(focus.as_ref()).await?;
            // After moving to the folder the name shows as a button; make sure it is still ours.
            let name_kept = snap.elements.iter().any(|e| e.name == name || e.value.as_deref() == Some(name.as_str()));
            if !name_kept {
                self.input.combo("Escape").await?;
                pause(300).await;
                self.input.combo("Escape").await?;
                bail!("the Save dialog lost the file name while changing folder; nothing was saved");
            }
            let save = snap.elements.iter().find(|e| e.role == "Button" && e.name.eq_ignore_ascii_case("save"));
            match save {
                Some(el) => {
                    let done = self.a11y.do_default_action(el).await.unwrap_or(false);
                    if !done {
                        let (x, y) = el.center().context("Save button has no position")?;
                        self.move_click(x, y, Button::Left, 1).await?;
                    }
                }
                None => self.input.combo("Return").await?,
            }
        } else {
            self.input.combo("ctrl+a").await?;
            self.type_plain(&path.display().to_string()).await?;
            pause(150).await;
            self.input.combo("Return").await?;
        }
        let t = Instant::now();
        let mut replaced = false;
        while t.elapsed() < Duration::from_secs(6) {
            pause(250).await;
            // The user already approved overwriting (needs_confirmation), so answer the dialog's own question.
            if before.is_some() && !replaced && t.elapsed() > Duration::from_millis(500) {
                let focus = b.focused_window().await.ok().flatten();
                if let Ok(snap) = self.a11y.snapshot(focus.as_ref()).await {
                    if let Some(el) = snap.elements.iter().find(|e| e.role.contains("Button") && e.name.to_lowercase().starts_with("replace")) {
                        if !self.a11y.do_default_action(el).await.unwrap_or(false) {
                            if let Some((x, y)) = el.center() { self.move_click(x, y, Button::Left, 1).await?; }
                        }
                        replaced = true;
                    }
                }
            }
            if let Ok(m) = std::fs::metadata(&path) {
                if before.is_none() || m.modified().ok() != before {
                    return Ok(format!("saved {} ({} bytes){note}", path.display(), m.len()));
                }
            }
        }
        let now = b.focused_window().await.ok().flatten().map(|f| f.title).unwrap_or_default();
        bail!("the file was not written; focused window is now \"{now}\" (a question such as replace or keep format may be waiting)")
    }

    /// Types into whatever has focus; non-ASCII goes through the clipboard.
    async fn type_plain(&self, text: &str) -> Result<()> {
        if keys::is_plain_ascii(text) { return self.input.type_text(text).await; }
        let b = self.bridge.as_ref().context("non-ASCII text needs the bridge (clipboard)")?;
        b.set_clipboard(text).await?;
        tokio::time::sleep(Duration::from_millis(120)).await;
        self.input.combo("ctrl+v").await
    }

    async fn type_text(&self, text: &str, target: Option<&Element>, snap: &Snapshot) -> Result<()> {
        if keys::is_plain_ascii(text) {
            return self.input.type_text(text).await;
        }
        // Bangla and other scripts: paste through the clipboard, or insert via accessibility.
        if let Some(b) = &self.bridge {
            b.set_clipboard(text).await?;
            tokio::time::sleep(Duration::from_millis(80)).await;
            let term = snap.app_name.to_lowercase();
            let paste = if ["terminal", "ptyxis", "console", "konsole", "kitty", "alacritty"].iter().any(|t| term.contains(t)) { "ctrl+shift+v" } else { "ctrl+v" };
            return self.input.combo(paste).await;
        }
        let el = target.context("cannot type non-English text without the bridge or a focused text field")?;
        if !self.a11y.insert_text(el, text).await? { bail!("text insert was rejected"); }
        Ok(())
    }

    async fn open_app(&self, app: &str) -> Result<()> {
        if let Some(found) = crate::apps::find(app) {
            let Some(b) = &self.bridge else {
                crate::apps::launch(&found)?;
                tokio::time::sleep(Duration::from_millis(2500)).await;
                return Ok(());
            };
            let before: std::collections::HashSet<u32> = b.windows().await.unwrap_or_default().iter().map(|w| w.id).collect();
            crate::apps::launch(&found)?;
            println!("  launched {} ({})", found.name, found.path.display());
            // Wait for the app's window, then make sure it has focus: GNOME's focus-stealing
            // prevention can leave a freshly launched window behind the current one.
            let started = Instant::now();
            let mut chosen: Option<u32> = None;
            while started.elapsed() < Duration::from_secs(10) {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let ws = b.windows().await.unwrap_or_default();
                let fresh = ws.iter().find(|w| !before.contains(&w.id) && found.owns(&w.wm_class))
                    .or_else(|| ws.iter().find(|w| !before.contains(&w.id)));
                // Single-instance apps may just raise their existing window.
                let existing = (started.elapsed() > Duration::from_millis(2500))
                    .then(|| ws.iter().find(|w| found.owns(&w.wm_class))).flatten();
                if let Some(w) = fresh.or(existing) {
                    if !w.focused { let _ = b.activate(w.id).await; }
                    chosen = Some(w.id);
                    break;
                }
            }
            return match chosen {
                Some(id) => {
                    for _ in 0..10 {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        if b.windows().await.unwrap_or_default().iter().any(|w| w.id == id && w.focused) { break; }
                    }
                    // Let the app fill in its accessibility tree.
                    tokio::time::sleep(Duration::from_millis(600)).await;
                    println!("  {} window ready after {:.1}s", found.name, started.elapsed().as_secs_f32());
                    Ok(())
                }
                None => Err(anyhow::anyhow!("{} was launched but no window appeared within 10 s", found.name)),
            };
        }
        // Fallback: Super, type the name, Enter.
        self.input.combo("super").await?;
        tokio::time::sleep(Duration::from_millis(600)).await;
        self.input.type_text(app).await?;
        tokio::time::sleep(Duration::from_millis(700)).await;
        self.input.combo("Return").await?;
        tokio::time::sleep(Duration::from_millis(1500)).await;
        Ok(())
    }
}

/// Terminal emulators: Enter there executes commands.
fn is_terminal(snap: &Snapshot, wm_class: &str) -> bool {
    const TERMS: &[&str] = &["ptyxis", "gnome-terminal", "kgx", "org.gnome.console", "konsole", "kitty", "alacritty",
                             "wezterm", "xterm", "tilix", "terminator", "foot", "ghostty", "blackbox", "terminal"];
    let hay = format!("{} {}", snap.app_name, wm_class).to_lowercase();
    TERMS.iter().any(|t| hay.contains(t))
}

/// Did the user ask for terminal work? Only then may Argus type into a terminal.
fn task_wants_terminal(task: &str) -> bool {
    let t = task.to_lowercase();
    ["terminal", "shell", "command", "bash", "console", "টার্মিনাল", "কমান্ড"].iter().any(|w| t.contains(w))
}

fn is_save_dialog(title: &str) -> bool {
    let t = title.trim().to_lowercase();
    ["save", "export", "সংরক্ষণ"].iter().any(|w| t.starts_with(w))
}

/// "~/a/b.txt" or "/abs/b.txt" → absolute path.
pub fn expand_path(raw: &str) -> Result<std::path::PathBuf> {
    let home = std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default());
    let r = raw.trim().trim_matches('"');
    let p = if let Some(rest) = r.strip_prefix("~/") { home.join(rest) } else { std::path::PathBuf::from(r) };
    if r.is_empty() || !p.is_absolute() { bail!("save_as needs a full path like ~/folder/name.ext (got \"{raw}\")"); }
    Ok(p)
}

fn build_prompt(task: &str, history: &[StepRecord], snap: &Snapshot, windows: &[WindowInfo], step: usize, size: Option<(u32, u32)>) -> String {
    let mut p = match size {
        Some((w, h)) => format!("TASK: {task}\n\nSTEP {step}. Screenshot attached, {w}x{h} px.\n"),
        None => format!("TASK: {task}\n\nSTEP {step}. No screenshot this step: decide from the element list (reply look if you must see the screen).\n"),
    };
    p.push_str("\nDONE SO FAR:\n");
    if history.is_empty() { p.push_str("(nothing yet)\n"); }
    for (i, h) in history.iter().enumerate() { p.push_str(&format!("{}. {}\n", i + 1, h.text)); }
    if !windows.is_empty() {
        p.push_str("\nOPEN WINDOWS:\n");
        for w in windows {
            p.push_str(&format!("- id={} \"{}\" ({}){}{}\n", w.id, truncate(&w.title, 70), w.wm_class,
                if w.focused { " [focused]" } else { "" }, if w.minimized { " [minimized]" } else { "" }));
        }
    }
    p.push_str(&format!("\nFOCUSED WINDOW: \"{}\" (app: {})\n", snap.window_title, snap.app_name));
    if is_save_dialog(&snap.window_title) {
        p.push_str("NOTE: this is a Save dialog. Do not operate it by hand: reply save_as with the full path.\n");
    }
    if !snap.boxes_known { p.push_str("(element positions unknown: element actions still work; use x,y from the screenshot for pointer-only things)\n"); }
    p.push_str("ELEMENTS:\n");
    if snap.elements.is_empty() { p.push_str("(none readable: rely on the screenshot)\n"); }
    for e in &snap.elements { p.push_str(&e.line()); p.push('\n'); }
    p
}

fn action_summary(d: &Decision, snap: &Snapshot) -> String {
    let target = d.element.and_then(|id| snap.get(id)).map(|e| format!(" [{}] {} \"{}\"", e.id, e.role, truncate(&e.name, 40)))
        .or_else(|| d.x.zip(d.y).map(|(x, y)| format!(" at ({x},{y})")))
        .unwrap_or_default();
    let extra = d.text.as_ref().map(|t| format!(" text=\"{}\"", truncate(t, 60)))
        .or_else(|| d.keys.as_ref().map(|k| format!(" keys={k}")))
        .or_else(|| d.app.as_ref().map(|a| format!(" app={a}")))
        .or_else(|| d.path.as_ref().map(|p| format!(" path={p}")))
        .or_else(|| d.window_id.map(|w| format!(" window={w}")))
        .unwrap_or_default();
    format!("{}{}{}", d.action, target, extra)
}

fn local_open_app(task: &str) -> Option<String> {
    let t = task.trim().trim_end_matches('.');
    let lower = t.to_lowercase();
    for prefix in ["open ", "launch ", "start "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            // Only bare app names: "open firefox", not "open the newest pdf in downloads".
            if !rest.is_empty() && rest.split_whitespace().count() <= 2 && !rest.contains(" the ") && !rest.starts_with("the ") {
                return Some(t[prefix.len()..].trim().to_string());
            }
        }
    }
    None
}

static GUI_PROMPTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// When Argus runs without a terminal (voice mode), questions appear as dialogs.
pub fn set_gui_prompts(on: bool) { GUI_PROMPTS.store(on, std::sync::atomic::Ordering::SeqCst); }

pub fn prompt_line(msg: &str) -> Result<String> {
    if GUI_PROMPTS.load(std::sync::atomic::Ordering::SeqCst) {
        let yes_no = msg.contains("[y/N]");
        let text = msg.replace("[y/N]", "").trim().to_string();
        let out = if yes_no {
            let st = std::process::Command::new("zenity").args(["--question", "--title=Argus", "--width=420", "--ok-label=Allow", "--cancel-label=Stop", "--text", &text]).status()?;
            if st.success() { "y".to_string() } else { "n".to_string() }
        } else {
            let o = std::process::Command::new("zenity").args(["--entry", "--title=Argus", "--width=420", "--text", &text]).output()?;
            String::from_utf8_lossy(&o.stdout).to_string()
        };
        return Ok(out);
    }
    print!("{msg}");
    std::io::stdout().flush()?;
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    Ok(s)
}

fn chrono_stamp() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("run-{secs}")
}
