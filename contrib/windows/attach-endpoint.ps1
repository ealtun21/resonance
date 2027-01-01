# Attach the Resonance APO to ONE render endpoint, by registry GUID, so a DAC or a
# Bluetooth headset that was added after the install gets the EQ WITHOUT re-running
# the installer. It needs administrator rights: the daemon runs it for every newly
# appeared render device, which works only when the daemon itself is elevated (a PC
# with UAC switched off); on any other PC the app offers to run it and Windows asks
# the user. Scope is deliberately narrow vs install-apo.ps1: it does NOT register
# the COM CLSID / APO catalog / DisableProtectedAudioDG (those are global, set once
# at install). Like the installer it restarts audiosrv after a new attach: the audio
# service reads an endpoint's effect slots when the device arrives, so a slot
# written later is not used until then (seen on Windows 10 21H2: restarting or
# re-enabling only the endpoint is not enough; plugging the device in again is).
[CmdletBinding()]
param([string] $EndpointGuid = $env:RESONANCE_ATTACH_GUID)
$ErrorActionPreference = 'Continue'
if (-not $EndpointGuid) { Write-Output 'attach-endpoint: no endpoint guid'; exit 1 }

$clsid       = '{7C3D2A1E-9B6F-4E2A-8D5C-1F0A3B4C5D6E}'
$backupRoot  = 'HKLM:\SOFTWARE\Resonance\ApoBackup'
$fx          = '{D04E05A6-594B-4FB6-A80D-01AF5EED7D1D}'   # PKEY_FX_*  ,1/,2 legacy  ,5/,6/,7 SFX/MFX/EFX
$mode        = '{D3993A3F-99C2-4402-B5EC-A92A0367664B}'
$defaultMode = '{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}'
$combinedNm  = '{b3f8fa53-0004-438e-9003-51a46e139bfc},41'
$renderSub   = 'SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render'
$render      = "HKLM:\$renderSub"
$g           = $EndpointGuid
$allSlots    = '1','2','5','6','7'
$fxp         = "$render\$g\FxProperties"

# Fast path: already carries our CLSID in any slot -> nothing to do (cheap, no
# ownership churn on daemon startup re-scans).
$cur0 = Get-ItemProperty -Path $fxp -EA SilentlyContinue
if ($cur0 -and ($allSlots | Where-Object { $cur0."$fx,$_" -eq $clsid })) {
  Write-Output "attach-endpoint: already attached $g"; exit 0
}

# Say so in one line instead of failing halfway through the ownership change.
if (-not ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
  Write-Output "attach-endpoint: needs administrator rights $g"; exit 2
}

# --- privileges to take ownership of SYSTEM-owned MMDevices keys ---
Add-Type @"
using System;
using System.Runtime.InteropServices;
public static class PrivAE {
  [StructLayout(LayoutKind.Sequential)] public struct LUID { public uint Lo; public int Hi; }
  [StructLayout(LayoutKind.Sequential)] public struct LAA { public LUID Luid; public uint Attr; }
  [StructLayout(LayoutKind.Sequential)] public struct TP { public uint Count; public LAA Priv; }
  [DllImport("advapi32.dll", SetLastError=true)] public static extern bool OpenProcessToken(IntPtr h, uint a, out IntPtr t);
  [DllImport("advapi32.dll", SetLastError=true)] public static extern bool LookupPrivilegeValue(string s, string n, out LUID l);
  [DllImport("advapi32.dll", SetLastError=true)] public static extern bool AdjustTokenPrivileges(IntPtr t, bool d, ref TP n, uint len, IntPtr p, IntPtr r);
  [DllImport("kernel32.dll")] public static extern IntPtr GetCurrentProcess();
  public static void Enable(string name){ IntPtr tok; OpenProcessToken(GetCurrentProcess(),0x28,out tok); LUID l; LookupPrivilegeValue(null,name,out l); TP tp; tp.Count=1; tp.Priv.Luid=l; tp.Priv.Attr=2; AdjustTokenPrivileges(tok,false,ref tp,0,IntPtr.Zero,IntPtr.Zero); }
}
"@
[PrivAE]::Enable('SeTakeOwnershipPrivilege'); [PrivAE]::Enable('SeRestorePrivilege'); [PrivAE]::Enable('SeBackupPrivilege')
$admins = New-Object System.Security.Principal.SecurityIdentifier('S-1-5-32-544')

function Grant-Key([string]$sub) {
  if (-not (Test-Path "HKLM:\$sub")) { return }
  $k = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($sub,
        [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree,
        [System.Security.AccessControl.RegistryRights]::TakeOwnership)
  $a = $k.GetAccessControl([System.Security.AccessControl.AccessControlSections]::None)
  $a.SetOwner($admins); $k.SetAccessControl($a); $k.Close()
  $k = [Microsoft.Win32.Registry]::LocalMachine.OpenSubKey($sub,
        [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree,
        [System.Security.AccessControl.RegistryRights]::ChangePermissions)
  $a = $k.GetAccessControl()
  $rule = New-Object System.Security.AccessControl.RegistryAccessRule($admins,'FullControl','ContainerInherit','None','Allow')
  $a.AddAccessRule($rule); $k.SetAccessControl($a); $k.Close()
}

try {
  Grant-Key "$renderSub\$g"
  if (Test-Path $fxp) { Grant-Key "$renderSub\$g\FxProperties" } else { New-Item -Path $fxp -EA Stop | Out-Null }

  # back up the original slots so uninstall-apo can restore them
  $bk = "$backupRoot\$g"
  if (-not (Test-Path $bk)) {   # an existing backup is the pre-install original: never overwrite it
    New-Item -Force -Path $bk | Out-Null
    foreach ($slot in $allSlots) {
      $name = "$fx,$slot"
      $orig = (Get-ItemProperty -Path $fxp -Name $name -EA SilentlyContinue).$name
      if ($null -ne $orig) { Set-ItemProperty -Path $bk -Name $name -Value $orig } else { Set-ItemProperty -Path $bk -Name $name -Value '<none>' }
    }
  }

  # pick exactly ONE slot from what the driver provides (matches install-apo.ps1)
  $cur = Get-ItemProperty -Path $fxp -EA SilentlyContinue
  $hasLegacy = ($null -ne $cur."$fx,1") -or ($null -ne $cur."$fx,2")
  $hasModern = ($null -ne $cur."$fx,5") -or ($null -ne $cur."$fx,6") -or ($null -ne $cur."$fx,7")
  $combined  = $null -ne (Get-ItemProperty -Path "$render\$g\Properties" -Name $combinedNm -EA SilentlyContinue).$combinedNm
  if ($hasLegacy -and -not $hasModern) { $writeSlots = , '2' }
  elseif ($combined)                   { $writeSlots = , '6' }
  else                                 { $writeSlots = , '7' }

  foreach ($slot in $allSlots) {
    $name = "$fx,$slot"; $mname = "$mode,$slot"
    if ($writeSlots -contains $slot) {
      Set-ItemProperty -Path $fxp -Name $name -Value $clsid
      New-ItemProperty -Force -Path $fxp -Name $mname -PropertyType MultiString -Value @($defaultMode) | Out-Null
    } else {
      if ($null -ne (Get-ItemProperty -Path $fxp -Name $name  -EA SilentlyContinue).$name)  { Remove-ItemProperty -Path $fxp -Name $name  -EA SilentlyContinue }
      if ($null -ne (Get-ItemProperty -Path $fxp -Name $mname -EA SilentlyContinue).$mname) { Remove-ItemProperty -Path $fxp -Name $mname -EA SilentlyContinue }
    }
  }
  $rb = (Get-ItemProperty -Path $fxp -Name "$fx,$($writeSlots[0])" -EA SilentlyContinue)."$fx,$($writeSlots[0])"
  if ($rb -eq $clsid) {
    Write-Output "attach-endpoint: attached+verified $g mode=$($writeSlots -join '+')"
    Restart-Service audiosrv -Force -EA SilentlyContinue
  }
  else { Write-Output "attach-endpoint: READ-BACK MISMATCH $g got '$rb'" }
} catch {
  Write-Output "attach-endpoint: FAILED $g : $($_.Exception.Message)"
}
