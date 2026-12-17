//! Mouse and keyboard on Wayland through the XDG RemoteDesktop portal.
//! A ScreenCast source is attached to the same session only so that absolute
//! pointer motion has a coordinate space (the monitor stream). The same stream gives live
//! frames (see frames.rs), so the agent does not need the Screenshot portal.
use crate::config;
use anyhow::{bail, Context, Result};
use ashpd::desktop::{
    remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop, SelectDevicesOptions},
    screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType},
    PersistMode, Session,
};
use std::time::Duration;

const BTN_LEFT: i32 = 0x110;
const BTN_RIGHT: i32 = 0x111;
const BTN_MIDDLE: i32 = 0x112;

#[derive(Debug, Clone, Copy)]
#[allow(dead_code)]
pub enum Button { Left, Right, Middle }

pub struct Input {
    rd: RemoteDesktop,
    session: Session<RemoteDesktop>,
    stream: u32,
    origin: (i32, i32),
    pub size: (i32, i32),
}

impl Input {
    pub async fn connect() -> Result<Self> {
        let rd = RemoteDesktop::new().await.context("RemoteDesktop portal not available")?;
        let sc = Screencast::new().await.context("ScreenCast portal not available")?;
        let session = rd.create_session(Default::default()).await?;
        let token = config::load_restore_token();
        rd.select_devices(
            &session,
            SelectDevicesOptions::default()
                .set_devices(DeviceType::KEYBOARD | DeviceType::POINTER)
                .set_persist_mode(PersistMode::ExplicitlyRevoked)
                .set_restore_token(token.as_deref()),
        )
        .await?;
        sc.select_sources(
            &session,
            SelectSourcesOptions::default()
                .set_cursor_mode(CursorMode::HIDDEN)
                .set_sources(SourceType::MONITOR)
                .set_multiple(false),
        )
        .await?;
        let resp = rd
            .start(&session, None, Default::default())
            .await?
            .response()
            .context("remote control was not allowed (dialog cancelled?)")?;
        if !resp.devices().contains(DeviceType::POINTER) || !resp.devices().contains(DeviceType::KEYBOARD) {
            let _ = std::fs::remove_file(config::config_dir().join("remote_desktop.token"));
            bail!("screen was shared but mouse/keyboard control was not allowed: run `argus grant` again and turn ON \"Allow remote interaction\" in the dialog");
        }
        if let Some(t) = resp.restore_token() {
            config::save_restore_token(t)?;
        }
        let s = resp.streams().first().context("no screen stream granted")?;
        Ok(Self {
            stream: s.pipe_wire_node_id(),
            origin: s.position().unwrap_or((0, 0)),
            size: s.size().unwrap_or((1920, 1080)),
            rd,
            session,
        })
    }

    /// Opens the session's screen stream for reading frames.
    pub async fn frames(&self) -> Result<crate::frames::Frames> {
        let sc = Screencast::new().await?;
        let fd = sc.open_pipe_wire_remote(&self.session, Default::default()).await?;
        crate::frames::Frames::start(fd, self.stream, self.size).await
    }

    pub async fn move_to(&self, x: i32, y: i32) -> Result<()> {
        let lx = (x - self.origin.0).clamp(0, self.size.0 - 1) as f64;
        let ly = (y - self.origin.1).clamp(0, self.size.1 - 1) as f64;
        self.rd.notify_pointer_motion_absolute(&self.session, self.stream, lx, ly, Default::default()).await?;
        Ok(())
    }

    pub async fn button(&self, b: Button, pressed: bool) -> Result<()> {
        let code = match b { Button::Left => BTN_LEFT, Button::Right => BTN_RIGHT, Button::Middle => BTN_MIDDLE };
        let st = if pressed { KeyState::Pressed } else { KeyState::Released };
        self.rd.notify_pointer_button(&self.session, code, st, Default::default()).await?;
        Ok(())
    }

    pub async fn click(&self, x: i32, y: i32, b: Button, count: u32) -> Result<()> {
        self.move_to(x, y).await?;
        tokio::time::sleep(Duration::from_millis(60)).await;
        for i in 0..count {
            self.button(b, true).await?;
            tokio::time::sleep(Duration::from_millis(30)).await;
            self.button(b, false).await?;
            if i + 1 < count { tokio::time::sleep(Duration::from_millis(80)).await; }
        }
        Ok(())
    }

    pub async fn scroll(&self, vertical_steps: i32) -> Result<()> {
        self.rd.notify_pointer_axis_discrete(&self.session, Axis::Vertical, vertical_steps, Default::default()).await?;
        Ok(())
    }

    pub async fn keysym(&self, sym: i32, pressed: bool) -> Result<()> {
        let st = if pressed { KeyState::Pressed } else { KeyState::Released };
        self.rd.notify_keyboard_keysym(&self.session, sym, st, Default::default()).await?;
        Ok(())
    }

    /// Press a combo like "ctrl+shift+t", "Return", "alt+F4".
    pub async fn combo(&self, spec: &str) -> Result<()> {
        let syms = crate::keys::parse_combo(spec)?;
        for s in &syms { self.keysym(*s, true).await?; tokio::time::sleep(Duration::from_millis(15)).await; }
        for s in syms.iter().rev() { self.keysym(*s, false).await?; tokio::time::sleep(Duration::from_millis(15)).await; }
        Ok(())
    }

    /// Type text with keysyms. Mutter resolves the keycode and shift level per keysym.
    /// Characters outside the active keyboard layout may not type; callers paste those instead.
    pub async fn type_text(&self, text: &str) -> Result<()> {
        for ch in text.chars() {
            let sym = crate::keys::char_keysym(ch);
            self.keysym(sym, true).await?;
            self.keysym(sym, false).await?;
            tokio::time::sleep(Duration::from_millis(8)).await;
        }
        Ok(())
    }
}
