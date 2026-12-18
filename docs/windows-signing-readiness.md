# Windows signing readiness

This is the production-signing handoff for the Windows x64 release. It is
documentation only: no certificate was imported, no private key was used, and
no artifact was signed while preparing this file.

## Current state

The current packaging path is:

1. `clients/windows/packaging/build-msi.ps1` builds the Rust client, publishes
   the framework-dependent WPF shell, downloads the pinned Python 3.13.17
   embeddable archive, installs the hash-locked brain dependencies, and builds
   `Freefall-<version>-x64.msi` with WiX 5.0.2.
2. The script validates the Python.org and Microsoft Authenticode signatures
   already present in the embedded Python payload. It reports unsigned files,
   but its own comments and final output explicitly say that it does not sign,
   upload, or publish anything.
3. `.github/workflows/release.yml` runs that build, checks the MSI tables and
   install/remove behavior, then copies the MSI to the release artifact. It has
   no Windows certificate, signing, or post-signature verification step.

The checked-in `clients/windows/packaging/update-manifest.json` is a development
fixture. Its Authenticode status is `unsigned-development`, its publisher and
certificate thumbprint are null, its metadata signature is
`unsigned-development`, and its active key is `production-key-pending`. It must
remain inspect-only until both signatures are produced and verified.

## Readiness at a glance

The repository-side preparation is complete. The release is not production
signing-ready until the release owner supplies the identities and private-key
mechanisms listed below.

| Area | Status | Evidence / remaining action |
| --- | --- | --- |
| Reproducible Windows MSI build | Complete | `build-msi.ps1`, pinned Rust/Python/WiX inputs, and the MSI table/install checks are present. |
| Vendor payload verification | Complete | The build validates the embedded Python PE signatures against exact PSF/Microsoft signer maps. |
| Freefall Authenticode signing | Blocked on owner input | No production certificate, publisher identity, timestamp endpoint, or signing service has been selected; the build intentionally emits unsigned Freefall binaries/MSI. |
| Update metadata contract | Complete | `docs/windows-update.md` defines canonical release bytes, Ed25519 fields, key rotation, and fail-closed behavior. |
| Production metadata signature | Blocked on owner input | A private Ed25519 key, public-key distribution/pinning, and the signing mechanism are not present. |
| Post-signing verification procedure | Ready to run | Use the commands in [the verification runbook](#post-signing-verification-runbook) on the exact files that will be published. |
| Release workflow integration | Not implemented | `.github/workflows/release.yml` currently builds, tests, hashes, attests, and uploads the MSI but has no Windows signing step. Add the signing step only after the secret names and certificate policy below are approved. |

“Complete” here means the repository has the checks and handoff needed for the
step; it does not mean that an unsigned development MSI is suitable for
distribution. The only remaining cryptographic work that cannot be completed
from this checkout is the use of the release owner's certificate/private key
and Ed25519 private key.

## Production signing inputs

Two different signatures are required. They must not be conflated:

### 1. Windows Authenticode

Required inputs, to be supplied by the release owner through a protected
Windows CI secret or a managed signing service:

- A production code-signing certificate issued by a Windows-trusted public CA.
  It must be valid at signing time, chain to a trusted root, contain the Code
  Signing EKU (`1.3.6.1.5.5.7.3.3`), and have a private key available to the
  signing service. The certificate subject/organization is the release
  publisher identity and must be selected before release; it is not yet
  defined in this repository.
- A protected PFX/PKCS#12 export and its password, or an equivalent
  hardware-backed/cloud signing credential. The private key must never be
  committed, placed in the MSI, printed in logs, or passed as a command-line
  literal.
- The exact certificate SHA-256 thumbprint to put in the production manifest's
  `authenticode.sha256Thumbprint` field. The existing build script uses SHA-1
  thumbprints only for validating the vendor-signed Python inputs; that is not
  a Freefall production identity.
- SHA-256 file digest signing (`/fd SHA256`) and an RFC 3161 timestamp service,
  with SHA-256 timestamp digest (`/td SHA256`). The timestamp is required so a
  signature remains verifiable after the certificate expires, subject to the
  CA chain and revocation policy.
- The release version and final staged payload. Signing must happen after the
  build has produced the final PE files and MSI and before hashes or release
  metadata are generated.

The Freefall-owned PE files in the staged payload should be identified and
signed by the release job, at minimum:

```text
clients/windows/packaging/out/stage/bin/freefall-windows.exe
clients/windows/packaging/out/stage/bin/WinFall.WindowsShell.exe
```

The job must inventory all other staged `.exe`, `.dll`, and `.sys` files. The
embedded Python files are already checked against the Python Software
Foundation or Microsoft signer maps in `build-msi.ps1`; vendor files must not
be re-signed as Freefall. Any unsigned native third-party dependency needs an
explicit release decision before shipping. The final MSI itself must also be
Authenticode-signed after WiX creates it:

```text
clients/windows/packaging/out/Freefall-<version>-x64.msi
```

The signing operation is not currently implemented in a repository script. A
Windows CI step using the Windows SDK `signtool.exe` would be equivalent to the
following template, with the certificate and password coming from protected
secret material rather than literal values:

```powershell
$signtool = "C:\Path\To\Windows Kits\10\bin\<sdk>\x64\signtool.exe"
$pfx = Join-Path $env:RUNNER_TEMP "freefall-code-signing.pfx"
[IO.File]::WriteAllBytes($pfx, [Convert]::FromBase64String($env:FREEFALL_SIGNING_PFX_B64))

& $signtool sign /fd SHA256 /td SHA256 `
  /tr "https://<approved-rfc3161-timestamp-service>" `
  /f $pfx /p $env:FREEFALL_SIGNING_PFX_PASSWORD `
  /d "Freefall" /du "https://github.com/walidboulanouar/freefall" `
  "<each-approved-Freefall-owned-PE-file>"

& $signtool sign /fd SHA256 /td SHA256 `
  /tr "https://<approved-rfc3161-timestamp-service>" `
  /f $pfx /p $env:FREEFALL_SIGNING_PFX_PASSWORD `
  /d "Freefall" /du "https://github.com/walidboulanouar/freefall" `
  "<repo>\clients\windows\packaging\out\Freefall-<version>-x64.msi"
if ($LASTEXITCODE -ne 0) { throw "Authenticode signing failed" }
Remove-Item -LiteralPath $pfx -Force
```

The URL, certificate identity, publisher string, and approved file inventory
are placeholders until the release owner supplies them. The example is not a
checked-in implementation and must not be copied into a workflow without
secret cleanup, failure cleanup, and certificate-identity checks.

#### Certificate-owner values to fill before signing

Record these values in the protected release environment or signing-service
configuration; do not put private material in this repository:

```text
FREEFALL_SIGNING_PFX_B64       = protected base64 PFX, or replace with HSM/service input
FREEFALL_SIGNING_PFX_PASSWORD  = protected secret, never a literal in a command
FREEFALL_SIGNING_PUBLISHER     = exact signer display name expected by verification
FREEFALL_SIGNING_THUMBPRINT    = SHA-256 certificate thumbprint, uppercase or normalized before compare
FREEFALL_TIMESTAMP_URL         = approved RFC 3161 endpoint
FREEFALL_SIGNTOOL              = pinned Windows SDK signtool.exe path or managed signer command
FREEFALL_ED25519_KEY_ID        = stable production metadata key ID
FREEFALL_ED25519_PUBLIC_KEY    = public key distributed/pinned before first use
FREEFALL_ED25519_PRIVATE_KEY   = protected signing-service input; never a repository file
```

The certificate owner must also decide whether signing is performed by a
temporary PFX on an isolated runner or by a hardware-backed/remote signing
service. If a PFX is used, the job must delete it in an `always`/finally cleanup
step and must prevent command-line and diagnostic logging of its password.

The certificate owner, not the build author, must approve:

- the organization/publisher displayed by Windows;
- the exact certificate thumbprint and Code Signing EKU;
- the timestamp authority and revocation/chain policy;
- the complete list of Freefall-owned PE files allowed to be signed; and
- the Ed25519 key ID, public-key pinning/rotation record, and release channel.

### 2. Signed update metadata

The updater contract in `docs/windows-update.md` requires a separate Ed25519
signature over the deterministic canonical JSON serialization of the release
object with its `signature` member removed. Production inputs are:

- A production Ed25519 private key held outside the repository and a stable
  `keyId`.
- The matching public key distributed through the verifier's pinned key set,
  with its stable key ID published in `keyRotation.acceptedKeyIds` before the
  release uses it. The key-rotation record must itself be authenticated by an
  already trusted key or an equally trusted pinned channel.
- The canonical release fields: version, architecture, minimum Windows build,
  release-notes URI, MSI filename/URI, exact byte size, lowercase SHA-256,
  Authenticode publisher and certificate thumbprint, and rollback relationship.
- A base64url-without-padding Ed25519 signature, with
  `signature.status: "valid"`, `signature.algorithm: "Ed25519"`, the selected
  key ID, and `signedBytes: "canonical-json:release-without-signature"`.

The MSI must be signed and its final size/hash known before this metadata is
created. A metadata signature cannot make an unsigned MSI installable.

## Existing build and CI commands

From the repository root, the local build command used by the Windows
packaging script is:

```powershell
pwsh -File .\clients\windows\packaging\build-msi.ps1 `
  -HostPython python `
  -Version 0.3.0
```

The script's pinned inputs are Rust toolchain `1.98.1` (from the workflows),
Python `3.13.17` with the SHA-256 pin in `build-msi.ps1`, and WiX `5.0.2`. The
host Python must be the same 3.13 minor version. The existing CI/release job
then runs:

```powershell
python -I scripts/ci/check_msi.py tables `
  .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi

pwsh -File .\clients\windows\packaging\check-msi.ps1 `
  -Msi .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi `
  -Version 0.3.0
```

For a tagged release, `.github/workflows/release.yml` derives the version from
`v<major>.<minor>.<patch>`, runs the same build/check sequence on
`windows-latest`, and copies the result to `out/Freefall-windows-x64.msi`.
Signing must be inserted after the MSI build and before the table/install
checks, final SHA-256 generation, artifact upload, and update-manifest signing.

## Required post-signing verification

On the Windows runner, verification must fail the job unless every approved
Freefall-owned PE file and the final MSI has a valid chain, the expected
publisher, the expected certificate thumbprint, and a valid RFC 3161 timestamp:

```powershell
$files = @(
  ".\clients\windows\packaging\out\stage\bin\freefall-windows.exe",
  ".\clients\windows\packaging\out\stage\bin\WinFall.WindowsShell.exe",
  ".\clients\windows\packaging\out\Freefall-0.3.0-x64.msi"
)

foreach ($file in $files) {
  $sig = Get-AuthenticodeSignature -LiteralPath $file
  if ($sig.Status -ne "Valid") { throw "${file}: Authenticode status $($sig.Status)" }
  $sig | Format-List Status,StatusMessage,SignerCertificate,TimeStamperCertificate
}

$signtool = "C:\Path\To\Windows Kits\10\bin\<sdk>\x64\signtool.exe"
foreach ($file in $files) {
  & $signtool verify /pa /all /v $file
  if ($LASTEXITCODE -ne 0) { throw "signtool verification failed: $file" }
}

python -I scripts/ci/check_msi.py tables `
  .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi
pwsh -File .\clients\windows\packaging\check-msi.ps1 `
  -Msi .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi `
  -Action Preflight -Version 0.3.0
Get-FileHash -Algorithm SHA256 `
  .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi
```

The release job must compare the final hash and byte count with the signed
manifest, verify the Ed25519 metadata signature over the exact canonical bytes,
and only then upload the MSI. The existing workflow's `SHA256SUMS`, SBOM, and
build-provenance steps remain useful, but they do not replace Authenticode or
the updater's Ed25519 signature.

## Production completion runbook

Run these steps in order on the isolated Windows release runner. Replace every
`<...>` value; angle-bracket placeholders are deliberately not valid release
values. The commands below assume the repository root is the current directory
and the version is `0.3.0`.

### 1. Establish the protected signing inputs

Prefer a managed signer/HSM. If the approved path is a PFX, provide it only as
protected environment variables and materialize it in the runner's temporary
directory for the shortest possible time:

```powershell
$ErrorActionPreference = "Stop"
$Version = "0.3.0"
$Out = (Resolve-Path ".\clients\windows\packaging\out").Path
$Stage = Join-Path $Out "stage"
$SignTool = $env:FREEFALL_SIGNTOOL       # e.g. C:\Program Files (x86)\Windows Kits\10\bin\<sdk>\x64\signtool.exe
$Publisher = $env:FREEFALL_SIGNING_PUBLISHER
$Thumbprint = ($env:FREEFALL_SIGNING_THUMBPRINT -replace '\s','').ToUpperInvariant()
$TimestampUrl = $env:FREEFALL_TIMESTAMP_URL
$Pfx = Join-Path $env:RUNNER_TEMP "freefall-code-signing.pfx"

if (-not (Test-Path -LiteralPath $SignTool -PathType Leaf)) { throw "signtool.exe not found: $SignTool" }
foreach ($name in @('FREEFALL_SIGNING_PFX_B64','FREEFALL_SIGNING_PFX_PASSWORD','FREEFALL_SIGNING_PUBLISHER','FREEFALL_SIGNING_THUMBPRINT','FREEFALL_TIMESTAMP_URL')) {
  if ([string]::IsNullOrWhiteSpace((Get-Item -LiteralPath "Env:$name").Value)) { throw "$name is not set" }
}
[IO.File]::WriteAllBytes($Pfx, [Convert]::FromBase64String($env:FREEFALL_SIGNING_PFX_B64))
# Do not echo $env:FREEFALL_SIGNING_PFX_PASSWORD or the PFX contents. The
# certificate identity gate is performed before signing and again by step 4.
$PfxPassword = ConvertTo-SecureString $env:FREEFALL_SIGNING_PFX_PASSWORD -AsPlainText -Force
$Certificate = Get-PfxCertificate -LiteralPath $Pfx -Password $PfxPassword
$CodeSigningOid = '1.3.6.1.5.5.7.3.3'
if ($Certificate.NotBefore -gt (Get-Date) -or $Certificate.NotAfter -le (Get-Date)) {
  throw "The production certificate is outside its validity period"
}
if (-not (@($Certificate.EnhancedKeyUsageList | Where-Object { $_.ObjectId -eq $CodeSigningOid }))) {
  throw "The production certificate lacks the Code Signing EKU ($CodeSigningOid)"
}
if (($Certificate.Thumbprint -replace '\s','').ToUpperInvariant() -cne $Thumbprint) {
  throw "PFX thumbprint does not match FREEFALL_SIGNING_THUMBPRINT"
}
$Chain = New-Object System.Security.Cryptography.X509Certificates.X509Chain
if (-not $Chain.Build($Certificate)) { throw "The production certificate chain is not trusted on this runner" }
Remove-Variable PfxPassword -ErrorAction SilentlyContinue
```

The PFX check above is intentionally not a release gate: `signtool verify` is a
PE verifier, not a PFX inspector. The release gate is the signer identity and
signature verification in step 4. If the certificate is imported into a
temporary certificate store instead, check its EKU, validity period, chain, and
thumbprint before signing, then remove the certificate/private key in cleanup.

### 2. Build the exact unsigned candidate

Use the pinned build and keep the resulting files unchanged after signing:

```powershell
pwsh -NoProfile -File .\clients\windows\packaging\build-msi.ps1 `
  -HostPython python `
  -Version $Version

python -I scripts/ci/check_msi.py tables `
  ".\clients\windows\packaging\out\Freefall-$Version-x64.msi"
if ($LASTEXITCODE -ne 0) { throw "MSI table validation failed" }

pwsh -NoProfile -File .\clients\windows\packaging\check-msi.ps1 `
  -Msi ".\clients\windows\packaging\out\Freefall-$Version-x64.msi" `
  -Action Preflight -Version $Version
```

Capture the build log and the unsigned candidate hash. Do not regenerate or
modify the stage after signing starts.

### 3. Inventory and approve signable files

The build already validates vendor signatures inside embedded Python. Do not
re-sign those files as Freefall. The release owner must approve any additional
Freefall-owned native file discovered by this inventory before adding it to the
signing list:

```powershell
$Msi = Join-Path $Out "Freefall-$Version-x64.msi"
$AllNative = @(
  Get-ChildItem -LiteralPath $Stage -Recurse -File |
    Where-Object { $_.Extension -in @('.exe','.dll','.sys','.pyd') }
)
$AllNative | ForEach-Object {
  [pscustomobject]@{
    Path = $_.FullName.Substring($Stage.Length + 1)
    Status = (Get-AuthenticodeSignature -LiteralPath $_.FullName).Status
    Signer = (Get-AuthenticodeSignature -LiteralPath $_.FullName).SignerCertificate.Subject
  }
} | Format-Table -AutoSize

$SignTargets = @(
  (Join-Path $Stage 'bin\freefall-windows.exe'),
  (Join-Path $Stage 'bin\WinFall.WindowsShell.exe'),
  $Msi
)
foreach ($file in $SignTargets) {
  if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "Approved signing target is missing: $file" }
}
```

If the inventory shows a Freefall-owned `.dll` or `.sys` that is not in
`$SignTargets`, stop and update the approved inventory before proceeding. A
third-party unsigned native dependency requires a separate supply-chain and
Smart App Control decision; it is not silently covered by signing the MSI.

### 4. Sign the owned PE files and final MSI

With an approved PFX signer, run the following template. A managed signer may
replace the `signtool sign` invocation, but it must provide the same SHA-256
file digest, RFC 3161 timestamp, and signer identity guarantees:

```powershell
try {
  foreach ($file in $SignTargets) {
    & $SignTool sign /fd SHA256 /td SHA256 /tr $TimestampUrl `
      /f $Pfx /p $env:FREEFALL_SIGNING_PFX_PASSWORD `
      /d 'Freefall' /du 'https://github.com/walidboulanouar/freefall' `
      $file
    if ($LASTEXITCODE -ne 0) { throw "Authenticode signing failed: $file" }
  }
} finally {
  Remove-Item -LiteralPath $Pfx -Force -ErrorAction SilentlyContinue
}
```

Signing must occur after WiX creates the MSI. If any staged Freefall PE is
changed after signing, repeat signing and all verification; the MSI and
metadata hashes must always be calculated from the final bytes.

### 5. Create the production update metadata

After signing, obtain the final MSI byte count and lowercase SHA-256:

```powershell
$Msi = Join-Path $Out "Freefall-$Version-x64.msi"
$MsiHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Msi).Hash.ToLowerInvariant()
$MsiSize = (Get-Item -LiteralPath $Msi).Length
Write-Host "MSI size: $MsiSize"
Write-Host "MSI sha256: $MsiHash"
```

Populate the release object in `clients/windows/packaging/update-manifest.json`
with those exact values, the approved publisher and SHA-256 certificate
thumbprint, and the production `keyId`. Set `channel` and `generatedAt` for
the release. Set `signature.status` to `valid` only after signing the
canonical UTF-8, no-insignificant-whitespace JSON bytes of the release object
with its `signature` member removed. The signature must be base64url without
padding, and the key ID must already be in
`keyRotation.acceptedKeyIds`.

There is no checked-in Windows manifest signer in this repository. The release
owner must select and audit one of these exact integration shapes before
release:

```text
<approved-ed25519-signer> sign \
  --key-id "$env:FREEFALL_ED25519_KEY_ID" \
  --private-key "<protected-key-reference>" \
  --canonical-release-json ".\\clients\\windows\\packaging\\release-without-signature.json" \
  --output-base64url ".\\clients\\windows\\packaging\\release.signature"
```

or an equivalent remote signing API/HSM command that returns only the
signature value. Do not invent a private-key file path in the repository and
do not mark the fixture valid without a verifier test using the pinned public
key. The final metadata must be generated only after the signed MSI is copied
to its publication name and its final size/hash are known.

## Post-signing verification runbook

Run this gate after Authenticode signing and again on the exact artifact copied
to the release staging directory. It checks status, publisher, SHA-256
thumbprint, and the presence of a timestamp, then invokes Windows' chain
verification:

```powershell
$ExpectedPublisher = $env:FREEFALL_SIGNING_PUBLISHER
$ExpectedThumbprint = ($env:FREEFALL_SIGNING_THUMBPRINT -replace '\s','').ToUpperInvariant()
$Files = @(
  (Join-Path $Stage 'bin\freefall-windows.exe'),
  (Join-Path $Stage 'bin\WinFall.WindowsShell.exe'),
  (Join-Path $Out "Freefall-$Version-x64.msi")
)

foreach ($file in $Files) {
  $sig = Get-AuthenticodeSignature -LiteralPath $file
  if ($sig.Status -ne 'Valid') { throw "${file}: Authenticode status is $($sig.Status)" }
  if ($null -eq $sig.SignerCertificate) { throw "${file}: no signer certificate" }
  $name = $sig.SignerCertificate.GetNameInfo(
    [System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
  $thumb = ($sig.SignerCertificate.Thumbprint -replace '\s','').ToUpperInvariant()
  if ($name -cne $ExpectedPublisher) { throw "${file}: publisher '$name', expected '$ExpectedPublisher'" }
  if ($thumb -cne $ExpectedThumbprint) { throw "${file}: thumbprint '$thumb', expected '$ExpectedThumbprint'" }
  if ($null -eq $sig.TimeStamperCertificate) { throw "${file}: RFC 3161 timestamp is missing" }
  Write-Host "${file}: Valid; publisher=$name; thumbprint=$thumb; timestamped=$($sig.TimeStamperCertificate.Subject)"
  & $SignTool verify /pa /all /tw /v $file
  if ($LASTEXITCODE -ne 0) { throw "signtool verification failed: $file" }
}

python -I scripts/ci/check_msi.py tables $Files[2]
if ($LASTEXITCODE -ne 0) { throw 'signed MSI table validation failed' }
pwsh -NoProfile -File .\clients\windows\packaging\check-msi.ps1 `
  -Msi $Files[2] -Action Preflight -Version $Version

$hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $Files[2]).Hash.ToLowerInvariant()
$size = (Get-Item -LiteralPath $Files[2]).Length
Write-Host "final MSI: $size bytes, sha256 $hash"
```

The release gate must additionally verify the Ed25519 metadata with the
public-key verifier used by the client, check that the metadata's size/hash
match these final values, and verify that the MSI copied to `out/` has the same
values. Then run the existing elevated install/upgrade/rollback/uninstall
tests on a disposable Windows runner:

```powershell
pwsh -NoProfile -File .\clients\windows\packaging\check-msi.ps1 `
  -Msi ".\clients\windows\packaging\out\Freefall-$Version-x64.msi" `
  -Action Install -Version $Version
```

Only after all checks pass may the MSI, metadata, `SHA256SUMS`, SBOM, and
provenance be uploaded. Preserve the logs and the exact published hashes as
release evidence. A failed signature, unexpected publisher/thumbprint,
missing timestamp, metadata mismatch, or MSI test is a hard stop.

## Blockers to production readiness

- No Windows signing certificate, private-key mechanism, certificate subject,
  publisher string, thumbprint, timestamp service, or secret names have been
  approved for Freefall.
- The current machine does not have `signtool.exe` on `PATH`; a pinned Windows
  SDK or managed signing action/service is not selected.
- `build-msi.ps1` has no signing mode and explicitly produces an unsigned MSI;
  `.github/workflows/release.yml` has no Windows signing or verification step.
- The checked-in update manifest has no production Ed25519 key or signature and
  deliberately marks both Authenticode and metadata as
  `unsigned-development`.
- The final policy for unsigned third-party native dependency files is not
  recorded. Python.org-signed files and Microsoft runtime files are validated,
  while the build currently reports some other unsigned PE files for
  reputation-based execution.
- After the signing path exists, a fresh signed artifact still needs the
  elevated install, upgrade, rollback, uninstall, Smart App Control, and real
  desktop evidence checks before the production checklist item can be marked
  complete.

Until these blockers are resolved, the MSI is a development artifact and the
WPF update flow must continue to offer inspect-only behavior for it.
