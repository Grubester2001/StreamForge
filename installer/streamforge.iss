; =============================================================================
; Inno Setup script for the Windows installer (Inno Setup 6.1 or newer).
;
; Build it after `cargo build --release`:
;
;   iscc /DAppVersion=1.10.0 installer\streamforge.iss
;
; It writes installer\Output\streamforge-<version>-windows-x64-setup.exe.
; The Release workflow (.github/workflows/release.yml) does this for every
; tag.
;
; What it does beyond copying the .exe:
;   * Installs for the current user by default (no administrator prompt);
;     the first page offers "all users" too.
;   * Checks for the WebView2 runtime the app draws its pages with. Windows
;     11 ships it; on a Windows 10 PC without it, the installer downloads
;     Microsoft's small WebView2 setup and runs it.
;   * Leaves the settings and sign-ins in %APPDATA%\streamforge and
;     %LOCALAPPDATA%\streamforge on uninstall, so a reinstall keeps them.
; =============================================================================

#ifndef AppVersion
  #error Pass the version: iscc /DAppVersion=1.10.0 installer\streamforge.iss
#endif

#define AppName "StreamForge"
#define AppExe "streamforge.exe"
#define AppPublisher "Brandon Graeber"
#define AppUrl "https://github.com/Grubester2001/StreamForge"

[Setup]
; A fixed id: every version upgrades the same installation in place.
AppId={{6F0C5D2E-8B1A-4C7F-9E3D-2A5B7C9D1E4F}
AppName={#AppName}
AppVersion={#AppVersion}
AppVerName={#AppName} {#AppVersion}
AppPublisher={#AppPublisher}
AppPublisherURL={#AppUrl}
AppSupportURL={#AppUrl}/issues
AppUpdatesURL={#AppUrl}/releases
DefaultDirName={autopf}\{#AppName}
DefaultGroupName={#AppName}
DisableProgramGroupPage=yes
LicenseFile=..\LICENSE-MIT
; Per-user by default; the user may choose an all-users install instead.
PrivilegesRequired=lowest
PrivilegesRequiredOverridesAllowed=dialog
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible
MinVersion=10.0
SetupIconFile=..\assets\icon.ico
UninstallDisplayIcon={app}\{#AppExe}
OutputDir=Output
OutputBaseFilename=streamforge-{#AppVersion}-windows-x64-setup
Compression=lzma2/max
SolidCompression=yes
WizardStyle=modern
; Close a running copy (through Windows' Restart Manager) before replacing it.
CloseApplications=yes

[Tasks]
Name: "desktopicon"; Description: "{cm:CreateDesktopIcon}"; GroupDescription: "{cm:AdditionalIcons}"; Flags: unchecked

[Files]
Source: "..\target\release\{#AppExe}"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-MIT"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\LICENSE-APACHE"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\THIRD-PARTY-NOTICES.md"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\README.md"; DestDir: "{app}"; Flags: ignoreversion

[Icons]
Name: "{autoprograms}\{#AppName}"; Filename: "{app}\{#AppExe}"
Name: "{autodesktop}\{#AppName}"; Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Run]
Filename: "{app}\{#AppExe}"; Description: "{cm:LaunchProgram,{#AppName}}"; Flags: nowait postinstall skipifsilent

[Code]
const
  { The WebView2 runtime's id in EdgeUpdate's registry keys. }
  WebView2ClientKey = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}';
  { Microsoft's "Evergreen Bootstrapper": a small setup that downloads
    and installs the current runtime. }
  WebView2SetupUrl = 'https://go.microsoft.com/fwlink/p/?LinkId=2124703';
  WebView2SetupFile = 'MicrosoftEdgeWebview2Setup.exe';

var
  DownloadPage: TDownloadWizardPage;

{ True if the version in `Root\Key` names an installed runtime. }
function HasRuntimeVersion(Root: Integer; Key: String): Boolean;
var
  Version: String;
begin
  Result := RegQueryStringValue(Root, Key, 'pv', Version)
    and (Version <> '') and (Version <> '0.0.0.0');
end;

{ True if the WebView2 runtime is installed for this machine or this user. }
function WebView2Installed(): Boolean;
begin
  Result := HasRuntimeVersion(HKLM, 'SOFTWARE\WOW6432Node\' + WebView2ClientKey)
    or HasRuntimeVersion(HKLM, 'SOFTWARE\' + WebView2ClientKey)
    or HasRuntimeVersion(HKCU, 'Software\' + WebView2ClientKey);
end;

procedure InitializeWizard();
begin
  DownloadPage := CreateDownloadPage(SetupMessage(msgWizardPreparing),
    'Downloading the Microsoft WebView2 runtime, which StreamForge needs...', nil);
end;

{ Before installing: fetch and run the WebView2 setup if the runtime is
  missing. A failure is reported but does not stop the install; the app
  then explains on start that WebView2 is needed. }
function NextButtonClick(CurPageID: Integer): Boolean;
var
  ResultCode: Integer;
begin
  Result := True;
  if (CurPageID <> wpReady) or WebView2Installed() then
    Exit;

  DownloadPage.Clear;
  DownloadPage.Add(WebView2SetupUrl, WebView2SetupFile, '');
  DownloadPage.Show;
  try
    try
      DownloadPage.Download;
      if not Exec(ExpandConstant('{tmp}\' + WebView2SetupFile), '/silent /install', '',
        SW_HIDE, ewWaitUntilTerminated, ResultCode) or (ResultCode <> 0) then
        SuppressibleMsgBox('The WebView2 runtime could not be installed (code '
          + IntToStr(ResultCode) + '). Install it from '
          + 'https://developer.microsoft.com/microsoft-edge/webview2/ before starting StreamForge.',
          mbError, MB_OK, IDOK);
    except
      SuppressibleMsgBox('The WebView2 runtime could not be downloaded: '
        + GetExceptionMessage + '. Install it from '
        + 'https://developer.microsoft.com/microsoft-edge/webview2/ before starting StreamForge.',
        mbError, MB_OK, IDOK);
    end;
  finally
    DownloadPage.Hide;
  end;
end;
