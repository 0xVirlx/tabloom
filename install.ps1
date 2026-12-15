# Installs tabloom on Windows: builds it, puts the binary in %LOCALAPPDATA%\tabloom, adds it to PATH and
# registers the native messaging host for Brave, Chrome, Chromium and Edge. Idempotent.
#
#   .\install.ps1                      # build and install; asks which agent to wire up
#   .\install.ps1 -Agent claude        # also writes that agent's MCP entry
#   .\install.ps1 -Agent none          # no agent
#   .\install.ps1 -SkipBuild           # do not rebuild, just reinstall the binary that already exists
#
# If the relay is running, the .exe in use cannot be overwritten: it is moved aside, the new one
# takes its place, and the relay's next start already uses the new one.
[CmdletBinding()]
param(
    [string]$Agent,
    [switch]$SkipBuild
)

$ErrorActionPreference = 'Stop'

$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
# %LOCALAPPDATA% is where Windows keeps this user's data; without it, the usual path.
$Local = if ($env:LOCALAPPDATA) { $env:LOCALAPPDATA } else { Join-Path $env:USERPROFILE 'AppData\Local' }
$Dir = Join-Path $Local 'tabloom'
$Target = Join-Path $Dir 'tabloom.exe'

function Step([string]$Text) {
    Write-Host ''
    Write-Host $Text -ForegroundColor Cyan
}
function Say([string]$Text) {
    Write-Host "  $Text" -ForegroundColor DarkGray
}
function Warn([string]$Text) {
    Write-Host "! $Text" -ForegroundColor Yellow
}

function Add-ToUserPath([string]$Folder) {
    $current = [Environment]::GetEnvironmentVariable('Path', 'User')
    if (($current -split ';') -notcontains $Folder) {
        $joined = if ($current) { "$current;$Folder" } else { $Folder }
        [Environment]::SetEnvironmentVariable('Path', $joined, 'User')
        Say "user PATH: added $Folder"
    }
    if (($env:Path -split ';') -notcontains $Folder) {
        $env:Path = "$Folder;$env:Path"
    }
}

Step 'checking the environment'
$cargo = Get-Command cargo -ErrorAction SilentlyContinue
if (-not $cargo) {
    Warn 'cargo is missing: install Rust from https://rustup.rs and run this script again'
    exit 1
}
Say (& cargo --version)
Say "destination: $Target"

if (-not $SkipBuild) {
    Step 'building the workspace (a couple of minutes the first time)'
    Push-Location $Root
    try {
        & cargo build --release --workspace
        if ($LASTEXITCODE -ne 0) { throw "cargo build failed with code $LASTEXITCODE" }
    }
    finally {
        Pop-Location
    }
}

$built = Join-Path $Root 'target\release\tabloom.exe'
if (-not (Test-Path $built)) {
    Warn "cannot find $built; drop -SkipBuild or build first with 'cargo build --release --workspace'"
    exit 1
}

Step "installing the binary into $Dir"
New-Item -ItemType Directory -Force -Path $Dir | Out-Null
$staged = Join-Path $Dir 'tabloom.exe.new'
Copy-Item -LiteralPath $built -Destination $staged -Force
if (Test-Path $Target) {
    # A running tabloom.exe can be renamed but not overwritten: move it aside and let the new one take its place.
    $aside = Join-Path $Dir 'tabloom.exe.old'
    Remove-Item -LiteralPath $aside -Force -ErrorAction SilentlyContinue
    try { Move-Item -LiteralPath $Target -Destination $aside -Force -ErrorAction Stop } catch {
        Warn "could not move the running tabloom.exe aside ($($_.Exception.Message)); trying anyway"
    }
}
Move-Item -LiteralPath $staged -Destination $Target -Force
# The old one may still be held by a live relay: it goes on the next install.
Remove-Item -LiteralPath (Join-Path $Dir 'tabloom.exe.old') -Force -ErrorAction SilentlyContinue
Say (& $Target --version)
Add-ToUserPath $Dir

if (-not $Agent -and [Environment]::UserInteractive) {
    $answer = Read-Host '  which agent should I wire the MCP into? [hermes/claude/codex/opencode, enter = none]'
    if ($answer) { $Agent = $answer.Trim() }
}

Step 'registering the native messaging host'
# This is what makes loading the extension enough: it asks the native host for a token and the relay
# that is already running accepts it on the next connection, with no pairing code.
& $Target install --native-host
if ($LASTEXITCODE -ne 0) {
    Warn "could not register the native host; the 'tabloom pair' code is always available"
}

if ($Agent -and $Agent -ne 'none') {
    Step "wiring the MCP into $Agent"
    & $Target install --agent $Agent --no-open --no-wait
    if ($LASTEXITCODE -ne 0) {
        Warn "'tabloom install --agent $Agent' failed; do it by hand: tabloom install --agent $Agent"
    }
    else {
        Say "MCP entry written for $Agent"
    }
}

Step 'loading the extension'
$Extension = Join-Path $Root 'extension'
Write-Host @"
  1. Open  brave://extensions  (or chrome://extensions, or edge://extensions)
  2. Turn on developer mode (top right)
  3. "Load unpacked" and pick:

       $Extension

  4. That is all: the extension asks the native host for its token ($Dir\io.github.0xvirlx.tabloom.json)
     and pairs itself with the relay. If you already had it loaded, reload it (↻).
"@

Step 'done'
Write-Host @"
  Tell your agent: "configure tabloom and check that it works".
  A quick try from PowerShell (open a new window so PATH is picked up):

    tabloom navigate https://example.com
    tabloom snapshot <the tab it returns>

  If the browser does not show up: tabloom status, tabloom pair, or read the relay log at
  $env:USERPROFILE\.local\state\tabloom\logs\relay.log
"@
