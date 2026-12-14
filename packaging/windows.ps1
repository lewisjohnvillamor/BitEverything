$ErrorActionPreference = 'Stop'
$rc = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\rc.exe' |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $rc) { throw 'Windows SDK resource compiler is required' }
New-Item -ItemType Directory -Force -Path target, dist | Out-Null
'1 ICON "assets/icon.ico"' | Set-Content -Encoding ascii target/icon.rc
& $rc.FullName /fo target/icon.res target/icon.rc
if ($LASTEXITCODE) { throw 'Could not compile icon' }
$res = (Resolve-Path target/icon.res).Path
cargo rustc --locked --release --bin biteverything -- -C "link-arg=$res"
if ($LASTEXITCODE) { throw 'Build failed' }
Copy-Item target/release/biteverything.exe target/BitEverything.exe
Compress-Archive -Force -Path target/BitEverything.exe, LICENSE, assets/Inter-OFL.txt -DestinationPath dist/BitEverything-Windows-x64.zip
