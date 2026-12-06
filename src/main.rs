mod analyzer;
mod engine;
mod gui;
mod vision;

use analyzer::MoveAnalyzer;
use engine::{DEFAULT_STOCKFISH_PATH, StockfishEngine};
use std::env;
use std::process;
use std::thread;
use std::time::Duration;
use vision::{
    BoardTracker, DEFAULT_CONFIG_PATH, DEFAULT_TEMPLATES_DIR, TemplateSet, VisionConfig,
    calibrate_starting_position,
};

const STARTING_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
const TARGET_ELO: u16 = 1500;

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {}", err);
        process::exit(1);
    }
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("gui");

    match command {
        "gui" => {
            gui::run_gui().map_err(|e| format!("eframe error: {}", e))?;
        }
        "configure" => {
            let config = VisionConfig::configure_interactive(DEFAULT_CONFIG_PATH)?;
            println!("Saved configuration to {}: {:?}", DEFAULT_CONFIG_PATH, config);
        }
        "calibrate" => {
            let config = VisionConfig::load(DEFAULT_CONFIG_PATH)?;
            calibrate_starting_position(&config, DEFAULT_TEMPLATES_DIR)?;
            println!(
                "Saved starting-position templates to {}",
                DEFAULT_TEMPLATES_DIR
            );
        }
        "calibrate-image" => {
            let img_path = args.get(2).ok_or("Usage: cargo run -- calibrate-image <path>")?;
            let img = image::open(img_path)?.to_rgba8();
            vision::calibrate_from_image(&img, vision::PlayerColor::White, DEFAULT_TEMPLATES_DIR)?;
            let templates = TemplateSet::load(DEFAULT_TEMPLATES_DIR)?;
            let squares = vision::slice_into_squares(&img);
            let grid = templates.classify_board(&squares);
            let fen = vision::board_to_fen(&grid, vision::PlayerColor::White, vision::PlayerColor::White);
            println!("Saved templates from {} to {}", img_path, DEFAULT_TEMPLATES_DIR);
            println!("Verified FEN: {}", fen);
        }
        "watch" => {
            let config = VisionConfig::load(DEFAULT_CONFIG_PATH)?;
            let templates = TemplateSet::load(DEFAULT_TEMPLATES_DIR)?;
            let mut tracker = BoardTracker::new(config, templates);
            let mut analyzer = MoveAnalyzer::new(config.player_color);

            let mut stockfish = StockfishEngine::spawn()?;
            stockfish.init_uci()?;
            let elo = stockfish.set_elo(TARGET_ELO)?;
            println!("Watching board (Elo {}). Press Ctrl+C to stop.", elo);

            loop {
                if let Some(fen) = tracker.detect_if_changed(config.player_color)? {
                    println!("\nBoard changed -> FEN: {}", fen);
                    if let Some(move_report) = analyzer.process_fen(&fen, &mut stockfish)? {
                        let played = move_report.played_move.as_deref().unwrap_or("?");
                        let tag = if move_report.is_brilliant { " !!" } else { "" };
                        println!(
                            "Player move: {}{} (best: {}, material delta: {:+})",
                            played, tag, move_report.best_move, move_report.material_delta
                        );
                        if move_report.is_brilliant {
                            println!(">>> BRILLIANT MOVE (!!) DETECTED! <<<");
                        }
                    }

                    let analysis = stockfish.analyze_fen(&fen)?;
                    println!("Best move:          {}", analysis.best_move);
                    if let Some(ref candidate) = analysis.top_candidate_move {
                        println!("Top candidate move: {}", candidate);
                    }
                    if let Some(eval) = analysis.evaluation {
                        println!("Evaluation:         {}", eval);
                    }
                }
                thread::sleep(Duration::from_millis(500));
            }
        }
        "test" => run_stockfish_test()?,
        other => {
            eprintln!("Unknown command '{}'. Usage: cargo run -- [test|configure|calibrate|watch]", other);
            process::exit(2);
        }
    }

    Ok(())
}

fn run_stockfish_test() -> Result<(), Box<dyn std::error::Error>> {
    println!("Spawning Stockfish from {}...", DEFAULT_STOCKFISH_PATH);
    let mut stockfish = StockfishEngine::spawn()?;

    stockfish.init_uci()?;
    let elo = stockfish.set_elo(TARGET_ELO)?;
    println!("UCI initialized. Target Elo set to {}.", elo);

    println!("Analyzing starting position (500ms)...");
    let analysis = stockfish.analyze_fen(STARTING_FEN)?;

    println!("Best move:          {}", analysis.best_move);
    match analysis.top_candidate_move {
        Some(ref candidate) => println!("Top candidate move: {}", candidate),
        None => println!("Top candidate move: N/A"),
    }
    match analysis.evaluation {
        Some(eval) => println!("Evaluation:         {}", eval),
        None => println!("Evaluation:         N/A"),
    }

    Ok(())
}
