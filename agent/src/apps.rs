//! Launch apps by name from their .desktop files (no typing into the overview search,
//! where web-search providers can hijack the query).
use anyhow::{bail, Result};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct App {
    pub name: String,
    pub path: PathBuf,
    /// Lower-case strings a window of this app carries as its wm_class (desktop id, StartupWMClass).
    pub wm_keys: Vec<String>,
    /// D-Bus name for apps started by D-Bus activation (DBusActivatable=true), e.g. org.gnome.Settings.
    pub dbus_name: Option<String>,
    score: u32,
}

impl App {
    pub fn owns(&self, wm_class: &str) -> bool {
        let c = wm_class.to_lowercase();
        !c.is_empty() && self.wm_keys.iter().any(|k| !k.is_empty() && (c == *k || c.ends_with(&format!(".{k}")) || k.ends_with(&format!(".{c}"))))
    }
}

fn dirs() -> Vec<PathBuf> {
    let home = PathBuf::from(std::env::var("HOME").unwrap_or_default());
    vec![
        home.join(".local/share/applications"),
        home.join(".local/share/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/flatpak/exports/share/applications"),
        PathBuf::from("/var/lib/snapd/desktop/applications"),
        PathBuf::from("/usr/local/share/applications"),
        PathBuf::from("/usr/share/applications"),
    ]
}

pub fn find(query: &str) -> Option<App> {
    let q = query.trim().to_lowercase();
    let q = q.trim_start_matches("the ").trim_end_matches(" app").trim();
    if q.is_empty() { return None; }
    let mut best: Option<App> = None;
    for d in dirs() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("desktop") { continue; }
            let Ok(text) = std::fs::read_to_string(&p) else { continue };
            let (mut name, mut generic, mut keywords, mut wmclass, mut hidden, mut in_entry) = (String::new(), String::new(), String::new(), String::new(), false, false);
            let mut dbus = false;
            for line in text.lines() {
                let l = line.trim();
                if l.starts_with('[') { in_entry = l == "[Desktop Entry]"; continue; }
                if !in_entry { continue; }
                if let Some(v) = l.strip_prefix("Name=") { name = v.to_string(); }
                else if let Some(v) = l.strip_prefix("GenericName=") { generic = v.to_string(); }
                else if let Some(v) = l.strip_prefix("Keywords=") { keywords = v.to_string(); }
                else if let Some(v) = l.strip_prefix("StartupWMClass=") { wmclass = v.to_lowercase(); }
                else if l == "DBusActivatable=true" { dbus = true; }
                else if l == "NoDisplay=true" || l == "Hidden=true" { hidden = true; }
                else if l.starts_with("Type=") && l != "Type=Application" { hidden = true; }
            }
            if hidden || name.is_empty() { continue; }
            let (n, g, k) = (name.to_lowercase(), generic.to_lowercase(), keywords.to_lowercase());
            let id = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
            let score = if n == q { 100 }
                else if n.starts_with(q) { 80 }
                else if n.split_whitespace().any(|w| w == q) { 70 }
                else if id.ends_with(&format!(".{q}")) || id == q { 65 }
                else if g == q { 60 }
                else if n.contains(q) { 50 }
                else if g.contains(q) { 40 }
                else if k.split(';').any(|w| w == q) { 30 }
                else { 0 };
            if score > best.as_ref().map(|b| b.score).unwrap_or(0) {
                let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
                best = Some(App { name, path: p.clone(), wm_keys: vec![id.clone(), wmclass.clone()],
                                  dbus_name: dbus.then_some(stem), score });
            }
        }
    }
    best
}

pub fn launch(app: &App) -> Result<()> {
    // D-Bus activated apps (Files, Settings, Text Editor…): `gio launch` exits before its Activate
    // call lands, which leaves the app running as a service with no window. Call Activate directly;
    // gdbus waits for the reply, so the service has time to start.
    if let Some(name) = &app.dbus_name {
        let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
        let st = std::process::Command::new("gdbus")
            .args(["call", "--session", "--dest", name, "--object-path", &path,
                   "--method", "org.freedesktop.Application.Activate", "{}"])
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn();
        if st.is_ok() { return Ok(()); }
    }
    let st = std::process::Command::new("gio").arg("launch").arg(&app.path)
        .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
        .spawn();
    if st.is_err() { bail!("could not launch {}", app.name); }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn resolves_common_apps() {
        for q in ["Files", "Calculator", "Settings", "Text Editor", "LibreOffice Writer", "Brave", "Firefox", "Terminal"] {
            let a = super::find(q);
            println!("{q:20} -> {:?}", a.as_ref().map(|a| (&a.name, a.path.file_name().unwrap())));
            assert!(a.is_some(), "{q} not found");
        }
    }
}
