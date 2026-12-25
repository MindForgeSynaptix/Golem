# Spustí, vypne nebo aktualizuje Golema: okno aplikace (démona si pustí samo) a démona s modely.
# Na dvojklik: "Start Golem.cmd", "Stop Golem.cmd" a "Update Golem.cmd" v kořeni projektu.
param([Parameter(Mandatory)][ValidateSet('start', 'stop', 'update')][string]$Action)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$bin = Join-Path $root 'target\release'
$daemon = Join-Path $bin 'golem-daemon.exe'
$golem = Join-Path $bin 'golem.exe'
$voice = Join-Path $root 'target\voice\release\golem-voice.exe'
$window = Join-Path $root 'apps\desktop\src-tauri\target\release\golem-desktop.exe'

# jazyk podle nastavení Golema ([app] language)
$english = $false
foreach ($f in 'config\golem.toml', 'config\local.toml') {
    $f = Join-Path $root $f
    if ((Test-Path $f) -and ([IO.File]::ReadAllText($f) -match '(?m)^\s*language\s*=\s*"(\w+)"')) { $english = $Matches[1] -eq 'en' }
}
function Get-Text([string]$Czech, [string]$English) { if ($script:english) { $English } else { $Czech } }

# jen programy z téhle složky, ne jiná kopie Golema
function Get-Own([string]$Path) {
    $name = [IO.Path]::GetFileNameWithoutExtension($Path)
    @(Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Path })
}

function Stop-WithMessage([string]$Text) {
    Write-Host $Text -ForegroundColor Yellow
    Read-Host (Get-Text 'Zavři klávesou Enter' 'Press Enter to close') | Out-Null
    exit 1
}

function Start-Golem {
    if (-not (Test-Path $daemon)) { Stop-WithMessage (Get-Text 'Golem není sestavený. Spusť ve složce projektu: cargo build --release' 'Golem is not built. Run this in the project folder: cargo build --release') }
    if (-not (Test-Path $window)) { Stop-WithMessage (Get-Text 'Okno není sestavené, postup je v README (Desktopová aplikace). Bez okna spusť target\release\golem-daemon.exe.' 'The app window is not built, see README. To run without it, start target\release\golem-daemon.exe.') }
    # aplikace si démona spustí sama; když už běží, jen ukáže okno
    Start-Process $window -WorkingDirectory $root
}

# Když agent pracuje a uživatel ho nechce přerušit, skript tady skončí.
function Stop-Golem {
    Write-Host (Get-Text 'Vypínám Golema...' 'Stopping Golem...')
    if (Test-Path $golem) {
        & $golem stop
        if ($LASTEXITCODE -eq 3) {
            if ((Read-Host (Get-Text 'Přerušit práci a vypnout? (a/n)' 'Interrupt the work and stop? (y/n)')) -notmatch '^[aAyY]') { exit 0 }
            & $golem stop --force
        }
        if ($LASTEXITCODE -ne 0) { Stop-WithMessage (Get-Text 'Golem se nepodařilo vypnout.' 'Golem could not be stopped.') }
    }
    # okno může být schované u hodin, ukončit ho musí aplikace sama
    foreach ($w in Get-Own $window) {
        Start-Process $window -ArgumentList '--quit'
        if (-not $w.WaitForExit(60000)) { Stop-Process -Id $w.Id -Force }
    }
}

# Spustí program ve složce $In a při chybě skončí výjimkou.
function Invoke-Step([string]$In, [string]$Program, [string[]]$Arguments) {
    Write-Host "> $Program $($Arguments -join ' ')" -ForegroundColor DarkGray
    Push-Location $In
    try { & $Program @Arguments } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { throw "$Program $($Arguments -join ' ') ($LASTEXITCODE)" }
}

function Update-Golem {
    if (-not (Test-Path (Join-Path $root '.git'))) {
        Stop-WithMessage (Get-Text 'Tahle složka není z gitu. Golema z instalátoru aktualizuješ v aplikaci: Nastavení, Obecné.' 'This folder is not a git clone. If you used the installer, update Golem in the app: Settings, General.')
    }
    $cargo = Join-Path $env:USERPROFILE '.cargo\bin'
    if (Test-Path $cargo) { $env:PATH = "$cargo;$env:PATH" }
    foreach ($p in 'git', 'cargo', 'npm.cmd') {
        if (-not (Get-Command $p -ErrorAction SilentlyContinue)) { Stop-WithMessage ((Get-Text 'Chybí program {0}, bez něj se nová verze nesestaví (README, Instalace).' '{0} is missing; the new version cannot be built without it (see README).') -f $p) }
    }
    $branch = & git -C $root rev-parse --abbrev-ref HEAD
    if ($branch -ne 'main') { Stop-WithMessage ((Get-Text 'Složka je ve větvi {0}. Aktualizace jde jen ve větvi main.' 'This folder is on branch {0}. Updating works only on branch main.') -f $branch) }

    Write-Host (Get-Text 'Hledám novou verzi...' 'Checking for a new version...')
    & git -C $root fetch --quiet origin main
    if ($LASTEXITCODE -ne 0) { Stop-WithMessage (Get-Text 'GitHub neodpovídá. Zkontroluj připojení a zkus to znovu.' 'GitHub is not responding. Check your connection and try again.') }
    $old = & git -C $root rev-parse HEAD
    $new = & git -C $root rev-parse origin/main
    $behind = [int](& git -C $root rev-list --count "$old..$new")
    if ($behind -eq 0) {
        Write-Host (Get-Text 'Máš nejnovější verzi.' 'You have the latest version.') -ForegroundColor Green
        Start-Sleep -Seconds 4
        return
    }
    Write-Host ((Get-Text 'Nových změn: {0}' 'New changes: {0}') -f $behind)
    & git -C $root --no-pager log --format='  %s' -15 "$old..$new"

    Stop-Golem
    # vlastní úpravy zůstanou; kdyby se s novou verzí křížily, git nic nezmění a řekne, které soubory to jsou
    & git -C $root merge --ff-only $new
    if ($LASTEXITCODE -ne 0) {
        Start-Golem
        Stop-WithMessage (Get-Text 'Nová verze mění soubory, které máš upravené i ty. Ulož si je (git commit nebo git stash) a zkus to znovu. Nic se nezměnilo.' 'The new version changes files you have edited too. Save them (git commit or git stash) and try again. Nothing was changed.')
    }

    # staré programy stranou, ať se při chybě dá vrátit celá verze
    $keep = Join-Path $root 'data\update\previous'
    New-Item -ItemType Directory -Force $keep | Out-Null
    $programs = @('golem', 'golem-daemon', 'golem-doc', 'golem-screen' | ForEach-Object { Join-Path $bin "$_.exe" }) + $voice + $window | Where-Object { Test-Path $_ }
    foreach ($p in $programs) { Copy-Item $p $keep -Force }
    try {
        Write-Host (Get-Text 'Sestavuju novou verzi. Trvá to několik minut, okno nech otevřené.' 'Building the new version. It takes several minutes; keep this window open.')
        Invoke-Step $root 'cargo' @('build', '--release', '--locked')
        if (Test-Path $voice) { Invoke-Step $root 'python' @('scripts\build_voice.py') }
        $desktop = Join-Path $root 'apps\desktop'
        Invoke-Step $desktop 'npm.cmd' @('ci', '--no-audit', '--no-fund')
        Invoke-Step $desktop 'npm.cmd' @('run', 'tauri', '--', 'build', '--no-bundle')
    }
    catch {
        $why = "$_"
        foreach ($p in $programs) { Copy-Item (Join-Path $keep (Split-Path $p -Leaf)) $p -Force }
        # --keep: vlastní úpravy nechá být
        & git -C $root reset --quiet --keep $old
        Start-Golem
        Stop-WithMessage ((Get-Text 'Sestavení se nepovedlo: {0}. Vrátil jsem původní verzi.' 'The build failed: {0}. The previous version is back.') -f $why)
    }
    # výsledek poslední kontroly už neplatí
    Remove-Item (Join-Path $root 'data\update.json') -ErrorAction SilentlyContinue
    # nová verze může chtít novější llama.cpp; stáhne se, jen když chybí a místní modely se používají
    if (Test-Path (Join-Path $root 'model\bin\llamacpp')) {
        & $golem models install llama
        if ($LASTEXITCODE -ne 0) { Write-Host (Get-Text 'llama.cpp se nepodařilo stáhnout, dokonči to v Nastavení, Lokální modely.' 'llama.cpp could not be downloaded; finish it in Settings, Local models.') -ForegroundColor Yellow }
    }
    Write-Host (Get-Text 'Hotovo, Golem je aktuální.' 'Done, Golem is up to date.') -ForegroundColor Green
    Start-Golem
    Start-Sleep -Seconds 4
}

switch ($Action) {
    'start' { Start-Golem }
    'stop' { Stop-Golem }
    'update' { Update-Golem }
}
