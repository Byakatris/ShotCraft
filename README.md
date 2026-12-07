<div align="center">

<img src="assets/app_icon.png" alt="ShotCraft Icon" width="76" />

# ShotCraft

**Ultra-fast, ~1.9 MB cross-platform screenshot & live screen-annotation app in Rust.**

[![Release v0.7.3](https://img.shields.io/badge/release-v0.7.3-5EEAD4?style=flat-square&logo=github&logoColor=white)](https://github.com/Byakatris/ShotCraft/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/Byakatris/ShotCraft/ci.yml?branch=main&style=flat-square&label=CI%20(macOS%20%7C%20Win%20%7C%20Linux))](https://github.com/Byakatris/ShotCraft/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue?style=flat-square)](LICENSE)

</div>

---

## Download `v0.7.3`

Pick your platform for a direct 1-click installer (or view [all releases](https://github.com/Byakatris/ShotCraft/releases/latest)):

| Platform | Direct Installer | Architecture |
| :--- | :--- | :--- |
| **macOS** | [**Download `ShotCraft-v0.7.3.dmg`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.3/ShotCraft-v0.7.3.dmg) | Apple Silicon (`arm64`) |
| **Windows (x64)** | [**Download `ShotCraft-v0.7.3-Setup.exe`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.3/ShotCraft-v0.7.3-Setup.exe) | Windows 10/11 (`x64`) |
| **Windows (ARM64)** | [**Download `ShotCraft-v0.7.3-arm64-Setup.exe`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.3/ShotCraft-v0.7.3-arm64-Setup.exe) | Windows 11 (`arm64`) |
| **Linux (Debian / Ubuntu)** | [**Download `ShotCraft-v0.7.3-linux-amd64.deb`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.3/ShotCraft-v0.7.3-linux-amd64.deb) | Ubuntu / Debian (`amd64`) |
| **Linux (Universal)** | [**Download `ShotCraft-v0.7.3-linux-x86_64.tar.gz`**](https://github.com/Byakatris/ShotCraft/releases/download/v0.7.3/ShotCraft-v0.7.3-linux-x86_64.tar.gz) | Any x86_64 distro |

---

## What's New in `v0.7.3`

- **Smaller Binaries & Packages (~1.9 MB avg):** Switched Windows/macOS updater TLS to native OS Schannel / Security.framework (`native-tls-no-default`), replaced `ed25519-dalek` with `ed25519-compact`, removed `chrono` and `fontdb` (`fc-match` on Linux), subset bundled `Roboto-Medium.ttf` from 500 KB to 68 KB, enabled `release_max_level_off` for `log`/`tracing`, MSVC `/OPT:REF /OPT:ICF`, `ULMO` DMG, and `dpkg-deb -Zxz -z9` + SVG icon.
- **GPU, VRAM & Event Loop Efficiency:** Zero-copy OpenGL screenshot textures (`upload_rgba_texture`), `R8` marker coverage FBO, depth/stencil-free GL surfaces, VSync-paced DirectComposition (`FLIP_DISCARD` without per-frame `Commit()`), refresh-rate-capped overlay springs, 30 FPS hotkey recording, vectorized Step icon (no font atlas thrashing), and a dedicated GTK thread for 0 Hz idle CPU on Linux.
- **Instant Async Copy & Save:** Overlay hides immediately on Copy/Save while annotation rendering, `RGB8` PNG (`FilterType::Adaptive` / `Up`) & WebP encoding, direct `JpegEncoder::encode_image`, and parallel Windows `CF_DIB` + PNG clipboard run off the UI thread; multi-monitor cropping copies rows directly and crops before resizing.
- **Faster Annotations, Blur & Undo:** Row-major integer `u8`/`u32` 2-pass blur with corner-only SDF, Ramer-Douglas-Peucker freehand simplification, $O(N)$ text wrapping with `TextLayout` caching, reused tessellation scratch buffers with clip culling, zero-clone swap-based Undo/Redo, plus a re-check updates button next to **Update** in Settings.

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
- **Built-in Streaming Auto-Updater:** `ureq` (`native-tls` on Windows/macOS, `rustls` on Linux) checks with ETag caching, live progress bar, `ed25519-compact` + `SHA256SUMS.txt` verification, and silent self-relaunch.
- **Export Formats (`PNG | JPEG | WebP`) & Command Undo:** 50-step zero-clone Undo/Redo, parallel multi-format Windows clipboard (`RGB8` PNG + zero-copy `CF_DIB`), atomic file saving, and non-blocking async export (`Cmd/Ctrl + C` / `Cmd/Ctrl + S`).
- **Flexible Hotkeys, Autostart & System Fonts:** Custom shortcuts including bare `PrintScreen` / `F1–F12`, **Launch at startup** toggle, `fc-match` system font discovery on Linux, JSON settings with automatic `.conf` migration, single-instance guard, and panic crash logging.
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
