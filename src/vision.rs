use image::imageops::{self, FilterType};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use xcap::Monitor;

pub const DEFAULT_CONFIG_PATH: &str = "config.json";
pub const DEFAULT_TEMPLATES_DIR: &str = "./assets/templates";
const TEMPLATE_SIZE: u32 = 64;
const MATCH_SIZE: usize = 32;
const BG_TOLERANCE: u16 = 34;

/// Side the user is playing from (determines board orientation on screen).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PlayerColor {
    White,
    Black,
}

impl PlayerColor {
    pub fn fen_char(self) -> char {
        match self {
            PlayerColor::White => 'w',
            PlayerColor::Black => 'b',
        }
    }
}

/// Screen bounding box of the 8x8 chessboard in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BoardRegion {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Persisted vision configuration saved to `config.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VisionConfig {
    pub board_region: BoardRegion,
    pub player_color: PlayerColor,
}

impl VisionConfig {
    /// Loads configuration from `config.json` (or a custom path).
    pub fn load<P: AsRef<Path>>(path: P) -> Result<Self, Box<dyn Error>> {
        let content = fs::read_to_string(path)?;
        let config = serde_json::from_str(&content)?;
        Ok(config)
    }

    /// Saves configuration as pretty-printed JSON.
    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<(), Box<dyn Error>> {
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }

    /// Interactive CLI prompt to configure the board bounding box and player color,
    /// then saves the result to `path`.
    pub fn configure_interactive<P: AsRef<Path>>(path: P) -> Result<Self, Box<dyn Error>> {
        let x: i32 = prompt_parse("Board top-left X (pixels): ")?;
        let y: i32 = prompt_parse("Board top-left Y (pixels): ")?;
        let width: u32 = prompt_parse("Board width (pixels): ")?;
        let height: u32 = prompt_parse("Board height (pixels): ")?;

        let color_str = prompt_line("Playing as (white/black): ")?.to_lowercase();
        let player_color = match color_str.as_str() {
            "white" | "w" => PlayerColor::White,
            "black" | "b" => PlayerColor::Black,
            other => {
                return Err(format!("invalid player color '{}'; expected 'white' or 'black'", other).into());
            }
        };

        let config = Self {
            board_region: BoardRegion {
                x,
                y,
                width,
                height,
            },
            player_color,
        };
        config.save(path)?;
        Ok(config)
    }
}

fn prompt_line(prompt: &str) -> io::Result<String> {
    print!("{}", prompt);
    io::stdout().flush()?;
    let mut input = String::new();
    io::stdin().read_line(&mut input)?;
    Ok(input.trim().to_string())
}

fn prompt_parse<T: std::str::FromStr>(prompt: &str) -> Result<T, Box<dyn Error>>
where
    T::Err: Error + 'static,
{
    let raw = prompt_line(prompt)?;
    Ok(raw.parse::<T>()?)
}

/// All 14 visual square classes: 12 piece types plus empty light/dark squares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SquareLabel {
    WhitePawn,
    WhiteKnight,
    WhiteBishop,
    WhiteRook,
    WhiteQueen,
    WhiteKing,
    BlackPawn,
    BlackKnight,
    BlackBishop,
    BlackRook,
    BlackQueen,
    BlackKing,
    EmptyLight,
    EmptyDark,
}

impl SquareLabel {
    pub const ALL: [SquareLabel; 14] = [
        SquareLabel::WhitePawn,
        SquareLabel::WhiteKnight,
        SquareLabel::WhiteBishop,
        SquareLabel::WhiteRook,
        SquareLabel::WhiteQueen,
        SquareLabel::WhiteKing,
        SquareLabel::BlackPawn,
        SquareLabel::BlackKnight,
        SquareLabel::BlackBishop,
        SquareLabel::BlackRook,
        SquareLabel::BlackQueen,
        SquareLabel::BlackKing,
        SquareLabel::EmptyLight,
        SquareLabel::EmptyDark,
    ];

    /// Filename stem used inside `./assets/templates/`.
    pub fn template_name(self) -> &'static str {
        match self {
            SquareLabel::WhitePawn => "wP",
            SquareLabel::WhiteKnight => "wN",
            SquareLabel::WhiteBishop => "wB",
            SquareLabel::WhiteRook => "wR",
            SquareLabel::WhiteQueen => "wQ",
            SquareLabel::WhiteKing => "wK",
            SquareLabel::BlackPawn => "bP",
            SquareLabel::BlackKnight => "bN",
            SquareLabel::BlackBishop => "bB",
            SquareLabel::BlackRook => "bR",
            SquareLabel::BlackQueen => "bQ",
            SquareLabel::BlackKing => "bK",
            SquareLabel::EmptyLight => "empty_light",
            SquareLabel::EmptyDark => "empty_dark",
        }
    }

    /// FEN piece character, or `None` for empty squares.
    pub fn fen_char(self) -> Option<char> {
        match self {
            SquareLabel::WhitePawn => Some('P'),
            SquareLabel::WhiteKnight => Some('N'),
            SquareLabel::WhiteBishop => Some('B'),
            SquareLabel::WhiteRook => Some('R'),
            SquareLabel::WhiteQueen => Some('Q'),
            SquareLabel::WhiteKing => Some('K'),
            SquareLabel::BlackPawn => Some('p'),
            SquareLabel::BlackKnight => Some('n'),
            SquareLabel::BlackBishop => Some('b'),
            SquareLabel::BlackRook => Some('r'),
            SquareLabel::BlackQueen => Some('q'),
            SquareLabel::BlackKing => Some('k'),
            SquareLabel::EmptyLight | SquareLabel::EmptyDark => None,
        }
    }
}

/// Captures the configured screen bounding box using `xcap`.
pub fn capture_board_region(region: &BoardRegion) -> Result<RgbaImage, Box<dyn Error>> {
    if region.width == 0 || region.height == 0 {
        return Err("board region width and height must be greater than zero".into());
    }

    let monitor = Monitor::from_point(region.x, region.y)?;
    let mon_x = monitor.x()?;
    let mon_y = monitor.y()?;

    let local_x = u32::try_from(region.x - mon_x)
        .map_err(|_| "board region x is outside the target monitor bounds")?;
    let local_y = u32::try_from(region.y - mon_y)
        .map_err(|_| "board region y is outside the target monitor bounds")?;

    let captured = monitor.capture_region(local_x, local_y, region.width, region.height)?;
    Ok(captured)
}

/// Divides a captured chessboard image into an 8x8 grid of square images (`[row][col]`).
pub fn slice_into_squares(board_img: &RgbaImage) -> [[RgbaImage; 8]; 8] {
    let total_w = board_img.width();
    let total_h = board_img.height();

    std::array::from_fn(|row| {
        let y0 = (row as u32 * total_h) / 8;
        let y1 = ((row as u32 + 1) * total_h) / 8;
        let h = y1.saturating_sub(y0).max(1);

        std::array::from_fn(|col| {
            let x0 = (col as u32 * total_w) / 8;
            let x1 = ((col as u32 + 1) * total_w) / 8;
            let w = x1.saturating_sub(x0).max(1);
            imageops::crop_imm(board_img, x0, y0, w, h).to_image()
        })
    })
}

/// Crops a small border margin (10%) to avoid grid/coordinate artifacts and resizes to `target_size`.
fn normalize_square_to(square: &RgbaImage, target_size: u32) -> RgbaImage {
    let w = square.width();
    let h = square.height();
    let pad_x = w / 10;
    let pad_y = h / 10;
    let inner_w = w.saturating_sub(pad_x * 2).max(1);
    let inner_h = h.saturating_sub(pad_y * 2).max(1);

    let cropped = imageops::crop_imm(square, pad_x, pad_y, inner_w, inner_h);
    imageops::resize(&*cropped, target_size, target_size, FilterType::Triangle)
}

/// Crops a small border margin (10%) to avoid grid/coordinate artifacts and resizes to a fixed template size.
pub fn normalize_square(square: &RgbaImage) -> RgbaImage {
    normalize_square_to(square, TEMPLATE_SIZE)
}

/// Calibration mode: captures the starting chess position on screen and saves cropped templates
/// for all 12 piece types plus empty light/dark squares into `templates_dir`.
pub fn calibrate_starting_position<P: AsRef<Path>>(
    config: &VisionConfig,
    templates_dir: P,
) -> Result<(), Box<dyn Error>> {
    let board_img = capture_board_region(&config.board_region)?;
    calibrate_from_image(&board_img, config.player_color, templates_dir)
}

/// Extracts and saves the 14 starting-position templates from an already-captured board image.
pub fn calibrate_from_image<P: AsRef<Path>>(
    board_img: &RgbaImage,
    player_color: PlayerColor,
    templates_dir: P,
) -> Result<(), Box<dyn Error>> {
    let dir = templates_dir.as_ref();
    fs::create_dir_all(dir)?;

    let squares = slice_into_squares(board_img);

    // Coordinates (row, col) in the 8x8 screen grid for each template in the starting position.
    let samples: [(SquareLabel, usize, usize); 14] = match player_color {
        PlayerColor::White => [
            (SquareLabel::BlackRook, 0, 0),
            (SquareLabel::BlackKnight, 0, 1),
            (SquareLabel::BlackBishop, 0, 2),
            (SquareLabel::BlackQueen, 0, 3),
            (SquareLabel::BlackKing, 0, 4),
            (SquareLabel::BlackPawn, 1, 0),
            (SquareLabel::EmptyLight, 2, 0), // a6 is light
            (SquareLabel::EmptyDark, 2, 1),  // b6 is dark
            (SquareLabel::WhitePawn, 6, 0),
            (SquareLabel::WhiteRook, 7, 0),
            (SquareLabel::WhiteKnight, 7, 1),
            (SquareLabel::WhiteBishop, 7, 2),
            (SquareLabel::WhiteQueen, 7, 3),
            (SquareLabel::WhiteKing, 7, 4),
        ],
        PlayerColor::Black => [
            (SquareLabel::WhiteRook, 0, 0),
            (SquareLabel::WhiteKnight, 0, 1),
            (SquareLabel::WhiteBishop, 0, 2),
            (SquareLabel::WhiteKing, 0, 3),  // e1 is col 3 when flipped
            (SquareLabel::WhiteQueen, 0, 4), // d1 is col 4 when flipped
            (SquareLabel::WhitePawn, 1, 0),
            (SquareLabel::EmptyLight, 2, 0), // h3 is light
            (SquareLabel::EmptyDark, 2, 1),  // g3 is dark
            (SquareLabel::BlackPawn, 6, 0),
            (SquareLabel::BlackRook, 7, 0),
            (SquareLabel::BlackKnight, 7, 1),
            (SquareLabel::BlackBishop, 7, 2),
            (SquareLabel::BlackKing, 7, 3),  // e8 is col 3 when flipped
            (SquareLabel::BlackQueen, 7, 4), // d8 is col 4 when flipped
        ],
    };

    for (label, row, col) in samples {
        let normalized = normalize_square(&squares[row][col]);
        let path = dir.join(format!("{}.png", label.template_name()));
        normalized.save(&path)?;
    }

    Ok(())
}

/// Precomputed 32x32 normalized representation of a board square or template.
struct PreparedSquare {
    /// Background-normalized RGB pixels (`MATCH_SIZE * MATCH_SIZE * 3`), background mapped to 128.
    rgb: [u8; MATCH_SIZE * MATCH_SIZE * 3],
    /// Number of foreground pixels in the central `[5..27] x [5..27]` region.
    center_fg_count: usize,
    /// Mean foreground `(x, y)` center inside `[4..28] x [4..28]`.
    fg_center: (f32, f32),
    /// Estimated background luminance `[0.0, 255.0]`.
    bg_luma: f32,
}

impl PreparedSquare {
    fn from_image(img: &RgbaImage) -> Self {
        let small = if img.width() == MATCH_SIZE as u32 && img.height() == MATCH_SIZE as u32 {
            img.clone()
        } else {
            imageops::resize(img, MATCH_SIZE as u32, MATCH_SIZE as u32, FilterType::Triangle)
        };

        let (bg_r, bg_g, bg_b) = estimate_bg_color_medoid(&small);
        let bg_luma = 0.299 * bg_r as f32 + 0.587 * bg_g as f32 + 0.114 * bg_b as f32;

        let raw = small.as_raw();
        let mut rgb = [128u8; MATCH_SIZE * MATCH_SIZE * 3];
        let mut center_fg_count = 0usize;
        let mut sum_x = 0.0f32;
        let mut sum_y = 0.0f32;
        let mut fg_mass_count = 0usize;

        for y in 0..MATCH_SIZE {
            for x in 0..MATCH_SIZE {
                let idx = y * MATCH_SIZE + x;
                let base4 = idx * 4;
                let base3 = idx * 3;
                let r = raw[base4];
                let g = raw[base4 + 1];
                let b = raw[base4 + 2];

                let dist = r.abs_diff(bg_r) as u16
                    + g.abs_diff(bg_g) as u16
                    + b.abs_diff(bg_b) as u16;

                if dist > BG_TOLERANCE {
                    rgb[base3] = r;
                    rgb[base3 + 1] = g;
                    rgb[base3 + 2] = b;

                    if (5..27).contains(&x) && (5..27).contains(&y) {
                        center_fg_count += 1;
                    }
                    if (4..28).contains(&x) && (4..28).contains(&y) {
                        sum_x += x as f32;
                        sum_y += y as f32;
                        fg_mass_count += 1;
                    }
                }
            }
        }

        let fg_center = if fg_mass_count > 0 {
            (sum_x / fg_mass_count as f32, sum_y / fg_mass_count as f32)
        } else {
            (MATCH_SIZE as f32 * 0.5, MATCH_SIZE as f32 * 0.5)
        };

        Self {
            rgb,
            center_fg_count,
            fg_center,
            bg_luma,
        }
    }
}

/// Loaded set of normalized square templates for live board classification.
pub struct TemplateSet {
    templates: HashMap<SquareLabel, PreparedSquare>,
    empty_luma_midpoint: f32,
}

impl TemplateSet {
    /// Loads all 14 template PNGs from `templates_dir`.
    pub fn load<P: AsRef<Path>>(templates_dir: P) -> Result<Self, Box<dyn Error>> {
        let dir = templates_dir.as_ref();
        let mut templates = HashMap::with_capacity(SquareLabel::ALL.len());

        for label in SquareLabel::ALL {
            let path = dir.join(format!("{}.png", label.template_name()));
            let img = image::open(&path)
                .map_err(|e| format!("failed to load template '{}': {}", path.display(), e))?
                .to_rgba8();

            let resized = if img.width() == TEMPLATE_SIZE && img.height() == TEMPLATE_SIZE {
                img
            } else {
                imageops::resize(&img, TEMPLATE_SIZE, TEMPLATE_SIZE, FilterType::Triangle)
            };
            templates.insert(label, PreparedSquare::from_image(&resized));
        }

        let light_luma = templates
            .get(&SquareLabel::EmptyLight)
            .map(|t| t.bg_luma)
            .unwrap_or(220.0);
        let dark_luma = templates
            .get(&SquareLabel::EmptyDark)
            .map(|t| t.bg_luma)
            .unwrap_or(120.0);

        Ok(Self {
            templates,
            empty_luma_midpoint: (light_luma + dark_luma) * 0.5,
        })
    }

    /// Classifies a live board square using empty-center filtering + centroid-aligned,
    /// shift-invariant background-normalized RGB comparison.
    pub fn classify_square(&self, square: &RgbaImage) -> (SquareLabel, f32) {
        let normalized = normalize_square(square);
        let live = PreparedSquare::from_image(&normalized);

        // If the central 22x22 area has virtually no foreground pixels, the square is empty.
        if live.center_fg_count < 35 {
            let label = if live.bg_luma >= self.empty_luma_midpoint {
                SquareLabel::EmptyLight
            } else {
                SquareLabel::EmptyDark
            };
            return (label, 0.0);
        }

        let mut best_label = SquareLabel::EmptyLight;
        let mut best_diff = f32::INFINITY;

        for (&label, tmpl) in &self.templates {
            if matches!(label, SquareLabel::EmptyLight | SquareLabel::EmptyDark) {
                continue;
            }
            let diff = shifted_normalized_diff(&live, tmpl, best_diff);
            if diff < best_diff {
                best_diff = diff;
                best_label = label;
            }
        }

        (best_label, best_diff)
    }

    /// Classifies all 64 squares of a sliced 8x8 board.
    pub fn classify_board(&self, squares: &[[RgbaImage; 8]; 8]) -> [[SquareLabel; 8]; 8] {
        std::array::from_fn(|row| {
            std::array::from_fn(|col| self.classify_square(&squares[row][col]).0)
        })
    }
}

/// Computes the normalized mean absolute RGB pixel difference in `[0.0, 1.0]` between two same-sized images.
#[allow(dead_code)]
pub fn normalized_pixel_diff(a: &RgbaImage, b: &RgbaImage) -> f32 {
    let a_raw = a.as_raw();
    let b_raw = b.as_raw();
    let pixel_count = (a_raw.len().min(b_raw.len())) / 4;
    if pixel_count == 0 {
        return 1.0;
    }

    let mut total_diff: u64 = 0;
    for i in 0..pixel_count {
        let base = i * 4;
        total_diff += a_raw[base].abs_diff(b_raw[base]) as u64;
        total_diff += a_raw[base + 1].abs_diff(b_raw[base + 1]) as u64;
        total_diff += a_raw[base + 2].abs_diff(b_raw[base + 2]) as u64;
    }

    total_diff as f32 / (pixel_count as f32 * 3.0 * 255.0)
}

/// Estimates a square's background color as the medoid of 8 corner sample points,
/// where pieces never reach and outer border noise is minimal.
fn estimate_bg_color_medoid(img: &RgbaImage) -> (u8, u8, u8) {
    let w = img.width();
    let h = img.height();
    if w < 6 || h < 6 {
        return (128, 128, 128);
    }

    let pts = [
        (1, 1),
        (w - 2, 1),
        (1, h - 2),
        (w - 2, h - 2),
        (2, 2),
        (w - 3, 2),
        (2, h - 3),
        (w - 3, h - 3),
    ];

    let samples: [(u8, u8, u8); 8] = pts.map(|(x, y)| {
        let p = img.get_pixel(x, y).0;
        (p[0], p[1], p[2])
    });

    let mut best_idx = 0usize;
    let mut best_score = u32::MAX;
    for i in 0..samples.len() {
        let mut score = 0u32;
        for j in 0..samples.len() {
            score += samples[i].0.abs_diff(samples[j].0) as u32
                + samples[i].1.abs_diff(samples[j].1) as u32
                + samples[i].2.abs_diff(samples[j].2) as u32;
        }
        if score < best_score {
            best_score = score;
            best_idx = i;
        }
    }

    samples[best_idx]
}

/// Compares `live` and `tmpl` around their aligned foreground centroids (`±2` px in `32x32`),
/// returning the minimum mean absolute RGB difference in `[0.0, 1.0]`.
/// Uses center-out search order and branch-and-bound early exit against `best_so_far`.
fn shifted_normalized_diff(live: &PreparedSquare, tmpl: &PreparedSquare, best_so_far: f32) -> f32 {
    let base_dx = (live.fg_center.0 - tmpl.fg_center.0).round() as isize;
    let base_dy = (live.fg_center.1 - tmpl.fg_center.1).round() as isize;
    let base_dx = base_dx.clamp(-5, 5);
    let base_dy = base_dy.clamp(-5, 5);

    let mut best_diff = f32::INFINITY;
    const MAX_COUNT: f32 = (26 * 26) as f32;
    const OFFSETS: [isize; 5] = [0, -1, 1, -2, 2];

    for dy_off in OFFSETS {
        let dy = base_dy + dy_off;
        for dx_off in OFFSETS {
            let dx = base_dx + dx_off;
            let limit = best_diff.min(best_so_far);
            let max_total_diff = if limit.is_finite() {
                ((limit * MAX_COUNT * 3.0 * 255.0) as u64).saturating_add(1)
            } else {
                u64::MAX
            };

            let mut total_diff: u64 = 0;
            let mut count: u64 = 0;
            let mut aborted = false;

            for ty in 3..(MATCH_SIZE - 3) {
                let ly = ty as isize + dy;
                if !(0..MATCH_SIZE as isize).contains(&ly) {
                    continue;
                }
                let ly = ly as usize;

                for tx in 3..(MATCH_SIZE - 3) {
                    let lx = tx as isize + dx;
                    if !(0..MATCH_SIZE as isize).contains(&lx) {
                        continue;
                    }
                    let lx = lx as usize;

                    let tb = (ty * MATCH_SIZE + tx) * 3;
                    let lb = (ly * MATCH_SIZE + lx) * 3;

                    total_diff += live.rgb[lb].abs_diff(tmpl.rgb[tb]) as u64;
                    total_diff += live.rgb[lb + 1].abs_diff(tmpl.rgb[tb + 1]) as u64;
                    total_diff += live.rgb[lb + 2].abs_diff(tmpl.rgb[tb + 2]) as u64;
                    count += 1;
                }

                if total_diff >= max_total_diff {
                    aborted = true;
                    break;
                }
            }

            if !aborted && count > 0 {
                let diff = total_diff as f32 / (count as f32 * 3.0 * 255.0);
                if diff < best_diff {
                    best_diff = diff;
                }
            }
        }
    }

    best_diff
}

/// Validates that a reconstructed FEN has exactly 1 White King, 1 Black King,
/// and no pawns on the 1st or 8th ranks (preventing Stockfish from crashing on mid-animation frames).
pub fn is_valid_fen(fen: &str) -> bool {
    let Some(placement) = fen.split_whitespace().next() else {
        return false;
    };
    let ranks: Vec<&str> = placement.split('/').collect();
    if ranks.len() != 8 {
        return false;
    }

    let mut white_kings = 0u8;
    let mut black_kings = 0u8;

    for (rank_idx, rank) in ranks.iter().enumerate() {
        let mut files = 0u8;
        for ch in rank.chars() {
            if let Some(d) = ch.to_digit(10) {
                files += d as u8;
            } else {
                files += 1;
                match ch {
                    'K' => white_kings += 1,
                    'k' => black_kings += 1,
                    'P' | 'p' if rank_idx == 0 || rank_idx == 7 => return false,
                    _ => {}
                }
            }
        }
        if files != 8 {
            return false;
        }
    }

    white_kings == 1 && black_kings == 1
}

/// Reconstructs a valid FEN string from an 8x8 grid of classified screen squares.
/// Automatically flips the board when `player_color == PlayerColor::Black`.
pub fn board_to_fen(
    grid: &[[SquareLabel; 8]; 8],
    player_color: PlayerColor,
    active_color: PlayerColor,
) -> String {
    let mut ranks = Vec::with_capacity(8);

    for rank_idx in 0..8 {
        let row = match player_color {
            PlayerColor::White => rank_idx,
            PlayerColor::Black => 7 - rank_idx,
        };

        let mut rank_str = String::new();
        let mut empty_run = 0u8;

        for file_idx in 0..8 {
            let col = match player_color {
                PlayerColor::White => file_idx,
                PlayerColor::Black => 7 - file_idx,
            };

            match grid[row][col].fen_char() {
                Some(piece) => {
                    if empty_run > 0 {
                        rank_str.push(char::from(b'0' + empty_run));
                        empty_run = 0;
                    }
                    rank_str.push(piece);
                }
                None => {
                    empty_run += 1;
                }
            }
        }

        if empty_run > 0 {
            rank_str.push(char::from(b'0' + empty_run));
        }
        ranks.push(rank_str);
    }

    format!("{} {} - - 0 1", ranks.join("/"), active_color.fen_char())
}

/// Tracks live screen captures and emits a new FEN string whenever the board state changes.
pub struct BoardTracker {
    config: VisionConfig,
    templates: TemplateSet,
    last_fen: Option<String>,
    last_board_img: Option<RgbaImage>,
    last_grid: Option<[[SquareLabel; 8]; 8]>,
    cached_monitor: Option<(Monitor, u32, u32)>,
}

impl BoardTracker {
    pub fn new(config: VisionConfig, templates: TemplateSet) -> Self {
        Self {
            config,
            templates,
            last_fen: None,
            last_board_img: None,
            last_grid: None,
            cached_monitor: None,
        }
    }

    fn capture_board_fast(&mut self) -> Result<RgbaImage, Box<dyn Error>> {
        let region = &self.config.board_region;
        if region.width == 0 || region.height == 0 {
            return Err("board region width and height must be greater than zero".into());
        }

        if let Some((ref monitor, local_x, local_y)) = self.cached_monitor {
            if let Ok(img) = monitor.capture_region(local_x, local_y, region.width, region.height) {
                return Ok(img);
            }
            self.cached_monitor = None;
        }

        let monitor = Monitor::from_point(region.x, region.y)?;
        let mon_x = monitor.x()?;
        let mon_y = monitor.y()?;
        let local_x = u32::try_from(region.x - mon_x)
            .map_err(|_| "board region x is outside the target monitor bounds")?;
        let local_y = u32::try_from(region.y - mon_y)
            .map_err(|_| "board region y is outside the target monitor bounds")?;

        let captured = monitor.capture_region(local_x, local_y, region.width, region.height)?;
        self.cached_monitor = Some((monitor, local_x, local_y));
        Ok(captured)
    }

    /// Captures the board, classifies all 64 squares, and returns the current FEN.
    pub fn capture_fen(&self, active_color: PlayerColor) -> Result<String, Box<dyn Error>> {
        let board_img = capture_board_region(&self.config.board_region)?;
        let squares = slice_into_squares(&board_img);
        let grid = self.templates.classify_board(&squares);
        Ok(board_to_fen(&grid, self.config.player_color, active_color))
    }

    /// Fast incremental capture for bullet mode: skips classification completely if screen pixels
    /// haven't changed, and otherwise re-classifies only the squares whose pixels changed.
    pub fn capture_fen_fast(
        &mut self,
        active_color: PlayerColor,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let board_img = self.capture_board_fast()?;
        let total_w = board_img.width();
        let total_h = board_img.height();

        let grid = match (&self.last_board_img, &self.last_grid) {
            (Some(prev_img), Some(prev_grid))
                if prev_img.width() == total_w && prev_img.height() == total_h =>
            {
                if board_pixels_match(prev_img, &board_img) {
                    return Ok(None);
                }

                let mut next_grid = *prev_grid;
                for row in 0..8 {
                    let y0 = (row as u32 * total_h) / 8;
                    let y1 = ((row as u32 + 1) * total_h) / 8;
                    let h = y1.saturating_sub(y0).max(1);

                    for col in 0..8 {
                        let x0 = (col as u32 * total_w) / 8;
                        let x1 = ((col as u32 + 1) * total_w) / 8;
                        let w = x1.saturating_sub(x0).max(1);

                        if !square_pixels_match(prev_img, &board_img, x0, y0, w, h) {
                            let sq = imageops::crop_imm(&board_img, x0, y0, w, h).to_image();
                            next_grid[row][col] = self.templates.classify_square(&sq).0;
                        }
                    }
                }
                next_grid
            }
            _ => {
                let squares = slice_into_squares(&board_img);
                self.templates.classify_board(&squares)
            }
        };

        self.last_board_img = Some(board_img);
        self.last_grid = Some(grid);

        Ok(Some(board_to_fen(
            &grid,
            self.config.player_color,
            active_color,
        )))
    }

    /// Captures the board and returns `Ok(Some(fen))` only if the board state changed since the last check.
    pub fn detect_if_changed(
        &mut self,
        active_color: PlayerColor,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let fen = self.capture_fen(active_color)?;
        if self.last_fen.as_deref() == Some(fen.as_str()) {
            Ok(None)
        } else {
            if is_valid_fen(&fen) {
                self.last_fen = Some(fen.clone());
            }
            Ok(Some(fen))
        }
    }
}

/// Fast subsampled RGB equality check across the whole board image.
fn board_pixels_match(a: &RgbaImage, b: &RgbaImage) -> bool {
    let a_raw = a.as_raw();
    let b_raw = b.as_raw();
    if a_raw.len() != b_raw.len() {
        return false;
    }
    let step = 16; // check every 4th pixel (4 * 4 bytes)
    let mut i = 0;
    while i + 2 < a_raw.len() {
        if a_raw[i].abs_diff(b_raw[i]) > 6
            || a_raw[i + 1].abs_diff(b_raw[i + 1]) > 6
            || a_raw[i + 2].abs_diff(b_raw[i + 2]) > 6
        {
            return false;
        }
        i += step;
    }
    true
}

/// Fast subsampled RGB equality check for a single square rect inside two board images.
fn square_pixels_match(
    a: &RgbaImage,
    b: &RgbaImage,
    x0: u32,
    y0: u32,
    w: u32,
    h: u32,
) -> bool {
    let stride = (a.width() as usize) * 4;
    let a_raw = a.as_raw();
    let b_raw = b.as_raw();

    let pad_x = w / 10;
    let pad_y = h / 10;
    let x_start = x0 + pad_x;
    let x_end = (x0 + w).saturating_sub(pad_x).max(x_start + 1);
    let y_start = y0 + pad_y;
    let y_end = (y0 + h).saturating_sub(pad_y).max(y_start + 1);

    let mut y = y_start;
    while y < y_end {
        let row_off = (y as usize) * stride;
        let mut x = x_start;
        while x < x_end {
            let idx = row_off + (x as usize) * 4;
            if a_raw[idx].abs_diff(b_raw[idx]) > 6
                || a_raw[idx + 1].abs_diff(b_raw[idx + 1]) > 6
                || a_raw[idx + 2].abs_diff(b_raw[idx + 2]) > 6
            {
                return false;
            }
            x += 2;
        }
        y += 2;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn test_normalized_pixel_diff() {
        let black = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        let white = RgbaImage::from_pixel(4, 4, Rgba([255, 255, 255, 255]));
        assert_eq!(normalized_pixel_diff(&black, &black), 0.0);
        assert!((normalized_pixel_diff(&black, &white) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_shifted_board_classification_on_reference() {
        let templates_dir = Path::new(DEFAULT_TEMPLATES_DIR);
        if !templates_dir.exists() {
            return;
        }
        let templates = TemplateSet::load(templates_dir).unwrap();

        // Synthesize an 800x800 starting-position board from the saved templates
        let mut board = RgbaImage::new(800, 800);
        let starting_rows: [[SquareLabel; 8]; 8] = [
            [
                SquareLabel::BlackRook,
                SquareLabel::BlackKnight,
                SquareLabel::BlackBishop,
                SquareLabel::BlackQueen,
                SquareLabel::BlackKing,
                SquareLabel::BlackBishop,
                SquareLabel::BlackKnight,
                SquareLabel::BlackRook,
            ],
            [SquareLabel::BlackPawn; 8],
            [SquareLabel::EmptyLight; 8],
            [SquareLabel::EmptyDark; 8],
            [SquareLabel::EmptyLight; 8],
            [SquareLabel::EmptyDark; 8],
            [SquareLabel::WhitePawn; 8],
            [
                SquareLabel::WhiteRook,
                SquareLabel::WhiteKnight,
                SquareLabel::WhiteBishop,
                SquareLabel::WhiteQueen,
                SquareLabel::WhiteKing,
                SquareLabel::WhiteBishop,
                SquareLabel::WhiteKnight,
                SquareLabel::WhiteRook,
            ],
        ];
        for (r, row) in starting_rows.iter().enumerate() {
            for (c, label) in row.iter().enumerate() {
                let path = templates_dir.join(format!("{}.png", label.template_name()));
                let tile = image::open(path).unwrap().to_rgba8();
                let bg = *tile.get_pixel(1, 1);
                // Re-pad the 10% margin that normalize_square trims during classification
                let mut padded_tile = RgbaImage::from_pixel(80, 80, bg);
                imageops::overlay(&mut padded_tile, &tile, 8, 8);
                let scaled = imageops::resize(&padded_tile, 100, 100, FilterType::Triangle);
                imageops::overlay(&mut board, &scaled, (c * 100) as i64, (r * 100) as i64);
            }
        }

        // Test exact 800x800 and a 2px crop shift
        let squares_exact = slice_into_squares(&board);
        let grid_exact = templates.classify_board(&squares_exact);
        let fen_exact = board_to_fen(&grid_exact, PlayerColor::White, PlayerColor::White);

        let shifted = imageops::crop_imm(&board, 2, 2, 796, 796).to_image();
        let squares = slice_into_squares(&shifted);
        let grid = templates.classify_board(&squares);
        let fen = board_to_fen(&grid, PlayerColor::White, PlayerColor::White);

        assert_eq!(fen_exact, "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1");
        assert!(is_valid_fen(&fen), "shifted FEN should remain valid: {}", fen);
    }

    #[test]
    fn test_board_to_fen_starting_position_white() {
        let mut grid = [[SquareLabel::EmptyLight; 8]; 8];
        grid[0] = [
            SquareLabel::BlackRook,
            SquareLabel::BlackKnight,
            SquareLabel::BlackBishop,
            SquareLabel::BlackQueen,
            SquareLabel::BlackKing,
            SquareLabel::BlackBishop,
            SquareLabel::BlackKnight,
            SquareLabel::BlackRook,
        ];
        grid[1] = [SquareLabel::BlackPawn; 8];
        grid[6] = [SquareLabel::WhitePawn; 8];
        grid[7] = [
            SquareLabel::WhiteRook,
            SquareLabel::WhiteKnight,
            SquareLabel::WhiteBishop,
            SquareLabel::WhiteQueen,
            SquareLabel::WhiteKing,
            SquareLabel::WhiteBishop,
            SquareLabel::WhiteKnight,
            SquareLabel::WhiteRook,
        ];

        let fen = board_to_fen(&grid, PlayerColor::White, PlayerColor::White);
        assert_eq!(
            fen,
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1"
        );
    }

    #[test]
    fn test_board_to_fen_starting_position_black_perspective() {
        let mut grid = [[SquareLabel::EmptyDark; 8]; 8];
        grid[0] = [
            SquareLabel::WhiteRook,
            SquareLabel::WhiteKnight,
            SquareLabel::WhiteBishop,
            SquareLabel::WhiteKing,
            SquareLabel::WhiteQueen,
            SquareLabel::WhiteBishop,
            SquareLabel::WhiteKnight,
            SquareLabel::WhiteRook,
        ];
        grid[1] = [SquareLabel::WhitePawn; 8];
        grid[6] = [SquareLabel::BlackPawn; 8];
        grid[7] = [
            SquareLabel::BlackRook,
            SquareLabel::BlackKnight,
            SquareLabel::BlackBishop,
            SquareLabel::BlackKing,
            SquareLabel::BlackQueen,
            SquareLabel::BlackBishop,
            SquareLabel::BlackKnight,
            SquareLabel::BlackRook,
        ];

        let fen = board_to_fen(&grid, PlayerColor::Black, PlayerColor::White);
        assert_eq!(
            fen,
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1"
        );
    }
}
