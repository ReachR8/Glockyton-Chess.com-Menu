use crate::analyzer::{MoveAnalyzer, infer_uci_move, parse_board};
use crate::engine::{self, EvalScore, MIN_ELO, StockfishEngine};
use crate::license::{self, LicenseError, LicenseSession, SavedSession};
use crate::openings::{
    self, OPENING_NONE_ID, OpeningPrefs, OpeningSide, RuntimeOpening, engine_best_opening,
};
use crate::vision::{
    BoardRegion, BoardTracker, DEFAULT_CONFIG_PATH, DEFAULT_TEMPLATES_DIR, GameState, PlayerColor,
    TemplateSet, VisionConfig, auto_detect_board, calibrate_starting_position, is_valid_fen,
    resolve_asset_path, resolve_writable_path,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Shape, Stroke, TextureHandle,
    TextureOptions, Vec2, ViewportBuilder, ViewportId,
};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
};
use windows::core::w;
use xcap::Monitor;
use zeroize::Zeroize;

const BRILLIANT_DISPLAY_DURATION: Duration = Duration::from_secs(3);
const DEFAULT_BULLET_MOVETIME_MS: u16 = 50;
const MIN_MOVETIME_MS: u16 = 15;
const LICENSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(180);

struct LicenseCheckResult {
    saved_session: Option<SavedSession>,
    is_heartbeat: bool,
    result: Result<LicenseSession, LicenseError>,
    paid_openings: Option<Vec<RuntimeOpening>>,
}

#[derive(Clone)]
struct OpeningRuntimeConfig {
    white_opening_id: String,
    black_opening_id: String,
    allow_openings: bool,
    openings: Vec<RuntimeOpening>,
}

#[derive(Default)]
struct OverlayState {
    best_move: Option<String>,
    current_fen: Option<String>,
    evaluation: Option<EvalScore>,
    brilliant_dest_square: Option<String>,
    brilliant_until: Option<Instant>,
    status: String,
}

struct SnipBackdrop {
    texture: TextureHandle,
    mon_x: i32,
    mon_y: i32,
    mon_w: u32,
    mon_h: u32,
}

pub struct ChessCoachApp {
    elo: u16,
    elo_shared: Arc<AtomicU16>,
    movetime_ms: u16,
    movetime_shared: Arc<AtomicU16>,
    brilliant_enabled: bool,
    brilliant_shared: Arc<AtomicBool>,
    opening_prefs: OpeningPrefs,
    opening_shared: Arc<Mutex<OpeningRuntimeConfig>>,
    paid_openings: Vec<RuntimeOpening>,
    show_opening_search: bool,
    opening_search_query: String,
    opening_side_filter: Option<PlayerColor>,
    config: VisionConfig,
    watching: bool,
    show_overlay: bool,
    show_bounds: bool,
    overlay_excluded_from_capture: bool,
    calibrating: bool,
    snip_backdrop: Option<SnipBackdrop>,
    snip_start: Option<Pos2>,
    snip_current: Option<Pos2>,
    pending_calibrate_at: Option<Instant>,
    stop_flag: Option<Arc<AtomicBool>>,
    overlay_state: Arc<Mutex<OverlayState>>,
    bg_texture: Option<TextureHandle>,
    bg_checked: bool,
    license_session: Option<LicenseSession>,
    license_shared: Arc<Mutex<Option<LicenseSession>>>,
    saved_session: Option<SavedSession>,
    username_input: String,
    password_input: String,
    license_status: String,
    license_checking: bool,
    license_rx: Option<mpsc::Receiver<LicenseCheckResult>>,
    stockfish_downloading: bool,
    stockfish_rx: Option<mpsc::Receiver<Result<(), String>>>,
    last_heartbeat_at: Option<Instant>,
    heartbeat_failures: u8,
    max_elo_shared: Arc<AtomicU16>,
    max_movetime_shared: Arc<AtomicU16>,
}

impl Default for ChessCoachApp {
    fn default() -> Self {
        let config = VisionConfig::load(resolve_writable_path(DEFAULT_CONFIG_PATH)).unwrap_or(VisionConfig {
            board_region: BoardRegion {
                x: 200,
                y: 150,
                width: 640,
                height: 640,
            },
            player_color: PlayerColor::White,
        });

        let initial_elo = 1500;
        let initial_movetime = DEFAULT_BULLET_MOVETIME_MS;
        let opening_prefs = OpeningPrefs::load();
        let paid_openings = vec![engine_best_opening()];
        let opening_shared = Arc::new(Mutex::new(OpeningRuntimeConfig {
            white_opening_id: opening_prefs.white_opening_id.clone(),
            black_opening_id: opening_prefs.black_opening_id.clone(),
            allow_openings: false,
            openings: paid_openings.clone(),
        }));
        let saved = license::load_saved_session();
        let (username_input, license_status, license_checking, license_rx) =
            if let Some(ref s) = saved {
                let (tx, rx) = mpsc::channel();
                let s_clone = s.clone();
                thread::spawn(move || {
                    let result = license::refresh_session_online(
                        &s_clone.username,
                        &s_clone.session_token,
                        &s_clone.session_id,
                    );
                    let paid_openings = match &result {
                        Ok(sess) if sess.tier != "lite_1d" => license::fetch_paid_openings_online(
                            &s_clone.username,
                            &s_clone.session_token,
                            &sess.session_id,
                        )
                        .ok(),
                        _ => None,
                    };
                    let _ = tx.send(LicenseCheckResult {
                        saved_session: Some(s_clone),
                        is_heartbeat: false,
                        result,
                        paid_openings,
                    });
                });
                (
                    s.username.clone(),
                    "Signing into saved session...".to_string(),
                    true,
                    Some(rx),
                )
            } else {
                (
                    String::new(),
                    "Sign in with your glockyton.cc account".to_string(),
                    false,
                    None,
                )
            };

        Self {
            elo: initial_elo,
            elo_shared: Arc::new(AtomicU16::new(initial_elo)),
            movetime_ms: initial_movetime,
            movetime_shared: Arc::new(AtomicU16::new(initial_movetime)),
            brilliant_enabled: false,
            brilliant_shared: Arc::new(AtomicBool::new(false)),
            opening_prefs,
            opening_shared,
            paid_openings,
            show_opening_search: false,
            opening_search_query: String::new(),
            opening_side_filter: None,
            config,
            watching: false,
            show_overlay: false,
            show_bounds: false,
            overlay_excluded_from_capture: false,
            calibrating: false,
            snip_backdrop: None,
            snip_start: None,
            snip_current: None,
            pending_calibrate_at: None,
            stop_flag: None,
            overlay_state: Arc::new(Mutex::new(OverlayState {
                status: "Ready".to_string(),
                ..Default::default()
            })),
            bg_texture: None,
            bg_checked: false,
            license_session: None,
            license_shared: Arc::new(Mutex::new(None)),
            saved_session: None,
            username_input,
            password_input: String::new(),
            license_status,
            license_checking,
            license_rx,
            stockfish_downloading: false,
            stockfish_rx: None,
            last_heartbeat_at: None,
            heartbeat_failures: 0,
            max_elo_shared: Arc::new(AtomicU16::new(1600)),
            max_movetime_shared: Arc::new(AtomicU16::new(1000)),
        }
    }
}

impl ChessCoachApp {
    fn begin_account_login(&mut self, ctx: &egui::Context, username: String, mut password: String) {
        if self.license_checking {
            password.zeroize();
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        self.license_checking = true;
        self.license_status = "Signing in...".to_string();
        self.license_rx = Some(rx);
        thread::spawn(move || {
            let login_res = license::login_account_online(&username, &password);
            password.zeroize();
            let (result, saved_session, paid_openings) = match login_res {
                Ok((sess, token)) => {
                    let saved = SavedSession {
                        username: sess.username.clone(),
                        session_token: token.clone(),
                        session_id: sess.session_id.clone(),
                    };
                    let book = if sess.tier != "lite_1d" {
                        license::fetch_paid_openings_online(
                            &saved.username,
                            &saved.session_token,
                            &saved.session_id,
                        )
                        .ok()
                    } else {
                        None
                    };
                    (Ok(sess), Some(saved), book)
                }
                Err(e) => (Err(e), None, None),
            };
            let _ = tx.send(LicenseCheckResult {
                saved_session,
                is_heartbeat: false,
                result,
                paid_openings,
            });
            ctx_clone.request_repaint();
        });
    }

    fn begin_session_refresh(&mut self, ctx: &egui::Context, need_book: bool) {
        if self.license_checking {
            return;
        }
        let Some(saved) = self.saved_session.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        self.license_checking = true;
        self.license_rx = Some(rx);
        thread::spawn(move || {
            let result = license::refresh_session_online(
                &saved.username,
                &saved.session_token,
                &saved.session_id,
            );
            let paid_openings = match &result {
                Ok(sess) if sess.tier != "lite_1d" && need_book => {
                    license::fetch_paid_openings_online(
                        &saved.username,
                        &saved.session_token,
                        &saved.session_id,
                    )
                    .ok()
                }
                _ => None,
            };
            let _ = tx.send(LicenseCheckResult {
                saved_session: Some(saved),
                is_heartbeat: true,
                result,
                paid_openings,
            });
            ctx_clone.request_repaint();
        });
    }

    fn ensure_stockfish_async(&mut self, ctx: &egui::Context) {
        if self.stockfish_downloading || engine::stockfish_exists() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        self.stockfish_downloading = true;
        self.stockfish_rx = Some(rx);
        if let Ok(mut st) = self.overlay_state.lock() {
            st.status = "Downloading Stockfish engine (first run)...".to_string();
        }
        thread::spawn(move || {
            let res = engine::ensure_stockfish_installed().map(|_| ());
            let _ = tx.send(res);
            ctx_clone.request_repaint();
        });
    }

    fn apply_license_limits(&mut self, session: &LicenseSession) {
        self.max_elo_shared.store(session.max_elo, Ordering::Relaxed);
        self.max_movetime_shared
            .store(session.max_movetime_ms, Ordering::Relaxed);
        let is_paid = session.tier != "lite_1d";
        if let Ok(mut guard) = self.opening_shared.lock() {
            guard.allow_openings = is_paid;
            if !is_paid {
                guard.openings = vec![engine_best_opening()];
            }
        }
        if !is_paid {
            self.show_opening_search = false;
            self.paid_openings = vec![engine_best_opening()];
        }
        if self.elo > session.max_elo {
            self.elo = session.max_elo;
            self.elo_shared.store(self.elo, Ordering::Relaxed);
        }
        if self.movetime_ms > session.max_movetime_ms {
            self.movetime_ms = session.max_movetime_ms;
            self.movetime_shared
                .store(self.movetime_ms, Ordering::Relaxed);
        }
    }

    fn sync_opening_runtime(&self, allow_openings: bool) {
        if let Ok(mut guard) = self.opening_shared.lock() {
            guard.white_opening_id = self.opening_prefs.white_opening_id.clone();
            guard.black_opening_id = self.opening_prefs.black_opening_id.clone();
            guard.allow_openings = allow_openings;
            guard.openings = self.paid_openings.clone();
        }
    }

    fn lock_session(&mut self, reason: String, clear_saved: bool) {
        self.stop_watching();
        self.calibrating = false;
        self.show_opening_search = false;
        self.paid_openings = vec![engine_best_opening()];
        if let Ok(mut guard) = self.opening_shared.lock() {
            guard.allow_openings = false;
            guard.openings = vec![engine_best_opening()];
        }
        if let Ok(mut guard) = self.license_shared.lock() {
            *guard = None;
        }
        self.license_session = None;
        self.saved_session = None;
        self.password_input.zeroize();
        self.last_heartbeat_at = None;
        self.heartbeat_failures = 0;
        self.license_status = reason;
        if clear_saved {
            license::clear_saved_session();
        }
    }

    fn start_watching(&mut self, ctx: &egui::Context) {
        if self.watching || self.stockfish_downloading {
            return;
        }
        let Some(ref session) = self.license_session else {
            return;
        };
        if let Err(err) = session.verify_live_lease() {
            let clear = !err.contains("Reconnecting");
            self.lock_session(err, clear);
            return;
        }

        let config = self.config;
        let _ = config.save(resolve_writable_path(DEFAULT_CONFIG_PATH));

        let templates = match TemplateSet::load_preferred(resolve_asset_path(DEFAULT_TEMPLATES_DIR)) {
            Ok(t) => t,
            Err(_) => {
                if let Ok(mut st) = self.overlay_state.lock() {
                    st.status = "Failed to load piece templates (click Templates to calibrate).".to_string();
                }
                return;
            }
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let elo_shared = Arc::clone(&self.elo_shared);
        let movetime_shared = Arc::clone(&self.movetime_shared);
        let max_elo_shared = Arc::clone(&self.max_elo_shared);
        let max_movetime_shared = Arc::clone(&self.max_movetime_shared);
        let brilliant_shared = Arc::clone(&self.brilliant_shared);
        let opening_shared = Arc::clone(&self.opening_shared);
        let license_shared = Arc::clone(&self.license_shared);
        let overlay_state = Arc::clone(&self.overlay_state);
        let ctx_clone = ctx.clone();

        self.stop_flag = Some(stop_flag);
        self.watching = true;
        self.show_overlay = true;

        if let Ok(mut st) = self.overlay_state.lock() {
            st.status = "Watching board (Bullet mode)...".to_string();
        }

        thread::spawn(move || {
            let mut stockfish = match StockfishEngine::spawn() {
                Ok(sf) => sf,
                Err(err) => {
                    if let Ok(mut st) = overlay_state.lock() {
                        st.status = format!(
                            "Missing assets/stockfish/stockfish.exe — extract the full ZIP folder ({})",
                            err
                        );
                    }
                    ctx_clone.request_repaint();
                    return;
                }
            };

            if let Err(err) = stockfish.init_uci() {
                if let Ok(mut st) = overlay_state.lock() {
                    st.status = format!("UCI init error: {}", err);
                }
                ctx_clone.request_repaint();
                return;
            }

            let _ = stockfish.configure_for_bullet();
            let mut applied_elo = elo_shared
                .load(Ordering::Relaxed)
                .min(max_elo_shared.load(Ordering::Relaxed));
            let _ = stockfish.set_elo(applied_elo);

            // Dedicated non-blocking worker for Brilliant Move analysis so depth-16 searches never delay bullet arrows
            let (brilliant_tx, brilliant_rx) = mpsc::channel::<String>();
            let brilliant_stop = Arc::clone(&stop_clone);
            let brilliant_enabled_worker = Arc::clone(&brilliant_shared);
            let brilliant_overlay = Arc::clone(&overlay_state);
            let brilliant_ctx = ctx_clone.clone();
            let player_color = config.player_color;

            thread::spawn(move || {
                let mut analyzer = MoveAnalyzer::new(player_color);
                let mut bg_stockfish: Option<StockfishEngine> = None;

                while let Ok(mut fen) = brilliant_rx.recv() {
                    if brilliant_stop.load(Ordering::Relaxed) {
                        break;
                    }
                    // Drain queued FENs so we always evaluate the latest board state
                    while let Ok(newer) = brilliant_rx.try_recv() {
                        fen = newer;
                    }

                    if !brilliant_enabled_worker.load(Ordering::Relaxed) {
                        analyzer.sync_fen(&fen);
                        continue;
                    }

                    if bg_stockfish.is_none() {
                        if let Ok(mut sf) = StockfishEngine::spawn() {
                            if sf.init_uci().is_ok() {
                                let _ = sf.configure_resources(2, 64);
                                bg_stockfish = Some(sf);
                            }
                        }
                    }

                    if let Some(ref mut sf) = bg_stockfish {
                        if let Ok(Some(move_report)) = analyzer.process_fen(&fen, sf) {
                            if move_report.is_brilliant {
                                let dest = move_report
                                    .played_move
                                    .as_deref()
                                    .and_then(|m| m.get(2..4))
                                    .map(str::to_string);
                                if let Ok(mut st) = brilliant_overlay.lock() {
                                    st.brilliant_dest_square = dest;
                                    st.brilliant_until =
                                        Some(Instant::now() + BRILLIANT_DISPLAY_DURATION);
                                    st.status = "!! Brilliant Move detected!".to_string();
                                }
                                brilliant_ctx.request_repaint();
                                brilliant_ctx.request_repaint_of(ViewportId::from_hash_of(
                                    "chess_board_overlay",
                                ));
                            }
                        }
                    }
                }
            });

            let mut tracker = BoardTracker::new(config, templates);
            let mut game_state = GameState::new();
            let mut last_valid_fen: Option<String> = None;
            let mut pending_fen: Option<String> = None;
            let mut invalid_streak: u8 = 0;

            while !stop_clone.load(Ordering::Relaxed) {
                let desired_elo = elo_shared
                    .load(Ordering::Relaxed)
                    .min(max_elo_shared.load(Ordering::Relaxed));
                if desired_elo != applied_elo {
                    if let Ok(clamped) = stockfish.set_elo(desired_elo) {
                        applied_elo = clamped;
                    }
                }

                match tracker.capture_fen_fast(config.player_color) {
                    Ok(None) => {
                        // Pixel buffer unchanged — zero classification needed
                        if let Some(pending) = pending_fen.take() {
                            // Board settled on `pending`! Proceed immediately
                            if last_valid_fen.as_deref() != Some(pending.as_str()) {
                                handle_settled_fen(
                                    pending,
                                    config.player_color,
                                    &mut game_state,
                                    &mut last_valid_fen,
                                    &brilliant_tx,
                                    &mut stockfish,
                                    applied_elo,
                                    &movetime_shared,
                                    &max_movetime_shared,
                                    &opening_shared,
                                    &license_shared,
                                    &stop_clone,
                                    &overlay_state,
                                    &ctx_clone,
                                );
                                continue;
                            }
                        }
                        thread::sleep(Duration::from_millis(10));
                    }
                    Ok(Some(fen)) => {
                        if !is_valid_fen(&fen) {
                            pending_fen = None;
                            tracker.reset_cache();
                            invalid_streak = invalid_streak.saturating_add(1);
                            if invalid_streak >= 3 {
                                if let Ok(mut st) = overlay_state.lock() {
                                    st.status = format!("Invalid FEN: {}", fen);
                                }
                                ctx_clone.request_repaint();
                            }
                            thread::sleep(Duration::from_millis(20));
                            continue;
                        }
                        invalid_streak = 0;

                        if last_valid_fen.as_deref() == Some(fen.as_str()) {
                            pending_fen = None;
                            thread::sleep(Duration::from_millis(10));
                            continue;
                        }

                        // Wait 15ms once for animation settling; next identical frame triggers immediately
                        if pending_fen.as_deref() != Some(fen.as_str()) {
                            pending_fen = Some(fen);
                            thread::sleep(Duration::from_millis(15));
                            continue;
                        }
                        pending_fen = None;

                        handle_settled_fen(
                            fen,
                            config.player_color,
                            &mut game_state,
                            &mut last_valid_fen,
                            &brilliant_tx,
                            &mut stockfish,
                            applied_elo,
                            &movetime_shared,
                            &max_movetime_shared,
                            &opening_shared,
                            &license_shared,
                            &stop_clone,
                            &overlay_state,
                            &ctx_clone,
                        );
                    }
                    Err(err) => {
                        if let Ok(mut st) = overlay_state.lock() {
                            st.status = format!("Capture error: {}", err);
                        }
                        ctx_clone.request_repaint();
                        thread::sleep(Duration::from_millis(40));
                    }
                }
            }
        });
    }

    fn stop_watching(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.watching = false;
        self.show_overlay = false;
        self.overlay_excluded_from_capture = false;
        if let Ok(mut st) = self.overlay_state.lock() {
            st.best_move = None;
            st.evaluation = None;
            st.current_fen = None;
            st.status = "Stopped watching.".to_string();
        }
    }

    fn begin_snip_calibration(&mut self, ctx: &egui::Context) {
        self.stop_watching();

        let ppp = ctx.pixels_per_point();
        let window_center = ctx.input(|i| i.viewport().outer_rect).map(|r| {
            let c = r.center();
            ((c.x * ppp).round() as i32, (c.y * ppp).round() as i32)
        });

        let capture_res = (|| -> Result<SnipBackdrop, Box<dyn std::error::Error>> {
            let monitor = if let Some((cx, cy)) = window_center {
                Monitor::from_point(cx, cy).ok()
            } else {
                None
            };
            let monitor = match monitor {
                Some(m) => m,
                None => {
                    let monitors = Monitor::all()?;
                    monitors
                        .into_iter()
                        .find(|m| m.is_primary().unwrap_or(false))
                        .or_else(|| Monitor::all().ok().and_then(|v| v.into_iter().next()))
                        .ok_or("no monitor found")?
                }
            };

            let mon_x = monitor.x()?;
            let mon_y = monitor.y()?;
            let img = monitor.capture_image()?;
            let mon_w = img.width();
            let mon_h = img.height();

            let color_image = ColorImage::from_rgba_unmultiplied(
                [mon_w as usize, mon_h as usize],
                img.as_raw(),
            );
            let texture = ctx.load_texture("snip_backdrop", color_image, TextureOptions::LINEAR);

            Ok(SnipBackdrop {
                texture,
                mon_x,
                mon_y,
                mon_w,
                mon_h,
            })
        })();

        match capture_res {
            Ok(backdrop) => {
                self.snip_backdrop = Some(backdrop);
                self.calibrating = true;
                self.snip_start = None;
                self.snip_current = None;
            }
            Err(err) => {
                if let Ok(mut st) = self.overlay_state.lock() {
                    st.status = format!("Failed to capture screen for calibration: {}", err);
                }
            }
        }
    }

    fn render_snip_calibrator(&mut self, ctx: &egui::Context) {
        let Some(ref backdrop) = self.snip_backdrop else {
            self.calibrating = false;
            return;
        };
        let tex_id = backdrop.texture.id();
        let mon_x = backdrop.mon_x;
        let mon_y = backdrop.mon_y;
        let mon_w = backdrop.mon_w;
        let mon_h = backdrop.mon_h;

        let ppp = ctx.pixels_per_point();
        let snip_id = ViewportId::from_hash_of("chess_snip_calibrator");
        let builder = ViewportBuilder::default()
            .with_title("Select Chessboard")
            .with_decorations(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_position(Pos2::new(mon_x as f32 / ppp, mon_y as f32 / ppp))
            .with_inner_size(Vec2::new(mon_w as f32 / ppp, mon_h as f32 / ppp));

        let mut finished_region: Option<BoardRegion> = None;
        let mut cancelled = false;

        ctx.show_viewport_immediate(snip_id, builder, |snip_ui, _class| {
            let snip_ctx = snip_ui.ctx().clone();
            if snip_ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.pointer.secondary_clicked())
            {
                cancelled = true;
            }

            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(snip_ui, |ui| {
                    let screen_rect = ui.max_rect();
                    let response =
                        ui.allocate_rect(screen_rect, egui::Sense::click_and_drag());
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Default);

                    let painter = ui.painter();
                    let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                    // Draw frozen screenshot of the desktop
                    painter.image(tex_id, screen_rect, full_uv, Color32::WHITE);
                    // Dim the entire screenshot like Windows Snipping Tool
                    painter.rect_filled(
                        screen_rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(0, 0, 0, 120),
                    );

                    // Top instruction banner
                    let banner_rect = Rect::from_center_size(
                        Pos2::new(screen_rect.center().x, screen_rect.top() + 36.0),
                        Vec2::new(430.0, 36.0),
                    );
                    painter.rect_filled(
                        banner_rect,
                        CornerRadius::same(8),
                        Color32::from_rgba_unmultiplied(20, 20, 25, 225),
                    );
                    painter.text(
                        banner_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drag a box around the 8x8 chessboard (Esc to cancel)",
                        FontId::proportional(16.0),
                        Color32::WHITE,
                    );

                    if response.drag_started() {
                        self.snip_start = response.interact_pointer_pos();
                        self.snip_current = self.snip_start;
                    }
                    if response.dragged() {
                        self.snip_current = response.interact_pointer_pos();
                    }

                    if let (Some(start), Some(curr)) = (self.snip_start, self.snip_current) {
                        let sel = Rect::from_two_pos(start, curr).intersect(screen_rect);
                        if sel.width() > 1.0 && sel.height() > 1.0 {
                            // Draw bright untinted cutout of the screenshot inside the selection
                            let u0 = (sel.left() - screen_rect.left()) / screen_rect.width();
                            let v0 = (sel.top() - screen_rect.top()) / screen_rect.height();
                            let u1 = (sel.right() - screen_rect.left()) / screen_rect.width();
                            let v1 = (sel.bottom() - screen_rect.top()) / screen_rect.height();
                            let sel_uv = Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1));
                            painter.image(tex_id, sel, sel_uv, Color32::WHITE);

                            // Green border + 8x8 alignment grid
                            painter.rect_stroke(
                                sel,
                                CornerRadius::ZERO,
                                Stroke::new(2.5, Color32::from_rgb(46, 204, 113)),
                                egui::StrokeKind::Outside,
                            );

                            let grid_color = Color32::from_rgba_unmultiplied(46, 204, 113, 140);
                            for i in 1..8 {
                                let t = i as f32 / 8.0;
                                let x = sel.left() + sel.width() * t;
                                let y = sel.top() + sel.height() * t;
                                painter.line_segment(
                                    [Pos2::new(x, sel.top()), Pos2::new(x, sel.bottom())],
                                    Stroke::new(1.0, grid_color),
                                );
                                painter.line_segment(
                                    [Pos2::new(sel.left(), y), Pos2::new(sel.right(), y)],
                                    Stroke::new(1.0, grid_color),
                                );
                            }

                            if response.drag_stopped() {
                                let px_x = mon_x + (u0 * mon_w as f32).round() as i32;
                                let px_y = mon_y + (v0 * mon_h as f32).round() as i32;
                                let px_w = ((u1 - u0) * mon_w as f32).round() as u32;
                                let px_h = ((v1 - v0) * mon_h as f32).round() as u32;
                                if px_w >= 64 && px_h >= 64 {
                                    finished_region = Some(BoardRegion {
                                        x: px_x,
                                        y: px_y,
                                        width: px_w,
                                        height: px_h,
                                    });
                                } else {
                                    cancelled = true;
                                }
                            }
                        }
                    }

                    // Always draw a crisp custom crosshair at the pointer position
                    if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        let guide = Color32::from_rgba_unmultiplied(255, 255, 255, 110);
                        painter.line_segment(
                            [Pos2::new(pos.x, screen_rect.top()), Pos2::new(pos.x, screen_rect.bottom())],
                            Stroke::new(1.0, guide),
                        );
                        painter.line_segment(
                            [Pos2::new(screen_rect.left(), pos.y), Pos2::new(screen_rect.right(), pos.y)],
                            Stroke::new(1.0, guide),
                        );
                        let arm = 12.0;
                        painter.line_segment(
                            [Pos2::new(pos.x - arm, pos.y), Pos2::new(pos.x + arm, pos.y)],
                            Stroke::new(2.0, Color32::from_rgb(46, 204, 113)),
                        );
                        painter.line_segment(
                            [Pos2::new(pos.x, pos.y - arm), Pos2::new(pos.x, pos.y + arm)],
                            Stroke::new(2.0, Color32::from_rgb(46, 204, 113)),
                        );
                    }
                });
        });

        if let Some(region) = finished_region {
            self.config.board_region = region;
            self.calibrating = false;
            self.snip_backdrop = None;
            self.snip_start = None;
            self.snip_current = None;
            let save_res = self.config.save(resolve_writable_path(DEFAULT_CONFIG_PATH));
            if let Ok(mut st) = self.overlay_state.lock() {
                st.status = match save_res {
                    Ok(()) => format!(
                        "Board area saved ({}x{} at {},{}). Click Start Watching!",
                        region.width, region.height, region.x, region.y
                    ),
                    Err(err) => format!("Failed to save config: {}", err),
                };
            }
            ctx.request_repaint();
        } else if cancelled {
            self.calibrating = false;
            self.snip_backdrop = None;
            self.snip_start = None;
            self.snip_current = None;
            if let Ok(mut st) = self.overlay_state.lock() {
                st.status = "Calibration cancelled.".to_string();
            }
        }
    }

    fn render_overlay(&mut self, ctx: &egui::Context) {
        let region = self.config.board_region;
        let player_color = self.config.player_color;
        let ppp = ctx.pixels_per_point();
        let overlay_id = ViewportId::from_hash_of("chess_board_overlay");

        let builder = ViewportBuilder::default()
            .with_title("Chess Overlay")
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            .with_position(Pos2::new(region.x as f32 / ppp, region.y as f32 / ppp))
            .with_inner_size(Vec2::new(
                (region.width.max(64) as f32) / ppp,
                (region.height.max(64) as f32) / ppp,
            ));

        ctx.show_viewport_immediate(overlay_id, builder, |overlay_ui, _class| {
            if !self.overlay_excluded_from_capture {
                unsafe {
                    if let Ok(hwnd) = FindWindowW(None, w!("Chess Overlay")) {
                        if !hwnd.is_invalid()
                            && SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).is_ok()
                        {
                            self.overlay_excluded_from_capture = true;
                        }
                    }
                }
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(overlay_ui, |ui| {
                    let rect = ui.max_rect();
                    let painter = ui.painter();

                    let (best_move, current_fen, brilliant_dest, brilliant_active) = {
                        let Ok(st) = self.overlay_state.lock() else {
                            return;
                        };
                        let active = st
                            .brilliant_until
                            .is_some_and(|until| Instant::now() < until);
                        (
                            st.best_move.clone(),
                            st.current_fen.clone(),
                            st.brilliant_dest_square.clone(),
                            active,
                        )
                    };

                    // Draw source/destination highlights + shadowed emerald arrow for Stockfish's best move
                    if let Some(ref uci) = best_move {
                        if let Some(((fr, fc), (tr, tc))) = parse_uci_move_coords(uci, player_color)
                        {
                            let src_rect = square_rect(rect, fr, fc);
                            let dst_rect = square_rect(rect, tr, tc);
                            painter.rect_filled(
                                src_rect,
                                CornerRadius::same(2),
                                Color32::from_rgba_unmultiplied(46, 204, 113, 45),
                            );
                            painter.rect_stroke(
                                dst_rect,
                                CornerRadius::same(3),
                                Stroke::new(2.0, Color32::from_rgba_unmultiplied(46, 204, 113, 150)),
                                egui::StrokeKind::Inside,
                            );

                            let from = src_rect.center();
                            let to = dst_rect.center();
                            draw_move_arrow(
                                painter,
                                from,
                                to,
                                Color32::from_rgba_unmultiplied(46, 204, 113, 225),
                            );

                            // Only show promotion popup when the moving piece is actually a pawn
                            if current_fen
                                .as_deref()
                                .is_some_and(|f| is_pawn_promotion(f, uci))
                            {
                                if let Some(promo_label) = promotion_label(uci) {
                                let mid = Pos2::new((from.x + to.x) * 0.5, from.y.min(to.y) - 24.0);
                                let badge_size = Vec2::new(146.0, 26.0);
                                let clamped_x = mid
                                    .x
                                    .clamp(rect.left() + badge_size.x * 0.5 + 4.0, rect.right() - badge_size.x * 0.5 - 4.0);
                                let clamped_y = mid
                                    .y
                                    .clamp(rect.top() + badge_size.y * 0.5 + 4.0, rect.bottom() - badge_size.y * 0.5 - 4.0);
                                let badge_rect = Rect::from_center_size(
                                    Pos2::new(clamped_x, clamped_y),
                                    badge_size,
                                );
                                painter.rect_filled(
                                    badge_rect.translate(Vec2::new(1.5, 2.0)),
                                    CornerRadius::same(6),
                                    Color32::from_rgba_unmultiplied(0, 0, 0, 115),
                                );
                                painter.rect_filled(
                                    badge_rect,
                                    CornerRadius::same(6),
                                    Color32::from_rgba_unmultiplied(20, 108, 60, 240),
                                );
                                painter.rect_stroke(
                                    badge_rect,
                                    CornerRadius::same(6),
                                    Stroke::new(1.5, Color32::from_rgb(130, 235, 175)),
                                    egui::StrokeKind::Inside,
                                );
                                painter.text(
                                    badge_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    promo_label,
                                    FontId::proportional(14.0),
                                    Color32::WHITE,
                                );
                                }
                            }
                        }
                    }

                    // Draw cyan Brilliant Move highlight and badge for 3 seconds
                    if brilliant_active {
                        if let Some(ref sq) = brilliant_dest {
                            if let Some((r, c)) = parse_square_coords(sq, player_color) {
                                let sq_rect = square_rect(rect, r, c);
                                painter.rect_filled(
                                    sq_rect,
                                    CornerRadius::same(4),
                                    Color32::from_rgba_unmultiplied(0, 229, 255, 95),
                                );
                                painter.rect_stroke(
                                    sq_rect,
                                    CornerRadius::same(4),
                                    Stroke::new(3.0, Color32::from_rgb(0, 229, 255)),
                                    egui::StrokeKind::Inside,
                                );
                            }
                        }

                        // Cyan "!! Brilliant Move!" badge at top center of the overlay
                        let badge_size = Vec2::new(190.0, 34.0);
                        let badge_rect = Rect::from_center_size(
                            Pos2::new(rect.center().x, rect.top() + 26.0),
                            badge_size,
                        );
                        painter.rect_filled(
                            badge_rect.translate(Vec2::new(1.5, 2.5)),
                            CornerRadius::same(8),
                            Color32::from_rgba_unmultiplied(0, 0, 0, 120),
                        );
                        painter.rect_filled(
                            badge_rect,
                            CornerRadius::same(8),
                            Color32::from_rgba_unmultiplied(0, 188, 212, 240),
                        );
                        painter.rect_stroke(
                            badge_rect,
                            CornerRadius::same(8),
                            Stroke::new(2.0, Color32::from_rgb(178, 255, 255)),
                            egui::StrokeKind::Inside,
                        );
                        painter.text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "!! Brilliant Move!",
                            FontId::proportional(17.0),
                            Color32::WHITE,
                        );

                        ui.ctx().request_repaint_after(Duration::from_millis(50));
                    }
                });
        });
    }
}

impl eframe::App for ChessCoachApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        Color32::TRANSPARENT.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        if let Some(rx) = self.license_rx.take() {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.license_checking = false;
                    match outcome.result {
                        Ok(session) => {
                            if let Some(ref saved) = outcome.saved_session {
                                let _ = license::save_session(saved);
                                self.saved_session = Some(saved.clone());
                            }
                            if let Some(book) = outcome.paid_openings {
                                self.paid_openings = book;
                            }
                            self.apply_license_limits(&session);
                            self.sync_opening_runtime(session.tier != "lite_1d");
                            if let Ok(mut guard) = self.license_shared.lock() {
                                *guard = Some(session.clone());
                            }
                            self.password_input.clear();
                            self.license_session = Some(session);
                            self.last_heartbeat_at = Some(Instant::now());
                            self.heartbeat_failures = 0;
                            self.license_status.clear();
                            self.ensure_stockfish_async(&ctx);
                        }
                        Err(LicenseError::Rejected(msg)) => {
                            self.lock_session(msg, true);
                        }
                        Err(LicenseError::Network(msg)) => {
                            if outcome.is_heartbeat && self.license_session.is_some() {
                                self.heartbeat_failures = self.heartbeat_failures.saturating_add(1);
                                self.last_heartbeat_at = Some(Instant::now());
                                if self.heartbeat_failures >= 3 {
                                    self.lock_session(
                                        "License heartbeat failed repeatedly. Reconnect and reactivate."
                                            .to_string(),
                                        false,
                                    );
                                }
                            } else {
                                self.license_status = msg;
                            }
                        }
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.license_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(80));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.license_checking = false;
                    if self.license_session.is_none() {
                        self.license_status = "License verification interrupted.".to_string();
                    }
                }
            }
        }

        if let Some(rx) = self.stockfish_rx.take() {
            match rx.try_recv() {
                Ok(Ok(())) => {
                    self.stockfish_downloading = false;
                    if let Ok(mut st) = self.overlay_state.lock() {
                        st.status = "Stockfish ready".to_string();
                    }
                }
                Ok(Err(err)) => {
                    self.stockfish_downloading = false;
                    if let Ok(mut st) = self.overlay_state.lock() {
                        st.status = err;
                    }
                }
                Err(mpsc::TryRecvError::Empty) => {
                    self.stockfish_rx = Some(rx);
                    ctx.request_repaint_after(Duration::from_millis(120));
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.stockfish_downloading = false;
                }
            }
        }

        if license::is_environment_tampered() {
            if self.license_session.is_some() {
                self.lock_session("Security violation detected.".to_string(), false);
            }
            std::process::exit(1);
        } else if let Some(ref session) = self.license_session {
            if session.is_locally_expired() {
                let clear = session.expires_at.is_some_and(|e| session.effective_now() >= e);
                self.lock_session("Session expired. Sign in again.".to_string(), clear);
            } else if !self.license_checking
                && self
                    .last_heartbeat_at
                    .is_some_and(|t| t.elapsed() >= LICENSE_HEARTBEAT_INTERVAL)
            {
                let need_book = session.tier != "lite_1d" && self.paid_openings.len() <= 1;
                self.begin_session_refresh(&ctx, need_book);
            }
        }

        // Execute delayed template capture after the snipping overlay has closed
        if let Some(when) = self.pending_calibrate_at {
            if Instant::now() >= when {
                self.pending_calibrate_at = None;
                let result = self
                    .config
                    .save(resolve_writable_path(DEFAULT_CONFIG_PATH))
                    .and_then(|_| {
                        calibrate_starting_position(
                            &self.config,
                            resolve_writable_path(DEFAULT_TEMPLATES_DIR),
                        )
                    });
                if let Ok(mut st) = self.overlay_state.lock() {
                    st.status = match result {
                        Ok(()) => "Calibrated & saved templates!".to_string(),
                        Err(err) => format!("Calibration error: {}", err),
                    };
                }
            } else {
                ctx.request_repaint_after(Duration::from_millis(30));
            }
        }

        if !self.bg_checked {
            self.bg_checked = true;
            if let Some(mut bg_bytes) = crate::vault::decrypt_menu_bg() {
                if let Ok(decoded) = image::load_from_memory(&bg_bytes) {
                    let rgba = decoded.to_rgba8();
                    let size = [rgba.width() as usize, rgba.height() as usize];
                    let color_image = ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                    self.bg_texture = Some(ctx.load_texture(
                        "menu_bg",
                        color_image,
                        TextureOptions::LINEAR,
                    ));
                }
                bg_bytes.zeroize();
            }
        }

        let panel_frame = egui::Frame::NONE
            .fill(Color32::from_rgb(12, 14, 18))
            .inner_margin(egui::Margin::same(12));

        egui::CentralPanel::default().frame(panel_frame).show(ui, |ui| {
            let full_rect = ui.ctx().content_rect();
            if let Some(ref tex) = self.bg_texture {
                let tex_size = tex.size_vec2();
                let panel_ar = full_rect.width() / full_rect.height().max(1.0);
                let tex_ar = tex_size.x / tex_size.y.max(1.0);
                let uv = if tex_ar > panel_ar {
                    let w = panel_ar / tex_ar;
                    let pad = (1.0 - w) * 0.5;
                    Rect::from_min_max(Pos2::new(pad, 0.0), Pos2::new(1.0 - pad, 1.0))
                } else {
                    let h = tex_ar / panel_ar;
                    let pad = (1.0 - h) * 0.15;
                    Rect::from_min_max(Pos2::new(0.0, pad), Pos2::new(1.0, (pad + h).min(1.0)))
                };
                ui.painter()
                    .image(tex.id(), full_rect, uv, Color32::WHITE);
                ui.painter().rect_filled(
                    full_rect,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(10, 12, 16, 70),
                );
            }

            let Some(session) = self.license_session.clone() else {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(12, 15, 21, 165))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20)))
                    .corner_radius(CornerRadius::same(6))
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Glockyton External Chess.com")
                                    .size(14.0)
                                    .strong()
                                    .color(Color32::from_rgb(242, 245, 250)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new("LOCKED")
                                        .size(11.0)
                                        .strong()
                                        .color(Color32::from_rgb(248, 113, 113)),
                                );
                            });
                        });
                    });

                let spacer = (ui.available_height() - 220.0).max(8.0);
                ui.add_space(spacer);

                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(12, 15, 21, 195))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(12))
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new("Account Sign In")
                                .size(13.5)
                                .strong()
                                .color(Color32::from_rgb(242, 245, 250)),
                        );
                        ui.add_space(3.0);
                        ui.label(
                            egui::RichText::new("Register & activate your key at glockyton.cc")
                                .size(11.0)
                                .color(Color32::from_rgb(165, 175, 190)),
                        );
                        ui.add_space(6.0);
                        ui.add_enabled(
                            !self.license_checking,
                            egui::TextEdit::singleline(&mut self.username_input)
                                .hint_text("Username")
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(5.0);
                        let pw_resp = ui.add_enabled(
                            !self.license_checking,
                            egui::TextEdit::singleline(&mut self.password_input)
                                .password(true)
                                .hint_text("Password")
                                .desired_width(f32::INFINITY),
                        );
                        let enter_pressed =
                            pw_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                        ui.add_space(8.0);
                        let btn_text = if self.license_checking {
                            "Signing In..."
                        } else {
                            "Sign In"
                        };
                        let activate_btn = egui::Button::new(
                            egui::RichText::new(btn_text)
                                .size(13.0)
                                .strong()
                                .color(Color32::WHITE),
                        )
                        .fill(Color32::from_rgba_unmultiplied(20, 184, 166, 235))
                        .corner_radius(CornerRadius::same(6))
                        .min_size(Vec2::new(ui.available_width(), 30.0));

                        if (ui.add_enabled(!self.license_checking, activate_btn).clicked()
                            || enter_pressed)
                            && !self.license_checking
                        {
                            let u = self.username_input.trim().to_string();
                            let p = std::mem::take(&mut self.password_input);
                            self.begin_account_login(&ctx, u, p);
                        }

                        if !self.license_status.is_empty() {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(&self.license_status)
                                    .size(11.0)
                                    .color(Color32::from_rgb(251, 191, 36)),
                            );
                        }
                    });
                return;
            };

            // Slim top header bar
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(12, 15, 21, 165))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 20)))
                .corner_radius(CornerRadius::same(6))
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new("Glockyton External Chess.com")
                                .size(14.0)
                                .strong()
                                .color(Color32::from_rgb(242, 245, 250)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Sign Out").on_hover_text("Sign out of account").clicked() {
                                self.lock_session("Signed out.".to_string(), true);
                            }
                            let (status_tag, tag_color) = if self.watching {
                                ("LIVE", Color32::from_rgb(72, 219, 132))
                            } else {
                                ("IDLE", Color32::from_rgb(155, 165, 180))
                            };
                            ui.label(
                                egui::RichText::new(status_tag)
                                    .size(11.0)
                                    .strong()
                                    .color(tag_color),
                            );
                        });
                    });
                    ui.horizontal(|ui| {
                        let tier_color = if session.tier == "lite_1d" {
                            Color32::from_rgb(251, 191, 36)
                        } else {
                            Color32::from_rgb(45, 212, 191)
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "{} · {} · {}",
                                session.username,
                                session.tier_label,
                                session.remaining_label()
                            ))
                            .size(10.5)
                            .color(tier_color),
                        );
                    });
                });

            let is_paid_tier = session.tier != "lite_1d";

            if self.show_opening_search && is_paid_tier {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(12, 15, 21, 225))
                    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(45, 212, 191, 90)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Opening Book Search")
                                    .size(13.0)
                                    .strong()
                                    .color(Color32::from_rgb(45, 212, 191)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("Close").clicked() {
                                    self.show_opening_search = false;
                                }
                            });
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.opening_search_query)
                                    .hint_text("Search opening, ECO (B12), or moves...")
                                    .desired_width(ui.available_width() - 48.0),
                            );
                            if ui
                                .add_enabled(
                                    !self.opening_search_query.is_empty(),
                                    egui::Button::new("Clear"),
                                )
                                .clicked()
                            {
                                self.opening_search_query.clear();
                            }
                        });

                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut self.opening_side_filter, None, "All");
                            ui.selectable_value(
                                &mut self.opening_side_filter,
                                Some(PlayerColor::White),
                                "White",
                            );
                            ui.selectable_value(
                                &mut self.opening_side_filter,
                                Some(PlayerColor::Black),
                                "Black",
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let matches = openings::search_openings(
                                    &self.paid_openings,
                                    &self.opening_search_query,
                                    self.opening_side_filter,
                                );
                                ui.label(
                                    egui::RichText::new(format!("{} found", matches.len()))
                                        .size(10.5)
                                        .color(Color32::from_rgb(150, 160, 175)),
                                );
                            });
                        });

                        ui.add_space(4.0);
                        let matches: Vec<RuntimeOpening> = openings::search_openings(
                            &self.paid_openings,
                            &self.opening_search_query,
                            self.opening_side_filter,
                        )
                        .into_iter()
                        .cloned()
                        .collect();
                        egui::ScrollArea::vertical()
                            .max_height(155.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                if matches.is_empty() {
                                    ui.label(
                                        egui::RichText::new("No matching openings found.")
                                            .size(11.5)
                                            .color(Color32::from_rgb(155, 165, 180)),
                                    );
                                }
                                for spec in matches {
                                    let is_selected = match spec.side {
                                        OpeningSide::White => {
                                            self.opening_prefs.white_opening_id == spec.id
                                        }
                                        OpeningSide::Black => {
                                            self.opening_prefs.black_opening_id == spec.id
                                        }
                                        OpeningSide::Both => {
                                            self.opening_prefs.id_for(self.config.player_color)
                                                == spec.id
                                        }
                                    };
                                    let stroke_color = if is_selected {
                                        Color32::from_rgb(45, 212, 191)
                                    } else {
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 22)
                                    };
                                    let fill_color = if is_selected {
                                        Color32::from_rgba_unmultiplied(20, 72, 68, 170)
                                    } else {
                                        Color32::from_rgba_unmultiplied(20, 25, 34, 185)
                                    };

                                    let resp = egui::Frame::NONE
                                        .fill(fill_color)
                                        .stroke(Stroke::new(1.0, stroke_color))
                                        .corner_radius(CornerRadius::same(5))
                                        .inner_margin(egui::Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                let (side_txt, side_col) = match spec.side {
                                                    OpeningSide::White => (
                                                        "W",
                                                        Color32::from_rgb(235, 240, 248),
                                                    ),
                                                    OpeningSide::Black => (
                                                        "B",
                                                        Color32::from_rgb(160, 172, 190),
                                                    ),
                                                    OpeningSide::Both => (
                                                        "ANY",
                                                        Color32::from_rgb(45, 212, 191),
                                                    ),
                                                };
                                                ui.label(
                                                    egui::RichText::new(format!("[{}]", side_txt))
                                                        .size(10.5)
                                                        .strong()
                                                        .color(side_col),
                                                );
                                                ui.label(
                                                    egui::RichText::new(&spec.name)
                                                        .size(12.0)
                                                        .strong()
                                                        .color(Color32::from_rgb(240, 244, 250)),
                                                );
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        if is_selected {
                                                            ui.label(
                                                                egui::RichText::new("ACTIVE")
                                                                    .size(10.0)
                                                                    .strong()
                                                                    .color(Color32::from_rgb(
                                                                        45, 212, 191,
                                                                    )),
                                                            );
                                                        }
                                                        ui.label(
                                                            egui::RichText::new(&spec.eco)
                                                                .size(10.5)
                                                                .color(Color32::from_rgb(
                                                                    150, 165, 185,
                                                                )),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.label(
                                                egui::RichText::new(&spec.line)
                                                    .size(10.5)
                                                    .color(Color32::from_rgb(165, 175, 190)),
                                            );
                                        })
                                        .response
                                        .interact(egui::Sense::click());

                                    if resp.clicked() {
                                        let target_color = match spec.side {
                                            OpeningSide::White => PlayerColor::White,
                                            OpeningSide::Black => PlayerColor::Black,
                                            OpeningSide::Both => self.config.player_color,
                                        };
                                        self.opening_prefs.set_for(target_color, &spec.id);
                                        self.opening_prefs.save();
                                        self.sync_opening_runtime(true);
                                        if let Ok(mut st) = self.overlay_state.lock() {
                                            let side_name = match target_color {
                                                PlayerColor::White => "White",
                                                PlayerColor::Black => "Black",
                                            };
                                            st.status = format!(
                                                "{} opening: {}",
                                                side_name, spec.name
                                            );
                                        }
                                        self.show_opening_search = false;
                                    }
                                    ui.add_space(4.0);
                                }
                            });
                    });
                ui.add_space(6.0);
            } else {
                // Leave open space above the bottom control dock so background art stays prominent
                let dock_height = if self.show_bounds { 294.0 } else { 262.0 };
                let spacer = (ui.available_height() - dock_height).max(8.0);
                ui.add_space(spacer);
            }

            // Streamlined bottom control dock
            egui::Frame::NONE
                .fill(Color32::from_rgba_unmultiplied(12, 15, 21, 185))
                .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 26)))
                .corner_radius(CornerRadius::same(8))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Elo");
                        if ui
                            .add(egui::Slider::new(&mut self.elo, MIN_ELO..=session.max_elo))
                            .changed()
                        {
                            self.elo_shared.store(self.elo, Ordering::Relaxed);
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("Think ms");
                        if ui
                            .add(egui::Slider::new(
                                &mut self.movetime_ms,
                                MIN_MOVETIME_MS..=session.max_movetime_ms,
                            ))
                            .changed()
                        {
                            self.movetime_shared
                                .store(self.movetime_ms, Ordering::Relaxed);
                        }
                    });

                    ui.horizontal(|ui| {
                        for (label, ms) in [
                            ("Bullet", 35u16),
                            ("Blitz", 100u16),
                            ("Rapid", 500u16),
                            ("1s", 1000u16),
                            ("3s", 3000u16),
                        ] {
                            let allowed = ms <= session.max_movetime_ms;
                            let selected = self.movetime_ms == ms;
                            let resp = ui.add_enabled(
                                allowed,
                                egui::Button::selectable(selected, label),
                            );
                            if !allowed {
                                resp.on_disabled_hover_text("Paid tier required");
                            } else if resp.clicked() {
                                self.movetime_ms = ms;
                                self.movetime_shared.store(ms, Ordering::Relaxed);
                            }
                        }
                    });

                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        let mut changed = false;
                        changed |= ui
                            .selectable_value(&mut self.config.player_color, PlayerColor::White, "White")
                            .changed();
                        changed |= ui
                            .selectable_value(&mut self.config.player_color, PlayerColor::Black, "Black")
                            .changed();
                        if changed {
                            let _ = self.config.save(resolve_writable_path(DEFAULT_CONFIG_PATH));
                        }
                        ui.separator();
                        ui.checkbox(&mut self.show_overlay, "Overlay");
                        if ui
                            .checkbox(&mut self.brilliant_enabled, "Brilliant")
                            .changed()
                        {
                            self.brilliant_shared
                                .store(self.brilliant_enabled, Ordering::Relaxed);
                        }
                    });

                    ui.add_space(3.0);
                    ui.horizontal(|ui| {
                        ui.label("Opening");
                        if is_paid_tier {
                            let active_id = self.opening_prefs.id_for(self.config.player_color);
                            let label = openings::find_opening(&self.paid_openings, active_id)
                                .map(|o| {
                                    if o.id == OPENING_NONE_ID {
                                        o.name.clone()
                                    } else {
                                        format!("{} ({})", o.name, o.eco)
                                    }
                                })
                                .unwrap_or_else(|| "Engine Best (No Book)".to_string());
                            if ui
                                .selectable_label(self.show_opening_search, label)
                                .on_hover_text("Click to search & choose openings")
                                .clicked()
                            {
                                self.show_opening_search = !self.show_opening_search;
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .button(if self.show_opening_search {
                                        "Hide"
                                    } else {
                                        "Search"
                                    })
                                    .clicked()
                                {
                                    self.show_opening_search = !self.show_opening_search;
                                }
                            });
                        } else {
                            let locked_btn = ui.add_enabled(
                                false,
                                egui::Button::new("Engine Best (Paid Only)"),
                            );
                            locked_btn.on_disabled_hover_text("Paid tier required");
                        }
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let auto_resp = ui.add_enabled(
                            session.allow_auto_detect,
                            egui::Button::new("Auto Detect"),
                        );
                        if !session.allow_auto_detect {
                            auto_resp.on_disabled_hover_text("Paid tier required");
                        } else if auto_resp.clicked() {
                            self.stop_watching();
                            match auto_detect_board() {
                                Ok(region) => {
                                    self.config.board_region = region;
                                    let _ = self.config.save(resolve_writable_path(DEFAULT_CONFIG_PATH));
                                    if let Ok(mut st) = self.overlay_state.lock() {
                                        st.status = format!(
                                            "Detected: {}x{} at {},{}",
                                            region.width, region.height, region.x, region.y
                                        );
                                    }
                                }
                                Err(err) => {
                                    if let Ok(mut st) = self.overlay_state.lock() {
                                        st.status = format!("Auto detect failed: {}", err);
                                    }
                                }
                            }
                        }
                        if ui.button("Snip Board").clicked() {
                            self.begin_snip_calibration(&ctx);
                        }
                        if ui.button("Templates").clicked() {
                            self.stop_watching();
                            self.pending_calibrate_at =
                                Some(Instant::now() + Duration::from_millis(100));
                        }
                        ui.toggle_value(&mut self.show_bounds, "Bounds");
                    });

                    if self.show_bounds {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label("X");
                            ui.add(egui::DragValue::new(&mut self.config.board_region.x).speed(2));
                            ui.label("Y");
                            ui.add(egui::DragValue::new(&mut self.config.board_region.y).speed(2));
                            ui.label("W");
                            ui.add(
                                egui::DragValue::new(&mut self.config.board_region.width)
                                    .range(64..=4096)
                                    .speed(2),
                            );
                            ui.label("H");
                            ui.add(
                                egui::DragValue::new(&mut self.config.board_region.height)
                                    .range(64..=4096)
                                    .speed(2),
                            );
                        });
                    }

                    ui.add_space(6.0);
                    let (btn_text, btn_fill) = if self.watching {
                        ("Stop", Color32::from_rgba_unmultiplied(195, 60, 60, 230))
                    } else {
                        ("Start", Color32::from_rgba_unmultiplied(40, 165, 95, 230))
                    };
                    let action_btn = egui::Button::new(
                        egui::RichText::new(btn_text)
                            .size(13.5)
                            .strong()
                            .color(Color32::WHITE),
                    )
                    .fill(btn_fill)
                    .corner_radius(CornerRadius::same(6))
                    .min_size(Vec2::new(ui.available_width(), 30.0));

                    if ui.add(action_btn).clicked() {
                        if self.watching {
                            self.stop_watching();
                        } else {
                            self.start_watching(&ctx);
                        }
                    }

                    ui.add_space(6.0);
                    if let Ok(st) = self.overlay_state.lock() {
                        ui.horizontal(|ui| {
                            let mv_str = st.best_move.as_deref().unwrap_or("-");
                            ui.label(
                                egui::RichText::new(format!("Best: {}", mv_str))
                                    .size(14.5)
                                    .strong()
                                    .color(Color32::from_rgb(72, 219, 132)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if let Some(eval) = st.evaluation {
                                    ui.label(
                                        egui::RichText::new(format!("{}", eval))
                                            .size(12.0)
                                            .color(Color32::from_rgb(210, 218, 230)),
                                    );
                                }
                            });
                        });
                        ui.label(
                            egui::RichText::new(&st.status)
                                .size(11.0)
                                .color(Color32::from_rgb(165, 175, 190)),
                        );
                    }
                });
        });

        if self.license_session.is_some() {
            if self.calibrating {
                self.render_snip_calibrator(&ctx);
            } else if self.show_overlay {
                self.render_overlay(&ctx);
            }
        }
    }
}

impl Drop for ChessCoachApp {
    fn drop(&mut self) {
        self.stop_watching();
    }
}

pub fn run_gui() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: ViewportBuilder::default()
            .with_title("Glockyton External Chess.com")
            .with_inner_size([365.0, 500.0])
            .with_resizable(true),
        ..Default::default()
    };

    eframe::run_native(
        "Glockyton External Chess.com",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = Color32::from_rgb(12, 14, 18);
            visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(30, 36, 48, 210);
            visuals.widgets.hovered.bg_fill = Color32::from_rgba_unmultiplied(45, 54, 72, 225);
            visuals.widgets.active.bg_fill = Color32::from_rgb(46, 204, 113);
            visuals.selection.bg_fill = Color32::from_rgb(39, 174, 96);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(ChessCoachApp::default()))
        }),
    )
}

#[allow(clippy::too_many_arguments)]
fn handle_settled_fen(
    fen: String,
    player_color: PlayerColor,
    game_state: &mut GameState,
    last_valid_fen: &mut Option<String>,
    brilliant_tx: &mpsc::Sender<String>,
    stockfish: &mut StockfishEngine,
    applied_elo: u16,
    movetime_shared: &Arc<AtomicU16>,
    max_movetime_shared: &Arc<AtomicU16>,
    opening_shared: &Arc<Mutex<OpeningRuntimeConfig>>,
    license_shared: &Arc<Mutex<Option<LicenseSession>>>,
    stop_flag: &Arc<AtomicBool>,
    overlay_state: &Arc<Mutex<OverlayState>>,
    ctx: &egui::Context,
) {
    let lease_limits = license_shared.lock().ok().and_then(|guard| {
        guard
            .as_ref()
            .and_then(|sess| sess.verify_live_lease().ok().map(|_| (sess.max_elo, sess.max_movetime_ms)))
    });
    let Some((_lease_max_elo, lease_max_movetime)) = lease_limits else {
        stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = None;
            st.status = "License lease invalid or expired.".to_string();
        }
        ctx.request_repaint();
        ctx.request_repaint_of(ViewportId::from_hash_of("chess_board_overlay"));
        return;
    };

    let player_just_moved = last_valid_fen
        .as_deref()
        .is_some_and(|prev| infer_uci_move(prev, &fen, player_color).is_some());

    *last_valid_fen = Some(fen.clone());
    let fen = game_state.update_and_format_fen(&fen, player_color);
    let _ = brilliant_tx.send(fen.clone());

    if let Ok(mut st) = overlay_state.lock() {
        st.current_fen = Some(fen.clone());
    }

    if player_just_moved {
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = None;
            if st.brilliant_until.is_none_or(|u| Instant::now() >= u) {
                st.status = "Waiting for opponent's move...".to_string();
            }
        }
        ctx.request_repaint();
        ctx.request_repaint_of(ViewportId::from_hash_of("chess_board_overlay"));
        return;
    }

    let book_choice = opening_shared.lock().ok().and_then(|guard| {
        if !guard.allow_openings {
            return None;
        }
        let active_id = match player_color {
            PlayerColor::White => guard.white_opening_id.as_str(),
            PlayerColor::Black => guard.black_opening_id.as_str(),
        };
        openings::book_move_for_opening(&guard.openings, active_id, &fen, player_color).map(
            |mv| {
                let name = openings::find_opening(&guard.openings, active_id)
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| "Book".to_string());
                (name, mv.to_string())
            },
        )
    });

    if let Some((opening_name, book_mv)) = book_choice {
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = Some(book_mv.clone());
            st.evaluation = None;
            st.status = format!("{}: {}", opening_name, book_mv);
        }
        ctx.request_repaint();
        ctx.request_repaint_of(ViewportId::from_hash_of("chess_board_overlay"));
        return;
    }

    let movetime_ms = movetime_shared
        .load(Ordering::Relaxed)
        .min(max_movetime_shared.load(Ordering::Relaxed))
        .min(lease_max_movetime) as u64;
    let mut displayed_move: Option<String> = None;
    let mut candidate_move = String::new();
    let mut candidate_streak: u8 = 0;
    let mut last_update_at: Option<Instant> = None;
    let overlay_id = ViewportId::from_hash_of("chess_board_overlay");

    let analysis_res = stockfish.analyze_fen_movetime_streaming(
        &fen,
        movetime_ms,
        Some(stop_flag.as_ref()),
        |depth, pv_move, eval| {
            if depth < 10 || stop_flag.load(Ordering::Relaxed) {
                return;
            }

            let should_update = match displayed_move.as_deref() {
                None => true,
                Some(curr) if curr == pv_move => {
                    candidate_streak = 0;
                    false
                }
                Some(_) => {
                    if candidate_move == pv_move {
                        candidate_streak = candidate_streak.saturating_add(1);
                    } else {
                        candidate_move.clear();
                        candidate_move.push_str(pv_move);
                        candidate_streak = 1;
                    }
                    let elapsed_ok = last_update_at
                        .is_none_or(|t| t.elapsed() >= Duration::from_millis(150));
                    candidate_streak >= 2 && elapsed_ok
                }
            };

            if should_update {
                displayed_move = Some(pv_move.to_string());
                candidate_streak = 0;
                last_update_at = Some(Instant::now());
                if let Ok(mut st) = overlay_state.lock() {
                    st.best_move = Some(pv_move.to_string());
                    st.evaluation = eval;
                    st.status = format!("Best: {} (d{})", pv_move, depth);
                }
                ctx.request_repaint();
                ctx.request_repaint_of(overlay_id);
            }
        },
    );

    if stop_flag.load(Ordering::Relaxed) {
        return;
    }

    match analysis_res {
        Ok(analysis) => {
            if let Ok(mut st) = overlay_state.lock() {
                if analysis.best_move == "(none)" {
                    st.status = format!("No legal move for FEN: {}", fen);
                    st.best_move = None;
                } else {
                    st.status = format!("Best: {} ({}ms)", analysis.best_move, movetime_ms);
                    st.best_move = Some(analysis.best_move);
                }
                st.evaluation = analysis.evaluation;
            }
        }
        Err(err) => {
            if let Ok(mut st) = overlay_state.lock() {
                st.status = format!("Stockfish restarted after error: {}", err);
            }
            if let Ok(mut fresh) = StockfishEngine::spawn() {
                if fresh.init_uci().is_ok() {
                    let _ = fresh.configure_for_bullet();
                    let _ = fresh.set_elo(applied_elo);
                    *stockfish = fresh;
                }
            }
        }
    }
    ctx.request_repaint();
    ctx.request_repaint_of(overlay_id);
}

/// Maps an algebraic square (e.g. `"e2"`) to `(row, col)` on screen (`0..8`, `0..8`).
fn parse_square_coords(sq: &str, orientation: PlayerColor) -> Option<(usize, usize)> {
    let bytes = sq.as_bytes();
    if bytes.len() < 2 {
        return None;
    }
    let file = bytes[0].checked_sub(b'a')? as usize;
    let rank = bytes[1].checked_sub(b'1')? as usize;
    if file >= 8 || rank >= 8 {
        return None;
    }

    match orientation {
        PlayerColor::White => Some((7 - rank, file)),
        PlayerColor::Black => Some((rank, 7 - file)),
    }
}

fn parse_uci_move_coords(
    uci: &str,
    orientation: PlayerColor,
) -> Option<((usize, usize), (usize, usize))> {
    if !uci.is_ascii() || uci.len() < 4 {
        return None;
    }
    let from = parse_square_coords(&uci[0..2], orientation)?;
    let to = parse_square_coords(&uci[2..4], orientation)?;
    Some((from, to))
}

fn square_rect(board_rect: Rect, row: usize, col: usize) -> Rect {
    let sq_w = board_rect.width() / 8.0;
    let sq_h = board_rect.height() / 8.0;
    let min = Pos2::new(
        board_rect.left() + col as f32 * sq_w,
        board_rect.top() + row as f32 * sq_h,
    );
    Rect::from_min_size(min, Vec2::new(sq_w, sq_h))
}

fn square_center(board_rect: Rect, row: usize, col: usize) -> Pos2 {
    square_rect(board_rect, row, col).center()
}

fn is_pawn_promotion(fen: &str, uci: &str) -> bool {
    if !uci.is_ascii() || uci.len() < 5 {
        return false;
    }
    let bytes = uci.as_bytes();
    let promo = bytes[4].to_ascii_lowercase();
    if !matches!(promo, b'q' | b'r' | b'b' | b'n') {
        return false;
    }
    let Some(from_file) = bytes[0].checked_sub(b'a').filter(|&f| f < 8) else {
        return false;
    };
    let Some(from_rank) = bytes[1].checked_sub(b'1').filter(|&r| r < 8) else {
        return false;
    };
    let Some(to_rank) = bytes[3].checked_sub(b'1').filter(|&r| r < 8) else {
        return false;
    };
    let Some(board) = parse_board(fen) else {
        return false;
    };
    let from_row = (7 - from_rank) as usize;
    let from_col = from_file as usize;
    match board[from_row][from_col] {
        Some('P') => to_rank == 7,
        Some('p') => to_rank == 0,
        _ => false,
    }
}

fn promotion_label(uci: &str) -> Option<&'static str> {
    match uci.as_bytes().get(4).map(|b| b.to_ascii_lowercase()) {
        Some(b'q') => Some("Promote: Queen"),
        Some(b'r') => Some("Promote: Rook"),
        Some(b'b') => Some("Promote: Bishop"),
        Some(b'n') => Some("Promote: Knight"),
        _ => None,
    }
}

/// Draws a shadowed, highlighted move arrow from `from` to `to`.
fn draw_move_arrow(painter: &egui::Painter, from: Pos2, to: Pos2, color: Color32) {
    let delta = to - from;
    let len = delta.length();
    if len < 1.0 {
        return;
    }
    let dir = delta / len;
    let perp = Vec2::new(-dir.y, dir.x);

    let head_len = 25.0_f32.min(len * 0.42);
    let head_half_width = 15.5;
    let start = from + dir * 6.0;
    let shaft_end = to - dir * head_len;

    let shadow_offset = Vec2::new(1.5, 2.0);
    let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, 105);
    painter.circle_filled(start + shadow_offset, 5.5, shadow_color);
    painter.line_segment(
        [start + shadow_offset, shaft_end + shadow_offset],
        Stroke::new(10.5, shadow_color),
    );
    painter.add(Shape::convex_polygon(
        vec![
            to + shadow_offset,
            shaft_end + perp * head_half_width + shadow_offset,
            shaft_end - perp * head_half_width + shadow_offset,
        ],
        shadow_color,
        Stroke::NONE,
    ));

    painter.circle_filled(start, 5.5, color);
    painter.line_segment([start, shaft_end], Stroke::new(10.5, color));
    painter.line_segment(
        [start, shaft_end],
        Stroke::new(3.0, Color32::from_rgba_unmultiplied(180, 255, 210, 85)),
    );
    painter.add(Shape::convex_polygon(
        vec![
            to,
            shaft_end + perp * head_half_width,
            shaft_end - perp * head_half_width,
        ],
        color,
        Stroke::NONE,
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_is_pawn_promotion() {
        let pawn_on_e7 = "8/4P3/8/8/8/8/8/4K2k w - - 0 1";
        assert!(is_pawn_promotion(pawn_on_e7, "e7e8q"));
        assert!(!is_pawn_promotion(pawn_on_e7, "e7e8"));

        let rook_on_e7 = "8/4R3/8/8/8/8/8/4K2k w - - 0 1";
        assert!(!is_pawn_promotion(rook_on_e7, "e7e8q"));

        let pawn_on_e2 = "4k3/8/8/8/8/8/4P3/4K3 w - - 0 1";
        assert!(!is_pawn_promotion(pawn_on_e2, "e2e4q"));
    }
}
