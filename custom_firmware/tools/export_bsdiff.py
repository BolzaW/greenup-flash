#!/usr/bin/env python3
"""
export_bsdiff.py - Genere et verifie des patchs binaires au format standard BSDIFF40
(compatible bspatch / crate Rust `qbsdiff`) entre firmwares officiels Legrand ATmega2560.
"""

import argparse
import bz2
from functools import cmp_to_key
import os
import sys

if sys.platform == "win32":
    try:
        sys.stdout.reconfigure(encoding="utf-8")
        sys.stderr.reconfigure(encoding="utf-8")
    except Exception:
        pass

from ihex import ATMEGA2560_BOOTLOADER_OFFSET, read_intel_hex, sha256_hex


def offtout(x: int) -> bytes:
    v = ((-x) | (1 << 63)) if x < 0 else x
    return v.to_bytes(8, "little")


def offtin(b: bytes) -> int:
    v = int.from_bytes(b, "little")
    return -(v & ((1 << 63) - 1)) if (v & (1 << 63)) else v


def _build_suffix_array(data: bytes) -> list[int]:
    n = len(data)
    idx = sorted(range(n + 1), key=lambda i: data[i : i + 64])
    i = 0
    while i <= n:
        j = i + 1
        p0 = data[idx[i] : idx[i] + 64]
        while j <= n and data[idx[j] : idx[j] + 64] == p0:
            j += 1
        if j - i > 1:
            idx[i:j] = sorted(
                idx[i:j],
                key=cmp_to_key(lambda a, b: -1 if data[a:] < data[b:] else (1 if data[a:] > data[b:] else 0)),
            )
        i = j
    return idx


def _matchlen(a: bytes, a_off: int, b: bytes, b_off: int) -> int:
    lim = min(len(a) - a_off, len(b) - b_off)
    i = 0
    while i + 64 <= lim and a[a_off + i : a_off + i + 64] == b[b_off + i : b_off + i + 64]:
        i += 64
    while i < lim and a[a_off + i] == b[b_off + i]:
        i += 1
    return i


def _search(sa: list[int], old: bytes, new: bytes, new_off: int) -> tuple[int, int]:
    st, en = 0, len(old)
    while en - st >= 2:
        x = st + (en - st) // 2
        oi = sa[x]
        s1 = old[oi : oi + 128]
        s2 = new[new_off : new_off + 128]
        less = (old[oi:] < new[new_off:]) if s1 == s2 else (s1 < s2)
        if less:
            st = x
        else:
            en = x
    x = _matchlen(old, sa[st], new, new_off)
    y = _matchlen(old, sa[en], new, new_off)
    return (x, sa[st]) if x > y else (y, sa[en])


def bsdiff40_encode(old: bytes, new: bytes) -> bytes:
    """Standard BSDIFF40 encoder (Colin Percival)."""
    oldsize, newsize = len(old), len(new)
    sa = _build_suffix_array(old)
    ctrl_buf, diff_buf, extra_buf = bytearray(), bytearray(), bytearray()

    scan = 0
    length = 0
    pos = 0
    lastscan = 0
    lastpos = 0
    lastoffset = 0

    while scan < newsize:
        oldscore = 0
        scan += length
        scsc = scan
        while scan < newsize:
            length, pos = _search(sa, old, new, scan)
            while scsc < scan + length:
                if scsc + lastoffset < oldsize and old[scsc + lastoffset] == new[scsc]:
                    oldscore += 1
                scsc += 1
            if (length == oldscore and length != 0) or length > oldscore + 8:
                break
            if scan + lastoffset < oldsize and old[scan + lastoffset] == new[scan]:
                oldscore -= 1
            scan += 1

        if length != oldscore or scan == newsize:
            s = Sf = lenf = 0
            i = 0
            while lastscan + i < scan and lastpos + i < oldsize:
                if old[lastpos + i] == new[lastscan + i]:
                    s += 1
                i += 1
                if s * 2 - i > Sf * 2 - lenf:
                    Sf, lenf = s, i

            lenb = 0
            if scan < newsize:
                s = Sb = 0
                i = 1
                while scan >= lastscan + i and pos >= i:
                    if old[pos - i] == new[scan - i]:
                        s += 1
                    if s * 2 - i > Sb * 2 - lenb:
                        Sb, lenb = s, i
                    i += 1

            if lastscan + lenf > scan - lenb:
                overlap = (lastscan + lenf) - (scan - lenb)
                s = Ss = lens = 0
                for i in range(overlap):
                    if new[lastscan + lenf - overlap + i] == old[lastpos + lenf - overlap + i]:
                        s += 1
                    if new[scan - lenb + i] == old[pos - lenb + i]:
                        s -= 1
                    if s > Ss:
                        Ss, lens = s, i + 1
                lenf += lens - overlap
                lenb -= lens

            for i in range(lenf):
                diff_buf.append((new[lastscan + i] - old[lastpos + i]) & 0xFF)
            for i in range((scan - lenb) - (lastscan + lenf)):
                extra_buf.append(new[lastscan + lenf + i])

            ctrl_buf.extend(offtout(lenf))
            ctrl_buf.extend(offtout((scan - lenb) - (lastscan + lenf)))
            ctrl_buf.extend(offtout((pos - lenb) - (lastpos + lenf)))

            lastscan = scan - lenb
            lastpos = pos - lenb
            lastoffset = pos - scan

    c_ctrl = bz2.compress(bytes(ctrl_buf), compresslevel=9)
    c_diff = bz2.compress(bytes(diff_buf), compresslevel=9)
    c_extra = bz2.compress(bytes(extra_buf), compresslevel=9)
    return (
        b"BSDIFF40"
        + offtout(len(c_ctrl))
        + offtout(len(c_diff))
        + offtout(newsize)
        + c_ctrl
        + c_diff
        + c_extra
    )


def bsdiff40_apply(old: bytes, patch: bytes) -> bytes:
    """Pure-Python BSDIFF40 decoder to verify bit-for-bit reconstruction."""
    if len(patch) < 32 or patch[:8] != b"BSDIFF40":
        raise ValueError("En-tete BSDIFF40 invalide")
    ctrl_len = offtin(patch[8:16])
    diff_len = offtin(patch[16:24])
    newsize = offtin(patch[24:32])

    off = 32
    ctrl = bz2.decompress(patch[off : off + ctrl_len]); off += ctrl_len
    diff = bz2.decompress(patch[off : off + diff_len]); off += diff_len
    extra = bz2.decompress(patch[off:])

    new = bytearray(newsize)
    oldpos = newpos = ctrl_off = diff_off = extra_off = 0
    while newpos < newsize:
        x = offtin(ctrl[ctrl_off : ctrl_off + 8])
        y = offtin(ctrl[ctrl_off + 8 : ctrl_off + 16])
        z = offtin(ctrl[ctrl_off + 16 : ctrl_off + 24])
        ctrl_off += 24
        for i in range(x):
            old_b = old[oldpos + i] if 0 <= oldpos + i < len(old) else 0
            new[newpos + i] = (diff[diff_off + i] + old_b) & 0xFF
        diff_off += x
        newpos += x
        oldpos += x
        if y > 0:
            new[newpos : newpos + y] = extra[extra_off : extra_off + y]
            extra_off += y
            newpos += y
        oldpos += z
    return bytes(new)


def main() -> int:
    parser = argparse.ArgumentParser(description="Genere et verifie un fichier BSDIFF40 entre deux .hex")
    parser.add_argument("--old", required=True, help="Chemin du .hex source")
    parser.add_argument("--new", required=True, help="Chemin du .hex cible")
    parser.add_argument("--out", required=True, help="Chemin du .bsdiff de sortie")
    args = parser.parse_args()

    old_bin = read_intel_hex(args.old, max_addr=ATMEGA2560_BOOTLOADER_OFFSET, trim_ff=True)
    new_bin = read_intel_hex(args.new, max_addr=ATMEGA2560_BOOTLOADER_OFFSET, trim_ff=True)
    patch = bsdiff40_encode(old_bin, new_bin)
    os.makedirs(os.path.dirname(os.path.abspath(args.out)), exist_ok=True)
    with open(args.out, "wb") as f:
        f.write(patch)
    rec = bsdiff40_apply(old_bin, patch)
    if rec != new_bin:
        raise AssertionError("Echec verification BSDIFF40")
    print(f"[+] BSDIFF40 exporte & verifie : {args.out} ({len(patch)} B, SHA-256 cible {sha256_hex(rec)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
