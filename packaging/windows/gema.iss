; Installer for one Windows user; needs no administrator rights.
; Built by build-installer.ps1, checked by test-installer.ps1.
;
; Gema updates itself by starting this setup with /SILENT /UPDATE=1 and quitting.

#ifndef AppVersion
  #error Run build-installer.ps1, which passes AppVersion and Program.
#endif

[Setup]
; Never change AppId: Windows recognizes older versions by it.
AppId={{0B7E5C0E-3C0B-4F0E-9E55-6B1D3A6E2F41}
AppName=Gema Terminal
AppVersion={#AppVersion}
AppPublisher=Gema Terminal
AppPublisherURL=https://github.com/paradoxicalx/Gema-Terminal
VersionInfoVersion={#AppVersion}
OutputDir=..\..\dist
OutputBaseFilename=gema-terminal_{#AppVersion}_x64-setup
SetupIconFile=gema-terminal.ico
UninstallDisplayIcon={app}\gema-terminal.exe
PrivilegesRequired=lowest
DefaultDirName={localappdata}\Programs\Gema Terminal
DisableDirPage=yes
DisableProgramGroupPage=yes
; The first Windows with the console that local terminals need.
MinVersion=10.0.17763
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
; Closing Gema would cut open sessions, so setup asks and waits (see [Code]).
CloseApplications=no
RestartApplications=no
WizardStyle=modern
Compression=lzma2
SolidCompression=yes

[Tasks]
Name: desktopicon; Description: "{cm:CreateDesktopIcon}"; Flags: unchecked

[Files]
Source: "{#Program}"; DestDir: "{app}"; DestName: "gema-terminal.exe"; Flags: ignoreversion
Source: "..\..\LICENSE"; DestDir: "{app}\licenses"; DestName: "LICENSE.txt"; Flags: ignoreversion
Source: "..\..\THIRD-PARTY-LICENSES.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion
Source: "..\..\crates\gema-app\assets\fonts\*-OFL.txt"; DestDir: "{app}\licenses"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\Gema Terminal"; Filename: "{app}\gema-terminal.exe"
Name: "{autodesktop}\Gema Terminal"; Filename: "{app}\gema-terminal.exe"; Tasks: desktopicon

[Run]
Filename: "{app}\gema-terminal.exe"; Flags: nowait; Check: IsUpdate
Filename: "{app}\gema-terminal.exe"; Description: "{cm:LaunchProgram,Gema Terminal}"; Flags: nowait postinstall skipifsilent; Check: not IsUpdate

[Code]
function IsUpdate: Boolean;
begin
  Result := ExpandConstant('{param:UPDATE|0}') = '1';
end;

{ Windows refuses to open the file of a running program for writing. }
function GemaIsRunning: Boolean;
var
  Path: String;
  Stream: TFileStream;
begin
  Result := False;
  Path := ExpandConstant('{app}\gema-terminal.exe');
  if not FileExists(Path) then
    Exit;
  try
    Stream := TFileStream.Create(Path, fmOpenReadWrite or fmShareExclusive);
    Stream.Free;
  except
    Result := True;
  end;
end;

{ False when the user gave up. }
function WaitUntilGemaIsClosed(QuietSeconds: Integer): Boolean;
var
  Waited: Integer;
begin
  Waited := 0;
  while GemaIsRunning and (Waited < QuietSeconds * 2) do
  begin
    Sleep(500);
    Waited := Waited + 1;
  end;
  Result := True;
  while Result and GemaIsRunning do
    Result := SuppressibleMsgBox(
      'Gema is still running. Close it to continue.' + #13#10#13#10 +
      'Closing Gema ends its open sessions.',
      mbInformation, MB_RETRYCANCEL, IDCANCEL) = IDRETRY;
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  QuietSeconds: Integer;
begin
  Result := '';
  QuietSeconds := 0;
  if IsUpdate then
    QuietSeconds := 10;
  if not WaitUntilGemaIsClosed(QuietSeconds) then
    Result := 'Gema is still running. Nothing was changed.';
end;

function InitializeUninstall: Boolean;
begin
  Result := WaitUntilGemaIsClosed(0);
end;

procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
begin
  if (CurUninstallStep = usPostUninstall) and not UninstallSilent then
    MsgBox('Gema was removed. Your hosts, settings and saved passwords were kept:' + #13#10#13#10 +
      ExpandConstant('{localappdata}\gema-terminal') + #13#10 +
      'Windows Credential Manager (passwords and keys)' + #13#10#13#10 +
      'Install Gema again to use them, or delete them yourself.',
      mbInformation, MB_OK);
end;
