# Sign Windows Programs And Installers With Azure Artifact Signing, Then Check The Result.
#
#   pwsh -NoProfile -File authenticode.ps1 <file>...
#
# Without credentials it signs nothing and succeeds. Some credentials without the others are an error.
# A file that already has a valid signature keeps it. Needs the .NET 10 runtime.
# SIGNING_RECORD, when set, names a file that receives every checked path: NSIS ignores a failure to sign the uninstaller.

param([Parameter(Mandatory, ValueFromRemainingArguments)][string[]]$Files)

# === Settings === #

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$version = '0.1.24'
$timestamp = 'http://timestamp.acs.microsoft.com'
$names = 'AZURE_TENANT_ID', 'AZURE_CLIENT_ID', 'AZURE_CLIENT_SECRET', 'AZURE_SIGNING_ENDPOINT', 'AZURE_SIGNING_ACCOUNT', 'AZURE_SIGNING_PROFILE'

# === Functions === #

function Test-Signed([string]$File) {
    $signature = Get-AuthenticodeSignature -LiteralPath $File
    $signature.Status -eq 'Valid' -and $null -ne $signature.TimeStamperCertificate
}

# === Credentials === #

$missing = @($names | Where-Object { [string]::IsNullOrWhiteSpace([Environment]::GetEnvironmentVariable($_)) })
if ($missing.Count -eq $names.Count) { Write-Host 'Windows signing is off: this job has no credentials.'; exit 0 }
if ($missing.Count) { throw "Windows signing misses $($missing -join ', ')" }

# === Signing === #

$paths = @($Files | ForEach-Object { (Get-Item -LiteralPath $_).FullName })
$unsigned = @($paths | Where-Object { -not (Test-Signed $_) })
if ($unsigned.Count) {
    $modules = Join-Path $env:LOCALAPPDATA 'ArtifactSigning/modules'
    $module = Join-Path $modules "ArtifactSigning/$version"
    if (-not (Test-Path -LiteralPath $module)) {
        New-Item -ItemType Directory -Force $modules | Out-Null
        Save-Module ArtifactSigning -RequiredVersion $version -Repository PSGallery -Path $modules -Force
    }
    Import-Module (Join-Path $module 'ArtifactSigning.psd1')
    $signing = @{
        Endpoint               = $env:AZURE_SIGNING_ENDPOINT
        CodeSigningAccountName = $env:AZURE_SIGNING_ACCOUNT
        CertificateProfileName = $env:AZURE_SIGNING_PROFILE
        Files                  = $unsigned -join ','
        FileDigest             = 'SHA256'
        TimestampRfc3161       = $timestamp
        TimestampDigest        = 'SHA256'
    }
    # Only The Credentials Above Count, Never Another Account Signed In On This Machine.
    foreach ($other in 'WorkloadIdentity', 'ManagedIdentity', 'SharedTokenCache', 'VisualStudio', 'VisualStudioCode', 'AzureCli', 'AzurePowerShell', 'AzureDeveloperCli', 'InteractiveBrowser') {
        $signing["Exclude${other}Credential"] = $true
    }
    Invoke-ArtifactSigning @signing
}

# === Checks === #

foreach ($path in $paths) {
    if (-not (Test-Signed $path)) { throw "$path has no valid signature with a timestamp" }
    Write-Host "signed $path"
    if ($env:SIGNING_RECORD) { Add-Content -LiteralPath $env:SIGNING_RECORD -Value $path }
}
exit 0
