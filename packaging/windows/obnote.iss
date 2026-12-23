; ObNote Windows installer (Inno Setup 6).
; Build via scripts/package-windows.ps1, which stages files into
; build\windows-stage and passes /DMyAppVersion=<version>.
; Unsigned builds trigger SmartScreen "Windows protected your PC";
; see docs/release.md for code-signing notes.

#define MyAppName "ObNote"
#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif
#define MyAppPublisher "ObNote contributors"
#define MyAppURL "https://github.com/levenzsh-cloud/obnote"
#define MyAppExeName "obnote.exe"

[Setup]
AppId={{8F3A2C41-6B7D-4E2A-9C15-0B4E7A1D5F60}
AppName={#MyAppName}
AppVersion={#MyAppVersion}
AppPublisher={#MyAppPublisher}
AppPublisherURL={#MyAppURL}
AppSupportURL={#MyAppURL}
DefaultDirName={autopf}\ObNote
DefaultGroupName=ObNote
DisableProgramGroupPage=yes
OutputDir=..\..\build
OutputBaseFilename=ObNote-{#MyAppVersion}-setup
SetupIconFile=..\..\build\icons\icon.ico
UninstallDisplayIcon={app}\{#MyAppExeName}
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"
; Chinese (Simplified) messages ship with Inno Setup's language pack;
; uncomment when installed:
; Name: "chinesesimplified"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\..\build\windows-stage\obnote.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\build\windows-stage\sample-vault\*"; DestDir: "{app}\sample-vault"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{group}\ObNote"; Filename: "{app}\{#MyAppExeName}"
Name: "{group}\{cm:UninstallProgram,ObNote}"; Filename: "{uninstallexe}"
Name: "{autodesktop}\ObNote"; Filename: "{app}\{#MyAppExeName}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#MyAppExeName}"; Description: "{cm:LaunchProgram,ObNote}"; Flags: nowait postinstall skipifsilent
