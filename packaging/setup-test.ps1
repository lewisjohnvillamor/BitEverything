# Installs the app with Setup, updates it while it runs and removes it, without
# a window of Setup's own. Run packaging/windows.ps1 first. On a machine without
# a graphics card, OpenGL names a folder with a software renderer for the app.
param([string]$OpenGL)
$ErrorActionPreference = 'Stop'
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
$arch = & "$PSScriptRoot/architecture.ps1" target/BitEverything.exe
$setup = (Resolve-Path "dist/BitEverything-$version-Windows-$arch-Setup.exe").Path
$built = (Get-FileHash target/BitEverything.exe).Hash
$temp = [IO.Path]::GetTempPath()
# A folder with what paths can have in them, and another copy that is not
# Setup's, such as the one from the Store. Both programs have the same name.
$folder = Join-Path $temp "Bit's t$([char]0xF6)st, $([char]0x3A9) & more"
$app = Join-Path $folder 'BitEverything.exe'
$other = Join-Path $temp 'bit-other\BitEverything.exe'
$log = Join-Path $temp 'bit-setup.log'

function Get-Copy([string]$Path) {
    # Long and short names of the temporary folder are both in use.
    $end = $Path.Substring((Split-Path (Split-Path $Path)).Length)
    @(Get-Process BitEverything -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and $_.Path.EndsWith($end, 'OrdinalIgnoreCase') })
}
function Wait-For([string]$What, [int]$Seconds, [scriptblock]$Check) {
    for ($i = 0; $i -lt $Seconds * 4; $i++) {
        if (& $Check) { return }
        Start-Sleep -Milliseconds 250
    }
    throw "Waited $Seconds seconds for this: $What"
}
function Invoke-Quietly([string]$Path, [string]$More) {
    # Not Start-Process -Wait, which would wait for the app started again too.
    $run = Start-Process $Path "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART $More" -PassThru
    # Asked for now, or the exit code is not kept.
    $null = $run.Handle
    if (-not $run.WaitForExit(60000)) { throw "$Path did not end" }
    if ($run.ExitCode) {
        Get-Content $log -ErrorAction SilentlyContinue
        throw "$Path ended with $($run.ExitCode)"
    }
}
function Install-Copy { Invoke-Quietly $setup "/DIR=`"$folder`" /LOG=`"$log`"" }
function Uninstall-Copy {
    Invoke-Quietly (Join-Path $folder 'unins000.exe') ''
    Wait-For 'the installed program to go' 30 { -not (Test-Path $app) }
}

try {
    Install-Copy
    if (-not (Test-Path $app)) { throw 'Setup did not install the app' }
    if (Get-Copy $app) { throw 'Setup started an app that was not running' }
    New-Item -ItemType Directory -Force (Split-Path $other) | Out-Null
    Copy-Item target/BitEverything.exe $other
    if ($OpenGL) {
        Copy-Item "$OpenGL/*.dll" $folder
        Copy-Item "$OpenGL/*.dll" (Split-Path $other)
    }

    # Told from the one built by a byte more at its end.
    $file = [IO.File]::Open($app, 'Append')
    $file.WriteByte(0)
    $file.Close()
    # Two quick starts, of which one stays.
    Start-Process $app '--tray'
    Start-Process $app '--tray'
    Start-Sleep 12
    $first = Get-Copy $app
    if (-not $first) {
        if ($OpenGL) { throw 'The installed app did not stay running' }
        Write-Host '::warning::Without OpenGL the app cannot run here, so updating it while it runs was not tested'
        Uninstall-Copy
        return
    }
    if ($first.Count -ne 1) { throw "$($first.Count) copies run after two quick starts" }

    Install-Copy
    if ((Get-FileHash $app).Hash -ne $built) { throw 'Setup did not replace the program' }
    # As Setup asks 1.1.1 and later. How it asks those before cannot be tried
    # here, as this version takes no notice of it.
    if (-not (Select-String -Quiet $log -Pattern 'Its mark is 2.' -SimpleMatch)) {
        throw 'The app was not asked to leave as this version is'
    }
    if (-not (Select-String -Quiet $log -Pattern 'The running app left by itself' -SimpleMatch)) {
        throw 'The app did not leave when asked, and was ended'
    }
    if (-not $first[0].HasExited) { throw 'The app from before the update still runs' }
    Wait-For 'the app to start again' 15 { Get-Copy $app }
    Start-Sleep 5
    if (-not (Get-Copy $app)) { throw 'The app did not stay running after the update' }

    # The recent searches go with the app, the settings stay.
    $config = Join-Path $env:APPDATA 'BitEverything\BitEverything\config'
    $local = Join-Path $env:LOCALAPPDATA 'BitEverything\BitEverything'
    $gone = 'recent.json', 'recent.1.tmp', 'places.json' | ForEach-Object { Join-Path $local $_ }
    $stays = Join-Path $config 'setup-test.json'
    New-Item -ItemType Directory -Force $config, $local | Out-Null
    $gone | ForEach-Object { Set-Content -Encoding ascii $_ '[{"text":"tax"}]' }
    Set-Content -Encoding ascii $stays '{}'
    Uninstall-Copy
    if (Get-Copy $app) { throw 'The app still runs after it was removed' }
    $gone | ForEach-Object { if (Test-Path $_) { throw "$_ was left behind" } }
    if (-not (Test-Path $stays)) { throw 'The settings were removed' }
    Remove-Item $stays

    # Setup and its removal leave the other copy alone.
    Start-Process $other '--tray'
    Start-Sleep 5
    Install-Copy
    if (Get-Copy $app) { throw 'Setup started an app that was not running' }
    Uninstall-Copy
    if (-not (Get-Copy $other)) { throw 'Removing the app ended another copy' }
    Write-Host 'Installed, updated while running and removed'
} finally {
    @(Get-Copy $app) + @(Get-Copy $other) | Where-Object { $_ } | Stop-Process -Force
}
