<#
.SYNOPSIS
Increments Fabric UI's version.

.DESCRIPTION
Reads the version from Cargo.toml and writes it back. Increments the patch (or the minor or major with -minor or -major). Publish.ps1 runs this when a
commit changes its code.

.PARAMETER major
Increment the major version and reset the minor and patch to 0.

.PARAMETER minor
Increment the minor version and reset the patch to 0.
#>
Param (
    [Switch]$major,
    [Switch]$minor
)

$root = Split-Path $PSScriptRoot -Parent
$manifests = @(Join-Path $root 'Cargo.toml')
# The package's own version line (at the start of a line), never a dependency's `version = "..."`.
$rgxVersion = '(?m)^(version\s*=\s*")([0-9]+)\.([0-9]+)\.([0-9]+)(")'

$found = [regex]::Match((Get-Content -Path $manifests[0] -Raw), $rgxVersion)
if (-not $found.Success) {
    Write-Host "Current version was not found in $($manifests[0])" -ForegroundColor Red
    exit 1
}
$vmajor = [int]$found.Groups[2].Value
$vminor = [int]$found.Groups[3].Value
$vpatch = [int]$found.Groups[4].Value
if ($major) { $vmajor++; $vminor = 0; $vpatch = 0 }
elseif ($minor) { $vminor++; $vpatch = 0 }
else { $vpatch++ }
$version = "$vmajor.$vminor.$vpatch"
Write-Host "Fabric UI: $($found.Groups[2].Value).$($found.Groups[3].Value).$($found.Groups[4].Value) -> $version" -ForegroundColor Green

$failed = $false
foreach ($manifest in $manifests) {
    $content = Get-Content -Path $manifest -Raw
    if (-not [regex]::Match($content, $rgxVersion).Success) {
        Write-Host "No version - $manifest" -BackgroundColor Red -ForegroundColor White
        $failed = $true
        continue
    }
    $newContent = ([regex]$rgxVersion).Replace($content, "`${1}$version`${5}", 1)
    Set-Content -Path $manifest -Value $newContent -NoNewline -Encoding utf8NoBOM
    Write-Host "Updated - $manifest" -ForegroundColor Green
}
if ($failed) { exit 1 }
