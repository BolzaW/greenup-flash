# Third-Party Licenses

`greenup-flash` is licensed under the [MIT License](LICENSE).  
This project uses the following third-party open-source components and tools:

---

## 1. Rust Dependencies (`Cargo.toml` / `Cargo.lock`)

Direct dependencies compiled into the `greenup-flash` binary:

| Crate | License | Repository |
| :--- | :--- | :--- |
| `anyhow` | `MIT OR Apache-2.0` | https://github.com/dtolnay/anyhow |
| `bzip2-rs` | `MIT OR Apache-2.0` | https://github.com/paolobarbolini/bzip2-rs |
| `chrono` | `MIT OR Apache-2.0` | https://github.com/chronotope/chrono |
| `clap` | `MIT OR Apache-2.0` | https://github.com/clap-rs/clap |
| `dialoguer` | `MIT` | https://github.com/console-rs/dialoguer |
| `greenup-driver` | `MIT` *(BolzaW)* | https://github.com/BolzaW/greenup-link |
| `greenup-protocol` | `MIT` *(BolzaW)* | https://github.com/BolzaW/greenup-link |
| `hex` | `MIT OR Apache-2.0` | https://github.com/KokaKiwi/rust-hex |
| `ihex` | `MIT OR Apache-2.0` | https://github.com/martinmroz/ihex |
| `indicatif` | `MIT` | https://github.com/console-rs/indicatif |
| `serde` | `MIT OR Apache-2.0` | https://github.com/serde-rs/serde |
| `serde_json` | `MIT OR Apache-2.0` | https://github.com/serde-rs/json |
| `serialport` | `MPL-2.0` | https://github.com/serialport/serialport-rs |
| `sha2` | `MIT OR Apache-2.0` | https://github.com/RustCrypto/hashes |
| `thiserror` | `MIT OR Apache-2.0` | https://github.com/dtolnay/thiserror |
| `tokio` | `MIT` | https://github.com/tokio-rs/tokio |

All transitive Rust dependencies in `Cargo.lock` are licensed under permissive licenses (`MIT`, `Apache-2.0`, `BSD-2-Clause`, `Zlib`, `Unlicense`, `Unicode-3.0`), with the exception of `serialport` (`MPL-2.0`, unmodified).

---

## 2. External Tools Bundled in Releases

### `avrdude`
- **License:** `GPL-2.0-or-later`
- **Source:** https://github.com/avrdudes/avrdude
- **Usage:** Invoked strictly as an external CLI subprocess (`avrdude` / `avrdude.exe`), not linked into `greenup-flash`.
- **Distribution:** Prebuilt Windows release archives bundle `avrdude.exe`, `avrdude.conf`, and its license text (`LICENSE.avrdude.txt`). On Linux/macOS, `avrdude` is installed separately by the user via the system package manager.

---

## 3. Custom Firmware SDK (`custom_firmware/`)

The optional developer build pipeline under `custom_firmware/` uses:
- **Python standard library** (`Python >= 3.10`, PSF License — no third-party `pip` dependencies).
- **`avr-gcc` / `libgcc`:** `GPL-3.0-or-later WITH GCC-exception-3.1` (GCC Runtime Library Exception).
- **`avr-libc`:** `BSD-3-Clause` (modified BSD).
