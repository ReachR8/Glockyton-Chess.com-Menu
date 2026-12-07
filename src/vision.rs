use image::imageops::{self, FilterType};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::error::Error;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use xcap::Monitor;

pub const DEFAULT_CONFIG_PATH: &str = "config.json";
pub const DEFAULT_TEMPLATES_DIR: &str = "./assets/templates";

/// Returns the directory containing the running executable, if available.
pub fn exe_dir() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
}

/// Resolves a read-only asset path relative to the executable directory first,
/// falling back to the current working directory during development.
pub fn resolve_asset_path(rel: &str) -> PathBuf {
    let clean = rel.strip_prefix("./").unwrap_or(rel);
    if let Some(dir) = exe_dir() {
        let candidate = dir.join(clean);
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from(rel)
}

/// Resolves a writable config/template path next to the executable in release
/// builds (portable bundle), or in CWD during debug development unless `assets/`
/// sits beside the binary.
pub fn resolve_writable_path(rel: &str) -> PathBuf {
    let clean = rel.strip_prefix("./").unwrap_or(rel);
    if let Some(dir) = exe_dir() {
        #[cfg(not(debug_assertions))]
        {
            return dir.join(clean);
        }
        #[cfg(debug_assertions)]
        if dir.join("assets").is_dir() {
            return dir.join(clean);
        }
    }
    PathBuf::from(rel)
}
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
        let config: Self = serde_json::from_str(&content)?;
        if !(64..=8192).contains(&config.board_region.width)
            || !(64..=8192).contains(&config.board_region.height)
        {
            return Err("board region dimensions out of valid range (64..=8192)".into());
        }
        Ok(config)
    }

    /// Saves configuration as pretty-printed JSON.
    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<(), Box<dyn Error>> {
        let json = serde_json::to_string_pretty(self)?;
        crate::storage::replace(path, json.as_bytes())?;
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
    if !(64..=8192).contains(&region.width) || !(64..=8192).contains(&region.height) {
        return Err("board region width and height must be within 64..=8192".into());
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

/// Scans all connected monitors for an 8x8 chessboard and returns its screen bounding box.
pub fn auto_detect_board() -> Result<BoardRegion, Box<dyn Error>> {
    let monitors = Monitor::all()?;
    scan_monitors_with(monitors, |monitor| {
        let mon_x = monitor.x()?;
        let mon_y = monitor.y()?;
        let img = monitor.capture_image()?;
        Ok((mon_x, mon_y, img))
    })
}

fn scan_monitors_with<T, F>(
    monitors: Vec<T>,
    mut capture_fn: F,
) -> Result<BoardRegion, Box<dyn Error>>
where
    F: FnMut(T) -> Result<(i32, i32, RgbaImage), Box<dyn Error>>,
{
    let mut best: Option<(BoardRegion, u32)> = None;
    let mut captured_count = 0usize;
    let mut last_error: Option<String> = None;

    for monitor in monitors {
        let (mon_x, mon_y, img) = match capture_fn(monitor) {
            Ok(data) => data,
            Err(err) => {
                last_error = Some(err.to_string());
                continue;
            }
        };
        captured_count += 1;
        if let Some((local_region, score)) = auto_detect_board_in_image_scored(&img) {
            let global_region = BoardRegion {
                x: mon_x + local_region.x,
                y: mon_y + local_region.y,
                width: local_region.width,
                height: local_region.height,
            };
            if best.is_none_or(|(_, best_score)| score > best_score) {
                best = Some((global_region, score));
            }
        }
    }

    if let Some((region, _)) = best {
        return Ok(region);
    }
    if captured_count == 0 {
        let detail = last_error.unwrap_or_else(|| "no monitors available".to_string());
        return Err(format!("no display could be captured ({detail})").into());
    }
    Err("no chessboard detected on screen".into())
}

/// Detects an 8x8 chessboard bounding box inside an arbitrary screen image.
#[allow(dead_code)]
pub fn auto_detect_board_in_image(img: &RgbaImage) -> Option<BoardRegion> {
    auto_detect_board_in_image_scored(img).map(|(r, _)| r)
}

fn color_dist(a: [u8; 4], b: [u8; 4]) -> u16 {
    a[0].abs_diff(b[0]) as u16 + a[1].abs_diff(b[1]) as u16 + a[2].abs_diff(b[2]) as u16
}

fn auto_detect_board_in_image_scored(img: &RgbaImage) -> Option<(BoardRegion, u32)> {
    let full_w = img.width();
    let full_h = img.height();
    let hw = full_w / 2;
    let hh = full_h / 2;
    if hw < 120 || hh < 120 {
        return None;
    }

    let get_half = |x: u32, y: u32| -> [u8; 4] { img.get_pixel(x * 2, y * 2).0 };

    // 1. Scan horizontal lines for 7 evenly-spaced alternating square transitions
    let mut x_votes: HashMap<(i32, i32), (i64, i64, u32)> = HashMap::new();
    let mut y = 4u32;
    while y + 4 < hh {
        let mut edges: Vec<i32> = Vec::new();
        let mut x = 3u32;
        while x + 3 < hw {
            let p_l = get_half(x - 2, y);
            let p_r = get_half(x + 2, y);
            if color_dist(p_l, p_r) >= 25
                && color_dist(get_half(x - 3, y), get_half(x - 1, y)) <= 16
                && color_dist(get_half(x + 1, y), get_half(x + 3, y)) <= 16
            {
                if edges.last().is_none_or(|&prev| (x as i32) - prev >= 8) {
                    edges.push(x as i32);
                }
            }
            x += 1;
        }

        if edges.len() >= 7 {
            for w_idx in 0..=(edges.len() - 7) {
                let mut diffs = [0i32; 6];
                for k in 0..6 {
                    diffs[k] = edges[w_idx + k + 1] - edges[w_idx + k];
                }
                let mut sorted = diffs;
                sorted.sort_unstable();
                let s = sorted[3];
                if !(14..=95).contains(&s) {
                    continue;
                }
                if diffs.iter().any(|&d| (d - s).abs() > 3) {
                    continue;
                }

                // Check alternating parity colors across the 8 squares
                let x0 = edges[w_idx] - s;
                if x0 < 0 || x0 + s * 8 >= hw as i32 {
                    continue;
                }
                let mut even_ref = None;
                let mut odd_ref = None;
                let mut parity_ok = true;
                for sq in 0..8 {
                    let sx = (x0 + sq * s + s / 2) as u32;
                    let c = get_half(sx, y);
                    if sq % 2 == 0 {
                        match even_ref {
                            None => even_ref = Some(c),
                            Some(r) if color_dist(c, r) > 40 => parity_ok = false,
                            _ => {}
                        }
                    } else {
                        match odd_ref {
                            None => odd_ref = Some(c),
                            Some(r) if color_dist(c, r) > 40 => parity_ok = false,
                            _ => {}
                        }
                    }
                }
                if !parity_ok {
                    continue;
                }
                if let (Some(ec), Some(oc)) = (even_ref, odd_ref) {
                    if color_dist(ec, oc) < 25 {
                        continue;
                    }
                }

                let key = (x0 / 3, s / 2);
                let entry = x_votes.entry(key).or_insert((0, 0, 0));
                entry.0 += x0 as i64;
                entry.1 += s as i64;
                entry.2 += 1;
            }
        }
        y += 4;
    }

    let mut top_x: Vec<(i32, i32, u32)> = x_votes
        .into_values()
        .map(|(sx0, ss, cnt)| ((sx0 / cnt as i64) as i32, (ss / cnt as i64) as i32, cnt))
        .collect();
    top_x.sort_by(|a, b| b.2.cmp(&a.2));
    top_x.truncate(5);

    let mut best: Option<(BoardRegion, u32)> = None;

    // 2. For top horizontal candidates, find matching vertical grid lines along square margins
    for (x0_h, sw_h, _) in top_x {
        let mut y_votes: HashMap<(i32, i32), (i64, i64, u32)> = HashMap::new();
        for sq_col in 0..8 {
            for offset in [3, sw_h - 3] {
                let vx = (x0_h + sq_col * sw_h + offset).clamp(0, hw as i32 - 1) as u32;
                let mut edges: Vec<i32> = Vec::new();
                let mut vy = 3u32;
                while vy + 3 < hh {
                    let p_t = get_half(vx, vy - 2);
                    let p_b = get_half(vx, vy + 2);
                    if color_dist(p_t, p_b) >= 25
                        && color_dist(get_half(vx, vy - 3), get_half(vx, vy - 1)) <= 16
                        && color_dist(get_half(vx, vy + 1), get_half(vx, vy + 3)) <= 16
                    {
                        if edges.last().is_none_or(|&prev| (vy as i32) - prev >= 8) {
                            edges.push(vy as i32);
                        }
                    }
                    vy += 1;
                }

                if edges.len() >= 7 {
                    for w_idx in 0..=(edges.len() - 7) {
                        let mut diffs = [0i32; 6];
                        for k in 0..6 {
                            diffs[k] = edges[w_idx + k + 1] - edges[w_idx + k];
                        }
                        let mut sorted = diffs;
                        sorted.sort_unstable();
                        let sh = sorted[3];
                        if (sh - sw_h).abs() > 4 {
                            continue;
                        }
                        if diffs.iter().any(|&d| (d - sh).abs() > 3) {
                            continue;
                        }
                        let y0 = edges[w_idx] - sh;
                        if y0 < 0 || y0 + sh * 8 >= hh as i32 {
                            continue;
                        }
                        let key = (y0 / 3, sh / 2);
                        let entry = y_votes.entry(key).or_insert((0, 0, 0));
                        entry.0 += y0 as i64;
                        entry.1 += sh as i64;
                        entry.2 += 1;
                    }
                }
            }
        }

        let mut top_y: Vec<(i32, i32, u32)> = y_votes
            .into_values()
            .map(|(sy0, ss, cnt)| ((sy0 / cnt as i64) as i32, (ss / cnt as i64) as i32, cnt))
            .collect();
        top_y.sort_by(|a, b| b.2.cmp(&a.2));
        top_y.truncate(4);

        for (y0_h, sh_h, _) in top_y {
            let rx = (x0_h * 2).max(0);
            let ry = (y0_h * 2).max(0);
            let rw = (sw_h * 16).max(64) as u32;
            let rh = (sh_h * 16).max(64) as u32;
            if rx as u32 + rw > full_w || ry as u32 + rh > full_h {
                continue;
            }
            let refined = refine_board_edges(img, BoardRegion { x: rx, y: ry, width: rw, height: rh });
            let score = checkerboard_corner_score(img, &refined);
            if score >= 28 && best.is_none_or(|(_, bs)| score > bs) {
                best = Some((refined, score));
            }
        }
    }

    best
}

fn refine_board_edges(img: &RgbaImage, r: BoardRegion) -> BoardRegion {
    let full_w = img.width() as i32;
    let full_h = img.height() as i32;
    let sq_w = r.width as i32 / 8;
    let sq_h = r.height as i32 / 8;

    let snap_x = |approx_x: i32| -> i32 {
        let mut best_x = approx_x;
        let mut best_grad = 0u32;
        for dx in -4..=4 {
            let x = approx_x + dx;
            if x < 2 || x + 2 >= full_w {
                continue;
            }
            let mut grad = 0u32;
            for row in 0..8 {
                let y = (r.y + row * sq_h + sq_h / 2).clamp(0, full_h - 1) as u32;
                grad += color_dist(img.get_pixel((x - 2) as u32, y).0, img.get_pixel((x + 2) as u32, y).0) as u32;
            }
            if grad > best_grad {
                best_grad = grad;
                best_x = x;
            }
        }
        best_x
    };

    let snap_y = |approx_y: i32| -> i32 {
        let mut best_y = approx_y;
        let mut best_grad = 0u32;
        for dy in -4..=4 {
            let y = approx_y + dy;
            if y < 2 || y + 2 >= full_h {
                continue;
            }
            let mut grad = 0u32;
            for col in 0..8 {
                let x = (r.x + col * sq_w + sq_w / 2).clamp(0, full_w - 1) as u32;
                grad += color_dist(img.get_pixel(x, (y - 2) as u32).0, img.get_pixel(x, (y + 2) as u32).0) as u32;
            }
            if grad > best_grad {
                best_grad = grad;
                best_y = y;
            }
        }
        best_y
    };

    // Snap using the first internal grid lines (x0 + sq_w, x0 + 7*sq_w) which always have clean contrast
    let left_inner = snap_x(r.x + sq_w);
    let right_inner = snap_x(r.x + 7 * sq_w);
    let new_sq_w = ((right_inner - left_inner) as f32 / 6.0).round() as i32;
    let new_x = (left_inner - new_sq_w).max(0);
    if full_w - new_x < 64 {
        return r;
    }
    let new_w = (new_sq_w * 8).clamp(64, full_w - new_x) as u32;

    let top_inner = snap_y(r.y + sq_h);
    let bot_inner = snap_y(r.y + 7 * sq_h);
    let new_sq_h = ((bot_inner - top_inner) as f32 / 6.0).round() as i32;
    let new_y = (top_inner - new_sq_h).max(0);
    if full_h - new_y < 64 {
        return r;
    }
    let new_h = (new_sq_h * 8).clamp(64, full_h - new_y) as u32;

    BoardRegion {
        x: new_x,
        y: new_y,
        width: new_w,
        height: new_h,
    }
}

fn checkerboard_corner_score(img: &RgbaImage, r: &BoardRegion) -> u32 {
    let full_w = img.width() as i32;
    let full_h = img.height() as i32;
    let d = ((r.width.min(r.height) / 8) / 10).clamp(3, 8) as i32;
    let mut score = 0u32;

    for row in 1..8 {
        let gy = r.y + (row * r.height as i32) / 8;
        for col in 1..8 {
            let gx = r.x + (col * r.width as i32) / 8;
            if gx - d < 0 || gx + d >= full_w || gy - d < 0 || gy + d >= full_h {
                continue;
            }
            let tl = img.get_pixel((gx - d) as u32, (gy - d) as u32).0;
            let tr = img.get_pixel((gx + d) as u32, (gy - d) as u32).0;
            let bl = img.get_pixel((gx - d) as u32, (gy + d) as u32).0;
            let br = img.get_pixel((gx + d) as u32, (gy + d) as u32).0;

            if color_dist(tl, br) <= 35 && color_dist(tr, bl) <= 35 && color_dist(tl, tr) >= 25 {
                score += 1;
            }
        }
    }

    score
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
    /// Loads all 14 encrypted templates directly from the embedded asset vault into RAM,
    /// zeroizing each temporary PNG buffer immediately after decoding.
    pub fn load_embedded() -> Result<Self, Box<dyn Error>> {
        use zeroize::Zeroize;

        let mut templates = HashMap::with_capacity(SquareLabel::ALL.len());
        for label in SquareLabel::ALL {
            let name = label.template_name();
            let mut png_bytes = crate::vault::decrypt_template_png(name)
                .ok_or_else(|| format!("embedded template '{}' failed integrity check", name))?;
            let decoded = image::load_from_memory(&png_bytes);
            png_bytes.zeroize();
            let img = decoded
                .map_err(|e| format!("failed to decode embedded template '{}': {}", name, e))?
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

    /// Loads custom user-calibrated templates from `custom_dir` if all 14 files exist,
    /// otherwise falls back seamlessly to the encrypted embedded templates.
    pub fn load_preferred<P: AsRef<Path>>(custom_dir: P) -> Result<Self, Box<dyn Error>> {
        let dir = custom_dir.as_ref();
        let all_custom_present = SquareLabel::ALL
            .iter()
            .all(|label| dir.join(format!("{}.png", label.template_name())).is_file());
        if all_custom_present {
            if let Ok(custom) = Self::load(dir) {
                return Ok(custom);
            }
        }
        Self::load_embedded()
    }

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
            let mut diff = shifted_normalized_diff(&live, tmpl, best_diff);
            if matches!(label, SquareLabel::EmptyLight | SquareLabel::EmptyDark) {
                let is_light = live.bg_luma >= self.empty_luma_midpoint;
                if (is_light && label != SquareLabel::EmptyLight)
                    || (!is_light && label != SquareLabel::EmptyDark)
                {
                    diff += 0.05;
                }
            }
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
    let Some(board) = crate::analyzer::parse_board(fen) else {
        return false;
    };
    let mut kings = [None, None];
    let mut counts = [0; 2];
    let mut pawns = [0; 2];
    for (r, rank) in board.iter().enumerate() {
        for (c, &square) in rank.iter().enumerate() {
            let Some(piece) = square else { continue };
            let side = usize::from(piece.is_ascii_lowercase());
            counts[side] += 1;
            if piece.eq_ignore_ascii_case(&'P') {
                pawns[side] += 1;
                if matches!(r, 0 | 7) || pawns[side] > 8 { return false; }
            }
            if counts[side] > 16 || (piece.eq_ignore_ascii_case(&'K')
                && kings[side].replace((r, c)).is_some()) {
                return false;
            }
        }
    }
    matches!(kings, [Some((wr, wc)), Some((br, bc))] if wr.abs_diff(br) > 1 || wc.abs_diff(bc) > 1)
}

/// Tracks castling rights and en-passant target squares across consecutive board states.
pub struct GameState {
    white_king_side: bool,
    white_queen_side: bool,
    black_king_side: bool,
    black_queen_side: bool,
    revoke_streaks: [u8; 4],
    en_passant: Option<String>,
    prev_board: Option<[[Option<char>; 8]; 8]>,
    tracked_from_startpos: bool,
    move_history: Vec<String>,
}

impl GameState {
    pub fn new() -> Self {
        Self {
            white_king_side: true,
            white_queen_side: true,
            black_king_side: true,
            black_queen_side: true,
            revoke_streaks: [0; 4],
            en_passant: None,
            prev_board: None,
            tracked_from_startpos: false,
            move_history: Vec::new(),
        }
    }

    pub fn engine_position(&self, formatted_fen: &str) -> crate::engine::EnginePosition {
        if self.tracked_from_startpos {
            crate::engine::EnginePosition::StartposMoves(self.move_history.clone())
        } else {
            crate::engine::EnginePosition::Fen(formatted_fen.to_string())
        }
    }

    pub fn update_and_format_fen(&mut self, raw_fen: &str, active_color: PlayerColor) -> String {
        let placement = raw_fen.split_whitespace().next().unwrap_or(raw_fen);
        let Some(board) = crate::analyzer::parse_board(raw_fen) else {
            return raw_fen.to_string();
        };

        if placement == "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR" {
            self.white_king_side = true;
            self.white_queen_side = true;
            self.black_king_side = true;
            self.black_queen_side = true;
            self.revoke_streaks = [0; 4];
            self.en_passant = None;
            self.tracked_from_startpos = true;
            self.move_history.clear();
        }

        let inferred_move = self.prev_board.as_ref().and_then(|prev| {
            let prev_fen = board_to_fen_placement(prev);
            let likely_mover = match active_color {
                PlayerColor::White => PlayerColor::Black,
                PlayerColor::Black => PlayerColor::White,
            };
            crate::analyzer::infer_uci_move(&prev_fen, placement, likely_mover).or_else(|| {
                crate::analyzer::infer_uci_move(&prev_fen, placement, active_color)
            })
        });
        let legal_transition = inferred_move.is_some();

        let mut update_right = |right: &mut bool, idx: usize, present_on_home: bool| -> bool {
            if !*right {
                return false;
            }
            if present_on_home {
                self.revoke_streaks[idx] = 0;
                true
            } else {
                self.revoke_streaks[idx] = self.revoke_streaks[idx].saturating_add(1);
                if legal_transition || self.revoke_streaks[idx] >= 2 {
                    *right = false;
                }
                false
            }
        };

        let emit_wk = update_right(
            &mut self.white_king_side,
            0,
            board[7][4] == Some('K') && board[7][7] == Some('R'),
        );
        let emit_wq = update_right(
            &mut self.white_queen_side,
            1,
            board[7][4] == Some('K') && board[7][0] == Some('R'),
        );
        let emit_bk = update_right(
            &mut self.black_king_side,
            2,
            board[0][4] == Some('k') && board[0][7] == Some('r'),
        );
        let emit_bq = update_right(
            &mut self.black_queen_side,
            3,
            board[0][4] == Some('k') && board[0][0] == Some('r'),
        );

        if let Some(prev) = self.prev_board {
            if prev != board {
                if let Some(mv) = inferred_move {
                    if self.tracked_from_startpos {
                        self.move_history.push(mv);
                    }
                    let mut found_ep = None;
                    for c in 0..8 {
                        if prev[6][c] == Some('P')
                            && prev[4][c].is_none()
                            && board[6][c].is_none()
                            && board[5][c].is_none()
                            && board[4][c] == Some('P')
                        {
                            found_ep = Some(format!("{}3", (b'a' + c as u8) as char));
                            break;
                        }
                        if prev[1][c] == Some('p')
                            && prev[3][c].is_none()
                            && board[1][c].is_none()
                            && board[2][c].is_none()
                            && board[3][c] == Some('p')
                        {
                            found_ep = Some(format!("{}6", (b'a' + c as u8) as char));
                            break;
                        }
                    }
                    self.en_passant = found_ep;
                } else {
                    // Missed two or more moves: adopt the new board as reference and drop stale history/EP
                    self.en_passant = None;
                    self.tracked_from_startpos = false;
                    self.move_history.clear();
                }
            }
        }

        self.prev_board = Some(board);

        let mut castling = String::new();
        if emit_wk {
            castling.push('K');
        }
        if emit_wq {
            castling.push('Q');
        }
        if emit_bk {
            castling.push('k');
        }
        if emit_bq {
            castling.push('q');
        }
        if castling.is_empty() {
            castling.push('-');
        }

        let ep = self.en_passant.as_deref().unwrap_or("-");
        format!(
            "{} {} {} {} 0 1",
            placement,
            active_color.fen_char(),
            castling,
            ep
        )
    }
}

fn board_to_fen_placement(board: &[[Option<char>; 8]; 8]) -> String {
    let mut ranks = Vec::with_capacity(8);
    for rank in board {
        let mut s = String::new();
        let mut empty = 0u8;
        for &sq in rank {
            match sq {
                Some(ch) => {
                    if empty > 0 {
                        s.push(char::from(b'0' + empty));
                        empty = 0;
                    }
                    s.push(ch);
                }
                None => empty += 1,
            }
        }
        if empty > 0 {
            s.push(char::from(b'0' + empty));
        }
        ranks.push(s);
    }
    ranks.join("/")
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
    last_active_color: Option<PlayerColor>,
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
            last_active_color: None,
            cached_monitor: None,
        }
    }

    /// Clears cached frame/grid state so the next capture performs a full 64-square scan.
    pub fn reset_cache(&mut self) {
        self.last_board_img = None;
        self.last_grid = None;
        self.last_active_color = None;
    }

    fn capture_board_fast(&mut self) -> Result<RgbaImage, Box<dyn Error>> {
        let region = &self.config.board_region;
        if !(64..=8192).contains(&region.width) || !(64..=8192).contains(&region.height) {
            return Err("board region width and height must be within 64..=8192".into());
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
                    if self.last_active_color == Some(active_color) {
                        return Ok(None);
                    }
                    self.last_active_color = Some(active_color);
                    return Ok(Some(board_to_fen(
                        prev_grid,
                        self.config.player_color,
                        active_color,
                    )));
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

        let fen = board_to_fen(&grid, self.config.player_color, active_color);
        if is_valid_fen(&fen) {
            self.last_board_img = Some(board_img);
            self.last_grid = Some(grid);
            self.last_active_color = Some(active_color);
        }

        Ok(Some(fen))
    }

    /// Captures the board and returns `Ok(Some(fen))` only if the board state changed since the last check.
    pub fn detect_if_changed(
        &mut self,
        active_color: PlayerColor,
    ) -> Result<Option<String>, Box<dyn Error>> {
        let fen = self.capture_fen(active_color)?;
        if !is_valid_fen(&fen) || self.last_fen.as_deref() == Some(fen.as_str()) {
            Ok(None)
        } else {
            self.last_fen = Some(fen.clone());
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
    let stride_a = (a.width() as usize) * 4;
    let stride_b = (b.width() as usize) * 4;
    let a_raw = a.as_raw();
    let b_raw = b.as_raw();

    let max_w = a.width().min(b.width());
    let max_h = a.height().min(b.height());
    let pad_x = w / 10;
    let pad_y = h / 10;
    let box_x_end = x0.saturating_add(w).min(max_w);
    let box_y_end = y0.saturating_add(h).min(max_h);
    let x_start = x0.saturating_add(pad_x).min(box_x_end);
    let x_end = box_x_end.saturating_sub(pad_x).max(x_start);
    let y_start = y0.saturating_add(pad_y).min(box_y_end);
    let y_end = box_y_end.saturating_sub(pad_y).max(y_start);

    let mut y = y_start;
    while y < y_end {
        let row_a = (y as usize) * stride_a;
        let row_b = (y as usize) * stride_b;
        let mut x = x_start;
        while x < x_end {
            let idx_a = row_a + (x as usize) * 4;
            let idx_b = row_b + (x as usize) * 4;
            if a_raw[idx_a].abs_diff(b_raw[idx_b]) > 6
                || a_raw[idx_a + 1].abs_diff(b_raw[idx_b + 1]) > 6
                || a_raw[idx_a + 2].abs_diff(b_raw[idx_b + 2]) > 6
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

    #[test]
    fn test_auto_detect_board_in_image() {
        // Place an 800x800 chessboard at (389, 148) on a 1920x1080 dark desktop
        let mut desktop = RgbaImage::from_pixel(1920, 1080, Rgba([32, 34, 38, 255]));
        // Add simulated sidebar panels on the desktop
        for y in 100..980 {
            for x in 40..320 {
                desktop.put_pixel(x, y, Rgba([44, 46, 52, 255]));
            }
            for x in 1260..1760 {
                desktop.put_pixel(x, y, Rgba([44, 46, 52, 255]));
            }
        }

        let bx = 389u32;
        let by = 148u32;
        for row in 0..8u32 {
            for col in 0..8u32 {
                let color = if (row + col) % 2 == 0 {
                    Rgba([238, 238, 210, 255])
                } else {
                    Rgba([118, 150, 86, 255])
                };
                for y in (by + row * 100)..(by + (row + 1) * 100) {
                    for x in (bx + col * 100)..(bx + (col + 1) * 100) {
                        desktop.put_pixel(x, y, color);
                    }
                }
            }
        }

        let detected = auto_detect_board_in_image(&desktop).expect("should detect chessboard");
        assert!((detected.x - bx as i32).abs() <= 3, "x: {}", detected.x);
        assert!((detected.y - by as i32).abs() <= 3, "y: {}", detected.y);
        assert!((detected.width as i32 - 800).abs() <= 6, "w: {}", detected.width);
        assert!((detected.height as i32 - 800).abs() <= 6, "h: {}", detected.height);

        // Monitor 0 fails capture while Monitor 1 holds the desktop image -> still succeeds
        let multi = scan_monitors_with(
            vec![Err("display 0 disconnected"), Ok((1920, 0, desktop.clone()))],
            |item| item.map_err(|e| e.into()),
        )
        .expect("should keep detection from healthy monitor");
        assert_eq!(multi.x, 1920 + detected.x);
        assert_eq!(multi.y, detected.y);

        // All monitors failing differs from no-board-found
        let cap_err = scan_monitors_with(vec![Err("access denied")], |item| {
            item.map_err(|e: &str| e.into())
        })
        .unwrap_err()
        .to_string();
        assert!(cap_err.contains("no display could be captured"), "{cap_err}");

        let empty_img = RgbaImage::from_pixel(400, 400, Rgba([20, 20, 20, 255]));
        let none_err = scan_monitors_with(vec![Ok((0, 0, empty_img))], |item| {
            item.map_err(|e: &str| e.into())
        })
        .unwrap_err()
        .to_string();
        assert!(none_err.contains("no chessboard detected"), "{none_err}");
    }

    #[test]
    fn test_game_state_castling_and_en_passant() {
        let mut gs = GameState::new();
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(start, PlayerColor::White),
            "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1"
        );

        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(after_e4, PlayerColor::Black),
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1"
        );

        let after_c5 = "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(after_c5, PlayerColor::White),
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq c6 0 1"
        );

        // Single transient frame with occluded h1 rook should NOT permanently revoke White kingside castling
        let transient = "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBN1 w - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(transient, PlayerColor::White),
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBN1 w Qkq - 0 1"
        );
        assert_eq!(
            gs.update_and_format_fen(after_c5, PlayerColor::White),
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 1"
        );

        // White moves king to e2 -> White castling permanently revoked
        let after_ke2 = "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPPKPPP/RNBQ1BNR b - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(after_ke2, PlayerColor::Black),
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPPKPPP/RNBQ1BNR b kq - 0 1"
        );

        // Even if White king moves back to e1, White castling remains revoked
        let after_ke1 = "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(after_ke1, PlayerColor::White),
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w kq - 0 1"
        );
    }

    #[test]
    fn test_square_pixels_match_handles_different_dimensions() {
        let a = RgbaImage::from_pixel(64, 64, Rgba([10, 20, 30, 255]));
        let b = RgbaImage::from_pixel(40, 40, Rgba([10, 20, 30, 255]));
        assert!(square_pixels_match(&a, &b, 32, 32, 32, 32));
        let mut c = b.clone();
        c.put_pixel(11, 11, Rgba([200, 10, 10, 255]));
        assert!(!square_pixels_match(&a, &c, 0, 0, 32, 32));
    }

    #[test]
    fn missed_two_moves_adopts_new_position_and_clears_en_passant() {
        let mut gs = GameState::new();
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w - - 0 1";
        let f0 = gs.update_and_format_fen(start, PlayerColor::White);
        assert_eq!(
            gs.engine_position(&f0),
            crate::engine::EnginePosition::StartposMoves(vec![])
        );

        // Skip 1. e4 and 1... e5 directly -> two moves missed
        let after_e4_e5 = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w - - 0 1";
        let f_jump = gs.update_and_format_fen(after_e4_e5, PlayerColor::White);
        assert_eq!(
            f_jump,
            "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 1"
        );
        // History is now unknown after skipping moves
        assert_eq!(
            gs.engine_position(&f_jump),
            crate::engine::EnginePosition::Fen(f_jump.clone())
        );

        // Next ordinary move (2. d4) must track cleanly against the adopted position
        let after_d4 = "rnbqkbnr/pppp1ppp/8/4p3/3PP3/8/PPP2PPP/RNBQKBNR b - - 0 1";
        assert_eq!(
            gs.update_and_format_fen(after_d4, PlayerColor::Black),
            "rnbqkbnr/pppp1ppp/8/4p3/3PP3/8/PPP2PPP/RNBQKBNR b KQkq d3 0 1"
        );

        // Tracking from startpos retains move history; starting midgame treats history as unknown
        let mut gs_hist = GameState::new();
        let _ = gs_hist.update_and_format_fen(start, PlayerColor::White);
        let _ = gs_hist.update_and_format_fen(
            "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b - - 0 1",
            PlayerColor::Black,
        );
        let f_c5 = gs_hist.update_and_format_fen(
            "rnbqkbnr/pp1ppppp/8/2p5/4P3/8/PPPP1PPP/RNBQKBNR w - - 0 1",
            PlayerColor::White,
        );
        assert_eq!(
            gs_hist.engine_position(&f_c5),
            crate::engine::EnginePosition::StartposMoves(vec!["e2e4".into(), "c7c5".into()])
        );

        let mut gs_mid = GameState::new();
        let mid_fen = gs_mid.update_and_format_fen(after_d4, PlayerColor::Black);
        assert_eq!(
            gs_mid.engine_position(&mid_fen),
            crate::engine::EnginePosition::Fen(mid_fen)
        );
    }

    #[test]
    fn test_resolve_paths_fallback() {
        assert!(exe_dir().is_some());
        let asset = resolve_asset_path("./assets/stockfish/stockfish.exe");
        assert!(!asset.as_os_str().is_empty());
        assert_eq!(
            resolve_writable_path("config.json"),
            PathBuf::from("config.json")
        );
    }
}
