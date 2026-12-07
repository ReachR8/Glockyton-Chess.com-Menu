use crate::vision::{PlayerColor, resolve_writable_path};
use serde::{Deserialize, Serialize};
use std::fs;

pub const DEFAULT_OPENING_PREFS_PATH: &str = "opening_prefs.json";
pub const OPENING_NONE_ID: &str = "none";
pub const DEFAULT_WHITE_OPENING_ID: &str = OPENING_NONE_ID;
pub const DEFAULT_BLACK_OPENING_ID: &str = "caro_kann";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpeningSide {
    White,
    Black,
    Both,
}

impl OpeningSide {
    pub fn matches_color(self, color: PlayerColor) -> bool {
        match (self, color) {
            (OpeningSide::Both, _) => true,
            (OpeningSide::White, PlayerColor::White) => true,
            (OpeningSide::Black, PlayerColor::Black) => true,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuntimeOpening {
    pub id: String,
    pub name: String,
    pub eco: String,
    pub side: OpeningSide,
    pub line: String,
    pub tags: String,
    pub book: Vec<(String, String)>,
}

pub fn engine_best_opening() -> RuntimeOpening {
    RuntimeOpening {
        id: OPENING_NONE_ID.to_string(),
        name: "Engine Best (No Book)".to_string(),
        eco: "ANY".to_string(),
        side: OpeningSide::Both,
        line: "Let Stockfish pick every move".to_string(),
        tags: "default off disable stockfish engine pure".to_string(),
        book: Vec::new(),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpeningPrefs {
    #[serde(default = "default_white_opening")]
    pub white_opening_id: String,
    #[serde(default = "default_black_opening")]
    pub black_opening_id: String,
}

fn default_white_opening() -> String {
    DEFAULT_WHITE_OPENING_ID.to_string()
}

fn default_black_opening() -> String {
    DEFAULT_BLACK_OPENING_ID.to_string()
}

impl Default for OpeningPrefs {
    fn default() -> Self {
        Self {
            white_opening_id: default_white_opening(),
            black_opening_id: default_black_opening(),
        }
    }
}

impl OpeningPrefs {
    pub fn load() -> Self {
        let path = resolve_writable_path(DEFAULT_OPENING_PREFS_PATH);
        let Ok(content) = fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = resolve_writable_path(DEFAULT_OPENING_PREFS_PATH);
        crate::storage::replace(path, &serde_json::to_vec_pretty(self)?)
    }

    pub fn id_for(&self, color: PlayerColor) -> &str {
        match color {
            PlayerColor::White => &self.white_opening_id,
            PlayerColor::Black => &self.black_opening_id,
        }
    }

    pub fn set_for(&mut self, color: PlayerColor, id: &str) {
        match color {
            PlayerColor::White => self.white_opening_id = id.to_string(),
            PlayerColor::Black => self.black_opening_id = id.to_string(),
        }
    }
}

pub fn find_opening<'a>(
    openings: &'a [RuntimeOpening],
    id: &str,
) -> Option<&'a RuntimeOpening> {
    openings.iter().find(|o| o.id == id)
}

pub fn search_openings<'a>(
    openings: &'a [RuntimeOpening],
    query: &str,
    side_filter: Option<PlayerColor>,
) -> Vec<&'a RuntimeOpening> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    openings
        .iter()
        .filter(|o| {
            if let Some(color) = side_filter {
                if !o.side.matches_color(color) {
                    return false;
                }
            }
            if terms.is_empty() {
                return true;
            }
            let side_str = match o.side {
                OpeningSide::White => "w white",
                OpeningSide::Black => "b black",
                OpeningSide::Both => "any",
            };
            let haystack = format!("{} {} {} {} {}", o.name, o.eco, o.line, o.tags, side_str)
                .to_ascii_lowercase();
            terms.iter().all(|t| haystack.contains(t.as_str()))
        })
        .collect()
}

pub fn book_move_for_opening<'a>(
    openings: &'a [RuntimeOpening],
    opening_id: &str,
    fen: &str,
    player_color: PlayerColor,
) -> Option<&'a str> {
    let spec = find_opening(openings, opening_id)?;
    if !spec.side.matches_color(player_color) {
        return None;
    }
    let placement = fen.split_whitespace().next().unwrap_or(fen);
    spec.book
        .iter()
        .find(|(pos, _)| pos == placement)
        .map(|(_, mv)| mv.as_str())
        .filter(|mv| crate::explain::is_legal_uci_move_in_fen(fen, mv))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_openings() -> Vec<RuntimeOpening> {
        vec![
            engine_best_opening(),
            RuntimeOpening {
                id: "caro_kann".into(),
                name: "Caro-Kann Defense".into(),
                eco: "B12".into(),
                side: OpeningSide::Black,
                line: "1. e4 c6 2. d4 d5".into(),
                tags: "black solid".into(),
                book: vec![(
                    "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR".into(),
                    "c7c6".into(),
                )],
            },
            RuntimeOpening {
                id: "italian".into(),
                name: "Italian Game".into(),
                eco: "C50".into(),
                side: OpeningSide::White,
                line: "1. e4 e5 2. Nf3 Nc6 3. Bc4".into(),
                tags: "white tactical".into(),
                book: vec![(
                    "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR".into(),
                    "e2e4".into(),
                )],
            },
        ]
    }

    #[test]
    fn test_search_openings_matches_name_eco_and_color() {
        let list = sample_openings();
        let res = search_openings(&list, "caro", Some(PlayerColor::Black));
        assert!(res.iter().any(|o| o.id == "caro_kann"));

        let res_white = search_openings(&list, "caro", Some(PlayerColor::White));
        assert!(!res_white.iter().any(|o| o.id == "caro_kann"));

        let res_eco = search_openings(&list, "C50", None);
        assert_eq!(res_eco.len(), 1);
        assert_eq!(res_eco[0].id, "italian");
    }

    #[test]
    fn test_book_lookup_respects_side_and_position() {
        let list = sample_openings();
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        assert_eq!(
            book_move_for_opening(&list, "caro_kann", after_e4, PlayerColor::Black),
            Some("c7c6")
        );
        assert_eq!(
            book_move_for_opening(&list, "caro_kann", after_e4, PlayerColor::White),
            None
        );

        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(
            book_move_for_opening(&list, "italian", start, PlayerColor::White),
            Some("e2e4")
        );
        assert_eq!(
            book_move_for_opening(&list, OPENING_NONE_ID, start, PlayerColor::White),
            None
        );

        let castle_book = vec![RuntimeOpening {
            id: "castle_line".into(),
            name: "Castle Line".into(),
            eco: "C50".into(),
            side: OpeningSide::White,
            line: "O-O".into(),
            tags: "".into(),
            book: vec![(
                "r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R".into(),
                "e1g1".into(),
            )],
        }];
        let legal_fen =
            "r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4";
        let lost_rights_fen =
            "r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w - - 6 5";
        assert_eq!(
            book_move_for_opening(&castle_book, "castle_line", legal_fen, PlayerColor::White),
            Some("e1g1")
        );
        assert_eq!(
            book_move_for_opening(
                &castle_book,
                "castle_line",
                lost_rights_fen,
                PlayerColor::White
            ),
            None
        );
    }
}
