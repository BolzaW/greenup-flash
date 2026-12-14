use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use greenup_driver::ATMEGA_BAUD_RATE;
use greenup_protocol::custom::{CustomCommand, CustomEvent};
use greenup_protocol::{Command, FRAME_TERMINATOR, ProtocolEvent, parse_line};
use serialport::{DataBits, FlowControl, Parity, SerialPort, SerialPortType, StopBits};

use crate::auth::BoardAuthIdentity;

/// Informations sur un port série détecté sur la machine hôte.
#[derive(Debug, Clone)]
pub struct DetectedPort {
    pub name: String,
    pub description: String,
}

/// Informations collectées lors d'un diagnostic de la carte de puissance.
#[derive(Debug, Clone)]
pub struct BoardInfo {
    pub port: String,
    pub ping_ok: bool,
    pub software_version: Option<String>,
    pub about: Option<String>,
    pub hardware_version: Option<String>,
    pub serial_number: Option<String>,
    pub reference: Option<String>,
    pub week_year_production: Option<String>,
    pub state: Option<String>,
    pub error_code: Option<String>,
}

impl BoardInfo {
    /// Retourne `true` uniquement si la borne est au repos complet (`State:A`).
    pub fn is_idle_state_a(&self) -> bool {
        self.state
            .as_deref()
            .is_some_and(|s| s.eq_ignore_ascii_case("A"))
    }

    /// Convertit les champs collectés en identité complète pour `UpdateAuth:`.
    pub fn to_auth_identity(&self) -> Result<BoardAuthIdentity> {
        let missing = |field: &str| {
            anyhow::anyhow!(
                "Paramètre borne manquant ({field}) : impossible de calculer UpdateAuth:"
            )
        };
        Ok(BoardAuthIdentity {
            software_version: self
                .software_version
                .clone()
                .ok_or_else(|| missing("SoftwareVersion"))?,
            hardware_version: self
                .hardware_version
                .clone()
                .ok_or_else(|| missing("HardwareVersion"))?,
            serial_number: self
                .serial_number
                .clone()
                .ok_or_else(|| missing("SerialNumber"))?,
            reference: self.reference.clone().ok_or_else(|| missing("Reference"))?,
            week_year_production: self
                .week_year_production
                .clone()
                .ok_or_else(|| missing("WeekYearProduction"))?,
        })
    }
}

/// Liste les ports série disponibles sur l'OS avec une description lisible.
pub fn list_serial_ports() -> Vec<DetectedPort> {
    let mut ports: Vec<DetectedPort> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .map(|info| {
            let description = match info.port_type {
                SerialPortType::UsbPort(usb) => {
                    let manuf = usb.manufacturer.unwrap_or_default();
                    let prod = usb.product.unwrap_or_default();
                    let label = format!("{manuf} {prod}").trim().to_string();
                    if label.is_empty() {
                        format!("USB {:04x}:{:04x}", usb.vid, usb.pid)
                    } else {
                        format!("{label} ({:04x}:{:04x})", usb.vid, usb.pid)
                    }
                }
                SerialPortType::BluetoothPort => "Bluetooth".to_string(),
                SerialPortType::PciPort => "PCI".to_string(),
                SerialPortType::Unknown => "Port série".to_string(),
            };
            DetectedPort {
                name: info.port_name,
                description,
            }
        })
        .collect();

    ports.sort_by(|a, b| a.name.cmp(&b.name));
    ports
}

/// Session série synchrone et déterministe vers la carte ATmega2560.
///
/// La fermeture (`drop`) libère immédiatement le descripteur OS avant d'invoquer `avrdude`.
pub struct SerialSession {
    port_name: String,
    port: Box<dyn SerialPort>,
}

impl SerialSession {
    /// Ouvre le port série à 115200 bauds (8N1) sans contrôle de flux.
    pub fn open(port_name: &str) -> Result<Self> {
        ensure_port_not_in_use(port_name)?;

        let port = serialport::new(port_name, ATMEGA_BAUD_RATE)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .flow_control(FlowControl::None)
            .timeout(Duration::from_millis(250))
            .open()
            .with_context(|| {
                format!(
                    "Impossible d'ouvrir le port série '{port_name}' ({ATMEGA_BAUD_RATE} 8N1). \
                     Vérifiez qu'aucun autre processus (greenup-link, service Java) ne l'utilise."
                )
            })?;

        Ok(Self {
            port_name: port_name.to_string(),
            port,
        })
    }

    /// Envoie une trame ASCII brute terminée par `\r`.
    pub fn send_raw(&mut self, frame: &str) -> Result<()> {
        let _ = self.port.clear(serialport::ClearBuffer::Input);
        let payload = if frame.ends_with(FRAME_TERMINATOR) {
            frame.to_string()
        } else {
            format!("{frame}{FRAME_TERMINATOR}")
        };
        self.port
            .write_all(payload.as_bytes())
            .with_context(|| format!("Échec d'écriture sur '{}'", self.port_name))?;
        self.port
            .flush()
            .with_context(|| format!("Échec de flush sur '{}'", self.port_name))?;
        Ok(())
    }

    /// Envoie une commande typée `greenup_protocol::Command`.
    pub fn send_command(&mut self, cmd: &Command) -> Result<()> {
        let encoded = cmd.encode();
        self.send_raw(&encoded)
    }

    /// Envoie une commande et attend jusqu'au `timeout` la première ligne satisfaisant `matcher`.
    pub fn query_until<T, F>(
        &mut self,
        cmd: &Command,
        timeout: Duration,
        mut matcher: F,
    ) -> Result<Option<T>>
    where
        F: FnMut(&str, &ProtocolEvent) -> Option<T>,
    {
        self.send_command(cmd)?;
        self.read_until(timeout, |line, ev| matcher(line, ev))
    }

    /// Lit les lignes entrantes jusqu'au `timeout` en appliquant `matcher`.
    pub fn read_until<T, F>(&mut self, timeout: Duration, mut matcher: F) -> Result<Option<T>>
    where
        F: FnMut(&str, &ProtocolEvent) -> Option<T>,
    {
        let deadline = Instant::now() + timeout;
        let mut reader = BufReader::new(&mut self.port);
        let mut buf = Vec::with_capacity(128);

        while Instant::now() < deadline {
            buf.clear();
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => continue,
                Ok(_) => {
                    let raw = String::from_utf8_lossy(&buf);
                    for subline in raw.split('\r') {
                        let trimmed = subline.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        let event = parse_line(trimmed);
                        if let Some(found) = matcher(trimmed, &event) {
                            return Ok(Some(found));
                        }
                    }
                }
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock =>
                {
                    continue;
                }
                Err(e) => {
                    return Err(e)
                        .with_context(|| format!("Erreur de lecture sur '{}'", self.port_name));
                }
            }
        }

        Ok(None)
    }

    /// Envoie `RaspberryPiModeOK` pour activer le dialogue série (`KitCom:1`) après un reboot.
    pub fn send_supervisor_handshake(&mut self) -> Result<()> {
        self.send_supervisor_handshake_with_delay(Duration::from_millis(200))
    }

    /// Variante paramétrable du délai post-`RaspberryPiModeOK` (utile pour accélérer les tests).
    pub fn send_supervisor_handshake_with_delay(&mut self, settle: Duration) -> Result<()> {
        self.send_command(&Command::RaspberryPiModeOk)?;
        if !settle.is_zero() {
            std::thread::sleep(settle);
        }
        Ok(())
    }

    /// Interroge l'ensemble des informations de diagnostic de la borne.
    pub fn probe_board_info(&mut self) -> Result<BoardInfo> {
        let timeout = Duration::from_millis(1200);

        let _ = self.send_supervisor_handshake();

        let ping_ok = self
            .query_until(&Command::Ping, timeout, |_, ev| {
                matches!(ev, ProtocolEvent::Pong).then_some(true)
            })?
            .unwrap_or(false);

        let software_version =
            self.query_until(&Command::GetSoftwareVersion, timeout, |_, ev| {
                if let ProtocolEvent::SoftwareVersion(v) = ev {
                    Some(v.clone())
                } else {
                    None
                }
            })?;

        let about = self
            .query_until(
                &Command::Custom(CustomCommand::GetAbout),
                Duration::from_millis(400),
                |_, ev| match ev {
                    ProtocolEvent::Custom(CustomEvent::About(info)) => Some(Some(info.clone())),
                    ProtocolEvent::CommandNotUnderstood(_) => Some(None),
                    _ => None,
                },
            )
            .ok()
            .flatten()
            .flatten();

        let hardware_version =
            self.query_until(&Command::GetHardwareVersion, timeout, |_, ev| {
                if let ProtocolEvent::HardwareVersion(v) = ev {
                    Some(v.clone())
                } else {
                    None
                }
            })?;

        let serial_number = self.query_until(&Command::GetSerialNumber, timeout, |_, ev| {
            if let ProtocolEvent::SerialNumber(v) = ev {
                Some(v.clone())
            } else {
                None
            }
        })?;

        let reference = self.query_until(&Command::GetReference, timeout, |_, ev| {
            if let ProtocolEvent::Reference(v) = ev {
                Some(v.clone())
            } else {
                None
            }
        })?;

        let week_year_production =
            self.query_until(&Command::GetWeekYearProduction, timeout, |_, ev| {
                if let ProtocolEvent::WeekYearProduction(v) = ev {
                    Some(v.clone())
                } else {
                    None
                }
            })?;

        let state = self.query_until(&Command::GetState, timeout, |_, ev| {
            if let ProtocolEvent::StateChange(v) = ev {
                Some(v.clone())
            } else {
                None
            }
        })?;

        let error_code = self.query_until(&Command::GetErrors, timeout, |_, ev| {
            if let ProtocolEvent::ErrorChange(v) = ev {
                Some(v.clone())
            } else {
                None
            }
        })?;

        Ok(BoardInfo {
            port: self.port_name.clone(),
            ping_ok,
            software_version,
            about,
            hardware_version,
            serial_number,
            reference,
            week_year_production,
            state,
            error_code,
        })
    }

    /// Envoie une séquence d'octets bruts sur le port série avec flush immédiat.
    pub fn send_bytes(&mut self, bytes: &[u8]) -> Result<()> {
        self.port.write_all(bytes)?;
        self.port.flush()?;
        Ok(())
    }

    /// Envoie `UpdateAuth:<code>`, attend `UpdateCodeOK`, puis envoie `0x1B` (ESC)
    /// pour déclencher immédiatement le basculement watchdog vers le bootloader STK500v2.
    pub fn arm_bootloader(&mut self, auth_code: &str) -> Result<()> {
        let cmd = format!("UpdateAuth:{auth_code}");
        self.send_raw(&cmd)?;

        let result = self.read_until(Duration::from_secs(2), |line, _| {
            if line.contains("UpdateCodeOK") {
                Some(Ok(()))
            } else if line.contains("UpdateCodeNOK") {
                Some(Err(anyhow::anyhow!(
                    "{}",
                    crate::i18n::msg()
                        .serial_auth_rejected
                        .replace("{line}", line)
                )))
            } else {
                None
            }
        })?;

        match result {
            Some(Ok(())) => {
                // Envoi du caractère ESC (0x1B) pour lancer la transition vers le bootloader (~8s)
                let _ = self.port.write_all(&[0x1B]).and_then(|_| self.port.flush());
                Ok(())
            }
            Some(Err(e)) => Err(e),
            None => bail!(
                "{}",
                crate::i18n::msg()
                    .serial_auth_timeout
                    .replace("{cmd}", &cmd)
            ),
        }
    }
}

/// Vérifie sous Linux qu'aucun autre processus (`/proc/<pid>/fd`) ne tient déjà le port série ouvert.
///
/// Indispensable sur Raspberry Pi où la stack Java Legrand (ou `greenup-link`) pourrait ne pas
/// poser `TIOCEXCL` ou se reconnecter pendant la bascule vers `avrdude`.
#[cfg(target_os = "linux")]
pub fn ensure_port_not_in_use(port_name: &str) -> Result<()> {
    let target =
        std::fs::canonicalize(port_name).unwrap_or_else(|_| std::path::PathBuf::from(port_name));
    let holders = find_processes_using_path(&target);

    if !holders.is_empty() {
        let list: Vec<String> = holders
            .iter()
            .map(|(pid, comm)| format!("{comm} (PID {pid})"))
            .collect();
        bail!(
            "{}",
            crate::i18n::msg()
                .serial_port_in_use
                .replace("{port}", port_name)
                .replace("{holders}", &list.join(", "))
        );
    }

    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn ensure_port_not_in_use(_port_name: &str) -> Result<()> {
    Ok(())
}

#[cfg(target_os = "linux")]
fn find_processes_using_path(target: &std::path::Path) -> Vec<(u32, String)> {
    let my_pid = std::process::id();
    let mut holders = Vec::new();

    let Ok(proc_entries) = std::fs::read_dir("/proc") else {
        return holders;
    };

    for entry in proc_entries.flatten() {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(pid) = name.parse::<u32>() else {
            continue;
        };
        if pid == my_pid {
            continue;
        }

        let fd_dir = entry.path().join("fd");
        let Ok(fds) = std::fs::read_dir(&fd_dir) else {
            continue;
        };

        let mut uses_target = false;
        for fd in fds.flatten() {
            if let Ok(link) = std::fs::read_link(fd.path())
                && link == target
            {
                uses_target = true;
                break;
            }
        }

        if uses_target {
            let comm = std::fs::read_to_string(entry.path().join("comm"))
                .map(|s| s.trim().to_string())
                .unwrap_or_else(|_| "<inconnu>".to_string());
            holders.push((pid, comm));
        }
    }

    holders.sort_by_key(|(pid, _)| *pid);
    holders
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn port_in_use_check_ignores_nonexistent_device() {
        assert!(ensure_port_not_in_use("/dev/greenup_nonexistent_test_port").is_ok());
    }
}
