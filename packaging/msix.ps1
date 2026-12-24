# Build the Microsoft Store package from target/BitEverything.exe, which
# windows.ps1 makes. The Store signs what it distributes, so the upload is
# unsigned. With -Test it is also signed with a throwaway certificate for
# the publisher name and installed here, to prove Windows accepts it.
# -Pictures names the built tests/pictures.rs, to have the installed app's
# helper for pictures read some, both inside the package.
param([switch]$Test, [string]$Pictures)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$sdk = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe' |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $sdk) { throw 'Windows SDK MakeAppx is required' }
$bin = $sdk.DirectoryName
# Store versions have four parts and the last must be zero.
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
$version = "$version.0"
$layout = 'target/msix'
Remove-Item -Recurse -Force $layout -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path "$layout/Images", dist | Out-Null
Copy-Item target/BitEverything.exe, target/bite.exe, LICENSE, assets/Inter-OFL.txt $layout
# What Windows starts at sign-in. It carries the manifest windows.ps1 made for
# the command line tool, and needs no runtime of its own.
$carry = if (Test-Path target/bite.res) {
    '-C', "link-arg=$((Resolve-Path target/bite.res).Path)", '-C', 'link-arg=/MANIFEST:NO'
}
rustc --edition 2024 -C opt-level=s -C panic=abort -C strip=symbols -C target-feature=+crt-static `
    @carry -o "$layout/SignIn.exe" packaging/msix/sign-in.rs
if ($LASTEXITCODE) { throw 'Could not build the program for sign-in' }
(Get-Content -Raw packaging/msix/AppxManifest.xml).Replace('VERSION', $version) |
    Set-Content -Encoding utf8 "$layout/AppxManifest.xml"

# Every tile the Store asks for, drawn from the one icon, centred on a
# transparent canvas, at the 100% scale and the 200% scale Windows prefers.
$icon = [System.Drawing.Image]::FromFile((Resolve-Path assets/icon.png))
# The lines of the full icon blur at 24 pixels and less.
$small = [System.Drawing.Image]::FromFile((Resolve-Path assets/icon-small.png))
function Save-Tile([string]$Name, [int]$Width, [int]$Height, [double]$Fill) {
    foreach ($scale in 100, 200) {
        $w = $Width * $scale / 100; $h = $Height * $scale / 100
        $bitmap = New-Object System.Drawing.Bitmap $w, $h
        $g = [System.Drawing.Graphics]::FromImage($bitmap)
        $g.InterpolationMode = 'HighQualityBicubic'
        $g.Clear([System.Drawing.Color]::Transparent)
        $side = [int]([Math]::Min($w, $h) * $Fill)
        $g.DrawImage($icon, [int](($w - $side) / 2), [int](($h - $side) / 2), $side, $side)
        $file = if ($scale -eq 100) { "$Name.png" } else { "$Name.scale-200.png" }
        $bitmap.Save((Join-Path (Resolve-Path "$layout/Images") $file), [System.Drawing.Imaging.ImageFormat]::Png)
        $g.Dispose(); $bitmap.Dispose()
    }
}
Save-Tile StoreLogo 50 50 1
Save-Tile Square44x44Logo 44 44 1
Save-Tile Square150x150Logo 150 150 0.66
Save-Tile Wide310x150Logo 310 150 0.66
# The taskbar and Start list use the unplated 44 px icon at exact sizes.
foreach ($size in 16, 24, 32, 48, 256) {
    $bitmap = New-Object System.Drawing.Bitmap $size, $size
    $g = [System.Drawing.Graphics]::FromImage($bitmap)
    $g.InterpolationMode = 'HighQualityBicubic'
    $from = if ($size -le 24) { $small } else { $icon }
    $g.DrawImage($from, 0, 0, $size, $size)
    $path = Join-Path (Resolve-Path "$layout/Images") "Square44x44Logo.targetsize-${size}_altform-unplated.png"
    $bitmap.Save($path, [System.Drawing.Imaging.ImageFormat]::Png)
    $g.Dispose(); $bitmap.Dispose()
}
$icon.Dispose()
$small.Dispose()

# The resource index lets Windows pick the right scale of each image.
& "$bin\makepri.exe" createconfig /cf "$layout/priconfig.xml" /dq en-US /o
if ($LASTEXITCODE) { throw 'Could not configure resources' }
& "$bin\makepri.exe" new /pr $layout /cf "$layout/priconfig.xml" /of "$layout/resources.pri" /o
if ($LASTEXITCODE) { throw 'Could not index resources' }
Remove-Item "$layout/priconfig.xml"

$package = "dist/BitEverything-$version-x64.msix"
& "$bin\makeappx.exe" pack /d $layout /p $package /o
if ($LASTEXITCODE) { throw 'MakeAppx refused the package' }
# Partner Center takes the package inside an upload bundle.
Compress-Archive -Force -Path $package -DestinationPath "dist/BitEverything-$version-x64.zip"
Move-Item -Force "dist/BitEverything-$version-x64.zip" "dist/BitEverything-$version-x64.msixupload"
Write-Host "Store upload: dist/BitEverything-$version-x64.msixupload"

if ($Test) {
    $publisher = ([xml](Get-Content "$layout/AppxManifest.xml")).Package.Identity.Publisher
    $cert = New-SelfSignedCertificate -Type Custom -Subject $publisher -KeyUsage DigitalSignature `
        -FriendlyName 'BitEverything package test' -CertStoreLocation Cert:\CurrentUser\My `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    $trial = 'target/BitEverything-test.msix'
    Copy-Item $package $trial
    & "$bin\signtool.exe" sign /fd SHA256 /sha1 $cert.Thumbprint $trial
    if ($LASTEXITCODE) { throw 'Test signing failed' }
    $cer = 'target/package-test.cer'
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
    Add-AppxPackage -Path $trial
    $installed = Get-AppxPackage -Name LewisSoftwareSolutions.BitEverything
    if (-not $installed -or $installed.Version -ne $version) { throw 'Windows did not install the package' }
    Write-Host "Installed $($installed.PackageFullName)"
    # Started from the package, the app must stay up as a packaged process.
    $since = Get-Date
    # The same program outside the package first, as a baseline: a machine
    # without OpenGL, such as a hosted build runner, cannot show the window.
    $plain = Start-Process -PassThru target/BitEverything.exe -RedirectStandardError target/plain-err.txt
    Start-Sleep 8
    $plainRuns = -not $plain.HasExited
    if ($plainRuns) { $plain | Stop-Process; Start-Sleep 2 }
    else { Write-Host "Outside the package it exits with $($plain.ExitCode): $(Get-Content -Raw target/plain-err.txt)" }
    # Started the way Start does, inside its package.
    Start-Process explorer.exe "shell:AppsFolder\$($installed.PackageFamilyName)!BitEverything"
    Start-Sleep 10
    $app = Get-Process BitEverything -ErrorAction SilentlyContinue
    if ($plainRuns -and -not $app) {
        Get-WinEvent -FilterHashtable @{ LogName = 'Application'; StartTime = $since } -ErrorAction SilentlyContinue |
            Where-Object { $_.Message -like '*BitEverything*' } | Format-List TimeCreated, ProviderName, Message
        throw 'The packaged app did not stay running'
    }
    if ($app -and $app.Path -notlike '*\WindowsApps\*') { throw "BitEverything runs from $($app.Path), not its package" }
    Write-Host "From the package: running $([bool]$app) (outside it: running $plainRuns)"
    if ($app) { $app | Format-Table Id, Path; $app | Stop-Process }
    # What a sign-in starts has to start the app in the tray, in the package.
    # Where the window cannot be shown the app ends soon, so look all along.
    $begun = [Diagnostics.Stopwatch]::StartNew()
    $seen = $null
    $watch = Start-Job {
        for ($i = 0; $i -lt 150; $i++) {
            $found = Get-CimInstance Win32_Process -Filter "Name='BitEverything.exe'" |
                Where-Object { $_.CommandLine -like '*--tray*' } | Select-Object -First 1
            if ($found) { return $found.CommandLine }
            Start-Sleep -Milliseconds 100
        }
    }
    while ($watch.State -eq 'NotStarted') { Start-Sleep -Milliseconds 100 }
    Start-Sleep 3
    # A machine that is slow to look can miss a short run, so try it again.
    while (-not $seen -and $begun.Elapsed.TotalSeconds -lt 25 -and $watch.State -eq 'Running') {
        Invoke-CommandInDesktopPackage -PackageFamilyName $installed.PackageFamilyName -AppId BitEverything `
            -Command "$($installed.InstallLocation)\SignIn.exe" -PreventBreakaway
        $seen = $watch | Wait-Job -Timeout 5 | Receive-Job
    }
    if (-not $seen) { $seen = $watch | Wait-Job -Timeout 5 | Receive-Job }
    $watch | Remove-Job -Force
    Get-Process BitEverything -ErrorAction SilentlyContinue | Stop-Process -Force
    if ($seen -notlike '*\WindowsApps\*--tray*') { throw "A sign-in did not start the app in the tray: '$seen'" }
    Write-Host "At sign-in: $seen"
    # The command line search through its alias, from inside the package.
    $bite = Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\bite.exe'
    & $bite --help | Select-Object -First 1
    if ($LASTEXITCODE) { throw 'bite did not run from the package' }
    if ($Pictures) {
        # What starts in the package takes neither variables nor pipes from
        # here, so a script of its own carries them.
        $log = "$PWD\target\pictures.txt"
        $done = "$PWD\target\pictures-done.txt"
        Remove-Item $log, $done -ErrorAction SilentlyContinue
        @(
            '@echo off'
            "set BIT_HELPER=$($installed.InstallLocation)\BitEverything.exe"
            'set BIT_EXPECT_OCR=1'
            "`"$Pictures`" real > `"$log`" 2>&1"
            "> `"$done`" echo %errorlevel%"
        ) | Set-Content -Encoding ascii target/pictures.cmd
        Invoke-CommandInDesktopPackage -PackageFamilyName $installed.PackageFamilyName -AppId BitEverything `
            -Command "$env:SystemRoot\System32\cmd.exe" -Args "/c `"$PWD\target\pictures.cmd`"" -PreventBreakaway
        for ($i = 0; $i -lt 240 -and -not (Test-Path $done); $i++) { Start-Sleep 1 }
        Start-Sleep 1
        Get-Content $log -ErrorAction SilentlyContinue
        if (-not (Test-Path $done) -or (Get-Content $done).Trim() -ne '0') {
            throw 'The helper for pictures did not work inside the package'
        }
    }
    Remove-AppxPackage $installed.PackageFullName
}
