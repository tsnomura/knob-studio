#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context as _, Result, anyhow};
use ch57x_keyboard_tool::capture::{CaptureSession, Control, Source};
use ch57x_keyboard_tool::config::{Config, KeyboardModel, Knob, Layer, Orientation};
use ch57x_keyboard_tool::device;
use ch57x_keyboard_tool::keyboard::{
    Macro, MediaCode, MouseAction, MouseButton, MouseButtons, MouseEvent, MouseModifier,
};
use ch57x_keyboard_tool::options::DevelOptions;
use slint::{ModelRc, SharedString, VecModel};
use strum::IntoEnumIterator as _;

slint::include_modules!();

const MODELS: [Option<KeyboardModel>; 4] = [
    None,
    Some(KeyboardModel::Ch57x_1),
    Some(KeyboardModel::Ch57x_2),
    Some(KeyboardModel::Ch57x_3),
];
const KNOB_ACTIONS: [&str; 3] = ["左回し", "押す", "右回し"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotRef {
    /// Button index in display order.
    Button(usize),
    /// Knob index and action (ccw, press, cw).
    Knob(usize, usize),
}

impl SlotRef {
    fn label(self) -> String {
        match self {
            SlotRef::Button(i) => format!("ボタン {}", i + 1),
            SlotRef::Knob(k, a) => format!("ノブ{} {}", k + 1, KNOB_ACTIONS[a]),
        }
    }

    fn is_rotation(self) -> bool {
        matches!(self, SlotRef::Knob(_, 0 | 2))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Activity {
    Idle,
    Capturing,
    Recording,
    Uploading,
}

/// Layer with macros as text, so invalid input can be kept while editing.
#[derive(Debug, Clone, Default)]
struct LayerText {
    /// Display order: rows as written in config.
    buttons: Vec<String>,
    knobs: Vec<[String; 3]>,
}

struct State {
    path: Option<PathBuf>,
    model: Option<KeyboardModel>,
    orientation: Orientation,
    rows: u8,
    columns: u8,
    knobs: u8,
    layers: Vec<LayerText>,
    layer: usize,
    selected: Option<SlotRef>,
    dirty: bool,
    activity: Activity,
    log: Vec<String>,
}

fn macro_text(m: &Option<Macro>) -> String {
    m.as_ref().map_or(String::new(), |m| m.to_string())
}

fn parse_slot(text: &str) -> Result<Option<Macro>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Macro::from_str(text).map(Some).map_err(|e| format!("解釈できません: {}", e.input))
}

impl State {
    fn new() -> Self {
        let mut state = Self {
            path: None,
            model: Some(KeyboardModel::Ch57x_2),
            orientation: Orientation::Normal,
            rows: 0,
            columns: 0,
            knobs: 0,
            layers: vec![],
            layer: 0,
            selected: None,
            dirty: false,
            activity: Activity::Idle,
            log: vec![],
        };
        state.resize(1, 3, 1, 1);
        state
    }

    /// Rows and columns as buttons are drawn.
    fn display_dims(&self) -> (usize, usize) {
        if self.orientation.is_horizontal() {
            (self.rows as usize, self.columns as usize)
        } else {
            (self.columns as usize, self.rows as usize)
        }
    }

    fn resize(&mut self, rows: u8, columns: u8, knobs: u8, layers: u8) {
        let (old_rows, old_cols) = self.display_dims();
        self.rows = rows;
        self.columns = columns;
        self.knobs = knobs;
        let (new_rows, new_cols) = self.display_dims();

        self.layers.resize_with(layers as usize, LayerText::default);
        for layer in &mut self.layers {
            // Keep macros at the same row/column.
            let old = std::mem::take(&mut layer.buttons);
            layer.buttons = (0..new_rows * new_cols).map(|i| {
                let (r, c) = (i / new_cols, i % new_cols);
                if r < old_rows && c < old_cols {
                    old.get(r * old_cols + c).cloned().unwrap_or_default()
                } else {
                    String::new()
                }
            }).collect();
            layer.knobs.resize_with(knobs as usize, Default::default);
        }
        self.layer = self.layer.min(self.layers.len() - 1);
        self.selected = None;
    }

    fn from_config(config: Config, path: PathBuf) -> Self {
        let mut state = Self::new();
        state.path = Some(path);
        state.model = config.model;
        state.orientation = config.orientation;
        state.rows = config.rows;
        state.columns = config.columns;
        state.knobs = config.knobs;
        state.layers = config.layers.iter().map(|layer| LayerText {
            buttons: layer.buttons.iter().flatten().map(macro_text).collect(),
            knobs: layer.knobs.iter().map(|k| [macro_text(&k.ccw), macro_text(&k.press), macro_text(&k.cw)]).collect(),
        }).collect();
        if state.layers.is_empty() {
            state.layers.push(LayerText::default());
        }
        // Make shape consistent even if config is broken.
        state.resize(config.rows, config.columns, config.knobs, state.layers.len() as u8);
        state
    }

    fn to_config(&self) -> Result<Config, String> {
        let (_, cols) = self.display_dims();
        let mut errors = vec![];
        let mut parse = |layer: usize, slot: SlotRef, text: &str| {
            parse_slot(text).unwrap_or_else(|e| {
                errors.push(format!("レイヤー{} {}: {e}", layer + 1, slot.label()));
                None
            })
        };

        let layers = self.layers.iter().enumerate().map(|(l, layer)| Layer {
            buttons: layer.buttons.chunks(cols.max(1)).enumerate()
                .map(|(r, row)| row.iter().enumerate()
                    .map(|(c, text)| parse(l, SlotRef::Button(r * cols + c), text))
                    .collect())
                .collect(),
            knobs: layer.knobs.iter().enumerate().map(|(k, texts)| Knob {
                ccw: parse(l, SlotRef::Knob(k, 0), &texts[0]),
                press: parse(l, SlotRef::Knob(k, 1), &texts[1]),
                cw: parse(l, SlotRef::Knob(k, 2), &texts[2]),
            }).collect(),
        }).collect();

        if !errors.is_empty() {
            return Err(errors.join("\n"));
        }

        let config = Config {
            model: self.model,
            orientation: self.orientation,
            rows: self.rows,
            columns: self.columns,
            knobs: self.knobs,
            layers,
        };
        // Check limitations of config and keyboard model.
        let checked = match self.model {
            Some(model) => device::encode(config.clone(), model).map(|_| ()),
            None => config.clone().render().map(|_| ()),
        };
        checked.map_err(|e| format!("{e:#}"))?;
        Ok(config)
    }

    fn slot(&mut self, slot: SlotRef) -> &mut String {
        let layer = &mut self.layers[self.layer];
        match slot {
            SlotRef::Button(i) => &mut layer.buttons[i],
            SlotRef::Knob(k, a) => &mut layer.knobs[k][a],
        }
    }

    /// All slots of current layer, in capture order.
    fn slots(&self) -> Vec<SlotRef> {
        let layer = &self.layers[self.layer];
        (0..layer.buttons.len()).map(SlotRef::Button)
            .chain((0..layer.knobs.len()).flat_map(|k| (0..3).map(move |a| SlotRef::Knob(k, a))))
            .collect()
    }

    fn add_log(&mut self, line: String) {
        self.log.push(line);
        let excess = self.log.len().saturating_sub(200);
        self.log.drain(..excess);
    }
}

fn slot_data(label: String, text: &str) -> SlotData {
    SlotData {
        label: label.into(),
        text: text.into(),
        valid: parse_slot(text).is_ok(),
    }
}

/// Pushes whole state to UI. Editor text is set only if `update_editor`,
/// to keep cursor while user types.
fn refresh(ui: &AppWindow, state: &State, update_editor: bool) {
    let (rows, cols) = state.display_dims();
    let layer = &state.layers[state.layer];

    ui.set_file_name(state.path.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string()).unwrap_or_default().into());
    ui.set_dirty(state.dirty);
    ui.set_model_index(MODELS.iter().position(|m| *m == state.model).unwrap_or(0) as i32);
    ui.set_cfg_rows(state.rows as i32);
    ui.set_cfg_columns(state.columns as i32);
    ui.set_cfg_knobs(state.knobs as i32);
    ui.set_cfg_layers(state.layers.len() as i32);

    ui.set_grid_rows(rows as i32);
    ui.set_grid_columns(cols as i32);
    let buttons: Vec<SlotData> = layer.buttons.iter().enumerate()
        .map(|(i, text)| slot_data(SlotRef::Button(i).label(), text))
        .collect();
    ui.set_buttons(ModelRc::new(VecModel::from(buttons)));
    let knobs: Vec<KnobData> = layer.knobs.iter().enumerate().map(|(k, texts)| KnobData {
        ccw: slot_data(SlotRef::Knob(k, 0).label(), &texts[0]),
        press: slot_data(SlotRef::Knob(k, 1).label(), &texts[1]),
        cw: slot_data(SlotRef::Knob(k, 2).label(), &texts[2]),
    }).collect();
    ui.set_knobs(ModelRc::new(VecModel::from(knobs)));
    ui.set_layer_count(state.layers.len() as i32);
    ui.set_current_layer(state.layer as i32);

    let (kind, index, action) = match state.selected {
        None => (0, 0, 0),
        Some(SlotRef::Button(i)) => (1, i, 0),
        Some(SlotRef::Knob(k, a)) => (2, k, a),
    };
    ui.set_selected_kind(kind);
    ui.set_selected_index(index as i32);
    ui.set_selected_action(action as i32);
    ui.set_selected_label(state.selected.map(SlotRef::label).unwrap_or_default().into());
    let text = match state.selected {
        Some(SlotRef::Button(i)) => layer.buttons[i].clone(),
        Some(SlotRef::Knob(k, a)) => layer.knobs[k][a].clone(),
        None => String::new(),
    };
    if update_editor {
        ui.set_editor_text(text.clone().into());
    }
    ui.set_editor_error(parse_slot(&text).err().unwrap_or_default().into());

    ui.set_busy(state.activity != Activity::Idle);
    ui.set_capturing(state.activity == Activity::Capturing);
    ui.set_recording(state.activity == Activity::Recording);
    ui.set_log(state.log.join("\n").into());
}

type Shared = Arc<Mutex<State>>;

/// Runs `f` on UI thread with state, then refreshes UI.
fn post(ui: &slint::Weak<AppWindow>, state: &Shared, update_editor: bool, f: impl FnOnce(&AppWindow, &mut State) + Send + 'static) {
    let state = state.clone();
    let _ = ui.upgrade_in_event_loop(move |ui| {
        let mut state = state.lock().unwrap();
        f(&ui, &mut state);
        refresh(&ui, &state, update_editor);
    });
}

fn load_file(path: &Path) -> Result<Config> {
    let file = std::fs::File::open(path).context("ファイルを開けません")?;
    ch57x_keyboard_tool::load_config(BufReader::new(file))
}

fn save_to(state: &mut State, path: PathBuf) -> Result<(), String> {
    let config = state.to_config()?;
    std::fs::write(&path, config.to_yaml("Saved with ch57x-gui."))
        .map_err(|e| format!("保存できません: {e}"))?;
    state.path = Some(path);
    state.dirty = false;
    Ok(())
}

fn yaml_dialog() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("YAML", &["yaml", "yml"])
}

fn poll_control(control: &AtomicU8) -> Option<Control> {
    match control.swap(0, Ordering::SeqCst) {
        1 => Some(Control::Skip),
        2 => Some(Control::Abort),
        _ => None,
    }
}

fn main() -> Result<()> {
    env_logger::init();

    let ui = AppWindow::new()?;
    let state: Shared = Arc::new(Mutex::new(State::new()));
    let control = Arc::new(AtomicU8::new(0));
    let target = device::target_vid_pid(&DevelOptions::default());

    // Open file given on command line.
    if let Some(path) = std::env::args_os().nth(1).map(PathBuf::from) {
        let mut s = state.lock().unwrap();
        match load_file(&path) {
            Ok(config) => *s = State::from_config(config, path),
            Err(e) => s.add_log(format!("{}: {e:#}", path.display())),
        }
    }

    let media_names: Vec<SharedString> = MediaCode::iter().map(|c| c.to_string().into()).collect();
    ui.set_media_names(ModelRc::new(VecModel::from(media_names)));
    ui.set_status("ボタンかノブをクリックして割り当てを編集します。".into());
    refresh(&ui, &state.lock().unwrap(), true);

    let weak = ui.as_weak();

    ui.on_open_file({
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let Some(path) = yaml_dialog().pick_file() else { return };
            let mut s = state.lock().unwrap();
            match load_file(&path) {
                Ok(config) => {
                    *s = State::from_config(config, path.clone());
                    ui.set_status(format!("{} を開きました。", path.display()).into());
                }
                Err(e) => ui.set_status(format!("開けません: {e:#}").into()),
            }
            refresh(&ui, &s, true);
        }
    });

    let save_as = {
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            let mut dialog = yaml_dialog().set_file_name("mapping.yaml");
            if let Some(dir) = s.path.as_deref().and_then(Path::parent) {
                dialog = dialog.set_directory(dir);
            }
            let Some(path) = dialog.save_file() else { return };
            match save_to(&mut s, path.clone()) {
                Ok(()) => ui.set_status(format!("{} に保存しました。", path.display()).into()),
                Err(e) => ui.set_status(format!("保存できません:\n{e}").into()),
            }
            refresh(&ui, &s, false);
        }
    };
    ui.on_save_file_as(save_as.clone());

    ui.on_save_file({
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let path = state.lock().unwrap().path.clone();
            let Some(path) = path else { return save_as() };
            let mut s = state.lock().unwrap();
            match save_to(&mut s, path.clone()) {
                Ok(()) => ui.set_status(format!("{} に保存しました。", path.display()).into()),
                Err(e) => ui.set_status(format!("保存できません:\n{e}").into()),
            }
            refresh(&ui, &s, false);
        }
    });

    ui.on_upload({
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            let config = match s.to_config() {
                Ok(config) => config,
                Err(e) => {
                    ui.set_status(format!("書き込めません:\n{e}").into());
                    return;
                }
            };
            s.activity = Activity::Uploading;
            ui.set_status("書き込み中…".into());
            refresh(&ui, &s, false);

            let (weak, state) = (weak.clone(), state.clone());
            std::thread::spawn(move || {
                let result = device::upload(config, &DevelOptions::default());
                post(&weak, &state, false, move |ui, s| {
                    s.activity = Activity::Idle;
                    match result {
                        Ok(model) => {
                            ui.set_status(format!("書き込みました（{model}）。").into());
                            s.add_log(format!("upload: ok ({model})"));
                        }
                        Err(e) => {
                            ui.set_status(format!("書き込みに失敗しました: {e:#}").into());
                            s.add_log(format!("upload: {e:#}"));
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
            let mut s = state.lock().unwrap();
            if s.activity != Activity::Idle {
                return;
            }
            s.activity = Activity::Capturing;
            s.selected = None;
            let slots = s.slots();
            let layer = s.layer;
            control.store(0, Ordering::SeqCst);
            ui.set_status(format!("レイヤー {} をキャプチャします。キーボード側もレイヤー {} にしておいてください。", layer + 1, layer + 1).into());
            refresh(&ui, &s, true);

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
                        post(&weak, &state, false, move |_, s| {
                            *s.slot(slot) = macro_text(&captured.macro_);
                            s.dirty = true;
                            s.add_log(format!("capture: {} = {}", slot.label(), macro_text(&captured.macro_)));
                            for warning in captured.warnings {
                                s.add_log(format!("  ⚠ {warning}"));
                            }
                        });
                    }
                    if let Some(model) = session.detected_model() {
                        post(&weak, &state, false, move |_, s| {
                            if s.model.is_none() {
                                s.model = Some(model);
                            }
                        });
                    }
                    Ok(true)
                })();

                post(&weak, &state, true, move |ui, s| {
                    s.activity = Activity::Idle;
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
            let mut s = state.lock().unwrap();
            let Some(slot) = s.selected else { return };
            if s.activity != Activity::Idle {
                return;
            }
            s.activity = Activity::Recording;
            control.store(0, Ordering::SeqCst);
            refresh(&ui, &s, false);

            let (weak, state, control, target) = (weak.clone(), state.clone(), control.clone(), target.clone());
            std::thread::spawn(move || {
                let result = CaptureSession::new(Source::OtherKeyboards(target), Duration::from_millis(600))
                    .and_then(|mut session| session.capture_action(false, &mut || poll_control(&control)));
                post(&weak, &state, true, move |ui, s| {
                    s.activity = Activity::Idle;
                    match result {
                        Ok(Some(captured)) => {
                            let Some(m) = captured.macro_ else { return };
                            let text = s.slot(slot);
                            *text = if append && matches!(parse_slot(text), Ok(Some(Macro::Keyboard(_)))) {
                                format!("{},{m}", text.trim())
                            } else {
                                m.to_string()
                            };
                            s.dirty = true;
                            for warning in captured.warnings {
                                s.add_log(format!("  ⚠ {warning}"));
                            }
                        }
                        Ok(None) => {}
                        Err(e) => ui.set_status(format!("キー入力を読み取れません: {e:#}").into()),
                    }
                });
            });
        }
    });

    ui.on_apply_layout({
        let (weak, state) = (weak.clone(), state.clone());
        move |rows, columns, knobs, layers| {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            s.resize(rows as u8, columns as u8, knobs as u8, layers as u8);
            s.dirty = true;
            refresh(&ui, &s, true);
        }
    });

    ui.on_model_changed({
        let state = state.clone();
        move |index| {
            let mut s = state.lock().unwrap();
            s.model = MODELS[index as usize];
            s.dirty = true;
        }
    });

    ui.on_set_layer({
        let (weak, state) = (weak.clone(), state.clone());
        move |layer| {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            s.layer = layer as usize;
            refresh(&ui, &s, true);
        }
    });

    ui.on_select({
        let (weak, state) = (weak.clone(), state.clone());
        move |kind, index, action| {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            if s.activity != Activity::Idle {
                return;
            }
            s.selected = Some(match kind {
                1 => SlotRef::Button(index as usize),
                _ => SlotRef::Knob(index as usize, action as usize),
            });
            refresh(&ui, &s, true);
        }
    });

    ui.on_editor_edited({
        let (weak, state) = (weak.clone(), state.clone());
        move |text| {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            let Some(slot) = s.selected else { return };
            *s.slot(slot) = text.to_string();
            s.dirty = true;
            refresh(&ui, &s, false);
        }
    });

    // Sets macro of selected slot from builder.
    let set_selected = {
        let (weak, state) = (weak.clone(), state.clone());
        move |result: Result<Macro, String>| {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            let Some(slot) = s.selected else { return };
            match result {
                Ok(m) => {
                    *s.slot(slot) = m.to_string();
                    s.dirty = true;
                    refresh(&ui, &s, true);
                }
                Err(e) => ui.set_status(e.into()),
            }
        }
    };

    ui.on_clear_slot({
        let (weak, state) = (weak.clone(), state.clone());
        move || {
            let ui = weak.unwrap();
            let mut s = state.lock().unwrap();
            let Some(slot) = s.selected else { return };
            s.slot(slot).clear();
            s.dirty = true;
            refresh(&ui, &s, true);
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

    ui.run().map_err(|e| anyhow!(e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(yaml: &str) -> Config {
        ch57x_keyboard_tool::load_config(yaml.as_bytes()).unwrap()
    }

    const YAML: &str = "
        model: ch57x-2
        orientation: normal
        rows: 1
        columns: 3
        knobs: 1
        layers:
          - buttons:
              - [\"ctrl\", null, \"shift\"]
            knobs:
              - ccw: \"previous\"
                press: \"click(left)\"
                cw: \"next\"
    ";

    #[test]
    fn config_round_trip() {
        let state = State::from_config(config(YAML), PathBuf::from("x.yaml"));
        assert_eq!(state.layers[0].buttons, ["ctrl", "", "shift"]);
        assert_eq!(state.layers[0].knobs[0], ["previous", "click(left)", "next"]);

        let yaml = state.to_config().unwrap().to_yaml("");
        let again = State::from_config(config(&yaml), PathBuf::from("x.yaml"));
        assert_eq!(again.layers[0].buttons, state.layers[0].buttons);
        assert_eq!(again.layers[0].knobs, state.layers[0].knobs);
    }

    #[test]
    fn invalid_slot_is_reported() {
        let mut state = State::from_config(config(YAML), PathBuf::from("x.yaml"));
        *state.slot(SlotRef::Button(1)) = "ctrl-nosuchkey".to_string();
        let err = state.to_config().unwrap_err();
        assert!(err.contains("ボタン 2"), "{err}");
    }

    #[test]
    fn model_limits_are_checked() {
        let mut state = State::from_config(config(YAML), PathBuf::from("x.yaml"));
        // ch57x-2 supports at most 5 keys in sequence.
        *state.slot(SlotRef::Button(1)) = "a,b,c,d,e,f".to_string();
        assert!(state.to_config().is_err());
    }

    #[test]
    fn resize_keeps_positions() {
        let mut state = State::from_config(config(YAML), PathBuf::from("x.yaml"));
        state.resize(2, 2, 2, 2);
        assert_eq!(state.layers.len(), 2);
        assert_eq!(state.layers[0].buttons, ["ctrl", "", "", ""]);
        assert_eq!(state.layers[0].knobs.len(), 2);
        assert_eq!(state.layers[0].knobs[0][0], "previous");
        state.resize(1, 3, 1, 1);
        assert_eq!(state.layers[0].buttons, ["ctrl", "", ""]);
        state.to_config().unwrap();
    }

    #[test]
    fn vertical_orientation_uses_transposed_grid() {
        let yaml = YAML.replace("orientation: normal", "orientation: clockwise")
            .replace("[\"ctrl\", null, \"shift\"]", "[\"ctrl\"]\n              - [null]\n              - [\"shift\"]");
        let state = State::from_config(config(&yaml), PathBuf::from("x.yaml"));
        assert_eq!(state.display_dims(), (3, 1));
        assert_eq!(state.layers[0].buttons, ["ctrl", "", "shift"]);
        state.to_config().unwrap();
    }
}
