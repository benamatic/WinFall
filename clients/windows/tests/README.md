# Windows live application matrix

`windows_live_matrix.rs` is a Windows-only, read-only desktop evidence harness
for the final acceptance matrix: Notepad, Calculator, browser, Electron,
Office, Store, `cmd`, PowerShell, and Windows Terminal.

The normal run is disabled and observation-only. It enumerates visible
process-backed application identities and checks read-only Start Menu/App Paths
hints. It logs only normalized display names, executable basenames, PIDs,
window handles, process start times, and AppUserModelIDs; it never logs window
titles, command lines, full paths, document names, or secrets. Missing apps are
reported as `[SKIP]`, ambiguous identities as `[BLOCK]`, and Windows Terminal
always fails closed because a tab may contain a different process.

Run the disabled report from the repository root:

```powershell
$env:FREEFALL_WINDOWS_LIVE_MATRIX = $null
& "$env:USERPROFILE\.cargo\bin\rustup.exe" run 1.98.1 cargo test --offline --manifest-path .\clients\Cargo.toml -p freefall-windows --test windows_live_matrix -- --nocapture
```

The only permitted launch mode is explicit:

```powershell
$env:FREEFALL_WINDOWS_LIVE_MATRIX = '1'
& "$env:USERPROFILE\.cargo\bin\rustup.exe" run 1.98.1 cargo test --offline --manifest-path .\clients\Cargo.toml -p freefall-windows --test windows_live_matrix -- --nocapture
```

Even in that mode the harness launches only the bundled `freefall-fixture`
test window, then stops it. It never launches Notepad, Calculator, a browser,
Office, Store, `cmd`, PowerShell, or Windows Terminal. This deliberate boundary
keeps an acceptance run harmless; real-app rows can only become evidence when
the user has already opened the app and the discovery layer observes exactly
one unambiguous identity.
