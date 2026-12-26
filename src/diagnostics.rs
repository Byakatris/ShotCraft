use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "windows"))]
use std::process::{Command, Stdio};
use std::sync::Mutex;

const MAX_LOG_BYTES: u64 = 256 * 1024;
static LOG_LOCK: Mutex<()> = Mutex::new(());

/// Return the path to the persistent ShotCraft log file.
pub fn log_path() -> PathBuf {
    let base = dirs::config_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("ShotCraft").join("shotcraft.log")
}

/// Ensure the log parent directory exists and open it in the system file manager.
pub fn open_log_dir() {
    let path = log_path();
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    if !path.exists() {
        append_log_entry(&path, "INFO", "diagnostics", "Log file initialized");
    }
    crate::platform::open_folder(dir);
}

/// Install a global panic hook so crashes are written to `shotcraft.log`.
pub fn install_panic_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let loc = info.location().map_or_else(
            || "<unknown>".to_string(),
            |l| format!("{}:{}:{}", l.file(), l.line(), l.column()),
        );
        let msg = info
            .payload()
            .downcast_ref::<&str>()
            .copied()
            .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
            .unwrap_or("<non-string panic payload>");
        let thread = std::thread::current()
            .name()
            .unwrap_or("unnamed")
            .to_string();
        log_error("panic", &format!("thread '{thread}' panicked at {loc}: {msg}"));
        prev(info);
    }));
}

fn append_log_entry(path: &Path, level: &str, context: &str, msg: &str) {
    let _guard = LOG_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }

    let truncate = fs::metadata(path).is_ok_and(|m| m.len() > MAX_LOG_BYTES);

    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!truncate)
        .truncate(truncate)
        .open(path);

    if let Ok(mut f) = file {
        let ts = crate::platform::LocalDateTime::now();
        let _ = writeln!(
            f,
            "[{:04}-{:02}-{:02} {:02}:{:02}:{:02}] {level} [{context}]: {msg}",
            ts.year, ts.month, ts.day, ts.hour, ts.minute, ts.second
        );
    }
}

/// Append a timestamped informational entry to `shotcraft.log`.
pub fn log_info(context: &str, msg: &str) {
    println!("[ShotCraft] {context}: {msg}");
    append_log_entry(&log_path(), "INFO", context, msg);
}

/// Append a timestamped error entry to `shotcraft.log` (rotating when > 256 KiB) and print to stderr.
pub fn log_error(context: &str, msg: &str) {
    eprintln!("[ShotCraft] {context}: {msg}");
    append_log_entry(&log_path(), "ERROR", context, msg);
}

/// Log an informational message and show a non-blocking native OS notification when supported.
pub fn notify_info(title: &str, msg: &str) {
    log_info(title, msg);
    show_os_notification(title, msg, false);
}

/// Log an error and surface a non-blocking native OS notification when supported.
pub fn notify_error(title: &str, msg: &str) {
    log_error(title, msg);
    show_os_notification(title, msg, true);
}

/// Show a non-blocking native OS alert dialog with a primary action button.
pub fn show_action_error_dialog(
    context: &str,
    title: &str,
    body: &str,
    err_detail: &str,
    action_label: &str,
    close_label: &str,
    on_action: impl FnOnce() + Send + 'static,
) {
    log_error(context, err_detail);
    let title = title.to_string();
    let body = body.to_string();
    let err_detail = err_detail.to_string();
    let action_label = action_label.to_string();
    let close_label = close_label.to_string();

    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            let full_msg = if err_detail.trim().is_empty() {
                body
            } else {
                format!("{body}\n\n{err_detail}")
            };
            let script = format!(
                "display alert \"{}\" message \"{}\" as critical buttons {{\"{}\", \"{}\"}} default button \"{}\"",
                escape_applescript(&title),
                escape_applescript(&full_msg),
                escape_applescript(&close_label),
                escape_applescript(&action_label),
                escape_applescript(&action_label),
            );
            if let Ok(out) = Command::new("osascript").arg("-e").arg(script).output() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if stdout.contains(&action_label) {
                    on_action();
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let _ = close_label;
            let full_msg = if err_detail.trim().is_empty() {
                format!("{body}\n\n{action_label}?")
            } else {
                format!("{body}\n\n{err_detail}\n\n{action_label}?")
            };
            let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let msg_w: Vec<u16> = full_msg.encode_utf16().chain(std::iter::once(0)).collect();
            // MB_YESNO (0x4) | MB_ICONERROR (0x10)
            let flags: u32 = 0x0000_0014;
            const IDYES: i32 = 6;
            #[link(name = "user32")]
            // SAFETY: Standard Win32 user32 `MessageBoxW` import with matching `system` ABI signature.
            unsafe extern "system" {
                fn MessageBoxW(
                    hwnd: *mut std::ffi::c_void,
                    text: *const u16,
                    caption: *const u16,
                    utype: u32,
                ) -> i32;
            }
            // SAFETY: `msg_w` and `title_w` are NUL-terminated UTF-16 `Vec<u16>` buffers owned by this thread.
            let res = unsafe {
                MessageBoxW(std::ptr::null_mut(), msg_w.as_ptr(), title_w.as_ptr(), flags)
            };
            if res == IDYES {
                on_action();
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = (action_label, close_label, on_action);
            let full_msg = if err_detail.trim().is_empty() {
                body
            } else {
                format!("{body}\n{err_detail}")
            };
            let _ = Command::new("notify-send")
                .args(["-u", "critical", &title, &full_msg])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

/// Show a non-blocking native OS informational dialog with a primary action button.
pub fn show_action_info_dialog(
    context: &str,
    title: &str,
    body: &str,
    action_label: &str,
    close_label: &str,
    on_action: impl FnOnce() + Send + 'static,
) {
    log_info(context, body);
    let title = title.to_string();
    let body = body.to_string();
    let action_label = action_label.to_string();
    let close_label = close_label.to_string();

    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            let script = format!(
                "display alert \"{}\" message \"{}\" as informational buttons {{\"{}\", \"{}\"}} default button \"{}\"",
                escape_applescript(&title),
                escape_applescript(&body),
                escape_applescript(&close_label),
                escape_applescript(&action_label),
                escape_applescript(&action_label),
            );
            if let Ok(out) = Command::new("osascript").arg("-e").arg(script).output() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                if stdout.contains(&action_label) {
                    on_action();
                }
            }
        }

        #[cfg(target_os = "windows")]
        {
            let _ = (action_label, close_label);
            let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let msg_w: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
            // MB_YESNO (0x4) | MB_ICONINFORMATION (0x40)
            let flags: u32 = 0x0000_0044;
            const IDYES: i32 = 6;
            #[link(name = "user32")]
            // SAFETY: Standard Win32 user32 `MessageBoxW` import with matching `system` ABI signature.
            unsafe extern "system" {
                fn MessageBoxW(
                    hwnd: *mut std::ffi::c_void,
                    text: *const u16,
                    caption: *const u16,
                    utype: u32,
                ) -> i32;
            }
            // SAFETY: `msg_w` and `title_w` are NUL-terminated UTF-16 `Vec<u16>` buffers owned by this thread.
            let res = unsafe {
                MessageBoxW(std::ptr::null_mut(), msg_w.as_ptr(), title_w.as_ptr(), flags)
            };
            if res == IDYES {
                on_action();
            }
        }

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            let _ = (action_label, close_label, on_action);
            let _ = Command::new("notify-send")
                .args(["-u", "normal", &title, &body])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
        }
    });
}

/// Show a non-blocking native OS dialog on update failure with a direct action to open GitHub Releases.
pub fn show_update_failed_dialog(
    title: &str,
    body: &str,
    err_detail: &str,
    open_github_label: &str,
    close_label: &str,
    url: &str,
) {
    let target_url = if crate::updater::is_trusted_release_page_url(url) {
        url.to_string()
    } else {
        crate::updater::RELEASES_PAGE_URL.to_string()
    };
    show_action_error_dialog(
        "updater.failed",
        title,
        body,
        err_detail,
        open_github_label,
        close_label,
        move || crate::platform::open_url(&target_url),
    );
}

fn show_os_notification(title: &str, msg: &str, is_error: bool) {
    #[cfg(target_os = "macos")]
    {
        let _ = is_error;
        let esc_title = escape_applescript(title);
        let esc_msg = escape_applescript(msg);
        let script = format!("display notification \"{esc_msg}\" with title \"{esc_title}\"");
        let _ = Command::new("osascript")
            .arg("-e")
            .arg(script)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }

    #[cfg(target_os = "windows")]
    {
        if !is_error {
            return;
        }
        let title_w: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
        let msg_w: Vec<u16> = msg.encode_utf16().chain(std::iter::once(0)).collect();
        // MB_OK | MB_ICONERROR (without MB_SETFOREGROUND so active apps aren't hijacked)
        let flags: u32 = 0x0000_0010;
        std::thread::spawn(move || {
            #[link(name = "user32")]
            // SAFETY: Standard Win32 user32 `MessageBoxW` import with matching `system` ABI signature.
            unsafe extern "system" {
                fn MessageBoxW(
                    hwnd: *mut std::ffi::c_void,
                    text: *const u16,
                    caption: *const u16,
                    utype: u32,
                ) -> i32;
            }
            // SAFETY: `msg_w` and `title_w` are NUL-terminated UTF-16 `Vec<u16>` buffers owned by this closure and kept alive across the synchronous `MessageBoxW` call.
            unsafe {
                MessageBoxW(std::ptr::null_mut(), msg_w.as_ptr(), title_w.as_ptr(), flags);
            }
        });
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let urgency = if is_error { "normal" } else { "low" };
        let _ = Command::new("notify-send")
            .args(["-u", urgency, title, msg])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

#[cfg(target_os = "macos")]
fn escape_applescript(input: &str) -> String {
    input.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_log_entry_creates_and_rotates_oversized_file() {
        let dir = std::env::temp_dir().join(format!("shotcraft_diag_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let log_file = dir.join("shotcraft.log");

        append_log_entry(&log_file, "INFO", "boot", "started cleanly");
        let content = fs::read_to_string(&log_file).unwrap();
        assert!(content.contains("INFO [boot]: started cleanly"));

        // Force file over MAX_LOG_BYTES and ensure next append rotates cleanly
        let filler = vec![b'A'; (MAX_LOG_BYTES as usize) + 512];
        fs::write(&log_file, filler).unwrap();

        append_log_entry(&log_file, "ERROR", "test", "rotated entry");
        let rotated = fs::read_to_string(&log_file).unwrap();
        assert!(rotated.contains("ERROR [test]: rotated entry"));
        assert!(rotated.len() < 1024);

        let _ = fs::remove_dir_all(&dir);
    }
}
