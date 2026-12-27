; TITAN Control - private Windows x64 installer prototype.
; Per-user install (no administrator rights), Start Menu shortcut, optional desktop shortcut
; (unchecked by default). Uninstall never deletes %APPDATA%\TITAN Control (user settings).
; Build: ISCC.exe /DAppVersion=0.1.0 /DSourceDir=<staging> /DOutputDir=<dir> TITAN-Control.iss

#ifndef AppVersion
  #define AppVersion "0.1.0"
#endif
#ifndef SourceDir
  #define SourceDir "..\staging"
#endif
#ifndef OutputDir
  #define OutputDir "..\dist"
#endif
#ifndef OutputBase
  #define OutputBase "TITAN-Control-Setup-x64"
#endif

#define MyAppName "TITAN Control"
#define MyAppExe "TITAN Control.exe"

[Setup]
; Fixed AppId: upgrades must reuse it. Do not change after the first published build.
AppId={{E72541E5-1C64-4455-AE82-8DA4EF533559}
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher=Mousapour Lab
DefaultDirName={localappdata}\Programs\{#MyAppName}
DefaultGroupName={#MyAppName}
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
UninstallDisplayName={#MyAppName}
UninstallDisplayIcon={app}\{#MyAppExe}
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBase}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
CloseApplications=yes
RestartApplications=no
SetupLogging=yes
; Prototype: not code-signed. SmartScreen will warn about an unknown publisher.

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
; Desktop shortcut is optional and disabled by default.
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "{#SourceDir}\{#MyAppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDir}\THIRD_PARTY_NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; WorkingDir: "{app}"
Name: "{group}\Uninstall {#MyAppName}"; Filename: "{uninstallexe}"
Name: "{userdesktop}\{#MyAppName}"; Filename: "{app}\{#MyAppExe}"; WorkingDir: "{app}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExe}"; Description: "Launch {#MyAppName}"; Flags: nowait postinstall skipifsilent unchecked

; No [UninstallDelete] entries: %APPDATA%\TITAN Control (settings.toml) is intentionally preserved.
