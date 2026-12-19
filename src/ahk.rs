//! Rules file shared with `ResolveKnob.ahk` (knob_rules.ini).
//!
//! AHK reads it with Windows INI functions, so it is written as UTF-16 LE
//! with BOM. AHK may add cursors by itself (Alt+F1), so file may change
//! while it is open here.

use std::path::Path;
use std::time::SystemTime;

use anyhow::{Context as _, Result};
use ch57x_keyboard_tool::keyboard::{Code, KeyboardEvent, Macro, MediaCode, WellKnownCode};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub trigger: String,
    /// Cursor context name or `*`.
    pub context: String,
    /// `scrub <px>`, `send <keys>`, `hold <key>` or `run <command line>`.
    pub action: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionKind {
    Scrub,
    Send,
    /// Key is held down while trigger is.
    Hold,
    /// Command line started hidden, without waiting.
    Run,
}

impl ActionKind {
    pub const ALL: [ActionKind; 4] = [ActionKind::Scrub, ActionKind::Send, ActionKind::Hold, ActionKind::Run];

    pub fn name(self) -> &'static str {
        match self {
            ActionKind::Scrub => "scrub",
            ActionKind::Send => "send",
            ActionKind::Hold => "hold",
            ActionKind::Run => "run",
        }
    }
}

impl Rule {
    /// Keys of trigger: `F15+F18` means F18 while F15 is held.
    pub fn trigger_keys(&self) -> Vec<&str> {
        self.trigger.split('+').map(str::trim).collect()
    }

    /// Key whose press fires the rule.
    pub fn key(&self) -> &str {
        self.trigger_keys().last().copied().unwrap_or("")
    }

    /// Action name if rule is fired by HTTP (`http:<name>`, see `ahk-http`),
    /// alone or as last key of a combination.
    pub fn http_name(&self) -> Option<&str> {
        self.key().strip_prefix(HTTP_PREFIX)
    }

    /// Splits action into kind and argument.
    pub fn parsed_action(&self) -> Option<(ActionKind, &str)> {
        let (kind, arg) = self.action.trim().split_once(' ').unwrap_or((self.action.trim(), ""));
        let kind = ActionKind::ALL.into_iter().find(|k| k.name() == kind)?;
        Some((kind, arg.trim()))
    }

    pub fn error(&self) -> Option<String> {
        if self.trigger.trim().is_empty() {
            return Some("トリガーが空です".into());
        }
        if self.trigger_keys().iter().any(|k| k.is_empty()) {
            return Some("組み合わせは F15+F18 のように書きます".into());
        } else {
            let keys = self.trigger_keys();
            for (i, key) in keys.iter().enumerate() {
                if !key.contains(':') {
                    continue;
                }
                // HTTP は /down と /up で押す・離すを送れる（/action/<name> は押してすぐ離す）
                if let Some(name) = key.strip_prefix(HTTP_PREFIX) {
                    if !is_http_name(name) {
                        return Some("http: の後には英数字・-・_ で名前を書きます（例: http:mute）".into());
                    }
                    continue;
                }
                let Some(name) = key.strip_prefix(SHUTTLE_PREFIX) else {
                    return Some(format!("{key}: コロン付きのトリガーは http:名前 か shuttle:… だけです"));
                };
                match shuttle_held(name) {
                    None => return Some(format!("{key}: shuttle: の後は b1〜b5 / jogR / jogL / ringR / ringL / ring0 / ringR1〜ringR7 / ringL1〜ringL7 です")),
                    Some(false) if i + 1 < keys.len() => {
                        return Some(format!("{key} には押している間がないので、組み合わせの前半には使えません"));
                    }
                    Some(false) if matches!(self.parsed_action(), Some((ActionKind::Hold, _))) => {
                        return Some(format!("{key} には離す合図がないので hold は使えません"));
                    }
                    _ => {}
                }
            }
        }
        if self.context.trim().is_empty() {
            return Some("コンテキストが空です（どれでもよいなら *）".into());
        }
        if [&self.trigger, &self.context, &self.action].iter().any(|s| s.contains('|')) {
            return Some("| は使えません".into());
        }
        match self.parsed_action() {
            None => Some("動作は scrub / send / hold / run のどれかです".into()),
            Some((ActionKind::Scrub, arg)) if !is_scrub_arg(arg) => Some("scrub には移動量（整数）を指定します。速度で加速するなら 5 x4 のように最大倍率を付けます".into()),
            Some((ActionKind::Send, "")) => Some("send には送るキーを指定します".into()),
            Some((ActionKind::Send, arg)) if send_accel(arg).is_some_and(|n| n < 1.0) => Some("x の後の最大倍率は 1 以上です（例: send {Right} x4）".into()),
            Some((ActionKind::Send, arg)) if has_modifier_word(arg) => Some(match send_keys_suggestion(arg) {
                Some(keys) => format!("{arg} は文字として入力されます。キーを押すなら send {keys}（^ Ctrl, ! Alt, + Shift, # Win）"),
                None => "Ctrl+ / Alt+ などは文字として入力されます。修飾キーは ^ Ctrl, ! Alt, + Shift, # Win で書きます（例: send !z）".into(),
            }),
            Some((ActionKind::Hold, "")) => Some("hold には押すキー（Ctrl, LButton など）を指定します".into()),
            Some((ActionKind::Hold, arg)) if arg.contains(['{', '}', ' ']) => Some("hold にはキー名を 1 つだけ指定します（例: Ctrl）".into()),
            Some((ActionKind::Run, "")) => Some("run には実行するコマンドを指定します（例: run notepad.exe）".into()),
            _ => None,
        }
    }
}

pub const HTTP_PREFIX: &str = "http:";

/// Name usable in `/action/<name>` URL.
pub fn is_http_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// Contour ShuttleXpress, read by `ShuttleBridge.ahk`: `shuttle:<name>`.
/// The names here are the only definition: `shuttle_bridge` writes them
/// into the AHK script.
pub const SHUTTLE_PREFIX: &str = "shuttle:";
/// Buttons `b1`..`b5`, left to right.
const SHUTTLE_BUTTONS: u8 = 5;
/// Ring positions `ringR1`..`ringR7` and `ringL1`..`ringL7`.
const SHUTTLE_RING_STEPS: u8 = 7;

/// Shuttle triggers offered in the trigger list. Ring positions
/// (`ringR1`..`ringR7`, `ringL1`..`ringL7`) can be typed.
pub const SHUTTLE_TRIGGERS: [&str; 10] = [
    "shuttle:b1", "shuttle:b2", "shuttle:b3", "shuttle:b4", "shuttle:b5",
    "shuttle:jogL", "shuttle:jogR", "shuttle:ringL", "shuttle:ringR", "shuttle:ring0",
];

/// Whether shuttle trigger `name` (after `shuttle:`) has a held state:
/// buttons and ring positions do, jog clicks, ring repeats and ring0 don't.
/// None if there is no such trigger.
fn shuttle_held(name: &str) -> Option<bool> {
    let numbered = |n: &str, max: u8| n.len() == 1 && n.parse::<u8>().is_ok_and(|n| (1..=max).contains(&n));
    match name {
        "jogR" | "jogL" | "ringR" | "ringL" | "ring0" => Some(false),
        _ if name.strip_prefix('b').is_some_and(|n| numbered(n, SHUTTLE_BUTTONS)) => Some(true),
        _ if name.strip_prefix("ringR").or_else(|| name.strip_prefix("ringL")).is_some_and(|n| numbered(n, SHUTTLE_RING_STEPS)) => Some(true),
        _ => None,
    }
}

/// All shuttle triggers, in the order the Shuttle page draws them:
/// `b1`..`b5`, `jogL`, `jogR`, `ringL`, `ringR`, `ring0`, `ringR1`..`ringR7`, `ringL1`..`ringL7`.
pub fn shuttle_parts() -> Vec<String> {
    let mut parts: Vec<String> = (1..=SHUTTLE_BUTTONS).map(|i| format!("b{i}")).collect();
    parts.extend(["jogL", "jogR", "ringL", "ringR", "ring0"].map(String::from));
    for side in ["R", "L"] {
        parts.extend((1..=SHUTTLE_RING_STEPS).map(|i| format!("ring{side}{i}")));
    }
    parts.into_iter().map(|p| format!("{SHUTTLE_PREFIX}{p}")).collect()
}

/// Shuttle trigger with a held state (buttons, ring positions), which can
/// start a combination and use `hold`.
pub fn shuttle_has_held(key: &str) -> bool {
    key.strip_prefix(SHUTTLE_PREFIX).and_then(shuttle_held) == Some(true)
}

/// Expected trigger-name globals at top of `runtime/ShuttleBridge.ahk`.
#[cfg(test)]
fn shuttle_bridge_header() -> String {
    let name = |n: &str| format!("\"{SHUTTLE_PREFIX}{n}\"");
    let list = |names: Vec<String>| format!("[{}]", names.join(", "));
    let numbered = |prefix: &str, max: u8| list((1..=max).map(|i| name(&format!("{prefix}{i}"))).collect());
    let mut out = String::new();
    for (var, value) in [
        ("SHUTTLE_BUTTONS", numbered("b", SHUTTLE_BUTTONS)),
        ("SHUTTLE_JOG_R", name("jogR")),
        ("SHUTTLE_JOG_L", name("jogL")),
        ("SHUTTLE_RING_R", name("ringR")),
        ("SHUTTLE_RING_L", name("ringL")),
        ("SHUTTLE_RING_0", name("ring0")),
        ("SHUTTLE_RING_R_POSITIONS", numbered("ringR", SHUTTLE_RING_STEPS)),
        ("SHUTTLE_RING_L_POSITIONS", numbered("ringL", SHUTTLE_RING_STEPS)),
    ] {
        out.push_str(&format!("global {var} := {value}\n"));
    }
    out
}

/// Where shuttle trigger comes from, e.g. "Shuttle ジョグ右".
pub fn shuttle_label(key: &str) -> Option<String> {
    let name = key.strip_prefix(SHUTTLE_PREFIX)?;
    shuttle_held(name)?;
    Some(format!("Shuttle {}", match name {
        "jogR" => "ジョグ右".into(),
        "jogL" => "ジョグ左".into(),
        "ringR" => "リング右（くり返し）".into(),
        "ringL" => "リング左（くり返し）".into(),
        "ring0" => "リング中央".into(),
        _ if name.starts_with('b') => format!("ボタン{}", &name[1..]),
        _ => format!("リング{}{}", if name.starts_with("ringR") { "右" } else { "左" }, &name[5..]),
    }))
}

/// AHK `Send` prefix of modifier written as word (`Ctrl+`, `Alt+`, ...).
fn modifier_symbol(word: &str) -> Option<char> {
    match word.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some('^'),
        "alt" => Some('!'),
        "shift" => Some('+'),
        "win" => Some('#'),
        _ => None,
    }
}

/// Send argument has `Ctrl+` etc. outside `{...}`, which AHK types as text
/// although it was most likely meant as key combination.
fn has_modifier_word(arg: &str) -> bool {
    let mut depth = 0;
    // Last word before current position; spaces may stand between it and `+`.
    let mut word = String::new();
    let mut after_space = false;
    for c in arg.chars() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            '+' if depth == 0 && modifier_symbol(&word).is_some() => return true,
            _ => {}
        }
        if depth == 0 && c.is_ascii_alphabetic() {
            if after_space {
                word.clear();
                after_space = false;
            }
            word.push(c);
        } else if depth == 0 && c == ' ' {
            after_space = true;
        } else {
            word.clear();
        }
    }
    false
}

/// `Alt+Z` → `!z`, `Ctrl+Shift+Tab` → `^+{Tab}`, if whole argument is such combination.
fn send_keys_suggestion(arg: &str) -> Option<String> {
    let parts: Vec<&str> = arg.split('+').map(str::trim).collect();
    let (key, modifiers) = parts.split_last()?;
    let mut out = modifiers.iter().map(|m| modifier_symbol(m)).collect::<Option<String>>()?;
    if modifiers.is_empty() || key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if key.len() == 1 {
        out.push_str(&key.to_ascii_lowercase());
    } else {
        out.push_str(&format!("{{{key}}}"));
    }
    Some(out)
}

/// Host name label for `MdnsName`: drops `.local`, keeps letters, digits and `-`.
pub fn normalize_mdns_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let name = lower.strip_suffix(".local").unwrap_or(&lower);
    name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(63).collect()
}

/// `<px>` or `<px> x<max factor>`, e.g. `5` or `-5 x4`.
/// Maximum factor of `send <keys> x<n>` (keys repeated up to n times while
/// turning on, as scrub), if the argument ends with one.
pub fn send_accel(arg: &str) -> Option<f64> {
    let (keys, last) = arg.trim_end().rsplit_once(char::is_whitespace)?;
    if keys.trim().is_empty() {
        return None;
    }
    last.strip_prefix(['x', 'X'])?.parse::<f64>().ok()
}

fn is_scrub_arg(arg: &str) -> bool {
    let mut parts = arg.split_whitespace();
    let px_ok = parts.next().is_some_and(|px| px.parse::<i32>().is_ok());
    let factor_ok = match parts.next() {
        None => true,
        Some(f) => f.strip_prefix(['x', 'X']).is_some_and(|n| n.parse::<f64>().is_ok_and(|n| n >= 1.0)),
    };
    px_ok && factor_ok && parts.next().is_none()
}

/// Rules used only while the active window belongs to one of `exes`
/// (`[Apps] <name>=a.exe,b.exe`, rules in `[Rules.<name>]`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppRules {
    pub name: String,
    pub exes: Vec<String>,
    pub rules: Vec<Rule>,
}

/// Splits `a.exe, b.exe` into names.
pub fn parse_exes(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

/// Plain ch57x keymap stored inside `[Keymap]` of `knob_rules.ini` so
/// `ahk.rs` stays independent of `keymap.rs` (used directly by `ahk-http`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeymapLayerData {
    pub buttons: Vec<String>,
    pub knobs: Vec<[String; 3]>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapData {
    pub model: Option<String>,
    pub orientation: String,
    pub rows: u8,
    pub columns: u8,
    pub knobs: u8,
    pub layers: Vec<KeymapLayerData>,
}

impl Default for KeymapData {
    fn default() -> Self {
        Self {
            model: None,
            orientation: "normal".into(),
            rows: 1,
            columns: 3,
            knobs: 1,
            layers: vec![],
        }
    }
}

/// Rule blocks in evaluation order: global (`[Rules]`), one per app, default (`[Default]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Block {
    Global,
    App(usize),
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AhkRules {
    pub hold_ms: u32,
    pub release_ms: u32,
    /// Scrub accelerates while steps continue: pause longer than gap resets,
    /// factor reaches max at ramp steps.
    pub accel_gap_ms: u32,
    pub accel_ramp_steps: u32,
    /// Physical mouse movement, buttons and wheel are blocked while scrubbing.
    pub block_mouse: bool,
    /// Interval of `shuttle:ringR`/`ringL` repeats at ring position 1 and 7.
    pub shuttle_slow_ms: u32,
    pub shuttle_fast_ms: u32,
    /// Delay between keys sent by ring position rules (Resolve drops `l`s
    /// sent at once).
    pub shuttle_key_delay_ms: u32,
    /// AHK writes knob_debug.log.
    pub debug: bool,
    /// `ahk-http` listens on this port of all interfaces.
    pub http_port: u16,
    /// Bearer token for `ahk-http`. Empty disables it.
    pub http_token: String,
    /// `<name>.local` HttpBridge.ahk registers with Bonjour (dns-sd) for
    /// Android, which Windows' own mDNS doesn't answer. Empty: none.
    pub mdns_name: String,
    /// Optional Mini Keyboard keymap stored in `[Keymap]` (ignored by AHK).
    pub keymap: Option<KeymapData>,
    /// Cursor signature and context name.
    pub cursors: Vec<(String, String)>,
    /// Global rules (`[Rules]`), evaluated before app rules.
    pub rules: Vec<Rule>,
    pub apps: Vec<AppRules>,
    /// `[Default]`, evaluated after app rules.
    pub default_rules: Vec<Rule>,
}

impl Default for AhkRules {
    fn default() -> Self {
        Self {
            hold_ms: 500,
            release_ms: 80,
            accel_gap_ms: 800,
            accel_ramp_steps: 12,
            // ResolveKnob.ahk blocks when the setting is missing.
            block_mouse: true,
            shuttle_slow_ms: 400,
            shuttle_fast_ms: 30,
            shuttle_key_delay_ms: 40,
            debug: false,
            http_port: 8765,
            http_token: String::new(),
            mdns_name: String::new(),
            keymap: None,
            cursors: vec![],
            rules: vec![],
            apps: vec![],
            default_rules: vec![],
        }
    }
}

/// `trigger|context|action`.
fn parse_rule(value: &str) -> Option<Rule> {
    let mut parts = value.splitn(3, '|').map(str::trim);
    let (trigger, context, action) = (parts.next()?, parts.next()?, parts.next()?);
    Some(Rule { trigger: trigger.to_string(), context: context.to_string(), action: action.to_string() })
}

fn write_rules(out: &mut String, section: &str, rules: &[Rule]) {
    out.push_str(&format!("[{section}]\n"));
    for (i, rule) in rules.iter().enumerate() {
        out.push_str(&format!("{}={}|{}|{}\n", i + 1, rule.trigger.trim(), rule.context.trim(), rule.action.trim()));
    }
}

fn decode(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xff, 0xfe]) {
        let units: Vec<u16> = rest.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        let rest = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(bytes);
        String::from_utf8_lossy(rest).into_owned()
    }
}

impl AhkRules {
    pub fn parse(text: &str) -> Self {
        let mut rules = Self::default();
        // Section name as written; INI section names ignore case.
        let mut section = String::new();
        // `[Rules.<name>]` may come before `[Apps]`: (name, rules).
        let mut app_rules: Vec<(String, Vec<Rule>)> = vec![];
        let mut keymap_builder: Option<KeymapData> = None;
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with(';') {
                continue;
            }
            if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
                section = name.trim().to_string();
                if section.eq_ignore_ascii_case("keymap") && keymap_builder.is_none() {
                    keymap_builder = Some(KeymapData::default());
                }
                continue;
            }
            let Some((key, value)) = line.split_once('=') else { continue };
            let (key, value) = (key.trim(), value.trim());
            let lower = section.to_ascii_lowercase();
            if let Some(app) = lower.strip_prefix("rules.").map(|_| &section["rules.".len()..]) {
                if let Some(rule) = parse_rule(value) {
                    match app_rules.iter_mut().find(|(name, _)| name.eq_ignore_ascii_case(app)) {
                        Some((_, list)) => list.push(rule),
                        None => app_rules.push((app.to_string(), vec![rule])),
                    }
                }
                continue;
            }
            match lower.as_str() {
                "settings" => match key.to_ascii_lowercase().as_str() {
                    "holdms" => rules.hold_ms = value.parse().unwrap_or(rules.hold_ms),
                    "releasems" => rules.release_ms = value.parse().unwrap_or(rules.release_ms),
                    "accelgapms" => rules.accel_gap_ms = value.parse().unwrap_or(rules.accel_gap_ms),
                    "accelrampsteps" => rules.accel_ramp_steps = value.parse().unwrap_or(rules.accel_ramp_steps),
                    "blockmouse" => rules.block_mouse = value == "1",
                    "shuttleslowms" => rules.shuttle_slow_ms = value.parse().unwrap_or(rules.shuttle_slow_ms),
                    "shuttlefastms" => rules.shuttle_fast_ms = value.parse().unwrap_or(rules.shuttle_fast_ms),
                    "shuttlekeydelayms" => rules.shuttle_key_delay_ms = value.parse().unwrap_or(rules.shuttle_key_delay_ms),
                    "debug" => rules.debug = value == "1",
                    _ => {}
                },
                "keymap" => {
                    let km = keymap_builder.get_or_insert_with(KeymapData::default);
                    let klower = key.to_ascii_lowercase();
                    match klower.as_str() {
                        "model" => km.model = (!value.is_empty()).then(|| value.to_string()),
                        "orientation" => km.orientation = value.to_ascii_lowercase(),
                        "rows" => km.rows = value.parse().unwrap_or(km.rows),
                        "columns" => km.columns = value.parse().unwrap_or(km.columns),
                        "knobs" => km.knobs = value.parse().unwrap_or(km.knobs),
                        "layers" => {
                            let n: usize = value.parse().unwrap_or(1).max(1);
                            if km.layers.len() < n {
                                km.layers.resize_with(n, KeymapLayerData::default);
                            }
                        }
                        _ => {
                            if let Some(rest) = klower.strip_prefix("layer") {
                                if let Some((l_str, field)) = rest.split_once('.') {
                                    if let Ok(l) = l_str.parse::<usize>()
                                        && l >= 1
                                    {
                                        if km.layers.len() < l {
                                            km.layers.resize_with(l, KeymapLayerData::default);
                                        }
                                        let layer = &mut km.layers[l - 1];
                                        if field == "buttons" {
                                            layer.buttons = if value.is_empty() && (km.rows as usize) * (km.columns as usize) == 0 {
                                                vec![]
                                            } else {
                                                value.split('|').map(|s| s.trim().to_string()).collect()
                                            };
                                        } else if let Some(k_str) = field.strip_prefix("knob")
                                            && let Ok(k) = k_str.parse::<usize>()
                                            && k >= 1
                                        {
                                            if layer.knobs.len() < k {
                                                layer.knobs.resize_with(k, Default::default);
                                            }
                                            let mut parts = value.split('|').map(|s| s.trim().to_string());
                                            layer.knobs[k - 1] = [
                                                parts.next().unwrap_or_default(),
                                                parts.next().unwrap_or_default(),
                                                parts.next().unwrap_or_default(),
                                            ];
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                "http" => match key.to_ascii_lowercase().as_str() {
                    "port" => rules.http_port = value.parse().unwrap_or(rules.http_port),
                    "token" => rules.http_token = value.to_string(),
                    "mdnsname" => rules.mdns_name = value.to_string(),
                    _ => {}
                },
                "cursors" => rules.cursors.push((key.to_string(), value.to_string())),
                "apps" => rules.apps.push(AppRules { name: key.to_string(), exes: parse_exes(value), rules: vec![] }),
                "rules" => rules.rules.extend(parse_rule(value)),
                "default" => rules.default_rules.extend(parse_rule(value)),
                _ => {}
            }
        }
        for (name, list) in app_rules {
            match rules.apps.iter_mut().find(|a| a.name.eq_ignore_ascii_case(&name)) {
                Some(app) => app.rules = list,
                // Kept so that saving doesn't lose them; never used by AHK.
                None => rules.apps.push(AppRules { name, exes: vec![], rules: list }),
            }
        }
        if let Some(mut km) = keymap_builder {
            if km.layers.is_empty() {
                km.layers.push(KeymapLayerData::default());
            }
            rules.keymap = Some(km);
        }
        rules
    }

    pub fn block_count(&self) -> usize {
        self.apps.len() + 2
    }

    /// Block of index in evaluation order.
    pub fn block_at(&self, index: usize) -> Block {
        match index {
            0 => Block::Global,
            i if i <= self.apps.len() => Block::App(i - 1),
            _ => Block::Default,
        }
    }

    pub fn block_index(&self, block: Block) -> usize {
        match block {
            Block::Global => 0,
            Block::App(i) => i + 1,
            Block::Default => self.apps.len() + 1,
        }
    }

    pub fn block(&self, block: Block) -> &Vec<Rule> {
        match block {
            Block::Global => &self.rules,
            Block::App(i) => &self.apps[i].rules,
            Block::Default => &self.default_rules,
        }
    }

    pub fn block_mut(&mut self, block: Block) -> &mut Vec<Rule> {
        match block {
            Block::Global => &mut self.rules,
            Block::App(i) => &mut self.apps[i].rules,
            Block::Default => &mut self.default_rules,
        }
    }

    /// Name shown in GUI, telling evaluation order.
    pub fn block_label(&self, block: Block) -> String {
        match block {
            Block::Global => "グローバル（アプリより先）".into(),
            Block::App(i) => self.apps[i].name.clone(),
            Block::Default => "デフォルト（アプリで上書き可）".into(),
        }
    }

    /// Rules of all blocks, in evaluation order of an app.
    pub fn all_rules(&self) -> impl Iterator<Item = &Rule> {
        self.rules.iter().chain(self.apps.iter().flat_map(|a| &a.rules)).chain(&self.default_rules)
    }

    /// Problem with app definition, which ResolveKnob.ahk would misread.
    pub fn app_error(&self, index: usize) -> Option<String> {
        let app = &self.apps[index];
        let name = app.name.trim();
        if name.is_empty() {
            return Some("アプリ名が空です".into());
        }
        if name.contains(['[', ']', '=', ';', '|']) {
            return Some("アプリ名に [ ] = ; | は使えません".into());
        }
        if self.apps[..index].iter().any(|a| a.name.trim().eq_ignore_ascii_case(name)) {
            return Some(format!("アプリ名 {name} が重複しています"));
        }
        if app.exes.is_empty() {
            return Some("実行ファイル名がありません（例: Resolve.exe）".into());
        }
        for exe in &app.exes {
            if exe.contains(['[', ']', '=', ';', '|', '\\', '/']) {
                return Some(format!("{exe}: 実行ファイル名だけを書きます（例: Resolve.exe）"));
            }
            if let Some(other) = self.apps.iter().enumerate()
                .find(|(i, a)| *i != index && a.exes.iter().any(|e| e.eq_ignore_ascii_case(exe)))
            {
                return Some(format!("{exe} は {} にもあります。実行ファイルは 1 つのアプリにだけ書きます", other.1.name));
            }
        }
        None
    }

    /// Random token for `[Http]`.
    pub fn new_http_token() -> Result<String> {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("乱数を作れません: {e}"))?;
        Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("{} を読めません", path.display()))?;
        Ok(Self::parse(&decode(&bytes)))
    }

    pub fn to_text(&self) -> String {
        let mut out = String::new();
        out.push_str("; ResolveKnob.ahk の設定。knob-studio からも編集できる。\n");
        out.push_str("[Settings]\n");
        out.push_str(&format!(
            "HoldMs={}\nReleaseMs={}\nAccelGapMs={}\nAccelRampSteps={}\nBlockMouse={}\nDebug={}\n",
            self.hold_ms, self.release_ms, self.accel_gap_ms, self.accel_ramp_steps, self.block_mouse as u8, self.debug as u8,
        ));
        out.push_str("; ShuttleXpress のリングを傾けている間の shuttle:ringR / ringL の間隔（1 段目 / 7 段目）\n");
        out.push_str(&format!("ShuttleSlowMs={}\nShuttleFastMs={}\n", self.shuttle_slow_ms, self.shuttle_fast_ms));
        out.push_str("; リングの位置（shuttle:ringR1 など）のルールで送るキーの間隔\n");
        out.push_str(&format!("ShuttleKeyDelayMs={}\n\n", self.shuttle_key_delay_ms));
        if let Some(km) = &self.keymap {
            out.push_str("; Mini Keyboard（ch57x）のキー割り当て。AHK は読み飛ばす。\n");
            out.push_str("[Keymap]\n");
            out.push_str(&format!("Model={}\n", km.model.as_deref().unwrap_or("")));
            out.push_str(&format!("Orientation={}\n", km.orientation));
            out.push_str(&format!("Rows={}\nColumns={}\nKnobs={}\n", km.rows, km.columns, km.knobs));
            out.push_str(&format!("Layers={}\n", km.layers.len()));
            for (l, layer) in km.layers.iter().enumerate() {
                let ln = l + 1;
                out.push_str(&format!("Layer{ln}.Buttons={}\n", layer.buttons.join(" | ")));
                for (k, knob) in layer.knobs.iter().enumerate() {
                    out.push_str(&format!("Layer{ln}.Knob{}={}\n", k + 1, knob.join(" | ")));
                }
            }
            out.push('\n');
        }
        out.push_str("; ahk-http（トリガー http:<名前> のルールを LAN から実行）。Token が空なら起動しない。\n");
        out.push_str("; MdnsName: Android 用に <名前>.local を Bonjour（dns-sd）で知らせる。空なら知らせない。\n");
        out.push_str(&format!(
            "[Http]\nPort={}\nToken={}\nMdnsName={}\n\n",
            self.http_port, self.http_token.trim(), self.mdns_name.trim(),
        ));
        out.push_str("[Cursors]\n");
        for (signature, context) in &self.cursors {
            out.push_str(&format!("{signature}={context}\n"));
        }
        if !self.apps.is_empty() {
            out.push_str("\n; アプリ名=実行ファイル名,...（アクティブウィンドウがそれなら [Rules.アプリ名] を使う）\n[Apps]\n");
            for app in &self.apps {
                out.push_str(&format!("{}={}\n", app.name.trim(), app.exes.join(",")));
            }
        }
        out.push_str("\n; [Rules]（グローバル）→ [Rules.アプリ名] → [Default] の順に評価する。どれにも合わなければ元のキーを通す。\n");
        write_rules(&mut out, "Rules", &self.rules);
        for app in &self.apps {
            out.push('\n');
            write_rules(&mut out, &format!("Rules.{}", app.name.trim()), &app.rules);
        }
        if !self.default_rules.is_empty() {
            out.push('\n');
            write_rules(&mut out, "Default", &self.default_rules);
        }
        out
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let mut bytes = vec![0xff, 0xfe];
        for unit in self.to_text().replace('\n', "\r\n").encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(path, bytes).with_context(|| format!("{} に書けません", path.display()))
    }

    /// Distinct context names used by cursors and rules.
    pub fn contexts(&self) -> Vec<String> {
        let mut contexts: Vec<String> = self.cursors.iter().map(|(_, c)| c.clone())
            .chain(self.all_rules().map(|r| r.context.clone()))
            .filter(|c| c != "*" && !c.is_empty())
            .collect();
        contexts.sort();
        contexts.dedup();
        contexts
    }
}

pub fn modified_time(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// AHK key name of what macro emits, if it is a single key press which
/// can be used as hotkey.
pub fn trigger_of(m: &Macro) -> Option<String> {
    match m {
        Macro::Media(code) => Some(match code {
            MediaCode::Next => "Media_Next",
            MediaCode::Previous => "Media_Prev",
            MediaCode::Stop => "Media_Stop",
            MediaCode::Play => "Media_Play_Pause",
            MediaCode::Mute => "Volume_Mute",
            MediaCode::VolumeUp => "Volume_Up",
            MediaCode::VolumeDown => "Volume_Down",
            MediaCode::Favorites => "Browser_Favorites",
            MediaCode::Calculator => "Launch_App2",
            MediaCode::WebPageHome => "Browser_Home",
            MediaCode::WebPageBack => "Browser_Back",
            MediaCode::WebPageForward => "Browser_Forward",
            _ => return None,
        }.to_string()),
        Macro::Keyboard(KeyboardEvent(_, accords)) => {
            // Modifiers are ignored: hotkeys are registered with `*`.
            let [accord] = accords.as_slice() else { return None };
            let Some(Code::WellKnown(code)) = accord.code else { return None };
            let name = code.to_string();
            let value = code as u8;
            Some(match code {
                _ if (WellKnownCode::A as u8..=WellKnownCode::Z as u8).contains(&value) => name,
                _ if (WellKnownCode::N1 as u8..=WellKnownCode::N0 as u8).contains(&value) => name,
                _ if (WellKnownCode::F1 as u8..=WellKnownCode::F12 as u8).contains(&value)
                    || (WellKnownCode::F13 as u8..=WellKnownCode::F24 as u8).contains(&value) => name.to_uppercase(),
                WellKnownCode::Enter => "Enter".into(),
                WellKnownCode::Escape => "Escape".into(),
                WellKnownCode::Backspace => "Backspace".into(),
                WellKnownCode::Tab => "Tab".into(),
                WellKnownCode::Space => "Space".into(),
                WellKnownCode::Insert => "Insert".into(),
                WellKnownCode::Delete => "Delete".into(),
                WellKnownCode::Home => "Home".into(),
                WellKnownCode::End => "End".into(),
                WellKnownCode::PageUp => "PgUp".into(),
                WellKnownCode::PageDown => "PgDn".into(),
                WellKnownCode::Up => "Up".into(),
                WellKnownCode::Down => "Down".into(),
                WellKnownCode::Left => "Left".into(),
                WellKnownCode::Right => "Right".into(),
                WellKnownCode::PrintScreen => "PrintScreen".into(),
                WellKnownCode::ScrollLock => "ScrollLock".into(),
                WellKnownCode::Pause => "Pause".into(),
                _ => return None,
            })
        }
        Macro::Mouse(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
; comment
[Settings]
HoldMs=400
ReleaseMs=90
AccelRampSteps=20
ShuttleSlowMs=300
ShuttleKeyDelayMs=25
Debug=1

[Http]
Port=9000
Token=abc123
MdnsName=hoso-ahk

[Cursors]
14,8_28x15-E5642BBB_28x15-394E865A=scrub

[Rules]
1=Media_Next|scrub|scrub 5
2=Media_Prev | * | send {Up}
3=http:mute|*|send {Volume_Mute}
";

    #[test]
    fn parse_and_write_back() {
        let rules = AhkRules::parse(SAMPLE);
        assert_eq!(rules.hold_ms, 400);
        assert_eq!(rules.release_ms, 90);
        assert!(rules.debug);
        assert!(rules.block_mouse, "missing BlockMouse means on, as in ResolveKnob.ahk");
        assert!(!AhkRules::parse("[Settings]\nBlockMouse=0\n").block_mouse);
        assert_eq!((rules.accel_gap_ms, rules.accel_ramp_steps), (800, 20));
        assert_eq!((rules.shuttle_slow_ms, rules.shuttle_fast_ms, rules.shuttle_key_delay_ms), (300, 30, 25));
        assert_eq!(rules.cursors, [("14,8_28x15-E5642BBB_28x15-394E865A".to_string(), "scrub".to_string())]);
        assert_eq!(rules.rules[1], Rule { trigger: "Media_Prev".into(), context: "*".into(), action: "send {Up}".into() });
        assert_eq!((rules.http_port, rules.http_token.as_str()), (9000, "abc123"));
        assert_eq!(rules.mdns_name, "hoso-ahk");
        assert_eq!(normalize_mdns_name(" Hoso-AHK.local "), "hoso-ahk");
        assert_eq!(normalize_mdns_name("my pc_1"), "mypc1");
        assert_eq!(rules.rules[2].http_name(), Some("mute"));
        assert_eq!(rules.rules[0].http_name(), None);
        assert_eq!(rules.keymap, None);
        assert_eq!(AhkRules::parse(&rules.to_text()), rules);
    }

    #[test]
    fn keymap_section_round_trip() {
        let mut rules = AhkRules::parse(SAMPLE);
        rules.keymap = Some(KeymapData {
            model: Some("ch57x-2".into()),
            orientation: "normal".into(),
            rows: 1,
            columns: 3,
            knobs: 1,
            layers: vec![
                KeymapLayerData {
                    buttons: vec!["f13".into(), "".into(), "a,b".into()],
                    knobs: vec![["previous".into(), "click(left)".into(), "next".into()]],
                },
                KeymapLayerData {
                    buttons: vec!["ctrl-c".into(), "ctrl-v".into(), "f15".into()],
                    knobs: vec![["voldown".into(), "mute".into(), "volup".into()]],
                },
            ],
        });
        let text = rules.to_text();
        assert!(text.contains("[Keymap]\n"));
        assert_eq!(AhkRules::parse(&text), rules);

        let mut no_model = rules.clone();
        no_model.keymap.as_mut().unwrap().model = None;
        no_model.keymap.as_mut().unwrap().layers[0].knobs.push(["a".into(), "".into(), "b".into()]);
        no_model.keymap.as_mut().unwrap().knobs = 2;
        assert_eq!(AhkRules::parse(&no_model.to_text()), no_model);
    }

    #[test]
    fn app_blocks() {
        let text = "\
[Rules.Code]
1=F13|*|send ^s
[Apps]
resolve=Resolve.exe, Fusion.exe
code=Code.exe
[Rules]
1=F14|*|hold Alt
[rules.resolve]
1=F13|*|send ^z
2=F15|scrub|scrub 5
[Default]
1=F13|*|send {Esc}
[Rules.orphan]
1=F16|*|send a
";
        let rules = AhkRules::parse(text);
        assert_eq!(rules.rules.len(), 1);
        let names: Vec<&str> = rules.apps.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["resolve", "code", "orphan"]);
        assert_eq!(rules.apps[0].exes, ["Resolve.exe", "Fusion.exe"]);
        assert_eq!(rules.apps[0].rules.len(), 2);
        assert_eq!(rules.apps[1].rules[0].action, "send ^s");
        assert!(rules.apps[2].exes.is_empty());
        assert_eq!(rules.default_rules[0].action, "send {Esc}");
        assert_eq!(rules.all_rules().count(), 6);
        assert_eq!(AhkRules::parse(&rules.to_text()), rules);

        assert_eq!(rules.block_count(), 5);
        assert_eq!(rules.block_at(0), Block::Global);
        assert_eq!(rules.block_at(2), Block::App(1));
        assert_eq!(rules.block_at(4), Block::Default);
        assert_eq!(rules.block_index(Block::Default), 4);

        assert_eq!(rules.app_error(0), None);
        assert!(rules.app_error(2).is_some(), "no exe");
        let mut dup = rules.clone();
        dup.apps[1].exes.push("resolve.EXE".into());
        assert!(dup.app_error(1).unwrap().contains("resolve"));
        dup.apps[1].name = "Resolve".into();
        assert!(dup.app_error(1).unwrap().contains("重複"));

        // Without apps or default, the file looks as before.
        let plain = AhkRules::parse("[Rules]\n1=F13|*|send a\n").to_text();
        assert!(!plain.contains("[Apps]\n") && !plain.contains("[Default]\n"));
    }

    #[test]
    fn utf16_file_round_trip() {
        let dir = std::env::temp_dir().join(format!("knob-studio-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("knob_rules.ini");
        let mut rules = AhkRules::parse(SAMPLE);
        rules.cursors.push(("1,1_x".into(), "日本語".into()));
        rules.save(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], &[0xff, 0xfe]);
        assert_eq!(AhkRules::load(&path).unwrap(), rules);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn rule_errors() {
        let rule = |action: &str| Rule { trigger: "F13".into(), context: "*".into(), action: action.into() };
        assert_eq!(rule("scrub -5").error(), None);
        assert_eq!(rule("scrub 5 x4").error(), None);
        assert_eq!(rule("scrub -5 x1.5").error(), None);
        assert!(rule("scrub 5 4").error().is_some());
        assert!(rule("scrub 5 x0.5").error().is_some());
        assert!(rule("scrub 5 x4 y").error().is_some());
        assert_eq!(rule("send ^{Down}").error(), None);
        assert_eq!(rule("send {Right} x4").error(), None);
        assert!(rule("send {Right} x0.5").error().is_some());
        assert_eq!(send_accel("{Right} x2.5"), Some(2.5));
        assert_eq!(send_accel("{Right}"), None);
        assert_eq!(send_accel("x4"), None);
        assert_eq!(rule("hold Ctrl").error(), None);
        assert!(rule("hold").error().is_some());
        assert!(rule("hold {Ctrl}").error().is_some());
        assert_eq!(rule(r#"run "C:\Program Files\x.exe" -l lua a.lua"#).error(), None);
        assert!(rule("run").error().is_some());
        assert!(rule("scrub x").error().is_some());
        assert!(rule("send").error().is_some());
        assert!(rule("jump 3").error().is_some());

        // Modifier written as word is typed as text by AHK.
        assert!(rule("send Alt+Z").error().unwrap().contains("send !z"));
        assert!(rule("send ctrl + shift + tab").error().unwrap().contains("send ^+{tab}"));
        assert!(rule("send Win+F5").error().unwrap().contains("send #{F5}"));
        assert!(rule("send abc Ctrl+S").error().is_some());
        assert_eq!(rule("send !z").error(), None);
        assert_eq!(rule("send +a").error(), None);
        assert_eq!(rule("send {Ctrl down}{Alt+}").error(), None);
        assert_eq!(rule("send 1+2").error(), None);
        assert_eq!(rule("send Salt+pepper").error(), None);

        let combo = |trigger: &str| Rule { trigger: trigger.into(), context: "*".into(), action: "send {Right}".into() };
        assert_eq!(combo("F15+F18").error(), None);
        assert_eq!(combo("F15 + F18").key(), "F18");
        assert!(combo("F15+").error().is_some());
        assert!(combo("+F18").error().is_some());

        let http = |trigger: &str, action: &str| Rule { trigger: trigger.into(), context: "*".into(), action: action.into() };
        assert_eq!(http("http:mute", "send {Volume_Mute}").error(), None);
        assert_eq!(http("http:next-tab_2", "scrub 5").error(), None);
        assert!(http("http:", "send a").error().is_some());
        assert!(http("http:a.b", "send a").error().is_some());
        assert!(http("http:a b", "send a").error().is_some());
        assert_eq!(http("http:grab", "hold LButton").error(), None);
        assert_eq!(http("http:split+shuttle:jogR", "send a").error(), None);
        assert_eq!(http("F13+http:mute", "send a").error(), None);
        assert_eq!(http("F13+http:mute", "send a").http_name(), Some("mute"));
        assert_eq!(http("http:split+F13", "send a").http_name(), None);

        let shuttle = |trigger: &str, action: &str| Rule { trigger: trigger.into(), context: "*".into(), action: action.into() };
        assert_eq!(shuttle("shuttle:jogR", "scrub 5 x4").error(), None);
        assert_eq!(shuttle("shuttle:b1", "hold Ctrl").error(), None);
        assert_eq!(shuttle("shuttle:ringL7", "hold Shift").error(), None);
        assert_eq!(shuttle("shuttle:b1+shuttle:jogR", "send {Right}").error(), None);
        assert_eq!(shuttle("F13+shuttle:ringR", "send {Down}").error(), None);
        assert_eq!(shuttle("shuttle:ringR3+F18", "send a").error(), None);
        assert!(shuttle("shuttle:jogR", "hold Ctrl").error().unwrap().contains("hold"));
        assert!(shuttle("shuttle:ring0", "hold Ctrl").error().is_some());
        assert!(shuttle("shuttle:jogR+F18", "send a").error().unwrap().contains("前半"));
        for bad in ["shuttle:b6", "shuttle:b0", "shuttle:ringR8", "shuttle:ringR", "shuttle:jog", "shuttle:", "shuttle:B1"] {
            let error = shuttle(&format!("{bad}+F18"), "send a").error();
            if bad == "shuttle:ringR" {
                assert!(error.unwrap().contains("前半"), "{bad}");
            } else {
                assert!(error.unwrap().contains("shuttle: の後"), "{bad}");
            }
        }
        assert!(shuttle("foo:bar", "send a").error().is_some());
        assert!(SHUTTLE_TRIGGERS.iter().all(|t| shuttle(t, "send a").error().is_none()));

        assert_eq!(shuttle_label("shuttle:b3").as_deref(), Some("Shuttle ボタン3"));
        assert_eq!(shuttle_label("shuttle:jogL").as_deref(), Some("Shuttle ジョグ左"));
        assert_eq!(shuttle_label("shuttle:ringR4").as_deref(), Some("Shuttle リング右4"));
        assert_eq!(shuttle_label("shuttle:ringL").as_deref(), Some("Shuttle リング左（くり返し）"));
        assert_eq!(shuttle_label("shuttle:x"), None);
        assert_eq!(shuttle_label("F13"), None);
    }

    #[test]
    fn shuttle_bridge_names() {
        let bridge = include_str!("../runtime/ShuttleBridge.ahk").replace("\r\n", "\n");
        let split_at = bridge.find("; Contour ShuttleXpress").unwrap();
        let (header, body) = (&bridge[..split_at], &bridge[split_at..]);
        assert!(header.contains(&shuttle_bridge_header()), "runtime/ShuttleBridge.ahk globals out of sync with src/ahk.rs");
        // Every name the script fires is a valid trigger, and the trigger list matches.
        let names: Vec<&str> = header.split('"').skip(1).step_by(2).collect();
        assert_eq!(names.len(), 5 + 5 + 14);
        assert!(names.iter().all(|n| shuttle_label(n).is_some()), "{names:?}");
        assert!(SHUTTLE_TRIGGERS.iter().all(|t| names.contains(t)));
        // The Shuttle page draws parts by index.
        let parts = shuttle_parts();
        assert_eq!(parts.len(), names.len());
        assert!(parts.iter().all(|p| names.contains(&p.as_str())));
        assert_eq!((parts[4].as_str(), parts[5].as_str(), parts[9].as_str()), ("shuttle:b5", "shuttle:jogL", "shuttle:ring0"));
        assert_eq!((parts[10].as_str(), parts[23].as_str()), ("shuttle:ringR1", "shuttle:ringL7"));
        assert!(shuttle_has_held("shuttle:b1") && shuttle_has_held("shuttle:ringL3"));
        assert!(!shuttle_has_held("shuttle:jogR") && !shuttle_has_held("shuttle:ring0") && !shuttle_has_held("F13"));
        // The script body uses only names from the header.
        assert!(!body.contains("\"shuttle:"));
        for var in ["SHUTTLE_BUTTONS", "SHUTTLE_JOG_R", "SHUTTLE_JOG_L", "SHUTTLE_RING_R", "SHUTTLE_RING_L", "SHUTTLE_RING_0",
                    "SHUTTLE_RING_R_POSITIONS", "SHUTTLE_RING_L_POSITIONS"] {
            assert!(header.contains(&format!("global {var} :=")) && body.contains(var), "{var}");
        }
    }

    #[test]
    fn triggers() {
        let t = |s: &str| trigger_of(&s.parse().unwrap());
        assert_eq!(t("next").as_deref(), Some("Media_Next"));
        assert_eq!(t("previous").as_deref(), Some("Media_Prev"));
        assert_eq!(t("f13").as_deref(), Some("F13"));
        assert_eq!(t("ctrl-f13").as_deref(), Some("F13"));
        assert_eq!(t("a").as_deref(), Some("a"));
        assert_eq!(t("pagedown").as_deref(), Some("PgDn"));
        assert_eq!(t("a,b"), None);
        assert_eq!(t("click(left)"), None);
        assert_eq!(t("ctrl"), None);
    }
}
