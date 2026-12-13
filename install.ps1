$ErrorActionPreference = "Stop"

$Root = $PSScriptRoot
$BinDir = Join-Path $env:USERPROFILE ".gemini\bin"
$Dest = Join-Path $BinDir "pctx.exe"

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

Push-Location $Root
try {
    cargo build --release
} finally {
    Pop-Location
}

$Src = Join-Path $Root "target\release\pctx.exe"
try {
    Copy-Item -Force $Src $Dest
    Write-Host "[pctx] Instalado em $Dest" -ForegroundColor Green
} catch {
    Write-Warning "[pctx] Nao foi possivel sobrescrever $Dest (processo em uso). Feche o Antigravity/MCP e rode novamente."
    exit 1
}
