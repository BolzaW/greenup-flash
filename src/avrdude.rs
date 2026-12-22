use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use anyhow::{Context, Result, bail};

pub const ATMEGA2560_PART: &str = "m2560";
pub const STK500V2_PROGRAMMER: &str = "wiring";
pub const BOOTLOADER_BAUD: u32 = 115_200;
pub const MIN_AVRDUDE_VERSION: (u32, u32) = (6, 3);

/// Availability and compatibility status of `avrdude` on this machine.
#[derive(Debug, Clone)]
pub enum AvrdudeStatus {
    Ready {
        binary: PathBuf,
        version_raw: String,
    },
    TooOld {
        binary: PathBuf,
        version_raw: String,
    },
    UnknownVersion {
        binary: PathBuf,
    },
    Missing {
        reason: String,
    },
}

/// `avrdude` runner configured for the ATmega2560 via the STK500v2 bootloader (`wiring`).
#[derive(Debug, Clone)]
pub struct AvrdudeRunner {
    pub binary: PathBuf,
    pub config_path: Option<PathBuf>,
}

/// Inspects the presence and version of `avrdude` without blocking (for the welcome banner).
pub fn check_status(explicit_path: Option<&Path>) -> AvrdudeStatus {
    let binary = match resolve_avrdude_binary(explicit_path) {
        Ok(b) => b,
        Err(e) => {
            return AvrdudeStatus::Missing {
                reason: e.to_string(),
            };
        }
    };

    let output = match Command::new(&binary).arg("-?").output() {
        Ok(out) => out,
        Err(e) => {
            return AvrdudeStatus::Missing {
                reason: crate::i18n::msg()
                    .avrdude_exec_fail
                    .replace("{bin}", &binary.display().to_string())
                    .replace("{err}", &e.to_string()),
            };
        }
    };

    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if !combined.to_ascii_lowercase().contains("avrdude") {
        return AvrdudeStatus::Missing {
            reason: crate::i18n::msg()
                .avrdude_not_avrdude
                .replace("{bin}", &binary.display().to_string()),
        };
    }

    match parse_avrdude_version(&combined) {
        Some((major, minor, raw)) => {
            if (major, minor) >= MIN_AVRDUDE_VERSION {
                AvrdudeStatus::Ready {
                    binary,
                    version_raw: raw,
                }
            } else {
                AvrdudeStatus::TooOld {
                    binary,
                    version_raw: raw,
                }
            }
        }
        None => AvrdudeStatus::UnknownVersion { binary },
    }
}

/// Extracts `(major, minor, raw_str)` from the output of `avrdude -?`.
pub fn parse_avrdude_version(output: &str) -> Option<(u32, u32, String)> {
    let lower = output.to_ascii_lowercase();
    let idx = lower.find("avrdude version ")?;
    let after = &output[idx + "avrdude version ".len()..];
    let token = after
        .split(|c: char| c.is_whitespace() || c == ',')
        .next()?
        .trim();
    if token.is_empty() {
        return None;
    }

    let numeric_part = token.split(['-', '+']).next().unwrap_or(token);
    let mut parts = numeric_part.split('.');
    let major: u32 = parts.next()?.parse().ok()?;
    let minor: u32 = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, token.to_string()))
}

impl AvrdudeRunner {
    /// Locates `avrdude`, checks that it is executable and verifies the minimum version (`>= 6.3`).
    pub fn locate_and_verify(explicit_path: Option<&Path>) -> Result<Self> {
        let binary = resolve_avrdude_binary(explicit_path)?;
        let config_path = find_adjacent_conf(&binary);

        let runner = Self {
            binary,
            config_path,
        };
        runner.verify_available()?;
        Ok(runner)
    }

    /// Checks that `avrdude` responds and meets the minimum required version (`>= 6.3`).
    pub fn verify_available(&self) -> Result<()> {
        let msg = crate::i18n::msg();
        let min_ver = format!("{}.{}", MIN_AVRDUDE_VERSION.0, MIN_AVRDUDE_VERSION.1);
        let output = Command::new(&self.binary).arg("-?").output().map_err(|e| {
            anyhow::anyhow!(
                "{}",
                msg.avrdude_exec_install_hint
                    .replace("{bin}", &self.binary.display().to_string())
                    .replace("{err}", &e.to_string())
                    .replace("{min}", &min_ver)
            )
        })?;

        let combined = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        if !combined.to_ascii_lowercase().contains("avrdude") {
            bail!(
                "{}",
                msg.avrdude_not_avrdude
                    .replace("{bin}", &self.binary.display().to_string())
            );
        }

        if let Some((major, minor, raw)) = parse_avrdude_version(&combined)
            && (major, minor) < MIN_AVRDUDE_VERSION
        {
            bail!(
                "{}",
                msg.avrdude_too_old
                    .replace("{raw}", &raw)
                    .replace("{min}", &min_ver)
            );
        }
        Ok(())
    }

    /// Builds the common argument list for a Flash operation (`r` or `w`).
    pub fn build_flash_args(&self, port: &str, op: char, hex_path: &Path) -> Vec<OsString> {
        let mut args: Vec<OsString> = Vec::new();
        if let Some(conf) = &self.config_path {
            args.push(OsString::from("-C"));
            args.push(conf.as_os_str().to_os_string());
        }
        args.push(OsString::from("-p"));
        args.push(OsString::from(ATMEGA2560_PART));
        args.push(OsString::from("-c"));
        args.push(OsString::from(STK500V2_PROGRAMMER));
        args.push(OsString::from("-P"));
        args.push(OsString::from(port));
        args.push(OsString::from("-b"));
        args.push(OsString::from(BOOTLOADER_BAUD.to_string()));
        args.push(OsString::from("-D"));
        args.push(OsString::from("-U"));

        let mut u_arg = OsString::from(format!("flash:{op}:"));
        u_arg.push(hex_path.as_os_str());
        u_arg.push(":i");
        args.push(u_arg);

        args
    }

    /// Reads the entire Flash memory of the ATmega2560 and saves it as Intel HEX.
    pub fn read_flash(&self, port: &str, output_hex: &Path) -> Result<()> {
        let m = crate::i18n::msg();
        if let Some(parent) = output_hex.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).with_context(|| {
                m.avrdude_mkdir_fail
                    .replace("{path}", &parent.display().to_string())
            })?;
        }

        let args = self.build_flash_args(port, 'r', output_hex);
        println!();
        println!("\x1b[33m{}\x1b[0m", m.avrdude_reading_warn);
        let (status, _stdout, _stderr) =
            run_command_streaming(&self.binary, &args).with_context(|| {
                m.avrdude_read_launch_fail
                    .replace("{bin}", &self.binary.display().to_string())
            })?;

        if !status.success() {
            bail!(
                "{}",
                m.avrdude_read_fail_code
                    .replace("{code}", &format!("{:?}", status.code()))
            );
        }

        let meta = std::fs::metadata(output_hex).with_context(|| {
            m.avrdude_read_missing_file
                .replace("{path}", &output_hex.display().to_string())
        })?;
        if meta.len() == 0 {
            bail!(
                "{}",
                m.avrdude_read_empty_file
                    .replace("{path}", &output_hex.display().to_string())
            );
        }

        Ok(())
    }

    /// Writes an Intel HEX file to Flash and checks the read-back confirmation (`verified`).
    pub fn write_flash(&self, port: &str, input_hex: &Path) -> Result<()> {
        let m = crate::i18n::msg();
        if !input_hex.is_file() {
            bail!(
                "{}",
                m.avrdude_hex_not_found
                    .replace("{path}", &input_hex.display().to_string())
            );
        }

        let args = self.build_flash_args(port, 'w', input_hex);
        println!();
        println!("\x1b[31;1m{}\x1b[0m", m.avrdude_writing_warn);
        let (status, stdout, stderr) =
            run_command_streaming(&self.binary, &args).with_context(|| {
                m.avrdude_write_launch_fail
                    .replace("{bin}", &self.binary.display().to_string())
            })?;

        if !status.success() {
            bail!(
                "{}",
                m.avrdude_write_fail_code
                    .replace("{code}", &format!("{:?}", status.code()))
            );
        }

        if !output_confirms_verification(&stdout, &stderr) {
            bail!("{}", m.avrdude_write_no_verified);
        }

        Ok(())
    }
}

/// Checks that the `avrdude` output contains the Flash read-back confirmation.
pub fn output_confirms_verification(stdout: &str, stderr: &str) -> bool {
    let combined = format!("{stdout}\n{stderr}").to_ascii_lowercase();
    combined.contains("verified")
}

/// Locates the `avrdude` executable (explicit path, the executable's current directory, or `PATH`).
pub fn resolve_avrdude_binary(explicit_path: Option<&Path>) -> Result<PathBuf> {
    if let Some(path) = explicit_path {
        if path.is_file() {
            return Ok(path.to_path_buf());
        }
        bail!(
            "{}",
            crate::i18n::msg()
                .avrdude_not_found_at_path
                .replace("{path}", &path.display().to_string())
        );
    }

    let bin_name = if cfg!(windows) {
        "avrdude.exe"
    } else {
        "avrdude"
    };

    if let Ok(exe_path) = std::env::current_exe()
        && let Some(exe_dir) = exe_path.parent()
    {
        let sibling = exe_dir.join(bin_name);
        if sibling.is_file() {
            return Ok(sibling);
        }
    }

    #[cfg(target_os = "macos")]
    {
        for candidate in ["/opt/homebrew/bin/avrdude", "/usr/local/bin/avrdude"] {
            let path = PathBuf::from(candidate);
            if path.is_file() {
                return Ok(path);
            }
        }
    }

    Ok(PathBuf::from(bin_name))
}

/// Runs a process, displaying stdout and stderr in real time while capturing them.
pub fn run_command_streaming(
    binary: &Path,
    args: &[OsString],
) -> Result<(ExitStatus, String, String)> {
    let mut child = Command::new(binary)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let mut child_stdout = child.stdout.take();
    let mut child_stderr = child.stderr.take();

    let out_handle = std::thread::spawn(move || {
        let mut captured = Vec::new();
        if let Some(ref mut reader) = child_stdout {
            let mut buf = [0u8; 256];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let _ = io::stdout().write_all(&buf[..n]);
                let _ = io::stdout().flush();
                captured.extend_from_slice(&buf[..n]);
            }
        }
        String::from_utf8_lossy(&captured).into_owned()
    });

    let err_handle = std::thread::spawn(move || {
        let mut captured = Vec::new();
        let mut pending: Vec<u8> = Vec::new();
        if let Some(ref mut reader) = child_stderr {
            let mut buf = [0u8; 256];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                captured.extend_from_slice(&buf[..n]);
                stream_filtered_stderr(&buf[..n], &mut pending, &mut io::stderr());
            }
        }
        flush_filtered_stderr(&mut pending, &mut io::stderr());
        String::from_utf8_lossy(&captured).into_owned()
    });

    let status = child.wait()?;
    let stdout = out_handle.join().unwrap_or_default();
    let stderr = err_handle.join().unwrap_or_default();

    Ok((status, stdout, stderr))
}

const FILTERED_PREFIX: &[u8] = b"avrdude error:";

fn is_harmless_legrand_avrdude_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed == "avrdude error: unknown status 0x01"
        || trimmed == "avrdude error: unable to leave programming mode"
}

fn stream_filtered_stderr<W: Write>(chunk: &[u8], pending: &mut Vec<u8>, writer: &mut W) {
    pending.extend_from_slice(chunk);

    loop {
        if let Some(nl_pos) = pending.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = pending.drain(..=nl_pos).collect();
            let line_str = String::from_utf8_lossy(&line_bytes);
            if !is_harmless_legrand_avrdude_line(&line_str) {
                let _ = writer.write_all(&line_bytes);
                let _ = writer.flush();
            }
            continue;
        }

        // No '\n' yet: only retain the bytes if they can form "avrdude error:..."
        let could_be_filtered = if pending.len() < FILTERED_PREFIX.len() {
            FILTERED_PREFIX.starts_with(pending)
        } else {
            pending.starts_with(FILTERED_PREFIX)
        };

        if !could_be_filtered && !pending.is_empty() {
            let _ = writer.write_all(pending);
            let _ = writer.flush();
            pending.clear();
        }
        break;
    }
}

fn flush_filtered_stderr<W: Write>(pending: &mut Vec<u8>, writer: &mut W) {
    if !pending.is_empty() {
        let line_str = String::from_utf8_lossy(pending);
        if !is_harmless_legrand_avrdude_line(&line_str) {
            let _ = writer.write_all(pending);
            let _ = writer.flush();
        }
        pending.clear();
    }
}

fn find_adjacent_conf(binary: &Path) -> Option<PathBuf> {
    let dir = binary.parent()?;
    if dir.as_os_str().is_empty() {
        return None;
    }
    let conf = dir.join("avrdude.conf");
    conf.is_file().then_some(conf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_expected_avrdude_args() {
        let runner = AvrdudeRunner {
            binary: PathBuf::from("avrdude"),
            config_path: None,
        };
        let args = runner.build_flash_args("/dev/ttyUSB0", 'r', Path::new("backups/test.hex"));
        let as_strings: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            as_strings,
            vec![
                "-p",
                "m2560",
                "-c",
                "wiring",
                "-P",
                "/dev/ttyUSB0",
                "-b",
                "115200",
                "-D",
                "-U",
                "flash:r:backups/test.hex:i",
            ]
        );
    }

    #[test]
    fn detects_verified_keyword_in_avrdude_output() {
        assert!(output_confirms_verification(
            "",
            "avrdude: 152673 bytes of flash verified"
        ));
        assert!(!output_confirms_verification(
            "",
            "avrdude: verification error"
        ));
    }

    #[test]
    fn parses_avrdude_versions() {
        assert_eq!(
            parse_avrdude_version(
                "avrdude version 7.1, URL: <https://github.com/avrdudes/avrdude>"
            ),
            Some((7, 1, "7.1".to_string()))
        );
        assert_eq!(
            parse_avrdude_version("avrdude version 6.3-20190619"),
            Some((6, 3, "6.3-20190619".to_string()))
        );
        assert_eq!(
            parse_avrdude_version("avrdude version 6.1"),
            Some((6, 1, "6.1".to_string()))
        );
        assert!(parse_avrdude_version("avrdude version 6.1").unwrap().0 >= 6);
        assert!((6, 1) < MIN_AVRDUDE_VERSION);
        assert!((6, 3) >= MIN_AVRDUDE_VERSION);
        assert!((7, 1) >= MIN_AVRDUDE_VERSION);
    }

    #[test]
    fn filters_harmless_legrand_leave_progmode_lines_only() {
        let input = concat!(
            "Reading | ### | 100%\n",
            "avrdude error: unknown status 0x01\n",
            "avrdude error: unable to leave programming mode\n",
            "avrdude error: timeout\n",
            "avrdude done.  Thank you.\n"
        );
        let mut out = Vec::new();
        let mut pending = Vec::new();
        for chunk in input.as_bytes().chunks(7) {
            stream_filtered_stderr(chunk, &mut pending, &mut out);
        }
        flush_filtered_stderr(&mut pending, &mut out);

        let rendered = String::from_utf8(out).unwrap();
        assert!(rendered.contains("Reading | ### | 100%"));
        assert!(rendered.contains("avrdude error: timeout"));
        assert!(rendered.contains("avrdude done.  Thank you."));
        assert!(!rendered.contains("unknown status 0x01"));
        assert!(!rendered.contains("unable to leave programming mode"));
    }
}
