# Says for which processor a program was built, x64 or arm64, from the file
# itself. The packages take their names from this, so none can be mislabelled.
param([Parameter(Mandatory)][string]$Program)
$ErrorActionPreference = 'Stop'
$bytes = [IO.File]::ReadAllBytes((Resolve-Path $Program).Path)
$header = [BitConverter]::ToInt32($bytes, 0x3C)
$machine = [BitConverter]::ToUInt16($bytes, $header + 4)
switch ($machine) {
    0x8664 { 'x64' }
    0xAA64 { 'arm64' }
    default { throw "$Program is for a processor this app has no package for (0x$($machine.ToString('X')))" }
}
