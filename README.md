<div align="center">

<img src="assets/app_icon.png" alt="ShotCraft Icon" width="76" />

# ShotCraft

**Ultra-fast, ~3 MB cross-platform screenshot & live screen-annotation app in Rust.**

[![Release v0.7.2](https://img.shields.io/badge/release-v0.7.2-5EEAD4?style=flat-square&logo=github&logoColor=white)](https://github.com/Byakatris/ShotCraft/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/Byakatris/ShotCraft/ci.yml?branch=main&style=flat-square&label=CI%20(macOS%20%7C%20Win%20%7C%20Linux))](https://github.com/Byakatris/ShotCraft/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

</div>

---

## Download `v0.7.2`

Pick your platform for a direct 1-click installer (or view [all releases](https://github.com/Byakatris/ShotCraft/releases/latest)):

| Platform | Direct Installer | Architecture |
| :--- | :--- | :--- |
| **macOS** | [**Download `ShotCraft-v0.7.2.dmg`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.2/ShotCraft-v0.7.2.dmg) | Apple Silicon (`arm64`) |
| **Windows (x64)** | [**Download `ShotCraft-v0.7.2-Setup.exe`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.2/ShotCraft-v0.7.2-Setup.exe) | Windows 10/11 (`x64`) |
| **Windows (ARM64)** | [**Download `ShotCraft-v0.7.2-arm64-Setup.exe`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.2/ShotCraft-v0.7.2-arm64-Setup.exe) | Windows 11 (`arm64`) |
| **Linux (Debian / Ubuntu)** | [**Download `ShotCraft-v0.7.2-linux-amd64.deb`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.2/ShotCraft-v0.7.2-linux-amd64.deb) | Ubuntu / Debian (`amd64`) |
| **Linux (Universal)** | [**Download `ShotCraft-v0.7.2-linux-x86_64.tar.gz`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.2/ShotCraft-v0.7.2-linux-x86_64.tar.gz) | Any x86_64 distro |

---

## What's New in `v0.7.2`

- **Pixel-Exact Text Blur & Clean Typography:** Removed the dark drop shadow behind text annotations and aligned the frosted blur backdrop directly to actual glyph ink bounds (`compute_glyph_ink_rect` + `epaint`-matched font scaling) across all 15 fonts and all 8 anchor placements.
- **Jitter-Free Inline Text Editor:** Eliminated 1-frame layout lag and transient line-wrap bouncing during typing via same-frame 2-pass relayout (`request_discard`), zero-margin `TextEdit`, and whole-pixel editor/blur snapping.
- **Native 520 Hz+ Wall-Clock Animations:** Removed 60 Hz timer caps (`MIN_FLASH_FRAME_INTERVAL`, 16 ms / 4 ms settings throttles) so Capture Flash and Settings animations pace directly on VSync (`SwapInterval::Wait(1)`) at full display refresh rate.
- **~31% Lighter Binary & Code Audit:** Trimmed Windows build dependencies (`glutin` WGL-only, native Win32 clipboard without `arboard`, Linux-only `fontdb`, `opt-level = "z"`, fat LTO, `panic = "abort"`) cutting the Windows executable from 4.54 MB to 3.14 MB, with zero Clippy warnings under `-D warnings`.

> [!NOTE]
> **macOS first launch:** Unsigned GitHub builds trigger macOS Gatekeeper. After moving **ShotCraft.app** to Applications, run once in Terminal:
> ```bash
> xattr -cr /Applications/ShotCraft.app
> ```

<div align="center">

![ShotCraft in action](assets/media/demo.gif)

</div>

---

## Highlights

- **4 Capture Modes:** Instant Fullscreen, Multi-Monitor Area Selection, animated Window Picker, and transparent **Screen Draw** overlay over live apps or calls (with Windows DXGI Desktop Duplication + DirectComposition GPU presentation and `WDA_EXCLUDEFROMCAPTURE`).
- **10 Annotation Tools:** Move/Resize, Pen (`Cmd/Ctrl` dashed, `Shift` angle snap), Highlighter Marker (uniform alpha + dashed), Line & Arrow, Text & 4-point Resizable Callout (with local frosted blur), Ellipse, Rectangle, vector **Step** numbers, plus **Gaussian Blur & Pixelate**.
- **Built-in Streaming Auto-Updater:** Pure-Rust `ureq` (`rustls`) checks with ETag caching, live progress bar, `SHA256SUMS.txt` verification, and silent self-relaunch.
- **Export Formats (`PNG | JPEG | WebP`) & Command Undo:** 50-step command-based Undo/Redo, multi-format Windows clipboard (`PNG` + `CF_DIB`), atomic file saving, and non-blocking export (`Cmd/Ctrl + S`).
- **Flexible Hotkeys, Autostart & `fontdb`:** Custom shortcuts including bare `PrintScreen` / `F1–F12`, **Launch at startup** toggle, JSON settings with automatic `.conf` migration, single-instance guard, and panic crash logging.
- **10 Languages & Custom Theme:** Full UI localization (`English`, `Українська`, `Español`, `Français`, `Deutsch`, `Polski`, `Italiano`, `Português`, `Türkçe`, `Nederlands`), Material 3 spring UI, and horizontal/vertical toolbar.

---

## Screenshots

| Live Selection & Annotation Overlay | Settings, Hotkeys & Built-in Auto-Updater |
| :---: | :---: |
| ![Annotation Overlay](assets/media/annotations.png) | ![ShotCraft Settings](assets/media/settings.png) |

---

<details>
<summary><b>Default Shortcuts & Tool Hotkeys</b></summary>

| Action | macOS | Windows / Linux |
| :--- | :--- | :--- |
| Instant Fullscreen | `Opt + Shift + 1` | `Alt + Shift + 1` |
| Capture Area | `Opt + Shift + 2` | `Alt + Shift + 2` |
| Capture Window | `Opt + Shift + 3` | `Alt + Shift + 3` |
| Screen Draw | `Opt + Shift + 4` | `Alt + Shift + 4` |
| Tool Selection (`1`–`0`) | `1..0` (`Cmd` fills shapes / pixelates blur) | `1..0` (`Ctrl` fills shapes / pixelates blur) |
| Undo / Redo | `Cmd + Z` / `Cmd + Shift + Z` | `Ctrl + Z` / `Ctrl + Shift + Z` |
| Copy / Save / Cancel | `Cmd + C` (`Enter`) / `Cmd + S` / `Esc` | `Ctrl + C` (`Enter`) / `Ctrl + S` / `Esc` |

</details>

<details>
<summary><b>Platform Install Notes (macOS, Windows, Linux)</b></summary>

- **macOS:** Builds are ad-hoc signed. On first launch, allow ShotCraft in *System Settings → Privacy & Security* (or run `xattr -cr /Applications/ShotCraft.app`) and grant **Screen Recording** access.
- **Windows:** NSIS user-level installer (`%LOCALAPPDATA%\ShotCraft`, no admin rights needed). Click *More info → Run anyway* if SmartScreen warns on an unsigned binary.
- **Linux:** X11 supports full global hotkeys and multi-monitor overlays. On Wayland sessions, tray-menu captures work while global hotkeys may require X11/XWayland depending on your compositor.
- **Diagnostics:** Open the rotating log folder (`shotcraft.log`) anytime via the **Log** button in *Settings*.

</details>

<details>
<summary><b>Build & Package from Source</b></summary>

```bash
# Run unit & golden WYSIWYG pixel tests
RUSTFLAGS="-D warnings" cargo test

# CLI checks
cargo run -- --version
cargo run -- --smoke-test

# Build & package per platform
./package_dmg.sh                    # macOS (.dmg)
./package_windows.sh                # Windows x64 NSIS (.exe) — native on Windows or cross-compiled via mingw
WIN_ARCH=arm64 ./package_windows.sh # Windows ARM64 NSIS (.exe) — native on Windows ARM64
./package_linux.sh                  # Linux (.deb & .tar.gz)
```

</details>

---

Licensed under the [MIT License](LICENSE). See [NOTICE](NOTICE) for third-party font attribution.
