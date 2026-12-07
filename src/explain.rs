use crate::analyzer::{is_square_attacked, lowest_attacker_value_pub, parse_board, piece_value};
use crate::engine::EvalScore;
use crate::vision::PlayerColor;

#[derive(Debug, Clone)]
pub struct MoveExplanation {
    #[allow(dead_code)]
    pub uci: String,
    pub san: String,
    pub headline: String,
    pub reasons: Vec<String>,
    pub pv_san: String,
    pub eval_text: String,
    pub extra_tag: Option<String>,
}

fn opponent(side: PlayerColor) -> PlayerColor {
    match side {
        PlayerColor::White => PlayerColor::Black,
        PlayerColor::Black => PlayerColor::White,
    }
}

fn is_piece_of(piece: char, side: PlayerColor) -> bool {
    match side {
        PlayerColor::White => piece.is_ascii_uppercase(),
        PlayerColor::Black => piece.is_ascii_lowercase(),
    }
}

fn piece_label(piece: char) -> &'static str {
    match piece.to_ascii_uppercase() {
        'P' => "Pawn",
        'N' => "Knight",
        'B' => "Bishop",
        'R' => "Rook",
        'Q' => "Queen",
        'K' => "King",
        _ => "Piece",
    }
}

fn parse_sq(sq: &str) -> Option<(usize, usize)> {
    let b = sq.as_bytes();
    if b.len() < 2 {
        return None;
    }
    let file = b[0].checked_sub(b'a')? as usize;
    let rank = b[1].checked_sub(b'1')? as usize;
    if file >= 8 || rank >= 8 {
        return None;
    }
    Some((7 - rank, file))
}

fn sq_name(r: usize, c: usize) -> String {
    let f = (b'a' + c as u8) as char;
    let rk = (b'8' - r as u8) as char;
    format!("{}{}", f, rk)
}

fn find_king(board: &[[Option<char>; 8]; 8], side: PlayerColor) -> Option<(usize, usize)> {
    let target = match side {
        PlayerColor::White => 'K',
        PlayerColor::Black => 'k',
    };
    for r in 0..8 {
        for c in 0..8 {
            if board[r][c] == Some(target) {
                return Some((r, c));
            }
        }
    }
    None
}

pub(crate) fn can_piece_reach_square(
    board: &[[Option<char>; 8]; 8],
    fr: usize,
    fc: usize,
    tr: usize,
    tc: usize,
    piece: char,
) -> bool {
    if fr == tr && fc == tc {
        return false;
    }
    let dr = tr as isize - fr as isize;
    let dc = tc as isize - fc as isize;
    let adr = dr.abs();
    let adc = dc.abs();

    match piece.to_ascii_uppercase() {
        'N' => (adr == 2 && adc == 1) || (adr == 1 && adc == 2),
        'K' => adr <= 1 && adc <= 1,
        'B' => {
            if adr != adc {
                return false;
            }
            path_clear(board, fr, fc, tr, tc)
        }
        'R' => {
            if dr != 0 && dc != 0 {
                return false;
            }
            path_clear(board, fr, fc, tr, tc)
        }
        'Q' => {
            if dr != 0 && dc != 0 && adr != adc {
                return false;
            }
            path_clear(board, fr, fc, tr, tc)
        }
        'P' => {
            let dir: isize = if piece.is_ascii_uppercase() { -1 } else { 1 };
            dr == dir && adc == 1
        }
        _ => false,
    }
}

fn path_clear(
    board: &[[Option<char>; 8]; 8],
    fr: usize,
    fc: usize,
    tr: usize,
    tc: usize,
) -> bool {
    let sr = (tr as isize - fr as isize).signum();
    let sc = (tc as isize - fc as isize).signum();
    let mut r = fr as isize + sr;
    let mut c = fc as isize + sc;
    while (r, c) != (tr as isize, tc as isize) {
        if !(0..8).contains(&r) || !(0..8).contains(&c) {
            return false;
        }
        if board[r as usize][c as usize].is_some() {
            return false;
        }
        r += sr;
        c += sc;
    }
    true
}

fn is_legal_non_castling_move(
    board: &[[Option<char>; 8]; 8],
    fr: usize,
    fc: usize,
    tr: usize,
    tc: usize,
    mover: PlayerColor,
    ep_sq: Option<(usize, usize)>,
) -> bool {
    let Some(piece) = board[fr][fc] else {
        return false;
    };
    if !is_piece_of(piece, mover) || (fr == tr && fc == tc) {
        return false;
    }
    if board[tr][tc].is_some_and(|p| is_piece_of(p, mover)) {
        return false;
    }

    let mut is_ep = false;
    if piece.eq_ignore_ascii_case(&'P') {
        let white = matches!(mover, PlayerColor::White);
        let dir = if white { -1isize } else { 1isize };
        let dr = tr as isize - fr as isize;
        let dc = fc.abs_diff(tc);
        if dc == 0 {
            if board[tr][tc].is_some() {
                return false;
            }
            if dr == dir {
                // valid single push
            } else if dr == 2 * dir && fr == if white { 6 } else { 1 } {
                let mid = (fr as isize + dir) as usize;
                if board[mid][fc].is_some() {
                    return false;
                }
            } else {
                return false;
            }
        } else if dc == 1 && dr == dir {
            if board[tr][tc].is_some() {
                // valid diagonal capture
            } else if ep_sq == Some((tr, tc))
                && board[fr][tc] == Some(if white { 'p' } else { 'P' })
            {
                is_ep = true;
            } else {
                return false;
            }
        } else {
            return false;
        }
    } else if !can_piece_reach_square(board, fr, fc, tr, tc, piece) {
        return false;
    }

    let mut scratch = *board;
    scratch[fr][fc] = None;
    if is_ep {
        scratch[fr][tc] = None;
    }
    scratch[tr][tc] = Some(piece);
    find_king(&scratch, mover).is_some_and(|(kr, kc)| {
        !is_square_attacked(&scratch, kr, kc, opponent(mover))
    })
}

pub fn has_any_legal_move(board: &[[Option<char>; 8]; 8], side: PlayerColor) -> bool {
    for fr in 0..8 {
        for fc in 0..8 {
            if !board[fr][fc].is_some_and(|p| is_piece_of(p, side)) {
                continue;
            }
            for tr in 0..8 {
                for tc in 0..8 {
                    if is_legal_non_castling_move(board, fr, fc, tr, tc, side, None) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Checks whether `uci` is legal in the full `fen` (including castling rights and king safety).
pub fn is_legal_uci_move_in_fen(fen: &str, uci: &str) -> bool {
    let Some(board) = parse_board(fen) else {
        return false;
    };
    if !uci.is_ascii() || !(4..=5).contains(&uci.len()) {
        return false;
    }
    let Some((fr, fc)) = parse_sq(&uci[0..2]) else {
        return false;
    };
    let Some((tr, tc)) = parse_sq(&uci[2..4]) else {
        return false;
    };
    let mut parts = fen.split_whitespace();
    let _placement = parts.next();
    let mover = match parts.next() {
        Some("b") => PlayerColor::Black,
        _ => PlayerColor::White,
    };
    let castling = parts.next().unwrap_or("-");
    let ep_sq = parts.next().and_then(|s| if s == "-" { None } else { parse_sq(s) });

    let Some(piece) = board[fr][fc] else {
        return false;
    };
    if !is_piece_of(piece, mover) {
        return false;
    }

    let promo = uci.as_bytes().get(4).map(|b| (*b as char).to_ascii_uppercase());
    if piece.eq_ignore_ascii_case(&'P') {
        let back_rank = if matches!(mover, PlayerColor::White) { 0 } else { 7 };
        if tr == back_rank {
            if !matches!(promo, Some('Q' | 'R' | 'B' | 'N')) {
                return false;
            }
        } else if promo.is_some() {
            return false;
        }
    } else if promo.is_some() {
        return false;
    }

    if piece.eq_ignore_ascii_case(&'K') && fc.abs_diff(tc) == 2 && fr == tr {
        let home_row = if matches!(mover, PlayerColor::White) { 7 } else { 0 };
        if fr != home_row || fc != 4 || !matches!(tc, 2 | 6) {
            return false;
        }
        let opp = opponent(mover);
        let (right_ch, rook_col, pass_col, empty_cols): (char, usize, usize, &[usize]) = if tc == 6 {
            (if home_row == 7 { 'K' } else { 'k' }, 7, 5, &[5, 6])
        } else {
            (if home_row == 7 { 'Q' } else { 'q' }, 0, 3, &[1, 2, 3])
        };
        let expected_rook = if home_row == 7 { 'R' } else { 'r' };
        if !castling.contains(right_ch) || board[home_row][rook_col] != Some(expected_rook) {
            return false;
        }
        if empty_cols.iter().any(|&c| board[home_row][c].is_some()) {
            return false;
        }
        return !is_square_attacked(&board, home_row, 4, opp)
            && !is_square_attacked(&board, home_row, pass_col, opp)
            && !is_square_attacked(&board, home_row, tc, opp);
    }

    is_legal_non_castling_move(&board, fr, fc, tr, tc, mover, ep_sq)
}

pub fn uci_to_san(
    board: &[[Option<char>; 8]; 8],
    uci: &str,
    mover: PlayerColor,
) -> (String, [[Option<char>; 8]; 8]) {
    let mut next = *board;
    if !uci.is_ascii() || uci.len() < 4 {
        return (uci.to_string(), next);
    }
    let Some((fr, fc)) = parse_sq(&uci[0..2]) else {
        return (uci.to_string(), next);
    };
    let Some((tr, tc)) = parse_sq(&uci[2..4]) else {
        return (uci.to_string(), next);
    };
    let Some(piece) = board[fr][fc] else {
        return (uci.to_string(), next);
    };

    let dest_piece = board[tr][tc];
    let promo_char = uci.as_bytes().get(4).map(|b| (*b as char).to_ascii_uppercase());
    let is_castle = piece.eq_ignore_ascii_case(&'K') && fc.abs_diff(tc) == 2;
    let is_en_passant =
        piece.eq_ignore_ascii_case(&'P') && fc != tc && dest_piece.is_none();
    let is_capture = dest_piece.is_some() || is_en_passant;

    // Apply move on cloned board
    next[fr][fc] = None;
    if is_en_passant {
        next[fr][tc] = None;
    }
    let placed = match promo_char {
        Some(pc) if matches!(pc, 'Q' | 'R' | 'B' | 'N') => {
            if matches!(mover, PlayerColor::White) {
                pc
            } else {
                pc.to_ascii_lowercase()
            }
        }
        _ => piece,
    };
    next[tr][tc] = Some(placed);

    if is_castle {
        if tc > fc {
            // Kingside
            next[fr][5] = next[fr][7];
            next[fr][7] = None;
        } else {
            // Queenside
            next[fr][3] = next[fr][0];
            next[fr][0] = None;
        }
    }

    let mut san = if is_castle {
        if tc > fc {
            "O-O".to_string()
        } else {
            "O-O-O".to_string()
        }
    } else if piece.eq_ignore_ascii_case(&'P') {
        let mut s = String::new();
        if is_capture {
            s.push((b'a' + fc as u8) as char);
            s.push('x');
        }
        s.push_str(&sq_name(tr, tc));
        if let Some(pc) = promo_char {
            if matches!(pc, 'Q' | 'R' | 'B' | 'N') {
                s.push('=');
                s.push(pc);
            }
        }
        s
    } else {
        let mut s = String::new();
        s.push(piece.to_ascii_uppercase());

        let mut same_file = false;
        let mut same_rank = false;
        let mut any_other = false;
        for r in 0..8 {
            for c in 0..8 {
                if (r, c) == (fr, fc) {
                    continue;
                }
                if board[r][c] == Some(piece) && can_piece_reach_square(board, r, c, tr, tc, piece)
                {
                    let mut alternative = *board;
                    alternative[r][c] = None;
                    alternative[tr][tc] = Some(piece);
                    if find_king(&alternative, mover).is_some_and(|(kr, kc)| {
                        is_square_attacked(&alternative, kr, kc, opponent(mover))
                    }) {
                        continue;
                    }
                    any_other = true;
                    if c == fc {
                        same_file = true;
                    }
                    if r == fr {
                        same_rank = true;
                    }
                }
            }
        }
        if any_other {
            if !same_file {
                s.push((b'a' + fc as u8) as char);
            } else if !same_rank {
                s.push((b'8' - fr as u8) as char);
            } else {
                s.push((b'a' + fc as u8) as char);
                s.push((b'8' - fr as u8) as char);
            }
        }
        if is_capture {
            s.push('x');
        }
        s.push_str(&sq_name(tr, tc));
        s
    };

    if let Some((kr, kc)) = find_king(&next, opponent(mover)) {
        if is_square_attacked(&next, kr, kc, mover) {
            if has_any_legal_move(&next, opponent(mover)) {
                san.push('+');
            } else {
                san.push('#');
            }
        }
    }

    (san, next)
}

pub fn format_eval_short(eval: Option<EvalScore>) -> String {
    match eval {
        Some(EvalScore::Centipawns(cp)) => format!("{:+.2}", cp as f64 / 100.0),
        Some(EvalScore::Mate(m)) => {
            if m > 0 {
                format!("M{}", m)
            } else {
                format!("-M{}", -m)
            }
        }
        None => String::new(),
    }
}

fn push_reason(reasons: &mut Vec<String>, msg: String) {
    if reasons.len() < 3 && !reasons.iter().any(|r| r == &msg) {
        reasons.push(msg);
    }
}

pub fn explain_move(
    fen: &str,
    uci: &str,
    pv: &[String],
    eval: Option<EvalScore>,
    mover: PlayerColor,
    opening_name: Option<&str>,
    humanized_cp_loss: Option<i32>,
) -> MoveExplanation {
    let eval_text = format_eval_short(eval);
    let extra_tag = humanized_cp_loss.and_then(|loss| {
        if loss > 0 {
            Some(format!("Humanized (-{:.2})", loss as f64 / 100.0))
        } else {
            None
        }
    });

    let Some(board_before) = parse_board(fen) else {
        return MoveExplanation {
            uci: uci.to_string(),
            san: uci.to_string(),
            headline: "Best Move".to_string(),
            reasons: vec!["Top engine recommendation".to_string()],
            pv_san: pv.iter().take(4).cloned().collect::<Vec<_>>().join(" -> "),
            eval_text,
            extra_tag,
        };
    };

    let (san, board_after) = uci_to_san(&board_before, uci, mover);
    let opp = opponent(mover);

    // Format up to 4 plies of PV in SAN
    let mut pv_sans = Vec::new();
    let mut sim_board = board_before;
    let mut sim_mover = mover;
    let iter_pv: Vec<String> = if pv.is_empty() {
        vec![uci.to_string()]
    } else {
        pv.iter().take(4).cloned().collect()
    };
    for mv in &iter_pv {
        let (s, nb) = uci_to_san(&sim_board, mv, sim_mover);
        pv_sans.push(s);
        sim_board = nb;
        sim_mover = opponent(sim_mover);
    }
    let pv_san = pv_sans.join(" -> ");

    let Some((fr, fc)) = uci.get(0..2).and_then(parse_sq) else {
        return MoveExplanation {
            uci: uci.to_string(),
            san,
            headline: "Engine Move".to_string(),
            reasons: vec!["Improves your position".to_string()],
            pv_san,
            eval_text,
            extra_tag,
        };
    };
    let Some((tr, tc)) = uci.get(2..4).and_then(parse_sq) else {
        return MoveExplanation {
            uci: uci.to_string(),
            san,
            headline: "Engine Move".to_string(),
            reasons: vec!["Improves your position".to_string()],
            pv_san,
            eval_text,
            extra_tag,
        };
    };

    let moved_piece = board_before[fr][fc].unwrap_or('P');
    let placed_piece = board_after[tr][tc].unwrap_or(moved_piece);
    let moved_val = piece_value(placed_piece);
    let captured_piece = board_before[tr][tc].or_else(|| {
        if moved_piece.eq_ignore_ascii_case(&'P') && fc != tc {
            board_before[fr][tc]
        } else {
            None
        }
    });

    let is_castle = moved_piece.eq_ignore_ascii_case(&'K') && fc.abs_diff(tc) == 2;
    let is_promo = uci.len() >= 5;
    let gives_check = find_king(&board_after, opp)
        .is_some_and(|(kr, kc)| is_square_attacked(&board_after, kr, kc, mover));

    // Fork detection: opponent pieces attacked from (tr, tc) that are undefended or higher value (or King)
    let mut forked_targets = Vec::new();
    for r in 0..8 {
        for c in 0..8 {
            let Some(target) = board_after[r][c] else {
                continue;
            };
            if !is_piece_of(target, opp) {
                continue;
            }
            if !can_piece_reach_square(&board_after, tr, tc, r, c, placed_piece) {
                continue;
            }
            let target_val = piece_value(target);
            let is_king = target.eq_ignore_ascii_case(&'K');
            let opp_defended = is_square_attacked(&board_after, r, c, opp);
            if is_king || (!opp_defended && target_val >= 3) || target_val > moved_val {
                forked_targets.push(format!("{} on {}", piece_label(target), sq_name(r, c)));
            }
        }
    }

    let mut reasons = Vec::new();
    let mut headline = None;

    if let Some(book_name) = opening_name {
        headline = Some(format!("Book: {}", book_name));
        push_reason(
            &mut reasons,
            "Follows your selected opening repertoire".to_string(),
        );
    }

    if let Some(EvalScore::Mate(m)) = eval {
        if m > 0 {
            if headline.is_none() {
                headline = Some(format!("Forces Mate in {}!", m));
            }
            push_reason(&mut reasons, format!("Creates an unstoppable mate in {}", m));
        }
    }

    if is_promo {
        let promo_name = uci
            .as_bytes()
            .get(4)
            .map(|b| piece_label(*b as char))
            .unwrap_or("Queen");
        if headline.is_none() {
            headline = Some(format!("Pawn Promotion to {}", promo_name));
        }
        push_reason(&mut reasons, format!("Promotes pawn into a {}", promo_name));
    }

    if is_castle {
        if headline.is_none() {
            headline = Some("King Safety & Development".to_string());
        }
        push_reason(
            &mut reasons,
            "Castles to shield your King and activate the Rook".to_string(),
        );
    }

    if forked_targets.len() >= 2 {
        if headline.is_none() {
            headline = Some("Tactical Fork!".to_string());
        }
        push_reason(
            &mut reasons,
            format!(
                "Forks opponent's {} and {}",
                forked_targets[0], forked_targets[1]
            ),
        );
    }

    if let Some(cap) = captured_piece {
        let cap_lbl = piece_label(cap);
        headline.get_or_insert_with(|| format!("Captures {}", cap_lbl));
        let reason = if is_square_attacked(&board_after, tr, tc, opp) {
            format!("Takes the {}. Check for a recapture on {}.", cap_lbl, sq_name(tr, tc))
        } else {
            format!("Takes the {} on a square the opponent does not attack.", cap_lbl)
        };
        push_reason(&mut reasons, reason);
    }

    let gives_mate = san.ends_with('#');
    if gives_mate {
        headline = Some("Checkmate!".to_string());
        push_reason(
            &mut reasons,
            "Delivers checkmate, leaving the opponent with no legal reply".to_string(),
        );
    } else if gives_check {
        if headline.is_none() {
            headline = Some("Forcing Check".to_string());
        }
        push_reason(
            &mut reasons,
            "Delivers check, forcing the opponent to respond".to_string(),
        );
    }

    // Escape threat check
    let was_threatened = lowest_attacker_value_pub(&board_before, fr, fc, opp)
        .is_some_and(|att_val| !is_square_attacked(&board_before, fr, fc, mover) || att_val < moved_val);
    let safe_after = lowest_attacker_value_pub(&board_after, tr, tc, opp)
        .is_none_or(|att_val| is_square_attacked(&board_after, tr, tc, mover) && att_val >= moved_val);
    if was_threatened && safe_after && piece_value(moved_piece) >= 3 {
        if headline.is_none() {
            headline = Some(format!("Saves {}", piece_label(moved_piece)));
        }
        push_reason(
            &mut reasons,
            format!("Moves your {} out of danger", piece_label(moved_piece)),
        );
    }

    // Defense check: did it defend an attacked undefended friendly piece?
    for r in 0..8 {
        for c in 0..8 {
            if (r, c) == (tr, tc) {
                continue;
            }
            let Some(ally) = board_before[r][c].filter(|&p| board_after[r][c] == Some(p)) else {
                continue;
            };
            if !is_piece_of(ally, mover) || piece_value(ally) < 3 {
                continue;
            }
            let attacked = is_square_attacked(&board_before, r, c, opp);
            let was_undef = !is_square_attacked(&board_before, r, c, mover);
            let now_def = can_piece_reach_square(&board_after, tr, tc, r, c, placed_piece);
            if attacked && was_undef && now_def {
                push_reason(
                    &mut reasons,
                    format!("Defends your attacked {}", piece_label(ally)),
                );
                break;
            }
        }
    }

    // Development / Center control
    let back_rank = match mover {
        PlayerColor::White => 7,
        PlayerColor::Black => 0,
    };
    if fr == back_rank
        && tr != back_rank
        && matches!(moved_piece.to_ascii_uppercase(), 'N' | 'B')
    {
        if headline.is_none() {
            headline = Some("Piece Development".to_string());
        }
        push_reason(
            &mut reasons,
            format!("Develops {} into active play", piece_label(moved_piece)),
        );
    }

    for (r, c) in [(3, 3), (3, 4), (4, 3), (4, 4)] {
        if can_piece_reach_square(&board_after, tr, tc, r, c, placed_piece)
            && !can_piece_reach_square(&board_before, fr, fc, r, c, moved_piece)
        {
            push_reason(&mut reasons, format!("Now attacks the central square {}.", sq_name(r, c)));
            break;
        }
    }

    if reasons.is_empty() {
        push_reason(
            &mut reasons,
            format!("Trace the {}'s options from {}.", piece_label(placed_piece), sq_name(tr, tc)),
        );
    }

    MoveExplanation {
        uci: uci.to_string(),
        san,
        headline: headline.unwrap_or_else(|| format!("{} to {}", piece_label(moved_piece), sq_name(tr, tc))),
        reasons,
        pv_san,
        eval_text,
        extra_tag,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_uci_to_san_and_castling() {
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let b = parse_board(start).unwrap();
        let (san, _) = uci_to_san(&b, "g1f3", PlayerColor::White);
        assert_eq!(san, "Nf3");

        let castle_fen = "r1bqk2r/pppp1ppp/2n2n2/2b1p3/2B1P3/5N2/PPPP1PPP/RNBQK2R w KQkq - 4 4";
        let cb = parse_board(castle_fen).unwrap();
        let (csan, after_c) = uci_to_san(&cb, "e1g1", PlayerColor::White);
        assert_eq!(csan, "O-O");
        assert_eq!(after_c[7][6], Some('K'));
        assert_eq!(after_c[7][5], Some('R'));
    }

    #[test]
    fn test_explain_detects_fork_and_capture() {
        // White knight on f5 moves to d6, forking Black king on e8 and rook on f7? Wait: d6->e8 is (-2,+1) check, d6->b7/c8/f7
        // Actually knight on d6 (row 2, col 3) attacks e8 (row 0, col 4) and f7 (row 1, col 5)? (-1,+2)! Yes!
        let fen = "4k3/5r2/8/5N2/8/8/8/4K3 w - - 0 1";
        let exp = explain_move(
            fen,
            "f5d6",
            &["f5d6".to_string(), "e8f8".to_string(), "d6f7".to_string()],
            Some(EvalScore::Centipawns(520)),
            PlayerColor::White,
            None,
            None,
        );
        assert_eq!(exp.san, "Nd6+");
        assert_eq!(exp.headline, "Tactical Fork!");
        assert!(exp.reasons.iter().any(|r| r.contains("Forks")));
        assert!(exp.pv_san.contains("Nd6+ -> Kf8 -> Nxf7"));
    }

    #[test]
    fn test_explain_detects_escape_threat() {
        // White queen on d5 attacked by black pawn on e6, moves to e4
        let fen = "4k3/8/4p3/3Q4/8/8/8/4K3 w - - 0 1";
        let exp = explain_move(
            fen,
            "d5e4",
            &["d5e4".to_string()],
            Some(EvalScore::Centipawns(900)),
            PlayerColor::White,
            None,
            None,
        );
        assert_eq!(exp.headline, "Saves Queen");
        assert!(exp.reasons.iter().any(|r| r.contains("danger")));
    }

    #[test]
    fn two_rooks_are_two_fork_targets() {
        let exp = explain_move("2r3k1/5r2/8/5N2/8/8/8/4K3 w - - 0 1",
            "f5d6", &[], None, PlayerColor::White, None, None);
        assert!(exp.reasons.iter().any(|r| r.contains("c8") && r.contains("f7")));
    }

    #[test]
    fn pinned_knight_does_not_disambiguate_san() {
        let board = parse_board("4r1k1/8/8/8/8/8/4N3/1N2K3 w - - 0 1").unwrap();
        assert_eq!(uci_to_san(&board, "b1c3", PlayerColor::White).0, "Nc3");
    }

    #[test]
    fn capture_can_uncover_a_rook_recapture() {
        let exp = explain_move("6k1/8/8/r1Rp4/8/8/8/6K1 w - - 0 1",
            "c5d5", &[], None, PlayerColor::White, None, None);
        assert!(exp.reasons.iter().any(|r| r.contains("recapture on d5")));
    }

    #[test]
    fn checkmate_formats_with_hash_instead_of_plus() {
        let mate_board = parse_board("6k1/5ppp/8/8/8/8/8/2Q3K1 w - - 0 1").unwrap();
        let (san, _) = uci_to_san(&mate_board, "c1c8", PlayerColor::White);
        assert_eq!(san, "Qc8#");

        // Qh7# with bishop support and empty h7, plus Qxh7# capture mate
        let qh7_fen = "5rk1/5pp1/8/8/8/3B4/7Q/6K1 w - - 0 1";
        let exp = explain_move(qh7_fen, "h2h7", &[], None, PlayerColor::White, None, None);
        assert_eq!(exp.san, "Qh7#");
        assert_eq!(exp.headline, "Checkmate!");

        let qxh7_fen = "5rk1/5ppp/8/8/8/3B4/7Q/6K1 w - - 0 1";
        let exp_cap = explain_move(qxh7_fen, "h2h7", &[], None, PlayerColor::White, None, None);
        assert_eq!(exp_cap.san, "Qxh7#");
    }
}
