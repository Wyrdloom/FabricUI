# PowerShell/CaptureDocs.ps1, in a made-up checkout in a temporary folder, never in this repo: stand-ins for cargo,
# ffmpeg and ImageMagick first on the PATH, and for the docs example where cargo builds it, which writes the files the
# real one makes. Its work folder is under a home folder of the test's own. Run with PowerShell/TestScripts.ps1.

BeforeAll {
    $root = Split-Path (Split-Path $PSScriptRoot -Parent) -Parent
    $temps = [System.Collections.Generic.List[string]]::new()

    function Write-File([string]$Dir, [string]$Path, [string]$Text) {
        $file = Join-Path $Dir $Path
        [void][System.IO.Directory]::CreateDirectory((Split-Path $file -Parent))
        [System.IO.File]::WriteAllText($file, $Text)
    }
    function Write-Program([string]$Path, [string]$Sh) {
        [void][System.IO.Directory]::CreateDirectory((Split-Path $Path -Parent))
        [System.IO.File]::WriteAllText($Path, $Sh)
        [System.IO.File]::SetUnixFileMode($Path, [System.IO.UnixFileMode]'UserRead, UserWrite, UserExecute')
    }
    <# Output with PowerShell's error lines that wrap (`     | …` after the first) joined to the line before, so a message is
    matched whole however wide the terminal running the tests is (2026-12-11: one split across two lines in a narrow
    one). #>
    function Join-Wrapped([string]$Text) { $Text -replace '\r?\n[ \t]*(?:\x1b\[[0-9;]*m)*\|[ \t]*(?:\x1b\[[0-9;]*m)*(?=\S)', ' ' }
    <# Runs CaptureDocs.ps1 from a checkout and into a website in folders of these names, with these arguments. #>
    function Invoke-CaptureDocs([string]$Checkout, [string]$Site, [hashtable]$SiteFiles = @{}, [string[]]$Arguments = @()) {
        $parent = (& realpath ([System.IO.Directory]::CreateTempSubdirectory('capture-docs-tests-').FullName))
        $temps.Add($parent)
        $dir = Join-Path $parent $Checkout
        Write-File $dir 'PowerShell/CaptureDocs.ps1' ([System.IO.File]::ReadAllText((Join-Path $root 'PowerShell' 'CaptureDocs.ps1')))
        $website = Join-Path $parent $Site
        Write-File $website 'webapp/root_files/.keep' ''
        foreach ($path in $SiteFiles.Keys) { Write-File $website "webapp/root_files/$path" $SiteFiles[$path] }
        $bin = Join-Path $parent 'bin'
        foreach ($tool in 'cargo', 'ffmpeg') { Write-Program (Join-Path $bin $tool) "#!/bin/sh`nexit 0`n" }
        # ImageMagick, as it is called here: <from> -define <what> <to>
        Write-Program (Join-Path $bin 'magick') "#!/bin/sh`ncp `"`$1`" `"`$4`"`n"
        # The docs example: a picture, a video with its poster, and a code file, in the folder named first
        Write-Program (Join-Path $dir 'target/release/examples/docs') "#!/bin/sh`nmkdir -p `"`$1/img`" `"`$1/video`" `"`$1/code`"`necho picture > `"`$1/img/overview.ppm`"`necho video > `"`$1/video/tour.mp4`"`necho poster > `"`$1/video/tour.ppm`"`necho code > `"`$1/code/overview.rs`"`n"
        $info = [System.Diagnostics.ProcessStartInfo]::new('pwsh')
        foreach ($argument in @('-NoProfile', '-NonInteractive', '-File', (Join-Path $dir 'PowerShell' 'CaptureDocs.ps1'), '-Website', $website) + $Arguments) { $info.ArgumentList.Add($argument) }
        $info.WorkingDirectory = $parent
        $info.UseShellExecute = $false
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $info.Environment['PATH'] = "$bin$([System.IO.Path]::PathSeparator)$env:PATH"
        $info.Environment['HOME'] = Join-Path $parent 'home'
        [void]$info.Environment.Remove('WYRDLOOM_WEBSITE')
        $process = [System.Diagnostics.Process]::Start($info)
        $output = $process.StandardOutput.ReadToEndAsync()
        $errors = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(180000)) {
            $process.Kill($true)
            throw 'CaptureDocs.ps1 was still running after 3 minutes.'
        }
        $process.WaitForExit()
        [pscustomobject]@{ Code = $process.ExitCode; Output = (Join-Wrapped ($output.Result + $errors.Result)); Public = (Join-Path $website 'webapp/root_files') }
    }
    function Get-Files([string]$Public) {
        @(Get-ChildItem -LiteralPath $Public -Recurse -File | ForEach-Object { [System.IO.Path]::GetRelativePath($Public, $_.FullName) -replace '\\', '/' } | Where-Object { $_ -ne '.keep' } | Sort-Object { $_ } -Culture '') -join ', '
    }
}

AfterAll {
    foreach ($dir in $temps) { Remove-Item -LiteralPath $dir -Recurse -Force -ErrorAction SilentlyContinue }
}

Describe 'CaptureDocs.ps1' {
    # (The stand-ins are shell scripts.)
    if (-not $IsWindows) {
        It 'puts the pictures, videos, posters and code in the website, and removes what no example makes now' {
            $result = Invoke-CaptureDocs 'FabricUI' 'Wyrdloom' @{ 'img/fabric-ui/gone.webp' = 'old'; 'video/fabric-ui/gone.mp4' = 'old'; 'code/fabric-ui/gone.rs' = 'old'; 'img/other/kept.webp' = 'not Fabric UI''s' }
            $result.Code | Should -Be 0 -Because $result.Output
            Get-Files $result.Public | Should -Be 'code/fabric-ui/overview.rs, img/fabric-ui/overview.webp, img/other/kept.webp, video/fabric-ui/tour.mp4, video/fabric-ui/tour.webp'
        }

        It 'works from a checkout, and into a website, whose folder names have [ ] in them' {
            # (The folders were read as wildcards: the website was said not to be there)
            $result = Invoke-CaptureDocs 'FabricUI [old]' 'Wyrdloom [new]' @{ 'img/fabric-ui/gone.webp' = 'old' }
            $result.Code | Should -Be 0 -Because $result.Output
            Get-Files $result.Public | Should -Be 'code/fabric-ui/overview.rs, img/fabric-ui/overview.webp, video/fabric-ui/tour.mp4, video/fabric-ui/tour.webp'
        }

        It '-Only leaves the other pictures and videos as they are' {
            $result = Invoke-CaptureDocs 'FabricUI' 'Wyrdloom' @{ 'img/fabric-ui/other.webp' = 'kept'; 'video/fabric-ui/other.mp4' = 'kept' } @('-Only', 'overview')
            $result.Code | Should -Be 0 -Because $result.Output
            Get-Files $result.Public | Should -Be 'code/fabric-ui/overview.rs, img/fabric-ui/other.webp, img/fabric-ui/overview.webp, video/fabric-ui/other.mp4, video/fabric-ui/tour.mp4, video/fabric-ui/tour.webp'
        }
    }
}
