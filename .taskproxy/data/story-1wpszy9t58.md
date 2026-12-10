---
id: "1wpszy9t58"
type: "story"
name: "Input methods and high-DPI screens are only checked headless"
tags:
  - "problem:input-methods-and-high-dpi-screens-are-only-checked-headless"
order: "v2"
created: "2026-12-10T01:27:14Z"
updated: "2026-12-10T01:27:14Z"
problem: "rzc3mwyqf1"
solutions: ["azsbna1tqw"]
---

## Problem

### Summary

Composing text through an input method is tested headless, but a real input method hasn't composed into a field yet, nor at a scale above 1.

### Who

People typing Chinese, Japanese or other composed text, and anyone on a scaled screen.

## Implemented

### Input methods and scaling in the winit and GTK windows

#### Summary

Built and tested headless: composing text through IME, and GTK typing driven with xdotool.

#### Testing

For Task Proxy's move to a native window. Composing text through IME is tested headless, and GTK's typing was driven with xdotool, but a real input method hasn't composed into a field yet.

- Compose Chinese or Japanese with IBus or Fcitx in the demo (winit) and in `fabric_gtk`'s example: the composed text underlined in the field, the candidate window by the caret, the result typed.
- The bundled Noto Sans has no Chinese or Japanese, so they're drawn from the system's fonts (the demo needs the `system-fonts` feature for that, as below): install a CJK font first, such as Noto Sans CJK (`noto-fonts-cjk` on Arch, `fonts-noto-cjk` on Debian and Ubuntu, `google-noto-sans-cjk-fonts` on Fedora), or the composed text shows as boxes.
- Run both at a scale above 1 (`GDK_SCALE=2` on X11, a scaled Wayland output).

The demo, with the system's fonts:

Run Demo

```pwsh
$ErrorActionPreference = 'Stop'
# Cargo where rustup puts it, when it isn't on this script's PATH
$cargoBin = Join-Path $HOME '.cargo/bin'
if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) { $env:PATH = "$cargoBin$([IO.Path]::PathSeparator)$env:PATH" }
Get-Command cargo -CommandType Application -ErrorAction Stop | Out-Null
cargo run --example demo --features system-fonts
if ($LASTEXITCODE -ne 0) { throw "cargo run --example demo failed with exit code $LASTEXITCODE." }
```

`fabric_gtk`'s example, on Linux with GTK 3's development files (see Development):

Run GTK Example

```pwsh
$ErrorActionPreference = 'Stop'
if (-not $IsLinux) { throw 'fabric_gtk draws into a GTK window, on Linux only.' }
# Cargo where rustup puts it, when it isn't on this script's PATH
$cargoBin = Join-Path $HOME '.cargo/bin'
if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) { $env:PATH = "$cargoBin$([IO.Path]::PathSeparator)$env:PATH" }
Get-Command cargo -CommandType Application -ErrorAction Stop | Out-Null
cargo run -p fabric_gtk --example window
if ($LASTEXITCODE -ne 0) { throw "cargo run -p fabric_gtk --example window failed with exit code $LASTEXITCODE." }
```

`fabric_gtk`'s example at twice the scale, for the high-DPI check (through X11, since `GDK_SCALE` applies only there; on Wayland, scale the output in the desktop's display settings and run the block above):

Run GTK Example (2x Scale)

```pwsh
$ErrorActionPreference = 'Stop'
if (-not $IsLinux) { throw 'fabric_gtk draws into a GTK window, on Linux only.' }
# Cargo where rustup puts it, when it isn't on this script's PATH
$cargoBin = Join-Path $HOME '.cargo/bin'
if (-not (Get-Command cargo -CommandType Application -ErrorAction SilentlyContinue) -and (Test-Path $cargoBin)) { $env:PATH = "$cargoBin$([IO.Path]::PathSeparator)$env:PATH" }
Get-Command cargo -CommandType Application -ErrorAction Stop | Out-Null
$env:GDK_BACKEND = 'x11'
$env:GDK_SCALE = '2'
cargo run -p fabric_gtk --example window
if ($LASTEXITCODE -ne 0) { throw "cargo run -p fabric_gtk --example window failed with exit code $LASTEXITCODE." }
```
