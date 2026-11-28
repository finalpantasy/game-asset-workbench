# Portable prop check

Run these commands on Windows from the repository root. Use a new path for the crate and point `-Gaw` to the executable you want to test.

```powershell
$fixture = Join-Path $env:TEMP ('gaw-crate-' + [Guid]::NewGuid().ToString('N'))
python tools/prop_portability/make_fixture.py $fixture
powershell -NoProfile -File tools/prop_portability/Verify-Prop.ps1 -Gaw target/release/gaw.exe -Fixture $fixture
```

The generator builds a textured crate from scratch without game files. The verifier opens it in an empty project, saves a paint edit, checks that 64 pixels changed and the mesh stayed intact, then reopens the saved GLB. The JSON receipt includes the executable hash and the location of the test outputs.
