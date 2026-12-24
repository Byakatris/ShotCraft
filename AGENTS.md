---
description: Performance, binary size, GPU/UI, and cross-platform release guardrails for ShotCraft (Rust desktop screenshot & annotation app).
---

# ShotCraft Engineering Guardrails

## Binary Size, Profiles & Compiler Flags
- **Keep `egui`/`egui-winit` with `default-features = false`** so `epaint_default_fonts` (~1.4 MB) is never pulled in.
- **Keep `opt-level = "z"` aware of SIMD/vectorization:** LLVM `-Oz` disables loop/SLP auto-vectorization. Hot compression/codec crates actually used at runtime (`fdeflate`, `crc32fast`, `simd-adler32`, `png`, `image-webp`, `ab_glyph`) must keep `opt-level = 3` (note: `zune-jpeg` is decode-only; `CompressionType::Fast` uses `fdeflate`, not `flate2`/`miniz_oxide`).
- **Disable dead dependency logging in release:** keep `release_max_level_off` on `log` and `tracing` if ShotCraft uses `src/diagnostics.rs` instead of a logger subscriber.
- **Do NOT enable `panic_immediate_abort` or `-Z location-detail=none`** in release builds unless explicitly replacing `diagnostics::install_panic_hook()` crash logging.
- **Do NOT pack Windows binaries with UPX:** it triggers Defender/SmartScreen false positives, hurts NSIS `/SOLID lzma` compression, and breaks Authenticode signing.
- **Fonts:** Prefer subsetting bundled `assets/Roboto-Medium.ttf` (Latin + Latin-Ext-A + Cyrillic + UI symbols, no hinting/GSUB/post) over replacing it with OS system fonts (which load 1–8 MB onto heap RAM and break cross-OS layout parity). Never keep duplicate font byte caches across `settings/fonts.rs` and `annotations/mod.rs`.

## GPU, Overlay & Event Loop Invariants
- **Zero wasted depth/stencil:** Request `depth_size = 0` and `stencil_size = 0` in `glutin` (`egui_glow` does not use depth/stencil).
- **No uncapped render spin-loops:**
  - Always honor `disable_vsync` in `WindowsDCompPresenter::present` (`Present(1, 0)` when VSync is requested) and avoid per-frame `dcomp_device.Commit()` or `framebuffer_renderbuffer` re-attach.
  - Never trigger uncapped `request_redraw()` loops on springs or double-call `request_all_redraws()` on `CursorMoved`; redraw only dirty monitor panes and forward non-zero `egui` `repaint_delay` to `ControlFlow::WaitUntil`.
- **No dynamic fractional font sizes in animations:** Never pass spring-animated sizes to `egui::FontId` (e.g., `icons.rs`), which causes per-frame GPU font atlas re-uploads.
- **No blocking UI thread on Copy/Save:** Hide the overlay (or open `CaptureFlashWindow`) before running CPU export/encoding/clipboard work on a background thread; encode opaque screenshots as `RGB8` (not `RGBA8`).
- **Zero idle polling on Linux:** Do not use infinite `WaitUntil(now + 120ms)` GTK polling when idle in tray.

## Cross-Platform Packaging & Updater Compatibility
- **Linux runner & PipeWire floor:** Use `ubuntu-24.04` (or `debian:12` with PipeWire >= 0.3.65) for Linux CI/Releases — `xcap 0.9` / `libspa 0.10` fails to compile against `ubuntu-22.04`'s PipeWire `0.3.48`. Use `dpkg-deb -Zxz -z9` and ship SVG (`app_icon.svg`) or properly resized 512×512 optimized PNG icons.
- **Linux linker flags (`ld.bfd`):** On `ubuntu-24.04`, GNU `ld.bfd` rejects `-Wl,--icf=safe`; use `-Wl,--gc-sections` and `-Wl,--as-needed` under `[target.x86_64-unknown-linux-gnu]` in `.cargo/config.toml`.
- **Windows cross-target Clippy & `windows` 0.62 API:** Before pushing changes touching `src/platform/windows.rs` or `src/render/win_present.rs`, run `RUSTFLAGS="-D warnings" cargo clippy --all-targets --target x86_64-pc-windows-msvc -- -D warnings` (not just `cargo check`). Note: in `windows = "0.62"`, `IDXGIOutput::GetDesc()` takes 0 args and returns `Result<DXGI_OUTPUT_DESC>`.
- **Cross-OS `dead_code` under `-D warnings`:** Any helper module compiled under `cfg(test)` on Linux while only called by macOS/Windows backends (e.g., `src/ocr/preprocess.rs`) must carry `#![cfg_attr(not(any(target_os = "macos", target_os = "windows")), allow(dead_code))]` so `ubuntu-24.04` CI does not fail.
- **App size in descriptions:** When stating ShotCraft's app size in `README.md` or release notes, always report the **average size across all newest platform packages** (`.dmg`, `-Setup.exe`, `-arm64-Setup.exe`, `.deb`, `.tar.gz`), never a single binary's size.
- **macOS DMG:** Use `hdiutil -format ULMO` (LZMA, supported since macOS 10.15; ShotCraft requires 12.0+) and optimize `.iconset` PNGs before `iconutil`.
- **Updater backward compatibility:** Do not remove `.tar.gz` Linux release artifacts without a 2-step migration in `src/updater/mod.rs` (older clients hardcode `.tar.gz` + `tar -xzf`). Always enforce a hard byte cap (`128 MiB`) while streaming downloads, keep canonical Ed25519 verification (`ed25519-compact`), and ensure `export::wait_pending_saves()` completes before spawning `Setup.exe /S`.
- **Test builds labeling:** Any test/prerelease build must carry `-test` in `Cargo.toml` version (e.g., `0.7.9-test`) so the Settings window title and footer badge automatically label it as `TEST`.

## OCR & Text Selection Invariants
- **Unified OCR pipeline (no per-character hacks):** Never add separate ROI/strip passes or special-case logic for specific digits/characters (e.g., `"0:"` strip hacks). All digits, letters, and symbols must be recognized by one unified general-purpose pipeline (`src/ocr/preprocess.rs` + platform OCR backend + `src/ocr/icon_filter.rs` pure-Rust topology/color UI-chrome filter).
- **Typed `CGImage` FFI for `objc2`:** Never pass `*mut c_void` to `VNImageRequestHandler::initWithCGImage:options:`; use an opaque `#[repr(C)] struct CGImage` implementing `RefEncode` (`^{CGImage=}`) so debug builds (`cargo test`) do not panic.
- **Vision language & latency guardrails:** Always pass the explicit 10-language list (active UI language first, excluding `ru-RU`) to `VNRecognizeTextRequest::setRecognitionLanguages:` — leaving it unset with `automaticallyDetectsLanguage = true` causes 11–14 s scans. Start OCR eagerly in the background as soon as `Mode::Annotating` begins (and on demand when `Tool::Ocr` is selected in Mode 4 Screen Draw).
- **Overlay UX & hotkeys:** Keep `Tool::Ocr` on `KeyCode::Minus` (`[-]`, since `Digit0` is `Tool::Blur`), and never draw persistent boxes or underlines around unselected recognized text.
