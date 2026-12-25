; Inno Setup script for reedial.
; Makes reedial-setup.exe. The installer also makes an uninstaller.
; Build with installer\build.ps1 or: iscc installer\reedial.iss

#ifndef MyAppVersion
  #define MyAppVersion "0.1.0"
#endif

#ifndef MyBinDir
  #if FileExists("..\target\x86_64-pc-windows-msvc\release\reedial.exe")
    #define MyBinDir "..\target\x86_64-pc-windows-msvc\release"
  #else
    #define MyBinDir "..\target\release"
  #endif
#endif

[Setup]
AppId={{9B2F6C14-A7E3-4D8A-9C51-E2B7D4F08A63}
AppName=reedial
AppVersion={#MyAppVersion}
AppPublisher=reedial
DefaultDirName={localappdata}\Programs\reedial
DefaultGroupName=reedial
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=Output
OutputBaseFilename=reedial-setup
SetupIconFile=..\icons\reedial.ico
UninstallDisplayIcon={app}\reedial.exe
UninstallDisplayName=reedial
Compression=lzma2
SolidCompression=yes
CloseApplications=yes
RestartApplications=no
WizardStyle=modern

[Languages]
Name: "english"; MessagesFile: "compiler:Default.isl"

[Files]
Source: "{#MyBinDir}\reedial.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\reedial"; Filename: "{app}\reedial.exe"
Name: "{group}\Uninstall reedial"; Filename: "{uninstallexe}"

[Registry]
; Start reedial at login. The app also sets this on each launch.
; uninsdeletevalue removes it when the uninstaller runs.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; ValueType: string; ValueName: "org.scu.reedial"; ValueData: """{app}\reedial.exe"""; Flags: uninsdeletevalue

[Run]
Filename: "{app}\reedial.exe"; Description: "Launch reedial"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Stop the tray app before the uninstaller removes reedial.exe.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /IM reedial.exe"; Flags: runhidden; RunOnceId: "KillReedial"

[UninstallDelete]
Type: filesandordirs; Name: "{app}"
