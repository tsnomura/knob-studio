//! Remembers files between runs (%APPDATA%\knob-studio\settings.txt).

use std::path::PathBuf;

#[derive(Debug, Default, Clone)]
pub struct Settings {
    pub mapping_path: Option<PathBuf>,
    pub ahk_rules_path: Option<PathBuf>,
}

fn file() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("knob-studio").join("settings.txt"))
}

impl Settings {
    pub fn load() -> Self {
        let mut settings = Self::default();
        let Some(text) = file().and_then(|f| std::fs::read_to_string(f).ok()) else { return settings };
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = Some(PathBuf::from(value.trim())).filter(|p| !p.as_os_str().is_empty());
            match key.trim() {
                "mapping" => settings.mapping_path = value,
                "ahk_rules" => settings.ahk_rules_path = value,
                _ => {}
            }
        }
        settings
    }

    pub fn save(&self) {
        let Some(file) = file() else { return };
        let path = |p: &Option<PathBuf>| p.as_ref().map(|p| p.display().to_string()).unwrap_or_default();
        let text = format!("mapping={}\nahk_rules={}\n", path(&self.mapping_path), path(&self.ahk_rules_path));
        if let Some(dir) = file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(file, text);
    }
}
