; Inno Setup script for the Windows installer. The release workflow passes /DAppVersion=x.y.z.
; Build locally (after `cargo build --release`) with:
;   iscc /DAppVersion=1.0.0 installer\stay-awake.iss
; AppId, install folder, exe name, mutex names and output name are the same as the C# (1.x)
; releases, so installed copies update across the switch to Rust in either direction.

#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif

[Setup]
AppId={{87DDB46B-2390-475E-AE3F-2E31BD3DEF2B}
AppName=Stay Awake
AppVersion={#AppVersion}
AppVerName=Stay Awake {#AppVersion}
AppPublisher=Tim
AppPublisherURL=https://github.com/TimWJT/stay-awake
AppSupportURL=https://github.com/TimWJT/stay-awake/issues
VersionInfoProductName=Stay Awake
VersionInfoVersion={#AppVersion}.0
; Per user, so it never asks for admin.
DefaultDirName={localappdata}\Programs\Stay Awake
DisableDirPage=yes
DisableProgramGroupPage=yes
DisableReadyPage=yes
PrivilegesRequired=lowest
OutputDir=..\dist
OutputBaseFilename=StayAwake-{#AppVersion}-setup
SetupIconFile=..\assets\app.ico
UninstallDisplayIcon={app}\StayAwake.exe
UninstallDisplayName=Stay Awake
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Files]
Source: "..\target\release\StayAwake.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE"; DestDir: "{app}"; DestName: "LICENSE.txt"; Flags: ignoreversion

[Icons]
; Straight in the Start menu (no folder), so searching "stay awake" finds it.
Name: "{autoprograms}\Stay Awake"; Filename: "{app}\StayAwake.exe"

[Run]
Filename: "{app}\StayAwake.exe"; Description: "Open Stay Awake now"; Flags: nowait postinstall skipifsilent
; An update from inside the app runs setup silently; open the new version afterwards.
Filename: "{app}\StayAwake.exe"; Flags: nowait; Check: WizardSilent

[UninstallRun]
; Turns it off (putting the sleep settings back) and closes it.
Filename: "{app}\StayAwake.exe"; Parameters: "--quit"; Flags: runhidden waituntilterminated; RunOnceId: "QuitStayAwake"

[Code]
const
  Mutexes = 'Local\StayAwake.App,Local\StayAwake.Watchdog';

// Closes a running copy (which puts the sleep settings back) and waits until it has gone,
// so the exe can be replaced. An update from inside the app has already closed it.
function InitializeSetup: Boolean;
var
  Dir: String;
  Code, Waited: Integer;
begin
  Result := True;
  // ExpandConstant turns the AppId's escaped "{{" into "{".
  if RegQueryStringValue(HKCU, ExpandConstant('Software\Microsoft\Windows\CurrentVersion\Uninstall\{#SetupSetting("AppId")}_is1'), 'InstallLocation', Dir)
    and FileExists(AddBackslash(Dir) + 'StayAwake.exe') then
    Exec(AddBackslash(Dir) + 'StayAwake.exe', '--quit', '', SW_HIDE, ewWaitUntilTerminated, Code);
  Waited := 0;
  while CheckForMutexes(Mutexes) and (Waited < 20000) do
  begin
    Sleep(250);
    Waited := Waited + 250;
  end;
  if CheckForMutexes(Mutexes) then
  begin
    SuppressibleMsgBox('Stay Awake is still running. Click its icon by the clock, choose "Turn off" or "Quit Stay Awake", then run setup again.', mbError, MB_OK, IDOK);
    Result := False;
  end;
end;

// Only remove %LOCALAPPDATA%\StayAwake after uninstall if state.json was restored and deleted.
// If --quit timed out while a session was still active, keep state.json so saved settings aren't lost.
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  DataDir: String;
begin
  if CurUninstallStep = usPostUninstall then
  begin
    DataDir := ExpandConstant('{localappdata}\StayAwake');
    if not FileExists(DataDir + '\state.json') then
      DelTree(DataDir, True, True, True)
    else
      DeleteFile(DataDir + '\prefs.json');
  end;
end;
