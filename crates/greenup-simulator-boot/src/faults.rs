use std::time::Duration;

/// Configuration d'injection de pannes pour tester la robustesse de `greenup-flash` et des outils OTA.
#[derive(Debug, Clone, Default)]
pub struct FaultConfig {
    /// Force `UpdateAuth:` à répondre `UpdateCodeNOK` même pour un code valide.
    pub reject_update_auth: bool,
    /// Ignore l'octet `0x1B` (ESC) même lorsque `UpdateAuth:` a réussi.
    pub ignore_esc_reboot: bool,
    /// Rend le bootloader muet face aux trames STK500v2.
    pub bootloader_silent: bool,
    /// Corrompt un octet lors de l'écriture Flash (`CMD_PROGRAM_FLASH_ISP`) pour faire échouer la vérification.
    pub corrupt_flash_write: bool,
    /// Force l'expiration immédiate du timeout OTA `UART0` (`status = 0x03` + effacement Flash).
    pub force_ota_timeout: bool,
    /// Surcharge optionnelle de la durée du Watchdog (`WDTO_8S`), par ex. pour simuler un dépassement de délai.
    pub wdt_duration_override: Option<Duration>,
    /// Ignore le saut bootloader via registre BLE 35 sur `UART0`.
    pub uart0_refuse_jmp: bool,
}
