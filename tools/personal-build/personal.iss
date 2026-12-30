; Personal, per-user setup. Do not run the upstream uninstaller on a shared profile.
#if Ver < EncodeVer(6,7,4)
  #error Inno Setup 6.7.4 or newer is required
#endif
[Setup]
AppId={{BCCFA608-002C-4D1E-AFA8-5163447C6B8C}
AppName=Gengetsu Files (Personal)
AppVersion={#AppVersion}
AppVerName=Gengetsu Files {#AppVersion} ({#BuildId})
AppPublisher=Gengetsu Files (personal build)
AppPublisherURL=https://github.com/TenteiGengetsu/Arke/tree/develop
DefaultDirName={localappdata}\Programs\GengetsuFiles
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0.17763
OutputBaseFilename={#OutputName}
UninstallDisplayIcon={app}\arke.exe
UninstallDisplayName=Gengetsu Files (Personal)
VersionInfoVersion={#AppVersion}
VersionInfoDescription=Gengetsu Files - personal build based on Arke
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern dynamic
CloseApplications=no
RestartApplications=no

[Languages]
Name: "en"; MessagesFile: "compiler:Default.isl"
Name: "zhcn"; MessagesFile: "compiler:Languages\ChineseSimplified.isl"

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Dirs]
Name: "{app}\data"; Flags: uninsneveruninstall

[Files]
Source: "{#SourceDirPath}\arke.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDirPath}\portable.txt"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDirPath}\*.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDirPath}\LICENSE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDirPath}\NOTICE"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#SourceDirPath}\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{userprograms}\Gengetsu Files"; Filename: "{app}\arke.exe"; Parameters: "--no-resident --new-window"; WorkingDir: "{app}"
Name: "{userdesktop}\Gengetsu Files"; Filename: "{app}\arke.exe"; Parameters: "--no-resident --new-window"; WorkingDir: "{app}"; Tasks: desktopicon
