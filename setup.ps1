# Sets up everything needed to develop endlaser (Windows).
# Run: powershell -ExecutionPolicy Bypass -File setup.ps1
# Running it again does no harm. On a Mac: setup.sh
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

function Missing($command) { -not (Get-Command $command -ErrorAction SilentlyContinue) }
function Assert-Ok($what) { if ($LASTEXITCODE -ne 0) { Write-Host "Failed: $what (code $LASTEXITCODE)"; exit 1 } }
function Update-Path {
    $env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" +
        [Environment]::GetEnvironmentVariable("Path", "User") + ";$env:USERPROFILE\.cargo\bin"
}

Update-Path
if (Missing winget) {
    Write-Host "winget is missing. Please install 'App Installer' from the Microsoft Store and run this again."
    exit 1
}
$yes = @("--source", "winget", "--accept-source-agreements", "--accept-package-agreements")

if (Missing git) {
    Write-Host "Installing Git ..."
    winget install --id Git.Git -e @yes
    Assert-Ok "Git"
}

# On Windows, Rust needs Microsoft's C++ linker and the Windows SDK.
$vswhere = "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe"
$cpp = $null
if (Test-Path $vswhere) {
    $cpp = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $cpp) {
    Write-Host "Installing Microsoft's C++ tools (several GB)."
    Write-Host "Windows is about to ask for administrator rights: please confirm with Yes."
    $parts = "--passive --wait --norestart" +
        " --add Microsoft.VisualStudio.Component.VC.Tools.x86.x64" +
        " --add Microsoft.VisualStudio.Component.VC.Tools.ARM64" +
        " --add Microsoft.VisualStudio.Component.Windows11SDK.28000"
    winget install --id Microsoft.VisualStudio.Community --force @yes --override $parts
    Assert-Ok "C++ tools"
}

if (Missing cargo) {
    Write-Host "Installing Rust ..."
    winget install --id Rustlang.Rustup -e @yes
    Assert-Ok "Rust"
}
Update-Path

if (Test-Path .git) {
    git config core.hooksPath .githooks
    Write-Host "Check before every commit: switched on."
}

Write-Host "Building endlaser. The first time takes a few minutes ..."
cargo build
Assert-Ok "Build"
Write-Host "Done. Start with: cargo run"
