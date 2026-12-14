use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::io::{Read, Write};
#[cfg(unix)]
use std::os::fd::AsRawFd;

use crate::app_uart::{BoardIdentity, FirmwareProfile};
use crate::faults::FaultConfig;
use crate::lifecycle::{BoardPhaseKind, SimBoard, SimBoardConfig};
use crate::pty::PtyPair;
use crate::stk500v2::{BootLeds, BootPort};

/// Instantané observable de l'état de la carte simulée.
#[derive(Debug, Clone)]
pub struct SimBoardSnapshot {
    pub phase: BoardPhaseKind,
    pub firmware: FirmwareProfile,
    pub leds: BootLeds,
    pub identity: BoardIdentity,
    pub mains_present: bool,
    pub app_sha256: String,
    pub bootloader_sha256: String,
}

enum WorkerMsg {
    Rx(BootPort, Vec<u8>),
    SetMains(bool),
}

/// Contrôleur autonome d'un simulateur exposé sur un ou deux PTY POSIX (`UART1` + `UART0` optionnel).
///
/// Fonctionne avec ses propres threads OS (sans nécessiter de runtime Tokio chez l'appelant).
pub struct SimBoardWorker {
    pub board: Arc<Mutex<SimBoard>>,
    uart1_path: PathBuf,
    uart0_path: Option<PathBuf>,
    msg_tx: mpsc::Sender<WorkerMsg>,
    stop_flag: Arc<AtomicBool>,
    loop_thread: Option<std::thread::JoinHandle<()>>,
    reader_threads: Vec<std::thread::JoinHandle<()>>,
    // Garde les PtyPair en vie jusqu'à l'arrêt pour préserver les liens symboliques
    #[cfg(unix)]
    _ptys: Vec<PtyPair>,
}

impl SimBoardWorker {
    #[cfg(unix)]
    pub fn spawn(
        pty_uart1: PtyPair,
        pty_uart0: Option<PtyPair>,
        config: SimBoardConfig,
        verbose: bool,
    ) -> std::io::Result<Self> {
        let board = Arc::new(Mutex::new(SimBoard::new(config)));
        Self::spawn_with_board(pty_uart1, pty_uart0, board, verbose)
    }

    #[cfg(unix)]
    pub fn spawn_with_board(
        pty_uart1: PtyPair,
        pty_uart0: Option<PtyPair>,
        board: Arc<Mutex<SimBoard>>,
        verbose: bool,
    ) -> std::io::Result<Self> {
        let uart1_path = pty_uart1.client_path().to_path_buf();
        let uart0_path = pty_uart0.as_ref().map(|p| p.client_path().to_path_buf());
        let stop_flag = Arc::new(AtomicBool::new(false));

        let (rx_tx, rx_rx) = mpsc::channel::<WorkerMsg>();
        let mut reader_threads = Vec::new();

        let uart1_master_read = pty_uart1.try_clone_master()?;
        let mut uart1_master_write = std::fs::File::from(pty_uart1.try_clone_master()?);
        reader_threads.push(spawn_raw_reader_thread(
            BootPort::Uart1,
            uart1_master_read,
            rx_tx.clone(),
            stop_flag.clone(),
        ));

        let mut uart0_master_write = if let Some(ref p0) = pty_uart0 {
            let r0 = p0.try_clone_master()?;
            let w0 = std::fs::File::from(p0.try_clone_master()?);
            reader_threads.push(spawn_raw_reader_thread(
                BootPort::Uart0,
                r0,
                rx_tx.clone(),
                stop_flag.clone(),
            ));
            Some(w0)
        } else {
            None
        };

        let mut ptys = vec![pty_uart1];
        if let Some(p0) = pty_uart0 {
            ptys.push(p0);
        }

        let board_clone = board.clone();
        let stop_clone = stop_flag.clone();
        let loop_thread = std::thread::spawn(move || {
            let mut last_tick = Instant::now();
            let tick_step = Duration::from_millis(10);

            while !stop_clone.load(Ordering::Relaxed) {
                match rx_rx.recv_timeout(tick_step) {
                    Ok(WorkerMsg::Rx(port, bytes)) => {
                        if verbose {
                            log_traffic(port, "RX", &bytes);
                        }
                        let out = {
                            let mut guard = board_clone.lock().unwrap();
                            guard.feed_bytes(port, &bytes)
                        };
                        flush_outputs(
                            &out.uart0_tx,
                            &out.uart1_tx,
                            &mut uart0_master_write,
                            &mut uart1_master_write,
                            verbose,
                        );
                        if let Some(new_phase) = out.phase_changed_to
                            && verbose
                        {
                            println!("[SIM] Transition -> {new_phase:?} (LEDs: {:?})", out.leds);
                        }
                    }
                    Ok(WorkerMsg::SetMains(present)) => {
                        let out = {
                            let mut guard = board_clone.lock().unwrap();
                            guard.set_mains_present(present)
                        };
                        flush_outputs(
                            &out.uart0_tx,
                            &out.uart1_tx,
                            &mut uart0_master_write,
                            &mut uart1_master_write,
                            verbose,
                        );
                        if let Some(new_phase) = out.phase_changed_to
                            && verbose
                        {
                            println!("[SIM] Transition -> {new_phase:?} (LEDs: {:?})", out.leds);
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }

                let now = Instant::now();
                let dt = now.saturating_duration_since(last_tick);
                if dt >= tick_step {
                    last_tick = now;
                    let out = {
                        let mut guard = board_clone.lock().unwrap();
                        guard.tick(dt)
                    };
                    flush_outputs(
                        &out.uart0_tx,
                        &out.uart1_tx,
                        &mut uart0_master_write,
                        &mut uart1_master_write,
                        verbose,
                    );
                    if let Some(new_phase) = out.phase_changed_to
                        && verbose
                    {
                        println!("[SIM] Transition -> {new_phase:?} (LEDs: {:?})", out.leds);
                    }
                }
            }
        });

        Ok(Self {
            board,
            uart1_path,
            uart0_path,
            msg_tx: rx_tx,
            stop_flag,
            loop_thread: Some(loop_thread),
            reader_threads,
            _ptys: ptys,
        })
    }

    pub fn uart1_path(&self) -> &Path {
        &self.uart1_path
    }

    pub fn uart0_path(&self) -> Option<&Path> {
        self.uart0_path.as_deref()
    }

    pub fn snapshot(&self) -> SimBoardSnapshot {
        let b = self.board.lock().unwrap();
        SimBoardSnapshot {
            phase: b.phase_kind(),
            firmware: b.current_firmware(),
            leds: b.current_leds(),
            identity: b.identity.clone(),
            mains_present: b.mains_present,
            app_sha256: b.memory.app_sha256_hex(),
            bootloader_sha256: b.memory.bootloader_sha256_hex(),
        }
    }

    pub fn set_app_state(&self, state: char) {
        self.board.lock().unwrap().set_app_state(state);
    }

    pub fn set_identity(&self, f: impl FnOnce(&mut BoardIdentity)) {
        self.board.lock().unwrap().set_identity(f);
    }

    pub fn set_mains_present(&self, present: bool) {
        let _ = self.msg_tx.send(WorkerMsg::SetMains(present));
    }

    pub fn set_faults(&self, f: impl FnOnce(&mut FaultConfig)) {
        let mut guard = self.board.lock().unwrap();
        f(&mut guard.faults);
    }

    pub fn force_enter_bootloader(&self) {
        self.board.lock().unwrap().force_enter_bootloader();
    }

    pub fn load_app_image(&self, bytes: &[u8], profile: FirmwareProfile) -> Result<(), String> {
        self.board.lock().unwrap().load_app_image(bytes, profile)
    }

    pub fn register_firmware(&self, bytes: &[u8], profile: FirmwareProfile) {
        self.board.lock().unwrap().register_firmware(bytes, profile);
    }

    pub fn shutdown(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(handle) = self.loop_thread.take() {
            let _ = handle.join();
        }
        for h in self.reader_threads.drain(..) {
            let _ = h.join();
        }
    }
}

impl Drop for SimBoardWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(unix)]
fn spawn_raw_reader_thread(
    port: BootPort,
    master_fd: std::os::fd::OwnedFd,
    tx: mpsc::Sender<WorkerMsg>,
    stop_flag: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    // Passe le descripteur maitre en mode non-bloquant pour permettre l'arret propre et survivre a EIO entre sessions
    let raw_fd = master_fd.as_raw_fd();
    unsafe {
        let flags = libc::fcntl(raw_fd, libc::F_GETFL);
        if flags >= 0 {
            libc::fcntl(raw_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
        }
    }

    std::thread::spawn(move || {
        let mut file = std::fs::File::from(master_fd);
        let mut buf = [0u8; 512];
        while !stop_flag.load(Ordering::Relaxed) {
            match file.read(&mut buf) {
                Ok(0) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(n) => {
                    if tx.send(WorkerMsg::Rx(port, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(e) if e.raw_os_error() == Some(libc::EIO) => {
                    // Attendu sous Linux lorsqu'aucun processus n'a encore ouvert /dev/pts/N (ou entre SerialSession et avrdude)
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    })
}

#[cfg(unix)]
fn flush_outputs(
    uart0_tx: &[u8],
    uart1_tx: &[u8],
    uart0_writer: &mut Option<std::fs::File>,
    uart1_writer: &mut std::fs::File,
    verbose: bool,
) {
    if !uart1_tx.is_empty() {
        if verbose {
            log_traffic(BootPort::Uart1, "TX", uart1_tx);
        }
        let _ = uart1_writer.write_all(uart1_tx);
        let _ = uart1_writer.flush();
    }
    if !uart0_tx.is_empty()
        && let Some(w0) = uart0_writer.as_mut()
    {
        if verbose {
            log_traffic(BootPort::Uart0, "TX", uart0_tx);
        }
        let _ = w0.write_all(uart0_tx);
        let _ = w0.flush();
    }
}

fn log_traffic(port: BootPort, dir: &str, bytes: &[u8]) {
    let label = match port {
        BootPort::Uart0 => "UART0",
        BootPort::Uart1 => "UART1",
    };
    if bytes.len() <= 32 {
        println!("[{label} {dir}] {} B : {}", bytes.len(), hex::encode(bytes));
    } else {
        println!(
            "[{label} {dir}] {} B : {}...",
            bytes.len(),
            hex::encode(&bytes[..24])
        );
    }
}
