; Inno Setup script for OpenSpace. Built by packaging/windows/package.ps1.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{6C1E6E2B-4E0F-4C59-9E1B-0B5A3C0F5E71}
AppName=OpenSpace
AppVersion={#AppVersion}
AppPublisher=OpenSpace contributors
AppPublisherURL=https://github.com/AntiSyntax0/OpenSpace
DefaultDirName={autopf}\OpenSpace
DefaultGroupName=OpenSpace
LicenseFile={#StageDir}\LICENSE.txt
OutputDir={#OutDir}
OutputBaseFilename=OpenSpace-{#AppVersion}-windows-x86_64-setup
SetupIconFile={#StageDir}\openspace.ico
UninstallDisplayIcon={app}\OpenSpace.exe
Compression=lzma2
SolidCompression=yes
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
PrivilegesRequiredOverridesAllowed=dialog
WizardStyle=modern

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"

[Files]
Source: "{#StageDir}\*"; DestDir: "{app}"; Flags: recursesubdirs ignoreversion

[Dirs]
Name: "{userappdata}\OpenSpace\server"

[Icons]
Name: "{group}\OpenSpace"; Filename: "{app}\OpenSpace.exe"; IconFilename: "{app}\openspace.ico"
Name: "{group}\OpenSpace Server"; Filename: "{app}\openspace-server.exe"; WorkingDir: "{userappdata}\OpenSpace\server"
Name: "{group}\Uninstall OpenSpace"; Filename: "{uninstallexe}"
Name: "{autodesktop}\OpenSpace"; Filename: "{app}\OpenSpace.exe"; IconFilename: "{app}\openspace.ico"; Tasks: desktopicon

[Run]
Filename: "{app}\OpenSpace.exe"; Description: "{cm:LaunchProgram,OpenSpace}"; Flags: nowait postinstall skipifsilent
