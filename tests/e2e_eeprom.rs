#[cfg(unix)]
mod common;

#[cfg(unix)]
mod eeprom_tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use greenup_flash::commands::{
        TimingConfig, run_backup_with_timing_and_options, run_restore_eeprom_with_timing,
    };
    use greenup_flash::eeprom::{
        EEPROM_SIZE, eeprom_backup_path_for, load_eeprom_file, write_eeprom_ihex,
    };
    use greenup_flash::firmware_trust::load_backup_metadata;
    use greenup_flash::patch::sha256_hex;
    use greenup_simulator_boot::{
        BoardIdentity, BoardPhaseKind, FirmwareProfile, LifecycleTiming, PtyPair, SimBoard,
        SimBoardConfig, SimBoardWorker, SimMemory,
    };

    use super::common::{find_local_avrdude, spawn_sim, temp_test_dir};

    fn sample_eeprom(serial: &str, total_energy_wh: u32) -> Vec<u8> {
        let mut mem = SimMemory::new();
        mem.write_eeprom_identity("058001", serial, "011902", "020101", "4222");
        // Calibration float32s + TotalEnergy u32 LE + SessionCount u32 LE
        mem.eeprom[0x0105..0x0109].copy_from_slice(&810u32.to_le_bytes());
        mem.eeprom[0x032A..0x032E].copy_from_slice(&0.066_063f32.to_le_bytes());
        mem.eeprom[0x032E..0x0332].copy_from_slice(&0.065f32.to_le_bytes());
        mem.eeprom[0x0332..0x0336].copy_from_slice(&0.065f32.to_le_bytes());
        mem.eeprom[0x0337..0x033B].copy_from_slice(&total_energy_wh.to_le_bytes());
        mem.eeprom
    }

    #[test]
    fn e2e_backup_saves_flash_and_eeprom_with_metadata() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!("[SKIP] avrdude >= 6.3 not available: eeprom backup test skipped.");
            return;
        };

        let dir = temp_test_dir("eeprom_backup");
        let flash_out = dir.join("backup_sim.hex");
        let ee_expected_path = eeprom_backup_path_for(&flash_out);

        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        let expected_ee = sample_eeprom("123456", 11_746_031);
        sim.worker.board.lock().unwrap().memory.eeprom = expected_ee.clone();

        let saved_flash = run_backup_with_timing_and_options(
            Some(&sim.uart1_port),
            Some(&flash_out),
            None,
            TimingConfig::fast_for_tests(),
            true,
        )
        .expect("backup with EEPROM must succeed");

        assert_eq!(saved_flash, flash_out);
        assert!(ee_expected_path.exists(), ".eeprom.hex must be written");

        let dumped_ee = load_eeprom_file(&ee_expected_path).expect("valid 4 KB .eeprom.hex");
        assert_eq!(dumped_ee, expected_ee);

        let meta = load_backup_metadata(&flash_out)
            .unwrap()
            .expect(".meta.json must exist");
        assert_eq!(meta.eeprom_file.as_deref(), Some("backup_sim.eeprom.hex"));
        assert_eq!(
            meta.eeprom_sha256.as_deref(),
            Some(sha256_hex(&expected_ee).as_str())
        );

        // Verify --no-eeprom skips EEPROM dump and leaves metadata fields unset
        let flash_no_ee = dir.join("backup_no_ee.hex");
        let _ = run_backup_with_timing_and_options(
            Some(&sim.uart1_port),
            Some(&flash_no_ee),
            None,
            TimingConfig::fast_for_tests(),
            false,
        )
        .expect("backup with --no-eeprom must succeed");
        assert!(!eeprom_backup_path_for(&flash_no_ee).exists());
        let meta_no_ee = load_backup_metadata(&flash_no_ee).unwrap().unwrap();
        assert_eq!(meta_no_ee.eeprom_file, None);
        assert_eq!(meta_no_ee.eeprom_sha256, None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_restore_eeprom_normal_mode_writes_diff_and_verifies() {
        let dir = temp_test_dir("eeprom_restore_normal");
        let pre_backup_dir = dir.join("pre_backups");
        let target_path = dir.join("target.eeprom.hex");

        let original_ee = sample_eeprom("123456", 11_746_031);
        let mut modified_ee = original_ee.clone();
        modified_ee[0x0337..0x033B].copy_from_slice(&42u32.to_le_bytes());
        modified_ee[0x0105..0x0109].copy_from_slice(&1u32.to_le_bytes());
        // Include a contiguous >64-byte modified block to test multi-chunk writes
        for (i, b) in modified_ee[0x0400..0x0490].iter_mut().enumerate() {
            *b = (i as u8) ^ 0xA5;
        }
        write_eeprom_ihex(&target_path, &original_ee).unwrap();

        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        sim.worker.board.lock().unwrap().memory.eeprom = modified_ee.clone();

        run_restore_eeprom_with_timing(
            &target_path,
            Some(&sim.uart1_port),
            false,
            Duration::from_secs(5),
            false,
            &pre_backup_dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("normal-mode EEPROM restore must succeed");

        let restored = sim.worker.board.lock().unwrap().memory.eeprom.clone();
        assert_eq!(restored.len(), EEPROM_SIZE);
        assert_eq!(restored, original_ee);
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::ApplicationRunning
        );

        // Pre-restore safety backup must exist and hold the modified pre-restore EEPROM
        let safety_files: Vec<_> = std::fs::read_dir(&pre_backup_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .collect();
        assert_eq!(safety_files.len(), 1);
        assert_eq!(
            load_eeprom_file(&safety_files[0].path()).unwrap(),
            modified_ee
        );

        // Second restore on identical EEPROM should succeed as a clean no-op
        run_restore_eeprom_with_timing(
            &target_path,
            Some(&sim.uart1_port),
            false,
            Duration::from_secs(5),
            false,
            &pre_backup_dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("identical EEPROM restore must succeed cleanly");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_restore_eeprom_rescue_mode_on_erased_flash() {
        let dir = temp_test_dir("eeprom_restore_rescue");
        let pre_backup_dir = dir.join("pre_backups");
        let target_path = dir.join("rescue.eeprom.hex");

        let target_ee = sample_eeprom("123456", 9_876_543);
        write_eeprom_ihex(&target_path, &target_ee).unwrap();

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

        let pty1 = PtyPair::new_anonymous().unwrap();
        let worker =
            SimBoardWorker::spawn_with_board(pty1, None, Arc::new(Mutex::new(board)), false)
                .unwrap();
        let port = worker.uart1_path().to_string_lossy().into_owned();

        run_restore_eeprom_with_timing(
            &target_path,
            Some(&port),
            true,
            Duration::from_secs(5),
            false,
            &pre_backup_dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("rescue-mode EEPROM restore on wiped board must succeed");

        let restored = worker.board.lock().unwrap().memory.eeprom.clone();
        assert_eq!(restored, target_ee);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_restore_eeprom_identity_mismatch_protection() {
        let dir = temp_test_dir("eeprom_restore_mismatch");
        let pre_backup_dir = dir.join("pre_backups");
        let foreign_path = dir.join("foreign.eeprom.hex");

        let board_ee = sample_eeprom("123456", 5_000_000);
        let foreign_ee = sample_eeprom("999999", 1_234_567);
        write_eeprom_ihex(&foreign_path, &foreign_ee).unwrap();

        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        sim.worker.board.lock().unwrap().memory.eeprom = board_ee.clone();

        // Without --allow-mismatch in non-TTY: must abort and leave EEPROM untouched
        let err = run_restore_eeprom_with_timing(
            &foreign_path,
            Some(&sim.uart1_port),
            false,
            Duration::from_secs(5),
            false,
            &pre_backup_dir,
            TimingConfig::fast_for_tests(),
        )
        .expect_err("foreign EEPROM restore must fail without --allow-mismatch");
        assert!(
            err.to_string().contains("123456") && err.to_string().contains("999999"),
            "error should report both serial numbers, got: {err}"
        );
        assert_eq!(sim.worker.board.lock().unwrap().memory.eeprom, board_ee);

        // Wait briefly for board reboot after leave_bootloader, then retry WITH --allow-mismatch
        std::thread::sleep(Duration::from_millis(80));
        run_restore_eeprom_with_timing(
            &foreign_path,
            Some(&sim.uart1_port),
            false,
            Duration::from_secs(5),
            true,
            &pre_backup_dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("foreign EEPROM restore must succeed with --allow-mismatch");
        assert_eq!(sim.worker.board.lock().unwrap().memory.eeprom, foreign_ee);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
