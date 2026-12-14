#![allow(dead_code)]

use std::path::PathBuf;

use greenup_flash::avrdude::AvrdudeRunner;
use greenup_flash::patch::{PatchManifest, sha256_hex};
use greenup_simulator_boot::{
    BoardIdentity, FirmwareProfile, LifecycleTiming, PtyPair, SimBoard, SimBoardConfig,
    SimBoardWorker, SimMemory,
};
use std::sync::{Arc, Mutex};

pub struct SimHarness {
    pub worker: SimBoardWorker,
    pub uart1_port: String,
    pub uart0_port: Option<String>,
}

pub fn spawn_sim(
    sw_version: &str,
    is_custom: bool,
    with_uart0: bool,
    timing: LifecycleTiming,
) -> SimHarness {
    let fw_bytes = SimMemory::build_synthetic_app_image(82_000, sw_version, 0xAA);
    let profile = FirmwareProfile {
        software_version: sw_version.to_string(),
        about: is_custom.then(|| format!("Custom FW patch {sw_version} (simulated)")),
        is_custom,
    };

    let mut board = SimBoard::new(SimBoardConfig {
        identity: BoardIdentity::default(),
        initial_firmware: profile.clone(),
        timing,
        mains_present: true,
        start_in_bootloader: false,
    });
    board.load_app_image(&fw_bytes, profile).unwrap();

    let pty1 = PtyPair::new_anonymous().expect("anonymous PTY UART1");
    let pty0 = if with_uart0 {
        Some(PtyPair::new_anonymous().expect("anonymous PTY UART0"))
    } else {
        None
    };

    let worker = SimBoardWorker::spawn_with_board(pty1, pty0, Arc::new(Mutex::new(board)), false)
        .expect("spawn SimBoardWorker");
    let uart1_port = worker.uart1_path().to_string_lossy().into_owned();
    let uart0_port = worker
        .uart0_path()
        .map(|p| p.to_string_lossy().into_owned());

    SimHarness {
        worker,
        uart1_port,
        uart0_port,
    }
}

/// Construit une paire `(source_bytes, target_bytes, PatchManifest)` 100 % synthétique
/// sans aucun code propriétaire pour tester le pipeline complet `install-custom`.
pub fn build_synthetic_patch_fixture() -> (Vec<u8>, Vec<u8>, PatchManifest) {
    let src_bytes = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
    let mut tgt_bytes = src_bytes.clone();

    let about = b"About:Custom FW patch V00.11.91 (based on official V01.19.02) | Author: Test\0";
    tgt_bytes[0x2000..0x2000 + about.len()].copy_from_slice(about);
    let ver_patch = b"V00.11.91";
    tgt_bytes[0x1000..0x1000 + ver_patch.len()].copy_from_slice(ver_patch);

    let src_sha = sha256_hex(&src_bytes);
    let tgt_sha = sha256_hex(&tgt_bytes);

    let manifest_json = serde_json::json!({
        "format_version": 1,
        "mcu": "atmega2560",
        "source_version": "011902",
        "source_size": src_bytes.len(),
        "source_sha256": src_sha,
        "target_version": "001191",
        "target_size": tgt_bytes.len(),
        "target_sha256": tgt_sha,
        "segment_count": 2,
        "segments": [
            {
                "offset": 0x1000,
                "offset_hex": "0x00001000",
                "length": ver_patch.len(),
                "data_hex": hex::encode(ver_patch),
            },
            {
                "offset": 0x2000,
                "offset_hex": "0x00002000",
                "length": about.len(),
                "data_hex": hex::encode(about),
            }
        ]
    });

    let manifest: PatchManifest = serde_json::from_value(manifest_json).unwrap();
    (src_bytes, tgt_bytes, manifest)
}

pub fn find_local_avrdude() -> Option<AvrdudeRunner> {
    AvrdudeRunner::locate_and_verify(None).ok()
}

pub fn temp_test_dir(prefix: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "greenup_flash_e2e_{prefix}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}
