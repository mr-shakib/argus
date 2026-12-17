//! Reads the focused window's accessibility tree (AT-SPI over D-Bus).
//!
//! On Wayland, native apps report element positions relative to their own
//! window, and every window believes it sits at (0,0). The bridge extension
//! supplies the real window origin; without it, element boxes are unknown and
//! the agent falls back to AT-SPI actions and screenshot coordinates.
use crate::bridge::FocusedWindow;
use anyhow::{Context, Result};
use atspi::proxy::accessible::ObjectRefExt;
use atspi::proxy::action::ActionProxy;
use atspi::proxy::component::ComponentProxy;
use atspi::proxy::editable_text::EditableTextProxy;
use atspi::proxy::text::TextProxy;
use atspi::{AccessibilityConnection, CoordType, ObjectRefOwned, State};
use futures_util::future::join_all;

const MAX_NODES: usize = 2500;
const MAX_CHILDREN: i32 = 300;
const MAX_ELEMENTS: usize = 160;

const INTERACTIVE: &[&str] = &[
    "Button", "PushButton", "ToggleButton", "CheckBox", "RadioButton", "Link", "MenuItem", "CheckMenuItem",
    "RadioMenuItem", "Entry", "PasswordText", "ComboBox", "ListItem", "TreeItem", "PageTab", "Icon",
    "SpinButton", "Slider", "Menu", "Terminal", "Switch", "TableCell", "ButtonDropdown", "ButtonMenu",
    "PushButtonMenu",
];
const CONTEXT: &[&str] = &["Label", "Heading", "Static", "Paragraph", "StatusBar", "Alert", "Notification", "Caption"];

#[derive(Debug, Clone)]
pub struct Element {
    pub id: usize,
    pub role: String,
    pub name: String,
    pub states: Vec<&'static str>,
    /// Screen rectangle (x, y, w, h), when known.
    pub rect: Option<(i32, i32, i32, i32)>,
    pub actions: Vec<String>,
    /// Current text of an editable field, or its placeholder.
    pub value: Option<String>,
    pub interactive: bool,
    pub obj: ObjectRefOwned,
}

impl Element {
    pub fn center(&self) -> Option<(i32, i32)> { self.rect.map(|(x, y, w, h)| (x + w / 2, y + h / 2)) }
    pub fn is_password(&self) -> bool { self.role == "PasswordText" }
    pub fn line(&self) -> String {
        let mut s = format!("[{}] {}", self.id, self.role);
        if !self.name.is_empty() { s.push_str(&format!(" \"{}\"", truncate(&self.name, 80))); }
        if !self.states.is_empty() { s.push_str(&format!(" ({})", self.states.join(","))); }
        if let Some(v) = &self.value { s.push_str(&format!(" value=\"{}\"", truncate(v, 60))); }
        if self.interactive && !self.actions.is_empty() { s.push_str(&format!(" actions={}", self.actions.join("/"))); }
        if self.rect.is_none() { s.push_str(" [no box]"); }
        s
    }
}

#[derive(Debug, Clone)]
pub struct Snapshot {
    pub app_name: String,
    pub window_title: String,
    pub elements: Vec<Element>,
    /// True when element rectangles are real screen coordinates.
    pub boxes_known: bool,
}

impl Snapshot {
    pub fn focused(&self) -> Option<&Element> { self.elements.iter().find(|e| e.states.contains(&"focused")) }
    pub fn get(&self, id: usize) -> Option<&Element> { self.elements.iter().find(|e| e.id == id) }
}

pub fn truncate(s: &str, n: usize) -> String {
    let t: String = s.chars().take(n).collect();
    if s.chars().count() > n { format!("{t}…") } else { t }
}

pub struct A11y {
    conn: AccessibilityConnection,
}

struct Node {
    obj: ObjectRefOwned,
    role: String,
    name: String,
    state: atspi::StateSet,
    child_count: i32,
}

impl A11y {
    pub async fn connect() -> Result<Self> {
        let conn = AccessibilityConnection::new().await.context("cannot reach the accessibility bus")?;
        Ok(Self { conn })
    }

    fn zconn(&self) -> &atspi::zbus::Connection { self.conn.connection() }

    async fn node(&self, obj: ObjectRefOwned) -> Option<Node> {
        let p = obj.as_accessible_proxy(self.zconn()).await.ok()?;
        let (role, name, state, cc) = futures_util::join!(p.get_role(), p.name(), p.get_state(), p.child_count());
        Some(Node {
            role: format!("{:?}", role.ok()?),
            name: name.unwrap_or_default(),
            state: state.ok()?,
            child_count: cc.unwrap_or(0),
            obj: obj.clone(),
        })
    }

    async fn children(&self, obj: &ObjectRefOwned) -> Vec<ObjectRefOwned> {
        let Ok(p) = obj.as_accessible_proxy(self.zconn()).await else { return vec![] };
        p.get_children().await.unwrap_or_default()
    }

    /// Finds the active top-level window; prefers one whose title matches the bridge's focused window.
    async fn active_window(&self, focus: Option<&FocusedWindow>, want_title: Option<&str>) -> Result<(String, Node)> {
        let want = want_title.map(str::to_lowercase).or_else(|| focus.map(|f| f.title.to_lowercase())).filter(|t| !t.is_empty());
        let root = self.conn.root_accessible_on_registry().await?;
        let apps = root.get_children().await?;
        let mut fallback = None;
        for app in apps {
            let app_name = match app.as_accessible_proxy(self.zconn()).await {
                Ok(p) => p.name().await.unwrap_or_default(),
                Err(_) => continue,
            };
            if matches!(app_name.as_str(), "gnome-shell" | "mutter-x11-frames") { continue; }
            for w in self.children(&app).await {
                let Some(n) = self.node(w).await else { continue };
                let active = n.state.contains(State::Active);
                if let Some(w) = &want {
                    let name = n.name.to_lowercase();
                    if name == *w || (want_title.is_some() && name.contains(w.as_str())) {
                        return Ok((app_name, n));
                    }
                }
                if active && fallback.is_none() {
                    fallback = Some((app_name.clone(), n));
                }
            }
        }
        fallback.context("no focused window found in the accessibility tree")
    }

    pub async fn snapshot(&self, focus: Option<&FocusedWindow>) -> Result<Snapshot> {
        self.snapshot_of(focus, None).await
    }

    /// Like `snapshot`, but reads the window whose title contains `title` instead of the focused one.
    pub async fn snapshot_of(&self, focus: Option<&FocusedWindow>, title: Option<&str>) -> Result<Snapshot> {
        let (app_name, win) = self.active_window(focus, title).await?;
        let window_title = win.name.clone();

        // Work out how to turn element extents into screen coordinates.
        let win_screen = self.extents(&win.obj, CoordType::Screen).await;
        let (coord, offset, boxes_known) = match (focus, win_screen) {
            (Some(f), _) if f.is_x11 => (CoordType::Screen, (0, 0), true),
            // GTK4 measures from the visible frame, not the shadow-inclusive buffer (verified 17 Dec).
            (Some(f), _) => (CoordType::Window, (f.frame.0, f.frame.1), true),
            // XWayland apps without the bridge still report real screen positions.
            (None, Some((x, y, _, _))) if x != 0 || y != 0 => (CoordType::Screen, (0, 0), true),
            _ => (CoordType::Window, (0, 0), false),
        };

        // Breadth-first walk, skipping subtrees that are not on screen.
        let mut found: Vec<Node> = Vec::new();
        let mut frontier = vec![win];
        let mut visited = 0usize;
        while !frontier.is_empty() && visited < MAX_NODES {
            let mut next_objs = Vec::new();
            for n in frontier.drain(..) {
                visited += 1;
                let showing = n.state.contains(State::Showing) || n.state.contains(State::Visible);
                if !showing { continue; }
                if n.child_count > 0 && n.child_count <= MAX_CHILDREN {
                    next_objs.push(n.obj.clone());
                }
                found.push(n);
            }
            let kids: Vec<ObjectRefOwned> = join_all(next_objs.iter().map(|o| self.children(o))).await
                .into_iter().flatten().collect();
            let budget = MAX_NODES.saturating_sub(visited);
            frontier = join_all(kids.into_iter().take(budget).map(|o| self.node(o))).await
                .into_iter().flatten().collect();
        }

        // Pick elements worth showing to the model: interactive first, then context text.
        let mut candidates: Vec<(bool, Node)> = Vec::new();
        for n in found.into_iter().skip(1) {
            let editable_text = n.role == "Text" && n.state.contains(State::Editable);
            let interactive = INTERACTIVE.contains(&n.role.as_str()) || editable_text;
            let context = CONTEXT.contains(&n.role.as_str()) && !n.name.trim().is_empty();
            if !(interactive || context) { continue; }
            if !n.state.contains(State::Showing) { continue; }
            candidates.push((interactive, n));
        }
        // A button's inner label repeats the button's name: keep only the button.
        let named: std::collections::HashSet<String> = candidates.iter().filter(|(i, _)| *i).map(|(_, n)| n.name.clone()).collect();
        candidates.retain(|(i, n)| *i || !named.contains(&n.name));
        candidates.sort_by_key(|(i, _)| !*i);
        candidates.truncate(MAX_ELEMENTS * 2);

        let details = join_all(candidates.iter().map(|(interactive, n)| async move {
            let rect = self.extents(&n.obj, coord).await;
            let actions = if *interactive { self.action_names(&n.obj).await } else { vec![] };
            let editable = n.state.contains(State::Editable);
            let value = if editable { self.field_value(&n.obj).await } else { None };
            (rect, actions, value)
        })).await;

        let mut elements = Vec::new();
        let screen_w = 10_000;
        for ((interactive, n), (rect, actions, value)) in candidates.into_iter().zip(details) {
            let rect = if boxes_known {
                match rect {
                    Some((x, y, w, h)) if w > 1 && h > 1 && w < screen_w => Some((x + offset.0, y + offset.1, w, h)),
                    _ => continue, // zero-size or off-screen: not clickable
                }
            } else { None };
            let states = state_words(&n.state);
            elements.push(Element {
                id: elements.len() + 1,
                role: if n.role == "Text" { "EditableText".into() } else { n.role },
                name: n.name.split_whitespace().collect::<Vec<_>>().join(" "),
                states,
                rect,
                actions,
                value,
                interactive,
                obj: n.obj,
            });
            if elements.len() >= MAX_ELEMENTS { break; }
        }
        Ok(Snapshot { app_name, window_title, elements, boxes_known })
    }

    async fn extents(&self, obj: &ObjectRefOwned, coord: CoordType) -> Option<(i32, i32, i32, i32)> {
        let p = ComponentProxy::builder(self.zconn())
            .destination(obj.name()?.clone()).ok()?
            .path(obj.path().clone()).ok()?
            .cache_properties(atspi::zbus::proxy::CacheProperties::No)
            .build().await.ok()?;
        p.get_extents(coord).await.ok()
    }

    /// Text in an editable field; falls back to its placeholder ("placeholder: ...").
    async fn field_value(&self, obj: &ObjectRefOwned) -> Option<String> {
        let name = obj.name()?.clone();
        if let Ok(tp) = TextProxy::builder(self.zconn()).destination(name.clone()).ok()?.path(obj.path().clone()).ok()?
            .cache_properties(atspi::zbus::proxy::CacheProperties::No).build().await
        {
            if let Ok(t) = tp.get_text(0, 200).await {
                if !t.trim().is_empty() { return Some(t); }
            }
        }
        let p = obj.as_accessible_proxy(self.zconn()).await.ok()?;
        let attrs = p.get_attributes().await.ok()?;
        attrs.get("placeholder-text").map(|ph| format!("placeholder: {ph}"))
    }

    async fn action_proxy(&self, obj: &ObjectRefOwned) -> Option<ActionProxy<'static>> {
        ActionProxy::builder(self.zconn())
            .destination(obj.name()?.clone()).ok()?
            .path(obj.path().clone()).ok()?
            .cache_properties(atspi::zbus::proxy::CacheProperties::No)
            .build().await.ok()
    }

    async fn action_names(&self, obj: &ObjectRefOwned) -> Vec<String> {
        let Some(p) = self.action_proxy(obj).await else { return vec![] };
        p.get_actions().await.map(|v| v.into_iter().map(|a| a.name).filter(|n| !n.is_empty()).collect())
            .unwrap_or_default()
    }

    /// Runs the element's default action ("click", "press", "activate", "jump"...).
    pub async fn do_default_action(&self, el: &Element) -> Result<bool> {
        let p = self.action_proxy(&el.obj).await.context("element has no actions")?;
        let names = p.get_actions().await?;
        let idx = names.iter().position(|a| matches!(a.name.to_lowercase().as_str(), "click" | "press" | "activate" | "jump" | "toggle" | "open"))
            .unwrap_or(0);
        if names.is_empty() { anyhow::bail!("element has no actions"); }
        Ok(p.do_action(idx as i32).await?)
    }

    pub async fn grab_focus(&self, el: &Element) -> Result<bool> {
        let p = ComponentProxy::builder(self.zconn())
            .destination(el.obj.name().context("no bus name")?.clone())?
            .path(el.obj.path().clone())?
            .build().await?;
        Ok(p.grab_focus().await?)
    }

    /// Inserts text at the caret of an editable element (works for any script, e.g. Bangla).
    pub async fn insert_text(&self, el: &Element, text: &str) -> Result<bool> {
        let name = el.obj.name().context("no bus name")?.clone();
        let tp = TextProxy::builder(self.zconn()).destination(name.clone())?.path(el.obj.path().clone())?.build().await?;
        let caret = tp.caret_offset().await.unwrap_or(-1);
        let ep = EditableTextProxy::builder(self.zconn()).destination(name)?.path(el.obj.path().clone())?.build().await?;
        let pos = if caret < 0 { tp.character_count().await.unwrap_or(0) } else { caret };
        Ok(ep.insert_text(pos, text, text.chars().count() as i32).await?)
    }
}

fn state_words(s: &atspi::StateSet) -> Vec<&'static str> {
    let mut v = Vec::new();
    if s.contains(State::Focused) { v.push("focused"); }
    if s.contains(State::Checked) { v.push("checked"); }
    if s.contains(State::Selected) { v.push("selected"); }
    if s.contains(State::Expanded) { v.push("expanded"); }
    if s.contains(State::Pressed) { v.push("pressed"); }
    if !s.contains(State::Sensitive) && !s.contains(State::Enabled) { v.push("disabled"); }
    v
}
