# Put the Store packages for x64 and ARM64, which msix.ps1 makes on a machine
# of each kind, into the one file for Partner Center. It is a bundle, as
# separate packages of one version are ranked x64 first, and a PC with ARM64
# can run that one too. From a bundle Windows takes the one made for it.
# With -Test this machine first gets the x64 package alone in an older version,
# as the Store sent it out up to 1.2.0, and then the bundle as its update.
param([switch]$Test)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/msix-tools.ps1"
$archs = 'x64', 'arm64'
$folder = 'target/bundle'
Remove-Item -Recurse -Force $folder -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $folder | Out-Null
foreach ($arch in $archs) { Copy-Item "dist/BitEverything-$version-$arch.msix" $folder }

$bundle = "dist/BitEverything-$version.msixbundle"
# Without a version of its own a bundle gets one made of the date.
& "$bin\makeappx.exe" bundle /d $folder /p $bundle /bv $version /o
if ($LASTEXITCODE) { throw 'MakeAppx refused the bundle' }

# What the Store will see in it.
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip = [IO.Compression.ZipFile]::OpenRead((Resolve-Path $bundle).Path)
try {
    $reader = [IO.StreamReader]::new($zip.GetEntry('AppxMetadata/AppxBundleManifest.xml').Open())
    $manifest = ([xml]$reader.ReadToEnd()).Bundle
    $reader.Dispose()
} finally { $zip.Dispose() }
$held = @($manifest.Packages.Package | Where-Object Type -EQ 'application')
if ($manifest.Identity.Name -cne $name -or $manifest.Identity.Version -ne $version) {
    throw "The bundle is $($manifest.Identity.Name) $($manifest.Identity.Version)"
}
if (Compare-Object $archs @($held.Architecture)) { throw "The bundle holds packages for $($held.Architecture)" }
if ($held | Where-Object Version -NE $version) { throw "The packages have the versions $($held.Version)" }

# Partner Center takes the bundle inside an upload file.
$upload = "dist/BitEverything-$version.msixupload"
Compress-Archive -Force -Path $bundle -DestinationPath 'target/upload.zip'
Move-Item -Force 'target/upload.zip' $upload
Write-Host "Store upload: $upload with $($held.FileName -join ' and ')"

if ($Test) {
    # The same x64 package with an older version.
    $layout = 'target/before'
    & "$bin\makeappx.exe" unpack /p "$folder/BitEverything-$version-x64.msix" /d $layout /o | Out-Null
    if ($LASTEXITCODE) { throw 'Could not unpack the x64 package' }
    # Written anew when it is packed.
    foreach ($file in 'AppxBlockMap.xml', '[Content_Types].xml') {
        Remove-Item -LiteralPath "$layout/$file" -ErrorAction SilentlyContinue
    }
    $old = '1.0.0.0'
    $text = (Get-Content -Raw "$layout/AppxManifest.xml").Replace("Version=`"$version`"", "Version=`"$old`"")
    Set-Content -Encoding utf8 "$layout/AppxManifest.xml" $text
    $before = 'target/before.msix'
    & "$bin\makeappx.exe" pack /d $layout /p $before /o | Out-Null
    if ($LASTEXITCODE) { throw 'Could not pack the older version' }
    $after = 'target/after.msixbundle'
    Copy-Item $bundle $after
    Add-TestSignature $manifest.Identity.Publisher $before, $after

    # Arm64 also where this PowerShell itself is run as x64.
    $machine = "$([Runtime.InteropServices.RuntimeInformation]::OSArchitecture)"
    try {
        Add-AppxPackage -Path $before
        $first = Get-AppxPackage -Name $name
        if ($first.Version -ne $old -or "$($first.Architecture)" -ne 'x64') { throw "Not the older x64 package: $($first.PackageFullName)" }
        Write-Host "Before: $($first.PackageFullName)"
        # What the app has kept there has to stay.
        $state = Join-Path $env:LOCALAPPDATA "Packages\$($first.PackageFamilyName)\LocalState"
        New-Item -ItemType Directory -Force $state | Out-Null
        $kept = Join-Path $state 'kept.txt'
        Set-Content $kept 'kept'

        Add-AppxPackage -Path $after
        $now = @(Get-AppxPackage -Name $name)
        if ($now.Count -ne 1) { throw "$($now.Count) packages are installed after the update" }
        $now = $now[0]
        Write-Host "After, on a PC with ${machine}: $($now.PackageFullName)"
        if ($now.Version -ne $version) { throw 'The bundle did not update the older package' }
        if ("$($now.Architecture)" -ne $machine) { throw "This PC got the package for $($now.Architecture)" }
        if ($now.PackageFamilyName -cne $first.PackageFamilyName) { throw 'The package family has changed' }
        if (-not (Test-Path $kept)) { throw 'The update lost what the app had kept' }
        & (Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\bite.exe') --help | Select-Object -First 1
        if ($LASTEXITCODE) { throw 'bite did not run after the update' }
        Write-Host 'The bundle updated the x64 package'
    } finally {
        Get-AppxPackage -Name $name | ForEach-Object { Remove-AppxPackage $_.PackageFullName }
    }
}
