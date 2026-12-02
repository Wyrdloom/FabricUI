<#
.SYNOPSIS
Increments Fabric UI's version.

.DESCRIPTION
Reads the version from the workspace's Cargo.toml and writes it back, with the version each crate depends on the others at, so every crate shares one version. Increments the patch (or the minor or major with -minor or -major). Publish.ps1 runs this when a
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
# The version lives in the workspace's Cargo.toml: [workspace.package], which every crate inherits,
# and [workspace.dependencies], where the crates depend on each other at it.
$manifest = Join-Path $root 'Cargo.toml'
$rgxVersion = '(?m)^(version\s*=\s*")([0-9]+)\.([0-9]+)\.([0-9]+)(")'

$content = Get-Content -Path $manifest -Raw -ErrorAction Stop
$found = [regex]::Match($content, $rgxVersion)
if (-not $found.Success) {
    Write-Host "Current version was not found in $manifest" -ForegroundColor Red
    exit 1
}
$old = "$($found.Groups[2].Value).$($found.Groups[3].Value).$($found.Groups[4].Value)"
$vmajor = [int]$found.Groups[2].Value
$vminor = [int]$found.Groups[3].Value
$vpatch = [int]$found.Groups[4].Value
if ($major) { $vmajor++; $vminor = 0; $vpatch = 0 }
elseif ($minor) { $vminor++; $vpatch = 0 }
else { $vpatch++ }
$version = "$vmajor.$vminor.$vpatch"
Write-Host "Fabric UI: $old -> $version" -ForegroundColor Green

# Each crate's dependency line must be at the old version too, or nothing is changed
$rgxDependency = '(?m)^(fabric_\w+\s*=\s*\{[^}\n]*version\s*=\s*")([0-9.]+)(")'
$dependencies = [regex]::Matches($content, $rgxDependency)
$stale = @($dependencies | Where-Object { $_.Groups[2].Value -ne $old })
if ($dependencies.Count -eq 0 -or $stale.Count -gt 0) {
    foreach ($d in $stale) { Write-Host "Not at $old - $($d.Value)" -BackgroundColor Red -ForegroundColor White }
    if ($dependencies.Count -eq 0) { Write-Host "No crate dependencies found in [workspace.dependencies]" -BackgroundColor Red -ForegroundColor White }
    Write-Host 'Nothing was changed.' -ForegroundColor Red
    exit 1
}
$updated = ([regex]$rgxVersion).Replace($content, "`${1}$version`${5}", 1)
$updated = ([regex]$rgxDependency).Replace($updated, "`${1}$version`${3}")
Set-Content -Path $manifest -Value $updated -NoNewline -Encoding utf8NoBOM -ErrorAction Stop
Write-Host "Updated - $manifest (the version and $($dependencies.Count) crate dependencies)" -ForegroundColor Green
