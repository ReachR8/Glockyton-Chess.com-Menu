# Glockyton External Chess.com

External Rust chess overlay using Stockfish UCI and screen capture (`eframe`/`egui` + `xcap`).

## Setup

1. Install [Rust](https://rustup.rs/).
2. Place the Windows Stockfish binary at `assets/stockfish/stockfish.exe` ([stockfishchess.org](https://stockfishchess.org/download/)).
3. Build and run:
   ```powershell
   cargo run --release
   ```

## Controls

- **Auto Detect**: Automatically find the 8x8 chessboard on screen.
- **Snip Board**: Manually drag a box around the 8x8 board on screen.
- **Capture Templates**: Capture piece templates from the starting position if using a custom theme.
- **Start / Stop**: Toggle live board tracking and the move arrow overlay.
