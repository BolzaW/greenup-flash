use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use indicatif::{ProgressBar, ProgressStyle};
use sha2::{Digest, Sha256};

use crate::i18n;
use crate::update_check::{
    LATEST_RELEASE_API_URL, RELEASES_PAGE_URL, fetch_latest_release_at, is_newer_version,
    strip_version_prefix,
};

const API_CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
const API_READ_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DOWNLOAD_READ_TIMEOUT: Duration = Duration::from_secs(60);

const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const MIN_BINARY_SIZE: usize = 500_000;
const MAX_BINARY_SIZE: usize = 50 * 1024 * 1024;
const MAX_ARCHIVE_DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024;
const MAX_CHECKSUMS_DOWNLOAD_BYTES: u64 = 1024 * 1024;

/// Returns the release archive platform suffix matching `.github/workflows/release.yml`,
/// or `None` if prebuilt binaries are not published for this OS/architecture.
pub fn current_artifact_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-x86_64"),
        ("linux", "aarch64") => Some("linux-aarch64"),
        ("linux", "arm") => Some("linux-armv7-legacy"),
        ("windows", "x86_64") => Some("windows-x64"),
        ("windows", "x86") => Some("windows-x86"),
        ("macos", "aarch64") => Some("macos-arm64"),
        _ => None,
    }
}

/// Expected executable filename inside the release `.zip` archive for the current OS.
pub fn expected_binary_name() -> &'static str {
    if cfg!(windows) {
        "greenup-flash.exe"
    } else {
        "greenup-flash"
    }
}

/// Builds the `.old` backup filename used during in-place Windows executable replacement.
fn old_binary_path_for(exe_path: &Path) -> PathBuf {
    let mut name = exe_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".old");
    exe_path.with_file_name(name)
}

/// Builds the `.new` temporary staging filename in the same directory as `exe_path`.
fn staged_binary_path_for(exe_path: &Path) -> PathBuf {
    let mut name = exe_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".new");
    exe_path.with_file_name(name)
}

/// Best-effort cleanup of a leftover `.old` binary created by a previous Windows self-update.
pub fn cleanup_old_binary() {
    if let Ok(exe_path) = std::env::current_exe() {
        let old_path = old_binary_path_for(&exe_path);
        if old_path.exists() {
            let _ = std::fs::remove_file(old_path);
        }
    }
}

/// Parses a `sha256sum`-style `SHA256SUMS.txt` file and returns the expected lowercase hex
/// SHA-256 digest for `asset_name`.
pub fn parse_sha256sum_for_asset(content: &str, asset_name: &str) -> Option<String> {
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_file) = parts.next() else {
            continue;
        };
        // Handle optional binary-mode marker (`*filename`) produced by some sha256sum tools.
        let file = raw_file.strip_prefix('*').unwrap_or(raw_file);
        if file == asset_name && hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

/// Computes the lowercase hex SHA-256 digest of a byte slice.
fn sha256_bytes_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
}

/// Checks whether `bytes` starts with a valid executable magic header for `target_os`
/// (`MZ` on Windows, `\x7FELF` on Linux, Mach-O 64-bit / universal fat header on macOS).
pub fn has_valid_executable_header(bytes: &[u8], target_os: &str) -> bool {
    match target_os {
        "windows" => bytes.starts_with(b"MZ"),
        "linux" => bytes.starts_with(b"\x7FELF"),
        "macos" => {
            bytes.starts_with(&[0xCF, 0xFA, 0xED, 0xFE]) // MH_MAGIC_64 (little-endian)
                || bytes.starts_with(&[0xFE, 0xED, 0xFA, 0xCF]) // MH_MAGIC_64 (big-endian)
                || bytes.starts_with(&[0xCA, 0xFE, 0xBA, 0xBE]) // FAT_MAGIC (universal binary)
        }
        _ => true,
    }
}

/// Verifies that extracted bytes match the target platform executable header and plausible size.
pub fn validate_extracted_binary(bytes: &[u8]) -> Result<()> {
    let m = i18n::msg();
    if bytes.len() < MIN_BINARY_SIZE || bytes.len() > MAX_BINARY_SIZE {
        bail!(
            "{}",
            m.self_update_invalid_binary_size
                .replace("{size}", &bytes.len().to_string())
        );
    }

    if !has_valid_executable_header(bytes, std::env::consts::OS) {
        bail!("{}", m.self_update_invalid_binary_header);
    }
    Ok(())
}

/// Extracts strictly `binary_name` from an in-memory `.zip` archive (rejecting path traversal
/// and ignoring sibling files such as `avrdude`, DLLs, or READMEs).
pub fn extract_binary_from_zip(zip_bytes: &[u8], binary_name: &str) -> Result<Vec<u8>> {
    let m = i18n::msg();
    let reader = Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(reader).with_context(|| m.self_update_zip_invalid.clone())?;

    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .with_context(|| m.self_update_zip_invalid.clone())?;
        if entry.is_dir() {
            continue;
        }
        let Some(safe_name) = entry.enclosed_name() else {
            continue;
        };
        if safe_name.file_name().and_then(|n| n.to_str()) == Some(binary_name) {
            let mut out = Vec::with_capacity(entry.size().min(MAX_BINARY_SIZE as u64) as usize);
            entry
                .by_ref()
                .take((MAX_BINARY_SIZE as u64) + 1)
                .read_to_end(&mut out)
                .with_context(|| m.self_update_zip_invalid.clone())?;
            return Ok(out);
        }
    }

    bail!(
        "{}",
        m.self_update_binary_missing_in_zip
            .replace("{name}", binary_name)
    )
}

/// Downloads the full body of `url` capped at `max_bytes`.
fn download_bytes(url: &str, current_version: &str, max_bytes: u64) -> Result<Vec<u8>> {
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(DOWNLOAD_CONNECT_TIMEOUT)
        .timeout_read(DOWNLOAD_READ_TIMEOUT)
        .timeout_write(DOWNLOAD_CONNECT_TIMEOUT)
        .build();

    let user_agent = format!("greenup-flash/{current_version}");
    let resp = agent
        .get(url)
        .set("User-Agent", &user_agent)
        .call()
        .with_context(|| i18n::msg().self_update_download_fail.replace("{url}", url))?;

    let mut data = Vec::new();
    resp.into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut data)
        .with_context(|| i18n::msg().self_update_download_fail.replace("{url}", url))?;

    if data.len() as u64 > max_bytes {
        bail!(
            "{}",
            i18n::msg()
                .self_update_download_too_large
                .replace("{max}", &max_bytes.to_string())
        );
    }

    Ok(data)
}

/// Atomically replaces `target_exe` with `new_binary_bytes` using only safe standard library ops.
///
/// - On Unix: writes to `<dir>/<name>.new`, sets mode `0755`, then `rename()` over `target_exe`.
/// - On Windows: writes to `<dir>/<name>.new`, renames `target_exe` -> `.old`, then `.new` -> `target_exe`
///   (rolling `.old` back on failure). The `.old` file is cleaned up on the next startup.
pub fn replace_executable(target_exe: &Path, new_binary_bytes: &[u8]) -> Result<()> {
    let m = i18n::msg();
    let staged_path = staged_binary_path_for(target_exe);

    if let Err(err) = std::fs::write(&staged_path, new_binary_bytes) {
        if err.kind() == std::io::ErrorKind::PermissionDenied {
            bail!(
                "{}",
                m.self_update_permission_denied
                    .replace("{path}", &target_exe.display().to_string())
            );
        }
        return Err(err).with_context(|| {
            m.err_write_file
                .replace("{path}", &staged_path.display().to_string())
        });
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let perms = std::fs::Permissions::from_mode(0o755);
        if let Err(err) = std::fs::set_permissions(&staged_path, perms) {
            let _ = std::fs::remove_file(&staged_path);
            return Err(err).with_context(|| {
                m.self_update_replace_fail
                    .replace("{path}", &target_exe.display().to_string())
            });
        }

        if let Err(err) = std::fs::rename(&staged_path, target_exe) {
            let _ = std::fs::remove_file(&staged_path);
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                bail!(
                    "{}",
                    m.self_update_permission_denied
                        .replace("{path}", &target_exe.display().to_string())
                );
            }
            return Err(err).with_context(|| {
                m.self_update_replace_fail
                    .replace("{path}", &target_exe.display().to_string())
            });
        }
    }

    #[cfg(windows)]
    {
        let old_path = old_binary_path_for(target_exe);
        let _ = std::fs::remove_file(&old_path);

        if let Err(err) = std::fs::rename(target_exe, &old_path) {
            let _ = std::fs::remove_file(&staged_path);
            if err.kind() == std::io::ErrorKind::PermissionDenied {
                bail!(
                    "{}",
                    m.self_update_permission_denied
                        .replace("{path}", &target_exe.display().to_string())
                );
            }
            return Err(err).with_context(|| {
                m.self_update_replace_fail
                    .replace("{path}", &target_exe.display().to_string())
            });
        }

        if let Err(err) = std::fs::rename(&staged_path, target_exe) {
            // Roll back the original executable so the installation stays usable.
            let _ = std::fs::rename(&old_path, target_exe);
            let _ = std::fs::remove_file(&staged_path);
            return Err(err).with_context(|| {
                m.self_update_replace_fail
                    .replace("{path}", &target_exe.display().to_string())
            });
        }
    }

    Ok(())
}

/// Runs `greenup-flash self-update` against the official GitHub Releases API and current executable.
pub fn run_self_update(check_only: bool, force: bool) -> Result<()> {
    let m = i18n::msg();
    let Some(artifact_suffix) = current_artifact_suffix() else {
        bail!(
            "{}",
            m.self_update_unsupported_platform
                .replace("{os}", std::env::consts::OS)
                .replace("{arch}", std::env::consts::ARCH)
                .replace("{url}", RELEASES_PAGE_URL)
        );
    };

    let target_exe =
        std::env::current_exe().with_context(|| m.self_update_exe_path_fail.clone())?;

    run_self_update_with(
        LATEST_RELEASE_API_URL,
        env!("CARGO_PKG_VERSION"),
        artifact_suffix,
        expected_binary_name(),
        &target_exe,
        check_only,
        force,
    )
}

/// Testable core implementation of `self-update`.
#[allow(clippy::too_many_arguments)]
pub fn run_self_update_with(
    api_url: &str,
    current_version: &str,
    artifact_suffix: &str,
    binary_name: &str,
    target_exe: &Path,
    check_only: bool,
    force: bool,
) -> Result<()> {
    let m = i18n::msg();
    println!(
        "{}",
        m.self_update_checking.replace("{current}", current_version)
    );

    let release = fetch_latest_release_at(
        api_url,
        current_version,
        API_CONNECT_TIMEOUT,
        API_READ_TIMEOUT,
    )
    .map_err(|err| anyhow::anyhow!("{}", m.self_update_fetch_fail.replace("{err}", &err)))?;

    let latest_tag = release.tag_name.trim();
    let latest_display = strip_version_prefix(latest_tag);
    let release_url = release
        .html_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
        .unwrap_or(RELEASES_PAGE_URL);

    let has_newer = is_newer_version(current_version, latest_display);
    if !has_newer && !force {
        println!(
            "{}",
            m.self_update_up_to_date
                .replace("{current}", current_version)
                .replace("{latest}", latest_display)
        );
        return Ok(());
    }

    if check_only {
        println!(
            "{}",
            m.banner_update_available
                .replace("{latest}", latest_display)
                .replace("{current}", current_version)
                .replace("{url}", release_url)
        );
        return Ok(());
    }

    let expected_zip_name = format!("greenup-flash-{latest_tag}-{artifact_suffix}.zip");
    let zip_asset = release
        .assets
        .iter()
        .find(|a| a.name == expected_zip_name)
        .with_context(|| {
            m.self_update_asset_missing
                .replace("{asset}", &expected_zip_name)
                .replace("{url}", release_url)
        })?;

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_ASSET_NAME)
        .with_context(|| {
            m.self_update_checksums_missing
                .replace("{file}", CHECKSUMS_ASSET_NAME)
        })?;

    println!(
        "{}",
        m.self_update_downloading
            .replace("{asset}", &zip_asset.name)
    );

    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::with_template("  {spinner:.cyan} {msg}")
            .unwrap_or_else(|_| ProgressStyle::default_spinner()),
    );
    pb.set_message(m.self_update_spinner.clone());
    pb.enable_steady_tick(Duration::from_millis(80));

    let sums_res = download_bytes(
        &sums_asset.browser_download_url,
        current_version,
        MAX_CHECKSUMS_DOWNLOAD_BYTES,
    );
    let zip_res = download_bytes(
        &zip_asset.browser_download_url,
        current_version,
        MAX_ARCHIVE_DOWNLOAD_BYTES,
    );
    pb.finish_and_clear();

    let sums_bytes = sums_res?;
    let sums_text = std::str::from_utf8(&sums_bytes)
        .with_context(|| m.self_update_checksums_invalid.clone())?;
    let expected_sha =
        parse_sha256sum_for_asset(sums_text, &zip_asset.name).with_context(|| {
            m.self_update_checksum_entry_missing
                .replace("{asset}", &zip_asset.name)
        })?;

    let zip_bytes = zip_res?;
    let actual_sha = sha256_bytes_hex(&zip_bytes);
    if actual_sha != expected_sha {
        bail!(
            "{}",
            m.self_update_sha_mismatch
                .replace("{expected}", &expected_sha)
                .replace("{actual}", &actual_sha)
        );
    }
    println!("{}", m.self_update_sha_ok.replace("{sha}", &actual_sha));

    let new_binary = extract_binary_from_zip(&zip_bytes, binary_name)?;
    validate_extracted_binary(&new_binary)?;

    println!(
        "{}",
        m.self_update_installing
            .replace("{path}", &target_exe.display().to_string())
    );
    replace_executable(target_exe, &new_binary)?;

    println!(
        "{}",
        m.self_update_done
            .replace("{old}", current_version)
            .replace("{new}", latest_display)
    );
    if cfg!(windows) {
        println!("{}", m.self_update_windows_note);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::thread;

    use zip::write::SimpleFileOptions;

    use super::*;

    fn build_synthetic_binary() -> Vec<u8> {
        let mut bin = vec![0x90u8; MIN_BINARY_SIZE + 1024];
        if cfg!(windows) {
            bin[0] = b'M';
            bin[1] = b'Z';
        } else if cfg!(target_os = "linux") {
            bin[0..4].copy_from_slice(b"\x7FELF");
        } else if cfg!(target_os = "macos") {
            bin[0..4].copy_from_slice(&[0xCF, 0xFA, 0xED, 0xFE]);
        }
        bin
    }

    fn build_zip_with_binary(bin_name: &str, bin_bytes: &[u8]) -> Vec<u8> {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut writer = zip::ZipWriter::new(&mut buf);
            let opts =
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            writer.start_file("README.md", opts).unwrap();
            writer.write_all(b"readme").unwrap();
            writer.start_file(bin_name, opts).unwrap();
            writer.write_all(bin_bytes).unwrap();
            writer.finish().unwrap();
        }
        buf.into_inner()
    }

    fn spawn_multi_route_server(routes: Vec<(String, &'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let routes = Arc::new(routes);
        let expected_reqs = routes.len().max(1);
        thread::spawn(move || {
            for _ in 0..expected_reqs {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some((_, content_type, body)) = routes.iter().find(|(p, _, _)| p == path) {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(body);
                } else {
                    let _ = stream.write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                }
                let _ = stream.flush();
            }
        });
        format!("http://{addr}")
    }

    fn temp_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "greenup_self_update_{label}_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn parses_sha256sums_with_and_without_star_marker() {
        let digest = "a".repeat(64);
        let text = format!(
            "\n{digest}  greenup-flash-v1.4.0-linux-x86_64.zip\n{digest} *greenup-flash-v1.4.0-windows-x64.zip\n"
        );
        assert_eq!(
            parse_sha256sum_for_asset(&text, "greenup-flash-v1.4.0-linux-x86_64.zip"),
            Some(digest.clone())
        );
        assert_eq!(
            parse_sha256sum_for_asset(&text, "greenup-flash-v1.4.0-windows-x64.zip"),
            Some(digest)
        );
        assert_eq!(parse_sha256sum_for_asset(&text, "missing.zip"), None);
    }

    #[test]
    fn extracts_binary_and_validates_size_and_header() {
        let valid_bin = build_synthetic_binary();
        let zip_bytes = build_zip_with_binary("greenup-flash", &valid_bin);
        let extracted = extract_binary_from_zip(&zip_bytes, "greenup-flash").unwrap();
        assert_eq!(extracted, valid_bin);
        validate_extracted_binary(&extracted).unwrap();

        assert!(extract_binary_from_zip(&zip_bytes, "other-bin").is_err());
        assert!(validate_extracted_binary(b"tiny").is_err());

        let mut bad_header = vec![0x00u8; MIN_BINARY_SIZE + 100];
        bad_header[0] = b'X';
        if cfg!(any(windows, target_os = "linux", target_os = "macos")) {
            assert!(validate_extracted_binary(&bad_header).is_err());
        }

        assert!(has_valid_executable_header(b"\x7FELFxxxx", "linux"));
        assert!(!has_valid_executable_header(b"MZxxxxxx", "linux"));
        assert!(has_valid_executable_header(b"MZxxxxxx", "windows"));
        assert!(has_valid_executable_header(
            &[0xCF, 0xFA, 0xED, 0xFE, 0],
            "macos"
        ));
        assert!(has_valid_executable_header(
            &[0xCA, 0xFE, 0xBA, 0xBE, 0],
            "macos"
        ));
        assert!(!has_valid_executable_header(b"\x7FELFxxxx", "macos"));
    }

    #[test]
    fn end_to_end_self_update_success_check_only_and_up_to_date() {
        let bin_name = expected_binary_name();
        let suffix = "linux-x86_64";
        let asset_name = format!("greenup-flash-v1.4.0-{suffix}.zip");
        let new_bin = build_synthetic_binary();
        let zip_bytes = build_zip_with_binary(bin_name, &new_bin);
        let zip_sha = sha256_bytes_hex(&zip_bytes);
        let sums = format!("{zip_sha}  {asset_name}\n").into_bytes();

        let dir = temp_dir("success");
        let exe_path = dir.join(bin_name);
        std::fs::write(&exe_path, b"old-binary").unwrap();

        // Prepare server for 1 nominal download (3 requests)
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);
        let _ = base_url;

        let make_release_json = |base: &str| {
            format!(
                r#"{{"tag_name":"v1.4.0","html_url":"{base}/release","assets":[{{"name":"{asset_name}","browser_download_url":"{base}/asset.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"{base}/SHA256SUMS.txt"}}]}}"#
            )
            .into_bytes()
        };

        // 1. Check-only mode must not overwrite target_exe
        let check_base = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let a = l.local_addr().unwrap();
            let body = make_release_json(&format!("http://{a}"));
            thread::spawn(move || {
                if let Ok((mut s, _)) = l.accept() {
                    let mut buf = [0u8; 1024];
                    let _ = s.read(&mut buf);
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all(hdr.as_bytes());
                    let _ = s.write_all(&body);
                }
            });
            format!("http://{a}")
        };
        run_self_update_with(
            &format!("{check_base}/releases/latest"),
            "1.2.1",
            suffix,
            bin_name,
            &exe_path,
            true,
            false,
        )
        .unwrap();
        assert_eq!(std::fs::read(&exe_path).unwrap(), b"old-binary");

        // 2. Nominal self-update replaces binary atomically and verifies SHA-256
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        let srv_base = format!("http://{a}");
        let rel_json = make_release_json(&srv_base);
        let routes = Arc::new(vec![
            ("/releases/latest".to_string(), "application/json", rel_json),
            ("/SHA256SUMS.txt".to_string(), "text/plain", sums),
            ("/asset.zip".to_string(), "application/zip", zip_bytes),
        ]);
        thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = l.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some((_, ct, body)) = routes.iter().find(|(p, _, _)| p == path) {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body);
                }
                let _ = stream.flush();
            }
        });

        run_self_update_with(
            &format!("{srv_base}/releases/latest"),
            "1.2.1",
            suffix,
            bin_name,
            &exe_path,
            false,
            false,
        )
        .unwrap();
        assert_eq!(std::fs::read(&exe_path).unwrap(), new_bin);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&exe_path).unwrap().permissions().mode();
            assert_eq!(mode & 0o111, 0o111);
        }

        // 3. Up-to-date check does nothing
        let same_base = spawn_multi_route_server(vec![(
            "/releases/latest".to_string(),
            "application/json",
            br#"{"tag_name":"v1.4.0","assets":[]}"#.to_vec(),
        )]);
        run_self_update_with(
            &format!("{same_base}/releases/latest"),
            "1.4.0",
            suffix,
            bin_name,
            &exe_path,
            false,
            false,
        )
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn self_update_rejects_corrupted_sha256_without_touching_binary() {
        let bin_name = expected_binary_name();
        let suffix = "linux-x86_64";
        let asset_name = format!("greenup-flash-v1.4.0-{suffix}.zip");
        let zip_bytes = build_zip_with_binary(bin_name, &build_synthetic_binary());
        let bad_sums = format!("{}  {asset_name}\n", "0".repeat(64)).into_bytes();

        let dir = temp_dir("bad_sha");
        let exe_path = dir.join(bin_name);
        std::fs::write(&exe_path, b"original-intact").unwrap();

        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let a = l.local_addr().unwrap();
        let srv_base = format!("http://{a}");
        let rel_json = format!(
            r#"{{"tag_name":"v1.4.0","html_url":"{srv_base}/release","assets":[{{"name":"{asset_name}","browser_download_url":"{srv_base}/asset.zip"}},{{"name":"SHA256SUMS.txt","browser_download_url":"{srv_base}/SHA256SUMS.txt"}}]}}"#
        )
        .into_bytes();
        let routes = Arc::new(vec![
            ("/releases/latest".to_string(), "application/json", rel_json),
            ("/SHA256SUMS.txt".to_string(), "text/plain", bad_sums),
            ("/asset.zip".to_string(), "application/zip", zip_bytes),
        ]);
        thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = l.accept() else {
                    break;
                };
                let mut req_buf = [0u8; 4096];
                let n = stream.read(&mut req_buf).unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]);
                let path = req_str
                    .lines()
                    .next()
                    .and_then(|l| l.split_whitespace().nth(1))
                    .unwrap_or("/");
                if let Some((_, ct, body)) = routes.iter().find(|(p, _, _)| p == path) {
                    let hdr = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(hdr.as_bytes());
                    let _ = stream.write_all(body);
                }
                let _ = stream.flush();
            }
        });

        let err = run_self_update_with(
            &format!("{srv_base}/releases/latest"),
            "1.2.1",
            suffix,
            bin_name,
            &exe_path,
            false,
            false,
        )
        .expect_err("corrupted SHA-256 must fail");
        assert!(err.to_string().contains("SHA-256"));
        assert_eq!(std::fs::read(&exe_path).unwrap(), b"original-intact");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
