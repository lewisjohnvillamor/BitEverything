$ErrorActionPreference = 'Stop'
$rc = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\rc.exe' |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $rc) { throw 'Windows SDK resource compiler is required' }
New-Item -ItemType Directory -Force -Path target, dist | Out-Null
# The icon, and a manifest saying the window handles every display's DPI
# itself, as Windows and its App Certification Kit look for in the file.
@'
<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}" />
    </application>
  </compatibility>
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <dpiAware xmlns="http://schemas.microsoft.com/SMI/2005/WindowsSettings">true/pm</dpiAware>
      <dpiAwareness xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">PerMonitorV2, PerMonitor</dpiAwareness>
    </windowsSettings>
  </application>
</assembly>
'@ | Set-Content -Encoding utf8 target/app.manifest
@('1 ICON "assets/icon.ico"', '1 24 "target/app.manifest"') | Set-Content -Encoding ascii target/icon.rc
& $rc.FullName /fo target/icon.res target/icon.rc
if ($LASTEXITCODE) { throw 'Could not compile icon' }
$res = (Resolve-Path target/icon.res).Path
cargo rustc --locked --release --bin biteverything -- -C "link-arg=$res" -C "link-arg=/MANIFEST:NO"
if ($LASTEXITCODE) { throw 'Build failed' }
Copy-Item target/release/biteverything.exe target/BitEverything.exe
# The command line tool carries the same manifest, so every program in the
# package states how it handles DPI.
'1 24 "target/app.manifest"' | Set-Content -Encoding ascii target/bite.rc
& $rc.FullName /fo target/bite.res target/bite.rc
if ($LASTEXITCODE) { throw 'Could not compile the command line manifest' }
$biteRes = (Resolve-Path target/bite.res).Path
cargo rustc --locked --release --bin bite -- -C "link-arg=$biteRes" -C "link-arg=/MANIFEST:NO"
if ($LASTEXITCODE) { throw 'Command line build failed' }
Copy-Item target/release/bite.exe target/bite.exe
function Protect-BitEverythingBinary([string]$FilePath) {
    if (-not $env:WINDOWS_CERT_SHA1) { return }
    $signTool = Join-Path $rc.DirectoryName 'signtool.exe'
    & $signTool sign /sha1 $env:WINDOWS_CERT_SHA1 /fd SHA256 /tr 'http://timestamp.digicert.com' /td SHA256 $FilePath
    if ($LASTEXITCODE) { throw 'Authenticode signature failed' }
    & $signTool verify /pa $FilePath
    if ($LASTEXITCODE) { throw 'Authenticode verification failed' }
}
Protect-BitEverythingBinary 'target/BitEverything.exe'
Protect-BitEverythingBinary 'target/bite.exe'
Compress-Archive -Force -Path target/BitEverything.exe, target/bite.exe, LICENSE, assets/Inter-OFL.txt -DestinationPath dist/BitEverything-Windows-x64.zip
$compiler = Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'
if (Test-Path $compiler) {
    $version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
    & $compiler "/DVersion=$version" packaging/windows.iss
    if ($LASTEXITCODE) { throw 'Installer build failed' }
    Protect-BitEverythingBinary "dist/BitEverything-$version-Windows-x64-Setup.exe"
} else {
    Write-Warning 'Install Inno Setup 6 for the optional per-user installer'
}
