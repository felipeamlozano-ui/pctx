# Instalador principal do pctx v3 (Windows PowerShell)
# Compila em release (se necessario), instala em ~/.gemini/bin/pctx.exe
# e configura automaticamente MCP, hooks v3, skills e regras via `pctx.exe setup`.
param(
    [switch]$SkipBuild,
    [switch]$AutoRule,
    [string]$BinDir = (Join-Path $env:USERPROFILE ".gemini\bin")
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
$Dest = Join-Path $BinDir "pctx.exe"
$Src = Join-Path $Root "target\release\pctx.exe"

Write-Host "[pctx v3] Instalador unificado" -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

if (-not $SkipBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "Rust/Cargo nao encontrado. Instale em https://rustup.rs/ ou use -SkipBuild com target\release\pctx.exe pronto."
    }
    Push-Location $Root
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "Falha no cargo build --release" }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $Src)) {
    throw "Binario nao encontrado em $Src"
}

try {
    Copy-Item -Force $Src $Dest -ErrorAction Stop
    Write-Host "[pctx v3] Binario instalado em $Dest" -ForegroundColor Green
} catch {
    $Bak = "$Dest.old"
    if (Test-Path $Bak) { Remove-Item $Bak -Force -ErrorAction SilentlyContinue }
    if (Test-Path $Bak) { $Bak = "$Dest.old.$(Get-Date -Format 'HHmmss')" }
    Rename-Item $Dest $Bak -Force
    Copy-Item -Force $Src $Dest
    Write-Host "[pctx v3] Binario atualizado via rename atomico em $Dest" -ForegroundColor Yellow
}

$SetupArgs = @("--rules", (Join-Path $Root "rules"), "setup")
if ($AutoRule) { $SetupArgs += "--auto-rule" }
& $Dest @SetupArgs
if ($LASTEXITCODE -ne 0) { throw "Falha no pctx setup" }

Write-Host "[pctx v3] Pronto! Verifique com: $Dest report" -ForegroundColor Green
