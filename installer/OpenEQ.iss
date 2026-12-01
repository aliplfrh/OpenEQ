#define AppVersion "0.1.0"
#define CableArchive "VBCABLE_Driver_Pack46.zip"
#define CableUrl "https://download.vb-audio.com/Download_CABLE/" + CableArchive
#define CableSha256 "bc44e8974191a5a2427d6c979e2dab08dbb09925f3f435dfa2f0ba3e45b6eb90"

[Setup]
AppId=aliplfrh.OpenEQ
AppName=OpenEQ
AppVersion={#AppVersion}
AppPublisher=OpenEQ
AppPublisherURL=https://github.com/aliplfrh/OpenEQ
AppSupportURL=https://github.com/aliplfrh/OpenEQ/issues
DefaultDirName={autopf}\OpenEQ
DefaultGroupName=OpenEQ
DisableProgramGroupPage=yes
UninstallDisplayIcon={app}\openeq.exe
PrivilegesRequired=admin
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.17763
WizardStyle=modern
ArchiveExtraction=full
InfoBeforeFile=VB-CABLE.txt
OutputDir=..\target\installer
OutputBaseFilename=OpenEQ-Setup-x64
SetupLogging=yes
UsePreviousTasks=no

[Tasks]
Name: "vbcable"; Description: "Download and install VB-CABLE by VB-Audio (recommended)"; GroupDescription: "Virtual microphone:"; Check: CanOfferCable

[Files]
Source: "..\target\release\openeq.exe"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{group}\OpenEQ"; Filename: "{app}\openeq.exe"

[Run]
Filename: "{app}\openeq.exe"; Parameters: "--name-virtual-microphone"; StatusMsg: "Naming the OpenEQ microphone..."; Flags: runasoriginaluser waituntilterminated
Filename: "{app}\openeq.exe"; Description: "Launch OpenEQ"; Flags: nowait postinstall skipifsilent; Check: CanLaunchOpenEQ

[Code]
type
  TCableState = (CableUnknown, CableMissing, CableInstalled);

var
  InitialCableState: TCableState;
  CableDownload: TDownloadWizardPage;
  CableRestartRequired: Boolean;

function DetectCable: TCableState;
var
  Locator, Services, Devices: Variant;
begin
  Result := CableUnknown;
  try
    Locator := CreateOleObject('WbemScripting.SWbemLocator');
    Services := Locator.ConnectServer('.', 'root\CIMV2');
    Devices := Services.ExecQuery(
      'SELECT DeviceID FROM Win32_PnPEntity WHERE PNPClass = ''MEDIA''' +
      ' AND Present = TRUE AND Service = ''VBAudioVACMME''');
    if Devices.Count > 0 then
      Result := CableInstalled
    else
      Result := CableMissing;
  except
    Log('VB-CABLE device check failed: ' + GetExceptionMessage);
  end;
end;

procedure InitializeWizard;
begin
  if not WizardSilent then
  begin
    InitialCableState := DetectCable;
    CableDownload := CreateDownloadPage('Downloading VB-CABLE',
      'Setup is downloading the signed VB-Audio driver package.', nil);
  end;
end;

function CanOfferCable: Boolean;
begin
  Result := not WizardSilent and (InitialCableState = CableMissing);
end;

procedure InstallCable;
var
  ArchivePath, PackageDir, DriverSetup: String;
  ExitCode: Integer;
begin
  CableDownload.Clear;
  CableDownload.Add('{#CableUrl}', '{#CableArchive}', '{#CableSha256}');
  CableDownload.Show;
  try
    CableDownload.Download;
  finally
    CableDownload.Hide;
  end;

  ArchivePath := ExpandConstant('{tmp}\{#CableArchive}');
  PackageDir := ExpandConstant('{tmp}\vb-cable');
  if not ForceDirectories(PackageDir) then
    RaiseException('Could not create the temporary VB-CABLE package folder.');
  ExtractArchive(ArchivePath, PackageDir, '', True, nil);
  DriverSetup := AddBackslash(PackageDir) + 'VBCABLE_Setup_x64.exe';
  if not FileExists(DriverSetup) then
    RaiseException('The verified VB-CABLE archive is missing its Windows x64 setup program.');

  if not Exec(DriverSetup, '-i -h', PackageDir, SW_SHOWNORMAL, ewWaitUntilTerminated, ExitCode) then
    RaiseException('Could not start VB-Audio Setup: ' + SysErrorMessage(ExitCode));
  if (ExitCode <> 0) and (ExitCode <> 3010) then
    RaiseException(Format('VB-Audio Setup exited with code %d.', [ExitCode]));

  CableRestartRequired := ExitCode = 3010;
  if DetectCable = CableInstalled then
    CableRestartRequired := True;
  if not CableRestartRequired then
    RaiseException('Windows did not report the VB-CABLE device. If VB-Audio requested a restart, restart Windows before trying again.');
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  Details: String;
begin
  Result := '';
  if WizardSilent or not WizardIsTaskSelected('vbcable') or CableRestartRequired then
    Exit;

  try
    case DetectCable of
      CableMissing: InstallCable;
      CableUnknown: RaiseException('Could not check whether VB-CABLE is already installed.');
    end;
  except
    Details := 'VB-CABLE setup could not be confirmed: ' + GetExceptionMessage;
    Log(Details);
    if MsgBox(Details + #13#10#13#10 +
      'Continue installing OpenEQ without setting up the virtual microphone?',
      mbConfirmation, MB_YESNO or MB_DEFBUTTON2) <> IDYES then
      Result := Details;
  end;
end;

function NeedRestart: Boolean;
begin
  Result := CableRestartRequired;
end;

function CanLaunchOpenEQ: Boolean;
begin
  Result := not CableRestartRequired;
end;
