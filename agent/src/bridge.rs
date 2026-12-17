//! Client for the GNOME Shell bridge extension (com.bitstreamhq.Argus).
use anyhow::Result;
use serde::Deserialize;

#[zbus::proxy(
    interface = "com.bitstreamhq.Argus",
    default_service = "com.bitstreamhq.Argus",
    default_path = "/com/bitstreamhq/Argus"
)]
trait Bridge {
    fn version(&self) -> zbus::Result<u32>;
    fn get_focused_window(&self) -> zbus::Result<(i32, i32, i32, i32, i32, i32, String, String, i32, bool)>;
    fn list_windows(&self) -> zbus::Result<String>;
    fn activate_window(&self, id: u32) -> zbus::Result<bool>;
    fn show_status(&self, text: &str) -> zbus::Result<()>;
    fn hide_status(&self) -> zbus::Result<()>;
    fn set_clipboard(&self, text: &str) -> zbus::Result<()>;
    fn begin_control(&self) -> zbus::Result<()>;
    fn expect_pointer(&self, x: i32, y: i32) -> zbus::Result<()>;
    fn end_control(&self) -> zbus::Result<()>;
    fn takeover_pending(&self) -> zbus::Result<bool>;
    fn look(&self, x: i32, y: i32, w: i32, h: i32) -> zbus::Result<()>;
    fn target(&self, x: i32, y: i32, w: i32, h: i32, label: &str) -> zbus::Result<()>;
    fn glide(&self, x: i32, y: i32, ms: u32) -> zbus::Result<()>;
    fn ripple(&self, x: i32, y: i32) -> zbus::Result<()>;
    fn typing(&self, on: bool) -> zbus::Result<()>;
    fn finish(&self, ok: bool, text: &str) -> zbus::Result<()>;
    fn clear_effects(&self) -> zbus::Result<()>;
    fn set_overlay_visible(&self, visible: bool) -> zbus::Result<()>;
    fn reload_overlay(&self) -> zbus::Result<String>;
    fn show_launcher(&self) -> zbus::Result<()>;
    fn overlay_info(&self) -> zbus::Result<String>;
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct FocusedWindow {
    pub buffer_origin: (i32, i32),
    pub frame: (i32, i32, i32, i32),
    pub title: String,
    pub wm_class: String,
    pub pid: i32,
    pub is_x11: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct WindowInfo {
    pub id: u32,
    pub title: String,
    pub wm_class: String,
    pub pid: i32,
    pub focused: bool,
    pub minimized: bool,
}

pub struct Bridge {
    proxy: BridgeProxy<'static>,
    /// Bridge v3+ draws animations; older versions only show the status text.
    pub animated: bool,
}

impl Bridge {
    /// Returns None when the extension is not running (e.g. not yet loaded after install).
    pub async fn connect() -> Option<Self> {
        let conn = zbus::Connection::session().await.ok()?;
        let proxy = BridgeProxy::new(&conn).await.ok()?;
        let v = proxy.version().await.ok()?;
        Some(Self { proxy, animated: v >= 3 })
    }

    pub async fn focused_window(&self) -> Result<Option<FocusedWindow>> {
        let (bx, by, fx, fy, fw, fh, title, wm_class, pid, is_x11) = self.proxy.get_focused_window().await?;
        if fw == 0 && fh == 0 && title.is_empty() { return Ok(None); }
        Ok(Some(FocusedWindow { buffer_origin: (bx, by), frame: (fx, fy, fw, fh), title, wm_class, pid, is_x11 }))
    }

    pub async fn windows(&self) -> Result<Vec<WindowInfo>> {
        Ok(serde_json::from_str(&self.proxy.list_windows().await?)?)
    }

    pub async fn activate(&self, id: u32) -> Result<bool> { Ok(self.proxy.activate_window(id).await?) }
    pub async fn status(&self, text: &str) { let _ = self.proxy.show_status(text).await; }
    pub async fn hide(&self) { let _ = self.proxy.hide_status().await; }
    pub async fn set_clipboard(&self, text: &str) -> Result<()> { Ok(self.proxy.set_clipboard(text).await?) }
    pub async fn begin_control(&self) { let _ = self.proxy.begin_control().await; }
    pub async fn expect_pointer(&self, x: i32, y: i32) { let _ = self.proxy.expect_pointer(x, y).await; }
    pub async fn end_control(&self) { let _ = self.proxy.end_control().await; }
    pub async fn takeover(&self) -> bool { self.proxy.takeover_pending().await.unwrap_or(false) }

    // Animation layer: every call is best-effort and a no-op on an old bridge.
    pub async fn look(&self, r: (i32, i32, i32, i32)) { if self.animated { let _ = self.proxy.look(r.0, r.1, r.2, r.3).await; } }
    pub async fn target(&self, r: (i32, i32, i32, i32), label: &str) { if self.animated { let _ = self.proxy.target(r.0, r.1, r.2, r.3, label).await; } }
    pub async fn glide(&self, x: i32, y: i32, ms: u32) { if self.animated { let _ = self.proxy.glide(x, y, ms).await; } }
    pub async fn ripple(&self, x: i32, y: i32) { if self.animated { let _ = self.proxy.ripple(x, y).await; } }
    pub async fn typing(&self, on: bool) { if self.animated { let _ = self.proxy.typing(on).await; } }
    pub async fn finish(&self, ok: bool, text: &str) {
        if self.animated { let _ = self.proxy.finish(ok, text).await; } else { self.status(text).await; }
    }
    /// Hot-reloads overlay.js in the running bridge (v4+); returns its status line.
    pub async fn reload_overlay(&self) -> Result<String> {
        let r = self.proxy.reload_overlay().await?;
        if r != "reloading" { anyhow::bail!(r); }
        tokio::time::sleep(std::time::Duration::from_millis(700)).await;
        Ok(self.proxy.overlay_info().await?)
    }

    pub async fn show_launcher(&self) -> Result<()> { Ok(self.proxy.show_launcher().await?) }

    pub async fn overlay(&self, visible: bool) {
        if self.animated { let _ = self.proxy.set_overlay_visible(visible).await; } else if !visible { self.hide().await; }
    }
}
