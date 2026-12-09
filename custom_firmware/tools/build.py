#!/usr/bin/env python3
"""
build.py - Pipeline reproductible de compilation et d'audit pour firmwares custom ATmega2560.
Compile directement avec avr-g++ / avr-gcc (-nostartfiles, sans arduino-cli ni .S versionne).
"""

import argparse
import glob
import os
import shutil
import subprocess
import sys

if sys.platform == "win32":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    except Exception:
        pass

from audit_patch_integrity import run_audit
from export_patch import export_manifest
from gen_base_asm import generate_base_asm
from ihex import load_patch_spec, read_intel_hex, resolve_ref_hex, sha256_hex


def find_avr_toolchain() -> dict[str, str]:
    """Locate avr-g++, avr-gcc, avr-objcopy, avr-size across PATH or Arduino15."""
    search_dirs: list[str] = []
    env_bin = os.environ.get("AVR_GCC_BIN")
    if env_bin:
        search_dirs.append(env_bin)

    if sys.platform == "win32":
        local_app = os.environ.get("LOCALAPPDATA", "")
        if local_app:
            pattern = os.path.join(
                local_app, "Arduino15", "packages", "arduino", "tools", "avr-gcc", "*", "bin"
            )
            search_dirs.extend(sorted(glob.glob(pattern), reverse=True))
    else:
        home = os.path.expanduser("~")
        pattern = os.path.join(
            home, ".arduino15", "packages", "arduino", "tools", "avr-gcc", "*", "bin"
        )
        search_dirs.extend(sorted(glob.glob(pattern), reverse=True))

    exe_suffix = ".exe" if os.name == "nt" else ""
    tools = ["avr-g++", "avr-gcc", "avr-objcopy", "avr-size"]

    resolved: dict[str, str] = {}
    for d in search_dirs:
        if all(os.path.exists(os.path.join(d, t + exe_suffix)) for t in tools):
            for t in tools:
                resolved[t] = os.path.join(d, t + exe_suffix)
            return resolved

    for t in tools:
        found = shutil.which(t)
        if not found:
            raise FileNotFoundError(
                f"Outil '{t}' introuvable. Installez avr-gcc (arduino:avr@1.8.3) ou definissez AVR_GCC_BIN."
            )
        resolved[t] = found
    return resolved


def main() -> int:
    parser = argparse.ArgumentParser(description="Build & Audit Custom Green'up Firmware (ATmega2560)")
    parser.add_argument("--patch", default="v01_19_02_to_v00_11_90", help="Nom du patch dans custom_firmware/patches/")
    parser.add_argument("--ref", default=None, help="Chemin du .hex officiel de reference")
    parser.add_argument("--no-audit", action="store_true", help="Ne pas lancer l'audit d'integrite apres build")
    parser.add_argument("--export", default=None, help="Chemin du manifeste JSON a exporter apres audit")
    args = parser.parse_args()

    spec, paths = load_patch_spec(args.patch)
    ref_hex = resolve_ref_hex(spec, paths, args.ref)
    toolchain = find_avr_toolchain()

    build_dir = paths["build_dir"]
    patch_dir = paths["patch_dir"]
    os.makedirs(build_dir, exist_ok=True)

    print("=" * 68)
    print(f"  CUSTOM FIRMWARE BUILD : {spec['name']} ({spec['mcu'].upper()})")
    print("=" * 68)
    print(f"[*] Compilateur : {toolchain['avr-g++']}")
    print(f"[*] Reference   : {ref_hex}")
    print(f"[*] Sortie      : {build_dir}")

    # 1. Generation ephemere de base_firmware.S dans build/
    print("\n[*] Generation de base_firmware.S ephemere...")
    base_asm = generate_base_asm(args.patch, ref_hex)

    # 2. Compilation des sources C/C++ (flags identiques arduino:avr@1.8.3 + LTO)
    mcu = spec["mcu"]
    f_cpu = int(spec.get("f_cpu", 16000000))
    src_inc = os.path.join(patch_dir, "src")
    cxx_flags = [
        "-c", "-g", "-Os", "-w",
        "-std=gnu++11", "-fpermissive", "-fno-exceptions",
        "-ffunction-sections", "-fdata-sections", "-fno-threadsafe-statics",
        "-Wno-error=narrowing", "-flto",
        f"-mmcu={mcu}", f"-DF_CPU={f_cpu}L",
        "-DARDUINO=10813", "-DARDUINO_AVR_MEGA2560", "-DARDUINO_ARCH_AVR",
        f"-I{src_inc}",
    ]

    obj_files: list[str] = []
    print("[*] Compilation des sources C++...")
    for rel_src in spec["sources"]:
        src_path = os.path.join(patch_dir, rel_src)
        obj_name = os.path.basename(rel_src) + ".o"
        obj_path = os.path.join(build_dir, obj_name)
        subprocess.run([toolchain["avr-g++"]] + cxx_flags + [src_path, "-o", obj_path], check=True)
        obj_files.append(obj_path)

    base_obj = os.path.join(build_dir, "base_firmware.S.o")
    subprocess.run(
        [toolchain["avr-gcc"], "-c", "-g", "-x", "assembler-with-cpp", f"-mmcu={mcu}", base_asm, "-o", base_obj],
        check=True,
    )
    obj_files.append(base_obj)

    # 3. Edition de liens avec avr6_custom.xn
    ld_script = os.path.join(patch_dir, spec["layout"]["linker_script"])
    elf_path = os.path.join(build_dir, f"firmware_v{spec['target']['version']}.elf")
    hex_path = os.path.join(build_dir, f"firmware_v{spec['target']['version']}.hex")

    ld_cmd = [
        toolchain["avr-gcc"],
        "-w", "-Os", "-g", "-flto", "-fuse-linker-plugin", "-Wl,--gc-sections",
        f"-mmcu={mcu}", "-nostartfiles",
        "-T", ld_script,
    ]
    for sym in spec.get("linker_undefined_symbols", []):
        ld_cmd.append(f"-Wl,-u,{sym}")
    ld_cmd.extend(obj_files)
    ld_cmd.extend(["-o", elf_path, "-lm"])

    print("[*] Edition des liens (LTO + linker script chirurgical)...")
    subprocess.run(ld_cmd, check=True)

    subprocess.run(
        [toolchain["avr-objcopy"], "-O", "ihex", "-R", ".eeprom", elf_path, hex_path],
        check=True,
    )

    tgt_bin = read_intel_hex(hex_path)
    tgt_sha = sha256_hex(tgt_bin)
    print(f"[+] Binaire genere : {hex_path} ({len(tgt_bin)} octets, SHA-256 {tgt_sha})")

    size_res = subprocess.run(
        [toolchain["avr-size"], "-C", f"--mcu={mcu}", elf_path],
        text=True, capture_output=True,
    )
    if size_res.returncode == 0:
        print("\n[*] Empreinte memoire (avr-size) :")
        for line in size_res.stdout.splitlines():
            if line.strip():
                print(f"    {line}")

    if not args.no_audit:
        print()
        ok = run_audit(args.patch, ref_hex, hex_path)
        if not ok:
            return 1

    if args.export:
        print()
        export_manifest(ref_hex, hex_path, args.export, expected_ver=spec["target"]["version"])

    return 0


if __name__ == "__main__":
    sys.exit(main())
