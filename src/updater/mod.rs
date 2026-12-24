mod sha256;
mod signature;

use std::fmt;
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Deserialize;
use ::sha2::{Digest, Sha256};
pub use sha256::parse_sha256sums;
pub use signature::{verify_checksums_if_configured, RELEASE_SIGNING_PUBKEY_HEX};

pub const RELEASES_API_URL: &str =
    "https://api.github.com/repos/Byakatris/ShotCraft/releases/latest";
pub const RELEASES_PAGE_URL: &str = "https://github.com/Byakatris/ShotCraft/releases/latest";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Typed errors emitted by the ShotCraft auto-updater pipeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdaterError {
    Network(String),
    Parse(String),
    UntrustedUrl(String),
    InvalidFilename(String),
    Verification(String),
    Io(String),
    UnsupportedPlatform(String),
}

impl fmt::Display for UpdaterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(msg)
            | Self::Parse(msg)
            | Self::UntrustedUrl(msg)
            | Self::InvalidFilename(msg)
            | Self::Verification(msg)
            | Self::Io(msg)
            | Self::UnsupportedPlatform(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for UpdaterError {}

impl From<UpdaterError> for String {
    fn from(err: UpdaterError) -> Self {
        err.to_string()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag_name: String,
    pub html_url: String,
    pub asset_name: String,
    pub download_url: String,
    pub asset_size: Option<u64>,
    pub checksums_url: Option<String>,
    pub checksums_sig_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(ReleaseInfo),
    Downloading { version: String, progress: f32 },
    Installed(String),
    OpenedManual(String),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckResult {
    UpToDate {
        etag: Option<String>,
    },
    NotModified,
    Available {
        info: ReleaseInfo,
        etag: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallAction {
    ExitToComplete(String),
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    OpenedManual(String),
}

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlatformTarget {
    MacOsArm64,
    MacOsX64,
    WindowsX64,
    WindowsArm64,
    LinuxDeb,
    LinuxTarGz,
    Unsupported,
}

/// Detect the target release package kind for the running OS, CPU architecture, and install layout.
pub fn current_platform_target() -> PlatformTarget {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        PlatformTarget::MacOsArm64
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        PlatformTarget::MacOsX64
    }
    #[cfg(all(target_os = "macos", not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
    {
        PlatformTarget::Unsupported
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        PlatformTarget::WindowsArm64
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        PlatformTarget::WindowsX64
    }
    #[cfg(all(target_os = "windows", not(any(target_arch = "aarch64", target_arch = "x86_64"))))]
    {
        PlatformTarget::Unsupported
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        if std::env::current_exe()
            .ok()
            .is_some_and(|p| p == Path::new("/usr/bin/shotcraft"))
        {
            PlatformTarget::LinuxDeb
        } else {
            PlatformTarget::LinuxTarGz
        }
    }
    #[cfg(all(target_os = "linux", not(target_arch = "x86_64")))]
    {
        PlatformTarget::Unsupported
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        PlatformTarget::Unsupported
    }
}

/// Parse semantic version tags such as `"v0.6.0"`, `"0.7"`, or `"v1.2.3-rc1"`, returning `((maj, min, pat), is_stable)`.
fn parse_semver_full(raw: &str) -> Option<((u32, u32, u32), bool)> {
    let trimmed = raw.trim();
    let cleaned = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if cleaned.is_empty() {
        return None;
    }
    let without_build = cleaned.split('+').next().unwrap_or(cleaned);
    let (core, is_stable) = match without_build.split_once('-') {
        Some((c, pre)) if !pre.is_empty() => (c, false),
        Some(_) => return None,
        None => (without_build, true),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next()?.parse::<u32>().ok()?;
    let patch = match parts.next() {
        Some(p) if !p.is_empty() => p.parse::<u32>().ok()?,
        Some(_) => return None,
        None => 0,
    };
    if parts.next().is_some() {
        return None;
    }
    Some(((major, minor, patch), is_stable))
}

/// Parse semantic version tags into `(major, minor, patch)`.
pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32)> {
    parse_semver_full(raw).map(|(v, _)| v)
}

/// Return `true` iff `latest` parses to a strictly higher semver than `current` (with stable > prerelease).
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    match (parse_semver_full(current), parse_semver_full(latest)) {
        (Some(cur), Some(lat)) => lat > cur,
        _ => false,
    }
}

fn has_unsafe_url_chars(url: &str) -> bool {
    let trimmed = url.trim();
    let lower = trimmed.to_ascii_lowercase();
    trimmed.is_empty()
        || trimmed.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(
                    c,
                    '\\' | '&' | '|' | '<' | '>' | '^' | '!' | '"' | '\'' | '`' | ';' | '$'
                )
        })
        || lower.contains("..")
        || lower.contains("%2e")
}

/// Allow downloads strictly over HTTPS from this repository's official GitHub Releases downloads path.
/// (`ureq` is configured with HTTPS-only redirects when following GitHub's signed CDN redirect.)
pub fn is_trusted_download_url(url: &str) -> bool {
    let trimmed = url.trim();
    !has_unsafe_url_chars(trimmed)
        && trimmed.starts_with("https://github.com/Byakatris/ShotCraft/releases/download/")
}

/// Allow browser release pages only on the canonical repository releases URL.
pub fn is_trusted_release_page_url(url: &str) -> bool {
    let trimmed = url.trim();
    !has_unsafe_url_chars(trimmed)
        && trimmed.starts_with("https://github.com/Byakatris/ShotCraft/")
}

fn sanitize_asset_filename(name: &str) -> Result<String, UpdaterError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
    {
        return Err(UpdaterError::InvalidFilename(format!(
            "Unsafe asset filename: {name}"
        )));
    }
    Ok(trimmed.to_string())
}

fn append_part_suffix(dest: &Path) -> PathBuf {
    let mut os = dest.as_os_str().to_os_string();
    os.push(".part");
    PathBuf::from(os)
}

fn update_dir_path() -> PathBuf {
    let base = dirs::cache_dir()
        .or_else(dirs::config_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join("ShotCraft").join("update")
}

fn private_update_dir() -> Result<PathBuf, UpdaterError> {
    let dir = update_dir_path();
    fs::create_dir_all(&dir)
        .map_err(|e| UpdaterError::Io(format!("Cannot create update cache dir: {e}")))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&dir, fs::Permissions::from_mode(0o700));
    }
    Ok(dir)
}

#[derive(Deserialize)]
struct GitHubAsset {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    browser_download_url: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

#[derive(Deserialize)]
struct GitHubRelease {
    #[serde(default)]
    tag_name: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    assets: Option<Vec<GitHubAsset>>,
}

struct ParsedAsset<'a> {
    name: &'a str,
    download_url: &'a str,
    size: Option<u64>,
}

fn select_asset<'a>(assets: &'a [ParsedAsset<'a>], target: PlatformTarget) -> Option<&'a ParsedAsset<'a>> {
    let find_suffix = |suffix: &str| -> Option<&'a ParsedAsset<'a>> {
        assets
            .iter()
            .find(|a| a.name.to_ascii_lowercase().ends_with(suffix))
    };

    match target {
        PlatformTarget::MacOsArm64 => assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with(".dmg") && !n.contains("x86_64") && !n.contains("intel")
            })
            .or_else(|| find_suffix(".dmg")),
        // Intentionally require an x86_64/Intel/Universal DMG instead of offering an arm64 binary.
        PlatformTarget::MacOsX64 => assets.iter().find(|a| {
            let n = a.name.to_ascii_lowercase();
            n.ends_with(".dmg")
                && (n.contains("x86_64")
                    || n.contains("x64")
                    || n.contains("intel")
                    || n.contains("universal"))
        }),
        PlatformTarget::WindowsArm64 => find_suffix("-arm64-setup.exe")
            .or_else(|| {
                assets.iter().find(|a| {
                    let n = a.name.to_ascii_lowercase();
                    n.ends_with(".exe") && n.contains("arm64")
                })
            })
            .or_else(|| find_suffix("-setup.exe")),
        PlatformTarget::WindowsX64 => assets
            .iter()
            .find(|a| {
                let n = a.name.to_ascii_lowercase();
                n.ends_with("-setup.exe") && !n.contains("arm64")
            })
            .or_else(|| {
                assets.iter().find(|a| {
                    let n = a.name.to_ascii_lowercase();
                    n.ends_with(".exe") && !n.contains("arm64")
                })
            }),
        PlatformTarget::LinuxDeb => find_suffix(".deb").or_else(|| find_suffix(".tar.gz")),
        PlatformTarget::LinuxTarGz => find_suffix(".tar.gz").or_else(|| find_suffix(".deb")),
        PlatformTarget::Unsupported => None,
    }
}

/// Parse a GitHub `/releases/latest` JSON payload and select the installer asset for `target`.
pub fn parse_github_release_json(
    json: &str,
    target: PlatformTarget,
) -> Result<ReleaseInfo, UpdaterError> {
    let root: GitHubRelease = serde_json::from_str(json)
        .map_err(|e| UpdaterError::Parse(format!("Invalid release JSON: {e}")))?;

    if root.draft || root.prerelease {
        return Err(UpdaterError::Parse("Draft or prerelease ignored".to_string()));
    }

    let tag_name = root
        .tag_name
        .ok_or_else(|| UpdaterError::Parse("Release JSON missing tag_name".to_string()))?;

    let trimmed_tag = tag_name.trim().strip_prefix(['v', 'V']).unwrap_or(tag_name.trim());
    let ((maj, min, pat), is_pre) = parse_semver_full(&tag_name)
        .ok_or_else(|| UpdaterError::Parse(format!("Invalid release tag semver: {tag_name}")))?;
    let version = if is_pre {
        trimmed_tag.to_string()
    } else {
        format!("{maj}.{min}.{pat}")
    };

    let html_url = root
        .html_url
        .as_deref()
        .filter(|u| is_trusted_release_page_url(u))
        .unwrap_or(RELEASES_PAGE_URL)
        .to_string();

    let assets_json = root
        .assets
        .ok_or_else(|| UpdaterError::Parse("Release JSON missing assets array".to_string()))?;

    let mut parsed_assets = Vec::with_capacity(assets_json.len());
    for item in &assets_json {
        let Some(name) = item.name.as_deref() else {
            continue;
        };
        let Some(download_url) = item.browser_download_url.as_deref() else {
            continue;
        };
        parsed_assets.push(ParsedAsset {
            name,
            download_url,
            size: item.size,
        });
    }

    let checksums_url = parsed_assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .map(|a| a.download_url)
        .filter(|u| is_trusted_download_url(u))
        .map(str::to_string);

    let checksums_sig_url = parsed_assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt.sig"))
        .map(|a| a.download_url)
        .filter(|u| is_trusted_download_url(u))
        .map(str::to_string);

    let chosen = select_asset(&parsed_assets, target).ok_or_else(|| {
        UpdaterError::UnsupportedPlatform(format!("No compatible installer asset found for {target:?}"))
    })?;

    if !is_trusted_download_url(chosen.download_url) {
        return Err(UpdaterError::UntrustedUrl(format!(
            "Untrusted download URL rejected: {}",
            chosen.download_url
        )));
    }

    let asset_name = sanitize_asset_filename(chosen.name)?;

    Ok(ReleaseInfo {
        version,
        tag_name,
        html_url,
        asset_name,
        download_url: chosen.download_url.to_string(),
        asset_size: chosen.size,
        checksums_url,
        checksums_sig_url,
    })
}

fn build_agent_with_redirects(connect_secs: u64, global_secs: u64, max_redirects: u32) -> ureq::Agent {
    let builder = ureq::Agent::config_builder()
        .https_only(true)
        .http_status_as_error(false)
        .max_redirects(max_redirects)
        .timeout_connect(Some(Duration::from_secs(connect_secs)))
        .timeout_global(Some(Duration::from_secs(global_secs)))
        .user_agent(format!("ShotCraft/{CURRENT_VERSION}"));

    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let builder = builder.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );

    builder.build().into()
}

fn build_agent(connect_secs: u64, global_secs: u64) -> ureq::Agent {
    build_agent_with_redirects(connect_secs, global_secs, 5)
}

fn http_get_text_with_etag(
    url: &str,
    if_none_match: Option<&str>,
) -> Result<Option<(String, Option<String>)>, UpdaterError> {
    let agent = build_agent(10, 25);
    let mut req = agent
        .get(url)
        .header("Accept", "application/vnd.github+json");
    if let Some(etag) = if_none_match.filter(|s| !s.trim().is_empty()) {
        req = req.header("If-None-Match", etag);
    }
    let mut res = req
        .call()
        .map_err(|e| UpdaterError::Network(format!("HTTP request failed: {e}")))?;
    let status = res.status().as_u16();
    if status == 304 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        return Err(UpdaterError::Network(format!(
            "HTTP request returned status {status}"
        )));
    }
    let etag = res
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let text = res
        .body_mut()
        .with_config()
        .limit(2 * 1024 * 1024)
        .read_to_string()
        .map_err(|e| UpdaterError::Parse(format!("Invalid HTTP body: {e}")))?;
    Ok(Some((text, etag)))
}

fn http_get_text(url: &str) -> Result<String, UpdaterError> {
    http_get_text_with_etag(url, None)?
        .map(|(text, _)| text)
        .ok_or_else(|| UpdaterError::Network("Unexpected 304 response".to_string()))
}

fn http_download_file<F: FnMut(u64, Option<u64>)>(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    expected_sha256: Option<&str>,
    mut on_progress: F,
) -> Result<(), UpdaterError> {
    if !is_trusted_download_url(url) {
        return Err(UpdaterError::UntrustedUrl(format!(
            "Untrusted download URL: {url}"
        )));
    }
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| UpdaterError::Io(format!("Cannot create temp update dir: {e}")))?;
    }

    let part_path = append_part_suffix(dest);
    let _ = fs::remove_file(&part_path);

    let agent = build_agent(12, 180);
    let mut res = agent
        .get(url)
        .call()
        .map_err(|e| UpdaterError::Network(format!("Download failed: {e}")))?;
    let status = res.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(UpdaterError::Network(format!(
            "Download failed with status {status}"
        )));
    }
    let content_len = res
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<u64>().ok())
        .or(expected_size);

    const MAX_UPDATE_DOWNLOAD_BYTES: u64 = 128 * 1024 * 1024;
    if content_len.is_some_and(|len| len > MAX_UPDATE_DOWNLOAD_BYTES) {
        return Err(UpdaterError::Verification(
            "Update download exceeds 128 MiB safety limit".to_string(),
        ));
    }

    let file = fs::File::create(&part_path)
        .map_err(|e| UpdaterError::Io(format!("Cannot create temp update file: {e}")))?;
    let mut writer = BufWriter::new(file);
    let mut reader = res.body_mut().as_reader();
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_notify = Instant::now();

    on_progress(0, content_len);
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                drop(writer);
                let _ = fs::remove_file(&part_path);
                return Err(UpdaterError::Network(format!("Download stream failed: {e}")));
            }
        };
        downloaded += n as u64;
        if downloaded > MAX_UPDATE_DOWNLOAD_BYTES {
            drop(writer);
            let _ = fs::remove_file(&part_path);
            return Err(UpdaterError::Verification(
                "Update download exceeded 128 MiB safety limit".to_string(),
            ));
        }
        if let Err(e) = writer.write_all(&buf[..n]) {
            drop(writer);
            let _ = fs::remove_file(&part_path);
            return Err(UpdaterError::Io(format!("Failed to write download: {e}")));
        }
        hasher.update(&buf[..n]);
        if last_notify.elapsed() >= Duration::from_millis(50) {
            on_progress(downloaded, content_len);
            last_notify = Instant::now();
        }
    }
    if let Err(e) = writer.flush() {
        drop(writer);
        let _ = fs::remove_file(&part_path);
        return Err(UpdaterError::Io(format!("Failed to flush download: {e}")));
    }
    drop(writer);
    on_progress(downloaded, content_len.or(Some(downloaded)));

    if downloaded < 1024 {
        let _ = fs::remove_file(&part_path);
        return Err(UpdaterError::Verification(
            "Downloaded update file is unexpectedly small".to_string(),
        ));
    }
    if let Some(expected) = expected_size.filter(|&s| s > 0)
        && downloaded != expected
    {
        let _ = fs::remove_file(&part_path);
        return Err(UpdaterError::Verification(format!(
            "Downloaded file size mismatch (expected {expected} bytes, got {downloaded})"
        )));
    }
    if let Some(expected_hex) = expected_sha256 {
        let actual_hex = sha256::format_digest(&hasher.finalize());
        if actual_hex != expected_hex.to_ascii_lowercase() {
            let _ = fs::remove_file(&part_path);
            return Err(UpdaterError::Verification(format!(
                "SHA-256 mismatch (expected {expected_hex}, got {actual_hex})"
            )));
        }
    }

    let _ = fs::remove_file(dest);
    fs::rename(&part_path, dest)
        .map_err(|e| UpdaterError::Io(format!("Failed to finalize download: {e}")))?;
    Ok(())
}

/// Remove stale installer, partial download, and leftover mount/extract directories from prior self-updates.
pub fn cleanup_old_updates() {
    let dir = update_dir_path();
    if !dir.exists() {
        return;
    }
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            let _ = fs::remove_file(path);
        } else if path.is_dir()
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| name.starts_with("mnt_") || name.starts_with("extract_"))
        {
            let _ = fs::remove_dir_all(path);
        }
    }
}

fn canonical_asset_name(version: &str, target: PlatformTarget) -> Option<String> {
    match target {
        PlatformTarget::MacOsArm64 => Some(format!("ShotCraft-v{version}.dmg")),
        PlatformTarget::WindowsX64 => Some(format!("ShotCraft-v{version}-Setup.exe")),
        PlatformTarget::WindowsArm64 => Some(format!("ShotCraft-v{version}-arm64-Setup.exe")),
        PlatformTarget::LinuxDeb => Some(format!("ShotCraft-v{version}-linux-amd64.deb")),
        PlatformTarget::LinuxTarGz => Some(format!("ShotCraft-v{version}-linux-x86_64.tar.gz")),
        PlatformTarget::MacOsX64 | PlatformTarget::Unsupported => None,
    }
}

fn release_info_from_redirect_location(
    location: &str,
    target: PlatformTarget,
) -> Result<ReleaseInfo, UpdaterError> {
    const TAG_PREFIX: &str = "https://github.com/Byakatris/ShotCraft/releases/tag/";
    let raw = location.trim();
    let normalized = if raw.starts_with('/') {
        format!("https://github.com{raw}")
    } else {
        raw.to_string()
    };
    let trimmed = normalized.as_str();
    if !is_trusted_release_page_url(trimmed) {
        return Err(UpdaterError::UntrustedUrl(format!(
            "Untrusted redirect location: {trimmed}"
        )));
    }
    let raw_tag = trimmed
        .strip_prefix(TAG_PREFIX)
        .ok_or_else(|| UpdaterError::Parse(format!("Unexpected redirect URL: {trimmed}")))?;
    let tag_name = raw_tag
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    if tag_name.is_empty() || tag_name.contains('/') || parse_semver(tag_name).is_none() {
        return Err(UpdaterError::Parse(format!(
            "Invalid release tag in redirect: {trimmed}"
        )));
    }
    let version = tag_name
        .strip_prefix('v')
        .or_else(|| tag_name.strip_prefix('V'))
        .unwrap_or(tag_name)
        .to_string();
    let raw_asset = canonical_asset_name(&version, target).ok_or_else(|| {
        UpdaterError::UnsupportedPlatform(format!("Unsupported platform for update: {target:?}"))
    })?;
    let asset_name = sanitize_asset_filename(&raw_asset)?;
    let base_dl = format!("https://github.com/Byakatris/ShotCraft/releases/download/{tag_name}");
    let download_url = format!("{base_dl}/{asset_name}");
    if !is_trusted_download_url(&download_url) {
        return Err(UpdaterError::UntrustedUrl(format!(
            "Untrusted download URL rejected: {download_url}"
        )));
    }
    Ok(ReleaseInfo {
        version,
        tag_name: tag_name.to_string(),
        html_url: format!("{TAG_PREFIX}{tag_name}"),
        asset_name,
        download_url,
        asset_size: None,
        checksums_url: Some(format!("{base_dl}/SHA256SUMS.txt")),
        checksums_sig_url: Some(format!("{base_dl}/SHA256SUMS.txt.sig")),
    })
}

fn fetch_latest_via_redirect(target: PlatformTarget) -> Result<ReleaseInfo, UpdaterError> {
    let agent = build_agent_with_redirects(10, 20, 0);
    let res = agent
        .head(RELEASES_PAGE_URL)
        .call()
        .map_err(|e| UpdaterError::Network(format!("Redirect probe failed: {e}")))?;
    let status = res.status().as_u16();
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return Err(UpdaterError::Network(format!(
            "Redirect probe returned status {status}"
        )));
    }
    let location = res
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| UpdaterError::Parse("Redirect response missing Location header".into()))?;
    release_info_from_redirect_location(location, target)
}

/// Check GitHub Releases (`latest`) using optional `If-None-Match` ETag caching,
/// falling back to `HEAD /releases/latest` redirect if the API rate-limits (`403`/`429`).
pub fn check_for_updates(cached_etag: Option<&str>) -> Result<UpdateCheckResult, UpdaterError> {
    match http_get_text_with_etag(RELEASES_API_URL, cached_etag) {
        Ok(None) => Ok(UpdateCheckResult::NotModified),
        Ok(Some((json, etag))) => {
            let info = parse_github_release_json(&json, current_platform_target())?;
            if is_newer_version(CURRENT_VERSION, &info.version) {
                Ok(UpdateCheckResult::Available { info, etag })
            } else {
                Ok(UpdateCheckResult::UpToDate { etag })
            }
        }
        Err(UpdaterError::Network(msg))
            if msg.contains("status 403")
                || msg.contains("status 429")
                || ["status 500", "status 502", "status 503", "status 504"]
                    .iter()
                    .any(|s| msg.contains(s)) =>
        {
            crate::diagnostics::log_info(
                "updater.check",
                &format!("GitHub API rate-limited ({msg}); falling back to releases/latest redirect"),
            );
            let info = fetch_latest_via_redirect(current_platform_target())?;
            if is_newer_version(CURRENT_VERSION, &info.version) {
                Ok(UpdateCheckResult::Available { info, etag: None })
            } else {
                Ok(UpdateCheckResult::UpToDate { etag: None })
            }
        }
        Err(e) => Err(e),
    }
}

/// Download the asset in `info`, verify its signature (when configured) and SHA-256 against `SHA256SUMS.txt`, and trigger installation.
pub fn download_and_install<F: FnMut(u64, Option<u64>)>(
    info: &ReleaseInfo,
    on_progress: F,
) -> Result<InstallAction, UpdaterError> {
    if !is_trusted_download_url(&info.download_url) {
        return Err(UpdaterError::UntrustedUrl(
            "Untrusted release download URL".to_string(),
        ));
    }
    let Some(checksums_url) = info.checksums_url.as_deref() else {
        return Err(UpdaterError::Verification(
            "Release is missing SHA256SUMS.txt — please update manually from GitHub Releases"
                .to_string(),
        ));
    };
    if !is_trusted_download_url(checksums_url) {
        return Err(UpdaterError::UntrustedUrl(
            "Untrusted release checksums URL".to_string(),
        ));
    }

    let clean_name = sanitize_asset_filename(&info.asset_name)?;
    let sums_text = http_get_text(checksums_url)?;

    if let Some(pk) = RELEASE_SIGNING_PUBKEY_HEX
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let sig_text = match info.checksums_sig_url.as_deref() {
            Some(sig_url) => {
                if !is_trusted_download_url(sig_url) {
                    return Err(UpdaterError::UntrustedUrl(
                        "Untrusted release signature URL".to_string(),
                    ));
                }
                Some(http_get_text(sig_url)?)
            }
            None => None,
        };
        verify_checksums_if_configured(sums_text.as_bytes(), sig_text.as_deref(), Some(pk))
            .map_err(UpdaterError::Verification)?;
    }

    let expected_sha = parse_sha256sums(&sums_text, &clean_name).ok_or_else(|| {
        UpdaterError::Verification(format!(
            "SHA256SUMS.txt missing checksum for {clean_name}"
        ))
    })?;

    let update_dir = private_update_dir()?;
    let download_path = update_dir.join(&clean_name);

    http_download_file(
        &info.download_url,
        &download_path,
        info.asset_size,
        Some(expected_sha.as_str()),
        on_progress,
    )?;

    #[cfg(target_os = "macos")]
    {
        install_macos_dmg(&download_path, &update_dir, &info.version)
            .map_err(UpdaterError::Io)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = &update_dir;
        install_windows_exe(&download_path, &info.version).map_err(UpdaterError::Io)
    }
    #[cfg(target_os = "linux")]
    {
        install_linux_pkg(&download_path, &update_dir, &info.version)
            .map_err(UpdaterError::Io)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        Ok(InstallAction::OpenedManual(download_path.display().to_string()))
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn is_dir_writable(dir: &Path) -> bool {
    let probe = dir.join(format!(".shotcraft_upd_probe_{}", std::process::id()));
    match fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = fs::remove_file(probe);
            true
        }
        Err(_) => false,
    }
}

#[cfg(target_os = "macos")]
fn running_app_bundle() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let macos_dir = exe.parent()?;
    if macos_dir.file_name()?.to_str()? != "MacOS" {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if contents_dir.file_name()?.to_str()? != "Contents" {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    if app_dir.extension()?.to_str()? != "app" {
        return None;
    }
    Some(app_dir.to_path_buf())
}

#[cfg(target_os = "macos")]
fn open_dmg_manual(dmg_path: &Path, version: &str) -> Result<InstallAction, String> {
    Command::new("open")
        .arg(dmg_path)
        .spawn()
        .map_err(|e| format!("Failed to open DMG manually: {e}"))?;
    Ok(InstallAction::OpenedManual(version.to_string()))
}

#[cfg(target_os = "macos")]
fn cleanup_macos_mount(mount_point: &Path) {
    let _ = Command::new("hdiutil")
        .args(["detach", "-quiet"])
        .arg(mount_point)
        .status();
    if mount_point.exists() {
        let _ = Command::new("hdiutil")
            .args(["detach", "-force", "-quiet"])
            .arg(mount_point)
            .status();
    }
    let _ = fs::remove_dir_all(mount_point);
}

#[cfg(target_os = "macos")]
fn install_macos_dmg(
    dmg_path: &Path,
    update_dir: &Path,
    version: &str,
) -> Result<InstallAction, String> {
    let Some(target_app) = running_app_bundle() else {
        return open_dmg_manual(dmg_path, version);
    };
    let Some(app_parent) = target_app.parent() else {
        return open_dmg_manual(dmg_path, version);
    };
    if !is_dir_writable(app_parent) {
        return open_dmg_manual(dmg_path, version);
    }

    let mount_point = update_dir.join(format!("mnt_{}", std::process::id()));
    let _ = fs::remove_dir_all(&mount_point);
    fs::create_dir_all(&mount_point).map_err(|e| e.to_string())?;

    let attach = Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-quiet", "-mountpoint"])
        .arg(&mount_point)
        .arg(dmg_path)
        .output()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&mount_point);
            format!("hdiutil failed: {e}")
        })?;
    if !attach.status.success() {
        let _ = fs::remove_dir_all(&mount_point);
        return open_dmg_manual(dmg_path, version);
    }

    let preferred = mount_point.join("ShotCraft.app");
    let src_app = if preferred.is_dir() {
        Some(preferred)
    } else {
        fs::read_dir(&mount_point).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .find(|p| p.extension().is_some_and(|ext| ext == "app") && p.is_dir())
        })
    };

    let Some(src_app) = src_app else {
        cleanup_macos_mount(&mount_point);
        return open_dmg_manual(dmg_path, version);
    };

    let script = r#"
pid="$1"
src_app="$2"
dst_app="$3"
mnt="$4"
dmg="$5"
exited=0
for _ in $(seq 1 40); do
  if ! kill -0 "$pid" 2>/dev/null; then
    exited=1
    break
  fi
  sleep 0.5
done
if [ "$exited" -eq 1 ]; then
  bak="${dst_app}.bak"
  rm -rf "$bak"
  replaced=0
  if mv "$dst_app" "$bak"; then
    if ditto "$src_app" "$dst_app"; then
      rm -rf "$bak"
      replaced=1
    else
      mv "$bak" "$dst_app" 2>/dev/null || true
    fi
  fi
fi
hdiutil detach -quiet "$mnt" 2>/dev/null || hdiutil detach -force -quiet "$mnt" 2>/dev/null || true
rmdir "$mnt" 2>/dev/null || true
rm -f "$dmg" 2>/dev/null || true
if [ "${replaced:-0}" -eq 1 ] || [ "$exited" -eq 1 ]; then
  # ureq downloads do not attach com.apple.quarantine; preserve Gatekeeper / signature attributes intact.
  open "$dst_app" 2>/dev/null || true
fi
"#;

    if let Err(e) = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .arg("shotcraft-updater")
        .arg(std::process::id().to_string())
        .arg(&src_app)
        .arg(&target_app)
        .arg(&mount_point)
        .arg(dmg_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        cleanup_macos_mount(&mount_point);
        return Err(format!("Failed to launch macOS update helper: {e}"));
    }

    Ok(InstallAction::ExitToComplete(version.to_string()))
}

#[cfg(target_os = "windows")]
fn install_windows_exe(installer_path: &Path, version: &str) -> Result<InstallAction, String> {
    crate::export::wait_pending_saves();
    Command::new(installer_path)
        .arg("/S")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to spawn Windows installer: {e}"))?;

    Ok(InstallAction::ExitToComplete(version.to_string()))
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn resolve_linux_tar_target(
    current_exe: Option<&Path>,
    writable_check: impl Fn(&Path) -> bool,
    home_dir: Option<&Path>,
) -> PathBuf {
    if let Some(exe) = current_exe
        && exe != Path::new("/usr/bin/shotcraft")
        && exe.parent().is_some_and(writable_check)
    {
        return exe.to_path_buf();
    }
    home_dir
        .unwrap_or_else(|| Path::new("."))
        .join(".local")
        .join("bin")
        .join("shotcraft")
}

#[cfg(target_os = "linux")]
fn open_pkg_manual_linux(pkg_path: &Path, version: &str) -> Result<InstallAction, String> {
    Command::new("xdg-open")
        .arg(pkg_path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to open update package via xdg-open: {e}"))?;
    Ok(InstallAction::OpenedManual(version.to_string()))
}

#[cfg(target_os = "linux")]
fn install_linux_pkg(
    pkg_path: &Path,
    update_dir: &Path,
    version: &str,
) -> Result<InstallAction, String> {
    let name_lower = pkg_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    if name_lower.ends_with(".tar.gz") && current_platform_target() == PlatformTarget::LinuxTarGz {
        let extract_dir = update_dir.join(format!("extract_{}", std::process::id()));
        let _ = fs::remove_dir_all(&extract_dir);
        fs::create_dir_all(&extract_dir).map_err(|e| e.to_string())?;

        let untar = Command::new("tar")
            .arg("-xzf")
            .arg(pkg_path)
            .arg("-C")
            .arg(&extract_dir)
            .output()
            .map_err(|e| {
                let _ = fs::remove_dir_all(&extract_dir);
                format!("Failed to extract tarball: {e}")
            })?;
        if !untar.status.success() {
            let _ = fs::remove_dir_all(&extract_dir);
            return open_pkg_manual_linux(pkg_path, version);
        }

        let install_sh = fs::read_dir(&extract_dir).ok().and_then(|entries| {
            entries
                .flatten()
                .map(|e| e.path().join("install.sh"))
                .find(|p| p.is_file())
        });

        let Some(install_sh) = install_sh else {
            let _ = fs::remove_dir_all(&extract_dir);
            return open_pkg_manual_linux(pkg_path, version);
        };

        let cur_exe = std::env::current_exe().ok();
        let home_dir = dirs::home_dir();
        let target_bin =
            resolve_linux_tar_target(cur_exe.as_deref(), is_dir_writable, home_dir.as_deref());

        let script = r#"
pid="$1"
inst="$2"
ext_dir="$3"
pkg="$4"
target_bin="$5"
exited=0
for _ in $(seq 1 40); do
  if ! kill -0 "$pid" 2>/dev/null; then
    exited=1
    break
  fi
  sleep 0.5
done
if [ "$exited" -eq 1 ]; then
  if command -v bash >/dev/null 2>&1; then
    SHOTCRAFT_INSTALL_BIN="$target_bin" bash "$inst" >/dev/null 2>&1
  else
    SHOTCRAFT_INSTALL_BIN="$target_bin" sh "$inst" >/dev/null 2>&1
  fi
  status=$?
fi
rm -rf "$ext_dir" "$pkg" 2>/dev/null || true
if [ "$exited" -eq 1 ] && [ "${status:-1}" -eq 0 ] && [ -x "$target_bin" ]; then
  nohup "$target_bin" >/dev/null 2>&1 &
fi
"#;

        if let Err(e) = Command::new("/bin/sh")
            .arg("-c")
            .arg(script)
            .arg("shotcraft-updater")
            .arg(std::process::id().to_string())
            .arg(&install_sh)
            .arg(&extract_dir)
            .arg(pkg_path)
            .arg(&target_bin)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            let _ = fs::remove_dir_all(&extract_dir);
            return Err(format!("Failed to spawn Linux updater: {e}"));
        }

        return Ok(InstallAction::ExitToComplete(version.to_string()));
    }

    open_pkg_manual_linux(pkg_path, version)
}

/// Open a release URL (validated to the repository origin) in the user's default browser.
pub fn open_url_in_browser(url: &str) {
    let target = if is_trusted_release_page_url(url) {
        url.trim()
    } else {
        RELEASES_PAGE_URL
    };
    crate::platform::open_url(target);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_RELEASE_JSON: &str = r#"{
  "tag_name": "v0.7.1",
  "draft": false,
  "html_url": "https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.1",
  "body": "Release notes \uD83D\uDE80 with \"quotes\", braces {}, and nested URLs.",
  "assets": [
    {
      "name": "ShotCraft-v0.7.1.dmg",
      "size": 3012450,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1.dmg"
    },
    {
      "name": "ShotCraft-v0.7.1-Setup.exe",
      "size": 1350120,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1-Setup.exe"
    },
    {
      "name": "ShotCraft-v0.7.1-arm64-Setup.exe",
      "size": 1310400,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1-arm64-Setup.exe"
    },
    {
      "name": "ShotCraft-v0.7.1-linux-amd64.deb",
      "size": 2410000,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1-linux-amd64.deb"
    },
    {
      "name": "ShotCraft-v0.7.1-linux-x86_64.tar.gz",
      "size": 2405000,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1-linux-x86_64.tar.gz"
    },
    {
      "name": "SHA256SUMS.txt",
      "size": 512,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/SHA256SUMS.txt"
    },
    {
      "name": "SHA256SUMS.txt.sig",
      "size": 129,
      "browser_download_url": "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/SHA256SUMS.txt.sig"
    }
  ]
}"#;

    #[test]
    fn semver_parsing_and_ordering() {
        assert_eq!(parse_semver("v0.6.0"), Some((0, 6, 0)));
        assert_eq!(parse_semver("0.7"), Some((0, 7, 0)));
        assert_eq!(parse_semver("V1.2.3-rc1+build9"), Some((1, 2, 3)));
        assert_eq!(parse_semver("vv1.0.0"), None);
        assert_eq!(parse_semver("1.2.3.4"), None);
        assert_eq!(parse_semver("1.2."), None);
        assert_eq!(parse_semver("1.2.3-"), None);
        assert_eq!(parse_semver("invalid"), None);
        assert_eq!(parse_semver(""), None);

        assert!(is_newer_version("0.6.0", "v0.6.1"));
        assert!(is_newer_version("0.6.0", "v0.10.0"));
        assert!(is_newer_version("0.7.0-rc1", "v0.7.0"));
        assert!(is_newer_version("0.8.0-test", "v0.8.0"));
        assert!(!is_newer_version("0.8.0-test", "v0.7.10"));
        assert!(!is_newer_version("0.7.0", "v0.7.0-rc1"));
        assert!(!is_newer_version("0.6.0", "v0.6.0"));
        assert!(!is_newer_version("0.6.0", "v0.5.9"));
    }

    #[test]
    fn download_and_release_url_allowlists() {
        assert!(is_trusted_download_url(
            "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.0/ShotCraft-v0.7.dmg"
        ));
        assert!(!is_trusted_download_url(
            "https://objects.githubusercontent.com/github-production-release-asset/123"
        ));
        assert!(!is_trusted_download_url(
            "https://release-assets.githubusercontent.com/asset.exe"
        ));
        assert!(!is_trusted_download_url(
            "https://github.com/Byakatris/ShotCraft/archive/v0.7.0.zip"
        ));
        assert!(!is_trusted_download_url(
            "http://github.com/Byakatris/ShotCraft/releases/download/v0.7.0/ShotCraft.dmg"
        ));
        assert!(!is_trusted_download_url("https://evil.example.com/ShotCraft.exe"));
        assert!(!is_trusted_download_url(
            "https://github.com/OtherUser/ShotCraft/releases/download/v0.7.0/ShotCraft.exe"
        ));
        assert!(!is_trusted_download_url(
            "https://github.com/Byakatris/ShotCraft/releases/download/../../evil/asset.exe"
        ));
        assert!(!is_trusted_download_url(
            "https://github.com/Byakatris/ShotCraft/releases/download/%2e%2e/evil.exe"
        ));
        assert!(!is_trusted_download_url(
            "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.0/a.exe&calc"
        ));

        assert!(is_trusted_release_page_url(
            "https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.0"
        ));
        assert!(!is_trusted_release_page_url(
            "https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.0|calc"
        ));
        assert!(!is_trusted_release_page_url(
            "https://objects.githubusercontent.com/some-blob"
        ));
    }

    #[test]
    fn cleanup_old_updates_does_not_panic() {
        cleanup_old_updates();
    }

    #[test]
    fn linux_tar_target_prefers_writable_running_binary() {
        let cur = Path::new("/opt/shotcraft/ShotCraft");
        let home = Path::new("/home/dev");
        assert_eq!(
            resolve_linux_tar_target(Some(cur), |_| true, Some(home)),
            PathBuf::from("/opt/shotcraft/ShotCraft")
        );
        assert_eq!(
            resolve_linux_tar_target(Some(cur), |_| false, Some(home)),
            PathBuf::from("/home/dev/.local/bin/shotcraft")
        );
        assert_eq!(
            resolve_linux_tar_target(Some(Path::new("/usr/bin/shotcraft")), |_| true, Some(home)),
            PathBuf::from("/home/dev/.local/bin/shotcraft")
        );
    }

    #[test]
    fn sanitize_filename_and_part_suffix() {
        assert_eq!(
            sanitize_asset_filename("ShotCraft-v0.6.1-linux-x86_64.tar.gz").unwrap(),
            "ShotCraft-v0.6.1-linux-x86_64.tar.gz"
        );
        for bad in ["", ".", "..", "../evil.dmg", "dir/a.dmg", "a\\b.exe", "bad name.dmg"] {
            assert!(sanitize_asset_filename(bad).is_err(), "expected err for {bad}");
        }
        assert_eq!(
            append_part_suffix(Path::new("/tmp/ShotCraft.tar.gz")),
            PathBuf::from("/tmp/ShotCraft.tar.gz.part")
        );
    }

    #[test]
    fn parse_release_selects_correct_asset_for_all_platforms() {
        let draft = r#"{"tag_name":"v0.8.0","draft":true,"assets":[]}"#;
        assert!(matches!(
            parse_github_release_json(draft, PlatformTarget::MacOsArm64),
            Err(UpdaterError::Parse(_))
        ));

        let mac = parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::MacOsArm64).unwrap();
        assert_eq!(mac.version, "0.7.1");
        assert_eq!(mac.asset_name, "ShotCraft-v0.7.1.dmg");
        assert_eq!(mac.asset_size, Some(3012450));
        assert_eq!(
            mac.checksums_url.as_deref(),
            Some("https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/SHA256SUMS.txt")
        );
        assert_eq!(
            mac.checksums_sig_url.as_deref(),
            Some("https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/SHA256SUMS.txt.sig")
        );

        assert!(matches!(
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::MacOsX64),
            Err(UpdaterError::UnsupportedPlatform(_))
        ));
        assert!(matches!(
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::Unsupported),
            Err(UpdaterError::UnsupportedPlatform(_))
        ));

        let win =
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::WindowsX64).unwrap();
        assert_eq!(win.asset_name, "ShotCraft-v0.7.1-Setup.exe");

        let win_arm =
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::WindowsArm64).unwrap();
        assert_eq!(win_arm.asset_name, "ShotCraft-v0.7.1-arm64-Setup.exe");

        let deb =
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::LinuxDeb).unwrap();
        assert_eq!(deb.asset_name, "ShotCraft-v0.7.1-linux-amd64.deb");

        let tar =
            parse_github_release_json(SAMPLE_RELEASE_JSON, PlatformTarget::LinuxTarGz).unwrap();
        assert_eq!(tar.asset_name, "ShotCraft-v0.7.1-linux-x86_64.tar.gz");
    }

    #[test]
    fn download_and_install_requires_checksums_manifest() {
        let info = ReleaseInfo {
            version: "0.7.1".into(),
            tag_name: "v0.7.1".into(),
            html_url: RELEASES_PAGE_URL.into(),
            asset_name: "ShotCraft-v0.7.1.dmg".into(),
            download_url: "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.1/ShotCraft-v0.7.1.dmg".into(),
            asset_size: Some(3012450),
            checksums_url: None,
            checksums_sig_url: None,
        };
        let err = download_and_install(&info, |_, _| {}).unwrap_err();
        assert!(matches!(err, UpdaterError::Verification(_)));
        assert!(err.to_string().contains("SHA256SUMS.txt"));
    }

    #[test]
    fn parse_release_rejects_untrusted_asset_url() {
        let tampered = r#"{
  "tag_name": "v0.8.0",
  "html_url": "https://github.com/Byakatris/ShotCraft/releases/tag/v0.8.0",
  "assets": [
    {
      "name": "ShotCraft-v0.8.dmg",
      "browser_download_url": "https://attacker.invalid/ShotCraft-v0.8.dmg"
    }
  ]
}"#;
        let err = parse_github_release_json(tampered, PlatformTarget::MacOsArm64).unwrap_err();
        assert!(matches!(err, UpdaterError::UntrustedUrl(_)));
    }

    #[test]
    fn redirect_location_parses_all_platforms_and_rejects_untrusted() {
        let loc = "https://github.com/Byakatris/ShotCraft/releases/tag/v0.7.9?utm_source=test";
        let mac = release_info_from_redirect_location(loc, PlatformTarget::MacOsArm64).unwrap();
        assert_eq!(mac.version, "0.7.9");
        assert_eq!(mac.tag_name, "v0.7.9");
        assert_eq!(mac.asset_name, "ShotCraft-v0.7.9.dmg");
        assert_eq!(
            mac.download_url,
            "https://github.com/Byakatris/ShotCraft/releases/download/v0.7.9/ShotCraft-v0.7.9.dmg"
        );
        assert_eq!(
            mac.checksums_url.as_deref(),
            Some("https://github.com/Byakatris/ShotCraft/releases/download/v0.7.9/SHA256SUMS.txt")
        );

        let win64 = release_info_from_redirect_location(loc, PlatformTarget::WindowsX64).unwrap();
        assert_eq!(win64.asset_name, "ShotCraft-v0.7.9-Setup.exe");

        let win_arm =
            release_info_from_redirect_location(loc, PlatformTarget::WindowsArm64).unwrap();
        assert_eq!(win_arm.asset_name, "ShotCraft-v0.7.9-arm64-Setup.exe");

        let deb = release_info_from_redirect_location(loc, PlatformTarget::LinuxDeb).unwrap();
        assert_eq!(deb.asset_name, "ShotCraft-v0.7.9-linux-amd64.deb");

        let tar = release_info_from_redirect_location(loc, PlatformTarget::LinuxTarGz).unwrap();
        assert_eq!(tar.asset_name, "ShotCraft-v0.7.9-linux-x86_64.tar.gz");

        assert!(matches!(
            release_info_from_redirect_location(loc, PlatformTarget::MacOsX64),
            Err(UpdaterError::UnsupportedPlatform(_))
        ));
        assert!(matches!(
            release_info_from_redirect_location(loc, PlatformTarget::Unsupported),
            Err(UpdaterError::UnsupportedPlatform(_))
        ));
        assert!(matches!(
            release_info_from_redirect_location(
                "https://evil.invalid/Byakatris/ShotCraft/releases/tag/v0.7.9",
                PlatformTarget::MacOsArm64
            ),
            Err(UpdaterError::UntrustedUrl(_))
        ));
        assert!(matches!(
            release_info_from_redirect_location(
                "https://github.com/Byakatris/ShotCraft/releases/tag/not-a-semver",
                PlatformTarget::MacOsArm64
            ),
            Err(UpdaterError::Parse(_))
        ));

        let rel = release_info_from_redirect_location(
            "/Byakatris/ShotCraft/releases/tag/v0.8.0",
            PlatformTarget::MacOsArm64,
        )
        .unwrap();
        assert_eq!(rel.version, "0.8.0");

        let pre_json = r#"{"tag_name":"v0.8.0-test","prerelease":true,"assets":[]}"#;
        assert!(parse_github_release_json(pre_json, PlatformTarget::MacOsArm64).is_err());
    }

    #[test]
    #[ignore = "Manual live GitHub updater check"]
    fn verify_live_check_for_updates_fallback() {
        let res = check_for_updates(None).expect("check_for_updates should succeed");
        println!("Live check_for_updates result: {res:?}");
    }
}
