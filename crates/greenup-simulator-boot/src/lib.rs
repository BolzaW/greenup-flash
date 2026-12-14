pub mod app_uart;
pub mod faults;
pub mod lifecycle;
pub mod memory;
pub mod pty;
pub mod stk500v2;
pub mod worker;

pub use app_uart::{BoardIdentity, FirmwareProfile, compute_update_auth_28};
pub use faults::FaultConfig;
pub use lifecycle::{BoardPhaseKind, LifecycleTiming, SimBoard, SimBoardConfig};
pub use memory::{
    APP_FLASH_LIMIT, ATMEGA2560_SIGNATURE, BOOTLOADER_OFFSET, FLASH_SIZE, SimMemory, sha256_hex,
};
pub use pty::PtyPair;
pub use stk500v2::{
    BootLeds, BootPort, BootTiming, BootloaderEngine, build_stk500v2_frame,
    build_uart0_ota_eof_packet, build_uart0_ota_packet, parse_stk500v2_frame,
};
pub use worker::{SimBoardSnapshot, SimBoardWorker};
