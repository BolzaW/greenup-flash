#[cfg(unix)]
mod common;

#[cfg(unix)]
mod avrdude_tests {
    use std::path::Path;

    use greenup_flash::commands::{
        TimingConfig, run_backup_with_timing, run_flash_with_timing,
        run_install_custom_with_config, run_patch,
    };
    use greenup_flash::firmware_trust::metadata_path_for;
    use greenup_flash::i18n::Lang;
    use greenup_flash::intel_hex::{
        ATMEGA2560_BOOTLOADER_OFFSET, encode_intel_hex, extract_bootloader_region,
        read_intel_hex_file, strip_bootloader_and_trim_ff,
    };
    use greenup_flash::patch::{PatchManifest, sha256_hex};
    use greenup_flash::whitelist::find_whitelisted_official;
    use greenup_simulator_boot::{
        BoardIdentity, FirmwareProfile, LifecycleTiming, PtyPair, SimBoard, SimBoardConfig,
        SimBoardWorker, SimMemory,
    };
    use std::sync::{Arc, Mutex};

    use super::common::{
        build_synthetic_patch_fixture, find_local_avrdude, spawn_sim, temp_test_dir,
    };

    #[test]
    fn e2e_avrdude_backup_and_level2_restore() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: avrdude test skipped."
            );
            return;
        };

        let dir = temp_test_dir("backup_restore");
        let backup_hex = dir.join("backup_sim.hex");
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());

        let original_app_sha = sim.worker.snapshot().app_sha256;
        let original_boot_sha = sim.worker.snapshot().bootloader_sha256;

        // 1. Full backup via avrdude
        let out_path = run_backup_with_timing(
            Some(&sim.uart1_port),
            Some(&backup_hex),
            None,
            TimingConfig::fast_for_tests(),
        )
        .expect("run_backup must succeed against simulator");

        assert_eq!(out_path, backup_hex);
        assert!(backup_hex.is_file());
        assert!(metadata_path_for(&backup_hex).is_file());

        let dumped = read_intel_hex_file(&backup_hex).unwrap();
        let trimmed = strip_bootloader_and_trim_ff(&dumped);
        assert_eq!(sha256_hex(trimmed), original_app_sha);
        assert!(extract_bootloader_region(&dumped).is_none());
        assert_eq!(sim.worker.snapshot().bootloader_sha256, original_boot_sha);

        // 2. Replace the Flash with another image, then restore the backup (Level 2 .meta.json)
        let other_fw = SimMemory::build_synthetic_app_image(82_000, "V00.11.92", 0xBB);
        sim.worker
            .load_app_image(
                &other_fw,
                FirmwareProfile {
                    software_version: "V00.11.92".into(),
                    about: Some("Custom FW V00.11.92".into()),
                    is_custom: true,
                },
            )
            .unwrap();

        run_flash_with_timing(
            &backup_hex,
            Some(&sim.uart1_port),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("Level 2 backup restore must succeed on same board");

        assert_eq!(sim.worker.snapshot().firmware.software_version, "V01.19.02");
        assert_eq!(sim.worker.snapshot().bootloader_sha256, original_boot_sha);

        // 3. Level 2 security: refuse if the charger's SerialNumber does not match the .meta.json
        sim.worker
            .set_identity(|id| id.serial_number = "999999".to_string());
        let err = run_flash_with_timing(
            &backup_hex,
            Some(&sim.uart1_port),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .unwrap_err();
        assert!(!err.to_string().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_avrdude_install_custom_synthetic_6_steps() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: install-custom test skipped."
            );
            return;
        };

        let (src_bytes, tgt_bytes, manifest) = build_synthetic_patch_fixture();
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        sim.worker
            .load_app_image(
                &src_bytes,
                FirmwareProfile {
                    software_version: "V01.19.02".into(),
                    about: None,
                    is_custom: false,
                },
            )
            .unwrap();
        sim.worker.register_firmware(
            &tgt_bytes,
            FirmwareProfile {
                software_version: "V00.11.92".into(),
                about: Some("Custom FW patch V00.11.92 (based on official V01.19.02)".into()),
                is_custom: true,
            },
        );

        let dir = temp_test_dir("install_custom_synth");
        let orig_boot_sha = sim.worker.snapshot().bootloader_sha256;

        run_install_custom_with_config(
            Some(&sim.uart1_port),
            None,
            &[manifest],
            Lang::En,
            &dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("run_install_custom must complete all 6 steps against simulator");

        let snap = sim.worker.snapshot();
        assert_eq!(snap.firmware.software_version, "V00.11.92");
        assert!(snap.firmware.is_custom);
        assert_eq!(snap.app_sha256, sha256_hex(&tgt_bytes));
        assert_eq!(snap.bootloader_sha256, orig_boot_sha);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_avrdude_fault_rejections() {
        let Some(_avrdude) = find_local_avrdude() else {
            eprintln!(
                "[SKIP] avrdude >= 6.3 not available in this environment: faults test skipped."
            );
            return;
        };

        let dir = temp_test_dir("faults");
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());

        // 1. Charger state != A (vehicle plugged in, State:B) -> immediate refusal
        sim.worker.set_app_state('B');
        let err = run_backup_with_timing(
            Some(&sim.uart1_port),
            Some(&dir.join("should_not_exist.hex")),
            None,
            TimingConfig::fast_for_tests(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("State:B"));
        sim.worker.set_app_state('A');

        // 2. UpdateAuth rejected: -> clean stop
        sim.worker.set_faults(|f| f.reject_update_auth = true);
        assert!(
            run_backup_with_timing(
                Some(&sim.uart1_port),
                Some(&dir.join("should_not_exist2.hex")),
                None,
                TimingConfig::fast_for_tests(),
            )
            .is_err()
        );
        sim.worker.set_faults(|f| f.reject_update_auth = false);

        // 3. Valid backup, then Flash corruption during write -> avrdude must fail
        let valid_backup = run_backup_with_timing(
            Some(&sim.uart1_port),
            Some(&dir.join("valid_backup.hex")),
            None,
            TimingConfig::fast_for_tests(),
        )
        .unwrap();

        let corrupt_fw = SimMemory::build_synthetic_app_image(82_000, "V01.19.02", 0xAA);
        let corrupt_hex = dir.join("to_write.hex");
        std::fs::write(&corrupt_hex, encode_intel_hex(&corrupt_fw).unwrap()).unwrap();
        // Copy the .meta.json associated with the backup to allow the Level 2 write
        std::fs::copy(
            metadata_path_for(&valid_backup),
            metadata_path_for(&corrupt_hex),
        )
        .unwrap();

        sim.worker.set_faults(|f| f.corrupt_flash_write = true);
        assert!(
            run_flash_with_timing(
                &corrupt_hex,
                Some(&sim.uart1_port),
                None,
                false,
                TimingConfig::fast_for_tests(),
            )
            .is_err(),
            "avrdude verification must fail when flash write is corrupted"
        );
        sim.worker.set_faults(|f| f.corrupt_flash_write = false);

        // 4. Silent bootloader -> clean avrdude failure
        sim.worker.set_faults(|f| f.bootloader_silent = true);
        assert!(
            run_backup_with_timing(
                Some(&sim.uart1_port),
                Some(&dir.join("silent_boot.hex")),
                None,
                TimingConfig::fast_for_tests(),
            )
            .is_err(),
            "silent bootloader must cause avrdude failure"
        );
        sim.worker.set_faults(|f| f.bootloader_silent = false);

        // 5. install-custom safeguards: charger already patched (V00.11.92), then unknown version (V99.00.00)
        let (_, tgt_bytes, manifest) = build_synthetic_patch_fixture();
        sim.worker
            .load_app_image(
                &tgt_bytes,
                FirmwareProfile {
                    software_version: "V00.11.92".into(),
                    about: Some("Custom FW V00.11.92".into()),
                    is_custom: true,
                },
            )
            .unwrap();
        assert!(
            run_install_custom_with_config(
                Some(&sim.uart1_port),
                None,
                std::slice::from_ref(&manifest),
                Lang::En,
                &dir,
                TimingConfig::fast_for_tests(),
            )
            .is_err(),
            "install-custom must refuse already-patched board"
        );

        let unknown_fw = SimMemory::build_synthetic_app_image(82_000, "V99.00.00", 0xCC);
        sim.worker
            .load_app_image(
                &unknown_fw,
                FirmwareProfile {
                    software_version: "V99.00.00".into(),
                    about: None,
                    is_custom: false,
                },
            )
            .unwrap();
        assert!(
            run_install_custom_with_config(
                Some(&sim.uart1_port),
                None,
                std::slice::from_ref(&manifest),
                Lang::En,
                &dir,
                TimingConfig::fast_for_tests(),
            )
            .is_err(),
            "install-custom must refuse unsupported firmware in non-interactive mode"
        );

        // 6. Local run_patch subcommand (nominal + unknown source rejection)
        let (src_bytes, tgt_bytes, manifest) = build_synthetic_patch_fixture();
        let src_hex = dir.join("local_src.hex");
        let out_hex = dir.join("local_out.hex");
        std::fs::write(&src_hex, encode_intel_hex(&src_bytes).unwrap()).unwrap();
        run_patch(&src_hex, &out_hex, std::slice::from_ref(&manifest))
            .expect("run_patch must succeed on matching synthetic hex");
        assert_eq!(read_intel_hex_file(&out_hex).unwrap(), tgt_bytes);
        assert!(run_patch(&out_hex, &dir.join("bad_out.hex"), &[manifest]).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn e2e_avrdude_real_v01_19_02_when_local_greenup_heart_present() {
        let Some(_avrdude) = find_local_avrdude() else {
            return;
        };
        let orig_hex = Path::new("../greenup-heart/reference/original.hex");
        let boot_hex = Path::new("../greenup-heart/bootloader/bootloader.hex");
        if !orig_hex.is_file() || !boot_hex.is_file() {
            return;
        }

        let orig_bytes = read_intel_hex_file(orig_hex).unwrap();
        let trimmed_orig = strip_bootloader_and_trim_ff(&orig_bytes);
        let Some(entry) = find_whitelisted_official(trimmed_orig) else {
            return;
        };
        if !entry.version.contains("01.19.02") {
            return;
        }

        let dir = temp_test_dir("real_v011902");
        let mut board = SimBoard::new(SimBoardConfig {
            identity: BoardIdentity::default(),
            initial_firmware: FirmwareProfile {
                software_version: "V01.19.02".into(),
                about: None,
                is_custom: false,
            },
            timing: LifecycleTiming::fast_for_tests(),
            mains_present: true,
            start_in_bootloader: false,
        });
        board.memory.load_ihex_file(orig_hex).unwrap();
        board.memory.load_ihex_file(boot_hex).unwrap();

        let boot_sha_before = board.memory.bootloader_sha256_hex();

        let pty1 = PtyPair::new_anonymous().unwrap();
        let worker =
            SimBoardWorker::spawn_with_board(pty1, None, Arc::new(Mutex::new(board)), false)
                .unwrap();
        let port = worker.uart1_path().to_string_lossy().into_owned();

        let manifests = PatchManifest::embedded_all().unwrap();
        run_install_custom_with_config(
            Some(&port),
            None,
            &manifests,
            Lang::En,
            &dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("real V01.19.02 -> V00.11.92 install-custom must succeed");

        let snap = worker.snapshot();
        assert_eq!(snap.firmware.software_version, "V00.11.92");
        assert_eq!(snap.bootloader_sha256, boot_sha_before);
        assert!(snap.firmware.is_custom);
        let v92_sha = snap.app_sha256.clone();

        // Direct integrity check of the bootloader >= 0x3E000 (8 KB size padded with 0xFF)
        let mut boot_bytes = read_intel_hex_file(boot_hex).unwrap();
        boot_bytes.resize(262_144, 0xFF);
        assert_eq!(
            sha256_hex(&boot_bytes[ATMEGA2560_BOOTLOADER_OFFSET..]),
            snap.bootloader_sha256
        );

        // Trampoline upgrade flow: V00.11.91 -> V00.11.92 via install-custom
        let legacy_91: PatchManifest =
            serde_json::from_str(include_str!("../patches/patch_v01_19_02_to_v00_11_91.json"))
                .unwrap();
        let v91_bytes = legacy_91.apply(trimmed_orig).unwrap();
        let v91_hex = dir.join("v00_11_91.hex");
        std::fs::write(&v91_hex, encode_intel_hex(&v91_bytes).unwrap()).unwrap();
        run_flash_with_timing(
            &v91_hex,
            Some(&port),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("Level 1 whitelisted flash to V00.11.91 must succeed");
        assert_eq!(worker.snapshot().firmware.software_version, "V00.11.91");

        run_install_custom_with_config(
            Some(&port),
            None,
            &manifests,
            Lang::En,
            &dir,
            TimingConfig::fast_for_tests(),
        )
        .expect("trampoline V00.11.91 -> V00.11.92 install-custom must succeed");
        let snap_trampoline = worker.snapshot();
        assert_eq!(snap_trampoline.firmware.software_version, "V00.11.92");
        assert_eq!(snap_trampoline.app_sha256, v92_sha);
        assert_eq!(snap_trampoline.bootloader_sha256, boot_sha_before);

        // Level 1 (official whitelist without .meta.json): restore to the official original.hex
        run_flash_with_timing(
            orig_hex,
            Some(&port),
            None,
            false,
            TimingConfig::fast_for_tests(),
        )
        .expect("Level 1 whitelisted flash back to V01.19.02 must succeed");
        assert_eq!(worker.snapshot().firmware.software_version, "V01.19.02");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
