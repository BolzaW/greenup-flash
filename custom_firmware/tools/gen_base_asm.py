#!/usr/bin/env python3
"""
gen_base_asm.py - Genere un fichier assembleur ephemere base_firmware.S dans build/
a partir d'un firmware officiel Intel HEX et d'un manifeste declaratif patch.json.

Aucun octet proprietaire ni fichier .S n'est versionne dans Git.
"""

import argparse
import os
import sys

from ihex import (
    load_patch_spec,
    parse_hex_addr,
    read_intel_hex,
    resolve_ref_hex,
    sha256_hex,
)


def emit_chunk_with_hooks(
    lines: list[str],
    buf: bytearray,
    base_addr: int,
    hooks_by_addr: dict[int, tuple[int, list[str], str]],
) -> None:
    """Emit raw .byte lines interrupted by declarative assembly hooks."""
    i = 0
    n = len(buf)
    while i < n:
        abs_addr = base_addr + i
        if abs_addr in hooks_by_addr:
            length, insns, name = hooks_by_addr[abs_addr]
            if i + length > n:
                raise ValueError(
                    f"Hook '{name}' a 0x{abs_addr:05X} ({length} B) depasse la fin du chunk (0x{base_addr + n:05X})"
                )
            lines.append(f"    /* {name} (0x{abs_addr:05X}..0x{abs_addr + length:05X}) */")
            for op in insns:
                lines.append(f"    {op}")
            i += length
        else:
            next_hook = n
            for ha in hooks_by_addr:
                if abs_addr < ha < base_addr + n:
                    next_hook = min(next_hook, ha - base_addr)
            chunk_end = min(i + 16, next_hook)
            hex_bytes = ", ".join(f"0x{b:02x}" for b in buf[i:chunk_end])
            lines.append(f"    .byte {hex_bytes}")
            i = chunk_end


def generate_base_asm(patch_name: str, ref_override: str | None = None, out_path: str | None = None) -> str:
    """Generate build/<patch>/base_firmware.S and return its path."""
    spec, paths = load_patch_spec(patch_name)
    ref_hex = resolve_ref_hex(spec, paths, ref_override)
    ref_bin = bytearray(read_intel_hex(ref_hex))

    expected_size = int(spec["source"]["size"])
    expected_sha = spec["source"]["sha256"].lower()
    if len(ref_bin) != expected_size:
        raise ValueError(
            f"Taille source invalide: {len(ref_bin)} octets (attendu {expected_size})"
        )
    actual_sha = sha256_hex(bytes(ref_bin))
    if actual_sha != expected_sha:
        raise ValueError(
            f"SHA-256 source non reconnu: {actual_sha} != {expected_sha}"
        )

    # Apply declarative raw byte patches (e.g. version string) in memory
    for bp in spec.get("byte_patches", []):
        addr = parse_hex_addr(bp["address"])
        if "ascii" in bp:
            payload = bp["ascii"].encode("ascii")
        elif "hex" in bp:
            payload = bytes.fromhex(bp["hex"])
        else:
            raise ValueError(f"byte_patch '{bp['name']}' sans champ 'ascii' ni 'hex'")
        ref_bin[addr : addr + len(payload)] = payload

    # Map declarative hooks
    hooks_by_addr: dict[int, tuple[int, list[str], str]] = {}
    for h in spec.get("hooks", []):
        addr = parse_hex_addr(h["address"])
        hooks_by_addr[addr] = (int(h["length"]), list(h["instructions"]), h["name"])

    layout = spec["layout"]
    text_end = parse_hex_addr(layout["text_end"])
    data_start = parse_hex_addr(layout["data_start"])
    data_end = parse_hex_addr(layout["data_end"])
    bss_size = int(layout.get("bss_size", 0))
    slots = sorted(
        [(parse_hex_addr(s["start"]), parse_hex_addr(s["end"]), s["name"]) for s in layout.get("slots", [])]
    )

    lines: list[str] = [
        f"/* Auto-generated ephemeral base assembly for {spec['name']} (DO NOT COMMIT) */",
        f"/* Source: V{spec['source']['version']} ({len(ref_bin)} bytes, SHA-256 {actual_sha}) */",
        "",
    ]

    for sym_name, sym_addr in spec.get("stock_symbols", {}).items():
        addr_val = parse_hex_addr(sym_addr)
        lines.append(f".global {sym_name}")
        lines.append(f".equ {sym_name}, 0x{addr_val:05X}")
    lines.append("")

    if not slots:
        lines.append('.section .base_pre_tic, "ax", @progbits')
        emit_chunk_with_hooks(lines, ref_bin[0:text_end], 0, hooks_by_addr)
        lines.append('.section .base_post_tic, "ax", @progbits')
    elif len(slots) == 1:
        s_start, s_end, _ = slots[0]
        lines.append('.section .base_pre_tic, "ax", @progbits')
        emit_chunk_with_hooks(lines, ref_bin[0:s_start], 0, hooks_by_addr)
        lines.append("")
        lines.append('.section .base_post_tic, "ax", @progbits')
        emit_chunk_with_hooks(lines, ref_bin[s_end:text_end], s_end, hooks_by_addr)
    else:
        raise ValueError("Plus d'un slot necessite une section dediee dans avr6_custom.xn")

    lines.append("")
    lines.append('.section .base_data, "aw", @progbits')
    emit_chunk_with_hooks(lines, ref_bin[data_start:data_end], data_start, hooks_by_addr)

    if bss_size > 0:
        lines.append("")
        lines.append(".section .bss")
        lines.append(f"    .zero {bss_size}")

    os.makedirs(paths["build_dir"], exist_ok=True)
    target_out = out_path or os.path.join(paths["build_dir"], "base_firmware.S")
    with open(target_out, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(lines) + "\n")
    return target_out


def main() -> int:
    parser = argparse.ArgumentParser(description="Generate ephemeral base_firmware.S from official .hex")
    parser.add_argument("--patch", default="v01_19_02_to_v00_11_90", help="Patch folder name under custom_firmware/patches/")
    parser.add_argument("--ref", default=None, help="Path to official Legrand Intel HEX")
    parser.add_argument("--out", default=None, help="Output .S path (default: build/<patch>/base_firmware.S)")
    args = parser.parse_args()

    out = generate_base_asm(args.patch, args.ref, args.out)
    print(f"[+] Assembleur ephemere genere : {out}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
