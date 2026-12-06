use crate::engine::{EvalScore, StockfishEngine};
use crate::vision::PlayerColor;
use std::io;

pub const FULL_STRENGTH_DEPTH: u8 = 16;
const BEST_MOVE_CP_TOLERANCE: i32 = 25;
const MIN_WINNING_OR_EQUAL_CP: i32 = 50; // +0.50 pawns
const TRIVIAL_ADVANTAGE_CP: i32 = 500; // +5.00 pawns

/// Result of analyzing a single player move between two consecutive FEN states.
#[derive(Debug, Clone, PartialEq, Eq)]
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

    /// Updates `previous_fen` without running a depth-16 Stockfish search (used when Brilliant checking is disabled).
    pub fn sync_fen(&mut self, current_fen: &str) {
        self.previous_fen = Some(current_fen.to_string());
    }

    /// Processes a newly detected FEN string.
    /// Returns `Ok(Some(MoveAnalysis))` when a move by `self.player_color` is detected.
    pub fn process_fen(
        &mut self,
        current_fen: &str,
        engine: &mut StockfishEngine,
    ) -> io::Result<Option<MoveAnalysis>> {
        let Some(prev_fen) = self.previous_fen.clone() else {
            self.previous_fen = Some(current_fen.to_string());
            return Ok(None);
        };

        if board_placement(&prev_fen) == board_placement(current_fen) {
            return Ok(None);
        }

        // Only analyze when the player made a move (not when the opponent moved).
        let played_move = infer_uci_move(&prev_fen, current_fen, self.player_color);
        if played_move.is_none() {
            self.previous_fen = Some(current_fen.to_string());
            return Ok(None);
        }

        let material_before = material_balance(&prev_fen, self.player_color);
        let material_after = material_balance(current_fen, self.player_color);
        let material_delta = material_after - material_before;

        let piece_exposed_to_capture = parse_board(current_fen)
            .map(|board| has_exposed_or_undefended_piece(&board, self.player_color))
            .unwrap_or(false);

        let before_fen = with_active_color(&prev_fen, self.player_color);
        let after_fen = with_active_color(current_fen, opponent(self.player_color));

        // Temporarily switch Stockfish to full strength at depth 16, then restore LimitStrength.
        engine.set_limit_strength(false)?;
        let before_res = engine.analyze_fen_depth(&before_fen, FULL_STRENGTH_DEPTH);
        let after_res = before_res
            .as_ref()
            .ok()
            .map(|_| engine.analyze_fen_depth(&after_fen, FULL_STRENGTH_DEPTH));
        let restore_res = engine.set_limit_strength(true);

        let before_analysis = before_res?;
        let after_analysis = after_res.transpose()?.ok_or_else(|| {
            io::Error::new(io::ErrorKind::Other, "failed to analyze post-move position")
        })?;
        restore_res?;

        // UCI scores are from the side-to-move's perspective:
        // - before_fen has player to move -> keep sign
        // - after_fen has opponent to move -> negate sign
        let eval_before = before_analysis.evaluation;
        let eval_after = after_analysis.evaluation.map(negate_eval);

        let is_brilliant = evaluate_brilliant(
            played_move.as_deref(),
            &before_analysis.best_move,
            material_delta,
            piece_exposed_to_capture,
            eval_before,
            eval_after,
        );

        self.previous_fen = Some(current_fen.to_string());

        Ok(Some(MoveAnalysis {
            played_move,
            best_move: before_analysis.best_move,
            material_delta,
            piece_exposed_to_capture,
            eval_before,
            eval_after,
            is_brilliant,
        }))
    }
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
            if let Some(digit) = ch.to_digit(10) {
                c += digit as usize;
            } else {
                if c >= 8 {
                    return None;
                }
                board[r][c] = Some(ch);
                c += 1;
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
        return Some(format!(
            "{}{}",
            square_name(king_from.0, king_from.1),
            square_name(king_to.0, king_to.1)
        ));
    }

    if vacated.len() == 1 && arrived.len() == 1 {
        let (fr, fc, fp) = vacated[0];
        let (tr, tc, tp) = arrived[0];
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
pub fn has_exposed_or_undefended_piece(board: &[[Option<char>; 8]; 8], side: PlayerColor) -> bool {
    let opp = opponent(side);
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
            if let Some(min_attacker_val) = lowest_attacker_value(board, r, c, opp) {
                let defended = lowest_attacker_value(board, r, c, side).is_some();
                if !defended || min_attacker_val < val {
                    return true;
                }
            }
        }
    }
    false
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

/// Returns an instant Caro-Kann Defense book move when playing as Black in recognized lines.
pub fn caro_kann_book_move(fen: &str, player_color: PlayerColor) -> Option<&'static str> {
    if player_color != PlayerColor::Black {
        return None;
    }

    match board_placement(fen) {
        "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR" => Some("c7c6"),
        "rnbqkbnr/pp1ppppp/2p5/8/3PP3/8/PPP2PPP/RNBQKBNR" => Some("d7d5"),
        "rnbqkbnr/pp1ppppp/2p5/8/4P3/2N5/PPPP1PPP/R1BQKBNR" => Some("d7d5"),
        "rnbqkbnr/pp1ppppp/2p5/8/4P3/5N2/PPPP1PPP/RNBQKB1R" => Some("d7d5"),
        "rnbqkbnr/pp1ppppp/2p5/8/2P1P3/8/PP1P1PPP/RNBQKBNR" => Some("d7d5"),
        "rnbqkbnr/pp2pppp/2p5/3pP3/3P4/8/PPP2PPP/RNBQKBNR" => Some("c8f5"),
        "rnbqkbnr/pp2pppp/2p5/3p4/3PP3/2N5/PPP2PPP/R1BQKBNR" => Some("d5e4"),
        "rnbqkbnr/pp2pppp/2p5/3p4/3PP3/8/PPPN1PPP/R1BQKBNR" => Some("d5e4"),
        "rnbqkbnr/pp2pppp/2p5/3P4/3P4/8/PPP2PPP/RNBQKBNR" => Some("c6d5"),
        "rnbqkbnr/pp2pppp/2p5/3p4/3PP3/5P2/PPP3PP/RNBQKBNR" => Some("d5e4"),
        "rnbqkbnr/pp2pppp/2p5/3p4/4P3/2N2N2/PPPP1PPP/R1BQKB1R" => Some("c8g4"),
        "rn1qkbnr/pp2pppp/2p5/3pPb2/3P4/5N2/PPP2PPP/RNBQKB1R" => Some("e7e6"),
        "rnbqkbnr/pp2pppp/2p5/8/3PN3/8/PPP2PPP/R1BQKBNR" => Some("c8f5"),
        _ => None,
    }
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
    fn test_exposed_piece_detection() {
        // White queen on d5 attacked by Black pawn on e6 (undefended and higher value)
        let fen = "4k3/8/4p3/3Q4/8/8/8/4K3 b - - 0 1";
        let board = parse_board(fen).unwrap();
        assert!(has_exposed_or_undefended_piece(&board, PlayerColor::White));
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
    fn test_caro_kann_book_move() {
        let after_e4 = "rnbqkbnr/pppppppp/8/8/4P3/8/PPPP1PPP/RNBQKBNR b KQkq e3 0 1";
        assert_eq!(
            caro_kann_book_move(after_e4, PlayerColor::Black),
            Some("c7c6")
        );
        assert_eq!(caro_kann_book_move(after_e4, PlayerColor::White), None);

        let advance = "rnbqkbnr/pp2pppp/2p5/3pP3/3P4/8/PPP2PPP/RNBQKBNR b KQkq - 0 3";
        assert_eq!(
            caro_kann_book_move(advance, PlayerColor::Black),
            Some("c8f5")
        );
    }
}
