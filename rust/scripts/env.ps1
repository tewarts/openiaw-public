# Sets up this PowerShell window to build OpenIAW: the Rust toolchain in %USERPROFILE%\dev-tools, and the
# dlltool shim (tools/bin) that the windows-gnu toolchain needs for Slint. Run it with:  . .\scripts\env.ps1
$tools = Join-Path $env:USERPROFILE "dev-tools"
$env:RUSTUP_HOME = Join-Path $tools "rustup"
$env:CARGO_HOME = Join-Path $tools "cargo"
$rust = Split-Path -Parent $PSScriptRoot
$bin = Join-Path $rust "tools\bin"
$env:PATH = "$bin;$(Join-Path $env:CARGO_HOME 'bin');$env:PATH"
if (-not (Test-Path (Join-Path $bin "dlltool.exe"))) {
    New-Item -ItemType Directory -Force $bin | Out-Null
    rustc -O (Join-Path $rust "tools\dlltool-shim\main.rs") -o (Join-Path $bin "dlltool.exe")
    Copy-Item (Join-Path $bin "dlltool.exe") (Join-Path $bin "as.exe")
}
Write-Host "Ready: cargo run -p openiaw (from $rust)"
