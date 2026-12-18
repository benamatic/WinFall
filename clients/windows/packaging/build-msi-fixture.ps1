<#
.SYNOPSIS
  Build an isolated previous-version MSI fixture for upgrade testing.

.DESCRIPTION
  Copies the checkout to a temporary build root, runs the pinned MSI build
  pipeline there with the requested fixture version, and copies only the
  resulting MSI to a dedicated fixture directory. The current checkout's
  packaging\out release artifact is never overwritten.
#>
param(
  [ValidatePattern('^\d+\.\d+\.\d+$')] [string] $Version = '0.2.0',
  [string] $HostPython = 'python',
  [string] $OutputDirectory = '',
  [switch] $KeepBuildRoot
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

# The normal build is often invoked from a fresh PowerShell where rustup and
# the user-local .NET SDK are installed but not yet present in PATH.
$ToolBins = @(
  (Join-Path $HOME '.cargo\bin'),
  (Join-Path $HOME '.dotnet')
) | Where-Object { Test-Path -LiteralPath $_ -PathType Container }
if ($ToolBins.Count -gt 0) {
  $env:Path = (($ToolBins + ($env:Path -split ';')) | Select-Object -Unique) -join ';'
}

$Here = $PSScriptRoot
$Root = (Resolve-Path -LiteralPath (Join-Path $Here '..\..\..')).Path
$Out = Join-Path $Here 'out'
if ([string]::IsNullOrWhiteSpace($OutputDirectory)) {
  $OutputDirectory = Join-Path $Out ('fixtures\' + $Version)
}
$OutputDirectory = [IO.Path]::GetFullPath($OutputDirectory)
$CurrentRelease = [IO.Path]::GetFullPath((Join-Path $Out 'WinFall-0.3.0-x64.msi'))

if ($OutputDirectory -eq [IO.Path]::GetFullPath($Out)) {
  throw 'OutputDirectory must be a dedicated fixture directory, not packaging\out'
}
if ($OutputDirectory -eq [IO.Path]::GetFullPath((Split-Path -Parent $CurrentRelease))) {
  throw 'OutputDirectory must not be the current release output directory'
}

$BuildRoot = Join-Path ([IO.Path]::GetTempPath()) ('freefall-msi-fixture-' + [guid]::NewGuid().ToString('N'))
$BuildRepo = Join-Path $BuildRoot 'repo'
$BuildPackaging = Join-Path $BuildRepo 'clients\windows\packaging'
$FixtureMsi = Join-Path $OutputDirectory ('WinFall-' + $Version + '-x64.msi')

try {
  New-Item -ItemType Directory -Force -Path $BuildRepo | Out-Null
  Write-Host "copying isolated source to $BuildRoot"
  & robocopy.exe $Root $BuildRepo /E /R:1 /W:1 /NFL /NDL /NJH /NJS `
    /XD (Join-Path $Root '.git') `
        (Join-Path $Root 'clients\target') `
        (Join-Path $Root 'clients\windows\packaging\out') `
        (Join-Path $Root 'clients\windows-shell\bin') `
        (Join-Path $Root 'clients\windows-shell\obj') `
    /XF '*.pyc' '*.pyo'
  if ($LASTEXITCODE -gt 7) { throw "robocopy failed with exit code $LASTEXITCODE" }

  $BuildScript = Join-Path $BuildPackaging 'build-msi.ps1'
  if (-not (Test-Path -LiteralPath $BuildScript -PathType Leaf)) {
    throw 'isolated build does not contain build-msi.ps1'
  }
  Write-Host "building fixture Freefall $Version"
  & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $BuildScript `
    -HostPython $HostPython -Version $Version
  if ($LASTEXITCODE -ne 0) { throw "isolated MSI build failed with exit code $LASTEXITCODE" }

  $Built = Join-Path $BuildPackaging ('out\WinFall-' + $Version + '-x64.msi')
  if (-not (Test-Path -LiteralPath $Built -PathType Leaf)) {
    throw "isolated build did not produce $Built"
  }
  New-Item -ItemType Directory -Force -Path $OutputDirectory | Out-Null
  Copy-Item -LiteralPath $Built -Destination $FixtureMsi -Force
  if ([IO.Path]::GetFullPath($FixtureMsi) -eq $CurrentRelease) {
    throw 'fixture output would overwrite the current release artifact'
  }
  $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $FixtureMsi).Hash
  Write-Host "fixture $FixtureMsi"
  Write-Host "sha256 $hash"
} finally {
  if (-not $KeepBuildRoot -and (Test-Path -LiteralPath $BuildRoot)) {
    Remove-Item -LiteralPath $BuildRoot -Recurse -Force
  } elseif (Test-Path -LiteralPath $BuildRoot) {
    Write-Host "kept isolated build root $BuildRoot"
  }
}
