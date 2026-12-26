param(
    [switch]$SkipBuild
)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$Dist = Join-Path $Root "dist"
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

if (-not $SkipBuild) {
    Push-Location $Root
    try {
        cargo build --release
        if ($LASTEXITCODE -ne 0) { throw "Falha no cargo build --release" }
    } finally {
        Pop-Location
    }
}

$OutExe = Join-Path $Dist "pctx-windows-setup.exe"
rustc --edition 2021 -O (Join-Path $PSScriptRoot "pctx_windows_setup.rs") -o $OutExe
if ($LASTEXITCODE -ne 0) { throw "Falha ao compilar pctx-windows-setup.exe" }

$Hash = (Get-FileHash $OutExe -Algorithm SHA256).Hash
$Size = (Get-Item $OutExe).Length
Write-Host "Instalador gerado: $OutExe ($Size bytes)" -ForegroundColor Green
Write-Host "SHA256: $Hash" -ForegroundColor Cyan
