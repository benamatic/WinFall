<#
.SYNOPSIS
  Generate a local Windows speech-synthesis WAV fixture.

.DESCRIPTION
  Uses the installed Windows System.Speech/SAPI voice to synthesize Text into
  a new 16-bit PCM mono WAV file. The script makes no network calls, never
  overwrites an existing file, and validates the RIFF format before reporting
  success. It is intended for feeding the Windows audio-pipeline tests.

  Windows PowerShell 5.1 is supported. The output parent directory is created
  when it does not already exist; existing files and directories are never
  removed or modified.

.EXAMPLE
  powershell.exe -ExecutionPolicy Bypass -File .\generate-tts-fixture.ps1 `
    -Text 'WinFall microphone pipeline test' `
    -OutputPath .\out\tts-fixture.wav
#>
[CmdletBinding()]
param(
  [Parameter(Mandatory = $true)]
  [ValidateNotNullOrEmpty()]
  [string] $Text,

  [Parameter(Mandatory = $true)]
  [ValidateNotNullOrEmpty()]
  [string] $OutputPath
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Read-Ascii([System.IO.BinaryReader] $Reader, [int] $Count) {
  $bytes = $Reader.ReadBytes($Count)
  if ($bytes.Length -ne $Count) {
    throw "WAV header ended unexpectedly while reading $Count bytes."
  }
  return [Text.Encoding]::ASCII.GetString($bytes)
}

function Get-WavFormat([string] $Path) {
  $stream = New-Object System.IO.FileStream(
    $Path,
    [System.IO.FileMode]::Open,
    [System.IO.FileAccess]::Read,
    [System.IO.FileShare]::Read
  )
  $reader = New-Object System.IO.BinaryReader($stream)
  try {
    if ($stream.Length -lt 44) {
      throw 'Generated file is too short to be a WAV file.'
    }
    if ((Read-Ascii $reader 4) -ne 'RIFF') {
      throw 'Generated file does not contain a RIFF header.'
    }
    [void] $reader.ReadUInt32()
    if ((Read-Ascii $reader 4) -ne 'WAVE') {
      throw 'Generated file does not contain a WAVE signature.'
    }

    $formatFound = $false
    $dataFound = $false
    $audioFormat = 0
    $channels = 0
    $sampleRate = 0
    $bitsPerSample = 0
    $dataBytes = 0

    while ($stream.Position + 8 -le $stream.Length) {
      $chunkId = Read-Ascii $reader 4
      $chunkSize = [int64] $reader.ReadUInt32()
      $chunkEnd = $stream.Position + $chunkSize
      if ($chunkEnd -gt $stream.Length) {
        throw "WAV chunk '$chunkId' extends beyond the file." 
      }

      if ($chunkId -eq 'fmt ') {
        if ($chunkSize -lt 16) {
          throw 'WAV format chunk is too short.'
        }
        $audioFormat = $reader.ReadUInt16()
        $channels = $reader.ReadUInt16()
        $sampleRate = $reader.ReadInt32()
        [void] $reader.ReadInt32()
        [void] $reader.ReadUInt16()
        $bitsPerSample = $reader.ReadUInt16()
        $formatFound = $true
      } elseif ($chunkId -eq 'data') {
        $dataBytes = $chunkSize
        $dataFound = $true
      }

      [void] $stream.Seek($chunkEnd, [System.IO.SeekOrigin]::Begin)
      if ($formatFound -and $dataFound) {
        break
      }
    }

    if (-not $formatFound -or -not $dataFound) {
      throw 'Generated WAV is missing a format or data chunk.'
    }

    [pscustomobject] @{
      AudioFormat = $audioFormat
      Channels = $channels
      SampleRate = $sampleRate
      BitsPerSample = $bitsPerSample
      DataBytes = $dataBytes
    }
  } finally {
    $reader.Dispose()
    $stream.Dispose()
  }
}

if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) {
  throw 'This fixture generator requires Windows PowerShell/System.Speech.'
}

$resolvedOutput = [IO.Path]::GetFullPath($OutputPath)
if ([IO.Path]::GetExtension($resolvedOutput) -ine '.wav') {
  throw "OutputPath must have a .wav extension: $resolvedOutput"
}
if (Test-Path -LiteralPath $resolvedOutput) {
  throw "Refusing to overwrite existing output: $resolvedOutput"
}

$parent = Split-Path -Parent $resolvedOutput
if (-not (Test-Path -LiteralPath $parent -PathType Container)) {
  [void] (New-Item -ItemType Directory -Path $parent)
}

Add-Type -AssemblyName System.Speech
$synthesizer = New-Object System.Speech.Synthesis.SpeechSynthesizer
$format = New-Object System.Speech.AudioFormat.SpeechAudioFormatInfo(
  16000,
  [System.Speech.AudioFormat.AudioBitsPerSample]::Sixteen,
  [System.Speech.AudioFormat.AudioChannel]::Mono
)

try {
  $synthesizer.SetOutputToWaveFile($resolvedOutput, $format)
  $synthesizer.Speak($Text)
  $synthesizer.SetOutputToNull()
} finally {
  $synthesizer.Dispose()
}

if (-not (Test-Path -LiteralPath $resolvedOutput -PathType Leaf)) {
  throw "Speech synthesis did not create the requested output: $resolvedOutput"
}

$wav = Get-WavFormat $resolvedOutput
if ($wav.AudioFormat -ne 1 -or
    $wav.Channels -ne 1 -or
    $wav.SampleRate -ne 16000 -or
    $wav.BitsPerSample -ne 16 -or
    $wav.DataBytes -le 0) {
  throw (
    'Generated WAV format was unexpected: audioFormat={0}, channels={1}, sampleRate={2}, bitsPerSample={3}, dataBytes={4}' -f
    $wav.AudioFormat, $wav.Channels, $wav.SampleRate, $wav.BitsPerSample, $wav.DataBytes
  )
}

$hash = (Get-FileHash -LiteralPath $resolvedOutput -Algorithm SHA256).Hash
$length = (Get-Item -LiteralPath $resolvedOutput).Length
Write-Output ('output: {0}' -f $resolvedOutput)
Write-Output ('format: PCM {0} Hz, {1}-bit, mono' -f $wav.SampleRate, $wav.BitsPerSample)
Write-Output ('bytes: {0}' -f $length)
Write-Output ('sha256: {0}' -f $hash)
