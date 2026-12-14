#[cfg(unix)]
mod common;

#[cfg(unix)]
mod unix_tests {
    use std::io::{Read, Write};
    use std::process::Command;
    use std::time::{Duration, Instant};

    use serialport::{DataBits, FlowControl, Parity, SerialPort, StopBits};

    use greenup_flash::auth::compute_update_auth;
    use greenup_flash::bootloader_debug::{build_stk500v2_frame, parse_stk500v2_frame};
    use greenup_flash::commands::run_info;
    use greenup_flash::patch::PatchManifest;
    use greenup_flash::serial_client::{SerialSession, ensure_port_not_in_use};
    use greenup_simulator_boot::app_uart::build_uart0_ble_fc04_request;
    use greenup_simulator_boot::stk500v2::{
        CMD_CHIP_ERASE_ISP, CMD_ENTER_PROGMODE_ISP, CMD_GET_PARAMETER, CMD_LEAVE_PROGMODE_ISP,
        CMD_LOAD_ADDRESS, CMD_PROGRAM_FLASH_ISP, CMD_READ_FLASH_ISP, CMD_SIGN_ON,
        build_uart0_ota_eof_packet, build_uart0_ota_packet,
    };
    use greenup_simulator_boot::{
        BoardPhaseKind, FirmwareProfile, LifecycleTiming, SimMemory,
        build_stk500v2_frame as sim_stk,
    };

    use super::common::{build_synthetic_patch_fixture, spawn_sim};

    fn open_raw(port: &str, timeout_ms: u64) -> Box<dyn SerialPort> {
        serialport::new(port, 115_200)
            .data_bits(DataBits::Eight)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .flow_control(FlowControl::None)
            .timeout(Duration::from_millis(timeout_ms))
            .open()
            .expect("open raw PTY port")
    }

    fn read_exact_or_timeout(
        port: &mut Box<dyn SerialPort>,
        min_bytes: usize,
        wait: Duration,
    ) -> Vec<u8> {
        let deadline = Instant::now() + wait;
        let mut out = Vec::new();
        let mut buf = [0u8; 512];
        while Instant::now() < deadline {
            match port.read(&mut buf) {
                Ok(n) if n > 0 => {
                    out.extend_from_slice(&buf[..n]);
                    if out.len() >= min_bytes {
                        break;
                    }
                }
                Ok(_) => {}
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }
        out
    }

    fn stk_exchange(
        port: &mut Box<dyn SerialPort>,
        seq: &mut u8,
        body: &[u8],
    ) -> (u8, Vec<u8>, bool) {
        let frame = build_stk500v2_frame(*seq, body);
        *seq = seq.wrapping_add(1).max(1);
        port.write_all(&frame).unwrap();
        port.flush().unwrap();

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut rx = Vec::new();
        let mut chunk = [0u8; 512];
        while Instant::now() < deadline {
            match port.read(&mut chunk) {
                Ok(n) if n > 0 => {
                    rx.extend_from_slice(&chunk[..n]);
                    if let Some(parsed) = parse_stk500v2_frame(&rx) {
                        return parsed;
                    }
                }
                Ok(_) => {}
                Err(e)
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => panic!("PTY read error during STK500v2 exchange: {e}"),
            }
        }
        panic!(
            "STK500v2 reply timeout (received {} bytes: {:02x?})",
            rx.len(),
            rx
        );
    }

    #[test]
    fn e2e_info_and_port_exclusivity_check() {
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::fast_for_tests());
        let manifests = PatchManifest::embedded_all().unwrap();

        // ensure_port_not_in_use doit reussir face au simulateur (slave_fd ferme)
        ensure_port_not_in_use(&sim.uart1_port).expect("simulator PTY must not lock slave fd");
        run_info(Some(&sim.uart1_port), &manifests).expect("run_info must succeed on stock sim");

        // Un autre processus qui ouvre le PTY esclave doit declencher ensure_port_not_in_use
        let mut holder = Command::new("sh")
            .arg("-c")
            .arg("exec 3< \"$1\"; sleep 2")
            .arg("sh")
            .arg(&sim.uart1_port)
            .spawn()
            .expect("spawn holder process");

        // Attente courte que le sous-processus ait ouvert le FD
        std::thread::sleep(Duration::from_millis(120));
        let err = ensure_port_not_in_use(&sim.uart1_port).unwrap_err();
        let _ = holder.kill();
        let _ = holder.wait();
        assert!(
            err.to_string().contains(&sim.uart1_port),
            "expected port-in-use error, got: {err}"
        );
    }

    #[test]
    fn e2e_uart1_arm_stk500v2_flash_and_post_reboot_identity_over_pty() {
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
                software_version: "V00.11.91".into(),
                about: Some("Custom FW patch V00.11.91 (based on official V01.19.02)".into()),
                is_custom: true,
            },
        );

        let patched = manifest.apply(&src_bytes).unwrap();
        assert_eq!(patched, tgt_bytes);

        // 1. Session applicative greenup-flash : probe + UpdateAuth + 0x1B
        let mut session = SerialSession::open(&sim.uart1_port).unwrap();
        let info = session.probe_board_info().unwrap();
        assert_eq!(info.software_version.as_deref(), Some("V01.19.02"));
        assert!(info.about.is_none());
        let auth = compute_update_auth(&info.to_auth_identity().unwrap()).unwrap();
        session.arm_bootloader(&auth).unwrap();

        // 2. Attente WDT + reveil 0x00 + liberation du descripteur avant session STK500v2
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::BootloaderActive
        );
        session.send_bytes(&[0x00]).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        drop(session);

        // 3. Session STK500v2 brute (modele avrdude -c wiring) sur le meme PTY
        let mut port = open_raw(&sim.uart1_port, 300);
        let mut seq = 1u8;

        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_SIGN_ON]);
        assert!(ok);
        assert_eq!(body, b"\x01\x00\x08AVRISP_2");

        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_GET_PARAMETER, 0x90]);
        assert!(ok && body == vec![CMD_GET_PARAMETER, 0x00, 0x0F]);

        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_ENTER_PROGMODE_ISP]);
        assert!(ok && body == vec![CMD_ENTER_PROGMODE_ISP, 0x00]);

        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_CHIP_ERASE_ISP, 0, 0]);
        assert!(ok && body == vec![CMD_CHIP_ERASE_ISP, 0xC0]);

        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_LOAD_ADDRESS, 0, 0, 0, 0]);
        assert!(ok && body == vec![CMD_LOAD_ADDRESS, 0x00]);

        for chunk in patched.chunks(256) {
            let mut page = chunk.to_vec();
            page.resize(256, 0xFF);
            let mut body = vec![CMD_PROGRAM_FLASH_ISP, 0x01, 0x00, 0, 0, 0, 0, 0, 0, 0];
            body.extend_from_slice(&page);
            let (_, resp, ok) = stk_exchange(&mut port, &mut seq, &body);
            assert!(ok && resp == vec![CMD_PROGRAM_FLASH_ISP, 0x00]);
        }

        // Relecture de verification de la premiere page
        let _ = stk_exchange(&mut port, &mut seq, &[CMD_LOAD_ADDRESS, 0, 0, 0, 0]);
        let (_, resp, ok) =
            stk_exchange(&mut port, &mut seq, &[CMD_READ_FLASH_ISP, 0x01, 0x00, 0x20]);
        assert!(ok);
        assert_eq!(&resp[2..258], &patched[..256]);

        // Quirk LEAVE_PROGMODE_ISP (renvoie status 0x01)
        let (_, resp, ok) =
            stk_exchange(&mut port, &mut seq, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
        assert!(ok);
        assert_eq!(resp, vec![CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
        drop(port);

        // 4. Reconnexion applicative : la borne annonce V00.11.91 et About:
        std::thread::sleep(Duration::from_millis(40));
        let mut post_session = SerialSession::open(&sim.uart1_port).unwrap();
        let post_info = post_session.probe_board_info().unwrap();
        assert_eq!(post_info.software_version.as_deref(), Some("V00.11.91"));
        assert!(
            post_info
                .about
                .as_deref()
                .is_some_and(|a| a.contains("Custom FW patch V00.11.91"))
        );
    }

    #[test]
    fn e2e_uart1_realistic_timing_window() {
        // Verifie la compatibilite exacte entre WDT reel (~8,2 s), fenetre boot (5,0 s) et attente greenup-flash (10,0 s)
        let sim = spawn_sim("V01.19.02", false, false, LifecycleTiming::realistic());

        let mut session = SerialSession::open(&sim.uart1_port).unwrap();
        let info = session.probe_board_info().unwrap();
        let auth = compute_update_auth(&info.to_auth_identity().unwrap()).unwrap();
        session.arm_bootloader(&auth).unwrap();

        std::thread::sleep(Duration::from_secs(10));
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::BootloaderActive
        );

        session.send_bytes(&[0x00]).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        drop(session);

        let mut port = open_raw(&sim.uart1_port, 500);
        let mut seq = 1u8;
        let (_, body, ok) = stk_exchange(&mut port, &mut seq, &[CMD_SIGN_ON]);
        assert!(ok && body == b"\x01\x00\x08AVRISP_2");
        let _ = stk_exchange(&mut port, &mut seq, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]);
    }

    #[test]
    fn e2e_uart0_ble_entry_and_ota_streaming_over_pty() {
        let (src_bytes, tgt_bytes, _) = build_synthetic_patch_fixture();
        let sim = spawn_sim("V01.19.02", false, true, LifecycleTiming::fast_for_tests());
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
                software_version: "V00.11.91".into(),
                about: Some("Custom FW patch V00.11.91 (based on official V01.19.02)".into()),
                is_custom: true,
            },
        );

        let uart0_path = sim.uart0_port.clone().expect("UART0 PTY enabled");
        let mut u0 = open_raw(&uart0_path, 400);

        // 1. Lecture BLE FC 04 reg 4 (SoftwareVersion) avant OTA
        u0.write_all(&build_uart0_ble_fc04_request(4)).unwrap();
        u0.flush().unwrap();
        let sw_resp = read_exact_or_timeout(&mut u0, 8, Duration::from_millis(300));
        assert_eq!(&sw_resp[..6], &[0x01, 0x04, 4, 1, 19, 2]);

        // 2. Declenchement saut bootloader via registre BLE 35
        u0.write_all(&build_uart0_ble_fc04_request(35)).unwrap();
        u0.flush().unwrap();
        let jmp_resp = read_exact_or_timeout(&mut u0, 7, Duration::from_millis(300));
        assert_eq!(&jmp_resp[..5], &[0x01, 0x04, 35, 1, 0xFF]);

        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::BootloaderActive
        );

        // 3. Balise d'attente 0xC9 en envoyant 0x1B seul
        u0.write_all(&[0x1B]).unwrap();
        u0.flush().unwrap();
        let beacon = read_exact_or_timeout(&mut u0, 7, Duration::from_millis(300));
        assert_eq!(beacon, vec![0x1B, 0x01, 0x00, 0x01, 0x0E, 0xC9, 0xDC]);

        // 4. CMD_SIGN_ON puis CMD_PROGRAM_FLASH_ISP pour ouvrir le flux streaming 260 octets
        u0.write_all(&sim_stk(1, &[CMD_SIGN_ON])).unwrap();
        u0.flush().unwrap();
        let sign_rx = read_exact_or_timeout(&mut u0, 17, Duration::from_millis(300));
        let (_, body, ok) = parse_stk500v2_frame(&sign_rx).unwrap();
        assert!(ok && body == b"\x01\x00\x08AVRISP_2");

        u0.write_all(&sim_stk(2, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]))
            .unwrap();
        u0.flush().unwrap();
        let start_ack = read_exact_or_timeout(&mut u0, 8, Duration::from_millis(300));
        assert_eq!(
            start_ack,
            vec![0x1B, 0x01, 0x00, 0x02, 0x0E, 0x13, 0x00, 0x05]
        );

        // 5. Envoi de toutes les pages avec injection d'une erreur XOR sur la page 0 puis retransmission
        let chunks: Vec<&[u8]> = tgt_bytes.chunks(256).collect();
        for (idx, chunk) in chunks.iter().enumerate() {
            let mut page = [0xFFu8; 256];
            page[..chunk.len()].copy_from_slice(chunk);
            let pkt = build_uart0_ota_packet(idx as u16, &page);

            if idx == 0 {
                let mut corrupted = pkt;
                corrupted[258] ^= 0xFF;
                u0.write_all(&corrupted).unwrap();
                u0.flush().unwrap();
                let ack = read_exact_or_timeout(&mut u0, 4, Duration::from_millis(300));
                assert_eq!(ack, vec![0x00, 0x00, 0x01, 0x01]);
            }

            u0.write_all(&pkt).unwrap();
            u0.flush().unwrap();
            let ack = read_exact_or_timeout(&mut u0, 4, Duration::from_millis(300));
            let hi = ((idx as u16) >> 8) as u8;
            let lo = (idx as u16 & 0xFF) as u8;
            assert_eq!(ack, vec![hi, lo, 0x00, lo]);
        }

        // 6. Paquet EOF (256 x 0xFF) -> status 0xFF
        let eof_page = chunks.len() as u16;
        u0.write_all(&build_uart0_ota_eof_packet(eof_page)).unwrap();
        u0.flush().unwrap();
        let eof_ack = read_exact_or_timeout(&mut u0, 4, Duration::from_millis(300));
        let hi = (eof_page >> 8) as u8;
        let lo = (eof_page & 0xFF) as u8;
        assert_eq!(eof_ack, vec![hi, lo, 0xFF, 0xFF ^ lo]);

        // 7. CMD_LEAVE_PROGMODE_ISP sur UART0 -> reboot applicatif visible sur UART1
        u0.write_all(&sim_stk(3, &[CMD_LEAVE_PROGMODE_ISP, 0x01, 0x01]))
            .unwrap();
        u0.flush().unwrap();
        let leave_rx = read_exact_or_timeout(&mut u0, 8, Duration::from_millis(300));
        assert!(leave_rx.starts_with(&[0x1B, 0x03, 0x00, 0x01, 0x0E, 0x11, 0x00, 0x05 ^ 0x03]));
        drop(u0);

        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::ApplicationRunning
        );

        let mut u1_session = SerialSession::open(&sim.uart1_port).unwrap();
        let info = u1_session.probe_board_info().unwrap();
        assert_eq!(info.software_version.as_deref(), Some("V00.11.91"));
        assert!(
            info.about
                .as_deref()
                .is_some_and(|a| a.contains("Custom FW patch V00.11.91"))
        );
    }

    #[test]
    fn e2e_uart0_ota_mains_loss_erases_flash_and_recovers_to_bootloader() {
        let sim = spawn_sim("V01.19.02", false, true, LifecycleTiming::fast_for_tests());
        sim.worker.force_enter_bootloader();

        let uart0_path = sim.uart0_port.clone().expect("UART0 PTY enabled");
        let mut u0 = open_raw(&uart0_path, 400);

        u0.write_all(&sim_stk(1, &[CMD_PROGRAM_FLASH_ISP, 0, 0, 0]))
            .unwrap();
        u0.flush().unwrap();
        let start_ack = read_exact_or_timeout(&mut u0, 8, Duration::from_millis(300));
        assert_eq!(
            start_ack,
            vec![0x1B, 0x01, 0x00, 0x02, 0x0E, 0x13, 0x00, 0x05]
        );

        let pkt0 = build_uart0_ota_packet(0, &[0x5Au8; 256]);
        u0.write_all(&pkt0).unwrap();
        u0.flush().unwrap();
        let ack0 = read_exact_or_timeout(&mut u0, 4, Duration::from_millis(300));
        assert_eq!(ack0, vec![0x00, 0x00, 0x00, 0x00]);

        // Coupure secteur 230V (PC7 == 0) pendant le flash OTA
        sim.worker.set_mains_present(false);
        let mains_ack = read_exact_or_timeout(&mut u0, 4, Duration::from_millis(300));
        assert_eq!(mains_ack, vec![0x00, 0x01, 0x04, 0x05]);

        // Flash applicative integralement effacee (0xFF)
        {
            let guard = sim.worker.board.lock().unwrap();
            assert!(!guard.memory.has_valid_reset_vector());
            assert!(SimMemory::trimmed_app_bytes(&guard.memory).is_empty());
        }

        // Retour secteur -> la carte sort et glisse de nouveau en bootloader (Flash vierge)
        sim.worker.set_mains_present(true);
        std::thread::sleep(Duration::from_millis(40));
        assert_eq!(
            sim.worker.snapshot().phase,
            BoardPhaseKind::BootloaderActive
        );
    }
}
