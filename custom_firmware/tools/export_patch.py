#!/usr/bin/env python3
"""
export_patch.py - Exporte un manifeste JSON différentiel autonome (zero octet proprietaire)
et verifie sa reconstruction octet pour octet.
"""

import argparse
import json
import os
import sys

if sys.platform == "win32":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    except Exception:
        pass

from ihex import load_patch_spec, read_intel_hex, resolve_ref_hex, sha256_hex


def extract_diff_segments(ref_bin: bytes, tgt_bin: bytes) -> list[dict]:
    """Compute minimal contiguous differing segments between ref_bin and tgt_bin."""
    segments = []
    n_ref = len(ref_bin)
    n_tgt = len(tgt_bin)
    i = 0
    while i < n_tgt:
        if i >= n_ref or ref_bin[i] != tgt_bin[i]:
            start = i
            while i < n_tgt and (i >= n_ref or ref_bin[i] != tgt_bin[i]):
                i += 1
            chunk = bytes(tgt_bin[start:i])
            segments.append(
                {
                    "offset": start,
                    "offset_hex": f"0x{start:05X}",
                    "length": len(chunk),
                    "data_hex": chunk.hex(),
                }
            )
        else:
            i += 1
    return segments


def verify_patch(ref_bin: bytes, tgt_bin: bytes, manifest: dict) -> None:
    """Re-apply manifest onto ref_bin in memory and verify exact SHA-256 and byte identity."""
    if sha256_hex(ref_bin) != manifest["source_sha256"]:
        raise AssertionError("SHA-256 source incoherent dans le manifeste")

    reconstructed = bytearray(ref_bin)
    target_size = manifest["target_size"]
    if len(reconstructed) < target_size:
        reconstructed.extend(b"\xFF" * (target_size - len(reconstructed)))
    elif len(reconstructed) > target_size:
        reconstructed = reconstructed[:target_size]

    for seg in manifest["segments"]:
        offset = seg["offset"]
        data = bytes.fromhex(seg["data_hex"])
        if len(data) != seg["length"]:
            raise AssertionError(f"Longueur invalide au segment {seg['offset_hex']}")
        reconstructed[offset : offset + len(data)] = data

    rec_sha = sha256_hex(bytes(reconstructed))
    if rec_sha != manifest["target_sha256"]:
        raise AssertionError(f"Echec reconstruction SHA-256: {rec_sha} != {manifest['target_sha256']}")
    if bytes(reconstructed) != bytes(tgt_bin):
        raise AssertionError("Le binaire reconstruit differe de tgt_bin !")


def export_manifest(ref_hex: str, tgt_hex: str, out_json: str, expected_ver: str | None = None) -> dict:
    """Generate, write, reload and verify JSON patch manifest."""
    ref_bin = read_intel_hex(ref_hex)
    tgt_bin = read_intel_hex(tgt_hex)

    src_ver = ref_bin[0x237DC:0x237E2].decode("ascii", errors="replace")
    tgt_ver = tgt_bin[0x237DC:0x237E2].decode("ascii", errors="replace")
    if expected_ver and tgt_ver != expected_ver:
        raise AssertionError(f"Version cible inattendue: {tgt_ver} != {expected_ver}")

    segments = extract_diff_segments(ref_bin, tgt_bin)
    manifest = {
        "format_version": 1,
        "mcu": "atmega2560",
        "source_version": src_ver,
        "source_size": len(ref_bin),
        "source_sha256": sha256_hex(ref_bin),
        "target_version": tgt_ver,
        "target_size": len(tgt_bin),
        "target_sha256": sha256_hex(tgt_bin),
        "segment_count": len(segments),
        "segments": segments,
    }

    os.makedirs(os.path.dirname(os.path.abspath(out_json)), exist_ok=True)
    with open(out_json, "w", encoding="utf-8", newline="\n") as f:
        json.dump(manifest, f, indent=2)
        f.write("\n")

    with open(out_json, "r", encoding="utf-8") as f:
        loaded = json.load(f)
    verify_patch(ref_bin, tgt_bin, loaded)

    total_patch_bytes = sum(s["length"] for s in loaded["segments"])
    print(f"[+] Patch JSON exporte : {out_json}")
    print(f"    - Source   : V{src_ver} ({loaded['source_size']} octets, SHA-256 {loaded['source_sha256']})")
    print(f"    - Cible    : V{tgt_ver} ({loaded['target_size']} octets, SHA-256 {loaded['target_sha256']})")
    print(f"    - Segments : {loaded['segment_count']} ({total_patch_bytes} octets modifies/ajoutes)")
    print("[+] Verification reconstruction bit-for-bit : PASS (100% identique)")
    return loaded


def main() -> int:
    parser = argparse.ArgumentParser(description="Exporte et verifie le manifeste JSON de patch custom")
    parser.add_argument("--patch", default="v01_19_02_to_v00_11_90", help="Nom du patch dans custom_firmware/patches/")
    parser.add_argument("--ref", default=None, help="Chemin du .hex officiel")
    parser.add_argument("--tgt", default=None, help="Chemin du .hex compile")
    parser.add_argument("--out", default=None, help="Chemin du JSON de sortie")
    args = parser.parse_args()

    spec, paths = load_patch_spec(args.patch)
    ref_hex = resolve_ref_hex(spec, paths, args.ref)
    tgt_hex = args.tgt or os.path.join(paths["build_dir"], f"firmware_v{spec['target']['version']}.hex")
    out_json = args.out or os.path.join(paths["build_dir"], f"patch_{spec['name']}.json")

    export_manifest(ref_hex, tgt_hex, out_json, expected_ver=spec["target"]["version"])
    return 0


if __name__ == "__main__":
    sys.exit(main())
