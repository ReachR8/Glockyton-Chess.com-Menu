use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

pub const DEFAULT_STOCKFISH_PATH: &str = "./assets/stockfish/stockfish.exe";
const STOCKFISH_RELEASE_URL: &str =
    "https://github.com/official-stockfish/Stockfish/releases/download/sf_19/stockfish-windows-x86-64-universal.zip";
const EXPECTED_STOCKFISH_ZIP_SHA256: &str =
    "3c8bf1f9ea66a09350a40df4f632288285ac206d99f33ab5842c408fc30b48a7";
const EXPECTED_STOCKFISH_EXE_SHA256: &str =
    "45bc8e4969147db9c2eb533810637994619bff0eacc81ccfd9854394901bcbd0";
pub const MIN_ELO: u16 = 1320;
pub const MAX_ELO: u16 = 3190;
pub const MIN_USER_ELO: u16 = 500;

fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn stockfish_exists() -> bool {
    crate::vision::resolve_asset_path(DEFAULT_STOCKFISH_PATH).is_file()
}

pub fn ensure_stockfish_installed() -> Result<PathBuf, String> {
    let existing = crate::vision::resolve_asset_path(DEFAULT_STOCKFISH_PATH);
    if existing.is_file() {
        #[cfg(not(debug_assertions))]
        {
            if let Ok(digest) = sha256_file_hex(&existing) {
                if digest == EXPECTED_STOCKFISH_EXE_SHA256 {
                    return Ok(existing);
                }
            }
        }
        #[cfg(debug_assertions)]
        return Ok(existing);
    }

    let dest = crate::vision::resolve_writable_path(DEFAULT_STOCKFISH_PATH);
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Failed creating stockfish folder: {e}"))?;
    }

    let agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(120)))
        .proxy(None)
        .build()
        .new_agent();

    let mut resp = agent
        .get(STOCKFISH_RELEASE_URL)
        .header("User-Agent", "GlockytonExternal/1.0")
        .call()
        .map_err(|e| format!("Stockfish download failed: {e}"))?;

    let mut zip_bytes = Vec::with_capacity(82 * 1024 * 1024);
    resp.body_mut()
        .as_reader()
        .take(150 * 1024 * 1024)
        .read_to_end(&mut zip_bytes)
        .map_err(|e| format!("Failed reading Stockfish archive: {e}"))?;

    let zip_sha = hex::encode(Sha256::digest(&zip_bytes));
    if zip_sha != EXPECTED_STOCKFISH_ZIP_SHA256 {
        return Err("Stockfish download integrity check failed (SHA-256 mismatch).".to_string());
    }

    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes))
        .map_err(|e| format!("Invalid Stockfish archive: {e}"))?;

    let mut temp = tempfile::NamedTempFile::new_in(dest.parent().unwrap_or(Path::new(".")))
        .map_err(|e| format!("Could not create temporary engine file: {e}"))?;
    let mut extracted = false;
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| format!("Archive read error: {e}"))?;
        if !entry.is_file() {
            continue;
        }
        let name = entry.name().to_ascii_lowercase();
        if name.ends_with(".exe") {
            io::copy(&mut entry, &mut temp)
                .map_err(|e| format!("Failed extracting stockfish.exe: {e}"))?;
            temp.flush()
                .map_err(|e| format!("Failed flushing stockfish.exe: {e}"))?;
            extracted = true;
            break;
        }
    }

    if !extracted {
        return Err("Stockfish executable not found in release archive.".to_string());
    }

    let exe_sha = sha256_file_hex(temp.path())
        .map_err(|e| format!("Failed verifying extracted stockfish.exe: {e}"))?;
    if exe_sha != EXPECTED_STOCKFISH_EXE_SHA256 {
        return Err("Extracted Stockfish binary failed SHA-256 verification.".to_string());
    }

    temp.persist(&dest).map_err(|e| format!("Failed installing stockfish.exe: {e}"))?;
    Ok(dest)
}

/// Evaluation score reported by Stockfish in UCI `info` lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalScore {
    /// Score in centipawns from the side-to-move's perspective.
    Centipawns(i32),
    /// Forced mate in `n` moves (positive = engine side mates, negative = engine side gets mated).
    Mate(i32),
}

impl fmt::Display for EvalScore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EvalScore::Centipawns(cp) => write!(f, "{:+.2} ({} cp)", *cp as f64 / 100.0, cp),
            EvalScore::Mate(moves) => write!(f, "Mate in {}", moves),
        }
    }
}

/// Result of analyzing a position with Stockfish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalysisResult {
    /// Best move returned by `bestmove <move>`.
    pub best_move: String,
    /// Latest centipawn or mate evaluation reported before `bestmove`.
    pub evaluation: Option<EvalScore>,
    /// First move of the principal variation (`pv`) from the latest `info` line.
    pub top_candidate_move: Option<String>,
    /// Up to 6 plies of the latest principal variation (`pv`).
    pub pv: Vec<String>,
}

/// A ranked candidate line from Stockfish MultiPV analysis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandidateLine {
    pub rank: u8,
    pub uci_move: String,
    pub eval: Option<EvalScore>,
    pub pv: Vec<String>,
    pub depth: u16,
}

/// Position input sent to Stockfish (`startpos` + confirmed move history when known, or raw `FEN`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnginePosition {
    Fen(String),
    StartposMoves(Vec<String>),
}

impl EnginePosition {
    pub fn to_uci_command(&self) -> io::Result<String> {
        match self {
            EnginePosition::Fen(fen) => {
                if fen.len() > 128 || !fen.is_ascii() || fen.bytes().any(|b| b < 0x20) {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "invalid FEN string",
                    ));
                }
                Ok(format!("position fen {}", fen))
            }
            EnginePosition::StartposMoves(moves) => {
                if moves.is_empty() {
                    return Ok("position startpos".to_string());
                }
                for mv in moves {
                    if !(4..=5).contains(&mv.len()) || !mv.bytes().all(|b| b.is_ascii_alphanumeric()) {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidInput,
                            "invalid UCI move in history",
                        ));
                    }
                }
                Ok(format!("position startpos moves {}", moves.join(" ")))
            }
        }
    }
}

/// Wrapper around a local Stockfish UCI child process.
pub struct StockfishEngine {
    child: Child,
    stdin: ChildStdin,
    output: Receiver<io::Result<String>>,
    current_multipv: u8,
    limited_strength: bool,
}

impl StockfishEngine {
    /// Spawns the Stockfish executable at `./assets/stockfish/stockfish.exe`.
    pub fn spawn() -> io::Result<Self> {
        let path = crate::vision::resolve_asset_path(DEFAULT_STOCKFISH_PATH);
        #[cfg(not(debug_assertions))]
        {
            let digest = sha256_file_hex(&path)?;
            if digest != EXPECTED_STOCKFISH_EXE_SHA256 {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "Stockfish binary integrity check failed",
                ));
            }
        }
        Self::spawn_from_path(path)
    }

    /// Spawns the Stockfish executable from a custom path with piped stdin and stdout.
    pub fn spawn_from_path<P: AsRef<Path>>(path: P) -> io::Result<Self> {
        let mut cmd = Command::new(path.as_ref());
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn()?;

        let stdin = child.stdin.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "failed to open Stockfish stdin")
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            io::Error::new(io::ErrorKind::BrokenPipe, "failed to open Stockfish stdout")
        })?;

        let (sender, output) = mpsc::sync_channel(256);
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            output,
            current_multipv: 1,
            limited_strength: false,
        })
    }

    /// Sends a single UCI command line to Stockfish and flushes stdin.
    fn send_command(&mut self, cmd: &str) -> io::Result<()> {
        if cmd.contains(['\n', '\r']) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "UCI command must not contain newline characters",
            ));
        }
        writeln!(self.stdin, "{}", cmd)?;
        self.stdin.flush()
    }

    fn read_output_cancellable(
        &mut self,
        stop_flag: Option<&AtomicBool>,
        sent_stop: &mut bool,
    ) -> io::Result<String> {
        let silence_started = std::time::Instant::now();
        loop {
            if !*sent_stop && stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                let _ = self.send_command("stop");
                *sent_stop = true;
            }
            match self.output.recv_timeout(Duration::from_millis(80)) {
                Ok(line) => return line,
                Err(RecvTimeoutError::Disconnected) => {
                    let _ = self.child.wait();
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Stockfish closed its output",
                    ));
                }
                Err(RecvTimeoutError::Timeout) => {
                    if silence_started.elapsed() >= Duration::from_secs(30) {
                        let _ = self.child.kill();
                        let _ = self.child.wait();
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Stockfish was silent for 30 seconds",
                        ));
                    }
                }
            }
        }
    }

    fn read_output(&mut self) -> io::Result<String> {
        let mut ignored = false;
        self.read_output_cancellable(None, &mut ignored)
    }

    fn wait_for(&mut self, expected: &str) -> io::Result<()> {
        loop {
            let line = self.read_output()?;
            if line.trim() == expected {
                return Ok(());
            }
        }
    }

    pub fn init_uci(&mut self) -> io::Result<()> {
        self.send_command("uci")?;
        self.wait_for("uciok")
    }

    pub fn configure_for_bullet(&mut self) -> io::Result<()> {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().saturating_sub(2))
            .unwrap_or(2)
            .clamp(1, 16);
        self.configure_resources(threads, 128)
    }

    pub fn configure_resources(&mut self, threads: usize, hash_mb: u32) -> io::Result<()> {
        let threads = threads.clamp(1, 16);
        self.send_command(&format!("setoption name Threads value {}", threads))?;
        self.send_command(&format!("setoption name Hash value {}", hash_mb.max(16)))?;
        self.send_command("setoption name Move Overhead value 10")?;
        self.send_command("setoption name Ponder value false")?;
        self.send_command("isready")?;
        self.wait_for("readyok")
    }

    pub fn set_elo(&mut self, rating: u16) -> io::Result<u16> {
        let clamped = clamp_elo(rating);
        self.send_command("setoption name UCI_LimitStrength value true")?;
        self.send_command(&format!("setoption name UCI_Elo value {}", clamped))?;
        self.send_command("isready")?;
        self.wait_for("readyok")?;
        self.limited_strength = true;
        Ok(clamped)
    }

    pub fn set_limit_strength(&mut self, enabled: bool) -> io::Result<()> {
        if self.limited_strength == enabled {
            return Ok(());
        }
        let val = if enabled { "true" } else { "false" };
        self.send_command(&format!("setoption name UCI_LimitStrength value {}", val))?;
        self.send_command("isready")?;
        self.wait_for("readyok")?;
        self.limited_strength = enabled;
        Ok(())
    }

    pub fn set_multipv(&mut self, multipv: u8) -> io::Result<()> {
        let clamped = multipv.clamp(1, 6);
        if self.current_multipv == clamped {
            return Ok(());
        }
        self.send_command(&format!("setoption name MultiPV value {}", clamped))?;
        self.send_command("isready")?;
        self.wait_for("readyok")?;
        self.current_multipv = clamped;
        Ok(())
    }

    #[allow(dead_code)]
    pub fn analyze_multipv_movetime(
        &mut self,
        fen: &str,
        movetime_ms: u64,
        multipv: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<Vec<CandidateLine>> {
        self.analyze_multipv_position_movetime(
            &EnginePosition::Fen(fen.to_string()),
            movetime_ms,
            multipv,
            stop_flag,
        )
    }

    #[allow(dead_code)]
    pub fn analyze_multipv_position_movetime(
        &mut self,
        pos: &EnginePosition,
        movetime_ms: u64,
        multipv: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<Vec<CandidateLine>> {
        self.analyze_multipv_position_bounded(pos, movetime_ms, None, multipv, stop_flag)
    }

    pub fn analyze_multipv_position_bounded(
        &mut self,
        pos: &EnginePosition,
        movetime_ms: u64,
        max_depth: Option<u8>,
        multipv: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<Vec<CandidateLine>> {
        let go_cmd = match max_depth {
            Some(d) => format!("go depth {} movetime {}", d.max(1), movetime_ms.max(10)),
            None => format!("go movetime {}", movetime_ms.max(10)),
        };
        self.analyze_multipv_with_go(pos, &go_cmd, multipv, stop_flag)
    }

    pub fn analyze_multipv_depth(
        &mut self,
        fen: &str,
        depth: u8,
        multipv: u8,
    ) -> io::Result<Vec<CandidateLine>> {
        self.analyze_multipv_with_go(
            &EnginePosition::Fen(fen.to_string()),
            &format!("go depth {}", depth),
            multipv,
            None,
        )
    }

    pub fn analyze_multipv_depth_cancellable(
        &mut self,
        fen: &str,
        depth: u8,
        multipv: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<Vec<CandidateLine>> {
        self.analyze_multipv_with_go(
            &EnginePosition::Fen(fen.to_string()),
            &format!("go depth {}", depth),
            multipv,
            stop_flag,
        )
    }

    fn analyze_multipv_with_go(
        &mut self,
        pos: &EnginePosition,
        go_cmd: &str,
        multipv: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<Vec<CandidateLine>> {
        let pos_cmd = pos.to_uci_command()?;
        let target_pv = multipv.clamp(1, 6);
        self.set_multipv(target_pv)?;
        self.send_command(&pos_cmd)?;
        self.send_command(go_cmd)?;

        let mut lines_by_rank: Vec<Option<CandidateLine>> = vec![None; target_pv as usize];
        let mut sent_stop = false;

        loop {
            let line = self.read_output_cancellable(stop_flag, &mut sent_stop)?;

            let trimmed = line.trim();
            if trimmed.starts_with("info ") {
                if let Some(cand) = parse_info_line_multipv(trimmed) {
                    if cand.rank >= 1 && cand.rank <= target_pv {
                        let idx = (cand.rank - 1) as usize;
                        let replace = lines_by_rank[idx]
                            .as_ref()
                            .is_none_or(|prev| cand.depth >= prev.depth);
                        if replace {
                            lines_by_rank[idx] = Some(cand);
                        }
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("bestmove ") {
                let best_move = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("(none)")
                    .to_string();
                let mut out: Vec<CandidateLine> = lines_by_rank.into_iter().flatten().collect();
                out.sort_by_key(|c| c.rank);
                if matches!(best_move.as_str(), "(none)" | "0000") {
                    return Ok(Vec::new());
                }
                // An interrupted iteration can report the same move at two ranks.
                let mut seen = std::collections::HashSet::new();
                out.retain(|candidate| seen.insert(candidate.uci_move.clone()));
                if self.limited_strength && let Some(idx) = out.iter().position(|line| line.uci_move == best_move) {
                    out[..=idx].rotate_right(1);
                }
                if out.is_empty() || (self.limited_strength && out[0].uci_move != best_move) {
                    out.insert(0, CandidateLine {
                        rank: 1,
                        uci_move: best_move.clone(),
                        eval: None,
                        pv: vec![best_move],
                        depth: 1,
                    });
                }
                out.truncate(target_pv as usize);
                for (i, line) in out.iter_mut().enumerate() {
                    line.rank = (i + 1) as u8;
                }
                return Ok(out);
            }
        }
    }

    pub fn analyze_fen(&mut self, fen: &str) -> io::Result<AnalysisResult> {
        self.analyze_with_go(
            &EnginePosition::Fen(fen.to_string()),
            "go movetime 500",
            None,
            |_, _, _| {},
        )
    }

    #[allow(dead_code)]
    pub fn analyze_fen_movetime(&mut self, fen: &str, movetime_ms: u64) -> io::Result<AnalysisResult> {
        self.analyze_with_go(
            &EnginePosition::Fen(fen.to_string()),
            &format!("go movetime {}", movetime_ms.max(10)),
            None,
            |_, _, _| {},
        )
    }

    #[allow(dead_code)]
    pub fn analyze_fen_movetime_streaming<F>(
        &mut self,
        fen: &str,
        movetime_ms: u64,
        stop_flag: Option<&AtomicBool>,
        on_pv: F,
    ) -> io::Result<AnalysisResult>
    where
        F: FnMut(u16, &str, Option<EvalScore>),
    {
        self.analyze_position_movetime_streaming(
            &EnginePosition::Fen(fen.to_string()),
            movetime_ms,
            stop_flag,
            on_pv,
        )
    }

    pub fn analyze_position_movetime_streaming<F>(
        &mut self,
        pos: &EnginePosition,
        movetime_ms: u64,
        stop_flag: Option<&AtomicBool>,
        on_pv: F,
    ) -> io::Result<AnalysisResult>
    where
        F: FnMut(u16, &str, Option<EvalScore>),
    {
        self.analyze_with_go(
            pos,
            &format!("go movetime {}", movetime_ms.max(10)),
            stop_flag,
            on_pv,
        )
    }

    pub fn analyze_fen_depth(&mut self, fen: &str, depth: u8) -> io::Result<AnalysisResult> {
        self.analyze_with_go(
            &EnginePosition::Fen(fen.to_string()),
            &format!("go depth {}", depth),
            None,
            |_, _, _| {},
        )
    }

    pub fn analyze_fen_depth_cancellable(
        &mut self,
        fen: &str,
        depth: u8,
        stop_flag: Option<&AtomicBool>,
    ) -> io::Result<AnalysisResult> {
        self.analyze_with_go(
            &EnginePosition::Fen(fen.to_string()),
            &format!("go depth {}", depth),
            stop_flag,
            |_, _, _| {},
        )
    }

    fn analyze_with_go<F>(
        &mut self,
        pos: &EnginePosition,
        go_cmd: &str,
        stop_flag: Option<&AtomicBool>,
        mut on_pv: F,
    ) -> io::Result<AnalysisResult>
    where
        F: FnMut(u16, &str, Option<EvalScore>),
    {
        let pos_cmd = pos.to_uci_command()?;
        self.set_multipv(1)?;
        self.send_command(&pos_cmd)?;
        self.send_command(go_cmd)?;

        let mut evaluation: Option<EvalScore> = None;
        let mut top_candidate_move: Option<String> = None;
        let mut latest_pv: Vec<String> = Vec::new();
        let mut sent_stop = false;

        loop {
            let line = self.read_output_cancellable(stop_flag, &mut sent_stop)?;

            let trimmed = line.trim();
            if trimmed.starts_with("info ") {
                if let Some(cand) = parse_info_line_multipv(trimmed) {
                    if cand.rank == 1 {
                        if cand.eval.is_some() {
                            evaluation = cand.eval;
                        }
                        if !self.limited_strength {
                            on_pv(cand.depth, &cand.uci_move, evaluation);
                        }
                        top_candidate_move = Some(cand.uci_move);
                        latest_pv = cand.pv;
                    }
                } else {
                    let (depth, score, pv_move) = parse_info_line_full(trimmed);
                    if score.is_some() {
                        evaluation = score;
                    }
                    if let Some(ref pv) = pv_move {
                        if let Some(d) = depth
                            && !self.limited_strength
                        {
                            on_pv(d, pv, evaluation);
                        }
                        top_candidate_move = pv_move;
                    }
                }
            } else if let Some(rest) = trimmed.strip_prefix("bestmove ") {
                let best_move = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("(none)")
                    .to_string();

                // Limited-strength searches can choose a different move from the last PV.
                if latest_pv.first() != Some(&best_move) {
                    latest_pv.clear();
                    if !matches!(best_move.as_str(), "(none)" | "0000")
                        && top_candidate_move.as_ref() != Some(&best_move) {
                        evaluation = None;
                    }
                }
                let best_move = if best_move == "0000" { "(none)".into() } else { best_move };
                return Ok(AnalysisResult {
                    best_move,
                    evaluation,
                    top_candidate_move,
                    pv: latest_pv,
                });
            }
        }
    }
}

impl Drop for StockfishEngine {
    fn drop(&mut self) {
        let _ = self.send_command("quit");
        for _ in 0..10 {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) => thread::sleep(Duration::from_millis(15)),
                Err(_) => break,
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Clamps an Elo rating to Stockfish's supported range `[1320, 3190]`.
pub fn clamp_elo(rating: u16) -> u16 {
    rating.clamp(MIN_ELO, MAX_ELO)
}

/// Parses a UCI `info` line into a `CandidateLine` with MultiPV rank and up to 6 PV moves.
/// Returns `None` on bound-only lines (`upperbound`/`lowerbound`) or lines missing `pv`.
fn parse_info_line_multipv(line: &str) -> Option<CandidateLine> {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut depth: u16 = 0;
    let mut multipv: u8 = 1;
    let mut score: Option<EvalScore> = None;
    let mut pv: Vec<String> = Vec::new();

    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "depth" if i + 1 < tokens.len() => {
                if let Ok(d) = tokens[i + 1].parse::<u16>() {
                    depth = d;
                }
                i += 2;
            }
            "multipv" if i + 1 < tokens.len() => {
                if let Ok(m) = tokens[i + 1].parse::<u8>() {
                    multipv = m;
                }
                i += 2;
            }
            "upperbound" | "lowerbound" => {
                return None;
            }
            "score" if i + 2 < tokens.len() => {
                match tokens[i + 1] {
                    "cp" => {
                        if let Ok(cp) = tokens[i + 2].parse::<i32>() {
                            score = Some(EvalScore::Centipawns(cp));
                        }
                    }
                    "mate" => {
                        if let Ok(m) = tokens[i + 2].parse::<i32>() {
                            score = Some(EvalScore::Mate(m));
                        }
                    }
                    _ => {}
                }
                i += 3;
            }
            "pv" if i + 1 < tokens.len() => {
                for tok in &tokens[(i + 1)..] {
                    if pv.len() >= 6 {
                        break;
                    }
                    pv.push((*tok).to_string());
                }
                break;
            }
            _ => {
                i += 1;
            }
        }
    }

    let uci_move = pv.first()?.clone();
    Some(CandidateLine {
        rank: multipv,
        uci_move,
        eval: score,
        pv,
        depth,
    })
}

/// Parses a UCI `info` line for `depth <d>`, `score cp/mate <n>`, and the first move after `pv`.
/// Ignores bound-only lines (`upperbound`/`lowerbound`) and secondary MultiPV lines (`multipv != 1`).
fn parse_info_line_full(line: &str) -> (Option<u16>, Option<EvalScore>, Option<String>) {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut depth = None;
    let mut multipv: u8 = 1;
    let mut score = None;
    let mut pv_move = None;

    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "depth" if i + 1 < tokens.len() => {
                if let Ok(d) = tokens[i + 1].parse::<u16>() {
                    depth = Some(d);
                }
                i += 2;
            }
            "multipv" if i + 1 < tokens.len() => {
                if let Ok(m) = tokens[i + 1].parse::<u8>() {
                    multipv = m;
                }
                i += 2;
            }
            "upperbound" | "lowerbound" => {
                return (None, None, None);
            }
            "score" if i + 2 < tokens.len() => {
                match tokens[i + 1] {
                    "cp" => {
                        if let Ok(cp) = tokens[i + 2].parse::<i32>() {
                            score = Some(EvalScore::Centipawns(cp));
                        }
                    }
                    "mate" => {
                        if let Ok(m) = tokens[i + 2].parse::<i32>() {
                            score = Some(EvalScore::Mate(m));
                        }
                    }
                    _ => {}
                }
                i += 3;
            }
            "pv" if i + 1 < tokens.len() => {
                pv_move = Some(tokens[i + 1].to_string());
                break;
            }
            _ => {
                i += 1;
            }
        }
    }

    if multipv != 1 {
        return (None, None, None);
    }

    (depth, score, pv_move)
}

/// Parses a UCI `info` line for `score cp <n>` / `score mate <n>` and the first move after `pv`.
#[cfg(test)]
fn parse_info_line(line: &str) -> (Option<EvalScore>, Option<String>) {
    let (_, score, pv) = parse_info_line_full(line);
    (score, pv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires the bundled Stockfish executable"]
    fn bundled_engine_handles_terminal_positions_and_recovers() {
        let mut sf = StockfishEngine::spawn().unwrap();
        sf.init_uci().unwrap();
        let mate = "7k/6Q1/5K2/8/8/8/8/8 b - - 0 1";
        let result = sf.analyze_fen_depth(mate, 4).unwrap();
        assert_eq!(result.best_move, "(none)");
        assert_eq!(result.evaluation, Some(EvalScore::Mate(0)));
        assert!(sf.analyze_multipv_depth(mate, 4, 3).unwrap().is_empty());
        let start = "rnbqkbnr/pppppppp/8/8/8/8/PPPPPPPP/RNBQKBNR w KQkq - 0 1";
        let candidates = sf.analyze_multipv_depth(start, 6, 3).unwrap();
        assert_eq!(candidates.len(), 3);
        assert!(candidates.iter().all(|c| c.eval.is_some() && c.pv.first() == Some(&c.uci_move)));
    }

    #[test]
    fn test_clamp_elo() {
        assert_eq!(clamp_elo(800), 1320);
        assert_eq!(clamp_elo(1500), 1500);
        assert_eq!(clamp_elo(3500), 3190);
    }

    #[test]
    fn test_parse_info_line_cp() {
        let line = "info depth 14 seldepth 19 multipv 1 score cp 32 nodes 45123 nps 902460 time 50 pv e2e4 e7e5 g1f3";
        let (score, pv) = parse_info_line(line);
        assert_eq!(score, Some(EvalScore::Centipawns(32)));
        assert_eq!(pv.as_deref(), Some("e2e4"));
    }

    #[test]
    fn test_parse_info_line_mate() {
        let line = "info depth 18 score mate 3 pv d1h5 g7g6 h5e5";
        let (score, pv) = parse_info_line(line);
        assert_eq!(score, Some(EvalScore::Mate(3)));
        assert_eq!(pv.as_deref(), Some("d1h5"));
    }

    #[test]
    fn test_parse_info_line_ignores_multipv_2_and_bounds() {
        let mpv2 = "info depth 12 multipv 2 score cp -15 pv d2d4 d7d5";
        assert_eq!(parse_info_line_full(mpv2), (None, None, None));

        let bound = "info depth 12 multipv 1 score cp 40 lowerbound nodes 1234 pv e2e4";
        assert_eq!(parse_info_line_full(bound), (None, None, None));

        let mpv1 = "info depth 12 multipv 1 score cp 30 pv e2e4 e7e5";
        assert_eq!(
            parse_info_line_full(mpv1),
            (Some(12), Some(EvalScore::Centipawns(30)), Some("e2e4".to_string()))
        );
    }

    #[test]
    fn test_parse_info_line_multipv() {
        let mpv2 = "info depth 14 multipv 2 score cp -18 pv d2d4 d7d5 c2c4 e7e6";
        let cand = parse_info_line_multipv(mpv2).expect("valid multipv 2");
        assert_eq!(cand.rank, 2);
        assert_eq!(cand.depth, 14);
        assert_eq!(cand.uci_move, "d2d4");
        assert_eq!(cand.eval, Some(EvalScore::Centipawns(-18)));
        assert_eq!(cand.pv, vec!["d2d4", "d7d5", "c2c4", "e7e6"]);

        let bound = "info depth 14 multipv 1 score cp 40 upperbound pv e2e4";
        assert!(parse_info_line_multipv(bound).is_none());
    }

    #[test]
    fn test_engine_position_uci_commands() {
        assert_eq!(
            EnginePosition::StartposMoves(vec![]).to_uci_command().unwrap(),
            "position startpos"
        );
        assert_eq!(
            EnginePosition::StartposMoves(vec!["e2e4".into(), "e7e5".into()])
                .to_uci_command()
                .unwrap(),
            "position startpos moves e2e4 e7e5"
        );
        assert_eq!(
            EnginePosition::Fen("8/8/8/8/8/8/4K3/4k3 w - - 0 1".into())
                .to_uci_command()
                .unwrap(),
            "position fen 8/8/8/8/8/8/4K3/4k3 w - - 0 1"
        );
        assert!(EnginePosition::StartposMoves(vec!["bad move".into()]).to_uci_command().is_err());
    }
}
