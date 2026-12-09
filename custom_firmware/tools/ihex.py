#!/usr/bin/env python3
"""
Shared helpers for Intel HEX decoding, patch specification loading, and SHA-256 checks.
"""

import hashlib
import json
import os
from typing import Any

ATMEGA2560_BOOTLOADER_OFFSET = 0x3E000


def parse_hex_addr(value: int | str) -> int:
    """Parse an integer or '0x...' string address."""
    if isinstance(value, int):
        return value
    return int(str(value), 0)


def sha256_hex(data: bytes) -> str:
    """Compute lowercase hexadecimal SHA-256 digest."""
    return hashlib.sha256(data).hexdigest()


def read_intel_hex(path: str, max_addr: int | None = None, trim_ff: bool = False) -> bytes:
    """Decode an Intel HEX file into a linear byte buffer padded with 0xFF."""
    mem: dict[int, int] = {}
    base = 0
    with open(path, "r", encoding="latin-1") as f:
        for line in f:
            line = line.strip()
            if not line.startswith(":"):
                continue
            raw = bytes.fromhex(line[1:])
            n = raw[0]
            addr = (raw[1] << 8) | raw[2]
            typ = raw[3]
            data = raw[4 : 4 + n]
            if typ == 0:
                for i, b in enumerate(data):
                    abs_addr = base + addr + i
                    if max_addr is None or abs_addr < max_addr:
                        mem[abs_addr] = b
            elif typ == 2:
                base = ((data[0] << 8) | data[1]) << 4
            elif typ == 4:
                base = ((data[0] << 8) | data[1]) << 16
            elif typ == 1:
                break

    if not mem:
        raise ValueError(f"Aucune donnee binaire trouvee dans {path}")

    top = max(mem.keys()) + 1
    if max_addr is not None:
        top = min(top, max_addr)
    buf = bytearray(b"\xFF" * top)
    for a, b in mem.items():
        if a < top:
            buf[a] = b

    if trim_ff:
        while buf and buf[-1] == 0xFF:
            buf.pop()
    return bytes(buf)


def get_paths(patch_name: str = "v01_19_02_to_v00_11_90") -> dict[str, str]:
    """Return canonical directories for custom_firmware tools."""
    tools_dir = os.path.dirname(os.path.abspath(__file__))
    custom_dir = os.path.dirname(tools_dir)
    repo_root = os.path.dirname(custom_dir)
    patch_dir = os.path.join(custom_dir, "patches", patch_name)
    build_dir = os.path.join(custom_dir, "build", patch_name)
    return {
        "tools_dir": tools_dir,
        "custom_dir": custom_dir,
        "repo_root": repo_root,
        "patch_dir": patch_dir,
        "build_dir": build_dir,
        "spec_path": os.path.join(patch_dir, "patch.json"),
    }


def load_patch_spec(patch_name: str = "v01_19_02_to_v00_11_90") -> tuple[dict[str, Any], dict[str, str]]:
    """Load patch.json along with resolved directories."""
    paths = get_paths(patch_name)
    if not os.path.exists(paths["spec_path"]):
        raise FileNotFoundError(f"Manifeste introuvable: {paths['spec_path']}")
    with open(paths["spec_path"], "r", encoding="utf-8") as f:
        spec = json.load(f)
    return spec, paths


def resolve_ref_hex(spec: dict[str, Any], paths: dict[str, str], override: str | None = None) -> str:
    """Locate and return path to the reference official Intel HEX file."""
    if override:
        if not os.path.exists(override):
            raise FileNotFoundError(f"Fichier reference introuvable: {override}")
        return os.path.abspath(override)

    default_rel = spec["source"]["default_ref_hex"]
    candidates = [
        os.path.join(paths["repo_root"], default_rel),
        os.path.join(os.path.dirname(paths["repo_root"]), "hex", "FirmwareBoardA-V01;19;02.hex"),
    ]
    for cand in candidates:
        if os.path.exists(cand):
            return os.path.abspath(cand)
    raise FileNotFoundError(
        f"Firmware officiel introuvable (essaye: {', '.join(candidates)}). "
        "Passez --ref <chemin.hex>."
    )
