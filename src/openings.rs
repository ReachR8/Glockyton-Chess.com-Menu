use crate::vision::{PlayerColor, resolve_writable_path};
use serde::{Deserialize, Serialize};
use std::fs;

pub const DEFAULT_OPENING_PREFS_PATH: &str = "opening_prefs.json";
pub const OPENING_NONE_ID: &str = "none";
pub const DEFAULT_WHITE_OPENING_ID: &str = OPENING_NONE_ID;
pub const DEFAULT_BLACK_OPENING_ID: &str = "caro_kann";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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

    pub fn label(self) -> &'static str {
        match self {
            OpeningSide::White => "W",
            OpeningSide::Black => "B",
            OpeningSide::Both => "Any",
        }
    }
}

pub struct OpeningSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub eco: &'static str,
    pub side: OpeningSide,
    pub line: &'static str,
    pub tags: &'static str,
    pub book: &'static [(&'static str, &'static str)],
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
        let mut prefs: Self = serde_json::from_str(&content).unwrap_or_default();
        if find_opening(&prefs.white_opening_id).is_none() {
            prefs.white_opening_id = default_white_opening();
        }
        if find_opening(&prefs.black_opening_id).is_none() {
            prefs.black_opening_id = default_black_opening();
        }
        prefs
    }

    pub fn save(&self) {
        let path = resolve_writable_path(DEFAULT_OPENING_PREFS_PATH);
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn id_for(&self, color: PlayerColor) -> &str {
        match color {
            PlayerColor::White => &self.white_opening_id,
            PlayerColor::Black => &self.black_opening_id,
        }
    }

    pub fn set_for(&mut self, color: PlayerColor, id: &str) {
        let val = if find_opening(id).is_some() {
            id.to_string()
        } else {
            OPENING_NONE_ID.to_string()
        };
        match color {
            PlayerColor::White => self.white_opening_id = val,
            PlayerColor::Black => self.black_opening_id = val,
        }
    }
}

pub fn find_opening(id: &str) -> Option<&'static OpeningSpec> {
    OPENINGS.iter().find(|o| o.id == id)
}

pub fn search_openings(query: &str, side_filter: Option<PlayerColor>) -> Vec<&'static OpeningSpec> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    OPENINGS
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
            let haystack = format!(
                "{} {} {} {} {}",
                o.name, o.eco, o.line, o.tags, o.side.label()
            )
            .to_ascii_lowercase();
            terms.iter().all(|t| haystack.contains(t.as_str()))
        })
        .collect()
}

pub fn book_move_for_opening(
    opening_id: &str,
    fen: &str,
    player_color: PlayerColor,
) -> Option<&'static str> {
    let spec = find_opening(opening_id)?;
    if !spec.side.matches_color(player_color) {
        return None;
    }
    let placement = fen.split_whitespace().next().unwrap_or(fen);
    spec.book
        .iter()
        .find(|(pos, _)| *pos == placement)
        .map(|(_, mv)| *mv)
}

pub const OPENINGS: &[OpeningSpec] = &[
    OpeningSpec {
        id: OPENING_NONE_ID,
        name: "Engine Best (No Book)",
        eco: "ANY",
        side: OpeningSide::Both,
        line: "Let Stockfish pick every move",
        tags: "default off disable stockfish engine pure",
        book: &[],
    },
    // --- White Openings ---
    OpeningSpec {
        id: "italian",
        name: "Italian Game",
        eco: "C50",
        side: OpeningSide::White,
        line: "1. e4 e5 2. Nf3 Nc6 3. Bc4",
        tags: "white e4 classic giuoco piano tactical open",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "e2e4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR", "g1f3"),
            ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R", "f1c4"),
            ("r1bqk1nr/pppp1ppp/2n5/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R", "c2c3"),
            ("r1bqkb1r/pppp1ppp/2n2n2/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R", "d2d3"),
            ("r1bqk1nr/ppppbppp/2n5/4p3/2B1P3/5N2/PPPP1PPP/RNBQK2R", "d2d4"),
        ],
    },
    OpeningSpec {
        id: "ruy_lopez",
        name: "Ruy Lopez (Spanish)",
        eco: "C60",
        side: OpeningSide::White,
        line: "1. e4 e5 2. Nf3 Nc6 3. Bb5",
        tags: "white e4 spanish classic positional",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "e2e4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR", "g1f3"),
            ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R", "f1b5"),
            ("r1bqkbnr/1ppp1ppp/p1n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R", "b5a4"),
            ("r1bqkb1r/1ppp1ppp/p1n2n2/4p3/B3P3/5N2/PPPP1PPP/RNBQK2R", "e1g1"),
            ("r1bqkb1r/pppp1ppp/2n2n2/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R", "e1g1"),
        ],
    },
    OpeningSpec {
        id: "scotch",
        name: "Scotch Game",
        eco: "C44",
        side: OpeningSide::White,
        line: "1. e4 e5 2. Nf3 Nc6 3. d4",
        tags: "white e4 open tactical center",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "e2e4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR", "g1f3"),
            ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R", "d2d4"),
            ("r1bqkbnr/pppp1ppp/2n5/8/3pP3/5N2/PPP2PPP/RNBQKB1R", "f3d4"),
        ],
    },
    OpeningSpec {
        id: "vienna",
        name: "Vienna Game",
        eco: "C25",
        side: OpeningSide::White,
        line: "1. e4 e5 2. Nc3",
        tags: "white e4 aggressive attacking",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "e2e4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR", "b1c3"),
            ("rnbqkb1r/pppp1ppp/5n2/4p3/4P3/2N5/PPPP1PPP/R1BQKBNR", "f1c4"),
            ("r1bqkbnr/pppp1ppp/2n5/4p3/4P3/2N5/PPPP1PPP/R1BQKBNR", "f1c4"),
            ("rnbqk1nr/pppp1ppp/8/2b1p3/4P3/2N5/PPPP1PPP/R1BQKBNR", "g1f3"),
        ],
    },
    OpeningSpec {
        id: "kings_gambit",
        name: "King's Gambit",
        eco: "C30",
        side: OpeningSide::White,
        line: "1. e4 e5 2. f4",
        tags: "white e4 gambit aggressive sharp attacking",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "e2e4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR", "f2f4"),
            ("rnbqkbnr/pppp1ppp/8/8/4Pp2/8/PPPP2PP/RNBQKBNR", "g1f3"),
            ("rnbqk1nr/pppp1ppp/8/2b1p3/4PP2/8/PPPP2PP/RNBQKBNR", "g1f3"),
            ("rnbqkbnr/ppp2ppp/8/3pp3/4PP2/8/PPPP2PP/RNBQKBNR", "e4d5"),
        ],
    },
    OpeningSpec {
        id: "london",
        name: "London System",
        eco: "D02",
        side: OpeningSide::White,
        line: "1. d4 d5 2. Bf4",
        tags: "white d4 system solid setup pyramid",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "d2d4"),
            ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR", "c1f4"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR", "c1f4"),
            ("rnbqkbnr/pppp1ppp/4p3/8/3P4/8/PPP1PPPP/RNBQKBNR", "c1f4"),
            ("rnbqkb1r/ppp1pppp/5n2/3p4/3P1B2/8/PPP1PPPP/RN1QKBNR", "e2e3"),
            ("rnbqkbnr/pp2pppp/8/2pp4/3P1B2/8/PPP1PPPP/RN1QKBNR", "e2e3"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/3P1B2/8/PPP1PPPP/RN1QKBNR", "e2e3"),
            ("rnbqkb1r/pppppp1p/5np1/8/3P1B2/8/PPP1PPPP/RN1QKBNR", "e2e3"),
        ],
    },
    OpeningSpec {
        id: "jobava_london",
        name: "Jobava London",
        eco: "D00",
        side: OpeningSide::White,
        line: "1. d4 d5 2. Nc3 Nf6 3. Bf4",
        tags: "white d4 nc3 aggressive system",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "d2d4"),
            ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR", "b1c3"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR", "b1c3"),
            ("rnbqkb1r/ppp1pppp/5n2/3p4/3P4/2N5/PPP1PPPP/R1BQKBNR", "c1f4"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/3P4/2N5/PPP1PPPP/R1BQKBNR", "c1f4"),
        ],
    },
    OpeningSpec {
        id: "queens_gambit",
        name: "Queen's Gambit",
        eco: "D06",
        side: OpeningSide::White,
        line: "1. d4 d5 2. c4",
        tags: "white d4 classic positional gambit",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "d2d4"),
            ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR", "c2c4"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR", "c2c4"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/2PP4/8/PP2PPPP/RNBQKBNR", "b1c3"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/2PP4/8/PP2PPPP/RNBQKBNR", "g1f3"),
            ("rnbqkbnr/ppp1pppp/8/8/2pP4/8/PP2PPPP/RNBQKBNR", "e2e3"),
        ],
    },
    OpeningSpec {
        id: "catalan",
        name: "Catalan Opening",
        eco: "E00",
        side: OpeningSide::White,
        line: "1. d4 Nf6 2. c4 e6 3. g3",
        tags: "white d4 fianchetto positional",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "d2d4"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR", "c2c4"),
            ("rnbqkbnr/ppp1pppp/8/3p4/3P4/8/PPP1PPPP/RNBQKBNR", "c2c4"),
            ("rnbqkb1r/pppp1ppp/4pn2/8/2PP4/8/PP2PPPP/RNBQKBNR", "g2g3"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/2PP4/8/PP2PPPP/RNBQKBNR", "g2g3"),
            ("rnbqkb1r/ppp2ppp/4pn2/3p4/2PP4/6P1/PP2PP1P/RNBQKBNR", "f1g2"),
        ],
    },
    OpeningSpec {
        id: "english",
        name: "English Opening",
        eco: "A10",
        side: OpeningSide::White,
        line: "1. c4",
        tags: "white flank c4 positional",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "c2c4"),
            ("rnbqkbnr/pppp1ppp/8/4p3/2P5/8/PP1PPPPP/RNBQKBNR", "b1c3"),
            ("rnbqkbnr/pp1ppppp/8/2p5/2P5/8/PP1PPPPP/RNBQKBNR", "b1c3"),
            ("rnbqkb1r/pppppppp/5n2/8/2P5/8/PP1PPPPP/RNBQKBNR", "b1c3"),
            ("rnbqkbnr/pppp1ppp/4p3/8/2P5/8/PP1PPPPP/RNBQKBNR", "b1c3"),
        ],
    },
    OpeningSpec {
        id: "trompowsky",
        name: "Trompowsky Attack",
        eco: "A45",
        side: OpeningSide::White,
        line: "1. d4 Nf6 2. Bg5",
        tags: "white d4 offbeat sharp",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "d2d4"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/8/PPP1PPPP/RNBQKBNR", "c1g5"),
            ("rnbqkb1r/pppppppp/8/6B1/3Pn3/8/PPP1PPPP/RN1QKBNR", "g5f4"),
            ("rnbqkb1r/pppp1ppp/4pn2/6B1/3P4/8/PPP1PPPP/RN1QKBNR", "e2e4"),
            ("rnbqkb1r/ppp1pppp/5n2/3p2B1/3P4/8/PPP1PPPP/RN1QKBNR", "e2e3"),
        ],
    },
    OpeningSpec {
        id: "reti",
        name: "Reti Opening",
        eco: "A04",
        side: OpeningSide::White,
        line: "1. Nf3 d5 2. c4",
        tags: "white nf3 hypermodern flank",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "g1f3"),
            ("rnbqkbnr/ppp1pppp/8/3p4/8/5N2/PPPPPPPP/RNBQKB1R", "c2c4"),
            ("rnbqkb1r/pppppppp/5n2/8/8/5N2/PPPPPPPP/RNBQKB1R", "c2c4"),
            ("rnbqkbnr/pp1ppppp/8/2p5/8/5N2/PPPPPPPP/RNBQKB1R", "c2c4"),
        ],
    },
    OpeningSpec {
        id: "bird",
        name: "Bird's Opening",
        eco: "A02",
        side: OpeningSide::White,
        line: "1. f4",
        tags: "white f4 flank dutch reversed",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR", "f2f4"),
            ("rnbqkbnr/ppp1pppp/8/3p4/5P2/8/PPPPP1PP/RNBQKBNR", "g1f3"),
            ("rnbqkbnr/pppp1ppp/8/4p3/5P2/8/PPPPP1PP/RNBQKBNR", "f4e5"),
        ],
    },
    // --- Black Openings ---
    OpeningSpec {
        id: DEFAULT_BLACK_OPENING_ID,
        name: "Caro-Kann Defense",
        eco: "B12",
        side: OpeningSide::Black,
        line: "1. e4 c6 2. d4 d5",
        tags: "black e4 c6 solid positional default",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "c7c6"),
            ("rnbqkbnr/pp1ppppp/2p5/8/3PP3/8/PPP2PPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/pp1ppppp/2p5/8/4P3/2N5/PPPP1PPP/R1BQKBNR", "d7d5"),
            ("rnbqkbnr/pp1ppppp/2p5/8/4P3/5N2/PPPP1PPP/RNBQKB1R", "d7d5"),
            ("rnbqkbnr/pp1ppppp/2p5/8/2P1P3/8/PP1P1PPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/pp2pppp/2p5/3pP3/3P4/8/PPP2PPP/RNBQKBNR", "c8f5"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/3PP3/2N5/PPP2PPP/R1BQKBNR", "d5e4"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/3PP3/8/PPPN1PPP/R1BQKBNR", "d5e4"),
            ("rnbqkbnr/pp2pppp/2p5/3P4/3P4/8/PPP2PPP/RNBQKBNR", "c6d5"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/3PP3/5P2/PPP3PP/RNBQKBNR", "d5e4"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/4P3/2N2N2/PPPP1PPP/R1BQKB1R", "c8g4"),
            ("rn1qkbnr/pp2pppp/2p5/3pPb2/3P4/5N2/PPP2PPP/RNBQKB1R", "e7e6"),
            ("rnbqkbnr/pp2pppp/2p5/8/3PN3/8/PPP2PPP/R1BQKBNR", "c8f5"),
        ],
    },
    OpeningSpec {
        id: "sicilian_najdorf",
        name: "Sicilian Najdorf",
        eco: "B90",
        side: OpeningSide::Black,
        line: "1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 5. Nc3 a6",
        tags: "black e4 c5 sharp tactical counterattack",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "c7c5"),
            ("rnbqkbnr/pp1ppppp/8/2p5/4P3/5N2/PPPP1PPP/RNBQKB1R", "d7d6"),
            ("rnbqkbnr/pp1ppppp/8/2p5/4P3/2N5/PPPP1PPP/R1BQKBNR", "b8c6"),
            ("rnbqkbnr/pp1ppppp/8/2p5/4P3/2P5/PP1P1PPP/RNBQKBNR", "g8f6"),
            ("rnbqkbnr/pp2pppp/3p4/2p5/3PP3/5N2/PPP2PPP/RNBQKB1R", "c5d4"),
            ("rnbqkbnr/pp2pppp/3p4/8/3NP3/8/PPP2PPP/RNBQKB1R", "g8f6"),
            ("rnbqkb1r/pp2pppp/3p1n2/8/3NP3/2N5/PPP2PPP/R1BQKB1R", "a7a6"),
        ],
    },
    OpeningSpec {
        id: "sicilian_dragon",
        name: "Sicilian Dragon",
        eco: "B70",
        side: OpeningSide::Black,
        line: "1. e4 c5 2. Nf3 d6 3. d4 cxd4 4. Nxd4 Nf6 5. Nc3 g6",
        tags: "black e4 c5 fianchetto sharp attacking",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "c7c5"),
            ("rnbqkbnr/pp1ppppp/8/2p5/4P3/5N2/PPPP1PPP/RNBQKB1R", "d7d6"),
            ("rnbqkbnr/pp2pppp/3p4/2p5/3PP3/5N2/PPP2PPP/RNBQKB1R", "c5d4"),
            ("rnbqkbnr/pp2pppp/3p4/8/3NP3/8/PPP2PPP/RNBQKB1R", "g8f6"),
            ("rnbqkb1r/pp2pppp/3p1n2/8/3NP3/2N5/PPP2PPP/R1BQKB1R", "g7g6"),
        ],
    },
    OpeningSpec {
        id: "french",
        name: "French Defense",
        eco: "C00",
        side: OpeningSide::Black,
        line: "1. e4 e6 2. d4 d5",
        tags: "black e4 e6 solid counterattack winawer",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "e7e6"),
            ("rnbqkbnr/pppp1ppp/4p3/8/3PP3/8/PPP2PPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/pppp1ppp/4p3/8/4P3/5N2/PPPP1PPP/RNBQKB1R", "d7d5"),
            ("rnbqkbnr/ppp2ppp/4p3/3pP3/3P4/8/PPP2PPP/RNBQKBNR", "c7c5"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/3PP3/2N5/PPP2PPP/R1BQKBNR", "f8b4"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/3PP3/8/PPPN1PPP/R1BQKBNR", "c7c5"),
            ("rnbqkbnr/ppp2ppp/4p3/3P4/3P4/8/PPP2PPP/RNBQKBNR", "e6d5"),
        ],
    },
    OpeningSpec {
        id: "scandinavian",
        name: "Scandinavian Defense",
        eco: "B01",
        side: OpeningSide::Black,
        line: "1. e4 d5 2. exd5 Qxd5",
        tags: "black e4 d5 queen active",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/ppp1pppp/8/3P4/8/8/PPPP1PPP/RNBQKBNR", "d8d5"),
            ("rnb1kbnr/ppp1pppp/8/3q4/8/2N5/PPPP1PPP/R1BQKBNR", "d5a5"),
        ],
    },
    OpeningSpec {
        id: "petroff",
        name: "Petroff Defense",
        eco: "C42",
        side: OpeningSide::Black,
        line: "1. e4 e5 2. Nf3 Nf6",
        tags: "black e4 e5 symmetrical solid drawish",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "e7e5"),
            ("rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R", "g8f6"),
            ("rnbqkb1r/pppp1ppp/5n2/4N3/4P3/8/PPPP1PPP/RNBQKB1R", "d7d6"),
            ("rnbqkb1r/pppp1ppp/5n2/4p3/4P3/2N2N2/PPPP1PPP/R1BQKB1R", "b8c6"),
        ],
    },
    OpeningSpec {
        id: "pirc",
        name: "Pirc Defense",
        eco: "B07",
        side: OpeningSide::Black,
        line: "1. e4 d6 2. d4 Nf6 3. Nc3 g6",
        tags: "black e4 d6 hypermodern fianchetto",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "d7d6"),
            ("rnbqkbnr/ppp1pppp/3p4/8/3PP3/8/PPP2PPP/RNBQKBNR", "g8f6"),
            ("rnbqkb1r/ppp1pppp/3p1n2/8/3PP3/2N5/PPP2PPP/R1BQKBNR", "g7g6"),
        ],
    },
    OpeningSpec {
        id: "alekhine",
        name: "Alekhine's Defense",
        eco: "B02",
        side: OpeningSide::Black,
        line: "1. e4 Nf6 2. e5 Nd5",
        tags: "black e4 nf6 hypermodern provoking",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR", "g8f6"),
            ("rnbqkb1r/pppppppp/5n2/4P3/8/8/PPPP1PPP/RNBQKBNR", "f6d5"),
            ("rnbqkb1r/pppppppp/5n2/8/4P3/2N5/PPPP1PPP/R1BQKBNR", "d7d5"),
        ],
    },
    OpeningSpec {
        id: "kings_indian",
        name: "King's Indian Defense",
        eco: "E60",
        side: OpeningSide::Black,
        line: "1. d4 Nf6 2. c4 g6 3. Nc3 Bg7",
        tags: "black d4 kid fianchetto dynamic attacking",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR", "g8f6"),
            ("rnbqkb1r/pppppppp/5n2/8/2PP4/8/PP2PPPP/RNBQKBNR", "g7g6"),
            ("rnbqkb1r/pppppppp/5n2/8/3P4/5N2/PPP1PPPP/RNBQKB1R", "g7g6"),
            ("rnbqkb1r/pppppppp/5n2/8/3P1B2/8/PPP1PPPP/RN1QKBNR", "g7g6"),
            ("rnbqkb1r/pppppp1p/5np1/8/2PP4/2N5/PP2PPPP/R1BQKBNR", "f8g7"),
            ("rnbqk2r/ppppppbp/5np1/8/2PPP3/2N5/PP3PPP/R1BQKBNR", "d7d6"),
        ],
    },
    OpeningSpec {
        id: "slav",
        name: "Slav Defense",
        eco: "D10",
        side: OpeningSide::Black,
        line: "1. d4 d5 2. c4 c6",
        tags: "black d4 c6 solid queens gambit",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/ppp1pppp/8/3p4/2PP4/8/PP2PPPP/RNBQKBNR", "c7c6"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/2PP4/5N2/PP2PPPP/RNBQKB1R", "g8f6"),
            ("rnbqkbnr/pp2pppp/2p5/3p4/2PP4/2N5/PP2PPPP/R1BQKBNR", "g8f6"),
            ("rnbqkbnr/pp2pppp/2p5/3P4/3P4/8/PP2PPPP/RNBQKBNR", "c6d5"),
        ],
    },
    OpeningSpec {
        id: "qgd",
        name: "Queen's Gambit Declined",
        eco: "D30",
        side: OpeningSide::Black,
        line: "1. d4 d5 2. c4 e6",
        tags: "black d4 e6 classical solid qgd",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR", "d7d5"),
            ("rnbqkbnr/ppp1pppp/8/3p4/2PP4/8/PP2PPPP/RNBQKBNR", "e7e6"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/2PP4/2N5/PP2PPPP/R1BQKBNR", "g8f6"),
            ("rnbqkbnr/ppp2ppp/4p3/3p4/2PP4/5N2/PP2PPPP/RNBQKB1R", "g8f6"),
        ],
    },
    OpeningSpec {
        id: "nimzo_indian",
        name: "Nimzo-Indian Defense",
        eco: "E20",
        side: OpeningSide::Black,
        line: "1. d4 Nf6 2. c4 e6 3. Nc3 Bb4",
        tags: "black d4 nf6 positional dynamic",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR", "g8f6"),
            ("rnbqkb1r/pppppppp/5n2/8/2PP4/8/PP2PPPP/RNBQKBNR", "e7e6"),
            ("rnbqkb1r/pppp1ppp/4pn2/8/2PP4/2N5/PP2PPPP/R1BQKBNR", "f8b4"),
        ],
    },
    OpeningSpec {
        id: "dutch",
        name: "Dutch Defense",
        eco: "A80",
        side: OpeningSide::Black,
        line: "1. d4 f5",
        tags: "black d4 f5 unbalanced leningrad stonewall",
        book: &[
            ("rnbqkbnr/pppppppp/8/8/3P4/8/PPP1PPPP/RNBQKBNR", "f7f5"),
            ("rnbqkbnr/ppppp1pp/8/5p2/2PP4/8/PP2PPPP/RNBQKBNR", "g8f6"),
            ("rnbqkbnr/ppppp1pp/8/5p2/3P4/6P1/PPP1PP1P/RNBQKBNR", "g8f6"),
            ("rnbqkbnr/ppppp1pp/8/5p2/3P4/5N2/PPP1PPPP/RNBQKB1R", "g8f6"),
        ],
    },
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyzer::parse_board;
    use std::collections::HashSet;

    fn square_idx(sq: &str) -> (usize, usize) {
        let b = sq.as_bytes();
        let col = (b[0] - b'a') as usize;
        let row = (b'8' - b[1]) as usize;
        (row, col)
    }

    #[test]
    fn test_all_openings_valid_fens_and_moves() {
        let mut ids = HashSet::new();
        for spec in OPENINGS {
            assert!(ids.insert(spec.id), "duplicate opening id {}", spec.id);
            let player_color = match spec.side {
                OpeningSide::White => Some(PlayerColor::White),
                OpeningSide::Black => Some(PlayerColor::Black),
                OpeningSide::Both => None,
            };

            for &(placement, uci) in spec.book {
                let board = parse_board(placement)
                    .unwrap_or_else(|| panic!("{}: invalid FEN placement {}", spec.id, placement));
                assert_eq!(uci.len(), 4, "{}: invalid UCI {}", spec.id, uci);
                let (fr, fc) = square_idx(&uci[0..2]);
                let (tr, tc) = square_idx(&uci[2..4]);
                let piece = board[fr][fc].unwrap_or_else(|| {
                    panic!("{}: no piece at {} in {}", spec.id, &uci[0..2], placement)
                });
                if let Some(color) = player_color {
                    let is_white = piece.is_ascii_uppercase();
                    assert_eq!(
                        is_white,
                        color == PlayerColor::White,
                        "{}: wrong color piece '{}' at {} for {:?}",
                        spec.id,
                        piece,
                        &uci[0..2],
                        color
                    );
                    if let Some(dest) = board[tr][tc] {
                        assert_ne!(
                            dest.is_ascii_uppercase(),
                            is_white,
                            "{}: capture own piece at {}",
                            spec.id,
                            &uci[2..4]
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn test_search_openings_matches_name_eco_and_color() {
        let res = search_openings("caro", Some(PlayerColor::Black));
        assert!(res.iter().any(|o| o.id == "caro_kann"));

        let res_white = search_openings("caro", Some(PlayerColor::White));
        assert!(!res_white.iter().any(|o| o.id == "caro_kann"));

        let res_eco = search_openings("C50", None);
        assert_eq!(res_eco.len(), 1);
        assert_eq!(res_eco[0].id, "italian");

        let res_gambit = search_openings("gambit", Some(PlayerColor::White));
        assert!(res_gambit.iter().any(|o| o.id == "kings_gambit"));
        assert!(res_gambit.iter().any(|o| o.id == "queens_gambit"));
    }

    #[test]
    fn test_book_lookup_respects_side_and_position() {
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        assert_eq!(
            book_move_for_opening("caro_kann", after_e4, PlayerColor::Black),
            Some("c7c6")
        );
        assert_eq!(
            book_move_for_opening("caro_kann", after_e4, PlayerColor::White),
            None
        );

        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(
            book_move_for_opening("london", start, PlayerColor::White),
            Some("d2d4")
        );
        assert_eq!(
            book_move_for_opening(OPENING_NONE_ID, start, PlayerColor::White),
            None
        );
    }
}
