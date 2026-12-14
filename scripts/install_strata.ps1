# Instalace Straty (backend B) – bezpečný postup z docs/15 kap. 1a.
# Stáhne install.ps1 z vydání, ověří jeho SHA-256 proti zkontrolované verzi a teprve pak ho spustí.
# Instalátor sám ověřuje SHA-256 archivu i podepsaný feed. Bez admin práv; přidá strata do uživatelského PATH.
#   powershell -ExecutionPolicy Bypass -File scripts\install_strata.ps1
param(
    [string]$DataDir = "$env:USERPROFILE\Strata",
    # install.ps1 vydání v0.2.31, přečteno a zkontrolováno 14. 12. 2026
    [string]$ExpectedSha256 = '231b6323ecd99b42ac645056a9c5d162b2e1610ad6d4a8956b24de996c86dde9'
)
$ErrorActionPreference = 'Stop'
$tmp = Join-Path ([IO.Path]::GetTempPath()) 'strata-install-reviewed.ps1'
Invoke-WebRequest -UseBasicParsing 'https://github.com/Niko1221/Strata/releases/download/v0.2.31/install.ps1' -OutFile $tmp
$got = (Get-FileHash -Algorithm SHA256 $tmp).Hash.ToLower()
if ($got -ne $ExpectedSha256) {
    Write-Error "install.ps1 se liší od zkontrolované verze ($got). Přečti ho znovu a aktualizuj ExpectedSha256."
    exit 1
}
Write-Host "install.ps1 odpovídá zkontrolované verzi. Data: $DataDir"
$env:STRATA_DATA_DIR = $DataDir
& $tmp
Remove-Item $tmp -ErrorAction SilentlyContinue
