//! Key mapping document being edited.

use std::path::PathBuf;
use std::str::FromStr;

use ch57x_keyboard_tool::config::{Config, KeyboardModel, Knob, Layer, Orientation};
use ch57x_keyboard_tool::device;
use ch57x_keyboard_tool::keyboard::Macro;

pub const KNOB_ACTIONS: [&str; 3] = ["左回し", "押す", "右回し"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotRef {
    /// Button index in display order.
    Button(usize),
    /// Knob index and action (ccw, press, cw).
    Knob(usize, usize),
}

impl SlotRef {
    pub fn label(self) -> String {
        match self {
            SlotRef::Button(i) => format!("ボタン {}", i + 1),
            SlotRef::Knob(k, a) => format!("ノブ{} {}", k + 1, KNOB_ACTIONS[a]),
        }
    }

    pub fn is_rotation(self) -> bool {
        matches!(self, SlotRef::Knob(_, 0 | 2))
    }
}

/// Layer with macros as text, so invalid input can be kept while editing.
#[derive(Debug, Clone, Default)]
pub struct LayerText {
    /// Display order: rows as written in config.
    pub buttons: Vec<String>,
    pub knobs: Vec<[String; 3]>,
}

impl LayerText {
    pub fn slots(&self) -> impl Iterator<Item = (SlotRef, &String)> {
        self.buttons.iter().enumerate().map(|(i, t)| (SlotRef::Button(i), t))
            .chain(self.knobs.iter().enumerate().flat_map(|(k, texts)| {
                texts.iter().enumerate().map(move |(a, t)| (SlotRef::Knob(k, a), t))
            }))
    }
}

pub fn macro_text(m: &Option<Macro>) -> String {
    m.as_ref().map_or(String::new(), |m| m.to_string())
}

pub fn parse_slot(text: &str) -> Result<Option<Macro>, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Macro::from_str(text).map(Some).map_err(|e| format!("解釈できません: {}", e.input))
}

pub struct Keymap {
    pub path: Option<PathBuf>,
    pub model: Option<KeyboardModel>,
    pub orientation: Orientation,
    pub rows: u8,
    pub columns: u8,
    pub knobs: u8,
    pub layers: Vec<LayerText>,
    pub layer: usize,
    pub dirty: bool,
}

impl Keymap {
    pub fn new() -> Self {
        let mut keymap = Self {
            path: None,
            model: Some(KeyboardModel::Ch57x_2),
            orientation: Orientation::Normal,
            rows: 0,
            columns: 0,
            knobs: 0,
            layers: vec![],
            layer: 0,
            dirty: false,
        };
        keymap.resize(1, 3, 1, 1);
        keymap
    }

    /// Rows and columns as buttons are drawn.
    pub fn display_dims(&self) -> (usize, usize) {
        if self.orientation.is_horizontal() {
            (self.rows as usize, self.columns as usize)
        } else {
            (self.columns as usize, self.rows as usize)
        }
    }

    pub fn resize(&mut self, rows: u8, columns: u8, knobs: u8, layers: u8) {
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
    }

    pub fn from_config(config: Config, path: PathBuf) -> Self {
        let mut keymap = Self::new();
        keymap.path = Some(path);
        keymap.model = config.model;
        keymap.orientation = config.orientation;
        keymap.rows = config.rows;
        keymap.columns = config.columns;
        keymap.knobs = config.knobs;
        keymap.layers = config.layers.iter().map(|layer| LayerText {
            buttons: layer.buttons.iter().flatten().map(macro_text).collect(),
            knobs: layer.knobs.iter().map(|k| [macro_text(&k.ccw), macro_text(&k.press), macro_text(&k.cw)]).collect(),
        }).collect();
        if keymap.layers.is_empty() {
            keymap.layers.push(LayerText::default());
        }
        // Make shape consistent even if config is broken.
        keymap.resize(config.rows, config.columns, config.knobs, keymap.layers.len() as u8);
        keymap
    }

    pub fn from_ini(data: &crate::ahk::KeymapData) -> Self {
        let mut keymap = Self::new();
        keymap.path = None;
        keymap.model = data.model.as_deref().and_then(|s| s.parse::<KeyboardModel>().ok());
        keymap.orientation = match data.orientation.to_ascii_lowercase().as_str() {
            "upsidedown" => Orientation::UpsideDown,
            "clockwise" => Orientation::Clockwise,
            "counterclockwise" => Orientation::CounterClockwise,
            _ => Orientation::Normal,
        };
        keymap.layers = data.layers.iter().map(|l| LayerText {
            buttons: l.buttons.clone(),
            knobs: l.knobs.clone(),
        }).collect();
        if keymap.layers.is_empty() {
            keymap.layers.push(LayerText::default());
        }
        let rows = data.rows.max(1);
        let cols = data.columns.max(1);
        let layers = keymap.layers.len().max(1) as u8;
        keymap.resize(rows, cols, data.knobs, layers);
        keymap.dirty = false;
        keymap
    }

    pub fn to_ini(&self) -> crate::ahk::KeymapData {
        crate::ahk::KeymapData {
            model: self.model.map(|m| m.to_string()),
            orientation: self.orientation.as_str().to_string(),
            rows: self.rows,
            columns: self.columns,
            knobs: self.knobs,
            layers: self.layers.iter().map(|l| crate::ahk::KeymapLayerData {
                buttons: l.buttons.clone(),
                knobs: l.knobs.clone(),
            }).collect(),
        }
    }

    pub fn to_config(&self) -> Result<Config, String> {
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

    pub fn slot(&mut self, slot: SlotRef) -> &mut String {
        let layer = &mut self.layers[self.layer];
        match slot {
            SlotRef::Button(i) => &mut layer.buttons[i],
            SlotRef::Knob(k, a) => &mut layer.knobs[k][a],
        }
    }

    pub fn slot_text(&self, slot: SlotRef) -> &str {
        let layer = &self.layers[self.layer];
        match slot {
            SlotRef::Button(i) => &layer.buttons[i],
            SlotRef::Knob(k, a) => &layer.knobs[k][a],
        }
    }

    /// All slots of current layer, in capture order.
    pub fn slots(&self) -> Vec<SlotRef> {
        self.layers[self.layer].slots().map(|(slot, _)| slot).collect()
    }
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
        let keymap = Keymap::from_config(config(YAML), PathBuf::from("x.yaml"));
        assert_eq!(keymap.layers[0].buttons, ["ctrl", "", "shift"]);
        assert_eq!(keymap.layers[0].knobs[0], ["previous", "click(left)", "next"]);

        let yaml = keymap.to_config().unwrap().to_yaml("");
        let again = Keymap::from_config(config(&yaml), PathBuf::from("x.yaml"));
        assert_eq!(again.layers[0].buttons, keymap.layers[0].buttons);
        assert_eq!(again.layers[0].knobs, keymap.layers[0].knobs);
    }

    #[test]
    fn invalid_slot_is_reported() {
        let mut keymap = Keymap::from_config(config(YAML), PathBuf::from("x.yaml"));
        *keymap.slot(SlotRef::Button(1)) = "ctrl-nosuchkey".to_string();
        let err = keymap.to_config().unwrap_err();
        assert!(err.contains("ボタン 2"), "{err}");
    }

    #[test]
    fn model_limits_are_checked() {
        let mut keymap = Keymap::from_config(config(YAML), PathBuf::from("x.yaml"));
        // ch57x-2 supports at most 5 keys in sequence.
        *keymap.slot(SlotRef::Button(1)) = "a,b,c,d,e,f".to_string();
        assert!(keymap.to_config().is_err());
    }

    #[test]
    fn resize_keeps_positions() {
        let mut keymap = Keymap::from_config(config(YAML), PathBuf::from("x.yaml"));
        keymap.resize(2, 2, 2, 2);
        assert_eq!(keymap.layers.len(), 2);
        assert_eq!(keymap.layers[0].buttons, ["ctrl", "", "", ""]);
        assert_eq!(keymap.layers[0].knobs.len(), 2);
        assert_eq!(keymap.layers[0].knobs[0][0], "previous");
        keymap.resize(1, 3, 1, 1);
        assert_eq!(keymap.layers[0].buttons, ["ctrl", "", ""]);
        keymap.to_config().unwrap();
    }

    #[test]
    fn vertical_orientation_uses_transposed_grid() {
        let yaml = YAML.replace("orientation: normal", "orientation: clockwise")
            .replace("[\"ctrl\", null, \"shift\"]", "[\"ctrl\"]\n              - [null]\n              - [\"shift\"]");
        let keymap = Keymap::from_config(config(&yaml), PathBuf::from("x.yaml"));
        assert_eq!(keymap.display_dims(), (3, 1));
        assert_eq!(keymap.layers[0].buttons, ["ctrl", "", "shift"]);
        keymap.to_config().unwrap();
    }

    #[test]
    fn ini_round_trip() {
        let mut keymap = Keymap::from_config(config(YAML), PathBuf::from("x.yaml"));
        keymap.orientation = Orientation::Clockwise;
        keymap.resize(1, 3, 1, 2);
        *keymap.slot(SlotRef::Button(1)) = "a,b".to_string();
        keymap.layers[1].buttons = vec!["f13".into(), "".into(), "f15".into()];
        keymap.layers[1].knobs = vec![["previous".into(), "stop".into(), "next".into()]];

        let data = keymap.to_ini();
        let again = Keymap::from_ini(&data);
        assert_eq!(again.model, keymap.model);
        assert_eq!(again.orientation, keymap.orientation);
        assert_eq!((again.rows, again.columns, again.knobs), (keymap.rows, keymap.columns, keymap.knobs));
        assert_eq!(again.layers.len(), 2);
        assert_eq!(again.layers[0].buttons, ["ctrl", "a,b", "shift"]);
        assert_eq!(again.layers[0].knobs[0], ["previous", "click(left)", "next"]);
        assert_eq!(again.layers[1].buttons, ["f13", "", "f15"]);
        assert_eq!(again.layers[1].knobs[0], ["previous", "stop", "next"]);
        assert!(!again.dirty);
        assert!(again.path.is_none());
    }
}
