#ifndef MyAppVersion
  #define MyAppVersion "0.5.3"
#endif

[Setup]
AppId={{7B6A2E5C-9D4A-4B29-9C1E-42E6D7B1A301}
AppName=RustDJ
AppVersion={#MyAppVersion}
AppVerName=RustDJ {#MyAppVersion}
AppPublisher=RustDJ
DefaultDirName={autopf}\RustDJ
DefaultGroupName=RustDJ
DisableProgramGroupPage=yes
SetupIconFile=..\assets\rustdj.ico
UninstallDisplayIcon={app}\rustdj.exe
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
OutputDir=..\dist_installer
OutputBaseFilename=RustDJ-Setup-v{#MyAppVersion}
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Languages]
Name: "brazilianportuguese"; MessagesFile: "compiler:Languages\BrazilianPortuguese.isl"
Name: "english"; MessagesFile: "compiler:Default.isl"

[Tasks]
Name: "desktopicon"; Description: "Criar atalho na Área de Trabalho"; GroupDescription: "Atalhos adicionais:"

[Dirs]
Name: "{localappdata}\RustDJ"
Name: "{localappdata}\RustDJ\cache"

[Files]
Source: "..\target\release\rustdj.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\dist_mpv\mpv.exe"; DestDir: "{app}\mpv"; Flags: ignoreversion skipifsourcedoesntexist
Source: "..\dist_mpv\*.dll"; DestDir: "{app}\mpv"; Flags: ignoreversion skipifsourcedoesntexist

[Icons]
Name: "{autoprograms}\RustDJ"; Filename: "{app}\rustdj.exe"; IconFilename: "{app}\rustdj.exe"
Name: "{autodesktop}\RustDJ"; Filename: "{app}\rustdj.exe"; IconFilename: "{app}\rustdj.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\rustdj.exe"; Description: "Iniciar o RustDJ"; Flags: nowait postinstall skipifsilent
