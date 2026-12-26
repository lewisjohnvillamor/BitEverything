# What msix.ps1 and msix-bundle.ps1 share: the tools of the Windows SDK, the
# version of the app as the Store wants it, and signatures to try packages with.
$sdk = Get-ChildItem 'C:\Program Files (x86)\Windows Kits\10\bin\*\x64\makeappx.exe',
    'C:\Program Files (x86)\Windows Kits\10\bin\*\arm64\makeappx.exe' -ErrorAction SilentlyContinue |
    Sort-Object FullName -Descending | Select-Object -First 1
if (-not $sdk) { throw 'Windows SDK MakeAppx is required' }
$bin = $sdk.DirectoryName
# Store versions have four parts and the last must be zero.
$version = (Select-String -Path Cargo.toml -Pattern '^version = "([^"]+)"').Matches[0].Groups[1].Value
$version = "$version.0"
$name = 'LewisSoftwareSolutions.BitEverything'

# Signs with a throwaway certificate for the publisher name, trusted on this
# machine. The Store signs what it distributes by itself.
function Add-TestSignature([string]$Publisher, [string[]]$Files) {
    $cert = New-SelfSignedCertificate -Type Custom -Subject $Publisher -KeyUsage DigitalSignature `
        -FriendlyName 'BitEverything package test' -CertStoreLocation Cert:\CurrentUser\My `
        -TextExtension @('2.5.29.37={text}1.3.6.1.5.5.7.3.3', '2.5.29.19={text}')
    foreach ($file in $Files) {
        & "$bin\signtool.exe" sign /fd SHA256 /sha1 $cert.Thumbprint $file | Out-Host
        if ($LASTEXITCODE) { throw "Test signing of $file failed" }
    }
    $cer = 'target/package-test.cer'
    Export-Certificate -Cert $cert -FilePath $cer | Out-Null
    Import-Certificate -FilePath $cer -CertStoreLocation Cert:\LocalMachine\TrustedPeople | Out-Null
}
