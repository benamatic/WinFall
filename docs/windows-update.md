# Windows update metadata

This document defines the update contract for the WPF shell. The checked-in
manifest is a development fixture for the locally built `Freefall-0.3.0-x64.msi`.
It is useful for inspection and UI wiring, but it is not an authorization to
install unsigned content.

## Manifest shape

`clients/windows/packaging/update-manifest.json` is a JSON document with these
top-level fields:

- `schemaVersion`: integer format version. A client must reject unknown major
  formats rather than guessing.
- `manifestId`: stable product/platform identifier.
- `product`, `channel`, and `generatedAt`: display and freshness metadata.
- `keyRotation`: the currently active signing key, accepted key IDs, and the
  revocation source.
- `releases`: candidate releases, normally ordered newest first.
- `policy`: client-enforced rules for unsigned content, signatures, downgrade,
  and rollback.

Each release contains:

- `version`: SemVer product version.
- `architecture`: target runtime, currently `windows-x64`.
- `minimumWindowsBuild`: minimum Windows build supported by the artifact.
- `releaseNotesUri` and optional `rollbackOf`.
- `artifact.fileName`, `artifact.uri`, `artifact.contentType`,
  `artifact.sizeBytes`, and lowercase hexadecimal `artifact.sha256` in a
  production manifest. The checked-in fixture uses the actual local MSI hash.
- `authenticode`: expected Windows Authenticode status, publisher, and
  certificate thumbprint. Production releases must identify the trusted
  publisher/certificate policy.
- `signature`: detached metadata signature information.

The `signature.signedBytes` value is intentionally explicit. The signer signs
the deterministic canonical JSON serialization of the release object with its
`signature` member removed, using UTF-8 and no insignificant whitespace. The
signature is Ed25519 encoded as base64url without padding. The signature covers
the version, architecture, download URI, size, SHA-256, Authenticode policy,
rollback relationship, and release notes URI. It does not cover transport
headers or a local file path.

Production example values are:

```json
"signature": {
  "status": "valid",
  "algorithm": "Ed25519",
  "keyId": "prod-2026-01",
  "value": "<base64url-signature>",
  "signedBytes": "canonical-json:release-without-signature"
}
```

`keyId` must be present in `keyRotation.acceptedKeyIds`, and the verifier must
reject unknown, revoked, expired, or algorithm-mismatched keys. Key rotation
requires publishing the new key in `acceptedKeyIds` before using it to sign a
release, retaining the previous key during the overlap window, then removing
the old key only after clients have had time to update. A key cannot authorize
its own addition: the key-rotation record must be signed by an already trusted
key or delivered through an equally trusted pinned channel. `revocationUri` is
advisory until its response is itself authenticated; failure to retrieve it
must not turn an otherwise valid signature into an unsigned install.

Production signing is pending. The current manifest deliberately has
`signature.status: "unsigned-development"`, no key ID, and no signature value.
It also has `authenticode.status: "unsigned-development"`. The current MSI may
be downloaded or inspected by a developer, but it must not be auto-applied.

## WPF shell update flow

The shell should treat update handling as a staged, user-visible operation:

1. Fetch the manifest over HTTPS and retain the exact bytes for audit. Enforce
   HTTPS, reasonable size/time limits, and the expected `manifestId`.
2. Parse and validate the schema, channel, architecture, version, minimum
   Windows build, URI, size, and SHA-256 before presenting an update.
3. Verify the release signature against the pinned/accepted key set and check
   that the artifact has valid Authenticode from the expected publisher. A
   missing, unsigned, invalid, revoked, or expired signature is a hard stop.
4. Download to a per-update temporary directory, never to the install folder.
   Verify exact byte count and SHA-256, then verify the MSI signature again
   before execution. Do not execute a URI, command line, script, or archive
   supplied by the manifest.
5. Show the version, size, release notes, signer, and requested UAC action.
   Require an explicit user action. The shell must not silently start
   `msiexec`, change PATH, or replace files in the background.
6. Stop active work safely, launch only the verified MSI through the normal
   Windows Installer path with UAC, and wait for its exit code. The shell must
   never bypass UAC or elevate an unverified child process.
7. Re-read installed version and publisher after installation. On failure,
   report the MSI exit code and preserve the downloaded artifact and logs for
   diagnostics without exposing secrets.

For the current development fixture, step 3 must fail closed and the UI should
offer **Inspect only** (show metadata/hash and a path to the MSI), not an
**Install** button. A developer can install the MSI manually through Explorer
or an explicitly invoked Administrator PowerShell command; that is outside
the shell's automatic update path. The WPF shell must never reinterpret
`unsigned-development` as valid merely because the user enabled a general
development mode.

## Rollback policy

The client must not downgrade merely because an older manifest is reachable.
`policy.allowDowngrade` is false. A rollback is installable only when a
publisher explicitly lists the candidate's `rollbackOf` version (or publishes
it through a separately authenticated rollback channel), and the candidate
passes the same metadata signature, MSI Authenticode, size, and SHA-256 checks
as a normal release. The user must explicitly approve the rollback and see
the target version and reason.

Before applying an update, retain the installed-version record and enough
installer information for Windows Installer repair/uninstall. Never delete
the previous installation before the new MSI reports success. If verification
or installation fails, leave the existing version running and offer a retry or
manual recovery path. If the MSI transaction reports failure after changing
state, use Windows Installer's transaction rollback and then re-check the
installed version; do not run arbitrary rollback scripts. A production release
should additionally be tested with install, upgrade, rollback, and uninstall
on a disposable elevated Windows machine.
