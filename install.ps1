$ErrorActionPreference = "Stop"

$RepoUrl = "https://github.com/felipeamlozano-ui/pctx.git"
$InstallRoot = Join-Path $env:USERPROFILE ".pctx"
$SrcDir = Join-Path $InstallRoot "src"
$BinDir = Join-Path $InstallRoot "bin"

Write-Host "[pctx] Instalando em $InstallRoot..." -ForegroundColor Cyan

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Error "Rust/Cargo nao encontrado. Instale em https://rustup.rs/ e tente novamente."
}
if (-not (Get-Command git -ErrorAction SilentlyContinue)) {
    Write-Error "Git nao encontrado. Instale o Git e tente novamente."
}

New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

if (Test-Path (Join-Path $SrcDir ".git")) {
    Write-Host "[pctx] Atualizando repositorio existente..." -ForegroundColor Yellow
    git -C $SrcDir pull --ff-only
} else {
    Write-Host "[pctx] Clonando $RepoUrl..." -ForegroundColor Yellow
    git clone $RepoUrl $SrcDir
}

Write-Host "[pctx] Compilando binario release (opt-level=3, thin LTO)..." -ForegroundColor Yellow
Push-Location $SrcDir
try {
    cargo build --release
} finally {
    Pop-Location
}

Copy-Item -Force (Join-Path $SrcDir "target\release\pctx.exe") (Join-Path $BinDir "pctx.exe")
Copy-Item -Recurse -Force (Join-Path $SrcDir "rules") (Join-Path $InstallRoot "rules")

$SkillSrc = Join-Path $SrcDir "skills\pctx-economy"
$SkillDst = Join-Path $env:USERPROFILE ".gemini\antigravity\skills\pctx-economy"
if (Test-Path $SkillSrc) {
    New-Item -ItemType Directory -Force -Path $SkillDst | Out-Null
    Copy-Item -Recurse -Force "$SkillSrc\*" $SkillDst
    Write-Host "[pctx] Skill pctx-economy instalada em $SkillDst" -ForegroundColor Green
}

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($UserPath -notlike "*$BinDir*") {
    [Environment]::SetEnvironmentVariable("Path", "$UserPath;$BinDir", "User")
    $env:Path = "$env:Path;$BinDir"
    Write-Host "[pctx] Adicionado $BinDir ao PATH do usuario." -ForegroundColor Green
}

Write-Host "[pctx] Concluido! Teste com: pctx --help" -ForegroundColor Green
Write-Host "[pctx] Painel web: pctx --workspace <seu-repo> panel --port 7878" -ForegroundColor Cyan
