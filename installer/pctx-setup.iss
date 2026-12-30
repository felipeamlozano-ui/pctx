; Instalador Profissional Windows — pctx v4 Control Center
; Compilar com: ISCC.exe installer\pctx-setup.iss

#define MyAppName "pctx v4 Control Center"
#define MyAppVersion "4.0.0"
#define MyAppPublisher "pctx"
#define MyAppURL "https://github.com/felipeamlozano-ui/pctx"
#define MyAppExeName "pctx-desktop.exe"
#define RootDir ".."

[Setup]
AppId={{8D6E4A2F-5C91-4B7E-9A34-2F1E7C8B9012}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={localappdata}\Programs\pctx
DefaultGroupName={#MyAppName}
PrivilegesRequired=lowest
OutputDir={#RootDir}\dist
OutputBaseFilename=pctx-v4-Control-Center-Setup
SetupIconFile={#RootDir}\crates\pctx-desktop\src-tauri\icons\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
UninstallDisplayName={#MyAppName}
Compression=lzma2/ultra64
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
DisableProgramGroupPage=yes

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na Área de Trabalho"; GroupDescription: "Atalhos adicionais:"; Flags: checkedonce
Name: "configuremcp"; Description: "Configurar MCP v4, hooks e skill no Antigravity (pctx setup)"; GroupDescription: "Integração:"; Flags: checkedonce

[Files]
Source: "{#RootDir}\crates\pctx-desktop\src-tauri\target\release\pctx-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\crates\pctx-desktop\src-tauri\target\release\WebView2Loader.dll"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\target\release\pctx.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#RootDir}\rules\*"; DestDir: "{code:GetPctxRulesDir}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Code]
function GetPctxRulesDir(Param: String): String;
var
  Profile: String;
begin
  Profile := GetEnv('USERPROFILE');
  if Profile = '' then
    Profile := ExpandConstant('{userdocs}\..');
  Result := Profile + '\.pctx\rules';
end;

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\{#MyAppExeName}"
Name: "{group}\Desinstalar {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\pctx Control Center"; Filename: "{app}\{#MyAppExeName}"; WorkingDir: "{app}"; IconFilename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\pctx.exe"; Parameters: "setup --host antigravity"; Flags: runhidden waituntilterminated; StatusMsg: "Configurando MCP v4, hooks e skill..."; Tasks: configuremcp
Filename: "{app}\{#MyAppExeName}"; Description: "Iniciar {#MyAppName}"; Flags: nowait postinstall skipifsilent

[UninstallDelete]
Type: files; Name: "{app}\*.old"
