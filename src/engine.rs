use sha2::{Digest, Sha256};
use std::fmt;
use std::fs;
use std::io::{self, BufRead, BufReader, Cursor, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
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

    let tmp_dest = dest.with_extension("exe.tmp");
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
            let mut out = fs::File::create(&tmp_dest)
                .map_err(|e| format!("Failed creating stockfish.exe: {e}"))?;
            io::copy(&mut entry, &mut out)
                .map_err(|e| format!("Failed extracting stockfish.exe: {e}"))?;
            out.flush()
                .map_err(|e| format!("Failed flushing stockfish.exe: {e}"))?;
            extracted = true;
            break;
        }
    }

    if !extracted {
        let _ = fs::remove_file(&tmp_dest);
        return Err("Stockfish executable not found in release archive.".to_string());
    }

    let exe_sha = sha256_file_hex(&tmp_dest)
        .map_err(|e| format!("Failed verifying extracted stockfish.exe: {e}"))?;
    if exe_sha != EXPECTED_STOCKFISH_EXE_SHA256 {
        let _ = fs::remove_file(&tmp_dest);
        return Err("Extracted Stockfish binary failed SHA-256 verification.".to_string());
    }

    if dest.exists() {
        let _ = fs::remove_file(&dest);
    }
    fs::rename(&tmp_dest, &dest).map_err(|e| format!("Failed installing stockfish.exe: {e}"))?;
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
}

/// Wrapper around a local Stockfish UCI child process.
pub struct StockfishEngine {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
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

        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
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

    /// Reads lines from Stockfish stdout until a line equals `expected` (trimmed).
    fn wait_for(&mut self, expected: &str) -> io::Result<()> {
        let mut line = String::new();
        loop {
            line.clear();
            let bytes = self.stdout.read_line(&mut line)?;
            if bytes == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("Stockfish exited before sending '{}'", expected),
                ));
            }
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
            .map(|n| n.get())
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
        Ok(clamped)
    }

    pub fn set_limit_strength(&mut self, enabled: bool) -> io::Result<()> {
        let val = if enabled { "true" } else { "false" };
        self.send_command(&format!("setoption name UCI_LimitStrength value {}", val))?;
        self.send_command("isready")?;
        self.wait_for("readyok")
    }

    pub fn analyze_fen(&mut self, fen: &str) -> io::Result<AnalysisResult> {
        self.analyze_with_go(fen, "go movetime 500", None, |_, _, _| {})
    }

    #[allow(dead_code)]
    pub fn analyze_fen_movetime(&mut self, fen: &str, movetime_ms: u64) -> io::Result<AnalysisResult> {
        self.analyze_with_go(
            fen,
            &format!("go movetime {}", movetime_ms.max(10)),
            None,
            |_, _, _| {},
        )
    }

    pub fn analyze_fen_movetime_streaming<F>(
        &mut self,
        fen: &str,
        movetime_ms: u64,
        stop_flag: Option<&AtomicBool>,
        on_pv: F,
    ) -> io::Result<AnalysisResult>
    where
        F: FnMut(u8, &str, Option<EvalScore>),
    {
        self.analyze_with_go(
            fen,
            &format!("go movetime {}", movetime_ms.max(10)),
            stop_flag,
            on_pv,
        )
    }

    pub fn analyze_fen_depth(&mut self, fen: &str, depth: u8) -> io::Result<AnalysisResult> {
        self.analyze_with_go(fen, &format!("go depth {}", depth), None, |_, _, _| {})
    }

    fn analyze_with_go<F>(
        &mut self,
        fen: &str,
        go_cmd: &str,
        stop_flag: Option<&AtomicBool>,
        mut on_pv: F,
    ) -> io::Result<AnalysisResult>
    where
        F: FnMut(u8, &str, Option<EvalScore>),
    {
        if fen.len() > 128 || !fen.is_ascii() || fen.bytes().any(|b| b < 0x20) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid FEN string",
            ));
        }
        self.send_command(&format!("position fen {}", fen))?;
        self.send_command(go_cmd)?;

        let mut evaluation: Option<EvalScore> = None;
        let mut top_candidate_move: Option<String> = None;
        let mut line = String::new();
        let mut sent_stop = false;

        loop {
            if !sent_stop && stop_flag.is_some_and(|f| f.load(Ordering::Relaxed)) {
                let _ = self.send_command("stop");
                sent_stop = true;
            }

            line.clear();
            let bytes = self.stdout.read_line(&mut line)?;
            if bytes == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Stockfish exited before returning bestmove",
                ));
            }

            let trimmed = line.trim();
            if trimmed.starts_with("info ") {
                let (depth, score, pv_move) = parse_info_line_full(trimmed);
                if score.is_some() {
                    evaluation = score;
                }
                if let Some(ref pv) = pv_move {
                    if let Some(d) = depth {
                        on_pv(d, pv, evaluation);
                    }
                    top_candidate_move = pv_move;
                }
            } else if let Some(rest) = trimmed.strip_prefix("bestmove ") {
                let best_move = rest
                    .split_whitespace()
                    .next()
                    .unwrap_or("(none)")
                    .to_string();

                return Ok(AnalysisResult {
                    best_move,
                    evaluation,
                    top_candidate_move,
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

/// Parses a UCI `info` line for `depth <d>`, `score cp/mate <n>`, and the first move after `pv`.
/// Ignores bound-only lines (`upperbound`/`lowerbound`) and secondary MultiPV lines (`multipv != 1`).
fn parse_info_line_full(line: &str) -> (Option<u8>, Option<EvalScore>, Option<String>) {
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let mut depth = None;
    let mut multipv: u8 = 1;
    let mut score = None;
    let mut pv_move = None;

    let mut i = 0;
    while i < tokens.len() {
        match tokens[i] {
            "depth" if i + 1 < tokens.len() => {
                if let Ok(d) = tokens[i + 1].parse::<u8>() {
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
}
