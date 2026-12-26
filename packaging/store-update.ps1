# Put a new package and What's new text into the BitEverything app in the
# Microsoft Store, through Microsoft's Store submission API:
# https://learn.microsoft.com/windows/uwp/monetize/manage-app-submissions
# Everything else in the submission is sent back as the Store gave it, so
# listing texts, pictures, price and answers stay as they are.
# Run by .github/workflows/store-update.yml; set-up in docs/store-updates.md.
param(
    [Parameter(Mandatory)][string]$Package,
    [Parameter(Mandatory)][string]$Version,
    [ValidateSet('draft', 'submit')][string]$Mode = 'draft',
    [string]$WhatsNew = '',
    [string]$AppId = '9PL00NB221S7',
    # Only the test server changes these.
    [string]$Login = 'https://login.microsoftonline.com',
    [string]$Service = 'https://manage.devcenter.microsoft.com',
    [int]$Pause = 15
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

foreach ($name in 'STORE_TENANT_ID', 'STORE_CLIENT_ID', 'STORE_CLIENT_SECRET') {
    if (-not [Environment]::GetEnvironmentVariable($name)) {
        throw "The secret $name is not set in the GitHub environment named store. See docs/store-updates.md."
    }
}
# One line in the form on GitHub; \n in it starts a new line.
$WhatsNew = $WhatsNew.Replace('\n', "`n").Trim()
if ($WhatsNew.Length -gt 1500) { throw "What's new has $($WhatsNew.Length) characters. The Store takes 1500." }

# The package must be this app at this version before anything is sent.
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
$Package = (Resolve-Path $Package).Path
$file = Split-Path -Leaf $Package
$upload = [IO.Compression.ZipFile]::OpenRead($Package)
try {
    $inner = @($upload.Entries | Where-Object FullName -Like '*.msix*')
    if ($inner.Count -ne 1 -or $inner[0].FullName -notlike '*.msixbundle') {
        throw "$file does not hold one .msixbundle, but: $($inner.FullName -join ', ')"
    }
    $memory = [IO.MemoryStream]::new()
    $stream = $inner[0].Open(); $stream.CopyTo($memory); $stream.Dispose()
    $bundle = [IO.Compression.ZipArchive]::new($memory)
    $reader = [IO.StreamReader]::new($bundle.GetEntry('AppxMetadata/AppxBundleManifest.xml').Open())
    $manifest = ([xml]$reader.ReadToEnd()).Bundle
    $reader.Dispose()
    $identity = $manifest.Identity
    $archs = @($manifest.Packages.Package | Where-Object Type -EQ 'application').Architecture | Sort-Object
} finally { $upload.Dispose() }
if ($identity.Version -ne "$Version.0") { throw "$file has version $($identity.Version), not $Version.0" }
if ("$archs" -ne 'arm64 x64') { throw "$file holds packages for '$archs', not for ARM64 and x64" }

$token = $null
function Invoke-Store([string]$Method, [string]$Path, $Body) {
    $request = @{
        Method = $Method; Uri = "$Service/v1.0/my/applications/$AppId$Path"
        Headers = @{ Authorization = "Bearer $script:token" }; TimeoutSec = 300
    }
    # Only reading is safe to repeat.
    if ($Method -eq 'GET') { $request.MaximumRetryCount = 3; $request.RetryIntervalSec = $Pause }
    if ($Body) {
        $request.ContentType = 'application/json; charset=utf-8'
        $request.Body = [Text.Encoding]::UTF8.GetBytes((ConvertTo-Json $Body -Depth 100 -Compress))
    }
    try { Invoke-RestMethod @request }
    catch {
        $code = [int]$_.Exception.Response.StatusCode
        $hint = switch ($code) {
            { $_ -in 401, 403 } { 'Check that the Entra application has the Manager role in Partner Center.' }
            409 { 'The app is busy or uses something this API cannot handle. Finish any gradual rollout or open submission in Partner Center, or upload the package there by hand.' }
        }
        throw "The Store answered $code to $Method $Path. $hint $($_.ErrorDetails.Message)"
    }
}

try {
    $token = (Invoke-RestMethod -Method Post -Uri "$Login/$env:STORE_TENANT_ID/oauth2/token" -Body @{
            grant_type = 'client_credentials'; resource = 'https://manage.devcenter.microsoft.com'
            client_id = $env:STORE_CLIENT_ID; client_secret = $env:STORE_CLIENT_SECRET
        }).access_token
} catch { throw "Microsoft did not accept the sign-in. Check the three secrets and whether the key has expired. $($_.ErrorDetails.Message)" }
if (-not $token) { throw 'Microsoft gave no access token' }
Write-Host "::add-mask::$token"

$app = Invoke-Store GET ''
if ($identity.Name -cne $app.packageIdentityName) { throw "$file is $($identity.Name), but the app in the Store is $($app.packageIdentityName)" }

# One submission can be open at a time. A draft this script left for the same
# version is used again. Anything else is somebody's work and is not touched.
$made = $false
$open = $app.pendingApplicationSubmission.id
if ($open) {
    $submission = Invoke-Store GET "/submissions/$open"
    $waiting = @($submission.applicationPackages | Where-Object fileStatus -EQ 'PendingUpload')
    if ($submission.status -ne 'PendingCommit' -or $waiting.Count -ne 1 -or $waiting[0].fileName -cne $file) {
        # One made through this API is not to be finished in Partner Center.
        $end = if ($waiting -or $submission.status -eq 'CommitFailed') { 'Delete' } else { 'Finish or delete' }
        throw "The app already has an open submission ($($submission.status)). $end it in Partner Center, then run this again. Nothing was changed."
    }
} else {
    if (-not $WhatsNew) { throw "Fill in What's new. Nothing was changed." }
    $submission = Invoke-Store POST '/submissions'
    $made = $true
}
$id = $submission.id

try {
    # Any change must have a higher version than what people have now.
    $packages = @($submission.applicationPackages | Where-Object fileStatus -NE 'PendingUpload')
    foreach ($old in $packages) {
        if ($old.version -and [version]$old.version -ge [version]"$Version.0") {
            throw "The Store already has version $($old.version), so $Version.0 would reach nobody. Bump the version."
        }
        # The new package serves the same PCs, so the old one goes.
        $old.fileStatus = 'PendingDelete'
    }
    $submission.applicationPackages = $packages + [pscustomobject]@{
        fileName = $file; fileStatus = 'PendingUpload'; minimumDirectXVersion = 'None'; minimumSystemRam = 'None'
    }
    $listing = $submission.listings.'en-us'.baseListing
    if (-not $listing) { throw 'The Store has no English (en-us) listing to put the text in' }
    if ($WhatsNew) { $listing | Add-Member -Force releaseNotes $WhatsNew }
    $submission = Invoke-Store PUT "/submissions/$id" $submission

    # The Store takes the package inside a ZIP, at an address that is itself a key.
    $address = $submission.fileUploadUrl.Replace('+', '%2B')
    Write-Host "::add-mask::$($submission.fileUploadUrl)"
    Write-Host "::add-mask::$address"
    $zip = Join-Path ([IO.Path]::GetTempPath()) "store-$id.zip"
    Remove-Item $zip -ErrorAction SilentlyContinue
    $archive = [IO.Compression.ZipFile]::Open($zip, 'Create')
    [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $Package, $file) | Out-Null
    $archive.Dispose()
    try {
        Invoke-RestMethod -Method Put -Uri $address -InFile $zip -ContentType 'application/zip' `
            -Headers @{ 'x-ms-blob-type' = 'BlockBlob' } -MaximumRetryCount 3 -RetryIntervalSec $Pause | Out-Null
    } catch { throw "The upload of $file failed with $([int]$_.Exception.Response.StatusCode)" }
    finally { Remove-Item $zip }
} catch {
    # Leave no half-made draft behind, but only ever delete one made here.
    if ($made) {
        try { Invoke-Store DELETE "/submissions/$id" | Out-Null; Write-Host 'Deleted the unfinished draft.' }
        catch { Write-Host "::warning::An unfinished draft is left in Partner Center. Delete it there." }
    }
    throw
}

$state = 'PendingCommit'
if ($Mode -eq 'submit') {
    $state = (Invoke-Store POST "/submissions/$id/commit").status
    # The status can still be that of the draft for a moment.
    for ($i = 0; $state -in 'CommitStarted', 'PendingCommit' -and $i -lt 80; $i++) {
        Start-Sleep $Pause
        $now = Invoke-Store GET "/submissions/$id/status"
        $state = $now.status
    }
    if ($state -like '*Failed') {
        $why = @($now.statusDetails.errors | ForEach-Object { "$($_.code): $($_.details)" }) -join '; '
        throw "The Store refused the submission ($state). Delete it in Partner Center, then run this again. $why"
    }
    if ($state -notin 'PreProcessing', 'Certification', 'PendingPublication', 'Publishing', 'Published', 'Release') {
        throw "The Store has not confirmed the submission yet ($state). Look at it in Partner Center before you run this again."
    }
}

$rollout = $submission.packageDeliveryOptions.packageRollout
$report = @(
    $(if ($Mode -eq 'submit') { "## $Version was sent to the Store ($state)" } else { "## Draft of $Version is ready. Nothing was submitted." })
    ''
    "- Package: ``$file`` for x64 and ARM64"
    "- SHA-256: ``$((Get-FileHash $Package).Hash.ToLower())``"
    "- Publishing after certification: $($submission.targetPublishMode)"
    "- Gradual rollout: $(if ($rollout.isPackageRollout) { "$($rollout.packageRolloutPercentage)%" } else { 'off, everyone gets it' })"
    "- [Open Partner Center](https://partner.microsoft.com/dashboard/products/$AppId/submissions/$id)"
    ''
    "What's new:"
    ''
    ($submission.listings.'en-us'.baseListing.releaseNotes -split "`n" | ForEach-Object { "    $_" })
    ''
    $(if ($Mode -eq 'submit') { 'Certification can take up to three business days.' }
        else { 'To send it, run this workflow again with the same tag and choose submit. Do not edit the draft in Partner Center.' })
) -join "`n"
Write-Host $report
if ($env:GITHUB_STEP_SUMMARY) { $report | Add-Content -Encoding utf8 $env:GITHUB_STEP_SUMMARY }
