<#
.SYNOPSIS
Makes the pictures, videos and code of Fabric UI's documentation on wyrdloom.com (/fabric-ui) from this
checkout, and puts them in the Wyrdloom website's repository.

.DESCRIPTION
Runs examples/docs.rs, which draws every documented example with Fabric UI itself, without a window: a picture
of each, a video of each scripted interaction (with the pointer drawn), and the code each shows, cut from
examples/docs.rs and examples/hello.rs so the code on the site is always the code that made its picture.

Then turns the pictures and the videos' last frames (their posters) into lossless WebP and copies everything
into the website:
- webapp/root_files/img/fabric-ui/<name>.webp
- webapp/root_files/video/fabric-ui/<name>.mp4 and <name>.webp
- webapp/root_files/code/fabric-ui/<name>.rs
Files there that no example makes any more are removed. Nothing else in the website is touched: its pages
(webapp/d/fabric-ui/) name the files.

Needs ffmpeg and ImageMagick (magick). The work folder is ~/.cache/fabric-ui-docs.

.PARAMETER Website
Where the Wyrdloom website's repository is checked out. Default: $env:WYRDLOOM_WEBSITE.

.PARAMETER Only
Only these shots (their names in examples/docs.rs); the others are left as they are.

.EXAMPLE
./PowerShell/CaptureDocs.ps1 -Website <website checkout>

.EXAMPLE
./PowerShell/CaptureDocs.ps1 -Website <website checkout> -Only overview, overview-tour
#>
param(
    [string]$Website,
    [string[]]$Only = @()
)
$ErrorActionPreference = 'Stop'
# Exit codes are checked here, after each program: one ending non-zero on purpose (git show of a file new since the
# last commit) mustn't throw, as it does where whatever runs this turned this on (Task Proxy's commit script does)
$PSNativeCommandUseErrorActionPreference = $false
$root = Split-Path -Parent $PSScriptRoot
if (-not $Website) { $Website = $env:WYRDLOOM_WEBSITE }
# (Paths as they are: a folder named with [ ] is never read as a wildcard)
if (-not $Website -or -not (Test-Path -LiteralPath (Join-Path $Website 'webapp/root_files'))) {
    throw "Give -Website (or set WYRDLOOM_WEBSITE): where the Wyrdloom website's repository is checked out."
}
$Website = (Resolve-Path -LiteralPath $Website).Path
foreach ($tool in 'cargo', 'ffmpeg', 'magick') {
    if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "$tool isn't installed." }
}
$work = Join-Path $HOME '.cache/fabric-ui-docs'
if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }

# (Back with Set-Location -LiteralPath: Pop-Location reads [ ] in a folder's name as a wildcard, 2026-12-10)
$startedIn = (Get-Location).ProviderPath
Set-Location -LiteralPath $root
try {
    cargo build --release --example docs
    if ($LASTEXITCODE) { throw 'The docs example did not build.' }
    & (Join-Path $root 'target/release/examples/docs') $work @Only
    if ($LASTEXITCODE) { throw 'The docs example failed.' }
} finally {
    Set-Location -LiteralPath $startedIn
}

$public = Join-Path $Website 'webapp/root_files'
$dest = @{
    img   = Join-Path $public 'img/fabric-ui'
    video = Join-Path $public 'video/fabric-ui'
    code  = Join-Path $public 'code/fabric-ui'
}
$dest.Values | ForEach-Object { New-Item -ItemType Directory -Force -Path $_ | Out-Null }

$made = @{ img = @(); video = @(); code = @() }
foreach ($ppm in Get-ChildItem -LiteralPath (Join-Path $work 'img') -Filter '*.ppm') {
    $to = Join-Path $dest.img "$($ppm.BaseName).webp"
    magick $ppm.FullName -define webp:lossless=true $to
    if ($LASTEXITCODE) { throw "Converting $($ppm.Name) failed." }
    $made.img += "$($ppm.BaseName).webp"
}
foreach ($mp4 in Get-ChildItem -LiteralPath (Join-Path $work 'video') -Filter '*.mp4') {
    Copy-Item -LiteralPath $mp4.FullName -Destination (Join-Path $dest.video $mp4.Name) -Force
    magick (Join-Path $work "video/$($mp4.BaseName).ppm") -define webp:lossless=true (Join-Path $dest.video "$($mp4.BaseName).webp")
    if ($LASTEXITCODE) { throw "Converting $($mp4.BaseName)'s poster failed." }
    $made.video += $mp4.Name, "$($mp4.BaseName).webp"
}
foreach ($rs in Get-ChildItem -LiteralPath (Join-Path $work 'code') -Filter '*.rs') {
    Copy-Item -LiteralPath $rs.FullName -Destination (Join-Path $dest.code $rs.Name) -Force
    $made.code += $rs.Name
}

# What no example makes any more goes (only when every shot was made)
if (-not $Only) {
    foreach ($kind in 'img', 'video') {
        Get-ChildItem -LiteralPath $dest[$kind] -File | Where-Object { $made[$kind] -notcontains $_.Name } | ForEach-Object {
            Write-Host "Removed $($_.Name), which no example makes now"
            Remove-Item -LiteralPath $_.FullName
        }
    }
}
Get-ChildItem -LiteralPath $dest.code -File | Where-Object { $made.code -notcontains $_.Name } | Remove-Item

Write-Host "Fabric UI docs: $($made.img.Count) pictures, $($made.video.Count / 2) videos and $($made.code.Count) code files in $public"
