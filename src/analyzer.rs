use crate::engine::{EvalScore, StockfishEngine};
use crate::vision::PlayerColor;
use std::io;

pub const FULL_STRENGTH_DEPTH: u8 = 14;
const BEST_MOVE_CP_TOLERANCE: i32 = 25;
const MIN_WINNING_OR_EQUAL_CP: i32 = 50; // +0.50 pawns
const TRIVIAL_ADVANTAGE_CP: i32 = 500; // +5.00 pawns

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MoveRating {
    Brilliant,
    Great,
    Best,
    Excellent,
    Good,
    Book,
    Inaccuracy,
    Mistake,
    Blunder,
    Unrated,
}

impl MoveRating {
    pub fn symbol(self) -> &'static str {
        match self {
            MoveRating::Brilliant => "!!",
            MoveRating::Great => "!",
            MoveRating::Best => "*",
            MoveRating::Excellent => "+",
            MoveRating::Good => "o",
            MoveRating::Book => "B",
            MoveRating::Inaccuracy => "?!",
            MoveRating::Mistake => "?",
            MoveRating::Blunder => "??",
            MoveRating::Unrated => "·",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            MoveRating::Brilliant => "Brilliant",
            MoveRating::Great => "Great",
            MoveRating::Best => "Best",
            MoveRating::Excellent => "Excellent",
            MoveRating::Good => "Good",
            MoveRating::Book => "Book",
            MoveRating::Inaccuracy => "Inaccuracy",
            MoveRating::Mistake => "Mistake",
            MoveRating::Blunder => "Blunder",
            MoveRating::Unrated => "Unrated",
        }
    }

    pub fn color_rgb(self) -> (u8, u8, u8) {
        match self {
            MoveRating::Brilliant => (27, 172, 166),
            MoveRating::Great => (92, 139, 176),
            MoveRating::Best => (150, 188, 75),
            MoveRating::Excellent => (150, 188, 75),
            MoveRating::Good => (150, 175, 139),
            MoveRating::Book => (168, 136, 101),
            MoveRating::Inaccuracy => (240, 193, 92),
            MoveRating::Mistake => (230, 145, 44),
            MoveRating::Blunder => (202, 52, 49),
            MoveRating::Unrated => (148, 163, 184),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct RatingSummary {
    pub move_count: u32,
    pub accuracy_sum: f64,
    pub brilliant: u32,
    pub great: u32,
    pub best: u32,
    pub inaccuracy: u32,
    pub mistake: u32,
    pub blunder: u32,
    pub unrated: u32,
}

impl RatingSummary {
    pub fn record(&mut self, rating: MoveRating, accuracy: f64) {
        if rating == MoveRating::Unrated {
            self.unrated += 1;
            return;
        }
        self.move_count += 1;
        self.accuracy_sum += accuracy;
        match rating {
            MoveRating::Brilliant => self.brilliant += 1,
            MoveRating::Great => self.great += 1,
            MoveRating::Best | MoveRating::Excellent | MoveRating::Good | MoveRating::Book => {
                self.best += 1
            }
            MoveRating::Inaccuracy => self.inaccuracy += 1,
            MoveRating::Mistake => self.mistake += 1,
            MoveRating::Blunder => self.blunder += 1,
            MoveRating::Unrated => {}
        }
    }

    pub fn mean_accuracy(&self) -> f64 {
        if self.move_count == 0 {
            100.0
        } else {
            (self.accuracy_sum / self.move_count as f64).clamp(0.0, 100.0)
        }
    }
}

/// Result of analyzing a single player move between two consecutive FEN states.
#[derive(Debug, Clone, PartialEq)]
pub struct MoveAnalysis {
    /// Inferred UCI move played (e.g., `"e2e4"`), if uniquely identifiable.
    pub played_move: Option<String>,
    /// Engine's #1 best move in the position before the player moved.
    pub best_move: String,
    /// Material balance change for the player (`after - before`).
    pub material_delta: i32,
    /// Whether a player piece was left undefended or a higher-value piece is exposed to capture.
    pub piece_exposed_to_capture: bool,
    /// Full-strength evaluation before the move, from the player's perspective.
    pub eval_before: Option<EvalScore>,
    /// Full-strength evaluation after the move, from the player's perspective.
    pub eval_after: Option<EvalScore>,
    /// True if all three Brilliant (`!!`) conditions are satisfied.
    pub is_brilliant: bool,
    /// Overall move rating from Brilliant to Blunder.
    pub rating: MoveRating,
    /// Centipawn loss relative to best move (>= 0).
    pub cp_loss: i32,
    /// Per-move accuracy percentage in `[0.0, 100.0]`.
    pub accuracy: f64,
}

/// Pre-inferred played move ready for background rating evaluation.
#[derive(Debug, Clone)]
pub struct RatedMoveJob {
    pub before_fen: String,
    pub after_fen: String,
    pub played_move: String,
    pub is_book: bool,
}

/// Evaluates an already-inferred player move using its exact before/after positions.
pub fn rate_played_move(
    job: &RatedMoveJob,
    player_color: PlayerColor,
    engine: &mut StockfishEngine,
    stop_flag: Option<&std::sync::atomic::AtomicBool>,
) -> io::Result<MoveAnalysis> {
    let material_before = material_balance(&job.before_fen, player_color);
    let material_after = material_balance(&job.after_fen, player_color);
    let material_delta = material_after - material_before;

    let piece_exposed_to_capture = parse_board(&job.before_fen)
        .zip(parse_board(&job.after_fen))
        .is_some_and(|(before, after)| newly_exposed_piece(&before, &after, player_color));

    if job.is_book {
        return Ok(MoveAnalysis {
            played_move: Some(job.played_move.clone()),
            best_move: job.played_move.clone(),
            material_delta,
            piece_exposed_to_capture,
            eval_before: None,
            eval_after: None,
            is_brilliant: false,
            rating: MoveRating::Book,
            cp_loss: 0,
            accuracy: 100.0,
        });
    }

    let before_fen = with_active_color(&job.before_fen, player_color);
    let after_fen = with_active_color(&job.after_fen, opponent(player_color));

    // Temporarily switch Stockfish to full strength at depth 14 with MultiPV=2, then restore.
    engine.set_limit_strength(false)?;
    let before_res =
        engine.analyze_multipv_depth_cancellable(&before_fen, FULL_STRENGTH_DEPTH, 2, stop_flag);
    let after_res = before_res
        .as_ref()
        .ok()
        .map(|_| engine.analyze_fen_depth_cancellable(&after_fen, FULL_STRENGTH_DEPTH, stop_flag));
    let _ = engine.set_multipv(1);
    let restore_res = engine.set_limit_strength(true);

    let before_lines = before_res?;
    let top_before = before_lines.first().ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "failed to analyze pre-move position")
    })?;
    let second_eval = before_lines.get(1).and_then(|c| c.eval);
    let after_analysis = after_res.transpose()?.ok_or_else(|| {
        io::Error::new(io::ErrorKind::Other, "failed to analyze post-move position")
    })?;
    restore_res?;

    // UCI scores are from the side-to-move's perspective:
    // - before_fen has player to move -> keep sign
    // - after_fen has opponent to move -> negate sign
    let eval_before = top_before.eval;
    let eval_after = match (after_analysis.best_move.as_str(), after_analysis.evaluation) {
        ("(none)", Some(EvalScore::Mate(0))) => Some(EvalScore::Mate(1)),
        (_, score) => score.map(negate_eval),
    };

    let (rating, cp_loss, accuracy) = classify_move(
        Some(job.played_move.as_str()),
        &top_before.uci_move,
        second_eval,
        material_delta,
        piece_exposed_to_capture,
        eval_before,
        eval_after,
        job.is_book,
    );
    let is_brilliant = rating == MoveRating::Brilliant;

    Ok(MoveAnalysis {
        played_move: Some(job.played_move.clone()),
        best_move: top_before.uci_move.clone(),
        material_delta,
        piece_exposed_to_capture,
        eval_before,
        eval_after,
        is_brilliant,
        rating,
        cp_loss,
        accuracy,
    })
}

/// Tracks consecutive FEN states detected from the screen and evaluates player moves.
pub struct MoveAnalyzer {
    player_color: PlayerColor,
    previous_fen: Option<String>,
}

impl MoveAnalyzer {
    pub fn new(player_color: PlayerColor) -> Self {
        Self {
            player_color,
            previous_fen: None,
        }
    }

    /// Processes a newly detected FEN string.
    /// Returns `Ok(Some(MoveAnalysis))` when a move by `self.player_color` is detected.
    pub fn process_fen(
        &mut self,
        current_fen: &str,
        engine: &mut StockfishEngine,
    ) -> io::Result<Option<MoveAnalysis>> {
        self.process_fen_with_book(current_fen, engine, false, None)
    }

    pub fn process_fen_with_book(
        &mut self,
        current_fen: &str,
        engine: &mut StockfishEngine,
        is_book: bool,
        stop_flag: Option<&std::sync::atomic::AtomicBool>,
    ) -> io::Result<Option<MoveAnalysis>> {
        let Some(prev_fen) = self.previous_fen.clone() else {
            self.previous_fen = Some(current_fen.to_string());
            return Ok(None);
        };

        if board_placement(&prev_fen) == board_placement(current_fen) {
            return Ok(None);
        }

        // Only analyze when the player made a move (not when the opponent moved).
        let Some(played_move) = infer_uci_move(&prev_fen, current_fen, self.player_color) else {
            self.previous_fen = Some(current_fen.to_string());
            return Ok(None);
        };
        self.previous_fen = Some(current_fen.to_string());

        let job = RatedMoveJob {
            before_fen: prev_fen,
            after_fen: current_fen.to_string(),
            played_move,
            is_book,
        };
        rate_played_move(&job, self.player_color, engine, stop_flag).map(Some)
    }
}

pub fn win_percent(score: EvalScore) -> f64 {
    let cp = match score {
        EvalScore::Centipawns(c) => c as f64,
        EvalScore::Mate(m) => {
            if m > 0 {
                return 100.0;
            } else {
                return 0.0;
            }
        }
    };
    50.0 + 50.0 * (2.0 / (1.0 + (-0.00368208 * cp).exp()) - 1.0)
}

pub fn move_accuracy_pct(before: EvalScore, after: EvalScore) -> f64 {
    let wp_before = win_percent(before);
    let wp_after = win_percent(after);
    let loss = (wp_before - wp_after).max(0.0);
    let raw = 103.1668 * (-0.04354 * loss).exp() - 3.1669;
    raw.clamp(0.0, 100.0)
}

fn eval_to_cp_i32(score: EvalScore) -> i32 {
    match score {
        EvalScore::Centipawns(c) => c,
        EvalScore::Mate(m) => {
            if m > 0 {
                10_000 - m.min(99) * 10
            } else {
                -10_000 + (-m).min(99) * 10
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn classify_move(
    played_move: Option<&str>,
    best_move: &str,
    second_eval: Option<EvalScore>,
    material_delta: i32,
    piece_exposed: bool,
    eval_before: Option<EvalScore>,
    eval_after: Option<EvalScore>,
    is_book: bool,
) -> (MoveRating, i32, f64) {
    if is_book {
        return (MoveRating::Book, 0, 100.0);
    }

    let (Some(b), Some(a)) = (eval_before, eval_after) else {
        if !best_move.is_empty() && played_move == Some(best_move) {
            return (MoveRating::Best, 0, 100.0);
        }
        return (MoveRating::Unrated, 0, 0.0);
    };

    let cp_loss = (eval_to_cp_i32(b) - eval_to_cp_i32(a)).max(0);
    let accuracy = move_accuracy_pct(b, a);

    if evaluate_brilliant(
        played_move,
        best_move,
        material_delta,
        piece_exposed,
        eval_before,
        eval_after,
    ) {
        return (MoveRating::Brilliant, cp_loss, accuracy.max(96.0));
    }

    if played_move == Some(best_move) {
        if let (Some(b), Some(s)) = (eval_before, second_eval) {
            let b_cp = eval_to_cp_i32(b);
            let s_cp = eval_to_cp_i32(s);
            if b_cp - s_cp >= 140 && b_cp < 600 {
                return (MoveRating::Great, cp_loss, accuracy.max(97.0));
            }
        }
        return (MoveRating::Best, cp_loss, accuracy.max(95.0));
    }

    let rating = if cp_loss <= 10 {
        MoveRating::Best
    } else if cp_loss <= 30 {
        MoveRating::Excellent
    } else if cp_loss <= 65 {
        MoveRating::Good
    } else if cp_loss <= 130 {
        MoveRating::Inaccuracy
    } else if cp_loss <= 250 {
        MoveRating::Mistake
    } else {
        MoveRating::Blunder
    };

    (rating, cp_loss, accuracy)
}

/// Checks whether a move meets the criteria for a brilliant move (`!!`).
pub fn evaluate_brilliant(
    played_move: Option<&str>,
    best_move: &str,
    material_delta: i32,
    piece_exposed_to_capture: bool,
    eval_before: Option<EvalScore>,
    eval_after: Option<EvalScore>,
) -> bool {
    let is_top_or_near_best = played_move == Some(best_move)
        || match (eval_before, eval_after) {
            (Some(EvalScore::Centipawns(before)), Some(EvalScore::Centipawns(after))) => {
                (before - after) <= BEST_MOVE_CP_TOLERANCE
            }
            (Some(EvalScore::Mate(b)), Some(EvalScore::Mate(a))) if b > 0 && a > 0 => true,
            (_, Some(EvalScore::Mate(a))) if a > 0 => true,
            _ => false,
        };

    let sacrificed_material = material_delta <= -1 || piece_exposed_to_capture;

    let still_winning_or_equal = match eval_after {
        Some(EvalScore::Centipawns(cp)) => cp >= MIN_WINNING_OR_EQUAL_CP,
        Some(EvalScore::Mate(m)) => m > 0,
        None => false,
    };

    let not_already_trivial = match eval_before {
        Some(EvalScore::Centipawns(cp)) => cp < TRIVIAL_ADVANTAGE_CP,
        Some(EvalScore::Mate(m)) => m <= 0,
        None => true,
    };

    is_top_or_near_best && sacrificed_material && still_winning_or_equal && not_already_trivial
}

/// Standard piece values: P=1, N=3, B=3, R=5, Q=9, K=0.
pub fn piece_value(piece: char) -> i32 {
    match piece.to_ascii_uppercase() {
        'P' => 1,
        'N' | 'B' => 3,
        'R' => 5,
        'Q' => 9,
        _ => 0,
    }
}

/// Computes net material balance (`player_material - opponent_material`) from a FEN string.
pub fn material_balance(fen: &str, player: PlayerColor) -> i32 {
    let placement = board_placement(fen);
    let mut white_total = 0;
    let mut black_total = 0;

    for ch in placement.chars() {
        if ch.is_ascii_uppercase() {
            white_total += piece_value(ch);
        } else if ch.is_ascii_lowercase() {
            black_total += piece_value(ch);
        }
    }

    match player {
        PlayerColor::White => white_total - black_total,
        PlayerColor::Black => black_total - white_total,
    }
}

fn board_placement(fen: &str) -> &str {
    fen.split_whitespace().next().unwrap_or(fen)
}

fn opponent(color: PlayerColor) -> PlayerColor {
    match color {
        PlayerColor::White => PlayerColor::Black,
        PlayerColor::Black => PlayerColor::White,
    }
}

fn negate_eval(score: EvalScore) -> EvalScore {
    match score {
        EvalScore::Centipawns(cp) => EvalScore::Centipawns(-cp),
        EvalScore::Mate(m) => EvalScore::Mate(-m),
    }
}

fn with_active_color(fen: &str, active: PlayerColor) -> String {
    let mut parts: Vec<&str> = fen.split_whitespace().collect();
    if parts.is_empty() {
        return fen.to_string();
    }
    let color_str = match active {
        PlayerColor::White => "w",
        PlayerColor::Black => "b",
    };
    if parts.len() >= 2 {
        parts[1] = color_str;
        parts.join(" ")
    } else {
        format!("{} {} - - 0 1", parts[0], color_str)
    }
}

fn is_piece_of(piece: char, side: PlayerColor) -> bool {
    match side {
        PlayerColor::White => piece.is_ascii_uppercase(),
        PlayerColor::Black => piece.is_ascii_lowercase(),
    }
}

/// Parses the piece-placement field of a FEN into an 8x8 board (`[row 0 = rank 8][col 0 = file a]`).
pub fn parse_board(fen: &str) -> Option<[[Option<char>; 8]; 8]> {
    let mut board = [[None; 8]; 8];
    let ranks: Vec<&str> = board_placement(fen).split('/').collect();
    if ranks.len() != 8 {
        return None;
    }

    for (r, rank_str) in ranks.iter().enumerate() {
        let mut c = 0usize;
        for ch in rank_str.chars() {
            if matches!(ch, '1'..='8') {
                c += (ch as u8 - b'0') as usize;
            } else if "prnbqkPRNBQK".contains(ch) {
                if c >= 8 {
                    return None;
                }
                board[r][c] = Some(ch);
                c += 1;
            } else {
                return None;
            }
        }
        if c != 8 {
            return None;
        }
    }

    Some(board)
}

fn square_name(row: usize, col: usize) -> String {
    let file = (b'a' + col as u8) as char;
    let rank = (b'8' - row as u8) as char;
    format!("{}{}", file, rank)
}

/// Infers a UCI move (e.g., `"e2e4"`, `"e1g1"`, `"e7e8q"`) made by `mover` between two FENs.
pub fn infer_uci_move(prev_fen: &str, curr_fen: &str, mover: PlayerColor) -> Option<String> {
    let prev = parse_board(prev_fen)?;
    let curr = parse_board(curr_fen)?;

    let mut vacated = Vec::new();
    let mut arrived = Vec::new();
    let mut opp_arrived = 0usize;
    let opp = opponent(mover);

    for r in 0..8 {
        for c in 0..8 {
            if prev[r][c] == curr[r][c] {
                continue;
            }
            if let Some(p) = prev[r][c] {
                if is_piece_of(p, mover) && !curr[r][c].is_some_and(|np| is_piece_of(np, mover)) {
                    vacated.push((r, c, p));
                }
            }
            if let Some(p) = curr[r][c] {
                if is_piece_of(p, mover) && !prev[r][c].is_some_and(|op| is_piece_of(op, mover)) {
                    arrived.push((r, c, p));
                } else if is_piece_of(p, opp) && prev[r][c] != Some(p) {
                    opp_arrived += 1;
                }
            }
        }
    }

    // If an opponent piece also arrived on a new square, two half-moves occurred (not a single move by `mover`).
    if opp_arrived > 0 {
        return None;
    }

    // Castling: king and rook both vacate and arrive.
    if vacated.len() == 2 && arrived.len() == 2 {
        let king_from = vacated.iter().find(|(_, _, p)| p.eq_ignore_ascii_case(&'K'))?;
        let king_to = arrived.iter().find(|(_, _, p)| p.eq_ignore_ascii_case(&'K'))?;
        let row = if matches!(mover, PlayerColor::White) { 7 } else { 0 };
        if (king_from.0, king_from.1) != (row, 4) || king_to.0 != row || !matches!(king_to.1, 2 | 6) {
            return None;
        }
        let (rook_from, rook_to) = if king_to.1 == 2 { (0, 3) } else { (7, 5) };
        let rook = if row == 7 { 'R' } else { 'r' };
        let mut expected = prev;
        if prev[row][rook_from] != Some(rook) || prev[row][king_to.1].is_some() || prev[row][rook_to].is_some() {
            return None;
        }
        expected[row][4] = None;
        expected[row][rook_from] = None;
        expected[row][king_to.1] = Some(king_from.2);
        expected[row][rook_to] = Some(rook);
        if expected != curr { return None; }
        return Some(format!(
            "{}{}",
            square_name(king_from.0, king_from.1),
            square_name(king_to.0, king_to.1)
        ));
    }

    if vacated.len() == 1 && arrived.len() == 1 {
        let (fr, fc, fp) = vacated[0];
        let (tr, tc, tp) = arrived[0];
        let mut expected = prev;
        expected[fr][fc] = None;
        expected[tr][tc] = Some(tp);
        if fp.eq_ignore_ascii_case(&'P') {
            let white = matches!(mover, PlayerColor::White);
            let forward = if white { fr as i32 - tr as i32 } else { tr as i32 - fr as i32 };
            let promotion = tr == if white { 0 } else { 7 };
            if promotion && !"QRBN".contains(tp.to_ascii_uppercase()) || !promotion && fp != tp {
                return None;
            }
            if fc == tc {
                let double = forward == 2 && fr == if white { 6 } else { 1 }
                    && prev[(fr + tr) / 2][fc].is_none();
                if prev[tr][tc].is_some() || (forward != 1 && !double) { return None; }
            } else {
                if fc.abs_diff(tc) != 1 || forward != 1 { return None; }
                if prev[tr][tc].is_none() {
                    if fr != if white { 3 } else { 4 } || prev[fr][tc] != Some(if white { 'p' } else { 'P' }) {
                        return None;
                    }
                    expected[fr][tc] = None;
                }
            }
        } else if fp != tp || !crate::explain::can_piece_reach_square(&prev, fr, fc, tr, tc, fp) {
            return None;
        }
        if expected != curr { return None; }
        let mut uci = format!("{}{}", square_name(fr, fc), square_name(tr, tc));
        if fp.eq_ignore_ascii_case(&'P') && !tp.eq_ignore_ascii_case(&'P') {
            uci.push(tp.to_ascii_lowercase());
        }
        return Some(uci);
    }

    None
}

/// Returns true if any non-king piece of `side` (value >= 3) is attacked by the opponent and either
/// undefended or attacked by a strictly lower-value opponent piece.
fn newly_exposed_piece(before: &[[Option<char>; 8]; 8], board: &[[Option<char>; 8]; 8], side: PlayerColor) -> bool {
    for r in 0..8 {
        for c in 0..8 {
            let Some(piece) = board[r][c] else {
                continue;
            };
            if !is_piece_of(piece, side) {
                continue;
            }
            let val = piece_value(piece);
            if val < 3 {
                continue;
            }
            let exposed = |position: &[[Option<char>; 8]; 8]| {
                lowest_attacker_value(position, r, c, opponent(side)).is_some_and(|attacker| {
                    attacker < val || !is_square_attacked(position, r, c, side)
                })
            };
            if exposed(board) && (before[r][c] != Some(piece) || !exposed(before)) {
                return true;
            }
        }
    }
    false
}

pub fn is_square_attacked(
    board: &[[Option<char>; 8]; 8],
    target_r: usize,
    target_c: usize,
    attacker_side: PlayerColor,
) -> bool {
    lowest_attacker_value(board, target_r, target_c, attacker_side).is_some()
}

pub fn lowest_attacker_value_pub(
    board: &[[Option<char>; 8]; 8],
    target_r: usize,
    target_c: usize,
    attacker_side: PlayerColor,
) -> Option<i32> {
    lowest_attacker_value(board, target_r, target_c, attacker_side)
}

/// Returns the lowest piece value among all pieces of `attacker_side` attacking `(target_r, target_c)`.
fn lowest_attacker_value(
    board: &[[Option<char>; 8]; 8],
    target_r: usize,
    target_c: usize,
    attacker_side: PlayerColor,
) -> Option<i32> {
    let mut best: Option<i32> = None;
    let mut record = |val: i32| {
        best = Some(match best {
            Some(curr) => curr.min(val),
            None => val,
        });
    };

    let tr = target_r as isize;
    let tc = target_c as isize;

    // Pawn attacks
    let pawn_row = match attacker_side {
        PlayerColor::White => tr + 1, // White pawns attack upward (decreasing row index)
        PlayerColor::Black => tr - 1, // Black pawns attack downward (increasing row index)
    };
    for dc in [-1isize, 1] {
        if let Some(p) = get_piece(board, pawn_row, tc + dc) {
            if is_piece_of(p, attacker_side) && p.eq_ignore_ascii_case(&'P') {
                record(1);
            }
        }
    }

    // Knight attacks
    const KNIGHT_OFFSETS: [(isize, isize); 8] = [
        (-2, -1),
        (-2, 1),
        (-1, -2),
        (-1, 2),
        (1, -2),
        (1, 2),
        (2, -1),
        (2, 1),
    ];
    for (dr, dc) in KNIGHT_OFFSETS {
        if let Some(p) = get_piece(board, tr + dr, tc + dc) {
            if is_piece_of(p, attacker_side) && p.eq_ignore_ascii_case(&'N') {
                record(3);
            }
        }
    }

    // Diagonal sliders (Bishop / Queen)
    for (dr, dc) in [(-1, -1), (-1, 1), (1, -1), (1, 1)] {
        if let Some(p) = first_piece_along_ray(board, tr, tc, dr, dc) {
            if is_piece_of(p, attacker_side) {
                if p.eq_ignore_ascii_case(&'B') {
                    record(3);
                } else if p.eq_ignore_ascii_case(&'Q') {
                    record(9);
                }
            }
        }
    }

    // Orthogonal sliders (Rook / Queen)
    for (dr, dc) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
        if let Some(p) = first_piece_along_ray(board, tr, tc, dr, dc) {
            if is_piece_of(p, attacker_side) {
                if p.eq_ignore_ascii_case(&'R') {
                    record(5);
                } else if p.eq_ignore_ascii_case(&'Q') {
                    record(9);
                }
            }
        }
    }

    // King attacks
    for dr in -1..=1 {
        for dc in -1..=1 {
            if dr == 0 && dc == 0 {
                continue;
            }
            if let Some(p) = get_piece(board, tr + dr, tc + dc) {
                if is_piece_of(p, attacker_side) && p.eq_ignore_ascii_case(&'K') {
                    record(100);
                }
            }
        }
    }

    best
}

fn get_piece(board: &[[Option<char>; 8]; 8], r: isize, c: isize) -> Option<char> {
    if (0..8).contains(&r) && (0..8).contains(&c) {
        board[r as usize][c as usize]
    } else {
        None
    }
}

fn first_piece_along_ray(
    board: &[[Option<char>; 8]; 8],
    start_r: isize,
    start_c: isize,
    dr: isize,
    dc: isize,
) -> Option<char> {
    let mut r = start_r + dr;
    let mut c = start_c + dc;
    while (0..8).contains(&r) && (0..8).contains(&c) {
        if let Some(p) = board[r as usize][c as usize] {
            return Some(p);
        }
        r += dr;
        c += dc;
    }
    None
}



#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_material_balance() {
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        assert_eq!(material_balance(start, PlayerColor::White), 0);

        // White is down a knight (3 points)
        let down_knight = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/R1BQKBNR w KQkq - 0 1";
        assert_eq!(material_balance(down_knight, PlayerColor::White), -3);
        assert_eq!(material_balance(down_knight, PlayerColor::Black), 3);
    }

    #[test]
    fn test_infer_uci_move() {
        let before = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let after = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq - 0 1";
        assert_eq!(
            infer_uci_move(before, after, PlayerColor::White).as_deref(),
            Some("e2e4")
        );
        assert_eq!(infer_uci_move(before, after, PlayerColor::Black), None);

        // If both White and Black moved between two frames, infer_uci_move must return None
        let both_moved = "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2";
        assert_eq!(infer_uci_move(before, both_moved, PlayerColor::White), None);
    }

    #[test]
    fn infer_special_moves_and_reject_extra_disappearances() {
        for (before, after, expected) in [
            ("4k3/8/8/3pP3/8/8/8/4K3", "4k3/8/3P4/8/8/8/8/4K3", Some("e5d6")),
            ("4k3/P7/8/8/8/8/8/4K3", "N3k3/8/8/8/8/8/8/4K3", Some("a7a8n")),
            ("4k3/8/8/8/8/8/8/R3K3", "4k3/8/8/8/8/8/8/2KR4", Some("e1c1")),
            ("4k3/8/8/3pP3/8/8/8/4K3", "4k3/8/4P3/8/8/8/8/4K3", None),
        ] {
            assert_eq!(infer_uci_move(before, after, PlayerColor::White).as_deref(), expected);
        }
    }

    #[test]
    fn test_exposed_piece_detection() {
        // White queen on d5 attacked by Black pawn on e6 (undefended and higher value)
        let fen = "4k3/8/4p3/3Q4/8/8/8/4K3 b - - 0 1";
        let board = parse_board(fen).unwrap();
        assert!(newly_exposed_piece(&[[None; 8]; 8], &board, PlayerColor::White));
        assert!(!newly_exposed_piece(&board, &board, PlayerColor::White));
    }

    #[test]
    fn test_evaluate_brilliant_all_conditions() {
        // #1 best move, sacrificed a piece (exposed), eval stays +2.10, before was +1.80 (not trivial)
        assert!(evaluate_brilliant(
            Some("d5f7"),
            "d5f7",
            -3,
            true,
            Some(EvalScore::Centipawns(180)),
            Some(EvalScore::Centipawns(210)),
        ));

        // Fails if position was already trivial (+6.00 before)
        assert!(!evaluate_brilliant(
            Some("d5f7"),
            "d5f7",
            -3,
            true,
            Some(EvalScore::Centipawns(600)),
            Some(EvalScore::Centipawns(620)),
        ));

        // Fails if no sacrifice occurred
        assert!(!evaluate_brilliant(
            Some("e2e4"),
            "e2e4",
            0,
            false,
            Some(EvalScore::Centipawns(30)),
            Some(EvalScore::Centipawns(60)),
        ));
    }

    #[test]
    fn test_classify_all_move_ratings() {
        assert_eq!(
            classify_move(Some("e2e4"), "d2d4", None, 0, false, None, None, true).0,
            MoveRating::Book
        );
        assert_eq!(
            classify_move(
                Some("d5f7"),
                "d5f7",
                Some(EvalScore::Centipawns(100)),
                -3,
                true,
                Some(EvalScore::Centipawns(180)),
                Some(EvalScore::Centipawns(210)),
                false,
            )
            .0,
            MoveRating::Brilliant
        );
        assert_eq!(
            classify_move(
                Some("e4d5"),
                "e4d5",
                Some(EvalScore::Centipawns(-90)),
                0,
                false,
                Some(EvalScore::Centipawns(120)),
                Some(EvalScore::Centipawns(120)),
                false,
            )
            .0,
            MoveRating::Great
        );
        assert_eq!(
            classify_move(
                Some("g1f3"),
                "g1f3",
                Some(EvalScore::Centipawns(30)),
                0,
                false,
                Some(EvalScore::Centipawns(45)),
                Some(EvalScore::Centipawns(45)),
                false,
            )
            .0,
            MoveRating::Best
        );
        assert_eq!(
            classify_move(
                Some("a2a3"),
                "g1f3",
                None,
                0,
                false,
                Some(EvalScore::Centipawns(50)),
                Some(EvalScore::Centipawns(28)),
                false,
            )
            .0,
            MoveRating::Excellent
        );
        assert_eq!(
            classify_move(
                Some("a2a3"),
                "g1f3",
                None,
                0,
                false,
                Some(EvalScore::Centipawns(50)),
                Some(EvalScore::Centipawns(0)),
                false,
            )
            .0,
            MoveRating::Good
        );
        assert_eq!(
            classify_move(
                Some("a2a3"),
                "g1f3",
                None,
                0,
                false,
                Some(EvalScore::Centipawns(50)),
                Some(EvalScore::Centipawns(-40)),
                false,
            )
            .0,
            MoveRating::Inaccuracy
        );
        assert_eq!(
            classify_move(
                Some("a2a3"),
                "g1f3",
                None,
                0,
                false,
                Some(EvalScore::Centipawns(50)),
                Some(EvalScore::Centipawns(-120)),
                false,
            )
            .0,
            MoveRating::Mistake
        );
        let (blunder, loss, acc) = classify_move(
            Some("d1h5"),
            "g1f3",
            None,
            0,
            false,
            Some(EvalScore::Centipawns(60)),
            Some(EvalScore::Centipawns(-350)),
            false,
        );
        assert_eq!(blunder, MoveRating::Blunder);
        assert_eq!(loss, 410);
        assert!(acc < 50.0);
    }

    #[test]
    fn missing_evals_rate_unrated_and_preserve_best_move() {
        let (rating, loss, acc) = classify_move(
            Some("a2a3"),
            "e2e4",
            None,
            0,
            false,
            None,
            Some(EvalScore::Centipawns(25)),
            false,
        );
        assert_eq!(rating, MoveRating::Unrated);
        assert_eq!(loss, 0);
        assert_eq!(acc, 0.0);

        let (matched, m_loss, m_acc) = classify_move(
            Some("e2e4"),
            "e2e4",
            None,
            0,
            false,
            Some(EvalScore::Centipawns(30)),
            None,
            false,
        );
        assert_eq!(matched, MoveRating::Best);
        assert_eq!(m_loss, 0);
        assert_eq!(m_acc, 100.0);

        let mut summary = RatingSummary::default();
        summary.record(MoveRating::Best, 100.0);
        summary.record(MoveRating::Unrated, 0.0);
        summary.record(MoveRating::Unrated, 85.0);
        assert_eq!(summary.move_count, 1);
        assert_eq!(summary.unrated, 2);
        assert_eq!(summary.mean_accuracy(), 100.0);
    }

    #[test]
    #[ignore = "requires the bundled Stockfish executable"]
    fn measure_fast_game_rating_backlog() {
        use std::collections::VecDeque;
        use std::sync::{Arc, Condvar, Mutex, atomic::AtomicBool};
        use std::time::{Duration, Instant};

        let jobs = [
            RatedMoveJob {
                before_fen: "rnbqkbnr/pppp1ppp/8/4p3/4P3/8/PPPP1PPP/RNBQKBNR w KQkq - 0 2".into(),
                after_fen: "rnbqkbnr/pppp1ppp/8/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R b KQkq - 1 2".into(),
                played_move: "g1f3".into(),
                is_book: false,
            },
            RatedMoveJob {
                before_fen: "r1bqkbnr/pppp1ppp/2n5/4p3/4P3/5N2/PPPP1PPP/RNBQKB1R w KQkq - 2 3".into(),
                after_fen: "r1bqkbnr/pppp1ppp/2n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 3 3".into(),
                played_move: "f1b5".into(),
                is_book: false,
            },
            RatedMoveJob {
                before_fen: "r1bqkbnr/1ppp1ppp/p1n5/1B2p3/4P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 0 4".into(),
                after_fen: "r1bqkbnr/1ppp1ppp/p1n5/4p3/B3P3/5N2/PPPP1PPP/RNBQK2R b KQkq - 1 4".into(),
                played_move: "b5a4".into(),
                is_book: false,
            },
            RatedMoveJob {
                before_fen: "r1bqkb1r/1ppp1ppp/p1n2n2/4p3/B3P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 2 5".into(),
                after_fen: "r1bqkb1r/1ppp1ppp/p1n2n2/4p3/B3P3/5N2/PPPP1PPP/RNBQ1RK1 b kq - 3 5".into(),
                played_move: "e1g1".into(),
                is_book: false,
            },
        ];

        let queue = Arc::new((Mutex::new(VecDeque::from(jobs)), Condvar::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let summary = Arc::new(Mutex::new(RatingSummary::default()));
        let peak_pending = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let q = Arc::clone(&queue);
        let s = Arc::clone(&stop);
        let sum = Arc::clone(&summary);
        let peak = Arc::clone(&peak_pending);
        let started = Instant::now();
        let worker = std::thread::spawn(move || {
            let mut sf = StockfishEngine::spawn().unwrap();
            sf.init_uci().unwrap();
            let _ = sf.configure_resources(2, 64);
            loop {
                let job = {
                    let (lock, _) = &*q;
                    let mut guard = lock.lock().unwrap();
                    let pending = guard.len();
                    peak.fetch_max(pending, std::sync::atomic::Ordering::Relaxed);
                    guard.pop_front()
                };
                let Some(job) = job else { break };
                if let Ok(a) = rate_played_move(&job, PlayerColor::White, &mut sf, Some(&s)) {
                    sum.lock().unwrap().record(a.rating, a.accuracy);
                }
            }
        });
        worker.join().unwrap();
        let elapsed = started.elapsed();
        let guard = summary.lock().unwrap();
        assert_eq!(guard.move_count, 4);
        assert!(peak_pending.load(std::sync::atomic::Ordering::Relaxed) >= 4);
        assert!(elapsed < Duration::from_secs(15), "took {:?}", elapsed);
        println!("Fast-game 4-move rating burst finished in {:?}, acc={:.1}%", elapsed, guard.mean_accuracy());
    }
}
