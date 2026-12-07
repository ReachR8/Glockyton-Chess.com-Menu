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

$engineRs = Get-Content -Raw (Join-Path $repoRoot "src\engine.rs")
if ($engineRs -notmatch 'EXPECTED_STOCKFISH_EXE_SHA256:\s*&str\s*=\s*"([0-9a-fA-F]{64})"') {
    throw "Could not read EXPECTED_STOCKFISH_EXE_SHA256 from src\engine.rs"
}
$expectedHash = $matches[1].ToLowerInvariant()
$actualHash = (Get-FileHash -Algorithm SHA256 $stockfishSrc).Hash.ToLowerInvariant()
if ($actualHash -ne $expectedHash) {
    throw "stockfish.exe SHA-256 mismatch! Expected $expectedHash, got $actualHash"
}

Write-Host "Building release binary..."
$buildLines = & $cargo build --release --message-format=json-render-diagnostics
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release failed with exit code $LASTEXITCODE"
}

$exeSrc = $null
foreach ($line in $buildLines) {
    if ($line -is [string] -and $line.StartsWith("{")) {
        $msg = $line | ConvertFrom-Json -ErrorAction SilentlyContinue
        if ($msg -and $msg.reason -eq "compiler-artifact" -and $msg.target.name -eq "stockfish-uci" -and $msg.executable) {
            $exeSrc = $msg.executable
        }
    }
}
if (-not $exeSrc -or -not (Test-Path $exeSrc)) {
    throw "Release binary reported by Cargo was not found: $exeSrc"
}

$distDir = Join-Path $repoRoot "dist"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null
$stageDir = Join-Path $distDir ("_stage_" + [guid]::NewGuid().ToString("N").Substring(0, 8))

$bundleName = "Glockyton-External-Chess"
$webBundleName = "Glockyton-External-Chess-Web"
$zipName = "Glockyton-External-Chess-Windows-x64.zip"
$webZipName = "Glockyton-External-Chess-Web.zip"

$stageBundleDir = Join-Path $stageDir $bundleName
$stageWebBundleDir = Join-Path $stageDir $webBundleName
$stageZipPath = Join-Path $stageDir $zipName
$stageWebZipPath = Join-Path $stageDir $webZipName

try {
    $stageStockfishDir = Join-Path $stageBundleDir "assets\stockfish"
    New-Item -ItemType Directory -Force -Path $stageStockfishDir | Out-Null

    Copy-Item -Force $exeSrc (Join-Path $stageBundleDir "Glockyton-External-Chess.exe")
    Copy-Item -Force $stockfishSrc (Join-Path $stageStockfishDir "stockfish.exe")

    $readmeContent = @"
Glockyton External Chess.com
===========================

How to run:
1. Extract the entire ZIP folder before launching (do not run directly from inside the ZIP preview).
2. Register an account with your 16-digit key at https://glockyton.cc/register and activate your key at https://glockyton.cc/dashboard.
3. Double-click Glockyton-External-Chess.exe and sign in with your glockyton.cc username and password.
4. On first launch of the web edition, the verified Stockfish engine will download automatically.
5. Click "Auto Detect" (Paid) or "Snip Board", select White or Black, and click "Start".
"@
    Set-Content -Path (Join-Path $stageBundleDir "README.txt") -Value $readmeContent -Encoding UTF8

    # Lightweight web bundle (all visual assets encrypted inside exe; verified Stockfish auto-downloads on first launch)
    New-Item -ItemType Directory -Force -Path $stageWebBundleDir | Out-Null
    Copy-Item -Force $exeSrc (Join-Path $stageWebBundleDir "Glockyton-External-Chess.exe")
    Set-Content -Path (Join-Path $stageWebBundleDir "README.txt") -Value $readmeContent -Encoding UTF8

    Compress-Archive -Path $stageBundleDir -DestinationPath $stageZipPath -Force
    Compress-Archive -Path $stageWebBundleDir -DestinationPath $stageWebZipPath -Force

    Add-Type -AssemblyName System.IO.Compression.FileSystem
    foreach ($check in @(
        @{ Path = $stageZipPath; Expected = @("$bundleName/Glockyton-External-Chess.exe", "$bundleName/assets/stockfish/stockfish.exe", "$bundleName/README.txt") },
        @{ Path = $stageWebZipPath; Expected = @("$webBundleName/Glockyton-External-Chess.exe", "$webBundleName/README.txt") }
    )) {
        $archive = [System.IO.Compression.ZipFile]::OpenRead($check.Path)
        try {
            $entryNames = $archive.Entries | ForEach-Object { $_.FullName -replace '\\', '/' }
            foreach ($req in $check.Expected) {
                $match = $archive.Entries | Where-Object { ($_.FullName -replace '\\', '/') -eq $req } | Select-Object -First 1
                if (-not $match -or $match.Length -le 0) {
                    throw "Verified archive $($check.Path) missing or empty entry: $req"
                }
            }
        } finally {
            $archive.Dispose()
        }
    }

    $bundleDir = Join-Path $distDir $bundleName
    $webBundleDir = Join-Path $distDir $webBundleName
    $zipPath = Join-Path $distDir $zipName
    $webZipPath = Join-Path $distDir $webZipName

    foreach ($p in @($bundleDir, $webBundleDir, $zipPath, $webZipPath)) {
        if (Test-Path $p) {
            Remove-Item -Recurse -Force $p
        }
    }

    Move-Item -Force $stageBundleDir $bundleDir
    Move-Item -Force $stageWebBundleDir $webBundleDir
    Move-Item -Force $stageZipPath $zipPath
    Move-Item -Force $stageWebZipPath $webZipPath
} finally {
    if (Test-Path $stageDir) {
        Remove-Item -Recurse -Force $stageDir -ErrorAction SilentlyContinue
    }
}

$zipSizeMb = [math]::Round((Get-Item $zipPath).Length / 1MB, 2)
$webSizeMb = [math]::Round((Get-Item $webZipPath).Length / 1MB, 2)
Write-Host "Built binary:     $exeSrc"
Write-Host "Packaged offline: $zipPath ($zipSizeMb MB)"
Write-Host "Packaged web:     $webZipPath ($webSizeMb MB)"
