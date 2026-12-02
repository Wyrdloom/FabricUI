<#
.SYNOPSIS
Increments the versions of Fabric UI's crates.

.DESCRIPTION
Each crate has its own version, in its own Cargo.toml, so a change to one crate publishes only that crate. This
increments the version of each crate named (every crate when none is named): the patch, or the minor or major with
-minor or -major. The version the crates depend on each other at, in [workspace.dependencies] of the workspace's
Cargo.toml, follows, so a crate published from then on asks for at least the version it was built with.

In versions before 1.0 a minor version is a breaking change, and after 1.0 a major one is. A crate that depends on one
changed that way can't take the new version without being published again itself, so with -minor or -major the crates
that depend on those named (and those that depend on them) get a patch increment too. A patch increment leaves them
alone: the version they ask for already takes any newer patch.

Publish.ps1 runs this when a commit changes code, naming the crates whose files changed.

.PARAMETER Crates
The crates to increment, such as fabric_font. Every crate when none is named.

.PARAMETER major
Increment the major version and reset the minor and patch to 0.

.PARAMETER minor
Increment the minor version and reset the patch to 0.
#>
Param (
    [string[]]$Crates = @(),
    [Switch]$major,
    [Switch]$minor
)
$ErrorActionPreference = 'Stop'

$root = Split-Path $PSScriptRoot -Parent
$workspace = Join-Path $root 'Cargo.toml'
$rgxVersion = '(?m)^(version\s*=\s*")([0-9]+)\.([0-9]+)\.([0-9]+)(")'
$rgxMember = '(?m)^(fabric_\w+)\s*=\s*\{[^}\n]*path\s*=\s*"([^"]+)"'

# The crates and their manifests: fabric_ui is the workspace's root package, and the others are in
# [workspace.dependencies] with their folders
$workspaceText = Get-Content -Path $workspace -Raw
$manifests = [ordered]@{ fabric_ui = $workspace }
foreach ($m in [regex]::Matches($workspaceText, $rgxMember)) { $manifests[$m.Groups[1].Value] = Join-Path $root $m.Groups[2].Value 'Cargo.toml' }

# The crates each depends on, from its [dependencies] and [target.*.dependencies] (not its dev-dependencies, which
# those using it never get)
function Get-Dependencies([string]$text) {
    $names = @()
    $section = ''
    foreach ($line in $text -split "`n") {
        if ($line -match '^\s*\[([^\]]+)\]') { $section = $Matches[1]; continue }
        if ($section -match '(^|\.)dependencies$' -and $section -notmatch 'dev-dependencies' -and $line -match '^\s*(fabric_\w+)\b') { $names += $Matches[1] }
    }
    return $names
}
$dependents = @{}
foreach ($crate in $manifests.Keys) {
    foreach ($dependency in Get-Dependencies (Get-Content -Path $manifests[$crate] -Raw)) {
        if (-not $dependents[$dependency]) { $dependents[$dependency] = @() }
        $dependents[$dependency] += $crate
    }
}

$named = @(if ($Crates.Count) { $Crates | ForEach-Object { $_ -split ',' } | ForEach-Object { $_.Trim() } | Where-Object { $_ } } else { $manifests.Keys })
foreach ($crate in $named) { if (-not $manifests.Contains($crate)) { throw "There is no crate named $crate. The crates are $(@($manifests.Keys) -join ', ')." } }

# What each crate is incremented by: those named as asked, and with a breaking change, those depending on them a patch
$bumps = [ordered]@{}
foreach ($crate in $named) { $bumps[$crate] = if ($major) { 'major' } elseif ($minor) { 'minor' } else { 'patch' } }
if ($major -or $minor) {
    $queue = [System.Collections.Generic.Queue[string]]::new([string[]]$named)
    while ($queue.Count) {
        foreach ($dependent in @($dependents[$queue.Dequeue()])) {
            if ($dependent -and -not $bumps.Contains($dependent)) { $bumps[$dependent] = 'patch'; $queue.Enqueue($dependent) }
        }
    }
}

# Every manifest is read and checked before any is written, so a problem changes nothing
$writes = [ordered]@{}
$newVersions = [ordered]@{}
foreach ($crate in $bumps.Keys) {
    $path = $manifests[$crate]
    $text = if ($writes.Contains($path)) { $writes[$path] } else { Get-Content -Path $path -Raw }
    # The package's version: the first line starting with version, which is in [package]
    $found = [regex]::Match($text, $rgxVersion)
    if (-not $found.Success) { throw "No version was found in $path; nothing was changed." }
    $old = "$($found.Groups[2].Value).$($found.Groups[3].Value).$($found.Groups[4].Value)"
    $vmajor = [int]$found.Groups[2].Value
    $vminor = [int]$found.Groups[3].Value
    $vpatch = [int]$found.Groups[4].Value
    switch ($bumps[$crate]) {
        'major' { $vmajor++; $vminor = 0; $vpatch = 0 }
        'minor' { $vminor++; $vpatch = 0 }
        default { $vpatch++ }
    }
    $version = "$vmajor.$vminor.$vpatch"
    $newVersions[$crate] = $version
    Write-Host "${crate}: $old -> $version" -ForegroundColor Green
    $writes[$path] = $text.Substring(0, $found.Index) + $found.Groups[1].Value + $version + $found.Groups[5].Value + $text.Substring($found.Index + $found.Length)
}
# The version the others depend on each crate at
$workspaceNew = if ($writes.Contains($workspace)) { $writes[$workspace] } else { $workspaceText }
foreach ($crate in $newVersions.Keys) {
    if ($crate -eq 'fabric_ui') { continue }
    $rgxDependency = "(?m)^($crate\s*=\s*\{[^}\n]*version\s*=\s*"")([0-9.]+)("")"
    if (-not [regex]::IsMatch($workspaceNew, $rgxDependency)) { throw "$crate's version wasn't found in [workspace.dependencies] of $workspace; nothing was changed." }
    $workspaceNew = ([regex]$rgxDependency).Replace($workspaceNew, "`${1}$($newVersions[$crate])`${3}", 1)
}
if ($workspaceNew -ne $workspaceText) { $writes[$workspace] = $workspaceNew }

foreach ($path in $writes.Keys) {
    Set-Content -Path $path -Value $writes[$path] -NoNewline -Encoding utf8NoBOM
    Write-Host "Updated - $path" -ForegroundColor Green
}
