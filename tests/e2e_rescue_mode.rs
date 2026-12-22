#[cfg(unix)]
mod common;

#[cfg(unix)]
mod rescue_tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use greenup_flash::commands::{TimingConfig, run_rescue_with_timing};
    use greenup_flash::firmware_trust::write_backup_metadata;
    use greenup_flash::intel_hex::encode_intel_hex;
    use greenup_flash::patch::sha256_hex;
    use greenup_flash::serial_client::BoardInfo;
    use greenup_simulator_boot::{
        BoardIdentity, BoardPhaseKind, FirmwareProfile, LifecycleTiming, PtyPair, SimBoard,
        SimBoardConfig, SimBoardWorker, SimMemory,
    };

    use super::common::{find_local_avrdude, spawn_sim, temp_test_dir};

    #[test]
    fn e2e_rescue_bricked_erased_flash_restores_level2_backup() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: rescue test skipped."
            );
            return;
        };

        let dir = temp_test_dir("rescue_bricked");
        let backup_hex = dir.join("rescue_backup.hex");

        // Prepare a valid Level 2 backup (.hex + .meta.json)
        let fw_bytes = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        std::fs::write(&backup_hex, encode_intel_hex(&fw_bytes).unwrap()).unwrap();
        let meta_info = BoardInfo {
            port: String::new(),
            ping_ok: true,
            software_version: Some("V01.19.02".into()),
            about: None,
            hardware_version: Some("V02.01.01".into()),
            serial_number: Some("123456".into()),
            reference: Some("058001".into()),
            week_year_production: Some("12W23".into()),
            state: Some("A".into()),
            error_code: Some("0000".into()),
        };
        write_backup_metadata(&backup_hex, &meta_info, &fw_bytes).unwrap();

        // Bricked board: application Flash fully erased (0xFF), booted into bootloader
        let mut board = SimBoard::new(SimBoardConfig {
            identity: BoardIdentity::default(),
            initial_firmware: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
            timing: LifecycleTiming::fast_for_tests(),
            mains_present: true,
            start_in_bootloader: true,
        });
        board.memory.erase_application_flash();
        board.register_firmware(
            &fw_bytes,
            FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
        );
        let orig_boot_sha = board.memory.bootloader_sha256_hex();

        let pty1 = PtyPair::new_anonymous().unwrap();
        let worker =
            SimBoardWorker::spawn_with_board(pty1, None, Arc::new(Mutex::new(board)), false)
                .unwrap();
        let port = worker.uart1_path().to_string_lossy().into_owned();

        assert_eq!(worker.snapshot().phase, BoardPhaseKind::BootloaderActive);

        run_rescue_with_timing(
            &backup_hex,
            Some(&port),
            Duration::from_secs(5),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("rescue must catch bootloader, flash backup and reboot");

        let snap = worker.snapshot();
        assert_eq!(snap.phase, BoardPhaseKind::ApplicationRunning);
        assert_eq!(snap.firmware.software_version, "V01.19.02");
        assert_eq!(snap.app_sha256, sha256_hex(&fw_bytes));
        assert_eq!(snap.bootloader_sha256, orig_boot_sha);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_rescue_catches_delayed_cold_boot_power_cycle() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: rescue test skipped."
            );
            return;
        };

        let dir = temp_test_dir("rescue_cold_boot");
        let rescue_hex = dir.join("cold_boot_rescue.hex");

        let old_fw = SimMemory::build_synthetic_app_image(82_000, "V01.18.10", 0x99);
        let new_fw = SimMemory::build_synthetic_app_image(82_000, "V00.11.91", 0xBB);
        std::fs::write(&rescue_hex, encode_intel_hex(&new_fw).unwrap()).unwrap();
        let meta_info = BoardInfo {
            port: String::new(),
            ping_ok: true,
            software_version: Some("V00.11.91".into()),
            about: Some("Custom FW V00.11.91".into()),
            hardware_version: Some("V02.01.01".into()),
            serial_number: Some("123456".into()),
            reference: Some("058001".into()),
            week_year_production: Some("12W23".into()),
            state: Some("A".into()),
            error_code: Some("0000".into()),
        };
        write_backup_metadata(&rescue_hex, &meta_info, &new_fw).unwrap();

        let sim = spawn_sim("V01.18.10", false, false, LifecycleTiming::fast_for_tests());
        sim.worker
            .load_app_image(
                &old_fw,
                FirmwareProfile {
                    software_version: "V01.18.10".into(),
                    about: None,
                    is_custom: false,
                },
            )
            .unwrap();
        sim.worker.register_firmware(
            &new_fw,
            FirmwareProfile {
                software_version: "V00.11.91".into(),
                about: Some("Custom FW patch V00.11.91".into()),
                is_custom: true,
            },
        );

        // Simulate a circuit breaker OFF->ON re-arm 350 ms after the start of the rescue wait
        let board_ref = sim.worker.board.clone();
        let trigger_handle = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(350));
            board_ref.lock().unwrap().force_enter_bootloader();
        });

        run_rescue_with_timing(
            &rescue_hex,
            Some(&sim.uart1_port),
            Duration::from_secs(5),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("rescue must catch delayed cold-boot bootloader and flash new firmware");

        trigger_handle.join().unwrap();

        let snap = sim.worker.snapshot();
        assert_eq!(snap.phase, BoardPhaseKind::ApplicationRunning);
        assert_eq!(snap.firmware.software_version, "V00.11.91");
        assert!(snap.firmware.is_custom);
        assert_eq!(snap.app_sha256, sha256_hex(&new_fw));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_rescue_times_out_cleanly_when_bootloader_never_appears() {
        let Some(_avrdude) = find_local_avrdude() else {
            return;
        };

        let dir = temp_test_dir("rescue_timeout");
        let rescue_hex = dir.join("timeout_rescue.hex");
        let fw = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        std::fs::write(&rescue_hex, encode_intel_hex(&fw).unwrap()).unwrap();
        let meta_info = BoardInfo {
            port: String::new(),
            ping_ok: true,
            software_version: Some("V01.19.02".into()),
            about: None,
            hardware_version: Some("V02.01.01".into()),
            serial_number: Some("123456".into()),
            reference: Some("058001".into()),
            week_year_production: Some("12W23".into()),
            state: Some("A".into()),
            error_code: Some("0000".into()),
        };
        write_backup_metadata(&rescue_hex, &meta_info, &fw).unwrap();

        // The charger stays in application mode (never enters the bootloader)
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        let err = run_rescue_with_timing(
            &rescue_hex,
            Some(&sim.uart1_port),
            Duration::from_millis(500),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .unwrap_err();
        assert!(!err.to_string().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_rescue_rejects_level2_backup_on_eeprom_serial_mismatch() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: rescue test skipped."
            );
            return;
        };

        let dir = temp_test_dir("rescue_sn_mismatch");
        let foreign_hex = dir.join("foreign_backup.hex");

        let fw_bytes = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xCC);
        std::fs::write(&foreign_hex, encode_intel_hex(&fw_bytes).unwrap()).unwrap();
        let foreign_meta = BoardInfo {
            port: String::new(),
            ping_ok: true,
            software_version: Some("V01.19.02".into()),
            about: None,
            hardware_version: Some("V02.01.01".into()),
            serial_number: Some("999999".into()),
            reference: Some("058001".into()),
            week_year_production: Some("12W23".into()),
            state: Some("A".into()),
            error_code: Some("0000".into()),
        };
        write_backup_metadata(&foreign_hex, &foreign_meta, &fw_bytes).unwrap();

        // Board EEPROM has BoardIdentity::default() (SN 123456), Flash erased
        let mut board = SimBoard::new(SimBoardConfig {
            identity: BoardIdentity::default(),
            initial_firmware: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
            timing: LifecycleTiming::fast_for_tests(),
            mains_present: true,
            start_in_bootloader: true,
        });
        board.memory.erase_application_flash();
        let erased_sha = board.memory.app_sha256_hex();

        let pty1 = PtyPair::new_anonymous().unwrap();
        let worker =
            SimBoardWorker::spawn_with_board(pty1, None, Arc::new(Mutex::new(board)), false)
                .unwrap();
        let port = worker.uart1_path().to_string_lossy().into_owned();

        let err = run_rescue_with_timing(
            &foreign_hex,
            Some(&port),
            Duration::from_secs(5),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect_err("rescue must reject Level 2 backup whose SN mismatches EEPROM");

        let msg = err.to_string();
        assert!(
            msg.contains("999999") && msg.contains("123456"),
            "error should mention both metadata SN and EEPROM SN, got: {msg}"
        );
        // Application Flash must NOT have been written
        assert_eq!(worker.snapshot().app_sha256, erased_sha);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_rescue_blank_eeprom_falls_back_to_offline_level2() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: rescue test skipped."
            );
            return;
        };

        let dir = temp_test_dir("rescue_blank_eeprom");
        let backup_hex = dir.join("blank_eeprom_backup.hex");

        let fw_bytes = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xDD);
        std::fs::write(&backup_hex, encode_intel_hex(&fw_bytes).unwrap()).unwrap();
        let meta_info = BoardInfo {
            port: String::new(),
            ping_ok: true,
            software_version: Some("V01.19.02".into()),
            about: None,
            hardware_version: Some("V02.01.01".into()),
            serial_number: Some("654321".into()),
            reference: Some("058001".into()),
            week_year_production: Some("12W23".into()),
            state: Some("A".into()),
            error_code: Some("0000".into()),
        };
        write_backup_metadata(&backup_hex, &meta_info, &fw_bytes).unwrap();

        // Bricked board with wiped Flash AND wiped EEPROM (0xFF)
        let mut board = SimBoard::new(SimBoardConfig {
            identity: BoardIdentity::default(),
            initial_firmware: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
            timing: LifecycleTiming::fast_for_tests(),
            mains_present: true,
            start_in_bootloader: true,
        });
        board.memory.erase_application_flash();
        board.memory.erase_eeprom();
        board.register_firmware(
            &fw_bytes,
            FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
        );

        let pty1 = PtyPair::new_anonymous().unwrap();
        let worker =
            SimBoardWorker::spawn_with_board(pty1, None, Arc::new(Mutex::new(board)), false)
                .unwrap();
        let port = worker.uart1_path().to_string_lossy().into_owned();

        run_rescue_with_timing(
            &backup_hex,
            Some(&port),
            Duration::from_secs(5),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("rescue must still allow intact Level 2 backup when EEPROM is blank");

        let snap = worker.snapshot();
        assert_eq!(snap.phase, BoardPhaseKind::ApplicationRunning);
        assert_eq!(snap.app_sha256, sha256_hex(&fw_bytes));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
