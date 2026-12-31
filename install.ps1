# Instalador principal do pctx v4 (Windows PowerShell)
# Compila o workspace em release (se necessario), instala em %USERPROFILE%\.gemini\bin\pctx.exe,
# copia rules\ para %USERPROFILE%\.pctx\rules e configura MCP (--profile v4), hooks, skills e regras.
param(
    [switch]$SkipBuild,
    [switch]$AutoRule,
    [string]$BinDir = (Join-Path $env:USERPROFILE ".gemini\bin"),
    [string]$RulesDest = (Join-Path $env:USERPROFILE ".pctx\rules")
)

$ErrorActionPreference = "Stop"
$Root = $PSScriptRoot
$Dest = Join-Path $BinDir "pctx.exe"
# Cargo workspace root still outputs the compiled CLI binary to target\release\pctx.exe.
$Src = Join-Path $Root "target\release\pctx.exe"
$RulesSrc = Join-Path $Root "rules"

Write-Host "[pctx v4] Instalador unificado" -ForegroundColor Cyan
New-Item -ItemType Directory -Force -Path $BinDir | Out-Null

if (-not $SkipBuild) {
    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        throw "Rust/Cargo nao encontrado. Instale em https://rustup.rs/ ou use -SkipBuild com target\release\pctx.exe pronto."
    }
    Push-Location $Root
    try {
        cargo build --release -p pctx-cli
        if ($LASTEXITCODE -ne 0) { throw "Falha no cargo build --release -p pctx-cli" }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $Src)) {
    throw "Binario nao encontrado em $Src (execute: cargo build --release -p pctx-cli)"
}

try {
    Copy-Item -Force $Src $Dest -ErrorAction Stop
    Write-Host "[pctx v4] Binario instalado em $Dest" -ForegroundColor Green
} catch {
    $Bak = "$Dest.old"
    if (Test-Path $Bak) { Remove-Item $Bak -Force -ErrorAction SilentlyContinue }
    if (Test-Path $Bak) { $Bak = "$Dest.old.$(Get-Date -Format 'HHmmss')" }
    Rename-Item $Dest $Bak -Force
    Copy-Item -Force $Src $Dest
    Write-Host "[pctx v4] Binario atualizado via rename atomico em $Dest" -ForegroundColor Yellow
}

if (Test-Path $RulesSrc) {
    New-Item -ItemType Directory -Force -Path $RulesDest | Out-Null
    Copy-Item -Recurse -Force (Join-Path $RulesSrc "*") $RulesDest
    Write-Host "[pctx v4] Regras copiadas para $RulesDest" -ForegroundColor Green
} else {
    Write-Host "[pctx v4] Aviso: pasta rules\ nao encontrada em $RulesSrc" -ForegroundColor Yellow
}

$SetupArgs = @("--rules", $RulesDest, "setup")
if ($AutoRule) { $SetupArgs += "--auto-rule" }
& $Dest @SetupArgs
if ($LASTEXITCODE -ne 0) { throw "Falha no pctx setup" }

# Instala o app desktop (Tauri v2 / WebView2, Liquid Glass) e cria atalhos no Menu Iniciar e Area de Trabalho
$DesktopSrc = Join-Path $Root "crates\pctx-desktop\src-tauri\target\release\pctx-desktop.exe"
if (-not (Test-Path $DesktopSrc)) {
    $DesktopSrc = Join-Path $Root "crates\pctx-desktop-native\target\release\pctx-desktop.exe"
}
$DesktopDest = Join-Path $BinDir "pctx-desktop.exe"
if (Test-Path $DesktopSrc) {
    try {
        Copy-Item -Force $DesktopSrc $DesktopDest -ErrorAction Stop
    } catch {
        $DeskBak = "$DesktopDest.old"
        if (Test-Path $DeskBak) { Remove-Item $DeskBak -Force -ErrorAction SilentlyContinue }
        Rename-Item $DesktopDest $DeskBak -Force
        Copy-Item -Force $DesktopSrc $DesktopDest
    }
    Write-Host "[pctx v4] Control Center instalado em $DesktopDest" -ForegroundColor Green

    $WebView2Dll = Join-Path (Split-Path $DesktopSrc -Parent) "WebView2Loader.dll"
    if (Test-Path $WebView2Dll) {
        Copy-Item -Force $WebView2Dll (Join-Path $BinDir "WebView2Loader.dll")
        Write-Host "[pctx v4] WebView2Loader.dll copiado para $BinDir" -ForegroundColor Green
    }

    $WshShell = New-Object -ComObject WScript.Shell
    $DesktopLnk = Join-Path ([Environment]::GetFolderPath("Desktop")) "pctx Control Center.lnk"
    $StartMenuDir = [Environment]::GetFolderPath("StartMenu")
    $StartMenuLnk = Join-Path (Join-Path $StartMenuDir "Programs") "pctx Control Center.lnk"
    foreach ($LnkPath in @($DesktopLnk, $StartMenuLnk)) {
        $Shortcut = $WshShell.CreateShortcut($LnkPath)
        $Shortcut.TargetPath = $DesktopDest
        $Shortcut.WorkingDirectory = $BinDir
        $Shortcut.Description = "pctx v4 Control Center"
        $Shortcut.Save()
        Write-Host "[pctx v4] Atalho criado: $LnkPath" -ForegroundColor Green
    }
}

Write-Host "[pctx v4] Daemon token: $(Join-Path $env:USERPROFILE '.pctx\daemon.token')" -ForegroundColor Cyan
Write-Host "[pctx v4] Pronto! Verifique com: $Dest policy status | $Dest probe" -ForegroundColor Green
