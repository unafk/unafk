//! The little the window remembers between runs: its size and the picture
//! quality. One small JSON file; a missing or broken one means the defaults.

use std::path::PathBuf;

pub struct Settings {
    /// The window's size in points.
    pub w: f32,
    pub h: f32,
    /// The name of the picture preset.
    pub preset: String,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { w: 1100.0, h: 700.0, preset: String::new() }
    }
}

/// `~/.config/unafk/client.json` on Linux, beside the host's settings;
/// `%APPDATA%\unafk-client\client.json` on Windows.
fn file() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(windows)]
    let folder = var("APPDATA").map(|d| d.join("unafk-client"));
    #[cfg(not(windows))]
    let folder = var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config"))).map(|d| d.join("unafk"));
    folder.map(|d| d.join("client.json"))
}

impl Settings {
    fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return s };
        let size = |key: &str| v.get(key).and_then(serde_json::Value::as_f64).map(|n| n as f32).filter(|n| (200.0..=20000.0).contains(n));
        if let (Some(w), Some(h)) = (size("w"), size("h")) {
            (s.w, s.h) = (w, h);
        }
        if let Some(p) = v.get("preset").and_then(serde_json::Value::as_str) {
            s.preset = p.to_string();
        }
        s
    }

    fn text(&self) -> String {
        serde_json::json!({"w": self.w.round(), "h": self.h.round(), "preset": self.preset}).to_string()
    }

    pub fn load() -> Settings {
        match file().and_then(|f| std::fs::read_to_string(f).ok()) {
            Some(text) => Settings::parse(&text),
            None => Settings::default(),
        }
    }

    /// Does nothing when the size is not known, and says nothing when the
    /// file cannot be written: the next start just uses the defaults.
    pub fn save(&self) {
        if self.w < 200.0 || self.h < 200.0 {
            return;
        }
        let Some(file) = file() else { return };
        if let Some(folder) = file.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        let _ = std::fs::write(file, self.text());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let s = Settings::parse(&Settings { w: 1280.4, h: 800.0, preset: "Light · 720p 30".into() }.text());
        assert_eq!((s.w, s.h, s.preset.as_str()), (1280.0, 800.0, "Light · 720p 30"));
    }

    #[test]
    fn broken_files_mean_defaults() {
        for text in ["", "not json", "{\"w\":5,\"h\":900}", "{\"w\":\"wide\"}"] {
            let s = Settings::parse(text);
            assert_eq!((s.w, s.h), (1100.0, 700.0), "{text}");
        }
    }
}
