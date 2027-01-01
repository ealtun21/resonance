; Resonance Windows installer (Inno Setup 6).
; Built by CI (.github/workflows/windows.yml): release binaries in target\release
; and the APO DLL (built with a static CRT) are staged next to this script first.
;
; Resonance processes audio with an in-graph Audio Processing Object (APO) that
; the Windows audio engine loads on the active playback device. No virtual cable,
; no kernel driver, no reboot, no manual default-device change.

#define AppName "Resonance"
; CI passes the workspace version with /DAppVersion; 0.0.0 marks a local build.
#ifndef AppVersion
  #define AppVersion "0.0.0"
#endif
#define AppPublisher "Resonance"
#define AppExe "resonance-gui.exe"

[Setup]
AppId={{E3B7C2A1-9F4D-4C6E-8B2A-1D5F7A9C0E11}
AppName={#AppName}
AppVersion={#AppVersion}
AppPublisher={#AppPublisher}
VersionInfoVersion={#AppVersion}
VersionInfoTextVersion={#AppVersion}
VersionInfoProductName={#AppName}
VersionInfoProductVersion={#AppVersion}
VersionInfoCompany={#AppPublisher}
VersionInfoDescription={#AppName} audio equalizer setup
VersionInfoCopyright=Copyright Resonance contributors, licensed under GPL-3.0-or-later
VersionInfoOriginalFileName=resonance-setup.exe
DefaultDirName={autopf}\Resonance
DefaultGroupName=Resonance
UninstallDisplayIcon={app}\{#AppExe}
OutputDir=Output
OutputBaseFilename=resonance-setup
SetupIconFile=resonance.ico
Compression=lzma2
SolidCompression=yes
WizardStyle=modern
PrivilegesRequired=admin
; Setup closes every Resonance process itself in PrepareToInstall (see [Code]).
; Disable the Restart Manager so it never prompts to close the tray: the tray is
; a background winit/tray-icon app with no normal window that responds to a
; graceful-close request, so that prompt could never actually close it.
CloseApplications=no
; Windows 10 1703: the GUI's DirectWrite (IDWriteFactory5) floor.
MinVersion=10.0.15063
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "autostart"; Description: "Start Resonance automatically at logon"; GroupDescription: "Startup:"
Name: "desktopicon"; Description: "Create a desktop shortcut"; GroupDescription: "Shortcuts:"; Flags: unchecked

[Files]
Source: "..\..\target\release\resonanced.exe";    DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\resonance.exe";      DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\resonance-tui.exe";  DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\resonance-gui.exe";  DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\target\release\resonance-tray.exe"; DestDir: "{app}"; Flags: ignoreversion
; The APO DLL is loaded by audiodg.exe from this fixed path (see InprocServer32).
Source: "..\..\target\release\resonance_apo.dll";  DestDir: "{app}"; Flags: ignoreversion
Source: "..\..\crates\resonance-gui\assets\*LICENSE*"; DestDir: "{app}\licenses"; Flags: ignoreversion recursesubdirs
Source: "install-apo.ps1";                         DestDir: "{app}"; Flags: ignoreversion
Source: "uninstall-apo.ps1";                       DestDir: "{app}"; Flags: ignoreversion
; Run by the daemon for a playback device that does not carry the APO yet.
Source: "attach-endpoint.ps1";                     DestDir: "{app}"; Flags: ignoreversion

[InstallDelete]
; Up to 0.11.2 the shortcuts took their icon from this file. Windows keeps showing its
; cached old picture for that path after an update, so they use the icon in the .exe now.
Type: files; Name: "{app}\resonance.ico"

[UninstallDelete]
; What the programs and the APO wrote while running. The user's own settings and
; profiles under {localappdata}\resonance stay.
Type: filesandordirs; Name: "{commonappdata}\Resonance"
Type: files; Name: "{%TEMP}\resonanced.pid"
Type: files; Name: "{%TEMP}\resonanced.lock"
Type: files; Name: "{%TEMP}\resonance.port"
Type: files; Name: "{%TEMP}\resonance-gui.pid"
Type: files; Name: "{%TEMP}\resonance-gui.lock"
Type: files; Name: "{%TEMP}\resonance-tray.pid"
Type: files; Name: "{%TEMP}\resonance-tray.lock"
Type: files; Name: "{%TEMP}\resonance_attach_endpoint.ps1"

[Icons]
Name: "{group}\Resonance";        Filename: "{app}\{#AppExe}"
Name: "{group}\Uninstall Resonance"; Filename: "{uninstallexe}"
Name: "{autodesktop}\Resonance";  Filename: "{app}\{#AppExe}"; Tasks: desktopicon

[Registry]
; Autostart runs ONLY the daemon (GUI-subsystem, no console window) via the same
; HKCU Run value name ("Resonance") that resonance_ipc::service manages — so
; toggling autostart from the GUI/TUI modifies exactly what the installer set.
; uninsdeletevalue removes it on uninstall.
Root: HKCU; Subkey: "Software\Microsoft\Windows\CurrentVersion\Run"; \
    ValueType: string; ValueName: "Resonance"; ValueData: """{app}\resonanced.exe"""; \
    Tasks: autostart; Flags: uninsdeletevalue

[Run]
; Register the APO, attach it to the active playback device(s), and restart the
; audio engine so it takes effect immediately (no reboot).
Filename: "powershell.exe"; \
    Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\install-apo.ps1"" -DllPath ""{app}\resonance_apo.dll"""; \
    StatusMsg: "Installing the Resonance audio processor..."; Flags: runhidden waituntilterminated
; An update has just closed the background service: start it again as the user who
; ran the installer, so the sound is equalized without opening the app first.
Filename: "{app}\resonanced.exe"; Flags: nowait runasoriginaluser skipifsilent; Tasks: autostart
Filename: "{app}\{#AppExe}"; Description: "Launch Resonance now"; Flags: nowait postinstall skipifsilent

[UninstallRun]
; Restore the audio device's original effect chain and unregister the APO.
Filename: "powershell.exe"; \
    Parameters: "-NoProfile -ExecutionPolicy Bypass -File ""{app}\uninstall-apo.ps1"""; \
    Flags: runhidden waituntilterminated; RunOnceId: "RemoveApo"

[Code]
// Force-close every Resonance process so its .exe files are unlocked and can be
// replaced (install) or deleted (uninstall). resonance-tray.exe MUST be listed:
// the tray runs independently of the daemon/GUI, so leaving it out lets it lock
// its own .exe and block the install (and survive an uninstall).
procedure KillResonanceProcesses;
var
  ResultCode: Integer;
begin
  Exec('taskkill.exe',
    '/f /im resonanced.exe /im resonance-gui.exe /im resonance-tui.exe' +
    ' /im resonance-tray.exe /im resonance.exe',
    '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
end;

// The APO DLL may be loaded in audiodg.exe (the audio engine) from a prior
// install, which would block overwriting it ("DeleteFile failed; Access is
// denied"). Stop the audio service before copying files so the DLL is free;
// install-apo.ps1 restarts it afterward.
function PrepareToInstall(var NeedsRestart: Boolean): String;
var
  ResultCode: Integer;
begin
  // Close the running daemon/clients so their .exe files can be replaced.
  KillResonanceProcesses;
  // Stop the audio engine so audiodg.exe releases the APO DLL.
  Exec('net.exe', 'stop audiosrv /y', '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  Result := '';
end;

// The uninstaller has no built-in way to stop running processes, so close them
// before file removal — otherwise the tray/daemon keep running after uninstall
// and their locked .exe files are left behind. usUninstall fires before any
// files are deleted (and before [UninstallRun]).
procedure CurUninstallStepChanged(CurUninstallStep: TUninstallStep);
var
  ResultCode: Integer;
begin
  if CurUninstallStep = usUninstall then
  begin
    KillResonanceProcesses;
    // The tray writes its own HKCU\...\Run "ResonanceTray" value at runtime (see
    // resonance-ipc tray/autostart), which uninsdeletevalue never manages — drop
    // it so uninstall does not leave a dead autostart pointing at the removed
    // tray exe. Also clear the daemon "Resonance" value in case autostart was
    // enabled at runtime rather than via the install task. A missing value makes
    // reg delete return nonzero; ignore it (already gone).
    Exec('reg.exe',
      'delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run"' +
      ' /v ResonanceTray /f',
      '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
    Exec('reg.exe',
      'delete "HKCU\Software\Microsoft\Windows\CurrentVersion\Run"' +
      ' /v Resonance /f',
      '', SW_HIDE, ewWaitUntilTerminated, ResultCode);
  end;
end;
