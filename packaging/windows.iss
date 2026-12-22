[Setup]
AppId=BitEverything
AppName=BitEverything
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\BitEverything
PrivilegesRequired=lowest
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
OutputDir=..\dist
OutputBaseFilename=BitEverything-{#Version}-Windows-x64-Setup
UninstallDisplayIcon={app}\BitEverything.exe
SetupIconFile=..\assets\icon.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern

[Files]
Source: "..\target\BitEverything.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\target\bite.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"
Source: "..\assets\Inter-OFL.txt"; DestDir: "{app}"

[Icons]
Name: "{autoprograms}\BitEverything"; Filename: "{app}\BitEverything.exe"

[UninstallRun]
; The app stays in the tray after its window is closed, and would hold on to
; its files or write them again.
Filename: "{sys}\taskkill.exe"; Parameters: "/F /T /IM BitEverything.exe"; Flags: runhidden; RunOnceId: "Quit"

[UninstallDelete]
Type: files; Name: "{userstartup}\BitEverything.cmd"
; The index, the words from pictures and what was opened. Settings stay.
Type: filesandordirs; Name: "{localappdata}\BitEverything\BitEverything"
Type: dirifempty; Name: "{localappdata}\BitEverything"
