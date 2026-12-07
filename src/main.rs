#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analyzer;
mod engine;
mod explain;
mod gui;
mod human;
mod license;
mod openings;
mod storage;
mod themes;
mod ui_widgets;
mod vault;
mod vision;

use std::process;

fn show_startup_error(msg: &str) {
    eprintln!("Error: {msg}");
    #[cfg(all(windows, not(debug_assertions)))]
    {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::{HSTRING, w};
        let body = HSTRING::from(msg);
        unsafe {
            MessageBoxW(
                None,
                &body,
                w!("Glockyton External Chess.com"),
                MB_OK | MB_ICONERROR,
            );
        }
    }
}

fn main() {
    license::init_security_baseline();
    if license::is_environment_tampered() {
        show_startup_error("Security environment check failed. Close any debuggers or reverse-engineering tools and relaunch.");
        process::exit(1);
    }
    if let Err(err) = run() {
        show_startup_error(&err.to_string());
        process::exit(1);
    }
}

#[cfg(not(debug_assertions))]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    gui::run_gui().map_err(|e| format!("eframe error: {}", e).into())
}

#[cfg(debug_assertions)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    use analyzer::MoveAnalyzer;
    use engine::{DEFAULT_STOCKFISH_PATH, StockfishEngine};
    use std::env;
    use std::thread;
    use std::time::Duration;
    use vision::{
        BoardTracker, DEFAULT_CONFIG_PATH, DEFAULT_TEMPLATES_DIR, TemplateSet, VisionConfig,
        calibrate_starting_position, resolve_asset_path, resolve_writable_path,
    };

    const STARTING_FEN: &str = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
    const TARGET_ELO: u16 = 1500;

    let args: Vec<String> = env::args().collect();
    let command = args.get(1).map(String::as_str).unwrap_or("gui");

    match command {
        "gui" => {
            gui::run_gui().map_err(|e| format!("eframe error: {}", e))?;
        }
        "configure" => {
            let config_path = resolve_writable_path(DEFAULT_CONFIG_PATH);
            let config = VisionConfig::configure_interactive(&config_path)?;
            println!(
                "Saved configuration to {}: {:?}",
                config_path.display(),
                config
            );
        }
        "calibrate" => {
            let config_path = resolve_writable_path(DEFAULT_CONFIG_PATH);
            let templates_dir = resolve_writable_path(DEFAULT_TEMPLATES_DIR);
            let config = VisionConfig::load(&config_path)?;
            calibrate_starting_position(&config, &templates_dir)?;
            println!(
                "Saved starting-position templates to {}",
                templates_dir.display()
            );
        }
        "calibrate-image" => {
            let img_path = args
                .get(2)
                .ok_or("Usage: cargo run -- calibrate-image <path>")?;
            let templates_dir = resolve_writable_path(DEFAULT_TEMPLATES_DIR);
            let img = image::open(img_path)?.to_rgba8();
            vision::calibrate_from_image(&img, vision::PlayerColor::White, &templates_dir)?;
            let templates = TemplateSet::load(&templates_dir)?;
            let squares = vision::slice_into_squares(&img);
            let grid = templates.classify_board(&squares);
            let fen = vision::board_to_fen(
                &grid,
                vision::PlayerColor::White,
                vision::PlayerColor::White,
            );
            println!(
                "Saved templates from {} to {}",
                img_path,
                templates_dir.display()
            );
            println!("Verified FEN: {}", fen);
        }
        "watch" => {
            let saved = license::load_saved_session()
                .ok_or("No session saved. Launch the GUI first to sign in.")?;
            let session = license::refresh_session_online(
                &saved.username,
                &saved.session_token,
                &saved.session_id,
            )
            .map_err(|e| format!("Session check failed: {}", e.message()))?;
            let config = VisionConfig::load(resolve_writable_path(DEFAULT_CONFIG_PATH))?;
            let templates = TemplateSet::load(resolve_asset_path(DEFAULT_TEMPLATES_DIR))?;
            let mut tracker = BoardTracker::new(config, templates);
            let mut analyzer = MoveAnalyzer::new(config.player_color);

            let mut stockfish = StockfishEngine::spawn()?;
            stockfish.init_uci()?;
            let elo = stockfish.set_elo(TARGET_ELO.min(session.max_elo))?;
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
        "test" => {
            println!(
                "Spawning Stockfish from {}...",
                resolve_asset_path(DEFAULT_STOCKFISH_PATH).display()
            );
            let mut stockfish = StockfishEngine::spawn()?;
            stockfish.init_uci()?;
            let elo = stockfish.set_elo(TARGET_ELO)?;
            println!("UCI initialized. Target Elo set to {}.", elo);
            let analysis = stockfish.analyze_fen(STARTING_FEN)?;
            println!("Best move: {}", analysis.best_move);
        }
        other => {
            eprintln!(
                "Unknown command '{}'. Usage: cargo run -- [test|configure|calibrate|watch]",
                other
            );
            process::exit(2);
        }
    }

    Ok(())
}
