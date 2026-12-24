# Spustí nebo vypne Golema: okno aplikace (démona si pustí samo) a démona s modely.
# Na dvojklik: "Spustit Golem.cmd" a "Vypnout Golem.cmd" v kořeni projektu.
param([Parameter(Mandatory)][ValidateSet('start', 'stop')][string]$Action)

$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot
$bin = Join-Path $root 'target\release'
$daemon = Join-Path $bin 'golem-daemon.exe'
$golem = Join-Path $bin 'golem.exe'
$window = Join-Path $root 'apps\desktop\src-tauri\target\release\golem-desktop.exe'

# jen programy z téhle složky, ne jiná kopie Golema
function Get-Own([string]$Path) {
    $name = [IO.Path]::GetFileNameWithoutExtension($Path)
    @(Get-Process $name -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $Path })
}

function Stop-WithMessage([string]$Text) {
    Write-Host $Text -ForegroundColor Yellow
    Read-Host 'Zavři klávesou Enter' | Out-Null
    exit 1
}

if ($Action -eq 'start') {
    if (-not (Test-Path $daemon)) { Stop-WithMessage 'Golem není sestavený. Spusť ve složce projektu: cargo build --release' }
    if (-not (Test-Path $window)) { Stop-WithMessage 'Okno není sestavené, postup je v README (Desktopová aplikace). Bez okna spusť target\release\golem-daemon.exe.' }
    # aplikace si démona spustí sama; když už běží, jen ukáže okno
    Start-Process $window -WorkingDirectory $root
    exit 0
}

Write-Host 'Vypínám Golema...'
if (Test-Path $golem) {
    & $golem stop
    if ($LASTEXITCODE -eq 3) {
        if ((Read-Host 'Přerušit práci a vypnout? (a/n)') -notmatch '^[aA]') { exit 0 }
        & $golem stop --force
    }
    if ($LASTEXITCODE -ne 0) { Stop-WithMessage 'Golem se nepodařilo vypnout.' }
}
# křížek okno jen schovává, ukončit ho musí aplikace sama
foreach ($w in Get-Own $window) {
    Start-Process $window -ArgumentList '--quit'
    if (-not $w.WaitForExit(60000)) { Stop-Process -Id $w.Id -Force }
}
