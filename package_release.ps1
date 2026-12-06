$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $repoRoot

$cargoCmd = Get-Command cargo -ErrorAction SilentlyContinue
if ($cargoCmd) {
    $cargo = $cargoCmd.Source
} else {
    $cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
}
if (-not (Test-Path $cargo)) {
    throw "Cargo executable not found. Install Rust/Cargo or add it to PATH."
}

$stockfishSrc = Join-Path $repoRoot "assets\stockfish\stockfish.exe"
$templatesSrc = Join-Path $repoRoot "assets\templates"
if (-not (Test-Path $stockfishSrc)) {
    throw "Missing $stockfishSrc"
}
if (-not (Test-Path $templatesSrc)) {
    throw "Missing $templatesSrc"
}

Write-Host "Building release binary..."
& $cargo build --release
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release failed with exit code $LASTEXITCODE"
}

$exeSrc = Join-Path $repoRoot "target\release\stockfish-uci.exe"
if (-not (Test-Path $exeSrc)) {
    throw "Release binary not found at $exeSrc"
}

$distDir = Join-Path $repoRoot "dist"
$bundleDir = Join-Path $distDir "Glockyton-External-Chess"
$zipPath = Join-Path $distDir "Glockyton-External-Chess-Windows-x64.zip"

if (Test-Path $bundleDir) {
    Remove-Item -Recurse -Force $bundleDir
}
if (Test-Path $zipPath) {
    Remove-Item -Force $zipPath
}

$bundleStockfishDir = Join-Path $bundleDir "assets\stockfish"
$bundleTemplatesDir = Join-Path $bundleDir "assets\templates"
New-Item -ItemType Directory -Force -Path $bundleStockfishDir | Out-Null
New-Item -ItemType Directory -Force -Path $bundleTemplatesDir | Out-Null

Copy-Item -Force $exeSrc (Join-Path $bundleDir "Glockyton-External-Chess.exe")
Copy-Item -Force $stockfishSrc (Join-Path $bundleStockfishDir "stockfish.exe")
Copy-Item -Force (Join-Path $templatesSrc "*.png") $bundleTemplatesDir

$readmeContent = @"
Glockyton External Chess.com
===========================

How to run:
1. Extract the entire ZIP folder before launching (do not run directly from inside the ZIP preview).
2. Keep the "assets" folder in the same folder as Glockyton-External-Chess.exe.
3. Double-click Glockyton-External-Chess.exe.
4. Click "Auto Detect" (or "Snip Board" to drag a box around your chessboard).
5. Select White or Black and click "Start".
"@
Set-Content -Path (Join-Path $bundleDir "README.txt") -Value $readmeContent -Encoding UTF8

Compress-Archive -Path $bundleDir -DestinationPath $zipPath -Force

$zipSizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 2)
Write-Host "Packaged: $zipPath ($zipSizeMb MB)"
