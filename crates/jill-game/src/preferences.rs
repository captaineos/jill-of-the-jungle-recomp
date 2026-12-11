//! Persistent port-only preferences: display, audio filter and pad bindings.
//!
//! Stored as `settings.json` in the state root (`JILL_STATE_DIR`
//! or `%APPDATA%\Jill of the Jungle Recomp`), next to, never inside, the per-episode save
//! folders. Invincibility is deliberately not persisted, so every launch
//! starts at ordinary difficulty.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use crate::controller::Bindings;

/// Settings file name inside the state root.
const FILE_NAME: &str = "settings.json";

/// Saved user preferences.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Preferences {
    /// Frame mode: 0 Classic, 1 Smooth 60, 2 Smooth 120.
    pub(crate) frame_rate: u8,
    /// Expanded 16:9 gameplay.
    pub(crate) widescreen: bool,
    /// 75% view zoom (off = original 100%).
    pub(crate) view_zoom: bool,
    /// Picture: 0 VGA, 1 EGA, 2 CGA.
    pub(crate) video_mode: u8,
    /// Display filter: 0 off, 1 VGA scanlines (forces integer scaling), 2 aperture grille, 3 slot mask, 4 shadow mask.
    pub(crate) display_filter: u8,
    /// The user's own integer-scaling choice, restored when scanlines go off.
    pub(crate) integer_scaling: bool,
    /// FM cymbal filter.
    pub(crate) soft_cymbals: bool,
    /// Borderless fullscreen.
    pub(crate) fullscreen: bool,
    /// Controller bindings.
    pub(crate) bindings: Bindings,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            frame_rate: 2,
            widescreen: true,
            view_zoom: false,
            video_mode: 0,
            display_filter: 0,
            integer_scaling: false,
            soft_cymbals: true,
            fullscreen: false,
            bindings: Bindings::default(),
        }
    }
}

impl Preferences {
    /// Settings file location.
    fn path() -> Option<PathBuf> {
        crate::saves::state_base().map(|root| root.join(FILE_NAME))
    }

    /// Loads saved preferences, or defaults when absent or unreadable.
    pub(crate) fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map_or_else(Self::default, |text| Self::from_json(&text))
    }

    /// Parses preferences; missing or malformed fields keep defaults.
    pub(crate) fn from_json(text: &str) -> Self {
        let mut prefs = Self::default();
        let Ok(Value::Object(map)) = serde_json::from_str::<Value>(text) else {
            return prefs;
        };
        let flag = |key: &str, default: bool| map.get(key).and_then(Value::as_bool).unwrap_or(default);
        prefs.frame_rate = map
            .get("frame_rate")
            .and_then(Value::as_u64)
            .filter(|mode| *mode <= 2)
            .map_or(prefs.frame_rate, |mode| mode as u8);
        prefs.widescreen = flag("widescreen", prefs.widescreen);
        prefs.view_zoom = flag("view_zoom", prefs.view_zoom);
        prefs.video_mode = map.get("video_mode").and_then(Value::as_u64).filter(|m| *m <= 2).map_or(prefs.video_mode, |m| m as u8);
        // Older files have only the "scanlines" flag (VGA scanlines).
        prefs.display_filter = match map.get("display_filter").and_then(Value::as_u64) {
            // 2-4 were the removed CRT masks; they become dark scanlines.
            Some(f) => f.min(2) as u8,
            None => u8::from(flag("scanlines", false)),
        };
        prefs.integer_scaling = flag("integer_scaling", prefs.integer_scaling);
        prefs.soft_cymbals = flag("soft_cymbals", prefs.soft_cymbals);
        prefs.fullscreen = flag("fullscreen", prefs.fullscreen);
        if let Some(Value::Object(bindings)) = map.get("pad_bindings") {
            prefs.bindings = Bindings::from_pairs(
                bindings
                    .iter()
                    .filter_map(|(action, button)| Some((action.as_str(), button.as_str()?))),
            );
        }
        prefs
    }

    /// Serializes preferences.
    pub(crate) fn to_json(&self) -> String {
        let bindings: Map<String, Value> = self
            .bindings
            .to_pairs()
            .into_iter()
            .map(|(action, button)| (action.to_owned(), Value::from(button)))
            .collect();
        let value = json!({
            "frame_rate": self.frame_rate,
            "widescreen": self.widescreen,
            "view_zoom": self.view_zoom,
            "video_mode": self.video_mode,
            "display_filter": self.display_filter,
            "integer_scaling": self.integer_scaling,
            "soft_cymbals": self.soft_cymbals,
            "fullscreen": self.fullscreen,
            "pad_bindings": bindings,
        });
        serde_json::to_string_pretty(&value).unwrap_or_default()
    }

    /// Writes preferences atomically; failures are logged and ignored.
    pub(crate) fn save(&self) {
        let Some(path) = Self::path() else { return };
        let result = (|| {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension("json.tmp");
            std::fs::write(&tmp, self.to_json())?;
            std::fs::rename(&tmp, &path)
        })();
        if let Err(error) = result {
            eprintln!("could not save settings ({error})");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Round trip keeps every field; junk input yields defaults.
    #[test]
    fn preferences_round_trip_and_tolerate_bad_input() {
        let prefs = Preferences {
            frame_rate: 0,
            widescreen: false,
            view_zoom: true,
            video_mode: 2,
            display_filter: 2,
            integer_scaling: false,
            soft_cymbals: false,
            fullscreen: true,
            bindings: Bindings::from_pairs([("jump", "west")]),
        };
        assert_eq!(Preferences::from_json(&prefs.to_json()), prefs);
        assert_eq!(Preferences::from_json("not json"), Preferences::default());
        assert_eq!(
            Preferences::from_json(r#"{"frame_rate": 9, "scanlines": "yes"}"#),
            Preferences::default()
        );
    }
}
