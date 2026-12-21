use std::time::Duration;

/// Fault-injection configuration to test the robustness of `greenup-flash` and OTA tools.
#[derive(Debug, Clone, Default)]
pub struct FaultConfig {
    /// Forces `UpdateAuth:` to answer `UpdateCodeNOK` even for a valid code.
    pub reject_update_auth: bool,
    /// Ignores the `0x1B` (ESC) byte even when `UpdateAuth:` succeeded.
    pub ignore_esc_reboot: bool,
    /// Makes the bootloader silent in response to STK500v2 frames.
    pub bootloader_silent: bool,
    /// Corrupts one byte during Flash writes (`CMD_PROGRAM_FLASH_ISP`) to make verification fail.
    pub corrupt_flash_write: bool,
    /// Forces immediate expiry of the `UART0` OTA timeout (`status = 0x03` + Flash erase).
    pub force_ota_timeout: bool,
    /// Optional override of the Watchdog duration (`WDTO_8S`), e.g. to simulate a timeout overrun.
    pub wdt_duration_override: Option<Duration>,
    /// Ignores the bootloader jump via BLE register 35 on `UART0`.
    pub uart0_refuse_jmp: bool,
}
