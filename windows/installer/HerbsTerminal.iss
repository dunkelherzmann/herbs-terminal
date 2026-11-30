; The Windows installer: puts Herb's Terminal in Program Files for every account on the computer, adds a Start menu
; shortcut (and a desktop one if chosen), and an uninstaller listed in Settings > Apps > Installed apps.
; Built by windows\scripts\build.ps1 with Inno Setup 6 from dist\HerbsTerminal.exe.
;
; It isn't code-signed: opened from a download, SmartScreen stops it the first time with "Windows protected your PC"
; (More info > Run anyway lets it run). install-windows.ps1, beside it in the zip, installs it without that warning.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppName "Herb's Terminal"
#define AppExe "HerbsTerminal.exe"
#define Repo "https://github.com/dunkelherzmann/herbs-terminal"

[Setup]
AppId={{6FD225A7-03B4-43B6-B9DD-431EB90032FA}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher=dunkelherzmann
AppPublisherURL={#Repo}
AppCopyright=Copyright (c) 2026 Herbert Cisneros
VersionInfoVersion={#AppVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoProductTextVersion={#AppVersion}
VersionInfoDescription={#AppName} Setup
DefaultDirName={autopf}\{#AppName}
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=admin
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
SetupIconFile=..\assets\HerbsTerminal.ico
UninstallDisplayIcon={app}\{#AppExe}
UninstallDisplayName={#AppName}
; The wizard follows Windows' light or dark app mode, as the app does.
WizardStyle=modern dynamic
Compression=lzma2/max
SolidCompression=yes
OutputDir=..\..\dist
OutputBaseFilename=Herbs-Terminal-{#AppVersion}-Windows-Setup
; A running copy is closed for the update (it asks first) and opened again afterwards.
CloseApplications=yes
RestartApplications=yes

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "..\..\dist\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"; Comment: "A terminal for administrators"; AppUserModelID: "dunkelherzmann.HerbsTerminal"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "Open {#AppName}"; Flags: nowait postinstall skipifsilent runasoriginaluser

; Settings, saved logins and the saved session stay in %APPDATA%\HerbsTerminal after uninstalling, so a reinstall
; finds them.
