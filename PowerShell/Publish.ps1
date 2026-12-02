<#
.SYNOPSIS
Prepares a commit of Fabric UI: updates its Rust dependencies, runs its tests, and then increments the versions of the crates it changes.

.DESCRIPTION
Select this script in Task Proxy's Git Controller (Run Before Commit) to run it before every commit. If any step fails,
the commit is cancelled.

Each crate has its own version, and only the crates whose files changed get a new one, so only they are published again:
a crate is its folder (FabricFont/ is fabric_font), and everything else is fabric_ui. Files in .taskproxy/ and
PowerShell/, Markdown files and Cargo.lock change no version. IncrementVersion.ps1 increments them.

.PARAMETER Version
Which part of the changed crates' versions to increment (patch, minor or major). With minor or major, the crates that
depend on them get a patch increment too.

.PARAMETER All
Run every step whatever changed, incrementing every crate's version.

.PARAMETER DryRun
Only report the changed files and the steps that would run. Changes nothing.

.PARAMETER SkipCargoUpdate
Do not run cargo update, so Cargo.lock keeps the dependency versions it has.

.PARAMETER SkipTests
Do not run the tests.

.PARAMETER SkipIncrementVersion
Leave the version as it is.
#>
[CmdletBinding()]
param(
    [ValidateSet('patch', 'minor', 'major')]
    [string]$Version = 'patch',
    [switch]$All,
    [switch]$DryRun,
    [switch]$SkipCargoUpdate,
    [switch]$SkipTests,
    [switch]$SkipIncrementVersion
)
$ErrorActionPreference = 'Stop'

# Some steps clear the screen when they start, which would hide what the earlier steps did.
function Clear-Host { }

$root = Split-Path $PSScriptRoot -Parent

function Invoke-Check([string]$Name, [scriptblock]$Command) {
    Write-Host "== $Name" -ForegroundColor Cyan
    if ($DryRun) { return }
    Push-Location $root
    try {
        $global:LASTEXITCODE = 0
        & $Command
        if ($LASTEXITCODE) { throw "$Name failed with exit code $LASTEXITCODE." }
    }
    finally {
        Pop-Location
    }
}

# The files this commit changes, as git reports them (read only: --no-optional-locks keeps git status from refreshing
# the index), leaving out what changes no version.
function Get-CodeChanges {
    $global:LASTEXITCODE = 0
    $raw = git -C $root --no-optional-locks status --porcelain=v1 -z --untracked-files=all
    if ($LASTEXITCODE) { throw "git status failed with exit code $LASTEXITCODE." }
    $fields = ($raw -join "`0").Split([char]0, [StringSplitOptions]::RemoveEmptyEntries)
    $files = @()
    for ($i = 0; $i -lt $fields.Count; $i++) {
        $status = $fields[$i].Substring(0, 2)
        $path = $fields[$i].Substring(3)
        # (A rename or copy is followed by the path it came from)
        if ($status -match '[RC]') { $i++ }
        $files += $path
    }
    return @($files | Where-Object { $_ -notmatch '^(\.taskproxy|PowerShell)/' -and $_ -notmatch '\.md$' -and $_ -ne 'Cargo.lock' })
}

# The crates the changed files belong to: a crate's folder is in [workspace.dependencies] of the root Cargo.toml, and
# everything outside those folders is fabric_ui's.
function Get-ChangedCrates([string[]]$Files) {
    $workspace = Get-Content -Path (Join-Path $root 'Cargo.toml') -Raw
    $folders = @{}
    foreach ($m in [regex]::Matches($workspace, '(?m)^(fabric_\w+)\s*=\s*\{[^}\n]*path\s*=\s*"([^"]+)"')) { $folders[$m.Groups[2].Value.TrimEnd('/')] = $m.Groups[1].Value }
    $crates = foreach ($file in $Files) {
        $folder = ($file -split '/')[0]
        if ($file.Contains('/') -and $folders.ContainsKey($folder)) { $folders[$folder] } else { 'fabric_ui' }
    }
    return @($crates | Select-Object -Unique)
}

$changes = @(Get-CodeChanges)
$changes | ForEach-Object { Write-Host "  $_" -ForegroundColor DarkGray }
if (-not $All -and -not $changes.Count) {
    Write-Host 'No code changed, so no version change.' -ForegroundColor Yellow
    Write-Host 'Ready to commit.' -ForegroundColor Green
    return
}
# First, so the tests use the updated dependencies (security fixes such as the ones Dependabot reports).
if (-not $SkipCargoUpdate) { Invoke-Check "Update Fabric UI's Rust dependencies" { cargo update } }
if (-not $SkipTests) {
    # Both ways: some text paths are only built without the optional features, others only with them
    Invoke-Check "Run Fabric UI's tests with its default features" { cargo test --workspace }
    Invoke-Check "Run Fabric UI's tests with every feature" { cargo test --workspace --all-features }
}
# Last, once everything has passed, so a Publish that fails leaves the versions alone.
if (-not $SkipIncrementVersion) {
    $crates = if ($All) { @() } else { @(Get-ChangedCrates $changes) }
    Write-Host "== Increment the $Version version of $(if ($crates.Count) { $crates -join ', ' } else { 'every crate' })" -ForegroundColor Cyan
    if (-not $DryRun) {
        $arguments = @{}
        if ($crates.Count) { $arguments.Crates = $crates }
        if ($Version -eq 'major') { $arguments.major = $true }
        if ($Version -eq 'minor') { $arguments.minor = $true }
        $global:LASTEXITCODE = 0
        & (Join-Path $PSScriptRoot 'IncrementVersion.ps1') @arguments
        if ($LASTEXITCODE) { throw "Incrementing the version failed with exit code $LASTEXITCODE." }
    }
    # (Cargo.lock names the crates' own versions too: only this updates them, without touching dependencies)
    Invoke-Check 'Update the versions in Cargo.lock' { cargo update --workspace --offline }
}
Write-Host 'Ready to commit.' -ForegroundColor Green
