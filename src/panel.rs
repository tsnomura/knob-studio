//! Button panel served by ahk-http (`GET /panel?token=…`) for a tablet: the
//! two left key blocks of the DaVinci Resolve Speed Editor. The search dial
//! and the keys right of it are left to the ShuttleXpress.
//!
//! Each key fires `http:<name>` with press and release (`/action/<name>/down`,
//! `/up`), so `hold` and combinations (`http:split+shuttle:jogR`) work. As on
//! the Speed Editor, pressing again quickly fires the second function written
//! under the label (ROLL → SLIDE), held as well.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Gray,
    Dark,
    Light,
    Red,
}

#[derive(Debug)]
pub struct Key {
    pub name: &'static str,
    /// Lines separated by `\n`.
    pub label: &'static str,
    /// Second function: trigger name and label under the key.
    pub second: Option<(&'static str, &'static str)>,
    /// Width in half keys.
    pub width: u8,
    pub tone: Tone,
}

/// Keys of a block, row by row.
#[derive(Debug)]
pub struct Group {
    /// Width in half keys.
    pub width: u8,
    pub keys: &'static [Key],
}

const fn key(name: &'static str, label: &'static str, tone: Tone) -> Key {
    Key { name, label, second: None, width: 2, tone }
}

const fn key2(name: &'static str, label: &'static str, second: &'static str, second_label: &'static str, tone: Tone) -> Key {
    Key { name, label, second: Some((second, second_label)), width: 2, tone }
}

const fn wide(mut key: Key, width: u8) -> Key {
    key.width = width;
    key
}

use Tone::{Dark, Gray, Light, Red};

/// Columns left to right, each with its blocks top to bottom.
pub const COLUMNS: [&[Group]; 2] = [
    &[
        Group { width: 6, keys: &[
            key2("smartInsert", "SMART\nINSRT", "smartInsertClip", "CLIP", Gray),
            key2("append", "APPND", "appendClip", "CLIP", Gray),
            key("rippleOverwrite", "RIPL\nO/WR", Gray),
            key2("closeUp", "CLOSE\nUP", "closeUpYpos", "YPOS", Gray),
            key("placeOnTop", "PLACE\nON TOP", Gray),
            key("sourceOverwrite", "SRC\nO/WR", Gray),
        ] },
        Group { width: 6, keys: &[
            wide(key2("in", "IN", "inClear", "CLR", Light), 3),
            wide(key2("out", "OUT", "outClear", "CLR", Light), 3),
            key("trimIn", "TRIM\nIN", Dark),
            key("trimOut", "TRIM\nOUT", Dark),
            key2("roll", "ROLL", "slide", "SLIDE", Dark),
            key("slipSource", "SLIP\nSRC", Dark),
            key("slipDest", "SLIP\nDEST", Dark),
            key2("transDur", "TRANS\nDUR", "transDurSet", "SET", Dark),
            key("cut", "CUT", Gray),
            key("dissolve", "DIS", Gray),
            key("smoothCut", "SMTH\nCUT", Gray),
        ] },
    ],
    &[
        Group { width: 8, keys: &[
            key2("esc", "ESC", "undo", "UNDO", Gray),
            key("syncBin", "SYNC\nBIN", Gray),
            key2("audioLevel", "AUDIO\nLEVEL", "marker", "MARK", Dark),
            key2("fullView", "FULL\nVIEW", "review", "RVW", Red),
            key2("trans", "TRANS", "title", "TITLE", Gray),
            key2("split", "SPLIT", "move", "MOVE", Gray),
            key2("snap", "SNAP", "snapMenu", "≡", Gray),
            key("rippleDelete", "RIPL\nDEL", Gray),
        ] },
        Group { width: 8, keys: &[
            key("cam7", "CAM\n7", Dark),
            key("cam8", "CAM\n8", Dark),
            key("cam9", "CAM\n9", Dark),
            key2("liveOverwrite", "LIVE\nO/WR", "liveOverwriteRnd", "RND", Gray),
            key("cam4", "CAM\n4", Dark),
            key("cam5", "CAM\n5", Dark),
            key("cam6", "CAM\n6", Dark),
            key("videoOnly", "VIDEO\nONLY", Gray),
            key("cam1", "CAM\n1", Dark),
            key("cam2", "CAM\n2", Dark),
            key("cam3", "CAM\n3", Dark),
            key("audioOnly", "AUDIO\nONLY", Gray),
            wide(key("stopPlay", "STOP/PLAY", Gray), 8),
        ] },
    ],
];

pub fn keys() -> impl Iterator<Item = &'static Key> {
    COLUMNS.iter().flat_map(|column| column.iter()).flat_map(|group| group.keys)
}

/// Trigger names of all keys and second functions (after `http:`).
pub fn names() -> impl Iterator<Item = &'static str> {
    keys().flat_map(|k| std::iter::once(k.name).chain(k.second.map(|(name, _)| name)))
}

/// Where trigger name comes from, e.g. "Panel ROLL" or "Panel ROLL 2度押し（SLIDE）".
pub fn label(name: &str) -> Option<String> {
    keys().find_map(|k| {
        let label = k.label.replace('\n', " ");
        if k.name == name {
            Some(format!("Panel {label}"))
        } else {
            k.second.filter(|(second, _)| *second == name).map(|(_, second)| format!("Panel {label} 2度押し（{second}）"))
        }
    })
}

/// Key placed on the Panel page of knob-studio, in logical pixels.
#[derive(Debug)]
pub struct Placed {
    pub key: &'static Key,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// Blocks (x, y, width, height) and keys of the panel drawn with keys of
/// `unit * 2 + gap` pixels, `gap` apart.
pub fn layout(unit: f32, gap: f32) -> (Vec<[f32; 4]>, Vec<Placed>) {
    let half = unit + gap;
    let row = 2.0 * unit + gap;
    // between blocks
    let space = 3.0 * gap;
    let mut groups = vec![];
    let mut placed = vec![];
    let mut left = 0.0;
    for column in COLUMNS {
        let mut top = 0.0;
        let mut column_width: f32 = 0.0;
        for group in column {
            let (mut col, mut line) = (0u8, 0u8);
            for key in group.keys {
                if col + key.width > group.width {
                    (col, line) = (0, line + 1);
                }
                placed.push(Placed {
                    key,
                    x: left + gap + col as f32 * half,
                    y: top + gap + line as f32 * (row + gap),
                    width: key.width as f32 * half - gap,
                    height: row,
                });
                col += key.width;
            }
            let width = group.width as f32 * half + gap;
            let height = (line + 1) as f32 * (row + gap) + gap;
            groups.push([left, top, width, height]);
            top += height + space;
            column_width = column_width.max(width);
        }
        left += column_width + space;
    }
    (groups, placed)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The page. Keys whose names `used` rejects (no rule) are dimmed.
pub fn html(used: impl Fn(&str) -> bool) -> String {
    let mut columns = String::new();
    for column in COLUMNS {
        columns.push_str("<div class=\"column\">");
        for group in column {
            columns.push_str(&format!("<div class=\"group\" style=\"--w:{}\">", group.width));
            for key in group.keys {
                let tone = match key.tone {
                    Gray => "gray",
                    Dark => "dark",
                    Light => "light",
                    Red => "red",
                };
                let on = used(key.name) || key.second.is_some_and(|(name, _)| used(name));
                let (second_attr, second_label) = match key.second {
                    Some((name, label)) => (format!(" data-second=\"{name}\""), format!("<small>{}</small>", escape(label))),
                    None => (String::new(), String::new()),
                };
                columns.push_str(&format!(
                    "<button class=\"key {tone}{off}\" style=\"--span:{}\" data-name=\"{}\"{second_attr}><span>{}</span>{second_label}</button>",
                    key.width,
                    key.name,
                    escape(key.label).replace('\n', "<br>"),
                    off = if on { "" } else { " off" },
                ));
            }
            columns.push_str("</div>");
        }
        columns.push_str("</div>");
    }
    PAGE.replace("{{COLUMNS}}", &columns)
}

const PAGE: &str = r#"<!doctype html>
<html lang="ja">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no,viewport-fit=cover">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">
<meta name="apple-mobile-web-app-title" content="Edit Panel">
<title>Edit Panel</title>
<style>
:root { --h: 42px; --gap: 8px; }
html, body {
  margin: 0; height: 100%; overflow: hidden; background: #1d1e20; color: #e6e6e6;
  font-family: -apple-system, "Segoe UI", system-ui, sans-serif;
  -webkit-user-select: none; user-select: none; -webkit-touch-callout: none;
  touch-action: none; -webkit-tap-highlight-color: transparent;
}
#panel {
  position: absolute; left: 50%; top: 50%; transform-origin: center;
  padding: 18px 22px 22px; border-radius: 28px; background: #4b4c50;
  box-shadow: inset 0 1px 0 #6a6b70, 0 10px 40px #000a;
}
header { display: flex; justify-content: space-between; align-items: baseline; height: 28px; margin-bottom: 10px; }
header b { font-weight: 400; letter-spacing: .04em; color: #d8d8d8; }
#status { font-size: 13px; color: #9a9ba0; }
#status.ok::before { content: "● "; color: #5fd068; }
#status.error { color: #ff8a80; }
#status.error::before { content: "● "; }
.columns { display: flex; gap: 28px; }
.column { display: flex; flex-direction: column; gap: 24px; }
.group {
  display: grid; grid-template-columns: repeat(var(--w), var(--h)); grid-auto-rows: calc(2 * var(--h) + var(--gap));
  gap: var(--gap); padding: var(--gap); border-radius: 10px; background: #111214;
}
.key {
  grid-column: span var(--span); position: relative; border: 0; border-radius: 8px; padding: 0;
  font-family: inherit; font-size: 13px; font-weight: 600; line-height: 1.25; letter-spacing: .02em; color: #e8e8e8;
  display: flex; flex-direction: column; align-items: center; justify-content: center;
  box-shadow: inset 0 -5px 0 #0006, inset 0 1px 0 #fff2; transition: transform 40ms, filter 40ms;
}
.key small { position: absolute; bottom: 9px; font-size: 9px; font-weight: 700; opacity: .75; }
.key.gray { background: #55575b; }
.key.dark { background: #2c2d30; }
.key.light { background: #e9e9e5; color: #555; }
.key.red { background: #8e2f2f; }
.key.off { opacity: .45; }
.key.down { transform: translateY(2px); filter: brightness(1.35); box-shadow: inset 0 -2px 0 #0006; }
.key.second { outline: 2px solid #f0b040; outline-offset: -2px; }
</style>
</head>
<body>
<div id="panel">
  <header><b>DAVINCI RESOLVE <span style="opacity:.5">EDIT PANEL</span></b><span id="status"></span></header>
  <div class="columns">{{COLUMNS}}</div>
</div>
<script>
"use strict";
// Pressing a key sends /down, and again every KEEP_MS while held (AutoHotkey
// releases it when they stop); releasing sends /up. Requests go one at a time
// so that /up never overtakes /down.
const KEEP_MS = 500, DOUBLE_MS = 350, TIMEOUT_MS = 3000;
const token = new URLSearchParams(location.search).get("token") || "";
const panel = document.getElementById("panel");
const status = document.getElementById("status");

function fit() {
  const s = Math.min(innerWidth / panel.offsetWidth, innerHeight / panel.offsetHeight) * 0.97;
  panel.style.transform = `translate(-50%, -50%) scale(${s})`;
}
addEventListener("resize", fit);
fit();

function show(code, name) {
  const messages = {
    0: "PC に届きません", 401: "トークンが違います（URL の ?token=）",
    404: `http:${name} のルールがありません`, 503: "AutoHotkey が動いていません",
    504: "AutoHotkey が応答しません",
  };
  const error = code >= 300 || code === 0;
  status.className = error ? "error" : "ok";
  status.textContent = error ? (messages[code] || `エラー ${code}`) : "接続中";
}
if (!token) { status.className = "error"; status.textContent = "URL に ?token= を付けて開きます"; }

let queue = Promise.resolve();
function post(name, op) {
  queue = queue.then(async () => {
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(), TIMEOUT_MS);
    try {
      const r = await fetch(`/action/${name}/${op}`, {
        method: "POST", headers: { Authorization: `Bearer ${token}` }, signal: abort.signal,
      });
      show(r.status, name);
    } catch {
      show(0, name);
    } finally {
      clearTimeout(timer);
    }
  });
}

// pointerId → { key, name, keep }
const pressed = new Map();
// key → time of last release, for second functions
const released = new WeakMap();

function press(e) {
  const key = e.currentTarget;
  e.preventDefault();
  key.setPointerCapture(e.pointerId);
  const second = key.dataset.second;
  const again = performance.now() - (released.get(key) ?? -Infinity) < DOUBLE_MS;
  const name = second && again ? second : key.dataset.name;
  key.classList.add("down");
  key.classList.toggle("second", name === second);
  post(name, "down");
  pressed.set(e.pointerId, { key, name, keep: setInterval(() => post(name, "down"), KEEP_MS) });
}

function release(id) {
  const p = pressed.get(id);
  if (!p) return;
  pressed.delete(id);
  clearInterval(p.keep);
  post(p.name, "up");
  released.set(p.key, p.name === p.key.dataset.second ? -Infinity : performance.now());
  if (![...pressed.values()].some(q => q.key === p.key)) p.key.classList.remove("down", "second");
}

for (const key of document.querySelectorAll(".key")) key.addEventListener("pointerdown", press);
for (const type of ["pointerup", "pointercancel"]) addEventListener(type, e => release(e.pointerId));
document.addEventListener("visibilitychange", () => {
  if (document.hidden) for (const id of [...pressed.keys()]) release(id);
});
addEventListener("contextmenu", e => e.preventDefault());
</script>
</body>
</html>
"#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ahk::is_http_name;

    #[test]
    fn names_are_unique_http_names() {
        let mut names: Vec<&str> = names().collect();
        assert!(names.iter().all(|n| is_http_name(n)));
        let count = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), count);
    }

    #[test]
    fn rows_fill_groups() {
        for group in COLUMNS.iter().flat_map(|c| c.iter()) {
            let total: u32 = group.keys.iter().map(|k| k.width as u32).sum();
            assert_eq!(total % group.width as u32, 0);
        }
    }

    #[test]
    fn layout_rows() {
        let (groups, placed) = layout(20.0, 4.0);
        assert_eq!(groups.len(), 4);
        assert_eq!(placed.len(), keys().count());
        let find = |name: &str| placed.iter().find(|p| p.key.name == name).unwrap();
        // IN and OUT share a row as wide as three keys
        assert_eq!(find("in").y, find("out").y);
        assert_eq!(find("out").x + find("out").width, find("rippleOverwrite").x + find("rippleOverwrite").width);
        assert!(find("trimIn").y > find("in").y);
        assert_eq!(find("stopPlay").width, groups[3][2] - 8.0);
    }

    #[test]
    fn labels() {
        assert_eq!(label("trimIn").as_deref(), Some("Panel TRIM IN"));
        assert_eq!(label("slide").as_deref(), Some("Panel ROLL 2度押し（SLIDE）"));
        assert_eq!(label("mute"), None);
        let page = html(|name| name == "roll");
        assert!(page.contains(r#"class="key dark" style="--span:2" data-name="roll" data-second="slide""#));
        assert!(page.contains(r#"class="key dark off" style="--span:2" data-name="trimIn""#));
    }
}
