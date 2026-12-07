use crate::analyzer::{
    MoveRating, RatedMoveJob, RatingSummary, infer_uci_move, parse_board, rate_played_move,
    win_percent,
};
use crate::engine::{self, EvalScore, MIN_ELO, MIN_USER_ELO, StockfishEngine};
use crate::explain::{self, MoveExplanation};
use crate::human::{self, HumanPlayConfig, TempoPreset};
use crate::license::{self, LicenseError, LicenseSession, SavedSession};
use crate::openings::{
    self, OpeningPrefs, OpeningSide, RuntimeOpening, engine_best_opening,
};
use crate::themes::{AppPreferences, ArrowShape, HighlightStyle, ThemePalette, ThemePreset};
use crate::ui_widgets::{self, IconKind, UiPalette};
use crate::vision::{
    BoardRegion, BoardTracker, DEFAULT_CONFIG_PATH, DEFAULT_TEMPLATES_DIR, GameState, PlayerColor,
    TemplateSet, VisionConfig, auto_detect_board, calibrate_starting_position, is_valid_fen,
    resolve_asset_path, resolve_writable_path,
};
use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, Shape, Stroke, TextureHandle,
    TextureOptions, Vec2, ViewportBuilder, ViewportId,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowW, GetCursorPos, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
};
use windows::core::w;
use xcap::Monitor;
use zeroize::Zeroize;

const MOVE_RATING_DISPLAY_DURATION: Duration = Duration::from_millis(3500);
const MIN_MOVETIME_MS: u16 = 15;
const LICENSE_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(180);

fn effective_prefs_for_tier(prefs: &AppPreferences, is_paid: bool) -> AppPreferences {
    if is_paid {
        return prefs.clone();
    }
    let mut out = prefs.clone();
    out.human_play = false;
    out.smart_timing = false;
    out.blunder_protection = false;
    out.explain_mode = false;
    out.move_ratings_enabled = false;
    out.show_eval_bar = false;
    out.show_multi_arrows = false;
    out.theme_preset = ThemePreset::Nord;
    out.arrow_shape = ArrowShape::Classic;
    out.highlight_style = HighlightStyle::FillAndBorder;
    out.effect_glow = false;
    out.effect_pulse = false;
    out.effect_shadow = true;
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MainTab {
    Play,
    Openings,
    Themes,
    Account,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuickTempo {
    Bullet,
    Blitz,
    Rapid,
}

struct LicenseCheckResult {
    generation: u64,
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
    alt_moves: Vec<(String, Option<EvalScore>)>,
    current_fen: Option<String>,
    evaluation: Option<EvalScore>,
    explanation: Option<MoveExplanation>,
    last_rating: Option<(MoveRating, String, i32, Instant)>,
    rating_summary: RatingSummary,
    rating_pending: usize,
    retry_needed: bool,
    status: String,
    thinking_until: Option<Instant>,
}

const MAX_RATING_BACKLOG: usize = 16;

type RatingQueue = Arc<(Mutex<VecDeque<RatedMoveJob>>, Condvar)>;

struct SnipBackdrop {
    texture: TextureHandle,
    mon_x: i32,
    mon_y: i32,
    mon_w: u32,
    mon_h: u32,
}

impl OverlayState {
    fn hint_pending(&self, ctx: &egui::Context) -> bool {
        let Some(wait) = self.thinking_until.and_then(|t| t.checked_duration_since(Instant::now())) else {
            return false;
        };
        ctx.request_repaint_after(wait);
        true
    }
}

pub struct ChessCoachApp {
    elo: u16,
    elo_shared: Arc<AtomicU16>,
    movetime_ms: u16,
    movetime_shared: Arc<AtomicU16>,
    prefs: AppPreferences,
    pending_prefs: Option<(Instant, AppPreferences)>,
    prefs_shared: Arc<Mutex<AppPreferences>>,
    active_tab: MainTab,
    opening_prefs: OpeningPrefs,
    opening_shared: Arc<Mutex<OpeningRuntimeConfig>>,
    paid_openings: Vec<RuntimeOpening>,
    opening_search_query: String,
    opening_side_filter: Option<PlayerColor>,
    openings_cache_query: String,
    openings_cache_side: Option<PlayerColor>,
    openings_cache_len: usize,
    openings_cache: Vec<RuntimeOpening>,
    config: VisionConfig,
    watching: bool,
    show_overlay: bool,
    overlay_excluded_from_capture: bool,
    calibrating: bool,
    snip_backdrop: Option<SnipBackdrop>,
    snip_start: Option<Pos2>,
    snip_current: Option<Pos2>,
    stop_flag: Option<Arc<AtomicBool>>,
    retry_flag: Option<Arc<AtomicBool>>,
    rating_queue: Option<RatingQueue>,
    worker_handles: Vec<thread::JoinHandle<()>>,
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
    auth_generation: u64,
    license_rx: Option<mpsc::Receiver<LicenseCheckResult>>,
    stockfish_downloading: bool,
    stockfish_rx: Option<mpsc::Receiver<Result<(), String>>>,
    next_heartbeat_at: Option<Instant>,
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

        let prefs = AppPreferences::load();
        let initial_elo = prefs.elo.clamp(MIN_USER_ELO, engine::MAX_ELO);
        let initial_movetime = prefs.movetime_ms.clamp(MIN_MOVETIME_MS, 3000);
        let prefs_shared = Arc::new(Mutex::new(prefs.clone()));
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
                        generation: 0,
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
            prefs,
            pending_prefs: None,
            prefs_shared,
            active_tab: MainTab::Play,
            opening_prefs,
            opening_shared,
            paid_openings,
            opening_search_query: String::new(),
            opening_side_filter: None,
            openings_cache_query: String::new(),
            openings_cache_side: None,
            openings_cache_len: 0,
            openings_cache: Vec::new(),
            config,
            watching: false,
            show_overlay: false,
            overlay_excluded_from_capture: false,
            calibrating: false,
            snip_backdrop: None,
            snip_start: None,
            snip_current: None,
            stop_flag: None,
            retry_flag: None,
            rating_queue: None,
            worker_handles: Vec::new(),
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
            auth_generation: 0,
            license_rx,
            stockfish_downloading: false,
            stockfish_rx: None,
            next_heartbeat_at: None,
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
        self.auth_generation = self.auth_generation.wrapping_add(1);
        let auth_gen = self.auth_generation;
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
                generation: auth_gen,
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
        let auth_gen = self.auth_generation;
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
                generation: auth_gen,
                saved_session: Some(saved),
                is_heartbeat: true,
                result,
                paid_openings,
            });
            ctx_clone.request_repaint();
        });
    }

    fn ensure_stockfish_async(&mut self, ctx: &egui::Context) {
        if self.stockfish_downloading {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let ctx_clone = ctx.clone();
        self.stockfish_downloading = true;
        self.stockfish_rx = Some(rx);
        if let Ok(mut st) = self.overlay_state.lock() {
            st.status = "Preparing Stockfish...".to_string();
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
        self.sync_prefs(false);
    }

    fn sync_prefs(&mut self, persist: bool) {
        self.prefs.elo = self.elo;
        self.prefs.movetime_ms = self.movetime_ms;
        if let Ok(mut guard) = self.prefs_shared.lock() {
            *guard = self.prefs.clone();
        }
        if persist {
            self.pending_prefs = Some((Instant::now() + Duration::from_millis(300), self.prefs.clone()));
        }
    }

    fn save_pending_prefs(&mut self) {
        if let Some((_, prefs)) = self.pending_prefs.take()
            && let Err(err) = prefs.save()
            && let Ok(mut st) = self.overlay_state.lock() {
            st.status = format!("Could not save preferences: {err}");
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

    fn filtered_openings(&mut self) -> &[RuntimeOpening] {
        let dirty = self.openings_cache_len != self.paid_openings.len()
            || self.openings_cache_side != self.opening_side_filter
            || self.openings_cache_query != self.opening_search_query;
        if dirty {
            self.openings_cache = openings::search_openings(
                &self.paid_openings,
                &self.opening_search_query,
                self.opening_side_filter,
            )
            .into_iter()
            .cloned()
            .collect();
            self.openings_cache_query = self.opening_search_query.clone();
            self.openings_cache_side = self.opening_side_filter;
            self.openings_cache_len = self.paid_openings.len();
        }
        &self.openings_cache
    }

    fn lock_session(&mut self, reason: String, clear_saved: bool) {
        self.auth_generation = self.auth_generation.wrapping_add(1);
        self.license_rx = None;
        self.license_checking = false;
        self.stop_watching();
        self.calibrating = false;
        self.active_tab = MainTab::Play;
        self.paid_openings = vec![engine_best_opening()];
        self.openings_cache.clear();
        self.openings_cache_len = 0;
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
        self.next_heartbeat_at = None;
        self.heartbeat_failures = 0;
        self.license_status = reason;
        if clear_saved {
            license::clear_saved_session();
        }
    }

    fn report_config_save(&self, applied_label: &str, save_res: Result<(), Box<dyn std::error::Error>>) {
        if let Ok(mut st) = self.overlay_state.lock() {
            st.status = match save_res {
                Ok(()) => applied_label.to_string(),
                Err(err) => format!("{applied_label} (applied for this session; save failed: {err})"),
            };
        }
    }

    fn calibrate_templates(&mut self, ctx: &egui::Context) {
        if self.watching {
            self.stop_watching();
        }
        let dir = resolve_writable_path(DEFAULT_TEMPLATES_DIR);
        let side_name = match self.config.player_color {
            PlayerColor::White => "White",
            PlayerColor::Black => "Black",
        };
        let res = calibrate_starting_position(&self.config, &dir);
        if let Ok(mut st) = self.overlay_state.lock() {
            st.status = match res {
                Ok(()) => format!(
                    "Calibrated 14 piece templates ({} starting position). Ready to Start!",
                    side_name
                ),
                Err(err) => format!(
                    "Template calibration failed: {} — open the starting position as {} and retry.",
                    err, side_name
                ),
            };
        }
        ctx.request_repaint();
    }

    fn start_watching(&mut self, ctx: &egui::Context) {
        if self.watching {
            return;
        }
        if !self.worker_handles.is_empty() {
            self.stop_watching();
        }
        let Some(ref session) = self.license_session else {
            return;
        };
        if let Err(err) = session.verify_live_lease() {
            let clear = !err.contains("Reconnecting");
            self.lock_session(err, clear);
            return;
        }
        if self.stockfish_downloading {
            return;
        }
        if !engine::stockfish_exists() {
            self.ensure_stockfish_async(ctx);
            return;
        }

        let config = self.config;
        let config_save_err = config
            .save(resolve_writable_path(DEFAULT_CONFIG_PATH))
            .err()
            .map(|e| e.to_string());

        let templates = match TemplateSet::load_preferred(resolve_asset_path(DEFAULT_TEMPLATES_DIR)) {
            Ok(t) => t,
            Err(err) => {
                if let Ok(mut st) = self.overlay_state.lock() {
                    st.status = format!(
                        "Failed to load piece templates ({}) — show the starting position as the selected side and click Calibrate.",
                        err
                    );
                }
                return;
            }
        };

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let retry_flag = Arc::new(AtomicBool::new(false));
        let retry_clone = Arc::clone(&retry_flag);
        let elo_shared = Arc::clone(&self.elo_shared);
        let movetime_shared = Arc::clone(&self.movetime_shared);
        let max_elo_shared = Arc::clone(&self.max_elo_shared);
        let max_movetime_shared = Arc::clone(&self.max_movetime_shared);
        let prefs_shared = Arc::clone(&self.prefs_shared);
        let opening_shared = Arc::clone(&self.opening_shared);
        let license_shared = Arc::clone(&self.license_shared);
        self.overlay_state = Arc::new(Mutex::new(OverlayState::default()));
        let overlay_state = Arc::clone(&self.overlay_state);
        let ctx_clone = ctx.clone();

        self.stop_flag = Some(stop_flag);
        self.retry_flag = Some(retry_flag);
        self.watching = true;
        self.show_overlay = true;

        if let Ok(mut st) = self.overlay_state.lock() {
            st.rating_summary = RatingSummary::default();
            st.last_rating = None;
            st.status = match config_save_err {
                Some(err) => format!("Watching board (applied for session; config save failed: {err})"),
                None => "Watching board...".to_string(),
            };
        }

        // Bounded queue of already-inferred player moves so opponent moves never clog rating evaluation
        let rating_queue: RatingQueue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        self.rating_queue = Some(Arc::clone(&rating_queue));
        let rating_queue_worker = Arc::clone(&rating_queue);
        let rating_stop = Arc::clone(&stop_clone);
        let rating_prefs = Arc::clone(&prefs_shared);
        let rating_license = Arc::clone(&license_shared);
        let rating_overlay = Arc::clone(&overlay_state);
        let rating_ctx = ctx_clone.clone();
        let player_color = config.player_color;

        let rating_handle = thread::spawn(move || {
            let mut bg_stockfish: Option<StockfishEngine> = None;

            loop {
                let job = {
                    let (lock, cvar) = &*rating_queue_worker;
                    let Ok(mut guard) = lock.lock() else {
                        break;
                    };
                    loop {
                        if rating_stop.load(Ordering::Relaxed) {
                            guard.clear();
                            if let Ok(mut st) = rating_overlay.lock() {
                                st.rating_pending = 0;
                            }
                            return;
                        }
                        if let Some(job) = guard.pop_front() {
                            if let Ok(mut st) = rating_overlay.lock() {
                                st.rating_pending = guard.len() + 1;
                            }
                            break job;
                        }
                        if let Ok(mut st) = rating_overlay.lock() {
                            st.rating_pending = 0;
                        }
                        guard = match cvar.wait(guard) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                };

                let is_paid = rating_license
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|s| s.tier != "lite_1d"))
                    .unwrap_or(false);
                let ratings_on = rating_prefs
                    .lock()
                    .ok()
                    .map(|p| p.move_ratings_enabled)
                    .unwrap_or(false);

                if !is_paid || !ratings_on {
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
                    match rate_played_move(&job, player_color, sf, Some(rating_stop.as_ref())) {
                        Ok(analysis) => {
                            let dest = analysis
                                .played_move
                                .as_deref()
                                .and_then(|m| m.get(2..4))
                                .unwrap_or("")
                                .to_string();
                            if let Ok(mut st) = rating_overlay.lock() {
                                if rating_stop.load(Ordering::Relaxed) {
                                    st.rating_pending = 0;
                                    break;
                                }
                                st.rating_summary.record(analysis.rating, analysis.accuracy);
                                st.last_rating = Some((
                                    analysis.rating,
                                    dest,
                                    analysis.cp_loss,
                                    Instant::now() + MOVE_RATING_DISPLAY_DURATION,
                                ));
                                let rem = rating_queue_worker
                                    .0
                                    .lock()
                                    .map(|q| q.len())
                                    .unwrap_or(0);
                                st.rating_pending = rem;
                            }
                            rating_ctx.request_repaint();
                            rating_ctx.request_repaint_of(ViewportId::from_hash_of(
                                "chess_board_overlay",
                            ));
                        }
                        Err(_) => {
                            bg_stockfish = None;
                        }
                    }
                }
            }
        });
        self.worker_handles.push(rating_handle);

        let watch_handle = thread::spawn(move || {
            let mut stockfish = match StockfishEngine::spawn() {
                Ok(sf) => sf,
                Err(err) => {
                    if let Ok(mut st) = overlay_state.lock() {
                        st.status = format!(
                            "Could not start Stockfish ({})",
                            err
                        );
                    }
                    stop_clone.store(true, Ordering::Relaxed);
                    ctx_clone.request_repaint();
                    return;
                }
            };

            if let Err(err) = stockfish.init_uci() {
                if let Ok(mut st) = overlay_state.lock() {
                    st.status = format!("UCI init error: {}", err);
                }
                stop_clone.store(true, Ordering::Relaxed);
                ctx_clone.request_repaint();
                return;
            }

            let _ = stockfish.configure_for_bullet();
            let mut applied_elo = elo_shared
                .load(Ordering::Relaxed)
                .min(max_elo_shared.load(Ordering::Relaxed));
            let _ = stockfish.set_elo(applied_elo.max(MIN_ELO));

            let mut tracker = BoardTracker::new(config, templates);
            let mut game_state = GameState::new();
            let mut last_valid_fen: Option<String> = None;
            let mut last_full_fen: Option<String> = None;
            let mut pending_fen: Option<String> = None;
            let mut invalid_streak: u8 = 0;

            while !stop_clone.load(Ordering::Relaxed) {
                if retry_clone.swap(false, Ordering::Relaxed) {
                    last_valid_fen = None;
                    last_full_fen = None;
                    pending_fen = None;
                    tracker.reset_cache();
                }

                let desired_elo = elo_shared
                    .load(Ordering::Relaxed)
                    .min(max_elo_shared.load(Ordering::Relaxed));
                if desired_elo != applied_elo {
                    if let Ok(clamped) = stockfish.set_elo(desired_elo.max(MIN_ELO)) {
                        applied_elo = desired_elo;
                        let _ = clamped;
                    }
                }

                match tracker.capture_fen_fast(config.player_color) {
                    Ok(None) => {
                        if let Some(pending) = pending_fen.take() {
                            if last_valid_fen.as_deref() != Some(pending.as_str()) {
                                handle_settled_fen(
                                    pending,
                                    config.player_color,
                                    &mut game_state,
                                    &mut last_valid_fen,
                                    &mut last_full_fen,
                                    &rating_queue,
                                    &mut stockfish,
                                    applied_elo,
                                    &movetime_shared,
                                    &max_movetime_shared,
                                    &prefs_shared,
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
                            &mut last_full_fen,
                            &rating_queue,
                            &mut stockfish,
                            applied_elo,
                            &movetime_shared,
                            &max_movetime_shared,
                            &prefs_shared,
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
        self.worker_handles.push(watch_handle);
    }

    fn stop_watching(&mut self) {
        if let Some(flag) = self.stop_flag.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.retry_flag = None;
        if let Some(q) = self.rating_queue.take() {
            if let Ok(mut guard) = q.0.lock() {
                guard.clear();
            }
            q.1.notify_all();
        }
        for handle in self.worker_handles.drain(..) {
            let _ = handle.join();
        }
        self.watching = false;
        self.show_overlay = false;
        self.overlay_excluded_from_capture = false;
        if let Ok(mut st) = self.overlay_state.lock() {
            st.best_move = None;
            st.evaluation = None;
            st.rating_pending = 0;
            st.retry_needed = false;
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
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);

                    let painter = ui.painter();
                    let full_uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
                    // Draw frozen screenshot of the desktop
                    painter.image(tex_id, screen_rect, full_uv, Color32::WHITE);
                    // Dim the entire screenshot like Windows Snipping Tool
                    painter.rect_filled(
                        screen_rect,
                        CornerRadius::ZERO,
                        Color32::from_rgba_unmultiplied(8, 10, 14, 145),
                    );

                    let accent = Color32::from_rgb(20, 184, 166);
                    let accent_hi = Color32::from_rgb(94, 234, 212);

                    // Top instruction pill
                    let banner_rect = Rect::from_center_size(
                        Pos2::new(screen_rect.center().x, screen_rect.top() + 34.0),
                        Vec2::new(500.0, 34.0),
                    );
                    painter.rect_filled(
                        banner_rect,
                        CornerRadius::same(10),
                        Color32::from_rgba_unmultiplied(15, 18, 25, 232),
                    );
                    painter.rect_stroke(
                        banner_rect,
                        CornerRadius::same(10),
                        Stroke::new(1.0, Color32::from_rgba_unmultiplied(94, 234, 212, 95)),
                        egui::StrokeKind::Inside,
                    );
                    painter.text(
                        banner_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Drag across the 8x8 chessboard  ·  Hold Shift for square  ·  Esc to cancel",
                        FontId::proportional(13.5),
                        Color32::from_rgb(226, 232, 240),
                    );

                    if response.drag_started() {
                        self.snip_start = response.interact_pointer_pos();
                        self.snip_current = self.snip_start;
                    }
                    if response.dragged() {
                        self.snip_current = response.interact_pointer_pos();
                    }

                    let shift_held = ui.input(|i| i.modifiers.shift);
                    if let (Some(start), Some(curr)) = (self.snip_start, self.snip_current) {
                        let end = if shift_held {
                            let dx = curr.x - start.x;
                            let dy = curr.y - start.y;
                            let side = dx.abs().max(dy.abs());
                            Pos2::new(
                                start.x + side * if dx >= 0.0 { 1.0 } else { -1.0 },
                                start.y + side * if dy >= 0.0 { 1.0 } else { -1.0 },
                            )
                        } else {
                            curr
                        };
                        let sel = Rect::from_two_pos(start, end).intersect(screen_rect);
                        if sel.width() > 1.0 && sel.height() > 1.0 {
                            // Draw bright untinted cutout of the screenshot inside the selection
                            let u0 = (sel.left() - screen_rect.left()) / screen_rect.width();
                            let v0 = (sel.top() - screen_rect.top()) / screen_rect.height();
                            let u1 = (sel.right() - screen_rect.left()) / screen_rect.width();
                            let v1 = (sel.bottom() - screen_rect.top()) / screen_rect.height();
                            let sel_uv = Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1));
                            painter.image(tex_id, sel, sel_uv, Color32::WHITE);

                            // Crisp teal border + 8x8 alignment grid
                            painter.rect_stroke(
                                sel,
                                CornerRadius::ZERO,
                                Stroke::new(2.0, accent),
                                egui::StrokeKind::Outside,
                            );

                            let grid_color = Color32::from_rgba_unmultiplied(94, 234, 212, 95);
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

                            // Corner L-brackets
                            let arm = 10.0_f32.min(sel.width() * 0.25).min(sel.height() * 0.25);
                            let bracket_stroke = Stroke::new(2.5, accent_hi);
                            for (cx, sx) in [(sel.left(), 1.0_f32), (sel.right(), -1.0_f32)] {
                                for (cy, sy) in [(sel.top(), 1.0_f32), (sel.bottom(), -1.0_f32)] {
                                    painter.line_segment(
                                        [Pos2::new(cx, cy), Pos2::new(cx + sx * arm, cy)],
                                        bracket_stroke,
                                    );
                                    painter.line_segment(
                                        [Pos2::new(cx, cy), Pos2::new(cx, cy + sy * arm)],
                                        bracket_stroke,
                                    );
                                }
                            }

                            let px_w = ((u1 - u0) * mon_w as f32).round() as u32;
                            let px_h = ((v1 - v0) * mon_h as f32).round() as u32;

                            // Floating pixel dimension badge anchored outside selection
                            let dim_text = format!("{} × {} px", px_w, px_h);
                            let badge_y = if sel.bottom() + 28.0 <= screen_rect.bottom() {
                                sel.bottom() + 16.0
                            } else {
                                (sel.top() - 16.0).max(screen_rect.top() + 16.0)
                            };
                            let badge_rect = Rect::from_center_size(
                                Pos2::new(
                                    sel.center().x.clamp(screen_rect.left() + 60.0, screen_rect.right() - 60.0),
                                    badge_y,
                                ),
                                Vec2::new(104.0, 22.0),
                            );
                            painter.rect_filled(
                                badge_rect,
                                CornerRadius::same(6),
                                Color32::from_rgba_unmultiplied(15, 18, 25, 232),
                            );
                            painter.rect_stroke(
                                badge_rect,
                                CornerRadius::same(6),
                                Stroke::new(1.0, Color32::from_rgba_unmultiplied(94, 234, 212, 110)),
                                egui::StrokeKind::Inside,
                            );
                            painter.text(
                                badge_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                dim_text,
                                FontId::monospace(11.5),
                                accent_hi,
                            );

                            if response.drag_stopped() {
                                let px_x = mon_x + (u0 * mon_w as f32).round() as i32;
                                let px_y = mon_y + (v0 * mon_h as f32).round() as i32;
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
                    } else if let Some(pos) = ui.input(|i| i.pointer.hover_pos()) {
                        // Subtle edge-alignment hairlines before dragging (native Crosshair cursor sits cleanly on top)
                        let guide = Color32::from_rgba_unmultiplied(94, 234, 212, 65);
                        painter.line_segment(
                            [Pos2::new(pos.x, screen_rect.top()), Pos2::new(pos.x, screen_rect.bottom())],
                            Stroke::new(1.0, guide),
                        );
                        painter.line_segment(
                            [Pos2::new(screen_rect.left(), pos.y), Pos2::new(screen_rect.right(), pos.y)],
                            Stroke::new(1.0, guide),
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
            let save_res = self
                .config
                .save(resolve_writable_path(DEFAULT_CONFIG_PATH))
                .map_err(Into::into);
            let label = format!(
                "Board area applied ({}x{} at {},{})",
                region.width, region.height, region.x, region.y
            );
            self.report_config_save(&label, save_res);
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
        let is_paid = self
            .license_session
            .as_ref()
            .is_some_and(|s| s.tier != "lite_1d");
        let prefs = effective_prefs_for_tier(&self.prefs, is_paid);
        let pal = prefs.active_palette();

        let eval_bar_log_w = if prefs.show_eval_bar {
            let has_left_room = Monitor::from_point(region.x, region.y)
                .and_then(|m| m.x())
                .map(|mon_x| region.x - mon_x >= (18.0 * ppp).ceil() as i32)
                .unwrap_or(region.x >= 20);
            if has_left_room { 18.0_f32 } else { 0.0_f32 }
        } else {
            0.0_f32
        };
        let eval_bar_outer_w = eval_bar_log_w * ppp;
        let vp_x_phys = region.x as f32 - eval_bar_outer_w;
        let vp_y_phys = region.y as f32;
        let vp_x_log = vp_x_phys / ppp;
        let vp_y_log = vp_y_phys / ppp;

        let builder = ViewportBuilder::default()
            .with_title("Chess Overlay")
            .with_decorations(false)
            .with_transparent(true)
            .with_always_on_top()
            .with_mouse_passthrough(true)
            .with_taskbar(false)
            .with_position(Pos2::new(vp_x_log, vp_y_log))
            .with_inner_size(Vec2::new(
                (region.width.max(64) as f32 + eval_bar_outer_w) / ppp,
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
                    let full_rect = ui.max_rect();
                    let bar_shift = eval_bar_outer_w / ppp;
                    let rect = Rect::from_min_max(
                        Pos2::new(full_rect.left() + bar_shift, full_rect.top()),
                        full_rect.max,
                    );
                    let painter = ui.painter();

                    let (best_move, alt_moves, current_fen, evaluation, explanation, last_rating) = {
                        let Ok(st) = self.overlay_state.lock() else {
                            return;
                        };
                        if st.hint_pending(ui.ctx()) {
                            return;
                        }
                        let rating_active = st
                            .last_rating
                            .as_ref()
                            .filter(|(_, _, _, until)| Instant::now() < *until)
                            .map(|(r, sq, cp, _)| (*r, sq.clone(), *cp));
                        (
                            st.best_move.clone(),
                            st.alt_moves.clone(),
                            st.current_fen.clone(),
                            st.evaluation,
                            st.explanation.clone(),
                            rating_active,
                        )
                    };

                    if prefs.show_eval_bar {
                        let bar_rect = if bar_shift > 0.0 {
                            Rect::from_min_max(
                                full_rect.min,
                                Pos2::new(full_rect.left() + bar_shift - 3.0, full_rect.bottom()),
                            )
                        } else {
                            Rect::from_min_max(
                                rect.min,
                                Pos2::new(rect.left() + 8.0, rect.bottom()),
                            )
                        };
                        draw_eval_bar(painter, bar_rect, evaluation, player_color);
                    }

                    // Secondary Multi-Move Arrows (Paid Only)
                    if is_paid && prefs.show_multi_arrows && !alt_moves.is_empty() {
                        for (idx, (alt_uci, alt_eval)) in alt_moves.iter().take(2).enumerate() {
                            if let Some(((fr, fc), (tr, tc))) =
                                parse_uci_move_coords(alt_uci, player_color)
                            {
                                let from = square_center(rect, fr, fc);
                                let to = square_center(rect, tr, tc);
                                let alpha = if idx == 0 { 135u8 } else { 95u8 };
                                let sec_col = Color32::from_rgba_unmultiplied(
                                    pal.secondary.r(),
                                    pal.secondary.g(),
                                    pal.secondary.b(),
                                    alpha,
                                );
                                draw_styled_arrow(
                                    painter,
                                    from,
                                    to,
                                    sec_col,
                                    pal.accent,
                                    ArrowShape::Sleek,
                                    false,
                                    false,
                                    false,
                                    1.0,
                                );
                                if let Some(ev) = alt_eval {
                                    let ev_txt = explain::format_eval_short(Some(*ev));
                                    let mid = Pos2::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5);
                                    let pill = Rect::from_center_size(mid, Vec2::new(40.0, 16.0));
                                    painter.rect_filled(
                                        pill,
                                        CornerRadius::same(4),
                                        Color32::from_rgba_unmultiplied(15, 18, 26, 210),
                                    );
                                    painter.text(
                                        pill.center(),
                                        egui::Align2::CENTER_CENTER,
                                        ev_txt,
                                        FontId::proportional(10.0),
                                        Color32::from_rgb(220, 228, 240),
                                    );
                                }
                            }
                        }
                    }

                    let mut hovered_arrow = false;
                    let mut hover_anchor = rect.center();
                    let mut cursor_over_board = false;

                    // Primary best move arrow + square highlights
                    if let Some(ref uci) = best_move {
                        if let Some(((fr, fc), (tr, tc))) = parse_uci_move_coords(uci, player_color)
                        {
                            let src_rect = square_rect(rect, fr, fc);
                            let dst_rect = square_rect(rect, tr, tc);
                            draw_square_highlight(
                                painter,
                                src_rect,
                                dst_rect,
                                prefs.highlight_style,
                                pal,
                            );

                            let from = src_rect.center();
                            let to = dst_rect.center();
                            let pulse_scale = if prefs.effect_pulse {
                                let t = ui.input(|i| i.time);
                                0.85 + 0.15 * (t * 4.2).sin() as f32
                            } else {
                                1.0
                            };

                            draw_styled_arrow(
                                painter,
                                from,
                                to,
                                pal.primary,
                                pal.accent,
                                prefs.arrow_shape,
                                prefs.effect_glow,
                                prefs.effect_shadow,
                                prefs.effect_pulse,
                                pulse_scale,
                            );

                            if prefs.explain_mode {
                                if let Some(cursor) = cursor_in_overlay(vp_x_log, vp_y_log, ppp) {
                                    cursor_over_board = rect.expand(24.0).contains(cursor);
                                    if dist_to_segment(cursor, from, to) <= 22.0
                                        || dst_rect.expand(4.0).contains(cursor)
                                    {
                                        hovered_arrow = true;
                                        hover_anchor = Pos2::new(
                                            (from.x + to.x) * 0.5,
                                            from.y.min(to.y) - 10.0,
                                        );
                                    }
                                }
                            }

                            if current_fen
                                .as_deref()
                                .is_some_and(|f| is_pawn_promotion(f, uci))
                            {
                                if let Some(promo_label) = promotion_label(uci) {
                                    let mid = Pos2::new((from.x + to.x) * 0.5, from.y.min(to.y) - 24.0);
                                    let badge_size = Vec2::new(146.0, 26.0);
                                    let clamped_x = mid.x.clamp(
                                        rect.left() + badge_size.x * 0.5 + 4.0,
                                        rect.right() - badge_size.x * 0.5 - 4.0,
                                    );
                                    let clamped_y = mid.y.clamp(
                                        rect.top() + badge_size.y * 0.5 + 4.0,
                                        rect.bottom() - badge_size.y * 0.5 - 4.0,
                                    );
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

                        if prefs.effect_pulse || (prefs.explain_mode && (hovered_arrow || cursor_over_board)) {
                            ui.ctx().request_repaint_after(Duration::from_millis(40));
                        } else if prefs.explain_mode {
                            ui.ctx().request_repaint_after(Duration::from_millis(250));
                        }
                    }

                    // Explain Mode Hover Tooltip Card
                    if hovered_arrow {
                        if let Some(ref exp) = explanation {
                            draw_explain_tooltip(painter, rect, hover_anchor, exp, pal);
                        }
                    }

                    // Paid-Only Move Rating Badge & Toast Pill (Brilliant to Blunder)
                    if is_paid {
                        if let Some((rating, sq, cp_loss)) = last_rating {
                            let (r, g, b) = rating.color_rgb();
                            let badge_col = Color32::from_rgb(r, g, b);

                            if !sq.is_empty() {
                                if let Some((row, col)) = parse_square_coords(&sq, player_color) {
                                    let sq_rect = square_rect(rect, row, col);
                                    if rating == MoveRating::Brilliant {
                                        painter.rect_stroke(
                                            sq_rect,
                                            CornerRadius::same(4),
                                            Stroke::new(2.5, badge_col),
                                            egui::StrokeKind::Inside,
                                        );
                                    }
                                    let center = Pos2::new(
                                        sq_rect.right() - 12.0,
                                        sq_rect.top() + 12.0,
                                    );
                                    painter.circle_filled(
                                        center + Vec2::new(1.0, 1.5),
                                        11.0,
                                        Color32::from_rgba_unmultiplied(0, 0, 0, 140),
                                    );
                                    painter.circle_filled(center, 11.0, badge_col);
                                    painter.circle_stroke(
                                        center,
                                        11.0,
                                        Stroke::new(1.5, Color32::WHITE),
                                    );
                                    painter.text(
                                        center,
                                        egui::Align2::CENTER_CENTER,
                                        rating.symbol(),
                                        FontId::proportional(11.0),
                                        Color32::WHITE,
                                    );
                                }
                            }

                            let toast_text = if matches!(
                                rating,
                                MoveRating::Inaccuracy | MoveRating::Mistake | MoveRating::Blunder
                            ) && cp_loss > 0
                            {
                                format!(
                                    "{} {} (-{:.1})",
                                    rating.symbol(),
                                    rating.label(),
                                    cp_loss as f64 / 100.0
                                )
                            } else {
                                format!("{} {}", rating.symbol(), rating.label())
                            };
                            let toast_size = Vec2::new(178.0, 28.0);
                            let toast_rect = Rect::from_center_size(
                                Pos2::new(rect.center().x, rect.top() + 22.0),
                                toast_size,
                            );
                            painter.rect_filled(
                                toast_rect.translate(Vec2::new(1.5, 2.0)),
                                CornerRadius::same(8),
                                Color32::from_rgba_unmultiplied(0, 0, 0, 125),
                            );
                            painter.rect_filled(
                                toast_rect,
                                CornerRadius::same(8),
                                Color32::from_rgba_unmultiplied(r, g, b, 235),
                            );
                            painter.rect_stroke(
                                toast_rect,
                                CornerRadius::same(8),
                                Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 255, 255, 210)),
                                egui::StrokeKind::Inside,
                            );
                            painter.text(
                                toast_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                toast_text,
                                FontId::proportional(14.0),
                                Color32::WHITE,
                            );

                            ui.ctx().request_repaint_after(Duration::from_millis(50));
                        }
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
        if self.watching && self.stop_flag.as_ref().is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            self.watching = false;
            self.show_overlay = false;
            self.overlay_excluded_from_capture = false;
            self.stop_flag = None;
        }

        if let Some(rx) = self.license_rx.take() {
            match rx.try_recv() {
                Ok(outcome) => {
                    self.license_checking = false;
                    if outcome.generation == self.auth_generation {
                        match outcome.result {
                            Ok(session) => {
                                let mut remember_warning: Option<String> = None;
                                if let Some(ref saved) = outcome.saved_session {
                                    match license::save_session(saved) {
                                        Ok(()) => {
                                            self.saved_session = Some(saved.clone());
                                        }
                                        Err(err) => {
                                            self.saved_session = Some(saved.clone());
                                            remember_warning = Some(format!(
                                                "Signed in for this session; could not save remembered login ({err})"
                                            ));
                                        }
                                    }
                                }
                                if let Some(book) = outcome.paid_openings {
                                    self.paid_openings = book;
                                    self.openings_cache_len = 0;
                                }
                                self.apply_license_limits(&session);
                                self.sync_opening_runtime(session.tier != "lite_1d");
                                if let Ok(mut guard) = self.license_shared.lock() {
                                    *guard = Some(session.clone());
                                }
                                self.password_input.zeroize();
                                self.license_session = Some(session);
                                self.next_heartbeat_at =
                                    Some(Instant::now() + LICENSE_HEARTBEAT_INTERVAL);
                                self.heartbeat_failures = 0;
                                if let Some(warn) = remember_warning {
                                    self.license_status = warn.clone();
                                    if let Ok(mut st) = self.overlay_state.lock() {
                                        st.status = warn;
                                    }
                                } else {
                                    self.license_status.clear();
                                }
                                if !outcome.is_heartbeat {
                                    self.ensure_stockfish_async(&ctx);
                                }
                            }
                            Err(LicenseError::Rejected(msg)) => {
                                self.lock_session(msg, true);
                            }
                            Err(LicenseError::Network(msg)) => {
                                if outcome.is_heartbeat && self.license_session.is_some() {
                                    self.heartbeat_failures =
                                        self.heartbeat_failures.saturating_add(1);
                                    if self.heartbeat_failures >= 3 {
                                        self.lock_session(
                                            "License heartbeat failed repeatedly. Reconnect and reactivate."
                                                .to_string(),
                                            false,
                                        );
                                    } else {
                                        self.next_heartbeat_at =
                                            Some(Instant::now() + Duration::from_secs(15));
                                    }
                                } else {
                                    self.license_status = msg;
                                }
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
                && let Some(deadline) = self.next_heartbeat_at
            {
                let wait = deadline.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    let need_book = session.tier != "lite_1d" && self.paid_openings.len() <= 1;
                    self.begin_session_refresh(&ctx, need_book);
                } else {
                    ctx.request_repaint_after(wait);
                }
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

        let is_paid_for_ui = self
            .license_session
            .as_ref()
            .is_some_and(|s| s.tier != "lite_1d");
        let ui_pal = UiPalette::from_theme(
            effective_prefs_for_tier(&self.prefs, is_paid_for_ui).active_palette(),
        );
        let panel_frame = egui::Frame::NONE
            .fill(ui_pal.bg_base)
            .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 32)))
            .corner_radius(CornerRadius::same(14))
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
                ui.painter().image(tex.id(), full_rect, uv, Color32::WHITE);
                ui.painter().rect_filled(
                    full_rect,
                    CornerRadius::same(14),
                    Color32::from_rgba_unmultiplied(
                        ui_pal.bg_base.r(),
                        ui_pal.bg_base.g(),
                        ui_pal.bg_base.b(),
                        86,
                    ),
                );
            }
            ui.painter().circle_filled(
                Pos2::new(full_rect.left() + 45.0, full_rect.top() + 30.0),
                170.0,
                Color32::from_rgba_unmultiplied(
                    ui_pal.accent.r(),
                    ui_pal.accent.g(),
                    ui_pal.accent.b(),
                    20,
                ),
            );

            // Original Draggable Command Titlebar
            let (title_rect, title_resp) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 36.0),
                egui::Sense::click_and_drag(),
            );
            let min_btn_rect = Rect::from_center_size(
                Pos2::new(title_rect.right() - 48.0, title_rect.center().y),
                Vec2::new(28.0, 28.0),
            );
            let close_btn_rect = Rect::from_center_size(
                Pos2::new(title_rect.right() - 16.0, title_rect.center().y),
                Vec2::new(28.0, 28.0),
            );
            let min_resp = ui.interact(min_btn_rect, ui.scope_id().with("tb_min"), egui::Sense::click());
            let close_resp =
                ui.interact(close_btn_rect, ui.scope_id().with("tb_close"), egui::Sense::click());

            if title_resp.drag_started() && !min_resp.hovered() && !close_resp.hovered() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }

            // Geometric Knight Crest badge + GLOCKYTON wordmark
            let logo_rect = Rect::from_center_size(
                Pos2::new(title_rect.left() + 14.0, title_rect.center().y),
                Vec2::new(28.0, 28.0),
            );
            ui.painter()
                .rect_filled(logo_rect, CornerRadius::same(8), ui_pal.accent);
            ui.painter().rect_stroke(
                logo_rect,
                CornerRadius::same(8),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 85)),
                egui::StrokeKind::Inside,
            );
            ui_widgets::draw_icon(
                ui.painter(),
                logo_rect.center(),
                17.0,
                IconKind::AppLogo,
                ui_pal.bg_base,
            );

            ui.painter().text(
                Pos2::new(title_rect.left() + 36.0, title_rect.center().y),
                egui::Align2::LEFT_CENTER,
                "GLOCKYTON",
                FontId::proportional(14.5),
                Color32::WHITE,
            );

            if self.license_session.is_some() {
                let (dot_col, dot_txt) = if self.watching {
                    (Color32::from_rgb(163, 190, 140), "ACTIVE")
                } else {
                    (ui_pal.muted, "STANDBY")
                };
                let pill_rect = Rect::from_center_size(
                    Pos2::new(title_rect.left() + 162.0, title_rect.center().y),
                    Vec2::new(66.0, 18.0),
                );
                ui.painter().rect_filled(
                    pill_rect,
                    CornerRadius::same(9),
                    ui_pal.pill_bg,
                );
                ui.painter().circle_filled(
                    Pos2::new(pill_rect.left() + 10.0, pill_rect.center().y),
                    3.0,
                    dot_col,
                );
                ui.painter().text(
                    Pos2::new(pill_rect.left() + 17.0, pill_rect.center().y),
                    egui::Align2::LEFT_CENTER,
                    dot_txt,
                    FontId::proportional(9.2),
                    dot_col,
                );
            }

            for (btn_rect, resp, icon) in [
                (min_btn_rect, &min_resp, IconKind::Minimize),
                (close_btn_rect, &close_resp, IconKind::Close),
            ] {
                let bg = if resp.hovered() {
                    Color32::from_rgba_unmultiplied(255, 255, 255, 24)
                } else {
                    Color32::from_rgba_unmultiplied(14, 12, 18, 175)
                };
                ui.painter().rect_filled(btn_rect, CornerRadius::same(8), bg);
                ui.painter().rect_stroke(
                    btn_rect,
                    CornerRadius::same(8),
                    Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
                    egui::StrokeKind::Inside,
                );
                ui_widgets::draw_icon(
                    ui.painter(),
                    btn_rect.center(),
                    11.0,
                    icon,
                    Color32::from_rgb(225, 228, 236),
                );
            }
            if min_resp.clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }
            if close_resp.clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }

            ui.add_space(6.0);

            let Some(session) = self.license_session.clone() else {
                // Leave upper ~45% open so background art shines through
                let spacer = (ui.available_height() - 236.0).max(16.0);
                ui.add_space(spacer);

                ui_widgets::glass_card(ui, &ui_pal, 14, egui::Margin::same(14), |ui| {
                    ui.label(
                        egui::RichText::new("Sign In")
                            .size(16.0)
                            .strong()
                            .color(ui_pal.text),
                    );
                    ui.label(
                        egui::RichText::new("Register & activate your key at glockyton.cc")
                            .size(11.5)
                            .color(ui_pal.muted),
                    );
                    ui.add_space(10.0);
                    ui_widgets::styled_text_input(
                        ui,
                        &mut self.username_input,
                        "Username",
                        false,
                        !self.license_checking,
                        f32::INFINITY,
                    );
                    ui.add_space(7.0);
                    let pw_resp = ui_widgets::styled_text_input(
                        ui,
                        &mut self.password_input,
                        "Password",
                        true,
                        !self.license_checking,
                        f32::INFINITY,
                    );
                    let enter_pressed =
                        pw_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));

                    ui.add_space(10.0);
                    let btn_text = if self.license_checking {
                        "Signing In..."
                    } else {
                        "Sign In"
                    };
                    if (ui_widgets::gradient_action_button(
                        ui,
                        btn_text,
                        ui_pal.accent,
                        !self.license_checking,
                    )
                    .clicked()
                        || enter_pressed)
                        && !self.license_checking
                    {
                        let u = self.username_input.trim().to_string();
                        let p = std::mem::take(&mut self.password_input);
                        self.begin_account_login(&ctx, u, p);
                    }

                    if !self.license_status.is_empty() {
                        ui.add_space(8.0);
                        ui.label(
                            egui::RichText::new(&self.license_status)
                                .size(11.5)
                                .color(Color32::from_rgb(251, 191, 36)),
                        );
                    }
                });
                return;
            };

            let is_paid_tier = session.tier != "lite_1d";
            let nav_reserve = 48.0;
            let content_h = (ui.available_height() - nav_reserve).max(200.0);

            ui.allocate_ui_with_layout(
                Vec2::new(ui.available_width(), content_h),
                egui::Layout::top_down(egui::Align::Min),
                |ui| match self.active_tab {
                    MainTab::Play => {
                        // 1. Split Command Header: Left 58% Strength + Slider | Right 42% Side/Action Cluster
                        ui_widgets::glass_card(ui, &ui_pal, 14, egui::Margin::same(11), |ui| {
                            ui.horizontal(|ui| {
                                let total_w = ui.available_width();
                                let left_w = (total_w * 0.56).round();
                                let right_w = (total_w - left_w - 8.0).max(115.0);

                                ui.allocate_ui_with_layout(
                                    Vec2::new(left_w, 94.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("STRENGTH")
                                                .size(10.0)
                                                .strong()
                                                .color(ui_pal.muted),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                egui::RichText::new(format!("{}", self.elo))
                                                    .size(32.0)
                                                    .strong()
                                                    .color(Color32::WHITE),
                                            );
                                            ui.label(
                                                egui::RichText::new("ELO")
                                                    .size(11.0)
                                                    .strong()
                                                    .color(ui_pal.accent_light),
                                            );
                                        });
                                        if ui_widgets::elo_gradient_slider(
                                            ui,
                                            &mut self.elo,
                                            MIN_USER_ELO,
                                            session.max_elo,
                                            &ui_pal,
                                        ) {
                                            self.elo_shared.store(self.elo, Ordering::Relaxed);
                                            self.sync_prefs(true);
                                        }
                                    },
                                );

                                ui.add_space(6.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(right_w, 94.0),
                                    egui::Layout::top_down(egui::Align::Min),
                                    |ui| {
                                        let mut color = self.config.player_color;
                                        if ui_widgets::segmented_pills(
                                            ui,
                                            &[
                                                (PlayerColor::White, "W"),
                                                (PlayerColor::Black, "B"),
                                            ],
                                            &mut color,
                                            &ui_pal,
                                            26.0,
                                        ) {
                                            let resume = self.watching;
                                            if resume { self.stop_watching(); }
                                            self.config.player_color = color;
                                            let side_label = match color {
                                                PlayerColor::White => "Side set to White",
                                                PlayerColor::Black => "Side set to Black",
                                            };
                                            let save_res = self
                                                .config
                                                .save(resolve_writable_path(DEFAULT_CONFIG_PATH))
                                                .map_err(Into::into);
                                            if resume { self.start_watching(&ctx); }
                                            if !resume || save_res.is_err() {
                                                self.report_config_save(side_label, save_res);
                                            }
                                        }
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            let auto_resp = ui_widgets::glass_chip_button(
                                                ui,
                                                "Auto",
                                                session.allow_auto_detect,
                                                &ui_pal,
                                            );
                                            if !session.allow_auto_detect {
                                                auto_resp
                                                    .on_disabled_hover_text("Paid tier required");
                                            } else if auto_resp.clicked() {
                                                self.stop_watching();
                                                match auto_detect_board() {
                                                    Ok(region) => {
                                                        self.config.board_region = region;
                                                        let save_res = self
                                                            .config
                                                            .save(resolve_writable_path(
                                                                DEFAULT_CONFIG_PATH,
                                                            ))
                                                            .map_err(Into::into);
                                                        let label = format!(
                                                            "Board: {}x{} at {},{}",
                                                            region.width,
                                                            region.height,
                                                            region.x,
                                                            region.y
                                                        );
                                                        self.report_config_save(&label, save_res);
                                                    }
                                                    Err(err) => {
                                                        if let Ok(mut st) =
                                                            self.overlay_state.lock()
                                                        {
                                                            st.status = format!(
                                                                "Auto detect failed: {}",
                                                                err
                                                            );
                                                        }
                                                    }
                                                }
                                            }
                                            if ui_widgets::glass_chip_button(
                                                ui, "Snip", true, &ui_pal,
                                            )
                                            .on_hover_text("Drag a box around the 8x8 chessboard")
                                            .clicked()
                                            {
                                                self.begin_snip_calibration(&ctx);
                                            }
                                            if ui_widgets::glass_chip_button(
                                                ui, "Tpl", true, &ui_pal,
                                            )
                                            .on_hover_text(
                                                "Calibrate piece templates from the starting chess position with your selected W/B orientation",
                                            )
                                            .clicked()
                                            {
                                                self.calibrate_templates(&ctx);
                                            }
                                        });
                                        ui.add_space(4.0);
                                        let (btn_text, btn_col) = if self.watching {
                                            ("Stop", Color32::from_rgb(191, 97, 106))
                                        } else {
                                            ("Start", ui_pal.accent)
                                        };
                                        if ui_widgets::gradient_action_button(
                                            ui, btn_text, btn_col, true,
                                        )
                                        .clicked()
                                        {
                                            if self.watching {
                                                self.stop_watching();
                                            } else {
                                                self.start_watching(&ctx);
                                            }
                                        }
                                    },
                                );
                            });

                            ui.add_space(6.0);
                            let mut qt = if self.movetime_ms <= 60 {
                                QuickTempo::Bullet
                            } else if self.movetime_ms <= 250 {
                                QuickTempo::Blitz
                            } else {
                                QuickTempo::Rapid
                            };
                            if ui_widgets::segmented_pills(
                                ui,
                                &[
                                    (QuickTempo::Bullet, "Bullet · 35ms"),
                                    (QuickTempo::Blitz, "Blitz · 100ms"),
                                    (QuickTempo::Rapid, "Rapid · 500ms"),
                                ],
                                &mut qt,
                                &ui_pal,
                                28.0,
                            ) {
                                let (ms, tempo) = match qt {
                                    QuickTempo::Bullet => (35u16, TempoPreset::Bullet),
                                    QuickTempo::Blitz => (100u16, TempoPreset::Blitz),
                                    QuickTempo::Rapid => (500u16, TempoPreset::Rapid),
                                };
                                self.movetime_ms = ms.min(session.max_movetime_ms);
                                self.movetime_shared
                                    .store(self.movetime_ms, Ordering::Relaxed);
                                self.prefs.tempo = tempo;
                                self.sync_prefs(true);
                            }
                        });

                        ui.add_space(8.0);

                        // 2. Original 2x2 Tactical Playstyle Matrix (Paid Only)
                        let mut changed = false;
                        let tile_w = ((ui.available_width() - 8.0) * 0.5).max(120.0);
                        let tile_sz = Vec2::new(tile_w, 60.0);
                        ui.horizontal(|ui| {
                            let h_sub = if self.prefs.human_play {
                                format!("Active · {}", self.prefs.tempo.label())
                            } else {
                                "Pure Engine".to_string()
                            };
                            changed |= ui_widgets::feature_tile(
                                ui,
                                IconKind::Human,
                                "Humanize",
                                &h_sub,
                                !is_paid_tier,
                                &mut self.prefs.human_play,
                                "Favors development and castling among close engine choices",
                                &ui_pal,
                                tile_sz,
                            );
                            ui.add_space(8.0);
                            changed |= ui_widgets::feature_tile(
                                ui,
                                IconKind::Shield,
                                "Blunder Guard",
                                if self.prefs.blunder_protection {
                                    "Errors Filtered"
                                } else {
                                    "Unfiltered"
                                },
                                !is_paid_tier,
                                &mut self.prefs.blunder_protection,
                                "Paid: prevents obvious blunders at higher ratings",
                                &ui_pal,
                                tile_sz,
                            );
                        });
                        ui.add_space(7.0);
                        ui.horizontal(|ui| {
                            changed |= ui_widgets::feature_tile(
                                ui,
                                IconKind::Clock,
                                "Smart Timing",
                                if self.prefs.smart_timing {
                                    "Tempo Matched"
                                } else {
                                    "Instant"
                                },
                                !is_paid_tier,
                                &mut self.prefs.smart_timing,
                                "Paid: varies think delay by position complexity",
                                &ui_pal,
                                tile_sz,
                            );
                            ui.add_space(8.0);
                            changed |= ui_widgets::feature_tile(
                                ui,
                                IconKind::Explain,
                                "Explain Mode",
                                if self.prefs.explain_mode {
                                    "Hover Arrow"
                                } else {
                                    "Off"
                                },
                                !is_paid_tier,
                                &mut self.prefs.explain_mode,
                                "Paid: hover any arrow on board to see why it is played",
                                &ui_pal,
                                tile_sz,
                            );
                        });

                        ui.add_space(8.0);

                        // 3. Compact Overlay & Paid HUD Switch Card
                        ui_widgets::glass_card(
                            ui,
                            &ui_pal,
                            14,
                            egui::Margin::symmetric(6, 4),
                            |ui| {
                                ui_widgets::toggle_row(
                                    ui,
                                    IconKind::Target,
                                    "Board Overlay",
                                    false,
                                    &mut self.show_overlay,
                                    "Show arrow & highlight overlay on your board",
                                    &ui_pal,
                                );
                                ui_widgets::hairline_divider(ui);
                                changed |= ui_widgets::toggle_row(
                                    ui,
                                    IconKind::EvalBar,
                                    "Live Eval Bar",
                                    !is_paid_tier,
                                    &mut self.prefs.show_eval_bar,
                                    "Paid: show vertical advantage bar alongside the board",
                                    &ui_pal,
                                );
                                ui_widgets::hairline_divider(ui);
                                changed |= ui_widgets::toggle_row(
                                    ui,
                                    IconKind::Star,
                                    "Move Ratings",
                                    !is_paid_tier,
                                    &mut self.prefs.move_ratings_enabled,
                                    "Paid: rates moves from Brilliant (!!) to Blunder (??)",
                                    &ui_pal,
                                );
                                ui_widgets::hairline_divider(ui);
                                changed |= ui_widgets::toggle_row(
                                    ui,
                                    IconKind::MultiArrows,
                                    "Multi-Move Arrows",
                                    !is_paid_tier,
                                    &mut self.prefs.show_multi_arrows,
                                    "Paid: show top 2-3 candidate lines simultaneously",
                                    &ui_pal,
                                );
                            },
                        );
                        if changed {
                            self.sync_prefs(true);
                        }

                        ui.add_space(7.0);
                        // 4. Compact Telemetry Strip
                        let mut trigger_retry = false;
                        let mut trigger_calibrate = false;
                        ui_widgets::glass_card(
                            ui,
                            &ui_pal,
                            11,
                            egui::Margin::symmetric(10, 7),
                            |ui| {
                                if let Ok(st) = self.overlay_state.lock() {
                                    ui.horizontal(|ui| {
                                        let mv_str = if st.hint_pending(ui.ctx()) { "…" } else { st.best_move.as_deref().unwrap_or("-") };
                                        ui.label(
                                            egui::RichText::new(format!("Move: {}", mv_str))
                                                .size(13.0)
                                                .strong()
                                                .color(ui_pal.accent_light),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if self.watching && st.retry_needed {
                                                    if ui_widgets::glass_chip_button(
                                                        ui, "Retry", true, &ui_pal,
                                                    )
                                                    .clicked()
                                                    {
                                                        trigger_retry = true;
                                                    }
                                                } else if st.status.contains("Calibrate") {
                                                    if ui_widgets::glass_chip_button(
                                                        ui,
                                                        "Calibrate Templates",
                                                        true,
                                                        &ui_pal,
                                                    )
                                                    .clicked()
                                                    {
                                                        trigger_calibrate = true;
                                                    }
                                                }
                                                if is_paid_tier
                                                    && (st.rating_summary.move_count > 0
                                                        || st.rating_pending > 0
                                                        || st.rating_summary.unrated > 0)
                                                {
                                                    let acc_txt = if st.rating_summary.move_count > 0 {
                                                        if st.rating_pending > 0 {
                                                            format!(
                                                                "Acc {:.1}% ({} pending)",
                                                                st.rating_summary.mean_accuracy(),
                                                                st.rating_pending
                                                            )
                                                        } else {
                                                            format!(
                                                                "Acc {:.1}%",
                                                                st.rating_summary.mean_accuracy()
                                                            )
                                                        }
                                                    } else if st.rating_pending > 0 {
                                                        format!("Rating ({} pending)", st.rating_pending)
                                                    } else {
                                                        "Unrated".to_string()
                                                    };
                                                    ui.label(
                                                        egui::RichText::new(acc_txt)
                                                            .size(11.0)
                                                            .strong()
                                                            .color(Color32::from_rgb(163, 190, 140)),
                                                    );
                                                }
                                                if !st.hint_pending(ui.ctx()) && let Some(eval) = st.evaluation {
                                                    ui.label(
                                                        egui::RichText::new(format!("{}", eval))
                                                            .size(11.5)
                                                            .color(ui_pal.text),
                                                    );
                                                }
                                            },
                                        );
                                    });
                                    ui.label(
                                        egui::RichText::new(if st.hint_pending(ui.ctx()) { "Consider your next move…" } else { &st.status })
                                            .size(10.5)
                                            .color(ui_pal.muted),
                                    );
                                }
                            },
                        );
                        if trigger_retry {
                            if let Ok(mut st) = self.overlay_state.lock() {
                                st.retry_needed = false;
                                st.status = "Retrying current position...".to_string();
                            }
                            if let Some(ref flag) = self.retry_flag {
                                flag.store(true, Ordering::Relaxed);
                            }
                        }
                        if trigger_calibrate {
                            self.calibrate_templates(&ctx);
                        }
                    }
                    MainTab::Openings => {
                        if !is_paid_tier {
                            ui_widgets::glass_card(
                                ui,
                                &ui_pal,
                                14,
                                egui::Margin::same(16),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new("Opening Book (Paid Only)")
                                            .size(15.0)
                                            .strong()
                                            .color(ui_pal.text),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "Upgrade to a Paid key (Week, Month, or Lifetime) at glockyton.cc to unlock the searchable 26-opening repertoire book.",
                                        )
                                        .size(12.0)
                                        .color(ui_pal.muted),
                                    );
                                },
                            );
                        } else {
                            ui_widgets::glass_card(
                                ui,
                                &ui_pal,
                                14,
                                egui::Margin::same(12),
                                |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            egui::RichText::new("Opening Repertoire")
                                                .size(14.0)
                                                .strong()
                                                .color(ui_pal.text),
                                        );
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                let matches = openings::search_openings(
                                                    &self.paid_openings,
                                                    &self.opening_search_query,
                                                    self.opening_side_filter,
                                                );
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} openings",
                                                        matches.len()
                                                    ))
                                                    .size(11.0)
                                                    .color(ui_pal.muted),
                                                );
                                            },
                                        );
                                    });

                                    ui.add_space(6.0);
                                    ui.horizontal(|ui| {
                                        ui_widgets::styled_text_input(
                                            ui,
                                            &mut self.opening_search_query,
                                            "Search opening, ECO (B12), or moves...",
                                            false,
                                            true,
                                            ui.available_width() - 56.0,
                                        );
                                        if ui_widgets::glass_chip_button(
                                            ui,
                                            "Clear",
                                            !self.opening_search_query.is_empty(),
                                            &ui_pal,
                                        )
                                        .clicked()
                                        {
                                            self.opening_search_query.clear();
                                        }
                                    });

                                    ui.add_space(6.0);
                                    let mut side_opt = match self.opening_side_filter {
                                        None => 0u8,
                                        Some(PlayerColor::White) => 1u8,
                                        Some(PlayerColor::Black) => 2u8,
                                    };
                                    if ui_widgets::segmented_pills(
                                        ui,
                                        &[(0u8, "All"), (1u8, "White"), (2u8, "Black")],
                                        &mut side_opt,
                                        &ui_pal,
                                        28.0,
                                    ) {
                                        self.opening_side_filter = match side_opt {
                                            1 => Some(PlayerColor::White),
                                            2 => Some(PlayerColor::Black),
                                            _ => None,
                                        };
                                    }

                                    ui.add_space(8.0);
                                    let target_color_for_both = self.config.player_color;
                                    let active_white_id = self.opening_prefs.white_opening_id.clone();
                                    let active_black_id = self.opening_prefs.black_opening_id.clone();
                                    let active_curr_id = self
                                        .opening_prefs
                                        .id_for(target_color_for_both)
                                        .to_string();
                                    let mut clicked_opening: Option<RuntimeOpening> = None;

                                    let matches_empty = self.filtered_openings().is_empty();
                                    let scroll_h = (ui.available_height() - 10.0).max(180.0);
                                    egui::ScrollArea::vertical()
                                        .max_height(scroll_h)
                                        .auto_shrink([false, false])
                                        .show(ui, |ui| {
                                            if matches_empty {
                                                ui.label(
                                                    egui::RichText::new(
                                                        "No matching openings found.",
                                                    )
                                                    .size(12.0)
                                                    .color(ui_pal.muted),
                                                );
                                            }
                                            for spec in self.filtered_openings() {
                                                let is_selected = match spec.side {
                                                    OpeningSide::White => active_white_id == spec.id,
                                                    OpeningSide::Black => active_black_id == spec.id,
                                                    OpeningSide::Both => active_curr_id == spec.id,
                                                };
                                                let stroke_color = if is_selected {
                                                    ui_pal.accent
                                                } else {
                                                    Color32::from_rgba_unmultiplied(
                                                        255, 255, 255, 22,
                                                    )
                                                };
                                                let fill_color = if is_selected {
                                                    Color32::from_rgba_unmultiplied(
                                                        ui_pal.accent.r(),
                                                        ui_pal.accent.g(),
                                                        ui_pal.accent.b(),
                                                        38,
                                                    )
                                                } else {
                                                    ui_pal.pill_bg
                                                };

                                                let resp = egui::Frame::NONE
                                                    .fill(fill_color)
                                                    .stroke(Stroke::new(1.0, stroke_color))
                                                    .corner_radius(CornerRadius::same(8))
                                                    .inner_margin(egui::Margin::symmetric(10, 7))
                                                    .show(ui, |ui| {
                                                        ui.set_min_width(ui.available_width());
                                                        ui.horizontal(|ui| {
                                                            let (side_txt, side_col) =
                                                                match spec.side {
                                                                    OpeningSide::White => {
                                                                        ("W", Color32::WHITE)
                                                                    }
                                                                    OpeningSide::Black => (
                                                                        "B",
                                                                        ui_pal.muted,
                                                                    ),
                                                                    OpeningSide::Both => (
                                                                        "ANY",
                                                                        ui_pal.accent_light,
                                                                    ),
                                                                };
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "[{}]",
                                                                    side_txt
                                                                ))
                                                                .size(10.5)
                                                                .strong()
                                                                .color(side_col),
                                                            );
                                                            ui.label(
                                                                egui::RichText::new(&spec.name)
                                                                    .size(12.5)
                                                                    .strong()
                                                                    .color(ui_pal.text),
                                                            );
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    if is_selected {
                                                                        ui.label(
                                                                            egui::RichText::new(
                                                                                "ACTIVE",
                                                                            )
                                                                            .size(10.0)
                                                                            .strong()
                                                                            .color(
                                                                                ui_pal.accent_light,
                                                                            ),
                                                                        );
                                                                    }
                                                                    ui.label(
                                                                        egui::RichText::new(
                                                                            &spec.eco,
                                                                        )
                                                                        .size(10.5)
                                                                        .color(ui_pal.muted),
                                                                    );
                                                                },
                                                            );
                                                        });
                                                        ui.label(
                                                            egui::RichText::new(&spec.line)
                                                                .size(10.5)
                                                                .color(ui_pal.muted),
                                                        );
                                                    })
                                                    .response
                                                    .interact(egui::Sense::click());

                                                if resp.clicked() {
                                                    clicked_opening = Some(spec.clone());
                                                }
                                                ui.add_space(5.0);
                                            }
                                        });

                                    if let Some(spec) = clicked_opening {
                                        let target_color = match spec.side {
                                            OpeningSide::White => PlayerColor::White,
                                            OpeningSide::Black => PlayerColor::Black,
                                            OpeningSide::Both => self.config.player_color,
                                        };
                                        self.opening_prefs.set_for(target_color, &spec.id);
                                        let saved = self.opening_prefs.save();
                                        self.sync_opening_runtime(true);
                                        if let Ok(mut st) = self.overlay_state.lock() {
                                            let side_name = match target_color {
                                                PlayerColor::White => "White",
                                                PlayerColor::Black => "Black",
                                            };
                                            st.status = match saved {
                                                Ok(()) => format!("{} opening: {}", side_name, spec.name),
                                                Err(err) => format!("Opening selected for this session. Save failed: {err}"),
                                            };
                                        }
                                    }
                                },
                            );
                        }
                    }
                    MainTab::Themes => {
                        if !is_paid_tier {
                            ui_widgets::glass_card(
                                ui,
                                &ui_pal,
                                14,
                                egui::Margin::same(16),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new("Overlay Themes (Paid Only)")
                                            .size(15.0)
                                            .strong()
                                            .color(ui_pal.text),
                                    );
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new(
                                            "Lite uses the default Nord Classic overlay. Upgrade to a Paid key at glockyton.cc to unlock Dracula, Catppuccin, Tokyo Night, Gruvbox, Custom colors, Arrow Shapes, Square Highlights, and Glow/Pulse effects.",
                                        )
                                        .size(12.0)
                                        .color(ui_pal.muted),
                                    );
                                },
                            );
                        } else {
                            egui::ScrollArea::vertical()
                            .max_height(content_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let mut changed = false;
                                ui_widgets::glass_card(
                                    ui,
                                    &ui_pal,
                                    14,
                                    egui::Margin::same(12),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("PALETTES")
                                                .size(11.0)
                                                .strong()
                                                .color(ui_pal.muted),
                                        );
                                        ui.add_space(8.0);
                                        let cell_w = ((ui.available_width() - 8.0) * 0.5).max(120.0);
                                        egui::Grid::new("theme_grid")
                                            .num_columns(2)
                                            .spacing(Vec2::new(8.0, 7.0))
                                            .show(ui, |ui| {
                                                for (idx, preset) in
                                                    ThemePreset::ALL.iter().enumerate()
                                                {
                                                    let is_sel =
                                                        self.prefs.theme_preset == *preset;
                                                    let mut tmp = self.prefs.clone();
                                                    tmp.theme_preset = *preset;
                                                    let preview = tmp.active_palette();
                                                    let c_pri = Color32::from_rgb(
                                                        preview.primary.r(),
                                                        preview.primary.g(),
                                                        preview.primary.b(),
                                                    );
                                                    let c_sec = Color32::from_rgb(
                                                        preview.secondary.r(),
                                                        preview.secondary.g(),
                                                        preview.secondary.b(),
                                                    );
                                                    let c_bg = preview.bg_base;

                                                    let (rect, resp) = ui.allocate_exact_size(
                                                        Vec2::new(cell_w, 36.0),
                                                        egui::Sense::click(),
                                                    );
                                                    if resp.clicked() {
                                                        self.prefs.theme_preset = *preset;
                                                        changed = true;
                                                    }
                                                    let fill = if is_sel {
                                                        Color32::from_rgba_unmultiplied(
                                                            c_pri.r(),
                                                            c_pri.g(),
                                                            c_pri.b(),
                                                            42,
                                                        )
                                                    } else {
                                                        ui_pal.pill_bg
                                                    };
                                                    let stroke = if is_sel {
                                                        Stroke::new(1.3, c_pri)
                                                    } else {
                                                        Stroke::new(
                                                            1.0,
                                                            Color32::from_rgba_unmultiplied(
                                                                255, 255, 255, 22,
                                                            ),
                                                        )
                                                    };
                                                    ui.painter().rect_filled(
                                                        rect,
                                                        CornerRadius::same(9),
                                                        fill,
                                                    );
                                                    ui.painter().rect_stroke(
                                                        rect,
                                                        CornerRadius::same(9),
                                                        stroke,
                                                        egui::StrokeKind::Inside,
                                                    );

                                                    // 3 signature swatch dots
                                                    for (d_idx, dc) in
                                                        [c_pri, c_sec, c_bg].iter().enumerate()
                                                    {
                                                        let cx =
                                                            rect.left() + 13.0 + d_idx as f32 * 8.5;
                                                        ui.painter().circle_filled(
                                                            Pos2::new(cx, rect.center().y),
                                                            3.6,
                                                            *dc,
                                                        );
                                                    }
                                                    ui.painter().text(
                                                        Pos2::new(
                                                            rect.left() + 42.0,
                                                            rect.center().y,
                                                        ),
                                                        egui::Align2::LEFT_CENTER,
                                                        preset.label(),
                                                        FontId::proportional(12.0),
                                                        if is_sel {
                                                            Color32::WHITE
                                                        } else {
                                                            ui_pal.muted
                                                        },
                                                    );
                                                    if idx % 2 == 1 {
                                                        ui.end_row();
                                                    }
                                                }
                                            });

                                        if self.prefs.theme_preset == ThemePreset::Custom {
                                            ui.add_space(8.0);
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    egui::RichText::new("Primary")
                                                        .size(11.5)
                                                        .color(ui_pal.muted),
                                                );
                                                let mut c1 = Color32::from_rgba_unmultiplied(
                                                    self.prefs.custom_primary[0],
                                                    self.prefs.custom_primary[1],
                                                    self.prefs.custom_primary[2],
                                                    self.prefs.custom_primary[3],
                                                );
                                                if ui.color_edit_button_srgba(&mut c1).changed() {
                                                    self.prefs.custom_primary = c1.to_array();
                                                    changed = true;
                                                }
                                                ui.label(
                                                    egui::RichText::new("Alt")
                                                        .size(11.5)
                                                        .color(ui_pal.muted),
                                                );
                                                let mut c2 = Color32::from_rgba_unmultiplied(
                                                    self.prefs.custom_secondary[0],
                                                    self.prefs.custom_secondary[1],
                                                    self.prefs.custom_secondary[2],
                                                    self.prefs.custom_secondary[3],
                                                );
                                                if ui.color_edit_button_srgba(&mut c2).changed() {
                                                    self.prefs.custom_secondary = c2.to_array();
                                                    changed = true;
                                                }
                                                ui.label(
                                                    egui::RichText::new("Square")
                                                        .size(11.5)
                                                        .color(ui_pal.muted),
                                                );
                                                let mut c3 = Color32::from_rgba_unmultiplied(
                                                    self.prefs.custom_highlight[0],
                                                    self.prefs.custom_highlight[1],
                                                    self.prefs.custom_highlight[2],
                                                    self.prefs.custom_highlight[3],
                                                );
                                                if ui.color_edit_button_srgba(&mut c3).changed() {
                                                    self.prefs.custom_highlight = c3.to_array();
                                                    changed = true;
                                                }
                                            });
                                        }
                                    },
                                );

                                ui.add_space(8.0);
                                ui_widgets::glass_card(
                                    ui,
                                    &ui_pal,
                                    14,
                                    egui::Margin::same(12),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("ARROW SHAPE")
                                                .size(11.0)
                                                .strong()
                                                .color(ui_pal.muted),
                                        );
                                        ui.add_space(6.0);
                                        let mut shape = self.prefs.arrow_shape;
                                        let shape_opts = ArrowShape::ALL.map(|s| (s, s.label()));
                                        if ui_widgets::segmented_pills(
                                            ui,
                                            &shape_opts,
                                            &mut shape,
                                            &ui_pal,
                                            30.0,
                                        ) {
                                            self.prefs.arrow_shape = shape;
                                            changed = true;
                                        }

                                        ui.add_space(10.0);
                                        ui.label(
                                            egui::RichText::new("SQUARE HIGHLIGHTS")
                                                .size(11.0)
                                                .strong()
                                                .color(ui_pal.muted),
                                        );
                                        ui.add_space(6.0);
                                        let mut hl = self.prefs.highlight_style;
                                        let hl_opts = HighlightStyle::ALL.map(|s| (s, s.label()));
                                        if ui_widgets::segmented_pills(
                                            ui,
                                            &hl_opts,
                                            &mut hl,
                                            &ui_pal,
                                            30.0,
                                        ) {
                                            self.prefs.highlight_style = hl;
                                            changed = true;
                                        }
                                    },
                                );

                                ui.add_space(8.0);
                                ui_widgets::glass_card(
                                    ui,
                                    &ui_pal,
                                    14,
                                    egui::Margin::symmetric(6, 4),
                                    |ui| {
                                        changed |= ui_widgets::toggle_row(
                                            ui,
                                            IconKind::Star,
                                            "Arrow Glow Effect",
                                            false,
                                            &mut self.prefs.effect_glow,
                                            "Adds soft bloom around move arrows",
                                            &ui_pal,
                                        );
                                        ui_widgets::hairline_divider(ui);
                                        changed |= ui_widgets::toggle_row(
                                            ui,
                                            IconKind::Clock,
                                            "Pulse Animation",
                                            false,
                                            &mut self.prefs.effect_pulse,
                                            "Gentle breathing pulse on the active arrow",
                                            &ui_pal,
                                        );
                                        ui_widgets::hairline_divider(ui);
                                        changed |= ui_widgets::toggle_row(
                                            ui,
                                            IconKind::Shield,
                                            "Drop Shadow",
                                            false,
                                            &mut self.prefs.effect_shadow,
                                            "Adds depth shadow beneath overlay arrows",
                                            &ui_pal,
                                        );
                                    },
                                );

                                if changed {
                                    self.sync_prefs(true);
                                }
                            });
                        }
                    }
                    MainTab::Account => {
                        egui::ScrollArea::vertical()
                            .max_height(content_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui_widgets::glass_card(
                                    ui,
                                    &ui_pal,
                                    14,
                                    egui::Margin::same(12),
                                    |ui| {
                                        ui.horizontal(|ui| {
                                            let (av_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(38.0, 38.0),
                                                egui::Sense::hover(),
                                            );
                                            ui.painter().circle_filled(
                                                av_rect.center(),
                                                19.0,
                                                ui_pal.accent,
                                            );
                                            let initial = session
                                                .username
                                                .chars()
                                                .next()
                                                .unwrap_or('G')
                                                .to_ascii_uppercase()
                                                .to_string();
                                            ui.painter().text(
                                                av_rect.center(),
                                                egui::Align2::CENTER_CENTER,
                                                initial,
                                                FontId::proportional(17.0),
                                                ui_pal.bg_base,
                                            );
                                            ui.add_space(6.0);
                                            ui.vertical(|ui| {
                                                ui.label(
                                                    egui::RichText::new(&session.username)
                                                        .size(15.0)
                                                        .strong()
                                                        .color(ui_pal.text),
                                                );
                                                let tier_col = if is_paid_tier {
                                                    Color32::from_rgb(163, 190, 140)
                                                } else {
                                                    Color32::from_rgb(235, 203, 139)
                                                };
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} · {}",
                                                        session.tier_label,
                                                        session.remaining_label()
                                                    ))
                                                    .size(11.5)
                                                    .color(tier_col),
                                                );
                                            });
                                        });
                                        ui.add_space(10.0);
                                        if ui_widgets::gradient_action_button(
                                            ui,
                                            "Sign Out",
                                            Color32::from_rgb(76, 86, 106),
                                            true,
                                        )
                                        .clicked()
                                        {
                                            self.lock_session("Signed out.".to_string(), true);
                                        }
                                    },
                                );
                            });
                    }
                },
            );

            ui.add_space(6.0);
            // Floating bottom navigation dock
            ui_widgets::nav_tab_bar(
                ui,
                &[
                    (MainTab::Play, IconKind::Play, "Play"),
                    (MainTab::Openings, IconKind::Openings, "Book"),
                    (MainTab::Themes, IconKind::Themes, "Themes"),
                    (MainTab::Account, IconKind::Account, "Account"),
                ],
                &mut self.active_tab,
                &ui_pal,
            );
        });

        if self.license_session.is_some() {
            if self.calibrating {
                self.overlay_excluded_from_capture = false;
                self.render_snip_calibrator(&ctx);
            } else if self.show_overlay {
                self.render_overlay(&ctx);
            } else {
                self.overlay_excluded_from_capture = false;
            }
        } else {
            self.overlay_excluded_from_capture = false;
        }
        if let Some((deadline, _)) = &self.pending_prefs {
            let wait = deadline.saturating_duration_since(Instant::now());
            if wait.is_zero() {
                self.save_pending_prefs();
            } else {
                ctx.request_repaint_after(wait);
            }
        }
    }
}

impl Drop for ChessCoachApp {
    fn drop(&mut self) {
        self.stop_watching();
        self.save_pending_prefs();
    }
}

pub fn run_gui() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport: ViewportBuilder::default()
            .with_title("Glockyton External Chess.com")
            .with_icon(
                eframe::icon_data::from_png_bytes(include_bytes!("../assets/app_icon.png"))
                    .expect("valid app icon"),
            )
            .with_decorations(false)
            .with_transparent(true)
            .with_inner_size([376.0, 620.0])
            .with_min_inner_size([356.0, 560.0])
            .with_resizable(true),
        ..Default::default()
    };

    eframe::run_native(
        "Glockyton External Chess.com",
        options,
        Box::new(|cc| {
            let mut visuals = egui::Visuals::dark();
            visuals.panel_fill = Color32::TRANSPARENT;
            visuals.widgets.inactive.bg_fill = Color32::from_rgba_unmultiplied(28, 33, 43, 190);
            visuals.widgets.hovered.bg_fill = Color32::from_rgba_unmultiplied(46, 52, 64, 215);
            visuals.widgets.active.bg_fill = Color32::from_rgb(136, 192, 208);
            visuals.selection.bg_fill = Color32::from_rgb(136, 192, 208);
            cc.egui_ctx.set_visuals(visuals);
            Ok(Box::new(ChessCoachApp::default()))
        }),
    )
}

fn recover_engine(
    stockfish: &mut StockfishEngine,
    applied_elo: u16,
    limit_strength: bool,
) -> Result<(), String> {
    let mut fresh = StockfishEngine::spawn().map_err(|e| format!("spawn failed: {e}"))?;
    fresh.init_uci().map_err(|e| format!("init_uci failed: {e}"))?;
    fresh
        .configure_for_bullet()
        .map_err(|e| format!("configure failed: {e}"))?;
    fresh
        .set_elo(applied_elo.max(MIN_ELO))
        .map_err(|e| format!("set_elo failed: {e}"))?;
    fresh
        .set_limit_strength(limit_strength)
        .map_err(|e| format!("set_limit_strength failed: {e}"))?;
    *stockfish = fresh;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn handle_settled_fen(
    fen: String,
    player_color: PlayerColor,
    game_state: &mut GameState,
    last_valid_fen: &mut Option<String>,
    last_full_fen: &mut Option<String>,
    rating_queue: &RatingQueue,
    stockfish: &mut StockfishEngine,
    applied_elo: u16,
    movetime_shared: &Arc<AtomicU16>,
    max_movetime_shared: &Arc<AtomicU16>,
    prefs_shared: &Arc<Mutex<AppPreferences>>,
    opening_shared: &Arc<Mutex<OpeningRuntimeConfig>>,
    license_shared: &Arc<Mutex<Option<LicenseSession>>>,
    stop_flag: &Arc<AtomicBool>,
    overlay_state: &Arc<Mutex<OverlayState>>,
    ctx: &egui::Context,
) {
    let lease_info = license_shared.lock().ok().and_then(|guard| {
        guard.as_ref().and_then(|sess| {
            sess.verify_live_lease()
                .ok()
                .map(|_| (sess.max_elo, sess.max_movetime_ms, sess.tier != "lite_1d"))
        })
    });
    let Some((_lease_max_elo, lease_max_movetime, is_paid_tier)) = lease_info else {
        stop_flag.store(true, Ordering::Relaxed);
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = None;
            st.alt_moves.clear();
            st.explanation = None;
            st.status = "License lease invalid or expired.".to_string();
        }
        ctx.request_repaint();
        ctx.request_repaint_of(ViewportId::from_hash_of("chess_board_overlay"));
        return;
    };

    let played_move = last_valid_fen
        .as_deref()
        .and_then(|prev| infer_uci_move(prev, &fen, player_color));

    *last_valid_fen = Some(fen.clone());
    let fen = game_state.update_and_format_fen(&fen, player_color);
    let engine_pos = game_state.engine_position(&fen);
    let prev_full = last_full_fen.replace(fen.clone());

    let mut played_book = false;
    let book_choice = opening_shared.lock().ok().and_then(|guard| {
        if !guard.allow_openings {
            return None;
        }
        let active_id = match player_color {
            PlayerColor::White => guard.white_opening_id.as_str(),
            PlayerColor::Black => guard.black_opening_id.as_str(),
        };
        if let (Some(prev_f), Some(played)) = (prev_full.as_deref(), played_move.as_deref()) {
            played_book = openings::book_move_for_opening(&guard.openings, active_id, prev_f, player_color) == Some(played);
        }
        openings::book_move_for_opening(&guard.openings, active_id, &fen, player_color).map(
            |mv| {
                let name = openings::find_opening(&guard.openings, active_id)
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| "Book".to_string());
                (name, mv.to_string())
            },
        )
    });

    let raw_prefs = prefs_shared
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    let prefs_snap = effective_prefs_for_tier(&raw_prefs, is_paid_tier);

    let mut queued_pending = 0usize;
    if is_paid_tier
        && prefs_snap.move_ratings_enabled
        && let (Some(before_fen), Some(played_mv)) = (prev_full, played_move.clone())
    {
        let (lock, cvar) = &**rating_queue;
        if let Ok(mut guard) = lock.lock() {
            while guard.len() >= MAX_RATING_BACKLOG {
                guard.pop_front();
            }
            guard.push_back(RatedMoveJob {
                before_fen,
                after_fen: fen.clone(),
                played_move: played_mv,
                is_book: played_book,
            });
            queued_pending = guard.len();
            cvar.notify_one();
        }
    }

    if let Ok(mut st) = overlay_state.lock() {
        st.current_fen = Some(fen.clone());
        st.thinking_until = None;
        st.best_move = None;
        st.alt_moves.clear();
        st.evaluation = None;
        st.explanation = None;
        st.retry_needed = false;
        if queued_pending > 0 {
            st.rating_pending = st.rating_pending.max(queued_pending);
        }
    }

    if played_move.is_some() || (matches!(player_color, PlayerColor::Black)
        && fen.starts_with("rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR ")) {
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = None;
            st.alt_moves.clear();
            st.explanation = None;
            if st.last_rating.as_ref().is_none_or(|(_, _, _, u)| Instant::now() >= *u) {
                st.status = "Waiting for opponent's move...".to_string();
            }
        }
        ctx.request_repaint();
        ctx.request_repaint_of(ViewportId::from_hash_of("chess_board_overlay"));
        return;
    }

    if let Some((opening_name, book_mv)) = book_choice {
        let exp = explain::explain_move(
            &fen,
            &book_mv,
            &[book_mv.clone()],
            None,
            player_color,
            Some(&opening_name),
            None,
        );
        if let Ok(mut st) = overlay_state.lock() {
            st.best_move = Some(book_mv.clone());
            st.alt_moves.clear();
            st.evaluation = None;
            st.explanation = Some(exp);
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
    let overlay_id = ViewportId::from_hash_of("chess_board_overlay");

    let use_multipv = prefs_snap.human_play || prefs_snap.smart_timing
        || applied_elo < MIN_ELO
        || (is_paid_tier && prefs_snap.show_multi_arrows);

    if use_multipv {
        let multipv = if prefs_snap.human_play || applied_elo < MIN_ELO {
            5
        } else {
            3
        };
        let keep_engine_elo = !prefs_snap.human_play && applied_elo >= MIN_ELO;
        let mpv_res = stockfish.set_limit_strength(keep_engine_elo).and_then(|()|
            stockfish.analyze_multipv_position_movetime(&engine_pos, movetime_ms, multipv, Some(stop_flag.as_ref())));
        let restored = stockfish.set_limit_strength(true);
        let mpv_res = mpv_res.and_then(|lines| restored.map(|()| lines));

        if stop_flag.load(Ordering::Relaxed) {
            return;
        }

        match mpv_res {
            Ok(candidates) => {
                let human_cfg = HumanPlayConfig {
                    enabled: prefs_snap.human_play,
                    target_elo: applied_elo,
                    smart_timing: prefs_snap.smart_timing,
                    blunder_protection: prefs_snap.blunder_protection,
                    tempo: prefs_snap.tempo,
                };
                if candidates.is_empty() {
                    if let Ok(mut st) = overlay_state.lock() {
                        st.status = "No legal move.".to_string();
                    }
                } else if let Some(sel) = human::select_human_move(&candidates, human_cfg, &fen) {
                    let exp = explain::explain_move(
                        &fen,
                        &sel.chosen.uci_move,
                        &sel.chosen.pv,
                        sel.chosen.eval,
                        player_color,
                        None,
                        if sel.humanized_alt {
                            Some(sel.cp_loss)
                        } else {
                            None
                        },
                    );
                    let alts: Vec<(String, Option<EvalScore>)> =
                        if is_paid_tier && prefs_snap.show_multi_arrows {
                            candidates
                                .iter()
                                .filter(|c| c.uci_move != sel.chosen.uci_move)
                                .take(2)
                                .map(|c| (c.uci_move.clone(), c.eval))
                                .collect()
                        } else {
                            Vec::new()
                        };

                    if let Ok(mut st) = overlay_state.lock() {
                        st.thinking_until = (sel.smart_delay_ms > 0)
                            .then(|| Instant::now() + Duration::from_millis(sel.smart_delay_ms));
                        st.best_move = Some(sel.chosen.uci_move.clone());
                        st.alt_moves = alts;
                        st.evaluation = sel.chosen.eval;
                        st.status = if sel.humanized_alt {
                            format!(
                                "Human #{}: {} ({}ms)",
                                sel.best_rank, exp.san, movetime_ms
                            )
                        } else {
                            format!("Best: {} ({}ms)", exp.san, movetime_ms)
                        };
                        st.explanation = Some(exp);
                    }
                }
            }
            Err(err) => {
                match recover_engine(stockfish, applied_elo, true) {
                    Ok(()) => {
                        *last_valid_fen = None;
                        if let Ok(mut st) = overlay_state.lock() {
                            st.retry_needed = false;
                            st.status = format!("Stockfish recovered ({}); retrying position...", err);
                        }
                    }
                    Err(restart_err) => {
                        if let Ok(mut st) = overlay_state.lock() {
                            st.retry_needed = true;
                            st.status = format!("Engine error: {} · Restart failed: {}", err, restart_err);
                        }
                    }
                }
            }
        }
        ctx.request_repaint();
        ctx.request_repaint_of(overlay_id);
        return;
    }

    let mut displayed_move: Option<String> = None;
    let mut candidate_move = String::new();
    let mut candidate_streak: u8 = 0;
    let mut last_update_at: Option<Instant> = None;

    let _ = stockfish.set_limit_strength(applied_elo < engine::MAX_ELO);
    let analysis_res = stockfish.analyze_position_movetime_streaming(
        &engine_pos,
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
                    st.alt_moves.clear();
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
            if analysis.best_move == "(none)" {
                if let Ok(mut st) = overlay_state.lock() {
                    st.status = format!("No legal move for FEN: {}", fen);
                    st.best_move = None;
                    st.alt_moves.clear();
                    st.explanation = None;
                    st.evaluation = analysis.evaluation;
                }
            } else {
                let exp = explain::explain_move(
                    &fen,
                    &analysis.best_move,
                    &analysis.pv,
                    analysis.evaluation,
                    player_color,
                    None,
                    None,
                );
                if let Ok(mut st) = overlay_state.lock() {
                    st.status = format!("Best: {} ({}ms)", exp.san, movetime_ms);
                    st.best_move = Some(analysis.best_move);
                    st.alt_moves.clear();
                    st.evaluation = analysis.evaluation;
                    st.explanation = Some(exp);
                }
            }
        }
        Err(err) => {
            match recover_engine(stockfish, applied_elo, applied_elo < engine::MAX_ELO) {
                Ok(()) => {
                    *last_valid_fen = None;
                    if let Ok(mut st) = overlay_state.lock() {
                        st.retry_needed = false;
                        st.status = format!("Stockfish recovered ({}); retrying position...", err);
                    }
                }
                Err(restart_err) => {
                    if let Ok(mut st) = overlay_state.lock() {
                        st.retry_needed = true;
                        st.status = format!("Engine error: {} · Restart failed: {}", err, restart_err);
                    }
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

fn cursor_in_overlay(vp_x_log: f32, vp_y_log: f32, ppp: f32) -> Option<Pos2> {
    let mut pt = POINT::default();
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        Some(Pos2::new(
            pt.x as f32 / ppp - vp_x_log,
            pt.y as f32 / ppp - vp_y_log,
        ))
    } else {
        None
    }
}

fn dist_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let len_sq = ab.length_sq();
    if len_sq < 1e-4 {
        return (p - a).length();
    }
    let t = ((p - a).dot(ab) / len_sq).clamp(0.0, 1.0);
    let proj = a + ab * t;
    (p - proj).length()
}

fn draw_eval_bar(
    painter: &egui::Painter,
    bar_rect: Rect,
    eval: Option<EvalScore>,
    perspective: PlayerColor,
) {
    let wp = eval.map(win_percent).unwrap_or(50.0) as f32 / 100.0;
    let player_frac = wp.clamp(0.04, 0.96);
    let bottom_h = bar_rect.height() * player_frac;
    let split_y = bar_rect.bottom() - bottom_h;

    let (top_col, bottom_col) = match perspective {
        PlayerColor::White => (Color32::from_rgb(32, 36, 44), Color32::from_rgb(236, 240, 248)),
        PlayerColor::Black => (Color32::from_rgb(236, 240, 248), Color32::from_rgb(32, 36, 44)),
    };
    let top_rect = Rect::from_min_max(bar_rect.min, Pos2::new(bar_rect.right(), split_y));
    let bot_rect = Rect::from_min_max(Pos2::new(bar_rect.left(), split_y), bar_rect.max);

    painter.rect_filled(top_rect, CornerRadius::same(3), top_col);
    painter.rect_filled(bot_rect, CornerRadius::same(3), bottom_col);
    painter.rect_stroke(
        bar_rect,
        CornerRadius::same(3),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 70)),
        egui::StrokeKind::Inside,
    );

    if bar_rect.width() >= 11.0 {
        if let Some(ev) = eval {
            let txt = explain::format_eval_short(Some(ev));
            let text_col = if player_frac >= 0.5 {
                match perspective {
                    PlayerColor::White => Color32::from_rgb(18, 20, 24),
                    PlayerColor::Black => Color32::WHITE,
                }
            } else {
                match perspective {
                    PlayerColor::White => Color32::WHITE,
                    PlayerColor::Black => Color32::from_rgb(18, 20, 24),
                }
            };
            let pos = if player_frac >= 0.5 {
                Pos2::new(bar_rect.center().x, bar_rect.bottom() - 10.0)
            } else {
                Pos2::new(bar_rect.center().x, bar_rect.top() + 10.0)
            };
            painter.text(
                pos,
                egui::Align2::CENTER_CENTER,
                txt,
                FontId::proportional(8.5),
                text_col,
            );
        }
    }
}

fn draw_square_highlight(
    painter: &egui::Painter,
    src_rect: Rect,
    dst_rect: Rect,
    style: HighlightStyle,
    pal: ThemePalette,
) {
    let border_col = Color32::from_rgba_unmultiplied(pal.primary.r(), pal.primary.g(), pal.primary.b(), 175);
    match style {
        HighlightStyle::FillAndBorder => {
            painter.rect_filled(src_rect, CornerRadius::same(2), pal.highlight);
            painter.rect_stroke(
                dst_rect,
                CornerRadius::same(3),
                Stroke::new(2.0, border_col),
                egui::StrokeKind::Inside,
            );
        }
        HighlightStyle::CornerBrackets => {
            let arm = (dst_rect.width() * 0.24).clamp(6.0, 14.0);
            let stroke = Stroke::new(2.5, border_col);
            for (cx, cy, dx, dy) in [
                (dst_rect.left() + 2.0, dst_rect.top() + 2.0, 1.0, 1.0),
                (dst_rect.right() - 2.0, dst_rect.top() + 2.0, -1.0, 1.0),
                (dst_rect.left() + 2.0, dst_rect.bottom() - 2.0, 1.0, -1.0),
                (dst_rect.right() - 2.0, dst_rect.bottom() - 2.0, -1.0, -1.0),
            ] {
                let c = Pos2::new(cx, cy);
                painter.line_segment([c, Pos2::new(cx + arm * dx, cy)], stroke);
                painter.line_segment([c, Pos2::new(cx, cy + arm * dy)], stroke);
            }
            painter.rect_filled(
                src_rect,
                CornerRadius::same(2),
                Color32::from_rgba_unmultiplied(pal.highlight.r(), pal.highlight.g(), pal.highlight.b(), 28),
            );
        }
        HighlightStyle::Ring => {
            let radius = dst_rect.width().min(dst_rect.height()) * 0.36;
            painter.circle_stroke(dst_rect.center(), radius, Stroke::new(2.5, border_col));
            painter.circle_filled(src_rect.center(), 6.0, border_col);
        }
        HighlightStyle::SubtleTint => {
            painter.rect_filled(src_rect, CornerRadius::same(2), pal.highlight);
            painter.rect_filled(dst_rect, CornerRadius::same(2), pal.highlight);
        }
        HighlightStyle::None => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_styled_arrow(
    painter: &egui::Painter,
    from: Pos2,
    to: Pos2,
    color: Color32,
    accent: Color32,
    shape: ArrowShape,
    glow: bool,
    shadow: bool,
    _pulse: bool,
    scale: f32,
) {
    let delta = to - from;
    let len = delta.length();
    if len < 1.0 {
        return;
    }
    let dir = delta / len;
    let perp = Vec2::new(-dir.y, dir.x);

    let (shaft_w, head_len_base, head_hw_base) = match shape {
        ArrowShape::Classic => (10.5, 25.0, 15.5),
        ArrowShape::Sleek => (7.0, 22.0, 12.0),
        ArrowShape::Curved => (9.0, 23.0, 14.0),
        ArrowShape::Bold => (13.5, 29.0, 18.5),
        ArrowShape::Minimal => (4.5, 17.0, 9.5),
    };
    let head_len = (head_len_base * scale).min(len * 0.42);
    let head_half_width = head_hw_base * scale;
    let start = from + dir * 6.0;

    if shape == ArrowShape::Curved {
        let ctrl = Pos2::new((from.x + to.x) * 0.5, (from.y + to.y) * 0.5) + perp * (len * 0.16);
        let tip_dir_raw = to - ctrl;
        let tip_dir = if tip_dir_raw.length() > 0.5 {
            tip_dir_raw.normalized()
        } else {
            dir
        };
        let tip_perp = Vec2::new(-tip_dir.y, tip_dir.x);
        let shaft_end = to - tip_dir * head_len;

        let mut pts = Vec::with_capacity(13);
        for i in 0..=12 {
            let t = i as f32 / 12.0;
            let omt = 1.0 - t;
            let p = Pos2::new(
                start.x * (omt * omt) + ctrl.x * (2.0 * omt * t) + shaft_end.x * (t * t),
                start.y * (omt * omt) + ctrl.y * (2.0 * omt * t) + shaft_end.y * (t * t),
            );
            pts.push(p);
        }

        if shadow {
            let off = Vec2::new(1.5, 2.0);
            let sc = Color32::from_rgba_unmultiplied(0, 0, 0, 105);
            let spts: Vec<Pos2> = pts.iter().map(|p| *p + off).collect();
            painter.add(Shape::line(spts, Stroke::new(shaft_w * scale, sc)));
            painter.add(Shape::convex_polygon(
                vec![
                    to + off,
                    shaft_end + tip_perp * head_half_width + off,
                    shaft_end - tip_perp * head_half_width + off,
                ],
                sc,
                Stroke::NONE,
            ));
        }
        if glow {
            let gc = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 55);
            painter.add(Shape::line(pts.clone(), Stroke::new(shaft_w * scale + 7.0, gc)));
        }
        painter.circle_filled(start, shaft_w * 0.5 * scale, color);
        painter.add(Shape::line(pts, Stroke::new(shaft_w * scale, color)));
        painter.add(Shape::convex_polygon(
            vec![
                to,
                shaft_end + tip_perp * head_half_width,
                shaft_end - tip_perp * head_half_width,
            ],
            color,
            Stroke::NONE,
        ));
        return;
    }

    let shaft_end = to - dir * head_len;
    if shadow {
        let shadow_offset = Vec2::new(1.5, 2.0);
        let shadow_color = Color32::from_rgba_unmultiplied(0, 0, 0, 105);
        painter.circle_filled(start + shadow_offset, shaft_w * 0.52 * scale, shadow_color);
        painter.line_segment(
            [start + shadow_offset, shaft_end + shadow_offset],
            Stroke::new(shaft_w * scale, shadow_color),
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
    }

    if glow {
        let glow_color = Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 55);
        painter.line_segment([start, shaft_end], Stroke::new(shaft_w * scale + 7.0, glow_color));
        painter.add(Shape::convex_polygon(
            vec![
                to + dir * 2.5,
                shaft_end + perp * (head_half_width + 3.5),
                shaft_end - perp * (head_half_width + 3.5),
            ],
            glow_color,
            Stroke::NONE,
        ));
    }

    painter.circle_filled(start, shaft_w * 0.52 * scale, color);
    painter.line_segment([start, shaft_end], Stroke::new(shaft_w * scale, color));
    if shape != ArrowShape::Minimal {
        painter.line_segment(
            [start, shaft_end],
            Stroke::new(
                (shaft_w * 0.28 * scale).max(1.5),
                Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 85),
            ),
        );
    }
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

fn draw_explain_tooltip(
    painter: &egui::Painter,
    board_rect: Rect,
    anchor: Pos2,
    exp: &MoveExplanation,
    pal: ThemePalette,
) {
    let w = 280.0_f32.min(board_rect.width() - 12.0);
    if w < 60.0 || board_rect.height() < 40.0 {
        return;
    }
    let mut lines: Vec<(String, Color32, f32, bool)> = Vec::new();
    let header = if exp.eval_text.is_empty() {
        exp.san.clone()
    } else {
        format!("{}  ({})", exp.san, exp.eval_text)
    };
    lines.push((header, Color32::WHITE, 13.0, true));
    lines.push((exp.headline.clone(), pal.primary, 11.5, true));
    for r in &exp.reasons {
        lines.push((format!("• {}", r), Color32::from_rgb(215, 222, 232), 10.5, false));
    }
    if !exp.pv_san.is_empty() {
        lines.push((
            format!("Line: {}", exp.pv_san),
            Color32::from_rgb(155, 170, 190),
            10.0,
            false,
        ));
    }
    if let Some(ref tag) = exp.extra_tag {
        lines.push((tag.clone(), Color32::from_rgb(251, 191, 36), 10.0, true));
    }

    let rows: Vec<_> = lines.into_iter().map(|(text, color, size, _)| {
        (painter.layout(text, FontId::proportional(size), color, w - 20.0), color)
    }).collect();
    let h = (16.0 + rows.iter().map(|(g, _)| g.size().y + 3.0).sum::<f32>())
        .min(board_rect.height() - 12.0);
    let cx = anchor.x.clamp(
        board_rect.left() + w * 0.5 + 6.0,
        board_rect.right() - w * 0.5 - 6.0,
    );
    let cy = (anchor.y - h * 0.5).clamp(
        board_rect.top() + h * 0.5 + 6.0,
        board_rect.bottom() - h * 0.5 - 6.0,
    );
    let card = Rect::from_center_size(Pos2::new(cx, cy), Vec2::new(w, h));

    painter.rect_filled(
        card.translate(Vec2::new(2.0, 3.0)),
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(0, 0, 0, 145),
    );
    painter.rect_filled(
        card,
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(13, 16, 23, 240),
    );
    painter.rect_stroke(
        card,
        CornerRadius::same(8),
        Stroke::new(1.2, Color32::from_rgba_unmultiplied(pal.primary.r(), pal.primary.g(), pal.primary.b(), 190)),
        egui::StrokeKind::Inside,
    );

    let mut y = card.top() + 9.0;
    let clipped = painter.with_clip_rect(card.intersect(painter.clip_rect()));
    for (row, color) in rows {
        let height = row.size().y;
        clipped.galley(Pos2::new(card.left() + 10.0, y), row, color);
        y += height + 3.0;
    }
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
