; Version and Arch, x64 or arm64, come from windows.ps1. The one for ARM64 has
; the same AppId, so it takes the place of an x64 copy and keeps its settings.
#if Arch == "arm64"
  #define Allowed "arm64"
#else
  #define Allowed "x64compatible"
#endif

[Setup]
AppId=BitEverything
AppName=BitEverything
AppVersion={#Version}
DefaultDirName={localappdata}\Programs\BitEverything
PrivilegesRequired=lowest
ArchitecturesAllowed={#Allowed}
ArchitecturesInstallIn64BitMode={#Allowed}
OutputDir=..\dist
OutputBaseFilename=BitEverything-{#Version}-Windows-{#Arch}-Setup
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

[Run]
; Back again after an update, in the tray if that is where it was.
Filename: "{app}\BitEverything.exe"; Parameters: "{code:Before}"; Flags: nowait runasoriginaluser; Check: WasRunning

[UninstallDelete]
Type: files; Name: "{userstartup}\BitEverything.cmd"
; The index, the words from pictures and what was opened. Settings stay.
Type: filesandordirs; Name: "{localappdata}\BitEverything\BitEverything"
Type: dirifempty; Name: "{localappdata}\BitEverything"
; The recent searches are beside the settings, with what a crash left of them.
Type: files; Name: "{userappdata}\BitEverything\BitEverything\config\recent.*"

[Code]
// The app stays in the tray after its window is closed, and would hold on to
// its files or write them again. So the copy running from {app} is ended
// before an update and before it is removed. It is told from others, such as
// the one from the Store, by its full path.
type
  TProcess = record
    Size, Usage, Id, Heap, Module, Threads, Parent: LongWord;
    Priority: Longint;
    Flags: LongWord;
    Name: array[0..259] of Char;
  end;

const
  // To wait for a program, end it and ask where it is.
  RIGHTS = $00101001;
  // How long it may take to save and leave by itself.
  PATIENCE = 5000;

var
  Running, Seen: Boolean;

function CreateFile(Name: String; Access, Share, Security, Creation, Flags: LongWord; Template: THandle): THandle;
  external 'CreateFileW@kernel32.dll stdcall';
function GetFinalPathNameByHandle(Handle: THandle; Path: String; Size, Flags: LongWord): LongWord;
  external 'GetFinalPathNameByHandleW@kernel32.dll stdcall';
function CloseHandle(Handle: THandle): BOOL;
  external 'CloseHandle@kernel32.dll stdcall';
function CreateSnapshot(Flags, Id: LongWord): THandle;
  external 'CreateToolhelp32Snapshot@kernel32.dll stdcall';
function FirstProcess(Snapshot: THandle; var Process: TProcess): BOOL;
  external 'Process32FirstW@kernel32.dll stdcall';
function NextProcess(Snapshot: THandle; var Process: TProcess): BOOL;
  external 'Process32NextW@kernel32.dll stdcall';
function OpenProcess(Access: LongWord; Inherit: BOOL; Id: LongWord): THandle;
  external 'OpenProcess@kernel32.dll stdcall';
function QueryImageName(Process: THandle; Flags: LongWord; Path: String; var Size: LongWord): BOOL;
  external 'QueryFullProcessImageNameW@kernel32.dll stdcall';
function WaitForObject(Handle: THandle; Most: LongWord): LongWord;
  external 'WaitForSingleObject@kernel32.dll stdcall';
function TerminateProcess(Process: THandle; Code: LongWord): BOOL;
  external 'TerminateProcess@kernel32.dll stdcall';
function GetTickCount: LongWord;
  external 'GetTickCount@kernel32.dll stdcall';
function FindWindowEx(Parent, After: HWND; ClassName: LongWord; Title: String): HWND;
  external 'FindWindowExW@user32.dll stdcall';
function GetWindowProcess(Window: HWND; var Id: LongWord): LongWord;
  external 'GetWindowThreadProcessId@user32.dll stdcall';
function GetProp(Window: HWND; Name: String): THandle;
  external 'GetPropW@user32.dll stdcall';
function IsWindowVisible(Window: HWND): BOOL;
  external 'IsWindowVisible@user32.dll stdcall';

// The one name of a file that can be reached by several, as by a short one or
// through a link.
function Real(Path: String): String;
var
  Handle: THandle;
  Size: LongWord;
begin
  Result := Path;
  Handle := CreateFile(Path, 0, 7, 0, 3, 0, 0);
  if Handle = -1 then
    exit;
  SetLength(Path, 32768);
  Size := GetFinalPathNameByHandle(Handle, Path, 32768, 0);
  if (Size > 0) and (Size < 32768) then
    Result := Copy(Path, 1, Size);
  CloseHandle(Handle);
end;

function PathOf(Process: THandle): String;
var
  Size: LongWord;
begin
  Size := 32768;
  SetLength(Result, Size);
  if QueryImageName(Process, 0, Result, Size) then
    Result := Real(Copy(Result, 1, Size))
  else
    Result := '';
end;

procedure EndApp;
var
  Wanted: String;
  Snapshot, Handle: THandle;
  Process: TProcess;
  More, Asked: Boolean;
  Handles: array of THandle;
  Ids: array of LongWord;
  Window: HWND;
  Id, Began, Passed, Left, Mark: LongWord;
  I, Count: Integer;
begin
  Wanted := Real(ExpandConstant('{app}\BitEverything.exe'));
  Count := 0;
  Snapshot := CreateSnapshot(2, 0);
  Process.Size := SizeOf(Process);
  More := FirstProcess(Snapshot, Process);
  while More do begin
    Handle := OpenProcess(RIGHTS, False, Process.Id);
    if Handle <> 0 then
      if CompareText(PathOf(Handle), Wanted) = 0 then begin
        Count := Count + 1;
        SetArrayLength(Handles, Count);
        SetArrayLength(Ids, Count);
        Handles[Count - 1] := Handle;
        Ids[Count - 1] := Process.Id;
      end else
        CloseHandle(Handle);
    More := NextProcess(Snapshot, Process);
  end;
  CloseHandle(Snapshot);
  Running := Count > 0;

  // Closing the window only hides it while the app has an icon in the tray.
  // The app marks its window with a number, OBEYS in src/tray.rs. From 2 on it
  // saves the index and quits when told that the session ends, as Windows also
  // tells a program when an installer has it closed. Versions up to 1.1.0 have
  // a 1 and know nothing of that. Told that the taskbar is new, they add the
  // icon again, which Windows refuses as it is there. Then they take
  // themselves for one without an icon, and closing saves the index and quits.
  // Without a mark the app has yet to get its icon or is quitting already.
  Asked := False;
  Window := FindWindowEx(0, 0, 0, 'BitEverything');
  while Window <> 0 do begin
    Id := 0;
    GetWindowProcess(Window, Id);
    for I := 0 to Count - 1 do
      if Ids[I] = Id then begin
        Asked := True;
        if IsWindowVisible(Window) then
          Seen := True;
        Mark := GetProp(Window, 'BitEverything.Window.1');
        Log('The running app is asked to leave. Its mark is ' + IntToStr(Mark) + '.');
        if Mark >= 2 then
          PostMessage(Window, 22 { WM_ENDSESSION }, 1, 1 { ENDSESSION_CLOSEAPP })
        else begin
          if Mark = 1 then
            PostMessage(Window, RegisterWindowMessage('TaskbarCreated'), 0, 0);
          PostMessage(Window, 16 { WM_CLOSE }, 0, 0);
        end;
      end;
    Window := FindWindowEx(0, Window, 0, 'BitEverything');
  end;

  Began := GetTickCount;
  for I := 0 to Count - 1 do begin
    Passed := GetTickCount - Began;
    Left := 0;
    if Asked and (Passed < PATIENCE) then
      Left := PATIENCE - Passed;
    if WaitForObject(Handles[I], Left) = 0 then
      Log('The running app left by itself.')
    else begin
      Log('The running app is ended.');
      TerminateProcess(Handles[I], 1);
      WaitForObject(Handles[I], 2000);
    end;
    CloseHandle(Handles[I]);
  end;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
begin
  EndApp;
  Result := '';
end;

function WasRunning: Boolean;
begin
  Result := Running;
end;

function Before(Param: String): String;
begin
  if Seen then
    Result := ''
  else
    Result := '--tray';
end;

procedure CurUninstallStepChanged(Step: TUninstallStep);
begin
  if Step = usUninstall then
    EndApp;
end;
