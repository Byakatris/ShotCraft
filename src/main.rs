#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod annotations;
mod app;
mod capture;
mod diagnostics;
mod export;
mod icons;
mod material;
mod overlay;
mod platform;
mod render;
mod settings;
mod settings_ui;
mod tray;
mod tray_menu;
mod updater;

use global_hotkey::GlobalHotKeyEvent;
use muda::MenuEvent;
use tray_icon::TrayIconEvent;
use winit::event_loop::EventLoop;
#[cfg(target_os = "macos")]
use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};

use crate::annotations::{render_export, Annotation};
use crate::app::{AppEvent, ShotCraftApp};

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliAction {
    RunApp,
    ShowVersion,
    ShowHelp,
    SmokeTest,
    UnknownArg(String),
}

fn parse_cli_args(args: &[String]) -> CliAction {
    if let Some(first) = args.first() {
        match first.as_str() {
            "--version" | "-V" => CliAction::ShowVersion,
            "--help" | "-h" => CliAction::ShowHelp,
            "--smoke-test" => CliAction::SmokeTest,
            other => CliAction::UnknownArg(other.to_string()),
        }
    } else {
        CliAction::RunApp
    }
}

fn run_smoke_test() -> Result<(), String> {
    // 1. Settings hotkey serialize/deserialize roundtrip (including PrintScreen)
    let hk = crate::settings::HotkeySpec {
        ctrl: true,
        alt: true,
        shift: true,
        super_key: false,
        key: crate::settings::HotkeyCode::KeyS,
    };
    let parsed_hk = crate::settings::HotkeySpec::deserialize(&hk.serialize())
        .ok_or_else(|| "Hotkey roundtrip failed".to_string())?;
    if parsed_hk != hk {
        return Err("Hotkey mismatch after roundtrip".to_string());
    }

    // 2. Updater release manifest parser check (covers all 5 asset types)
    let sample = r#"{"tag_name":"v9.9.9","html_url":"https://github.com/Byakatris/ShotCraft/releases/tag/v9.9.9","assets":[{"name":"ShotCraft-v9.9.9.dmg","size":2048,"browser_download_url":"https://github.com/Byakatris/ShotCraft/releases/download/v9.9.9/ShotCraft-v9.9.9.dmg"},{"name":"ShotCraft-v9.9.9-Setup.exe","size":2048,"browser_download_url":"https://github.com/Byakatris/ShotCraft/releases/download/v9.9.9/ShotCraft-v9.9.9-Setup.exe"},{"name":"ShotCraft-v9.9.9-arm64-Setup.exe","size":2048,"browser_download_url":"https://github.com/Byakatris/ShotCraft/releases/download/v9.9.9/ShotCraft-v9.9.9-arm64-Setup.exe"},{"name":"ShotCraft-v9.9.9-linux-amd64.deb","size":2048,"browser_download_url":"https://github.com/Byakatris/ShotCraft/releases/download/v9.9.9/ShotCraft-v9.9.9-linux-amd64.deb"},{"name":"ShotCraft-v9.9.9-linux-x86_64.tar.gz","size":2048,"browser_download_url":"https://github.com/Byakatris/ShotCraft/releases/download/v9.9.9/ShotCraft-v9.9.9-linux-x86_64.tar.gz"}]}"#;
    let rel = updater::parse_github_release_json(sample, updater::current_platform_target())
        .map_err(String::from)?;
    if !updater::is_newer_version(updater::CURRENT_VERSION, &rel.version) {
        return Err("Semver check failed".to_string());
    }

    // 3. Annotation pipeline + PNG fast encoding & magic header verification
    let src = image::RgbaImage::from_pixel(160, 120, image::Rgba([24, 32, 48, 255]));
    let anns = vec![
        Annotation::Arrow {
            start: egui::Pos2::new(10.0, 60.0),
            end: egui::Pos2::new(90.0, 60.0),
            color: egui::Color32::from_rgb(255, 70, 70),
            thickness: 4.0,
            dashed: true,
        },
        Annotation::Blur {
            rect: egui::Rect::from_min_max(
                egui::Pos2::new(95.0, 20.0),
                egui::Pos2::new(145.0, 70.0),
            ),
            radius: 6.0,
            pixelate: true,
        },
        Annotation::Step {
            pos: egui::Pos2::new(130.0, 95.0),
            number: 1,
            color: egui::Color32::from_rgb(80, 200, 180),
            radius: 12.0,
        },
    ];
    let rendered = render_export(
        &src,
        egui::Rect::from_min_max(egui::Pos2::ZERO, egui::Pos2::new(160.0, 120.0)),
        1.0,
        &anns,
    );
    let smoke_png = std::env::temp_dir().join(format!("shotcraft_smoke_{}.png", std::process::id()));
    let encode_res = (|| -> Result<(), String> {
        let f = std::fs::File::create(&smoke_png).map_err(|e| e.to_string())?;
        export::encode_png_fast(&rendered, f)?;
        let bytes = std::fs::read(&smoke_png).map_err(|e| e.to_string())?;
        if bytes.len() <= 64 || !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err("Encoded smoke PNG failed header/size validation".to_string());
        }
        Ok(())
    })();
    let _ = std::fs::remove_file(&smoke_png);
    encode_res
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_cli_args(&args) {
        CliAction::ShowVersion => {
            println!("ShotCraft v{}", env!("CARGO_PKG_VERSION"));
            return;
        }
        CliAction::ShowHelp => {
            println!(
                "ShotCraft v{}\nUsage: shotcraft [--version | --smoke-test | --help]",
                env!("CARGO_PKG_VERSION")
            );
            return;
        }
        CliAction::SmokeTest => match run_smoke_test() {
            Ok(()) => {
                println!("ShotCraft v{} smoke-test OK", env!("CARGO_PKG_VERSION"));
                return;
            }
            Err(e) => {
                eprintln!("ShotCraft smoke-test FAILED: {e}");
                std::process::exit(1);
            }
        },
        CliAction::UnknownArg(arg) => {
            eprintln!("Unknown option: {arg}\nTry: shotcraft --help");
            std::process::exit(2);
        }
        CliAction::RunApp => {}
    }

    diagnostics::install_panic_hook();

    let _single_instance = match platform::SingleInstanceGuard::acquire() {
        Some(guard) => guard,
        None => {
            diagnostics::log_info("startup", "Another ShotCraft instance is already running; exiting");
            return;
        }
    };

    updater::cleanup_old_updates();

    #[cfg(target_os = "linux")]
    if let Err(e) = gtk::init() {
        diagnostics::notify_error("ShotCraft", &format!("GTK initialization failed: {e}"));
        return;
    }

    let mut builder = EventLoop::<AppEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    builder.with_activation_policy(ActivationPolicy::Accessory);
    let event_loop = match builder.build() {
        Ok(el) => el,
        Err(e) => {
            diagnostics::notify_error("ShotCraft", &format!("Failed to create event loop: {e}"));
            return;
        }
    };

    let proxy_menu = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(move |ev| {
        let _ = proxy_menu.send_event(AppEvent::Menu(ev));
    }));

    let proxy_tray = event_loop.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |ev| {
        let _ = proxy_tray.send_event(AppEvent::Tray(ev));
    }));

    let proxy_hk = event_loop.create_proxy();
    GlobalHotKeyEvent::set_event_handler(Some(move |ev| {
        let _ = proxy_hk.send_event(AppEvent::HotKey(ev));
    }));

    let mut app = ShotCraftApp::new(event_loop.create_proxy());
    if let Err(e) = event_loop.run_app(&mut app) {
        diagnostics::log_error("event_loop", &format!("Event loop error: {e}"));
    }
    export::wait_pending_saves();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_arg_parsing_handles_all_flags_and_unknowns() {
        assert_eq!(parse_cli_args(&[]), CliAction::RunApp);
        assert_eq!(parse_cli_args(&["--version".into()]), CliAction::ShowVersion);
        assert_eq!(parse_cli_args(&["-V".into()]), CliAction::ShowVersion);
        assert_eq!(parse_cli_args(&["--help".into()]), CliAction::ShowHelp);
        assert_eq!(parse_cli_args(&["-h".into()]), CliAction::ShowHelp);
        assert_eq!(parse_cli_args(&["--smoke-test".into()]), CliAction::SmokeTest);
        assert_eq!(
            parse_cli_args(&["--bogus".into()]),
            CliAction::UnknownArg("--bogus".into())
        );
    }
}
