use crate::human::TempoPreset;
use crate::vision::resolve_writable_path;
use eframe::egui::Color32;
use serde::{Deserialize, Serialize};
use std::fs;

pub const DEFAULT_PREFS_PATH: &str = "preferences.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemePreset {
    #[serde(alias = "Frost")]
    Nord,
    #[serde(alias = "Crimson")]
    Dracula,
    Catppuccin,
    #[serde(alias = "Cyber")]
    TokyoNight,
    #[serde(alias = "RoyalGold")]
    Gruvbox,
    #[serde(alias = "Emerald")]
    Custom,
}

impl ThemePreset {
    pub const ALL: [ThemePreset; 6] = [
        ThemePreset::Nord,
        ThemePreset::Dracula,
        ThemePreset::Catppuccin,
        ThemePreset::TokyoNight,
        ThemePreset::Gruvbox,
        ThemePreset::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemePreset::Nord => "Nord",
            ThemePreset::Dracula => "Dracula",
            ThemePreset::Catppuccin => "Catppuccin",
            ThemePreset::TokyoNight => "Tokyo Night",
            ThemePreset::Gruvbox => "Gruvbox",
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
            ArrowShape::Minimal => "Min",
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
            HighlightStyle::FillAndBorder => "Fill",
            HighlightStyle::CornerBrackets => "Corners",
            HighlightStyle::Ring => "Ring",
            HighlightStyle::SubtleTint => "Tint",
            HighlightStyle::None => "Off",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ThemePalette {
    pub primary: Color32,
    pub secondary: Color32,
    pub highlight: Color32,
    pub accent: Color32,
    pub bg_base: Color32,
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
            theme_preset: ThemePreset::Nord,
            custom_primary: [136, 192, 208, 232],
            custom_secondary: [129, 161, 193, 155],
            custom_highlight: [136, 192, 208, 60],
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

    pub fn save(&self) -> std::io::Result<()> {
        let path = resolve_writable_path(DEFAULT_PREFS_PATH);
        crate::storage::replace(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn active_palette(&self) -> ThemePalette {
        match self.theme_preset {
            ThemePreset::Nord => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(136, 192, 208, 232),   // Nord8 Frost Cyan
                secondary: Color32::from_rgba_unmultiplied(129, 161, 193, 155), // Nord9 Frost Blue
                highlight: Color32::from_rgba_unmultiplied(136, 192, 208, 58),
                accent: Color32::from_rgb(216, 222, 233),                       // Nord4 Snow Storm
                bg_base: Color32::from_rgb(28, 33, 43),                         // Polar Night
            },
            ThemePreset::Dracula => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(189, 147, 249, 232),   // Dracula Purple
                secondary: Color32::from_rgba_unmultiplied(255, 121, 198, 155), // Dracula Pink
                highlight: Color32::from_rgba_unmultiplied(189, 147, 249, 58),
                accent: Color32::from_rgb(248, 248, 242),                       // Foreground
                bg_base: Color32::from_rgb(24, 25, 36),                         // Dracula Dark
            },
            ThemePreset::Catppuccin => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(203, 166, 247, 232),   // Mocha Mauve
                secondary: Color32::from_rgba_unmultiplied(148, 226, 213, 155), // Mocha Teal
                highlight: Color32::from_rgba_unmultiplied(203, 166, 247, 58),
                accent: Color32::from_rgb(245, 224, 220),                       // Rosewater
                bg_base: Color32::from_rgb(24, 24, 37),                         // Mocha Mantle
            },
            ThemePreset::TokyoNight => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(122, 162, 247, 232),   // Tokyo Blue
                secondary: Color32::from_rgba_unmultiplied(125, 207, 255, 155), // Tokyo Cyan
                highlight: Color32::from_rgba_unmultiplied(122, 162, 247, 58),
                accent: Color32::from_rgb(192, 202, 245),                       // Tokyo FG
                bg_base: Color32::from_rgb(22, 22, 34),                         // Night Storm
            },
            ThemePreset::Gruvbox => ThemePalette {
                primary: Color32::from_rgba_unmultiplied(254, 128, 25, 232),    // Gruvbox Orange
                secondary: Color32::from_rgba_unmultiplied(184, 187, 38, 155),  // Gruvbox Green
                highlight: Color32::from_rgba_unmultiplied(250, 189, 47, 58),   // Gruvbox Yellow
                accent: Color32::from_rgb(251, 241, 199),                       // Gruvbox Light
                bg_base: Color32::from_rgb(29, 32, 33),                         // Gruvbox Hard Dark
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
                bg_base: Color32::from_rgb(18, 20, 26),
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
        prefs.theme_preset = ThemePreset::Dracula;
        prefs.arrow_shape = ArrowShape::Curved;
        prefs.highlight_style = HighlightStyle::CornerBrackets;
        let json = serde_json::to_string(&prefs).unwrap();
        let parsed: AppPreferences = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.theme_preset, ThemePreset::Dracula);
        assert_eq!(parsed.arrow_shape, ArrowShape::Curved);
        assert_eq!(parsed.highlight_style, HighlightStyle::CornerBrackets);

        for preset in ThemePreset::ALL {
            prefs.theme_preset = preset;
            let pal = prefs.active_palette();
            assert!(pal.primary.a() > 0);
        }

        // Half-transparent custom color saved via to_srgba_unmultiplied() should roundtrip without darkening
        let selected = Color32::from_rgba_unmultiplied(200, 120, 80, 128);
        prefs.theme_preset = ThemePreset::Custom;
        prefs.custom_highlight = selected.to_srgba_unmultiplied();
        let reopened = prefs.active_palette().highlight;
        assert_eq!(reopened, selected);
        assert!(prefs.custom_highlight[0].abs_diff(200) <= 1);
        assert_eq!(prefs.custom_highlight[3], 128);
    }
}
