<#
.SYNOPSIS
  Validate the Freefall MSI statically, or install/upgrade/uninstall it on a
  disposable elevated Windows machine.

.DESCRIPTION
  The default Install action performs the end-to-end check: it installs a
  clean MSI, checks Apps and Features, the payload, PATH, both Start menu
  entries and the bundled brain, then uninstalls it and checks the machine is
  clean again.

  Upgrade installs -PreviousMsi first, upgrades it with the requested MSI,
  checks that the newer version owns the installation, and then uninstalls it.
  RollbackTest installs -PreviousMsi, deliberately supplies a missing
  transform to the newer MSI, and verifies that Windows Installer reports the
  deterministic transform failure while the previous installation remains
  intact. This is an executable failed-upgrade/rollback guard; it does not
  pretend to prove a mid-transaction rollback. Uninstall removes the product
  represented by -Msi. All mutating actions require an already elevated
  PowerShell process; the script never bypasses Windows Installer/UAC and
  never kills msiexec to manufacture a rollback.

  Preflight is safe on a non-admin machine. It opens the MSI database read-only
  through the Windows Installer COM API and checks the product metadata,
  upgrade table, staged payload names, PATH environment row and both Start
  menu shortcut records. It makes no registry, filesystem or installer
  transaction changes. A real rollback still requires an elevated disposable
  Windows runner and a deterministic failed transaction; this script reports
  that boundary instead of pretending that a rejected install is a rollback.

.EXAMPLE
  pwsh clients/windows/packaging/check-msi.ps1 -Msi .\out\Freefall-0.3.0-x64.msi -Action Preflight

.EXAMPLE
  pwsh -File clients/windows/packaging/check-msi.ps1 -Msi .\out\Freefall-0.3.0-x64.msi

.EXAMPLE
  pwsh -File clients/windows/packaging/check-msi.ps1 -Action Upgrade `
    -PreviousMsi .\out\Freefall-0.2.0-x64.msi `
    -Msi .\out\Freefall-0.3.0-x64.msi

.EXAMPLE
  pwsh -File clients/windows/packaging/check-msi.ps1 -Action RollbackTest `
    -PreviousMsi .\out\Freefall-0.2.0-x64.msi `
    -Msi .\out\Freefall-0.3.0-x64.msi
#>
param(
  [Parameter(Mandatory = $true)] [string] $Msi,
  [ValidateSet("Install", "Upgrade", "RollbackTest", "Uninstall", "Preflight")]
  [string] $Action = "Install",
  [string] $PreviousMsi = "",
  # A discoverable alias for callers that prefer a switch to -Action Preflight.
  [switch] $Preflight,
  # Default: the version in the file name build-msi.ps1 gives it.
  [string] $Version = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ($Preflight) { $Action = "Preflight" }

function Resolve-MsiPath([string] $Path) {
  if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
    throw "MSI does not exist: $Path"
  }
  $resolved = (Resolve-Path -LiteralPath $Path).Path
  if ([IO.Path]::GetExtension($resolved) -ine ".msi") {
    throw "not an MSI file: $resolved"
  }
  return $resolved
}

$Msi = Resolve-MsiPath $Msi
if (-not $Version) {
  if ((Split-Path -Leaf $Msi) -notmatch '^WinFall-(\d+\.\d+\.\d+)-x64\.msi$') {
    throw "pass -Version: no version in the file name $Msi"
  }
  $Version = $Matches[1]
}

function Get-MsiDatabase([string] $Path) {
  try {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    return $installer.OpenDatabase($Path, 0) # msidbOpenDatabaseModeReadOnly
  } catch {
    throw "could not open MSI read-only through Windows Installer: $Path. $($_.Exception.Message)"
  }
}

function Get-MsiQueryValues($Database, [string] $Query) {
  $view = $null
  $values = @()
  try {
    $view = $Database.OpenView($Query)
    $null = $view.Execute()
    while ($null -ne ($record = $view.Fetch())) {
      $values += ([string]$record.StringData(1)).Trim()
    }
  } catch {
    throw "MSI database query failed ($Query): $($_.Exception.Message)"
  } finally {
    if ($null -ne $view) { $null = $view.Close() }
  }
  return $values
}

function Get-MsiProperty($Database, [string] $Name) {
  $view = $null
  try {
    # Read this table directly. Keeping the record alive until StringData is
    # copied avoids a WindowsInstaller COM quirk seen when a one-row query is
    # returned through a nested PowerShell array expression.
    $view = $Database.OpenView("SELECT Value FROM Property WHERE Property = '$Name'")
    $null = $view.Execute()
    $record = $view.Fetch()
    if ($null -eq $record) { return "" }
    return ([string]$record.StringData(1)).Trim()
  } catch {
    throw "MSI Property query failed for '$Name': $($_.Exception.Message)"
  } finally {
    if ($null -ne $view) { $null = $view.Close() }
  }
}

function Get-MsiProductCode([string] $Path) {
  $database = Get-MsiDatabase $Path
  $productCode = Get-MsiProperty $database "ProductCode"
  if ([string]::IsNullOrWhiteSpace($productCode)) {
    throw "MSI has no ProductCode: $Path"
  }
  return $productCode
}

function Invoke-MsiStaticChecks([string] $Path, [string] $ExpectedVersion) {
  Write-Host "preflight: read-only MSI inspection"
  $database = Get-MsiDatabase $Path
  $productName = Get-MsiProperty $database "ProductName"
  $manufacturer = Get-MsiProperty $database "Manufacturer"
  $productVersion = Get-MsiProperty $database "ProductVersion"
  if ($productName -cne "WinFall") { throw "preflight: ProductName is '$productName', expected 'WinFall'" }
  if ($manufacturer -cne "WinFall") { throw "preflight: Manufacturer is '$manufacturer', expected 'WinFall'" }
  if ($productVersion -cne $ExpectedVersion) {
    throw "preflight: ProductVersion is '$productVersion', expected '$ExpectedVersion'"
  }

  # WiX MajorUpgrade emits an Upgrade table. Requiring it prevents a package
  # that merely happens to share the current display name from being treated
  # as an upgrade-capable release.
  $upgradeCodes = @(Get-MsiQueryValues $database "SELECT UpgradeCode FROM Upgrade")
  if ($upgradeCodes.Count -lt 1 -or [string]::IsNullOrWhiteSpace($upgradeCodes[0])) {
    throw "preflight: MSI has no Upgrade table entry; major-upgrade behavior is not present"
  }

  $fileRows = @(Get-MsiQueryValues $database "SELECT FileName FROM File")
  $fileNames = @($fileRows | ForEach-Object { ($_ -split '\|') })
  $requiredFiles = @(
    "freefall.cmd", "freefall-brain.cmd", "freefall-windows.exe",
    "WinFall.WindowsShell.exe", "python.exe", "LICENSE.txt"
  )
  if ([version]$ExpectedVersion -ge [version]"0.3.13") { $requiredFiles += "winfall-mcp.cmd" }
  foreach ($required in $requiredFiles) {
    if ($fileNames -notcontains $required) {
      throw "preflight: MSI File table does not contain '$required'"
    }
  }

  $directoryRows = @(Get-MsiQueryValues $database "SELECT DefaultDir FROM Directory WHERE Directory = 'INSTALLFOLDER'")
  if ($directoryRows.Count -ne 1 -or (($directoryRows[0] -split '\|')[-1] -cne "WinFall")) {
    throw "preflight: INSTALLFOLDER is not the expected WinFall directory"
  }

  $environmentValues = @(Get-MsiQueryValues $database "SELECT Value FROM Environment")
  if (-not ($environmentValues | Where-Object { $_.Contains("[INSTALLFOLDER]bin") })) {
    throw "preflight: machine PATH row [INSTALLFOLDER]bin is missing"
  }

  $shortcutRows = @(Get-MsiQueryValues $database "SELECT Name FROM Shortcut")
  $shortcutNames = @($shortcutRows | ForEach-Object { ($_ -split '\|')[-1] })
  foreach ($shortcut in @("WinFall", "WinFall Shell")) {
    if ($shortcutNames -notcontains $shortcut) {
      throw "preflight: Start menu shortcut '$shortcut' is missing"
    }
  }

  Write-Host "preflight: metadata WinFall $productVersion ($manufacturer)"
  Write-Host "preflight: Upgrade table present ($($upgradeCodes.Count) row(s))"
  Write-Host "preflight: required payload, PATH row and Start menu records present"
  Write-Host "preflight: PASS (no install, registry, PATH or filesystem changes)"
}

if ($Action -eq "Preflight") {
  Invoke-MsiStaticChecks $Msi $Version
  return
}

function Assert-Elevated {
  $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
  $principal = New-Object Security.Principal.WindowsPrincipal($identity)
  $admin = [Security.Principal.WindowsBuiltInRole]::Administrator
  if (-not $principal.IsInRole($admin)) {
    throw "-Action $Action requires an elevated PowerShell process because it changes a per-machine MSI install. Re-run PowerShell as Administrator, or use -Action Preflight for safe read-only validation. Windows Installer/UAC was not bypassed."
  }
}

Assert-Elevated
Invoke-MsiStaticChecks $Msi $Version

$Logs = Split-Path -Parent $Msi
$InstallDir = Join-Path $env:ProgramFiles "WinFall"
$Shortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\WinFall.lnk"
$ShellShortcut = Join-Path $env:ProgramData "Microsoft\Windows\Start Menu\Programs\WinFall Shell.lnk"
$UninstallKeys = @(
  "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*",
  "HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*"
)

function Get-AppsEntry {
  @(Get-ItemProperty -Path $UninstallKeys -ErrorAction SilentlyContinue |
    Where-Object { $_.PSObject.Properties["DisplayName"] -and $_.DisplayName -ceq "WinFall" })
}

function Get-MachinePathEntries {
  @(([Environment]::GetEnvironmentVariable("Path", "Machine") + "") -split ";" |
    Where-Object { $_ } | ForEach-Object { $_.TrimEnd("\") })
}

function Invoke-MsiexecRaw([string[]] $Arguments) {
  Write-Host "msiexec $($Arguments -join ' ')"
  $p = Start-Process -FilePath "msiexec.exe" -ArgumentList $Arguments -Wait -PassThru
  return [int]$p.ExitCode
}

function Invoke-Msiexec([string[]] $Arguments) {
  $exitCode = Invoke-MsiexecRaw $Arguments
  # 3010: done, a restart is needed to finish; 1641: done, a restart was started.
  if ($exitCode -notin @(0, 3010, 1641)) {
    throw "msiexec $($Arguments -join ' ') exited with $exitCode"
  }
}

function Invoke-MsiexecExpectedFailure([string[]] $Arguments, [int[]] $ExpectedExitCodes) {
  $exitCode = Invoke-MsiexecRaw $Arguments
  if ($exitCode -notin $ExpectedExitCodes) {
    throw "expected msiexec failure ($($ExpectedExitCodes -join ', ')), got $exitCode"
  }
  Write-Host "expected failed-upgrade result: msiexec exited with $exitCode"
  return $exitCode
}

function Assert-InstalledPayload([string] $ExpectedVersion) {
  $entry = @(Get-AppsEntry)
  if ($entry.Count -ne 1) { throw "Apps and features: expected one WinFall entry, found $($entry.Count)" }
  $entry = $entry[0]
  if ($entry.DisplayVersion -ne $ExpectedVersion) {
    throw "Apps and features: version $($entry.DisplayVersion), expected $ExpectedVersion"
  }
  if ($entry.Publisher -ne "WinFall") { throw "Apps and features: publisher '$($entry.Publisher)'" }
  if (-not ($entry.UninstallString -match "MsiExec\.exe")) {
    throw "Apps and features: no uninstall command ($($entry.UninstallString))"
  }
  Write-Host "Apps and features: $($entry.DisplayName) $($entry.DisplayVersion)"

  $payload = @("freefall.cmd", "freefall-brain.cmd", "bin\freefall-brain.cmd",
      "bin\freefall-windows.exe", "bin\WinFall.WindowsShell.exe",
      "brain\python\python.exe", "LICENSE.txt")
  if ([version]$ExpectedVersion -ge [version]"0.3.13") { $payload += "bin\winfall-mcp.cmd" }
  foreach ($f in $payload) {
    if (-not (Test-Path -LiteralPath (Join-Path $InstallDir $f))) {
      throw "missing after install: $f"
    }
  }

  $BinDir = Join-Path $InstallDir "bin"
  if ((Get-MachinePathEntries) -notcontains $BinDir) { throw "machine PATH is missing $BinDir" }
  Push-Location -LiteralPath $env:TEMP
  $oldPath = $env:Path
  $env:Path = [Environment]::GetEnvironmentVariable("Path", "Machine") + ";" + [Environment]::GetEnvironmentVariable("Path", "User")
  try {
    $pathNames = @("freefall-brain.cmd", "freefall-windows.exe")
    if ([version]$ExpectedVersion -ge [version]"0.3.13") { $pathNames += "winfall-mcp.cmd" }
    foreach ($Name in $pathNames) {
      $found = @(& where.exe $Name 2>$null)
      if ($LASTEXITCODE -ne 0 -or -not $found) { throw "$Name is not on PATH after install" }
      $want = Join-Path $BinDir $Name
      if ($found[0].Trim() -ne $want) { throw "$Name resolves to '$($found[0])', expected '$want'" }
      Write-Host "on PATH: $Name -> $($found[0])"
    }
    $help = & cmd.exe /d /c "freefall-brain.cmd --help" | Out-String
    if ($LASTEXITCODE -ne 0 -or $help -notmatch "usage") {
      throw "freefall-brain.cmd --help by name failed: $help"
    }
    Write-Host "freefall-brain.cmd by name: starts the brain"
  } finally {
    $env:Path = $oldPath
    Pop-Location
  }

  $launcher = [IO.File]::ReadAllText((Join-Path $InstallDir "freefall.cmd"))
  if ($launcher -match "[^\r]`n") { throw "freefall.cmd was installed with LF-only line ends" }

  if (-not (Test-Path -LiteralPath $Shortcut)) { throw "no Start menu entry at $Shortcut" }
  $link = (New-Object -ComObject WScript.Shell).CreateShortcut($Shortcut)
  $want = Join-Path $InstallDir "freefall.cmd"
  if ($link.TargetPath -ne $want) { throw "the Start menu entry points at '$($link.TargetPath)', expected '$want'" }
  Write-Host "Start menu: WinFall -> $($link.TargetPath)"

  if (-not (Test-Path -LiteralPath $ShellShortcut)) { throw "no WPF shell Start menu entry at $ShellShortcut" }
  $shellLink = (New-Object -ComObject WScript.Shell).CreateShortcut($ShellShortcut)
  $wantShell = Join-Path $InstallDir "bin\WinFall.WindowsShell.exe"
  if ($shellLink.TargetPath -ne $wantShell) {
    throw "the WPF shell Start menu entry points at '$($shellLink.TargetPath)', expected '$wantShell'"
  }
  Write-Host "Start menu: WinFall Shell -> $($shellLink.TargetPath)"

  $python = Join-Path $InstallDir "brain\python\python.exe"
  & $python -I -B -c "import freefall.cli, pywintypes, win32api, win32con, win32job, mcp.os.win32.utilities; print('installed brain imports')"
  if ($LASTEXITCODE -ne 0) { throw "the installed brain does not import" }
}

function Assert-Uninstalled {
  if (Get-AppsEntry) { throw "Apps and features still lists WinFall after uninstall" }
  if (Test-Path -LiteralPath $Shortcut) { throw "the Start menu entry is still there after uninstall" }
  if (Test-Path -LiteralPath $ShellShortcut) { throw "the WPF shell Start menu entry is still there after uninstall" }
  if (Test-Path -LiteralPath $InstallDir) { throw "$InstallDir is still there after uninstall" }
  $binDir = Join-Path $InstallDir "bin"
  if ((Get-MachinePathEntries) -contains $binDir) { throw "machine PATH still has $binDir after uninstall" }
}

function Test-FreefallResidue {
  if (@(Get-AppsEntry).Count -gt 0) { return $true }
  if (Test-Path -LiteralPath $InstallDir) { return $true }
  if (Test-Path -LiteralPath $Shortcut) { return $true }
  if (Test-Path -LiteralPath $ShellShortcut) { return $true }
  $binDir = Join-Path $InstallDir "bin"
  return ((Get-MachinePathEntries) -contains $binDir)
}

function Get-InstalledProductCode {
  $entries = @(Get-AppsEntry)
  if ($entries.Count -ne 1) { return "" }
  $entry = $entries[0]
  if ($entry.PSObject.Properties["PSChildName"] -and
      $entry.PSChildName -match '^\{[0-9A-Fa-f-]+\}$') {
    return [string]$entry.PSChildName
  }
  return ""
}

function Remove-FreefallInstallation([string] $Package, [string] $LogName, [string] $Context) {
  $errors = @()
  $logPath = Join-Path $Logs $LogName

  # Use Windows Installer for recovery; never delete files or registry keys
  # directly. A ProductCode fallback handles a changed cached package identity.
  try {
    $exitCode = Invoke-MsiexecRaw @("/x", "`"$Package`"", "/qn", "/norestart", "/l*v", "`"$logPath`"")
    if ($exitCode -notin @(0, 1605, 3010, 1641)) {
      throw "msiexec uninstall exited with $exitCode"
    }
  } catch {
    $errors += "package uninstall: $($_.Exception.Message)"
  }

  if (Test-FreefallResidue) {
    $productCode = Get-InstalledProductCode
    if ($productCode) {
      try {
        Write-Host "cleanup recovery: uninstalling installed ProductCode $productCode"
        $recoveryLog = Join-Path $Logs ($LogName -replace '\.log$', '-recovery.log')
        Invoke-Msiexec @("/x", $productCode, "/qn", "/norestart", "/l*v", "`"$recoveryLog`"")
      } catch {
        $errors += "ProductCode recovery: $($_.Exception.Message)"
      }
    }
  }

  try {
    Assert-Uninstalled
  } catch {
    $errors += "residue check: $($_.Exception.Message)"
  }

  if ($errors.Count -gt 0) {
    throw "$Context cleanup/recovery failed. No manual deletion was attempted. $($errors -join ' | ')"
  }
}

function Install-AndCheck([string] $Package, [string] $ExpectedVersion, [string] $LogName) {
  Invoke-Msiexec @("/i", "`"$Package`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs $LogName)`"")
  Assert-InstalledPayload $ExpectedVersion
}

function Uninstall-AndCheck([string] $Package, [string] $LogName) {
  Invoke-Msiexec @("/x", "`"$Package`"", "/qn", "/norestart", "/l*v", "`"$(Join-Path $Logs $LogName)`"")
  Assert-Uninstalled
}

if ($Action -eq "Uninstall") {
  if (-not (Get-AppsEntry)) { throw "Uninstall action: Freefall is not installed" }
  Write-Host "uninstall"
  Remove-FreefallInstallation $Msi "uninstall.log" "uninstall"
  Write-Host "uninstall check: PASS"
  return
}

if (Test-FreefallResidue) {
    throw "WinFall is already installed on this machine; $Action needs a clean disposable machine"
}

if ($Action -in @("Upgrade", "RollbackTest")) {
  if ([string]::IsNullOrWhiteSpace($PreviousMsi)) {
    throw "-Action $Action requires -PreviousMsi; no existing product is guessed or modified"
  }
  $PreviousMsi = Resolve-MsiPath $PreviousMsi
  if ($PreviousMsi -eq $Msi) { throw "-PreviousMsi must be a different MSI from -Msi" }
  if ((Split-Path -Leaf $PreviousMsi) -notmatch '^WinFall-(\d+\.\d+\.\d+)-x64\.msi$') {
    throw "could not infer the previous version from $PreviousMsi"
  }
  $previousVersion = $Matches[1]
  Invoke-MsiStaticChecks $PreviousMsi $previousVersion
  $previousProductCode = Get-MsiProductCode $PreviousMsi
  $currentProductCode = Get-MsiProductCode $Msi
  if ($previousProductCode -ceq $currentProductCode) {
    throw "the two MSI fixtures have the same ProductCode; use distinct releases for $Action"
  }

  if ($Action -eq "RollbackTest") {
    try {
      Write-Host "install previous version $previousVersion for deterministic failed-upgrade test"
      Install-AndCheck $PreviousMsi $previousVersion "rollback-previous-install.log"

      $missingTransform = Join-Path $Logs "__winfall_missing_rollback_test__.mst"
      if (Test-Path -LiteralPath $missingTransform) {
        throw "rollback test fixture collision: remove $missingTransform and retry"
      }
      $rollbackLog = Join-Path $Logs "rollback-failed-upgrade.log"
      Write-Host "rollback test: invoking $Version with a deliberately missing transform"
      $null = Invoke-MsiexecExpectedFailure @(
        "/i", "`"$Msi`"", "TRANSFORMS=`"$missingTransform`"",
        "/qn", "/norestart", "/l*v", "`"$rollbackLog`"") @(1624)
      Assert-InstalledPayload $previousVersion
      Write-Host "rollback test: PASS (deterministic failed upgrade left $previousVersion installed)"
      Write-Host "rollback test: this does not claim a mid-transaction rollback; that still needs an elevated fixture that fails after MSI mutation"
    } finally {
      if (Test-FreefallResidue) {
        Write-Host "cleanup after rollback test"
        Remove-FreefallInstallation $Msi "rollback-cleanup.log" "rollback test"
      }
    }
    return
  }

  try {
    Write-Host "install previous version $previousVersion"
    Install-AndCheck $PreviousMsi $previousVersion "upgrade-previous-install.log"
    Write-Host "upgrade to $Version"
    Install-AndCheck $Msi $Version "upgrade.log"
    Write-Host "upgrade check: PASS"
  } finally {
    if (Test-FreefallResidue) {
      Write-Host "cleanup after upgrade check"
      Remove-FreefallInstallation $Msi "upgrade-cleanup.log" "upgrade check"
    }
  }
  return
}

try {
  Write-Host "install"
  Install-AndCheck $Msi $Version "install.log"
  Write-Host "install check: PASS"
} finally {
  if (Test-FreefallResidue) {
    Write-Host "cleanup after install check"
    Remove-FreefallInstallation $Msi "uninstall.log" "install check"
  }
}
