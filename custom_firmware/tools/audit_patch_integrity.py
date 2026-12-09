#!/usr/bin/env python3
"""
audit_patch_integrity.py - Audit chirurgical pilotee par patch.json.
Verifie automatiquement que toutes les zones non-patchees du firmware officiel sont
100% identiques octet pour octet et que chaque hook / slot / version est conforme.
"""

import argparse
import os
import sys

if sys.platform == "win32":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    except Exception:
        pass

from ihex import load_patch_spec, parse_hex_addr, read_intel_hex, resolve_ref_hex, sha256_hex


def compute_untouched_zones(source_size: int, spec: dict) -> list[tuple[str, int, int]]:
    """Compute exact complement intervals in [0 .. source_size] outside slots, hooks, and byte_patches."""
    modified: list[tuple[int, int, str]] = []
    for s in spec.get("layout", {}).get("slots", []):
        modified.append((parse_hex_addr(s["start"]), parse_hex_addr(s["end"]), f"slot:{s['name']}"))
    for h in spec.get("hooks", []):
        a = parse_hex_addr(h["address"])
        modified.append((a, a + int(h["length"]), h["name"]))
    for bp in spec.get("byte_patches", []):
        a = parse_hex_addr(bp["address"])
        n = len(bp["ascii"]) if "ascii" in bp else len(bytes.fromhex(bp["hex"]))
        modified.append((a, a + n, bp["name"]))

    modified.sort(key=lambda x: (x[0], x[1]))
    untouched: list[tuple[str, int, int]] = []
    cursor = 0
    for idx, (s, e, _) in enumerate(modified):
        if s > cursor:
            untouched.append((f"Zone {len(untouched):02d} [0x{cursor:05X} - 0x{s:05X}]", cursor, s))
        cursor = max(cursor, e)
    if cursor < source_size:
        untouched.append((f"Zone {len(untouched):02d} [0x{cursor:05X} - 0x{source_size:05X}]", cursor, source_size))
    return untouched


def verify_hook(tgt_bin: bytes, hook: dict) -> tuple[bool, str]:
    """Verify exact opcodes/prefix/tail of an injected hook."""
    addr = parse_hex_addr(hook["address"])
    length = int(hook["length"])
    raw = tgt_bin[addr : addr + length]
    v = hook.get("verify", {})
    ok = len(raw) == length

    prefix = v.get("prefix_hex")
    if prefix:
        pb = bytes.fromhex(prefix)
        ok = ok and raw.startswith(pb)

    opcode = v.get("opcode")
    if opcode:
        off = int(v.get("call_offset", 0))
        if off + 2 > len(raw):
            ok = False
        elif opcode == "call":
            ok = ok and ((raw[off] & 0xFE) == 0x0E and raw[off + 1] == 0x94)
        elif opcode == "jmp":
            ok = ok and ((raw[off] & 0xFE) == 0x0C and raw[off + 1] == 0x94)

    tail = v.get("tail_hex")
    if tail:
        tb = bytes.fromhex(tail)
        ok = ok and raw.endswith(tb)

    return ok, raw.hex()


def run_audit(patch_name: str, ref_hex: str | None = None, tgt_hex: str | None = None) -> bool:
    """Run full binary integrity audit against patch.json and return True on pass."""
    spec, paths = load_patch_spec(patch_name)
    ref_path = resolve_ref_hex(spec, paths, ref_hex)
    tgt_path = tgt_hex or os.path.join(
        paths["build_dir"], f"firmware_v{spec['target']['version']}.hex"
    )

    ref_bin = read_intel_hex(ref_path)
    tgt_bin = read_intel_hex(tgt_path)
    ref_sha = sha256_hex(ref_bin)
    tgt_sha = sha256_hex(tgt_bin)

    print("=" * 70)
    print(f"  AUDIT D'INTEGRITE CHIRURGICALE ({spec['name']})")
    print("=" * 70)
    print(f"[*] Reference : {ref_path}")
    print(f"    - Taille  : {len(ref_bin)} octets (0x{len(ref_bin):05X})")
    print(f"    - SHA-256 : {ref_sha}")
    print(f"[*] Cible     : {tgt_path}")
    print(f"    - Taille  : {len(tgt_bin)} octets (0x{len(tgt_bin):05X})")
    print(f"    - SHA-256 : {tgt_sha}")

    if len(ref_bin) != int(spec["source"]["size"]) or ref_sha != spec["source"]["sha256"].lower():
        print("[!] FAIL : Reference ne correspond pas a patch.json !")
        return False
    if len(tgt_bin) < len(ref_bin):
        print("[!] FAIL : Taille cible inferieure a la reference !")
        return False

    zones = compute_untouched_zones(len(ref_bin), spec)
    print("\n" + "-" * 70)
    print("  1. CONTROLE DES ZONES HORS-PATCH (ORIGINAL LEGRAND INTACT)")
    print("-" * 70)
    all_zones_ok = True
    intact_bytes = 0
    for label, start, end in zones:
        ok = (ref_bin[start:end] == tgt_bin[start:end])
        all_zones_ok = all_zones_ok and ok
        intact_bytes += (end - start)
        print(f"  {label} ({end - start:6d} B) : {'[PASS] 100.00% IDENTIQUE' if ok else '[FAIL]'}")
    print(f"  Total hors-patch certifie : {intact_bytes} / {len(ref_bin)} octets ({intact_bytes / len(ref_bin) * 100:.2f} %)")

    print("\n" + "-" * 70)
    print("  2. CONTROLE DES HOOKS, SLOTS & PATCHS")
    print("-" * 70)
    hooks_ok = True
    for h in spec.get("hooks", []):
        hok, hex_str = verify_hook(tgt_bin, h)
        hooks_ok = hooks_ok and hok
        a = parse_hex_addr(h["address"])
        print(f"  - {h['name']:24s} [0x{a:05X}..0x{a + int(h['length']):05X}] : {'[PASS]' if hok else '[FAIL]'} ({hex_str})")

    for s in spec.get("layout", {}).get("slots", []):
        s_start = parse_hex_addr(s["start"])
        s_end = parse_hex_addr(s["end"])
        print(f"  - Slot {s['name']:19s} [0x{s_start:05X}..0x{s_end:05X}] : {s_end - s_start} octets")

    patches_ok = True
    for bp in spec.get("byte_patches", []):
        addr = parse_hex_addr(bp["address"])
        exp = bp["ascii"].encode("ascii") if "ascii" in bp else bytes.fromhex(bp["hex"])
        act = tgt_bin[addr : addr + len(exp)]
        bok = (act == exp)
        patches_ok = patches_ok and bok
        print(f"  - {bp['name']:24s} [0x{addr:05X}..0x{addr + len(exp):05X}] : {'[PASS]' if bok else '[FAIL]'} ({act!r})")

    custom_start = parse_hex_addr(spec["layout"]["custom_text_start"])
    max_flash = parse_hex_addr(spec["target"]["max_flash_end"])
    bounds_ok = len(tgt_bin) > custom_start and len(tgt_bin) <= max_flash
    print(
        f"  - Section .custom_text     [0x{custom_start:05X}..0x{len(tgt_bin):05X}] : "
        f"{'[PASS]' if bounds_ok else '[FAIL]'} ({len(tgt_bin) - custom_start} octets, plafond 0x{max_flash:05X})"
    )

    exp_sha = spec["target"].get("expected_sha256")
    repro_ok = True
    if exp_sha:
        repro_ok = (tgt_sha == exp_sha.lower())
        print(f"  - Reproductibilite SHA-256 : {'[PASS] BIT-FOR-BIT' if repro_ok else '[WARN/MISMATCH]'} ({tgt_sha})")

    success = all_zones_ok and hooks_ok and patches_ok and bounds_ok and repro_ok
    print("\n" + "=" * 70)
    print(f"  RESULTAT DE L'AUDIT : {'100% VALIDE ET SECURISE' if success else 'ECHEC'}")
    print("=" * 70)
    return success


def main() -> int:
    parser = argparse.ArgumentParser(description="Audit patched firmware integrity against patch.json")
    parser.add_argument("--patch", default="v01_19_02_to_v00_11_90", help="Patch name under custom_firmware/patches/")
    parser.add_argument("--ref", default=None, help="Path to reference official Intel HEX")
    parser.add_argument("--tgt", default=None, help="Path to built target Intel HEX")
    args = parser.parse_args()
    return 0 if run_audit(args.patch, args.ref, args.tgt) else 1


if __name__ == "__main__":
    sys.exit(main())
