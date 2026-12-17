//! X keysyms for key names and characters.
use anyhow::{bail, Result};

pub fn named(name: &str) -> Option<i32> {
    let n = name.to_ascii_lowercase();
    Some(match n.as_str() {
        "ctrl" | "control" | "control_l" => 0xffe3,
        "shift" | "shift_l" => 0xffe1,
        "alt" | "alt_l" => 0xffe9,
        "super" | "win" | "meta" | "cmd" | "super_l" => 0xffeb,
        "enter" | "return" => 0xff0d,
        "tab" => 0xff09,
        "esc" | "escape" => 0xff1b,
        "backspace" => 0xff08,
        "delete" | "del" => 0xffff,
        "insert" => 0xff63,
        "home" => 0xff50,
        "end" => 0xff57,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" | "page_up" | "prior" => 0xff55,
        "pagedown" | "page_down" | "next" => 0xff56,
        "space" => 0x20,
        "menu" => 0xff67,
        "print" => 0xff61,
        _ => {
            if let Some(num) = n.strip_prefix('f').and_then(|d| d.parse::<i32>().ok()) {
                if (1..=24).contains(&num) { return Some(0xffbe + num - 1); }
            }
            return None;
        }
    })
}

pub fn char_keysym(ch: char) -> i32 {
    let c = ch as u32;
    match ch {
        '\n' => 0xff0d,
        '\t' => 0xff09,
        _ if (0x20..=0x7e).contains(&c) || (0xa0..=0xff).contains(&c) => c as i32,
        _ => (0x0100_0000 + c) as i32,
    }
}

pub fn parse_combo(spec: &str) -> Result<Vec<i32>> {
    let mut out = Vec::new();
    for part in spec.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some(s) = named(part) { out.push(s); continue; }
        let mut chars = part.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) => out.push(char_keysym(c.to_ascii_lowercase())),
            _ => bail!("unknown key '{part}' in '{spec}'"),
        }
    }
    if out.is_empty() { bail!("empty key combo"); }
    Ok(out)
}

pub fn is_plain_ascii(text: &str) -> bool { text.chars().all(|c| c == '\n' || c == '\t' || (' '..='~').contains(&c)) }
