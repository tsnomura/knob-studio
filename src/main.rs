#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ahk;
mod keymap;
// The page itself (html) is served by ahk-http.
#[allow(dead_code)]
mod panel;
mod runtime;
mod settings;

use std::collections::HashSet;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use anyhow::{Context as _, Result, anyhow};
use ch57x_keyboard_tool::capture::{CaptureSession, Control, Source};
use ch57x_keyboard_tool::config::{Config, KeyboardModel};
use ch57x_keyboard_tool::device;
use ch57x_keyboard_tool::keyboard::{
    Macro, MediaCode, MouseAction, MouseButton, MouseButtons, MouseEvent, MouseModifier,
};
use ch57x_keyboard_tool::options::DevelOptions;
use slint::{CloseRequestResponse, ModelRc, SharedString, Timer, TimerMode, VecModel};
use strum::IntoEnumIterator as _;

use crate::ahk::{
    ActionKind, AhkRules, AppRules, Block, HTTP_PREFIX, Rule, SHUTTLE_PREFIX, SHUTTLE_TRIGGERS, shuttle_has_held, shuttle_label,
    shuttle_parts, trigger_of,
};
use crate::keymap::{KNOB_ACTIONS, Keymap, SlotRef, macro_text, parse_slot};
use crate::settings::Settings;

slint::include_modules!();

const MODELS: [Option<KeyboardModel>; 4] = [
    None,
    Some(KeyboardModel::Ch57x_1),
    Some(KeyboardModel::Ch57x_2),
    Some(KeyboardModel::Ch57x_3),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activity {
    Idle,
    Capturing,
    Recording,
    Uploading,
}

/// Opened AHK rules file.
struct AhkDoc {
    path: PathBuf,
    rules: AhkRules,
    /// Modification time when file was loaded or saved.
    mtime: Option<SystemTime>,
    dirty: bool,
    /// Cursors deleted here, so they are not merged back from file.
    deleted_cursors: HashSet<String>,
    warned_external_change: bool,
    /// HTTP port in file (what ahk-http uses), `None` if HTTP is off there.
    saved_http_port: Option<u16>,
}

fn http_port_of(rules: &AhkRules) -> Option<u16> {
    (!rules.http_token.trim().is_empty()).then_some(rules.http_port)
}

impl AhkDoc {
    fn load(path: PathBuf) -> Result<Self> {
        let rules = AhkRules::load(&path)?;
        Ok(Self {
            saved_http_port: http_port_of(&rules),
            mtime: ahk::modified_time(&path),
            path,
            rules,
            dirty: false,
            deleted_cursors: HashSet::new(),
            warned_external_change: false,
        })
    }

    fn changed_on_disk(&self) -> bool {
        ahk::modified_time(&self.path) != self.mtime
    }

    /// Saves rules, keeping cursors AHK registered meanwhile.
    fn save(&mut self) -> Result<usize> {
        let mut merged = 0;
        if self.changed_on_disk() && let Ok(disk) = AhkRules::load(&self.path) {
            for (signature, context) in disk.cursors {
                let known = self.rules.cursors.iter().any(|(s, _)| *s == signature);
                if !known && !self.deleted_cursors.contains(&signature) {
                    self.rules.cursors.push((signature, context));
                    merged += 1;
                }
            }
        }
        self.rules.save(&self.path)?;
        self.saved_http_port = http_port_of(&self.rules);
        self.mtime = ahk::modified_time(&self.path);
        self.dirty = false;
        self.deleted_cursors.clear();
        self.warned_external_change = false;
        Ok(merged)
    }
}

struct App {
    keymap: Keymap,
    selected: Option<SlotRef>,
    activity: Activity,
    log: Vec<String>,
    ahk: Option<AhkDoc>,
    /// Shown rule block, index in evaluation order (see `AhkRules::block_at`).
    selected_block: usize,
    /// Index into rules of shown block.
    selected_rule: Option<usize>,
    /// Executables of open windows, offered when editing an app.
    running_exes: Vec<String>,
    selected_cursor: Option<usize>,
    /// Part on the Shuttle page, index into `shuttle_parts()`.
    selected_shuttle: Option<usize>,
    /// Key or second function on the Panel page, index into `panel::names()`.
    selected_panel: Option<usize>,
    settings: Settings,
    /// AutoHotkey script and ahk-http, updated by background thread.
    runtime: runtime::Status,
}

impl App {
    fn add_log(&mut self, line: String) {
        self.log.push(line);
        let excess = self.log.len().saturating_sub(200);
        self.log.drain(..excess);
    }

    /// Shown block, if a rules file is open.
    fn block(&self) -> Option<Block> {
        self.ahk.as_ref().map(|doc| doc.rules.block_at(self.selected_block))
    }

    /// Rules of shown block.
    fn rules(&self) -> &[Rule] {
        match (&self.ahk, self.block()) {
            (Some(doc), Some(block)) => doc.rules.block(block),
            _ => &[],
        }
    }

    /// Rules of shown block, marking the file changed.
    fn rules_mut(&mut self) -> Option<&mut Vec<Rule>> {
        let block = self.block()?;
        let doc = self.ahk.as_mut()?;
        doc.dirty = true;
        Some(doc.rules.block_mut(block))
    }

    /// Selected rule of shown block, marking the file changed.
    fn selected_rule_mut(&mut self) -> Option<&mut Rule> {
        let index = self.selected_rule?;
        self.rules_mut()?.get_mut(index)
    }

    /// Shows block, keeping index valid when apps were removed.
    fn select_block(&mut self, index: usize) {
        let count = self.ahk.as_ref().map_or(1, |d| d.rules.block_count());
        self.selected_block = index.min(count - 1);
        self.selected_rule = None;
        self.selected_cursor = None;
        if matches!(self.block(), Some(Block::App(_))) {
            self.running_exes = runtime::window_exes();
        }
    }

    /// Labels of slots (all layers) which emit key.
    fn key_sources(&self, key: &str) -> String {
        if let Some(label) = shuttle_label(key) {
            return label;
        }
        if let Some(name) = key.strip_prefix(HTTP_PREFIX) {
            return panel::label(name).unwrap_or_else(|| "HTTP".into());
        }
        let many_layers = self.keymap.layers.len() > 1;
        self.keymap.layers.iter().enumerate()
            .flat_map(|(l, layer)| layer.slots().filter_map(move |(slot, text)| {
                (slot_trigger(text).as_deref() == Some(key)).then(|| {
                    if many_layers { format!("L{} {}", l + 1, slot.label()) } else { slot.label() }
                })
            }))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// Like `key_sources`, for each key of combination: "ボタン 3 + ノブ1 右回し".
    fn rule_sources(&self, rule: &Rule) -> String {
        let sources: Vec<String> = rule.trigger_keys().into_iter().map(|key| self.key_sources(key)).collect();
        if sources.iter().any(String::is_empty) {
            return String::new();
        }
        sources.join(" + ")
    }

    /// Rules of all blocks fired by key, combinations included.
    fn rule_count(&self, key: &str) -> usize {
        self.ahk.as_ref().map_or(0, |doc| doc.rules.all_rules().filter(|r| r.key() == key).count())
    }

    /// Rules of all blocks with key anywhere in trigger: (block index, rule index).
    fn rules_using(&self, key: &str) -> Vec<(usize, usize)> {
        let Some(doc) = &self.ahk else { return vec![] };
        (0..doc.rules.block_count())
            .flat_map(|b| doc.rules.block(doc.rules.block_at(b)).iter().enumerate()
                .filter(|(_, r)| r.trigger_keys().contains(&key))
                .map(move |(i, _)| (b, i)))
            .collect()
    }

}

/// `http://<host>:<port>` of ahk-http. The host is the mDNS name, which phones
/// resolve even when the IP address changes. Android needs the Bonjour alias;
/// Windows answers <pc>.local only to PCs and iOS.
fn http_base(rules: &AhkRules) -> String {
    let host = match rules.mdns_name.trim() {
        "" => std::env::var("COMPUTERNAME").map_or_else(|_| "<pc>.local".into(), |n| format!("{}.local", n.to_lowercase())),
        alias => format!("{alias}.local"),
    };
    format!("http://{host}:{}", rules.http_port)
}

fn slot_trigger(text: &str) -> Option<String> {
    parse_slot(text).ok().flatten().as_ref().and_then(trigger_of)
}

fn slot_data(app: &App, slot: SlotRef, text: &str) -> SlotData {
    // Knob caps are small, knob number matters only if there are several.
    let label = match slot {
        SlotRef::Knob(k, a) if app.keymap.knobs > 1 => format!("{} {}", k + 1, KNOB_ACTIONS[a]),
        SlotRef::Knob(_, a) => KNOB_ACTIONS[a].to_string(),
        SlotRef::Button(_) => slot.label(),
    };
    SlotData {
        label: label.into(),
        text: text.into(),
        valid: parse_slot(text).is_ok(),
        ahk: slot_trigger(text).is_some_and(|t| app.rule_count(&t) > 0),
    }
}

fn string_model(items: impl IntoIterator<Item = String>) -> ModelRc<SharedString> {
    ModelRc::new(VecModel::from(items.into_iter().map(SharedString::from).collect::<Vec<_>>()))
}

/// Pushes whole state to UI. Editable fields are set only if `update_fields`,
/// to keep cursor while user types.
fn refresh(ui: &AppWindow, app: &App, update_fields: bool) {
    let keymap = &app.keymap;
    let (rows, cols) = keymap.display_dims();
    let layer = &keymap.layers[keymap.layer];

    let display_path = app.ahk.as_ref().map(|d| d.path.as_path()).or(keymap.path.as_deref());
    ui.set_file_name(display_path.and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or_default().into());
    ui.set_dirty(keymap.dirty);
    let model_index = MODELS.iter().position(|m| *m == keymap.model).unwrap_or(0);
    ui.set_model_index(model_index as i32);
    ui.set_model_name(format!("機種: {}", keymap.model.map_or("自動検出".to_string(), |m| m.to_string())).into());
    ui.set_cfg_rows(keymap.rows as i32);
    ui.set_cfg_columns(keymap.columns as i32);
    ui.set_cfg_knobs(keymap.knobs as i32);
    ui.set_cfg_layers(keymap.layers.len() as i32);

    ui.set_grid_rows(rows as i32);
    ui.set_grid_columns(cols as i32);
    let buttons: Vec<SlotData> = layer.buttons.iter().enumerate()
        .map(|(i, text)| slot_data(app, SlotRef::Button(i), text))
        .collect();
    ui.set_buttons(ModelRc::new(VecModel::from(buttons)));
    let knobs: Vec<KnobData> = layer.knobs.iter().enumerate().map(|(k, texts)| KnobData {
        ccw: slot_data(app, SlotRef::Knob(k, 0), &texts[0]),
        press: slot_data(app, SlotRef::Knob(k, 1), &texts[1]),
        cw: slot_data(app, SlotRef::Knob(k, 2), &texts[2]),
    }).collect();
    ui.set_knobs(ModelRc::new(VecModel::from(knobs)));
    ui.set_layer_count(keymap.layers.len() as i32);
    ui.set_current_layer(keymap.layer as i32);

    let (kind, index, action) = match app.selected {
        None => (0, 0, 0),
        Some(SlotRef::Button(i)) => (1, i, 0),
        Some(SlotRef::Knob(k, a)) => (2, k, a),
    };
    ui.set_selected_kind(kind);
    ui.set_selected_index(index as i32);
    ui.set_selected_action(action as i32);
    ui.set_selected_label(app.selected.map(SlotRef::label).unwrap_or_default().into());
    let text = app.selected.map(|s| keymap.slot_text(s).to_string()).unwrap_or_default();
    if update_fields {
        ui.set_editor_text(text.clone().into());
    }
    ui.set_editor_error(parse_slot(&text).err().unwrap_or_default().into());
    let trigger = slot_trigger(&text).unwrap_or_default();
    ui.set_selected_rule_count(app.rule_count(&trigger) as i32);
    ui.set_selected_trigger(trigger.into());

    ui.set_busy(app.activity != Activity::Idle);
    ui.set_capturing(app.activity == Activity::Capturing);
    ui.set_recording(app.activity == Activity::Recording);
    ui.set_log(app.log.join("\n").into());

    // AHK rules
    let doc = app.ahk.as_ref();
    ui.set_ahk_path(doc.map(|d| d.path.display().to_string()).unwrap_or_default().into());
    ui.set_ahk_dirty(doc.is_some_and(|d| d.dirty));
    if update_fields && let Some(doc) = doc {
        ui.set_hold_ms(doc.rules.hold_ms as i32);
        ui.set_release_ms(doc.rules.release_ms as i32);
        ui.set_ahk_debug(doc.rules.debug);
        ui.set_block_mouse(doc.rules.block_mouse);
        ui.set_http_port(doc.rules.http_port as i32);
        ui.set_http_token(doc.rules.http_token.clone().into());
        ui.set_mdns_name(doc.rules.mdns_name.clone().into());
        ui.set_shuttle_slow_ms(doc.rules.shuttle_slow_ms as i32);
        ui.set_shuttle_fast_ms(doc.rules.shuttle_fast_ms as i32);
        ui.set_shuttle_key_delay_ms(doc.rules.shuttle_key_delay_ms as i32);
    }
    let blocks: Vec<BlockRow> = doc.map(|d| (0..d.rules.block_count()).map(|i| {
        let block = d.rules.block_at(i);
        let rules = d.rules.block(block);
        let app_error = match block {
            Block::App(a) => d.rules.app_error(a).is_some(),
            _ => false,
        };
        BlockRow {
            label: d.rules.block_label(block).into(),
            count: rules.len() as i32,
            error: app_error || rules.iter().any(|r| r.error().is_some()),
            app: matches!(block, Block::App(_)),
        }
    }).collect()).unwrap_or_default();
    ui.set_block_options(string_model(blocks.iter().map(|b| b.label.to_string())));
    ui.set_blocks(ModelRc::new(VecModel::from(blocks)));
    ui.set_selected_block(app.selected_block as i32);
    let app_index = match app.block() {
        Some(Block::App(a)) => Some(a),
        _ => None,
    };
    if let (Some(doc), Some(a)) = (doc, app_index) {
        if update_fields {
            ui.set_app_name(doc.rules.apps[a].name.clone().into());
            ui.set_app_exes(doc.rules.apps[a].exes.join(", ").into());
        }
        ui.set_app_error(doc.rules.app_error(a).unwrap_or_default().into());
        let known: Vec<&String> = doc.rules.apps.iter().flat_map(|a| &a.exes).collect();
        let offered = app.running_exes.iter()
            .filter(|e| !known.iter().any(|k| k.eq_ignore_ascii_case(e)))
            .cloned();
        ui.set_running_exes(string_model(std::iter::once("開いているアプリ…".to_string()).chain(offered)));
    } else {
        ui.set_app_error("".into());
    }

    let rows: Vec<RuleRow> = app.rules().iter().map(|rule| RuleRow {
        trigger: rule.trigger.clone().into(),
        source: app.rule_sources(rule).into(),
        context: rule.context.clone().into(),
        action: rule.action.clone().into(),
        error: rule.error().unwrap_or_default().into(),
    }).collect();
    ui.set_rules(ModelRc::new(VecModel::from(rows)));
    ui.set_selected_rule(app.selected_rule.map_or(-1, |i| i as i32));
    let rule = app.selected_rule.and_then(|i| app.rules().get(i));
    if update_fields && let Some(rule) = rule {
        // Combo box index follows ActionKind::ALL; unknown action is shown as send argument.
        let (kind, arg) = match rule.parsed_action() {
            Some((kind, arg)) => (ActionKind::ALL.iter().position(|k| *k == kind).unwrap() as i32, arg.to_string()),
            None => (1, rule.action.clone()),
        };
        ui.set_rule_block(app.selected_block as i32);
        ui.set_rule_trigger(rule.trigger.clone().into());
        ui.set_rule_context(rule.context.clone().into());
        ui.set_rule_kind(kind);
        ui.set_rule_arg(arg.into());
    }
    ui.set_rule_error(rule.and_then(Rule::error).unwrap_or_default().into());
    let http_url = match (rule.and_then(Rule::http_name), doc) {
        (Some(name), Some(doc)) => {
            format!("POST {}/action/{name}（押す・離すは …/{name}/down と …/{name}/up）", http_base(&doc.rules))
        }
        _ => String::new(),
    };
    ui.set_rule_http_url(http_url.into());
    let panel_url = match doc {
        Some(doc) if !doc.rules.http_token.trim().is_empty() => {
            format!("{}/panel?token={}", http_base(&doc.rules), doc.rules.http_token.trim())
        }
        _ => String::new(),
    };
    ui.set_panel_url(panel_url.into());

    let mut triggers: Vec<String> = app.keymap.layers.iter()
        .flat_map(|layer| layer.slots().filter_map(|(_, text)| slot_trigger(text)).collect::<Vec<_>>())
        .chain(doc.into_iter().flat_map(|d| d.rules.all_rules().map(|r| r.trigger.clone())))
        .chain(SHUTTLE_TRIGGERS.map(String::from))
        .chain(panel::names().map(|name| format!("{HTTP_PREFIX}{name}")))
        .filter(|t| !t.is_empty())
        .collect();
    triggers.sort();
    triggers.dedup();
    ui.set_trigger_options(string_model(triggers));
    let contexts = std::iter::once("*".to_string())
        .chain(doc.map(|d| d.rules.contexts()).unwrap_or_default());
    ui.set_context_options(string_model(contexts));

    let cursors: Vec<CursorRow> = doc.map(|d| d.rules.cursors.iter().map(|(signature, context)| CursorRow {
        signature: signature.clone().into(),
        context: context.clone().into(),
    }).collect()).unwrap_or_default();
    ui.set_cursors(ModelRc::new(VecModel::from(cursors)));
    ui.set_selected_cursor(app.selected_cursor.map_or(-1, |i| i as i32));
    if update_fields && let Some((_, context)) = app.selected_cursor.and_then(|i| doc?.rules.cursors.get(i)) {
        ui.set_cursor_context(context.clone().into());
    }

    // Shuttle page
    let parts = shuttle_parts();
    let label = |trigger: &str| shuttle_label(trigger).unwrap_or_default().trim_start_matches("Shuttle ").to_string();
    let part_rows: Vec<ShuttlePart> = parts.iter().map(|trigger| ShuttlePart {
        name: trigger.trim_start_matches(SHUTTLE_PREFIX).into(),
        label: label(trigger).into(),
        count: app.rules_using(trigger).len() as i32,
    }).collect();
    ui.set_shuttle_parts(ModelRc::new(VecModel::from(part_rows)));
    ui.set_shuttle_selected(app.selected_shuttle.map_or(-1, |i| i as i32));
    let selected = app.selected_shuttle.and_then(|i| parts.get(i));
    ui.set_shuttle_trigger(selected.cloned().unwrap_or_default().into());
    ui.set_shuttle_label(selected.map(|t| label(t)).unwrap_or_default().into());
    ui.set_shuttle_held(selected.is_some_and(|t| shuttle_has_held(t)));
    ui.set_shuttle_rules(part_rules(app, selected.map(String::as_str)));

    // Panel page
    let names: Vec<&str> = panel::names().collect();
    let index_of = |name: &str| names.iter().position(|n| *n == name).map_or(-1, |i| i as i32);
    let count_of = |name: &str| app.rules_using(&format!("{HTTP_PREFIX}{name}")).len() as i32;
    let (blocks, placed) = panel::layout(PANEL_UNIT, PANEL_GAP);
    let (mut width, mut height) = (0f32, 0f32);
    let blocks: Vec<PanelBlock> = blocks.into_iter().map(|[x, y, w, h]| {
        width = width.max(x + w);
        height = height.max(y + h);
        PanelBlock { x, y, width: w, height: h }
    }).collect();
    ui.set_panel_width(width);
    ui.set_panel_height(height);
    ui.set_panel_blocks(ModelRc::new(VecModel::from(blocks)));
    let caps: Vec<PanelKeyCap> = placed.iter().map(|p| PanelKeyCap {
        x: p.x,
        y: p.y,
        width: p.width,
        height: p.height,
        label: p.key.label.into(),
        second_label: p.key.second.map(|(_, label)| label).unwrap_or_default().into(),
        tone: p.key.tone as i32,
        index: index_of(p.key.name),
        second_index: p.key.second.map_or(-1, |(name, _)| index_of(name)),
        count: count_of(p.key.name),
        second_count: p.key.second.map_or(0, |(name, _)| count_of(name)),
    }).collect();
    ui.set_panel_keys(ModelRc::new(VecModel::from(caps)));
    ui.set_panel_selected(app.selected_panel.map_or(-1, |i| i as i32));
    let name = app.selected_panel.and_then(|i| names.get(i).copied());
    let trigger = name.map(|n| format!("{HTTP_PREFIX}{n}"));
    ui.set_panel_trigger(trigger.clone().unwrap_or_default().into());
    ui.set_panel_label(name.and_then(panel::label).unwrap_or_default().trim_start_matches("Panel ").into());
    ui.set_panel_note(name.map(|n| panel_note(n)).unwrap_or_default().into());
    ui.set_panel_rules(part_rules(app, trigger.as_deref()));
}

/// Size of the keys on the Panel page: half key and gap.
const PANEL_UNIT: f32 = 25.0;
const PANEL_GAP: f32 = 6.0;

fn panel_note(name: &str) -> String {
    let trigger = format!("{HTTP_PREFIX}{name}");
    let mut note = format!("押している間送るので、組み合わせの前半（{trigger}+shuttle:jogR など）や hold に使えます。");
    for key in panel::keys() {
        match key.second {
            Some((second, label)) if key.name == name => {
                note += &format!("\nすぐもう一度押すと、代わりに {HTTP_PREFIX}{second}（{label}）を送ります。");
            }
            Some((second, _)) if second == name => {
                note += &format!("\n{} をすぐもう一度押したときに送ります。", key.label.replace('\n', " "));
            }
            _ => {}
        }
    }
    note
}

/// Rules of all blocks using `trigger`, for the Shuttle and Panel pages.
fn part_rules(app: &App, trigger: Option<&str>) -> ModelRc<PartRuleRow> {
    let rows: Vec<PartRuleRow> = match (trigger, &app.ahk) {
        (Some(trigger), Some(doc)) => app.rules_using(trigger).into_iter().map(|(b, i)| {
            let block = doc.rules.block_at(b);
            let rule = &doc.rules.block(block)[i];
            PartRuleRow {
                block: b as i32,
                rule: i as i32,
                block_label: match block {
                    Block::Global => "グローバル".to_string(),
                    Block::App(a) => doc.rules.apps[a].name.clone(),
                    Block::Default => "デフォルト".to_string(),
                }.into(),
                trigger: rule.trigger.clone().into(),
                action: rule.action.clone().into(),
                error: rule.error().is_some(),
            }
        }).collect(),
        _ => vec![],
    };
    ModelRc::new(VecModel::from(rows))
}

/// Adds a rule to the shown block and selects it.
fn add_rule(app: &mut App, trigger: String) {
    let Some(rules) = app.rules_mut() else { return };
    rules.push(Rule { trigger, context: "*".into(), action: "send {Down}".into() });
    app.selected_rule = Some(rules.len() - 1);
    app.selected_cursor = None;
}

/// Adds a rule for a part of the Shuttle or Panel page to the block shown on
/// the AHK rules page; a combination starts with jog right as an example, to
/// be edited there.
fn add_part_rule(ui: &AppWindow, app: &mut App, part: String, combo: bool) {
    let trigger = if combo { format!("{part}+{SHUTTLE_PREFIX}jogR") } else { part };
    add_rule(app, trigger);
    if let (Some(doc), Some(block)) = (&app.ahk, app.block()) {
        ui.set_status(format!("「{}」にルールを追加しました。", doc.rules.block_label(block)).into());
    }
}

type Shared = Arc<Mutex<App>>;

/// Runs `f` on UI thread with state, then refreshes UI.
fn post(ui: &slint::Weak<AppWindow>, state: &Shared, update_fields: bool, f: impl FnOnce(&AppWindow, &mut App) + Send + 'static) {
    let state = state.clone();
    let _ = ui.upgrade_in_event_loop(move |ui| {
        let mut app = state.lock().unwrap();
        f(&ui, &mut app);
        refresh(&ui, &app, update_fields);
    });
}

fn load_mapping(path: &Path) -> Result<Config> {
    let file = std::fs::File::open(path).context("ファイルを開けません")?;
    ch57x_keyboard_tool::load_config(BufReader::new(file))
}

fn ini_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("Knob Studio 設定", &["ini"])
}

fn validate_ahk(rules: &AhkRules) -> Vec<String> {
    (0..rules.apps.len())
        .filter_map(|a| rules.app_error(a).map(|e| format!("アプリ {}: {e}", rules.apps[a].name)))
        .chain((0..rules.block_count()).flat_map(|b| {
            let block = rules.block_at(b);
            let label = match block {
                Block::Global => "グローバル".to_string(),
                Block::App(a) => rules.apps[a].name.clone(),
                Block::Default => "デフォルト".to_string(),
            };
            rules.block(block).iter().enumerate()
                .filter_map(move |(i, r)| r.error().map(|e| format!("{label} のルール {}: {e}", i + 1)))
        }))
        .collect()
}

fn save_all(ui: &AppWindow, app: &mut App, save_as_path: Option<PathBuf>) {
    if let Err(e) = app.keymap.to_config() {
        ui.set_status(format!("保存できません（キーマップ）: {}", e.replace('\n', " / ")).into());
        return;
    }
    if let Some(doc) = &app.ahk {
        let errors = validate_ahk(&doc.rules);
        if !errors.is_empty() {
            ui.set_status(format!("保存できません: {}", errors.join(" / ")).into());
            return;
        }
    }
    let path = match save_as_path {
        Some(p) => p,
        None => match app.ahk.as_ref().map(|d| d.path.clone()) {
            Some(p) => p,
            None => {
                let Some(p) = ini_dialog().set_file_name("knob_rules.ini").save_file() else { return };
                p
            }
        },
    };
    let keymap_data = app.keymap.to_ini();
    let result = match &mut app.ahk {
        Some(doc) if doc.path == path => {
            doc.rules.keymap = Some(keymap_data);
            doc.save()
        }
        Some(doc) => {
            doc.path = path.clone();
            doc.rules.keymap = Some(keymap_data);
            doc.save()
        }
        None => {
            let mut rules = if path.exists() {
                match AhkRules::load(&path) {
                    Ok(r) => r,
                    Err(e) => {
                        ui.set_status(format!("保存できません: {e:#}").into());
                        return;
                    }
                }
            } else {
                AhkRules::default()
            };
            rules.keymap = Some(keymap_data);
            let mut doc = AhkDoc {
                saved_http_port: http_port_of(&rules),
                mtime: ahk::modified_time(&path),
                path: path.clone(),
                rules,
                dirty: true,
                deleted_cursors: HashSet::new(),
                warned_external_change: false,
            };
            let res = doc.save();
            if res.is_ok() {
                app.ahk = Some(doc);
            }
            res
        }
    };
    match result {
        Ok(merged) => {
            app.keymap.dirty = false;
            app.keymap.path = None;
            app.settings.ahk_rules_path = Some(path.clone());
            app.settings.mapping_path = None;
            app.settings.save();
            let note = if merged > 0 { format!("（AHK が登録したカーソル {merged} 件を取り込みました）") } else { String::new() };
            ui.set_status(format!("{} に保存しました（キーマップ＋AHKルール）。AHK は自動で再読み込みします。{note}", path.display()).into());
        }
        Err(e) => ui.set_status(format!("保存できません: {e:#}").into()),
    }
}

fn save_mapping_export(app: &App, path: &Path) -> Result<(), String> {
    let config = app.keymap.to_config()?;
    std::fs::write(path, config.to_yaml("Saved with knob-studio."))
        .map_err(|e| format!("保存できません: {e}"))
}

fn yaml_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("YAML", &["yaml", "yml"])
}

fn confirm_discard(what: &str) -> bool {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("未保存の変更")
        .set_description(format!("{what}に未保存の変更があります。破棄しますか？"))
        .set_buttons(rfd::MessageButtons::YesNo)
        .show() == rfd::MessageDialogResult::Yes
}

fn confirm(question: &str) -> bool {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Warning)
        .set_title("確認")
        .set_description(question)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show() == rfd::MessageDialogResult::Yes
}

fn poll_control(control: &AtomicU8) -> Option<Control> {
    match control.swap(0, Ordering::SeqCst) {
        1 => Some(Control::Skip),
        2 => Some(Control::Abort),
        _ => None,
    }
}

/// Segoe Fluent Icons ships with Windows 11 only.
fn fluent_icons_installed() -> bool {
    let font = "SegoeIcons.ttf";
    let system = std::env::var_os("WINDIR").map(|d| PathBuf::from(d).join("Fonts").join(font));
    let user = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\Windows\Fonts").join(font));
    [system, user].into_iter().flatten().any(|p| p.exists())
}

fn main() -> Result<()> {
    env_logger::init();

    let ui = AppWindow::new()?;
    if !fluent_icons_installed() {
        ui.global::<Icons>().set_font("Segoe MDL2 Assets".into());
    }
    let settings = Settings::load();
    let state: Shared = Arc::new(Mutex::new(App {
        keymap: Keymap::new(),
        selected: None,
        activity: Activity::Idle,
        log: vec![],
        ahk: None,
        selected_block: 0,
        selected_rule: None,
        running_exes: vec![],
        selected_cursor: None,
        selected_shuttle: None,
        selected_panel: None,
        settings: settings.clone(),
        runtime: runtime::Status::default(),
    }));
    let control = Arc::new(AtomicU8::new(0));
    let target = device::target_vid_pid(&DevelOptions::default());

    // Open file given on command line, or the one used last time.
    {
        let mut app = state.lock().unwrap();
        let arg = std::env::args_os().nth(1).map(PathBuf::from);
        let is_yaml = |p: &Path| {
            p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml"))
        };
        let (cli_yaml, cli_ini) = match arg {
            Some(p) if is_yaml(&p) => (Some(p), None),
            Some(p) => (None, Some(p)),
            None => (None, None),
        };
        let ini_path = cli_ini.or_else(|| settings.ahk_rules_path.clone().filter(|p| p.exists()));
        if let Some(path) = ini_path {
            match AhkDoc::load(path.clone()) {
                Ok(doc) => {
                    if let Some(km) = &doc.rules.keymap {
                        app.keymap = Keymap::from_ini(km);
                    }
                    app.settings.ahk_rules_path = Some(path);
                    app.settings.save();
                    app.ahk = Some(doc);
                }
                Err(e) => app.add_log(format!("{e:#}")),
            }
        }
        if let Some(path) = cli_yaml {
            match load_mapping(&path) {
                Ok(config) => {
                    app.keymap = Keymap::from_config(config, path);
                    app.keymap.dirty = true;
                    app.add_log("YAML からキーマップを読み込みました。保存すると設定ファイルに統合されます。".into());
                }
                Err(e) => app.add_log(format!("{e:#}")),
            }
        } else if app.ahk.as_ref().is_none_or(|d| d.rules.keymap.is_none())
            && let Some(path) = settings.mapping_path.clone().filter(|p| p.exists())
        {
            match load_mapping(&path) {
                Ok(config) => {
                    app.keymap = Keymap::from_config(config, path.clone());
                    app.keymap.dirty = true;
                    app.add_log(format!("従来の {} からキーマップを読み込みました。保存すると knob_rules.ini に統合されます。", path.display()));
                }
                Err(e) => app.add_log(format!("{}: {e:#}", path.display())),
            }
        }
    }

    let media_names: Vec<SharedString> = MediaCode::iter().map(|c| c.to_string().into()).collect();
    ui.set_media_names(ModelRc::new(VecModel::from(media_names)));
    ui.set_status("ボタンかノブをクリックして割り当てを編集します。".into());
    refresh(&ui, &state.lock().unwrap(), true);

    let weak = ui.as_weak();

    // Runs `f` with UI and state on UI thread callbacks.
    macro_rules! with_app {
        (|$ui:ident, $app:ident $(, $arg:ident)*| $body:block) => {{
            let (weak, state) = (weak.clone(), state.clone());
            move |$($arg),*| {
                let $ui = weak.unwrap();
                let mut guard = state.lock().unwrap();
                let $app: &mut App = &mut guard;
                $body
            }
        }};
    }

    ui.on_new_file(with_app!(|ui, app| {
        if app.keymap.dirty && !confirm_discard("キーマップ") {
            return;
        }
        app.keymap = Keymap::new();
        app.keymap.dirty = true;
        app.selected = None;
        ui.set_status("キーマップを初期化しました。保存すると設定ファイルに反映されます。".into());
        refresh(&ui, app, true);
    }));

    ui.on_open_file(with_app!(|ui, app| {
        if app.keymap.dirty && !confirm_discard("キーマップ") {
            return;
        }
        let Some(path) = yaml_dialog().pick_file() else { return };
        match load_mapping(&path) {
            Ok(config) => {
                app.keymap = Keymap::from_config(config, path.clone());
                app.keymap.dirty = true;
                app.selected = None;
                ui.set_status(format!("YAML ({}) からキーマップを読み込みました。保存すると設定ファイルに反映されます。", path.display()).into());
            }
            Err(e) => ui.set_status(format!("開けません: {e:#}").into()),
        }
        refresh(&ui, app, true);
    }));

    let save_yaml_export = with_app!(|ui, app| {
        let mut dialog = yaml_dialog().set_file_name("mapping.yaml");
        if let Some(dir) = app.ahk.as_ref().and_then(|d| d.path.parent()).or_else(|| app.keymap.path.as_deref().and_then(Path::parent)) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else { return };
        match save_mapping_export(app, &path) {
            Ok(()) => ui.set_status(format!("キーマップを {} に書き出しました。", path.display()).into()),
            Err(e) => ui.set_status(format!("書き出せません: {e}").into()),
        }
        refresh(&ui, app, false);
    });
    ui.on_save_file_as(save_yaml_export);

    ui.on_save_file(with_app!(|ui, app| {
        save_all(&ui, app, None);
        refresh(&ui, app, true);
    }));

    // Asks about unsaved changes and quits if allowed.
    let try_quit = {
        let state = state.clone();
        move || {
            let app = state.lock().unwrap();
            let dirty = app.keymap.dirty || app.ahk.as_ref().is_some_and(|d| d.dirty);
            let ok = !dirty || confirm_discard("設定");
            if ok {
                let _ = slint::quit_event_loop();
            }
            ok
        }
    };
    ui.on_quit({
        let try_quit = try_quit.clone();
        move || { try_quit(); }
    });
    ui.window().on_close_requested(move || {
        if try_quit() { CloseRequestResponse::HideWindow } else { CloseRequestResponse::KeepWindowShown }
    });

    ui.on_upload({
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let mut app = state.lock().unwrap();
            let config = match app.keymap.to_config() {
                Ok(config) => config,
                Err(e) => {
                    ui.set_status(format!("書き込めません: {}", e.replace('\n', " / ")).into());
                    return;
                }
            };
            app.activity = Activity::Uploading;
            ui.set_status("書き込み中…".into());
            refresh(&ui, &app, false);

            let (weak, state) = (weak.clone(), state.clone());
            std::thread::spawn(move || {
                let result = device::upload(config, &DevelOptions::default());
                post(&weak, &state, false, move |ui, app| {
                    app.activity = Activity::Idle;
                    match result {
                        Ok(model) => {
                            ui.set_status(format!("書き込みました（{model}）。").into());
                            app.add_log(format!("upload: ok ({model})"));
                        }
                        Err(e) => {
                            ui.set_status(format!("書き込みに失敗しました: {e:#}").into());
                            app.add_log(format!("upload: {e:#}"));
                        }
                    }
                });
            });
        }
    });

    ui.on_start_capture({
        let (weak, state, control, target) = (weak.clone(), state.clone(), control.clone(), target.clone());
        move || {
            let ui = weak.unwrap();
            let mut app = state.lock().unwrap();
            if app.activity != Activity::Idle {
                return;
            }
            app.activity = Activity::Capturing;
            app.selected = None;
            let slots = app.keymap.slots();
            let layer = app.keymap.layer;
            control.store(0, Ordering::SeqCst);
            ui.set_status(format!("レイヤー {} をキャプチャします。キーボード側もレイヤー {} にしておいてください。", layer + 1, layer + 1).into());
            refresh(&ui, &app, true);

            let (weak, state, control, target) = (weak.clone(), state.clone(), control.clone(), target.clone());
            std::thread::spawn(move || {
                let result = (|| -> Result<bool> {
                    let mut session = CaptureSession::new(Source::MacroKeyboard(target), Duration::from_millis(500))?;
                    for slot in slots {
                        post(&weak, &state, false, move |ui, _| {
                            let (kind, index, action) = match slot {
                                SlotRef::Button(i) => (1, i, 0),
                                SlotRef::Knob(k, a) => (2, k, a),
                            };
                            ui.set_capture_kind(kind);
                            ui.set_capture_index(index as i32);
                            ui.set_capture_action(action as i32);
                            let verb = if slot.is_rotation() { "1 段回して" } else { "押して" };
                            ui.set_capture_prompt(format!("「{}」を{}ください", slot.label(), verb).into());
                        });

                        let Some(captured) = session.capture_action(slot.is_rotation(), &mut || poll_control(&control))? else {
                            return Ok(false);
                        };
                        post(&weak, &state, false, move |_, app| {
                            *app.keymap.slot(slot) = macro_text(&captured.macro_);
                            app.keymap.dirty = true;
                            app.add_log(format!("capture: {} = {}", slot.label(), macro_text(&captured.macro_)));
                            for warning in captured.warnings {
                                app.add_log(format!("  ⚠ {warning}"));
                            }
                        });
                    }
                    if let Some(model) = session.detected_model() {
                        post(&weak, &state, false, move |_, app| {
                            if app.keymap.model.is_none() {
                                app.keymap.model = Some(model);
                            }
                        });
                    }
                    Ok(true)
                })();

                post(&weak, &state, true, move |ui, app| {
                    app.activity = Activity::Idle;
                    ui.set_status(match result {
                        Ok(true) => "キャプチャが完了しました。必要なら保存してください。".to_string(),
                        Ok(false) => "キャプチャを中止しました（それまでの結果は反映済み）。".to_string(),
                        Err(e) => format!("キャプチャに失敗しました: {e:#}"),
                    }.into());
                });
            });
        }
    });

    ui.on_capture_skip({
        let control = control.clone();
        move || control.store(1, Ordering::SeqCst)
    });
    ui.on_capture_abort({
        let control = control.clone();
        move || control.store(2, Ordering::SeqCst)
    });
    ui.on_cancel_record({
        let control = control.clone();
        move || control.store(2, Ordering::SeqCst)
    });

    ui.on_record_key({
        let (weak, state, control, target) = (weak.clone(), state.clone(), control.clone(), target.clone());
        move |append| {
            let ui = weak.unwrap();
            let mut app = state.lock().unwrap();
            let Some(slot) = app.selected else { return };
            if app.activity != Activity::Idle {
                return;
            }
            app.activity = Activity::Recording;
            control.store(0, Ordering::SeqCst);
            refresh(&ui, &app, false);

            let (weak, state, control, target) = (weak.clone(), state.clone(), control.clone(), target.clone());
            std::thread::spawn(move || {
                let result = CaptureSession::new(Source::OtherKeyboards(target), Duration::from_millis(600))
                    .and_then(|mut session| session.capture_action(false, &mut || poll_control(&control)));
                post(&weak, &state, true, move |ui, app| {
                    app.activity = Activity::Idle;
                    match result {
                        Ok(Some(captured)) => {
                            let Some(m) = captured.macro_ else { return };
                            let text = app.keymap.slot(slot);
                            *text = if append && matches!(parse_slot(text), Ok(Some(Macro::Keyboard(_)))) {
                                format!("{},{m}", text.trim())
                            } else {
                                m.to_string()
                            };
                            app.keymap.dirty = true;
                            for warning in captured.warnings {
                                app.add_log(format!("  ⚠ {warning}"));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => ui.set_status(format!("キー入力を読み取れません: {e:#}").into()),
                    }
                });
            });
        }
    });

    ui.on_apply_layout(with_app!(|ui, app, model, rows, columns, knobs, layers| {
        app.keymap.model = MODELS[model as usize];
        app.keymap.resize(rows as u8, columns as u8, knobs as u8, layers as u8);
        app.keymap.dirty = true;
        app.selected = None;
        refresh(&ui, app, true);
    }));

    ui.on_set_layer(with_app!(|ui, app, layer| {
        app.keymap.layer = layer as usize;
        refresh(&ui, app, true);
    }));

    ui.on_select(with_app!(|ui, app, kind, index, action| {
        if app.activity != Activity::Idle {
            return;
        }
        app.selected = Some(match kind {
            1 => SlotRef::Button(index as usize),
            _ => SlotRef::Knob(index as usize, action as usize),
        });
        refresh(&ui, app, true);
    }));

    ui.on_editor_edited(with_app!(|ui, app, text| {
        let Some(slot) = app.selected else { return };
        *app.keymap.slot(slot) = text.to_string();
        app.keymap.dirty = true;
        refresh(&ui, app, false);
    }));

    ui.on_clear_slot(with_app!(|ui, app| {
        let Some(slot) = app.selected else { return };
        app.keymap.slot(slot).clear();
        app.keymap.dirty = true;
        refresh(&ui, app, true);
    }));

    // Sets macro of selected slot from builder.
    let set_selected = with_app!(|ui, app, result| {
        let result: Result<Macro, String> = result;
        let Some(slot) = app.selected else { return };
        match result {
            Ok(m) => {
                *app.keymap.slot(slot) = m.to_string();
                app.keymap.dirty = true;
                refresh(&ui, app, true);
            }
            Err(e) => ui.set_status(e.into()),
        }
    });

    ui.on_set_media({
        let set_selected = set_selected.clone();
        move |index| {
            let media = MediaCode::iter().nth(index as usize).ok_or_else(|| "メディアキーを選んでください".to_string());
            set_selected(media.map(Macro::Media));
        }
    });

    ui.on_set_mouse(move |action, left, right, middle, x, y, modifier| {
        let mut buttons = MouseButtons::empty();
        if left { buttons |= MouseButton::Left; }
        if right { buttons |= MouseButton::Right; }
        if middle { buttons |= MouseButton::Middle; }
        let (x, y) = (x.clamp(-128, 127) as i8, y.clamp(-128, 127) as i8);
        let action = match action {
            0 if buttons.is_empty() => Err("クリックするボタンを選んでください".to_string()),
            0 => Ok(MouseAction::Click(buttons)),
            1 if x == 0 => Err("ホイール量を 0 以外にしてください".to_string()),
            1 => Ok(MouseAction::Wheel(x)),
            2 => Ok(MouseAction::Move(x, y)),
            _ if buttons.is_empty() => Err("ドラッグするボタンを選んでください".to_string()),
            _ => Ok(MouseAction::Drag(buttons, x, y)),
        };
        let modifier = match modifier {
            1 => Some(MouseModifier::Ctrl),
            2 => Some(MouseModifier::Shift),
            3 => Some(MouseModifier::Alt),
            _ => None,
        };
        set_selected(action.map(|a| Macro::Mouse(MouseEvent(a, modifier))));
    });

    // AHK rules

    ui.on_ahk_open(with_app!(|ui, app| {
        if (app.keymap.dirty || app.ahk.as_ref().is_some_and(|d| d.dirty)) && !confirm_discard("設定") {
            return;
        }
        let mut dialog = ini_dialog().set_file_name("knob_rules.ini");
        if let Some(dir) = app.ahk.as_ref().and_then(|d| d.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.pick_file() else { return };
        match AhkDoc::load(path.clone()) {
            Ok(doc) => {
                if let Some(km) = &doc.rules.keymap {
                    app.keymap = Keymap::from_ini(km);
                    app.selected = None;
                }
                app.ahk = Some(doc);
                app.select_block(0);
                app.settings.ahk_rules_path = Some(path.clone());
                app.settings.save();
                ui.set_status(format!("{} を開きました。", path.display()).into());
            }
            Err(e) => ui.set_status(format!("開けません: {e:#}").into()),
        }
        refresh(&ui, app, true);
    }));

    ui.on_ahk_save(with_app!(|ui, app| {
        save_all(&ui, app, None);
        refresh(&ui, app, true);
    }));

    ui.on_ahk_save_as(with_app!(|ui, app| {
        let mut dialog = ini_dialog().set_file_name("knob_rules.ini");
        if let Some(dir) = app.ahk.as_ref().and_then(|d| d.path.parent()) {
            dialog = dialog.set_directory(dir);
        }
        let Some(path) = dialog.save_file() else { return };
        save_all(&ui, app, Some(path));
        refresh(&ui, app, true);
    }));

    ui.on_ahk_reload(with_app!(|ui, app| {
        let Some(path) = app.ahk.as_ref().map(|d| d.path.clone()) else { return };
        if (app.keymap.dirty || app.ahk.as_ref().is_some_and(|d| d.dirty)) && !confirm_discard("設定") {
            return;
        }
        match AhkDoc::load(path) {
            Ok(doc) => {
                if let Some(km) = &doc.rules.keymap {
                    app.keymap = Keymap::from_ini(km);
                    app.selected = None;
                }
                app.ahk = Some(doc);
                app.select_block(app.selected_block);
                ui.set_status("設定ファイルを再読み込みしました。".into());
            }
            Err(e) => ui.set_status(format!("{e:#}").into()),
        }
        refresh(&ui, app, true);
    }));

    ui.on_ahk_settings_edited(with_app!(|ui, app| {
        let Some(doc) = &mut app.ahk else { return };
        doc.rules.hold_ms = ui.get_hold_ms().max(0) as u32;
        doc.rules.release_ms = ui.get_release_ms().max(0) as u32;
        doc.rules.debug = ui.get_ahk_debug();
        doc.rules.block_mouse = ui.get_block_mouse();
        doc.rules.http_port = ui.get_http_port().clamp(1, 65535) as u16;
        doc.rules.http_token = ui.get_http_token().trim().to_string();
        doc.rules.mdns_name = ahk::normalize_mdns_name(&ui.get_mdns_name());
        doc.rules.shuttle_slow_ms = ui.get_shuttle_slow_ms().max(1) as u32;
        doc.rules.shuttle_fast_ms = ui.get_shuttle_fast_ms().max(1) as u32;
        doc.rules.shuttle_key_delay_ms = ui.get_shuttle_key_delay_ms().max(0) as u32;
        doc.dirty = true;
        refresh(&ui, app, false);
    }));

    ui.on_http_new_token(with_app!(|ui, app| {
        let Some(doc) = &mut app.ahk else { return };
        match AhkRules::new_http_token() {
            Ok(token) => {
                doc.rules.http_token = token;
                doc.dirty = true;
                ui.set_status("HTTP トークンを作りました。保存すると ahk-http が新しいトークンで起動し直します。".into());
            }
            Err(e) => ui.set_status(format!("{e:#}").into()),
        }
        refresh(&ui, app, true);
    }));

    ui.on_rule_select(with_app!(|ui, app, index| {
        app.selected_rule = Some(index as usize);
        app.selected_cursor = None;
        refresh(&ui, app, true);
    }));

    ui.on_rule_add(with_app!(|ui, app| {
        add_rule(app, String::new());
        refresh(&ui, app, true);
    }));

    ui.on_rule_add_for_selected(with_app!(|ui, app| {
        let Some(trigger) = app.selected.and_then(|s| slot_trigger(app.keymap.slot_text(s))) else { return };
        add_rule(app, trigger);
        refresh(&ui, app, true);
    }));

    ui.on_shuttle_select(with_app!(|ui, app, index| {
        app.selected_shuttle = Some(index as usize);
        refresh(&ui, app, false);
    }));

    ui.on_shuttle_rule_add(with_app!(|ui, app, combo| {
        let Some(part) = app.selected_shuttle.and_then(|i| shuttle_parts().get(i).cloned()) else { return };
        add_part_rule(&ui, app, part, combo);
        refresh(&ui, app, true);
    }));

    ui.on_panel_select(with_app!(|ui, app, index| {
        app.selected_panel = Some(index as usize);
        refresh(&ui, app, false);
    }));

    ui.on_panel_rule_add(with_app!(|ui, app, combo| {
        let Some(name) = app.selected_panel.and_then(|i| panel::names().nth(i)) else { return };
        add_part_rule(&ui, app, format!("{HTTP_PREFIX}{name}"), combo);
        refresh(&ui, app, true);
    }));

    ui.on_part_rule_open(with_app!(|ui, app, block, rule| {
        app.select_block(block as usize);
        app.selected_rule = Some(rule as usize);
        refresh(&ui, app, true);
    }));

    ui.on_rule_delete(with_app!(|ui, app| {
        let Some(index) = app.selected_rule else { return };
        let Some(rules) = app.rules_mut().filter(|r| index < r.len()) else { return };
        rules.remove(index);
        app.selected_rule = None;
        refresh(&ui, app, true);
    }));

    // Copy goes right below the original and gets selected, to edit it next.
    ui.on_rule_duplicate(with_app!(|ui, app| {
        let Some(index) = app.selected_rule else { return };
        let Some(rules) = app.rules_mut().filter(|r| index < r.len()) else { return };
        rules.insert(index + 1, rules[index].clone());
        app.selected_rule = Some(index + 1);
        refresh(&ui, app, true);
    }));

    ui.on_rule_move(with_app!(|ui, app, delta| {
        let Some(index) = app.selected_rule else { return };
        let target = index as i32 + delta;
        let Some(rules) = app.rules_mut().filter(|r| index < r.len() && target >= 0 && (target as usize) < r.len()) else { return };
        rules.swap(index, target as usize);
        app.selected_rule = Some(target as usize);
        refresh(&ui, app, true);
    }));

    // Moves selected rule to end of another block and shows it there.
    ui.on_rule_to_block(with_app!(|ui, app, target| {
        let (Some(index), Some(from)) = (app.selected_rule, app.block()) else { return };
        let Some(doc) = &mut app.ahk else { return };
        let target = doc.rules.block_at(target.max(0) as usize);
        if target == from || index >= doc.rules.block(from).len() {
            return;
        }
        let rule = doc.rules.block_mut(from).remove(index);
        let rules = doc.rules.block_mut(target);
        rules.push(rule);
        let new_index = rules.len() - 1;
        doc.dirty = true;
        let block_index = doc.rules.block_index(target);
        app.select_block(block_index);
        app.selected_rule = Some(new_index);
        ui.set_status(format!("ルールを {} に移しました。", app.ahk.as_ref().unwrap().rules.block_label(target)).into());
        refresh(&ui, app, true);
    }));

    ui.on_rule_edited(with_app!(|ui, app| {
        let kind = ActionKind::ALL.get(ui.get_rule_kind() as usize).unwrap_or(&ActionKind::Send).name();
        let Some(rule) = app.selected_rule_mut() else { return };
        rule.trigger = ui.get_rule_trigger().trim().to_string();
        rule.context = ui.get_rule_context().trim().to_string();
        rule.action = format!("{kind} {}", ui.get_rule_arg().trim());
        refresh(&ui, app, false);
    }));

    ui.on_block_select(with_app!(|ui, app, index| {
        app.select_block(index.max(0) as usize);
        refresh(&ui, app, true);
    }));

    ui.on_app_add(with_app!(|ui, app| {
        let Some(doc) = &mut app.ahk else { return };
        let name = (1..).map(|n| format!("app{n}"))
            .find(|n| !doc.rules.apps.iter().any(|a| a.name.eq_ignore_ascii_case(n)))
            .unwrap();
        doc.rules.apps.push(AppRules { name, ..Default::default() });
        doc.dirty = true;
        let index = doc.rules.block_index(Block::App(doc.rules.apps.len() - 1));
        app.select_block(index);
        ui.set_status("アプリを追加しました。名前と実行ファイル名（Resolve.exe など）を入れてください。".into());
        refresh(&ui, app, true);
    }));

    ui.on_app_delete(with_app!(|ui, app| {
        let Some(Block::App(a)) = app.block() else { return };
        let Some(doc) = &mut app.ahk else { return };
        let count = doc.rules.apps[a].rules.len();
        if count > 0 && !confirm(&format!("{} とそのルール {count} 件を削除しますか？", doc.rules.apps[a].name)) {
            return;
        }
        doc.rules.apps.remove(a);
        doc.dirty = true;
        app.select_block(app.selected_block);
        refresh(&ui, app, true);
    }));

    ui.on_app_edited(with_app!(|ui, app| {
        let Some(Block::App(a)) = app.block() else { return };
        let Some(doc) = &mut app.ahk else { return };
        let def = &mut doc.rules.apps[a];
        def.name = ui.get_app_name().trim().to_string();
        def.exes = ahk::parse_exes(&ui.get_app_exes());
        doc.dirty = true;
        refresh(&ui, app, false);
    }));

    ui.on_app_add_exe(with_app!(|ui, app, exe| {
        let Some(Block::App(a)) = app.block() else { return };
        let Some(doc) = &mut app.ahk else { return };
        let apps = &mut doc.rules.apps;
        if !apps[a].exes.iter().any(|e| e.eq_ignore_ascii_case(&exe)) {
            apps[a].exes.push(exe.to_string());
            // A new app (named app<n> by app-add) is named after its first executable.
            let unnamed = apps[a].name.strip_prefix("app").is_some_and(|n| n.parse::<u32>().is_ok());
            if unnamed && apps[a].exes.len() == 1 {
                let lower = exe.to_lowercase();
                let stem = lower.strip_suffix(".exe").unwrap_or(&lower).to_string();
                if !apps.iter().any(|o| o.name.eq_ignore_ascii_case(&stem)) {
                    apps[a].name = stem;
                }
            }
            doc.dirty = true;
        }
        refresh(&ui, app, true);
    }));

    ui.on_running_exes_refresh(with_app!(|ui, app| {
        app.running_exes = runtime::window_exes();
        refresh(&ui, app, false);
    }));

    ui.on_cursor_select(with_app!(|ui, app, index| {
        app.selected_cursor = Some(index as usize);
        app.selected_rule = None;
        refresh(&ui, app, true);
    }));

    ui.on_cursor_edited(with_app!(|ui, app| {
        let (Some(doc), Some(index)) = (&mut app.ahk, app.selected_cursor) else { return };
        doc.rules.cursors[index].1 = ui.get_cursor_context().trim().to_string();
        doc.dirty = true;
        refresh(&ui, app, false);
    }));

    ui.on_cursor_delete(with_app!(|ui, app| {
        let (Some(doc), Some(index)) = (&mut app.ahk, app.selected_cursor) else { return };
        let (signature, _) = doc.rules.cursors.remove(index);
        doc.deleted_cursors.insert(signature);
        doc.dirty = true;
        app.selected_cursor = None;
        refresh(&ui, app, true);
    }));

    // AHK registers cursors by itself, follow file changes.
    let watcher = Timer::default();
    watcher.start(TimerMode::Repeated, Duration::from_secs(1), with_app!(|ui, app| {
        let Some(doc) = &mut app.ahk else { return };
        if !doc.changed_on_disk() {
            return;
        }
        if doc.dirty || app.keymap.dirty {
            if !doc.warned_external_change {
                doc.warned_external_change = true;
                ui.set_status("設定ファイルが外部で変更されました。保存すると、追加されたカーソルは取り込まれます。".into());
            }
            return;
        }
        match AhkDoc::load(doc.path.clone()) {
            Ok(new_doc) => {
                if let Some(km) = &new_doc.rules.keymap {
                    app.keymap = Keymap::from_ini(km);
                }
                *doc = new_doc;
                if app.selected_block >= doc.rules.block_count() {
                    app.select_block(app.selected_block);
                }
                app.add_log("ahk: 設定ファイルの変更を読み込みました".into());
                refresh(&ui, app, true);
            }
            Err(e) => app.add_log(format!("ahk: {e:#}")),
        }
    }));

    // Status of AutoHotkey script and ahk-http. Checked off UI thread, since
    // asking ahk-http may wait for timeout.
    {
        let (weak, state) = (weak.clone(), state.clone());
        std::thread::spawn(move || loop {
            let target = {
                let app = state.lock().unwrap();
                app.ahk.as_ref().map(|doc| (doc.path.clone(), doc.saved_http_port))
            };
            let status = target.map(|(path, port)| (runtime::status(&path, port), port));
            let state = state.clone();
            let alive = weak.upgrade_in_event_loop(move |ui| {
                let mut app = state.lock().unwrap();
                let (status, port) = status.unwrap_or_default();
                show_runtime(&ui, &status, port, app.ahk.is_some());
                app.runtime = status;
            });
            if alive.is_err() {
                break;
            }
            std::thread::sleep(Duration::from_secs(1));
        });
    }

    ui.on_script_start(with_app!(|ui, app| {
        let Some(doc) = &app.ahk else { return };
        let message = match runtime::start_for_rules(&doc.path) {
            Ok(script) => format!("{} を起動しました。", script.display()),
            Err(e) => format!("{e:#}"),
        };
        ui.set_status(message.into());
    }));

    ui.on_script_reload(with_app!(|ui, app| {
        let Some(script) = &app.runtime.script else { return };
        let message = match script.reload() {
            Ok(()) => format!("{} を再読み込みしました（ahk-http も起動し直します）。", script.path.display()),
            Err(e) => format!("{e:#}"),
        };
        ui.set_status(message.into());
    }));

    ui.on_script_stop(with_app!(|ui, app| {
        let Some(script) = &app.runtime.script else { return };
        let message = match script.stop() {
            Ok(()) => format!("{} を終了しました。", script.path.display()),
            Err(e) => format!("{e:#}"),
        };
        ui.set_status(message.into());
    }));

    ui.run().map_err(|e| anyhow!(e))
}

/// Status line of AHK rules page.
fn show_runtime(ui: &AppWindow, status: &runtime::Status, http_port: Option<u16>, has_rules: bool) {
    ui.set_script_running(status.script.is_some());
    ui.set_script_text(match (&status.script, has_rules) {
        (_, false) => String::new(),
        (Some(script), _) => format!("実行中 {}", script.path.display()),
        (None, _) => format!("停止（起動すると {} を実行）", runtime::start_label()),
    }.into());

    let (state, text) = match (http_port, &status.script) {
        _ if !has_rules => (0, String::new()),
        (None, _) => (0, "無効（トークン未設定）".into()),
        (Some(_), None) => (0, "停止（AHK が起動する）".into()),
        (Some(port), Some(_)) => match (status.http_v4, status.http_v6) {
            (false, false) => (2, format!(":{port} 応答なし")),
            (v4, v6) => (1, format!(":{port} 待ち受け中（{}）",
                [(v4, "IPv4"), (v6, "IPv6")].iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<Vec<_>>().join(" / "))),
        },
    };
    // 0 = off, 1 = listening, 2 = expected but not answering
    ui.set_http_state(state);
    ui.set_http_text(text.into());
}
