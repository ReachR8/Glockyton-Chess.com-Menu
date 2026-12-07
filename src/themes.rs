use crate::human::TempoPreset;
use crate::vision::resolve_writable_path;
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use std::fs;

pub const DEFAULT_PREFS_PATH: &str = "preferences.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreset {
    Emerald,
    Crimson,
    Cyber,
    RoyalGold,
    Frost,
    Custom,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 6] = [
        ThemePreset::Emerald,
        ThemePreset::Crimson,
        ThemePreset::Cyber,
        ThemePreset::RoyalGold,
        ThemePreset::Frost,
        ThemePreset::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemePreset::Emerald => "Emerald",
            ThemePreset::Crimson => "Crimson",
            ThemePreset::Cyber => "Cyber",
            ThemePreset::RoyalGold => "Royal Gold",
            ThemePreset::Frost => "Frost",
            ThemePreset::Custom => "Custom",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArrowShape {
    Classic,
    Sleek,
    Curved,
    Bold,
    Minimal,
}

impl ArrowShape {
    pub const ALL: [ArrowShape; 5] = [
        ArrowShape::Classic,
        ArrowShape::Sleek,
        ArrowShape::Curved,
        ArrowShape::Bold,
        ArrowShape::Minimal,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ArrowShape::Classic => "Classic",
            ArrowShape::Sleek => "Sleek",
            ArrowShape::Curved => "Curved",
            ArrowShape::Bold => "Bold",
            ArrowShape::Minimal => "Minimal",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HighlightStyle {
    FillAndBorder,
    CornerBrackets,
    Ring,
    SubtleTint,
    None,
}

impl HighlightStyle {
    pub const ALL: [HighlightStyle; 5] = [
        HighlightStyle::FillAndBorder,
        HighlightStyle::CornerBrackets,
        HighlightStyle::Ring,
        HighlightStyle::SubtleTint,
        HighlightStyle::None,
    ];

    pub fn label(self) -> &'static str {
        match self {
            HighlightStyle::FillAndBorder => "Fill+Border",
            HighlightStyle::CornerBrackets => "Corners",
            HighlightStyle::Ring => "Ring",
            HighlightStyle::SubtleTint => "Tint",
            HighlightStyle::None => "None",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub primary: Color32,
    pub secondary: Color32,
    pub highlight: Color32,
    pub accent: Color32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppPreferences {
    pub elo: u16,
    pub movetime_ms: u16,
    pub human_play: bool,
    pub smart_timing: bool,
    pub blunder_protection: bool,
    pub tempo: TempoPreset,
    pub explain_mode: bool,
    pub move_ratings_enabled: bool,
    pub show_eval_bar: bool,
    pub show_multi_arrows: bool,
    pub theme_preset: ThemePreset,
    pub custom_primary: [u8; 4],
    pub custom_secondary: [u8; 4],
    pub custom_highlight: [u8; 4],
    pub arrow_shape: ArrowShape,
    pub highlight_style: HighlightStyle,
    pub effect_glow: bool,
    pub effect_pulse: bool,
    pub effect_shadow: bool,
}

impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            elo: 1500,
            movetime_ms: 50,
            human_play: false,
            smart_timing: false,
            blunder_protection: true,
            tempo: TempoPreset::Natural,
            explain_mode: true,
            move_ratings_enabled: true,
            show_eval_bar: true,
            show_multi_arrows: false,
            theme_preset: ThemePreset::Emerald,
            custom_primary: [46, 204, 113, 225],
            custom_secondary: [56, 189, 248, 150],
            custom_highlight: [46, 204, 113, 60],
            arrow_shape: ArrowShape::Classic,
            highlight_style: HighlightStyle::FillAndBorder,
            effect_glow: true,
            effect_pulse: false,
            effect_shadow: true,
        }
    }
}

impl AppPreferences {
    pub fn load() -> Self {
        let path = resolve_writable_path(DEFAULT_PREFS_PATH);
        fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str::<Self>(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let path = resolve_writable_path(DEFAULT_PREFS_PATH);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn active_palette(&self) -> ThemePalette {
        match self.theme_preset {
            ThemePreset::Emerald => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(46, 204, 113, 228),
                secondary: Color32::from_rgba_unmultiplied(56, 189, 248, 145),
                highlight: Color32::from_rgba_unmultiplied(46, 204, 113, 55),
                accent: Color32::from_rgb(180, 255, 210),
            },
            ThemePreset::Crimson => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(239, 68, 68, 232),
                secondary: Color32::from_rgba_unmultiplied(251, 146, 60, 150),
                highlight: Color32::from_rgba_unmultiplied(239, 68, 68, 62),
                accent: Color32::from_rgb(254, 202, 202),
            },
            ThemePreset::Cyber => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(6, 182, 212, 232),
                secondary: Color32::from_rgba_unmultiplied(192, 132, 252, 150),
                highlight: Color32::from_rgba_unmultiplied(6, 182, 212, 60),
                accent: Color32::from_rgb(165, 243, 252),
            },
            ThemePreset::RoyalGold => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(245, 158, 11, 232),
                secondary: Color32::from_rgba_unmultiplied(253, 224, 71, 145),
                highlight: Color32::from_rgba_unmultiplied(245, 158, 11, 60),
                accent: Color32::from_rgb(254, 240, 138),
            },
            ThemePreset::Frost => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(226, 232, 240, 232),
                secondary: Color32::from_rgba_unmultiplied(147, 197, 253, 150),
                highlight: Color32::from_rgba_unmultiplied(186, 230, 253, 60),
                accent: Color32::WHITE,
            },
            ThemePreset::Custom => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(
                    self.custom_primary[0],
                    self.custom_primary[1],
                    self.custom_primary[2],
                    self.custom_primary[3],
                ),
                secondary: Color32::from_rgba_unmultiplied(
                    self.custom_secondary[0],
                    self.custom_secondary[1],
                    self.custom_secondary[2],
                    self.custom_secondary[3],
                ),
                highlight: Color32::from_rgba_unmultiplied(
                    self.custom_highlight[0],
                    self.custom_highlight[1],
                    self.custom_highlight[2],
                    self.custom_highlight[3],
                ),
                accent: Color32::WHITE,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_preferences_roundtrip_and_presets() {
        let mut prefs = AppPreferences::default();
        prefs.theme_preset = ThemePreset::Crimson;
        prefs.arrow_shape = ArrowShape::Curved;
        prefs.highlight_style = HighlightStyle::CornerBrackets;
        let json = serde_json::to_string(&prefs).unwrap();
        let parsed: AppPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.theme_preset, ThemePreset::Crimson);
        assert_eq!(parsed.arrow_shape, ArrowShape::Curved);
        assert_eq!(parsed.highlight_style, HighlightStyle::CornerBrackets);

        for preset in ThemePreset::ALL {
            prefs.theme_preset = preset;
            let pal = prefs.active_palette();
            assert!(pal.primary.a() > 0);
        }
    }
}
