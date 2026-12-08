use crate::engine::{CandidateLine, EvalScore};
use serde::{Deserialize, Serialize};

pub const CALIBRATED_MULTIPV_THRESHOLD: u16 = 1650;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TempoPreset {
    Bullet,
    Blitz,
    Rapid,
    Natural,
}

impl TempoPreset {
    pub fn label(self) -> &'static str {
        match self {
            TempoPreset::Bullet => "Bullet",
            TempoPreset::Blitz => "Blitz",
            TempoPreset::Rapid => "Rapid",
            TempoPreset::Natural => "Natural",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HumanPlayConfig {
    pub enabled: bool,
    pub target_elo: u16,
    pub smart_timing: bool,
    pub blunder_protection: bool,
    pub tempo: TempoPreset,
}

#[derive(Debug, Clone)]
pub struct HumanMoveSelection {
    pub chosen: CandidateLine,
    pub best_rank: u8,
    pub cp_loss: i32,
    pub smart_delay_ms: u64,
    pub humanized_alt: bool,
}

pub fn eval_to_cp(score: EvalScore) -> i32 {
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

pub fn search_depth_for_elo(target_elo: u16) -> Option<u8> {
    match target_elo {
        ..=750 => Some(3),
        751..=1050 => Some(5),
        1051..=1350 => Some(7),
        1351..=1650 => Some(10),
        1651..=1950 => Some(12),
        _ => None,
    }
}

fn max_cp_loss_for_elo(target_elo: u16, blunder_protection: bool) -> i32 {
    if blunder_protection {
        match target_elo {
            ..=700 => 380,
            701..=1000 => 280,
            1001..=1300 => 210,
            1301..=1600 => 150,
            1601..=1900 => 105,
            1901..=2200 => 65,
            2201..=2500 => 35,
            _ => 18,
        }
    } else {
        match target_elo {
            ..=700 => 600,
            701..=1000 => 450,
            1001..=1300 => 340,
            1301..=1600 => 240,
            1601..=1900 => 160,
            1901..=2200 => 105,
            2201..=2500 => 65,
            _ => 35,
        }
    }
}

fn softmax_temp_for_elo(target_elo: u16) -> f64 {
    let e = target_elo as f64;
    if e <= 1000.0 {
        let t = ((e - 500.0) / 500.0).clamp(0.0, 1.0);
        340.0 - t * 130.0
    } else if e <= 1500.0 {
        let t = (e - 1000.0) / 500.0;
        210.0 - t * 90.0
    } else if e <= 2000.0 {
        let t = (e - 1500.0) / 500.0;
        120.0 - t * 75.0
    } else if e <= 2500.0 {
        let t = (e - 2000.0) / 500.0;
        45.0 - t * 30.0
    } else {
        let t = ((e - 2500.0) / 500.0).clamp(0.0, 1.0);
        15.0 - t * 11.0
    }
}

fn top_move_weight_scale(target_elo: u16) -> f64 {
    let t = ((target_elo.saturating_sub(500)) as f64 / 1400.0).clamp(0.0, 1.0);
    0.45 + t * 0.55
}

fn rand_unit_f64() -> f64 {
    let mut buf = [0u8; 8];
    if getrandom::getrandom(&mut buf).is_err() {
        return 0.5;
    }
    let val = u64::from_le_bytes(buf);
    (val as f64) / (u64::MAX as f64)
}

pub fn classify_complexity(candidates: &[CandidateLine]) -> &'static str {
    if candidates.len() <= 1 {
        return "Obvious";
    }
    let mut scores: Vec<_> = candidates.iter().filter_map(|c| c.eval.map(eval_to_cp)).collect();
    scores.sort_unstable_by(|a, b| b.cmp(a));
    let [best, second, ..] = scores.as_slice() else { return "Standard" };
    let gap = best.saturating_sub(*second);
    if gap >= 240 {
        if *second >= 500 {
            "Obvious"
        } else {
            "Critical"
        }
    } else if gap <= 28 && candidates.len() >= 3 {
        "Critical"
    } else {
        "Standard"
    }
}

pub fn compute_smart_delay_ms(
    candidates: &[CandidateLine],
    cfg: HumanPlayConfig,
) -> (u64, &'static str) {
    let complexity = classify_complexity(candidates);
    if !cfg.smart_timing {
        return (0, complexity);
    }

    let base_ms: f64 = match cfg.tempo {
        TempoPreset::Bullet => 260.0,
        TempoPreset::Blitz => 950.0,
        TempoPreset::Rapid => 2100.0,
        TempoPreset::Natural => {
            let t = ((cfg.target_elo.saturating_sub(500)) as f64 / 2500.0).clamp(0.0, 1.0);
            550.0 + t * 800.0
        }
    };

    let factor = match complexity {
        "Obvious" => 0.35,
        "Critical" => 1.55,
        _ => 1.0,
    };

    // Triangular jitter in [0.72, 1.28] centered at 1.0
    let jitter = 0.72 + ((rand_unit_f64() + rand_unit_f64()) * 0.5) * 0.56;
    let raw = (base_ms * factor * jitter).round() as u64;
    let clamped = match cfg.tempo {
        TempoPreset::Bullet => raw.clamp(80, 650),
        _ => raw.clamp(80, 4500),
    };
    (clamped, complexity)
}

pub fn select_human_move(
    candidates: &[CandidateLine],
    cfg: HumanPlayConfig,
    fen: &str,
) -> Option<HumanMoveSelection> {
    let top = candidates.first()?;
    let (smart_delay_ms, _) = compute_smart_delay_ms(candidates, cfg);

    if !cfg.enabled && cfg.target_elo >= CALIBRATED_MULTIPV_THRESHOLD {
        return Some(HumanMoveSelection {
            chosen: top.clone(),
            best_rank: 1,
            cp_loss: 0,
            smart_delay_ms,
            humanized_alt: false,
        });
    }

    let top_cp = top.eval.map(eval_to_cp).unwrap_or(0);
    let top_not_mated = !matches!(top.eval, Some(EvalScore::Mate(m)) if m < 0);
    let top_forced_mate = matches!(top.eval, Some(EvalScore::Mate(m)) if m > 0 && m <= 3);
    let max_loss = max_cp_loss_for_elo(cfg.target_elo, cfg.blunder_protection);
    let temp = softmax_temp_for_elo(cfg.target_elo).max(1.0);

    let mut eligible: Vec<(&CandidateLine, i32, f64)> = Vec::with_capacity(candidates.len());
    let board = crate::analyzer::parse_board(fen);
    for cand in candidates {
        if cand.rank > 1 && (cand.eval.is_none() || top.eval.is_none()) {
            continue;
        }
        let cand_cp = cand.eval.map(eval_to_cp).unwrap_or(top_cp);
        let cp_loss = (top_cp - cand_cp).max(0);

        if cand.rank > 1 && cfg.blunder_protection {
            if top_not_mated && matches!(cand.eval, Some(EvalScore::Mate(m)) if m < 0) {
                continue;
            }
            if top_forced_mate
                && cfg.target_elo >= 1200
                && !matches!(cand.eval, Some(EvalScore::Mate(m)) if m > 0)
            {
                continue;
            }
        }

        if cand.rank > 1 && cp_loss > max_loss {
            continue;
        }

        let mut weight = (-(cp_loss as f64) / temp).exp();
        if cfg.enabled
            && cfg.target_elo >= 1400
            && cp_loss <= 25
            && let Some(board) = board.as_ref()
            && is_developing_move(board, cand.uci_move.as_bytes())
        {
            weight *= 1.2;
        }
        eligible.push((cand, cp_loss, weight));
    }

    if eligible.len() >= 2 && eligible[0].0.rank == 1 {
        eligible[0].2 *= top_move_weight_scale(cfg.target_elo);
    }

    if eligible.is_empty() {
        return Some(HumanMoveSelection {
            chosen: top.clone(),
            best_rank: 1,
            cp_loss: 0,
            smart_delay_ms,
            humanized_alt: false,
        });
    }

    let total_w: f64 = eligible.iter().map(|(_, _, w)| *w).sum();
    let mut pick = rand_unit_f64() * total_w;
    let mut chosen_pair = eligible[0];
    for item in &eligible {
        if pick <= item.2 {
            chosen_pair = *item;
            break;
        }
        pick -= item.2;
    }

    let (chosen, cp_loss, _) = chosen_pair;
    Some(HumanMoveSelection {
        chosen: chosen.clone(),
        best_rank: chosen.rank,
        cp_loss,
        smart_delay_ms,
        humanized_alt: chosen.rank > 1,
    })
}

fn is_developing_move(board: &[[Option<char>; 8]; 8], mv: &[u8]) -> bool {
    let [from @ b'a'..=b'h', rank @ (b'1' | b'8'), to @ b'a'..=b'h', dest @ b'1'..=b'8'] = *mv else {
        return false;
    };
    let piece = board[(b'8' - rank) as usize][(from - b'a') as usize];
    let Some(piece) = piece.filter(|p| p.is_ascii_uppercase() == (rank == b'1')) else {
        return false;
    };
    match (piece.to_ascii_uppercase(), from) {
        ('N', b'b' | b'g') | ('B', b'c' | b'f') => dest != rank,
        ('K', b'e') => dest == rank && matches!(to, b'c' | b'g'),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_candidates() -> Vec<CandidateLine> {
        vec![
            CandidateLine {
                rank: 1,
                uci_move: "e2e4".to_string(),
                eval: Some(EvalScore::Centipawns(40)),
                pv: vec!["e2e4".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 2,
                uci_move: "d2d4".to_string(),
                eval: Some(EvalScore::Centipawns(25)),
                pv: vec!["d2d4".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 3,
                uci_move: "g1f3".to_string(),
                eval: Some(EvalScore::Centipawns(15)),
                pv: vec!["g1f3".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 4,
                uci_move: "h2h4".to_string(),
                eval: Some(EvalScore::Centipawns(-350)),
                pv: vec!["h2h4".to_string()],
                depth: 12,
            },
        ]
    }

    #[test]
    fn test_blunder_protection_filters_large_cp_loss_and_mate_blunder() {
        let mut cands = sample_candidates();
        cands.push(CandidateLine {
            rank: 5,
            uci_move: "f2f3".to_string(),
            eval: Some(EvalScore::Mate(-2)),
            pv: vec!["f2f3".to_string()],
            depth: 12,
        });
        let cfg = HumanPlayConfig {
            enabled: true,
            target_elo: 1400,
            smart_timing: false,
            blunder_protection: true,
            tempo: TempoPreset::Natural,
        };
        for _ in 0..40 {
            let sel = select_human_move(&cands, cfg, "").expect("selection");
            assert_ne!(sel.chosen.uci_move, "h2h4");
            assert_ne!(sel.chosen.uci_move, "f2f3");
            assert!(sel.cp_loss <= 150);
        }
    }

    #[test]
    fn test_1300_elo_avoids_over_agreeing_with_top_engine_move() {
        let cands = vec![
            CandidateLine {
                rank: 1,
                uci_move: "e2e4".to_string(),
                eval: Some(EvalScore::Centipawns(60)),
                pv: vec!["e2e4".to_string()],
                depth: 7,
            },
            CandidateLine {
                rank: 2,
                uci_move: "d2d4".to_string(),
                eval: Some(EvalScore::Centipawns(25)),
                pv: vec!["d2d4".to_string()],
                depth: 7,
            },
            CandidateLine {
                rank: 3,
                uci_move: "c2c4".to_string(),
                eval: Some(EvalScore::Centipawns(-20)),
                pv: vec!["c2c4".to_string()],
                depth: 7,
            },
            CandidateLine {
                rank: 4,
                uci_move: "g1f3".to_string(),
                eval: Some(EvalScore::Centipawns(-80)),
                pv: vec!["g1f3".to_string()],
                depth: 7,
            },
            CandidateLine {
                rank: 5,
                uci_move: "b1c3".to_string(),
                eval: Some(EvalScore::Centipawns(-120)),
                pv: vec!["b1c3".to_string()],
                depth: 7,
            },
        ];
        let cfg = HumanPlayConfig {
            enabled: true,
            target_elo: 1300,
            smart_timing: false,
            blunder_protection: true,
            tempo: TempoPreset::Natural,
        };
        let mut rank1_count = 0usize;
        let trials = 400usize;
        for _ in 0..trials {
            let sel = select_human_move(&cands, cfg, "").expect("selection");
            if sel.best_rank == 1 {
                rank1_count += 1;
            }
        }
        let agreement = rank1_count as f64 / trials as f64;
        assert!(
            agreement <= 0.45,
            "1300 Elo top-1 engine agreement too high: {:.1}%",
            agreement * 100.0
        );
        assert_eq!(search_depth_for_elo(1300), Some(7));
    }

    #[test]
    fn test_high_elo_strongly_prefers_top_move() {
        let cands = sample_candidates();
        let cfg = HumanPlayConfig {
            enabled: true,
            target_elo: 2900,
            smart_timing: false,
            blunder_protection: true,
            tempo: TempoPreset::Natural,
        };
        let mut rank1_count = 0;
        for _ in 0..50 {
            let sel = select_human_move(&cands, cfg, "").expect("selection");
            if sel.best_rank == 1 {
                rank1_count += 1;
            }
        }
        assert!(rank1_count >= 40, "expected >=40 rank1 picks, got {rank1_count}");
    }

    #[test]
    fn test_smart_timing_scales_with_complexity() {
        let single_reply = vec![CandidateLine {
            rank: 1,
            uci_move: "g1h1".to_string(),
            eval: Some(EvalScore::Centipawns(-120)),
            pv: vec!["g1h1".to_string()],
            depth: 12,
        }];
        let only_saving_move = vec![
            CandidateLine {
                rank: 1,
                uci_move: "e2e4".to_string(),
                eval: Some(EvalScore::Centipawns(400)),
                pv: vec!["e2e4".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 2,
                uci_move: "a2a3".to_string(),
                eval: Some(EvalScore::Centipawns(20)),
                pv: vec!["a2a3".to_string()],
                depth: 12,
            },
        ];
        let critical = vec![
            CandidateLine {
                rank: 1,
                uci_move: "e2e4".to_string(),
                eval: Some(EvalScore::Centipawns(30)),
                pv: vec!["e2e4".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 2,
                uci_move: "d2d4".to_string(),
                eval: Some(EvalScore::Centipawns(22)),
                pv: vec!["d2d4".to_string()],
                depth: 12,
            },
            CandidateLine {
                rank: 3,
                uci_move: "c2c4".to_string(),
                eval: Some(EvalScore::Centipawns(18)),
                pv: vec!["c2c4".to_string()],
                depth: 12,
            },
        ];
        let cfg = HumanPlayConfig {
            enabled: true,
            target_elo: 1500,
            smart_timing: true,
            blunder_protection: true,
            tempo: TempoPreset::Blitz,
        };
        let (d_obv, c_obv) = compute_smart_delay_ms(&single_reply, cfg);
        let (d_only, c_only) = compute_smart_delay_ms(&only_saving_move, cfg);
        let (d_crit, c_crit) = compute_smart_delay_ms(&critical, cfg);
        assert_eq!(c_obv, "Obvious");
        assert_eq!(c_only, "Critical");
        assert_eq!(c_crit, "Critical");
        assert!(d_only > d_obv, "only-move gap {d_only}ms should exceed forced {d_obv}ms");
        assert!(d_crit > d_obv, "critical {d_crit}ms should exceed forced {d_obv}ms");
    }
}
