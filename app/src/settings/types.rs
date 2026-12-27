use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct AppSettings {
    pub automatically_check_for_updates: bool,
    pub include_nightly_updates: bool,
    pub auto_load_last_show_file: bool,
    pub auto_save_sessions: bool,
    pub dim_window_when_unfocused: bool,
    pub keyboard_shortcuts: KeyboardShortcutSettings,
    pub time_display: TimeDisplayFormat,
    pub fader_override_sensitivity: u8,
    pub enable_extensive_diagnostics: bool,
    pub same_scene_recall_enabled: bool,
    pub same_scene_recall_threshold_ms: u64,
    pub asc_recall_interval_ms: u64,
}

/// @cc [owner:mixxorz,label:product] stable-settings-defaults
/// Missing or newly introduced persisted fields MUST default to conservative application behavior:
/// automatic loading/saving and extensive diagnostics off, 24-hour time, sensitivity 9,
/// same-scene recall on with a 500 ms threshold, ASC recall interval 0 ms, and Space/C for Go/Cue.
/// Automatic update checks MUST default on and experimental nightly updates off.
/// Automatic checks MUST NOT imply automatic download, installation, or restart.
impl Default for AppSettings {
    fn default() -> Self {
        Self {
            automatically_check_for_updates: true,
            include_nightly_updates: false,
            auto_load_last_show_file: false,
            auto_save_sessions: false,
            dim_window_when_unfocused: true,
            keyboard_shortcuts: KeyboardShortcutSettings::default(),
            time_display: TimeDisplayFormat::TwentyFourHour,
            fader_override_sensitivity: 9,
            enable_extensive_diagnostics: false,
            same_scene_recall_enabled: true,
            same_scene_recall_threshold_ms: 500,
            asc_recall_interval_ms: 0,
        }
    }
}

impl AppSettings {
    /// @cc [owner:mixxorz,label:data-integrity] normalize-settings-boundaries
    /// Normalization MUST clamp fader sensitivity to 1..=10, same-scene threshold to
    /// 0..=5000 ms, and ASC recall interval to 0..=10,000 ms; canonicalize supported key labels;
    /// uppercase single-scalar keys; and replace blank Go/Cue shortcuts with their respective
    /// defaults while preserving their modifiers only when the key remains valid.
    pub fn normalized(mut self) -> Self {
        self.fader_override_sensitivity = self.fader_override_sensitivity.clamp(1, 10);
        self.same_scene_recall_threshold_ms = self.same_scene_recall_threshold_ms.clamp(0, 5_000);
        self.asc_recall_interval_ms = self.asc_recall_interval_ms.clamp(0, 10_000);
        self.keyboard_shortcuts = self.keyboard_shortcuts.normalized();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct KeyboardShortcutSettings {
    #[serde(default = "KeyboardShortcut::go_default")]
    pub go: KeyboardShortcut,
    #[serde(default = "KeyboardShortcut::cue_default")]
    pub cue: KeyboardShortcut,
}

impl Default for KeyboardShortcutSettings {
    fn default() -> Self {
        Self {
            go: KeyboardShortcut::go_default(),
            cue: KeyboardShortcut::cue_default(),
        }
    }
}

impl KeyboardShortcutSettings {
    fn normalized(self) -> Self {
        Self {
            go: self.go.normalized_or(KeyboardShortcut::go_default()),
            cue: self.cue.normalized_or(KeyboardShortcut::cue_default()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct KeyboardShortcut {
    pub key: String,
    pub modifiers: KeyboardShortcutModifiers,
}

impl Default for KeyboardShortcut {
    fn default() -> Self {
        Self::go_default()
    }
}

impl KeyboardShortcut {
    fn go_default() -> Self {
        Self {
            key: "Space".to_string(),
            modifiers: KeyboardShortcutModifiers::default(),
        }
    }

    fn cue_default() -> Self {
        Self {
            key: "C".to_string(),
            modifiers: KeyboardShortcutModifiers::default(),
        }
    }

    fn normalized_or(mut self, fallback: Self) -> Self {
        match normalize_key(&self.key) {
            Some(key) => {
                self.key = key;
                self
            }
            None => fallback,
        }
    }
}

fn normalize_key(key: &str) -> Option<String> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    if key.chars().count() == 1 {
        return Some(key.to_uppercase());
    }

    let normalized = match key.to_ascii_lowercase().as_str() {
        "space" => "Space",
        "enter" => "Enter",
        "escape" => "Escape",
        "tab" => "Tab",
        "backspace" => "Backspace",
        "delete" => "Delete",
        "home" => "Home",
        "end" => "End",
        "pageup" => "PageUp",
        "pagedown" => "PageDown",
        "arrowup" => "ArrowUp",
        "arrowdown" => "ArrowDown",
        "arrowleft" => "ArrowLeft",
        "arrowright" => "ArrowRight",
        _ => return Some(key.to_string()),
    };
    Some(normalized.to_string())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
#[serde(default)]
pub struct KeyboardShortcutModifiers {
    pub shift: bool,
    pub control: bool,
    pub alt: bool,
    pub meta: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "camelCase")]
pub enum TimeDisplayFormat {
    TwelveHour,
    #[default]
    TwentyFourHour,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_settings_use_agreed_values() {
        let settings = AppSettings::default();

        assert!(settings.automatically_check_for_updates);
        assert!(!settings.include_nightly_updates);
        assert!(!settings.auto_load_last_show_file);
        assert!(!settings.auto_save_sessions);
        assert!(settings.dim_window_when_unfocused);
        assert_eq!(settings.keyboard_shortcuts.go.key, "Space");
        assert_eq!(settings.keyboard_shortcuts.cue.key, "C");
        assert_eq!(settings.time_display, TimeDisplayFormat::TwentyFourHour);
        assert_eq!(settings.fader_override_sensitivity, 9);
        assert!(!settings.enable_extensive_diagnostics);
        assert!(settings.same_scene_recall_enabled);
        assert_eq!(settings.same_scene_recall_threshold_ms, 500);
        assert_eq!(settings.asc_recall_interval_ms, 0);
        assert_eq!(settings.clone().normalized(), settings);
    }

    #[test]
    fn partial_settings_use_same_scene_defaults() {
        let settings: AppSettings = serde_json::from_str(r#"{"autoSaveSessions":true}"#)
            .expect("partial settings should deserialize");

        assert!(settings.same_scene_recall_enabled);
        assert_eq!(settings.same_scene_recall_threshold_ms, 500);
        assert_eq!(settings.asc_recall_interval_ms, 0);
    }

    #[test]
    fn updater_preferences_default_when_missing_and_round_trip_camel_case() {
        for json in [r#"{}"#, r#"{"autoSaveSessions":true}"#] {
            let settings: AppSettings = serde_json::from_str(json).unwrap();
            assert!(settings.automatically_check_for_updates);
            assert!(!settings.include_nightly_updates);
        }
        let settings: AppSettings = serde_json::from_str(
            r#"{"automaticallyCheckForUpdates":false,"includeNightlyUpdates":true}"#,
        )
        .unwrap();
        assert!(!settings.automatically_check_for_updates);
        assert!(settings.include_nightly_updates);
        let json = serde_json::to_value(&settings).unwrap();
        assert_eq!(json["automaticallyCheckForUpdates"], false);
        assert_eq!(json["includeNightlyUpdates"], true);
        assert_eq!(
            serde_json::from_value::<AppSettings>(json).unwrap(),
            settings
        );
    }

    #[test]
    fn asc_recall_interval_uses_camel_case_persistence() {
        let settings: AppSettings = serde_json::from_str(r#"{"ascRecallIntervalMs":1200}"#)
            .expect("ASC recall interval should deserialize");

        assert_eq!(settings.asc_recall_interval_ms, 1_200);
        assert_eq!(
            serde_json::to_value(settings).expect("settings should serialize")["ascRecallIntervalMs"],
            1_200
        );
    }

    #[test]
    fn normalization_clamps_same_scene_threshold() {
        let settings = AppSettings {
            same_scene_recall_threshold_ms: 9_999,
            ..Default::default()
        }
        .normalized();

        assert_eq!(settings.same_scene_recall_threshold_ms, 5_000);
    }

    #[test]
    fn normalization_clamps_asc_recall_interval() {
        let settings = AppSettings {
            asc_recall_interval_ms: 10_001,
            ..Default::default()
        }
        .normalized();

        assert_eq!(settings.asc_recall_interval_ms, 10_000);
    }

    #[test]
    fn normalization_clamps_sensitivity_and_trims_shortcuts() {
        let settings = AppSettings {
            fader_override_sensitivity: 99,
            keyboard_shortcuts: KeyboardShortcutSettings {
                go: KeyboardShortcut {
                    key: "  Enter  ".to_string(),
                    modifiers: KeyboardShortcutModifiers {
                        shift: true,
                        ..Default::default()
                    },
                },
                cue: KeyboardShortcut {
                    key: "   ".to_string(),
                    modifiers: KeyboardShortcutModifiers::default(),
                },
            },
            ..Default::default()
        }
        .normalized();

        assert_eq!(settings.fader_override_sensitivity, 10);
        assert_eq!(settings.keyboard_shortcuts.go.key, "Enter");
        assert_eq!(settings.keyboard_shortcuts.cue.key, "C");
    }

    #[test]
    fn normalization_clamps_sensitivity_to_minimum() {
        let settings = AppSettings {
            fader_override_sensitivity: 0,
            ..Default::default()
        }
        .normalized();

        assert_eq!(settings.fader_override_sensitivity, 1);
    }

    #[test]
    fn normalization_canonicalizes_shortcut_key_labels() {
        let named_keys = [
            ("space", "Space"),
            ("enter", "Enter"),
            ("escape", "Escape"),
            ("tab", "Tab"),
            ("backspace", "Backspace"),
            ("delete", "Delete"),
            ("home", "Home"),
            ("end", "End"),
            ("pageup", "PageUp"),
            ("pagedown", "PageDown"),
            ("arrowup", "ArrowUp"),
            ("arrowdown", "ArrowDown"),
            ("arrowleft", "ArrowLeft"),
            ("arrowright", "ArrowRight"),
        ];

        assert_eq!(normalize_key(" c "), Some("C".to_string()));
        for (input, expected) in named_keys {
            assert_eq!(
                normalize_key(&input.to_uppercase()),
                Some(expected.to_string())
            );
        }
        assert_eq!(
            normalize_key("  CustomKey  "),
            Some("CustomKey".to_string())
        );
        assert_eq!(normalize_key("   "), None);
    }

    #[test]
    fn normalization_uppercases_single_unicode_scalar_keys() {
        assert_eq!(normalize_key("é"), Some("É".to_string()));
        assert_eq!(normalize_key("ß"), Some("SS".to_string()));
    }

    #[test]
    fn partial_shortcut_settings_deserialize_with_agreed_defaults() {
        let settings: AppSettings =
            serde_json::from_str(r#"{"keyboardShortcuts":{"cue":{"key":"C"}}}"#)
                .expect("settings should deserialize");

        assert_eq!(settings.keyboard_shortcuts.go.key, "Space");
        assert_eq!(settings.keyboard_shortcuts.cue.key, "C");
        assert!(!settings.enable_extensive_diagnostics);
    }
}
