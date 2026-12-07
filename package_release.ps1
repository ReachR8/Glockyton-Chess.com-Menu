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
$webBundleDir = Join-Path $distDir "Glockyton-External-Chess-Web"
$zipPath = Join-Path $distDir "Glockyton-External-Chess-Windows-x64.zip"
$webZipPath = Join-Path $distDir "Glockyton-External-Chess-Web.zip"

foreach ($p in @($bundleDir, $webBundleDir, $zipPath, $webZipPath)) {
    if (Test-Path $p) {
        Remove-Item -Recurse -Force $p
    }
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
3. Register an account with your 16-digit key at https://glockyton.cc/register and activate your key at https://glockyton.cc/dashboard.
4. Double-click Glockyton-External-Chess.exe and sign in with your glockyton.cc username and password.
5. Click "Auto Detect" (Paid) or "Snip Board", select White or Black, and click "Start".
"@
Set-Content -Path (Join-Path $bundleDir "README.txt") -Value $readmeContent -Encoding UTF8

# Lightweight web bundle (auto-downloads Stockfish on first launch)
$webTemplatesDir = Join-Path $webBundleDir "assets\templates"
New-Item -ItemType Directory -Force -Path $webTemplatesDir | Out-Null
Copy-Item -Force $exeSrc (Join-Path $webBundleDir "Glockyton-External-Chess.exe")
Copy-Item -Force (Join-Path $templatesSrc "*.png") $webTemplatesDir
Set-Content -Path (Join-Path $webBundleDir "README.txt") -Value $readmeContent -Encoding UTF8

Compress-Archive -Path $bundleDir -DestinationPath $zipPath -Force
Compress-Archive -Path $webBundleDir -DestinationPath $webZipPath -Force

$zipSizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 2)
$webSizeMb = [math]::Round((Get-Item $webZipPath).Length / 1MB, 2)
Write-Host "Packaged offline: $zipPath ($zipSizeMb MB)"
Write-Host "Packaged web:     $webZipPath ($webSizeMb MB)"
