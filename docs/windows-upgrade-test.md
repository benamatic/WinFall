# Windows upgrade and rollback test

The current development MSI is unsigned and must be tested only on a
disposable Windows installation. `check-msi.ps1` refuses to bypass UAC; run
the mutating commands from an Administrator PowerShell.

## Build a previous-version fixture

From the repository root:

```powershell
powershell.exe -ExecutionPolicy Bypass -File `
  .\clients\windows\packaging\build-msi-fixture.ps1 `
  -Version 0.2.0 `
  -HostPython (py -3.13 -c "import sys; print(sys.executable)")
```

The isolated build writes the fixture to
`clients/windows/packaging/out/fixtures/0.2.0/` and does not overwrite the
current `Freefall-0.3.0-x64.msi`.

## Run the upgrade transaction

```powershell
powershell.exe -ExecutionPolicy Bypass -File `
  .\clients\windows\packaging\check-msi.ps1 `
  -Msi .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi `
  -PreviousMsi .\clients\windows\packaging\out\fixtures\0.2.0\Freefall-0.2.0-x64.msi `
  -Action Upgrade `
  -Version 0.3.0
```

The script installs the previous MSI, upgrades to 0.3.0, verifies the
installed payload/PATH/shortcuts/brain imports, and removes the product in a
cleanup block. It does not claim success if cleanup leaves registry, file,
shortcut, or PATH residue.

## Run deterministic rollback protection

```powershell
powershell.exe -ExecutionPolicy Bypass -File `
  .\clients\windows\packaging\check-msi.ps1 `
  -Msi .\clients\windows\packaging\out\Freefall-0.3.0-x64.msi `
  -PreviousMsi .\clients\windows\packaging\out\fixtures\0.2.0\Freefall-0.2.0-x64.msi `
  -Action RollbackTest `
  -Version 0.3.0
```

This verifies that a deliberately failed upgrade leaves the previous version
installed and that cleanup is repeat-safe. A true mid-transaction rollback
still requires a deliberately failing MSI fixture that fails after MSI
mutation begins; the harness does not manufacture or misreport that result.

