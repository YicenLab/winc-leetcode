$ErrorActionPreference = "Stop"
$ProjectDir = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $ProjectDir

$Cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $Cargo) {
    $CargoPath = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
    if (Test-Path $CargoPath) {
        $env:PATH = "$(Join-Path $env:USERPROFILE '.cargo\bin');$env:PATH"
    } else {
        throw "cargo not found. Please install Rust via https://rustup.rs"
    }
}

Write-Host "[1/4] Running unit tests..." -ForegroundColor Cyan
cargo test
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[2/4] Building release binary..." -ForegroundColor Cyan
cargo build --release
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$PluginDir = Join-Path $ProjectDir "plugins\leetcode"
$BinDir = Join-Path $PluginDir ".winc-bin"
$DestExe = Join-Path $BinDir "winc-leetcode.exe"
Write-Host "[3/4] Deploying binary to plugins/leetcode/.winc-bin/winc-leetcode.exe..." -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

# Stop only the running winc-leetcode plugin process so the binary can be replaced cleanly.
$Running = Get-Process -Name "winc-leetcode" -ErrorAction SilentlyContinue
if ($Running) {
    Write-Host "Stopping running winc-leetcode plugin process before updating binary..." -ForegroundColor Yellow
    $Running | Stop-Process -Force -ErrorAction SilentlyContinue
    Start-Sleep -Milliseconds 300
}

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $ProjectDir "target" }
Copy-Item -Force (Join-Path $TargetDir "release\winc-leetcode.exe") $DestExe

$WincExe = $null
if ($env:WINC_EXE -and (Test-Path -LiteralPath $env:WINC_EXE)) {
    $WincExe = $env:WINC_EXE
} else {
    $WincCmd = Get-Command winc -ErrorAction SilentlyContinue
    if ($WincCmd) {
        $WincExe = $WincCmd.Source
    }
}

if ($WincExe) {
    Write-Host "[4/4] Validating plugin with Winc CLI..." -ForegroundColor Cyan
    & $WincExe plugin check $PluginDir 2>&1 | Out-String | Write-Host
} else {
    Write-Host "[4/4] Skipped winc plugin check (add winc to PATH or set WINC_EXE to enable)" -ForegroundColor Yellow
}

Write-Host "Build complete: $DestExe" -ForegroundColor Green
