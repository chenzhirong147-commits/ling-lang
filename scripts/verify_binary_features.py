#!/usr/bin/env python3
"""
Standalone binary structure & feature verification script for Ling-Lang (v3.4.0 -> v3.5.0).
Uses pure Python 3.11 standard library (no gcc/clang/objdump/nm/readelf required).

Supports modular checks for milestone gates (M4, M5, M6, M8 / Gate 1):
  --check-pe-debug     R3: Win64 PE32+ IMAGE_DEBUG_DIRECTORY (RSDS) + MSF 7.00 .pdb + .sym
  --check-elf-debug    R3: ELF64 / ELF-ARM64 .symtab / .strtab + DWARF v4 .debug_line
  --check-simd         R4: dump-ir RegAlloc XMM6..XMM15 + SSE2 / ARM64 D8..D15 / NEON 2D
  --check-elf-dyn      R5: ELF64 / ELF-ARM64 ET_EXEC PT_INTERP + GOT/PLT + mprotect trampoline
  --check-macho-dyn    R5: Mach-O ARM64 LC_DYLD_INFO_ONLY + __DATA,__got + __TEXT,__stubs + CS SHA-256
  --all                Run all checks above
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Any


REPO_ROOT = Path(__file__).resolve().parent.parent


class VerifyError(Exception):
    """Raised when a binary structure or compiler output check fails."""


def read_uleb128(data: bytes, offset: int) -> tuple[int, int]:
    result = 0
    shift = 0
    while offset < len(data):
        byte = data[offset]
        offset += 1
        result |= (byte & 0x7F) << shift
        if (byte & 0x80) == 0:
            return result, offset
        shift += 7
    raise VerifyError("Truncated ULEB128 in binary stream")


def read_sleb128(data: bytes, offset: int) -> tuple[int, int]:
    result = 0
    shift = 0
    byte = 0
    while offset < len(data):
        byte = data[offset]
        offset += 1
        result |= (byte & 0x7F) << shift
        shift += 7
        if (byte & 0x80) == 0:
            break
    else:
        raise VerifyError("Truncated SLEB128 in binary stream")
    if shift < 64 and (byte & 0x40):
        result |= -(1 << shift)
    return result, offset


def read_cstr(data: bytes, offset: int) -> tuple[str, int]:
    if offset < 0 or offset >= len(data):
        return "", offset
    end = data.find(b"\x00", offset)
    if end == -1:
        end = len(data)
    return data[offset:end].decode("utf-8", errors="replace"), end + 1


def default_compiler_path(explicit: str | None) -> Path:
    if explicit:
        p = Path(explicit)
        if not p.is_absolute():
            p = REPO_ROOT / p
        if not p.exists():
            raise VerifyError(f"Compiler binary not found: {p}")
        return p
    dev = REPO_ROOT / "dist" / "ling_dev.exe"
    if dev.exists():
        return dev
    seed = REPO_ROOT / "bootstrap" / "seed" / "ling_win64.exe"
    if seed.exists():
        return seed
    raise VerifyError("No Ling compiler binary found (tried dist/ling_dev.exe and bootstrap/seed/ling_win64.exe)")


def run_ling(compiler: Path, args: list[str], cwd: Path = REPO_ROOT) -> subprocess.CompletedProcess[str]:
    cmd = [str(compiler)] + args
    proc = subprocess.run(
        cmd,
        cwd=str(cwd),
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if proc.returncode != 0:
        raise VerifyError(
            f"Command failed (rc={proc.returncode}): {' '.join(cmd)}\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return proc


def resolve_example(candidates: list[str]) -> Path:
    for rel in candidates:
        p = REPO_ROOT / rel
        if p.exists():
            return p
    raise VerifyError(f"None of candidate source files exist: {candidates}")


# =============================================================================
# 1. PE32+ & MSF 7.00 PDB & .sym Parser / Verifier (R3)
# =============================================================================


def parse_pe_headers(data: bytes) -> dict[str, Any]:
    if len(data) < 0x100 or data[:2] != b"MZ":
        raise VerifyError("Invalid DOS header (missing MZ)")
    e_lfanew = struct.unpack_from("<I", data, 60)[0]
    if e_lfanew + 24 > len(data) or data[e_lfanew : e_lfanew + 4] != b"PE\x00\x00":
        raise VerifyError(f"Invalid PE signature at e_lfanew={e_lfanew}")

    coff_off = e_lfanew + 4
    machine, num_sections, _, _, _, size_opt_hdr, characteristics = struct.unpack_from("<HHIIIHH", data, coff_off)
    if machine != 0x8664:
        raise VerifyError(f"Expected PE32+ x86-64 machine 0x8664, got 0x{machine:04x}")

    opt_off = coff_off + 20
    magic = struct.unpack_from("<H", data, opt_off)[0]
    if magic != 0x020B:
        raise VerifyError(f"Expected PE32+ OptionalHeader magic 0x020B, got 0x{magic:04x}")

    image_base = struct.unpack_from("<Q", data, opt_off + 24)[0]
    entry_rva = struct.unpack_from("<I", data, opt_off + 16)[0]
    num_rva_sizes = struct.unpack_from("<I", data, opt_off + 108)[0]
    data_dirs_off = opt_off + 112
    data_dirs: list[tuple[int, int]] = []
    for i in range(min(num_rva_sizes, 16)):
        rva, size = struct.unpack_from("<II", data, data_dirs_off + i * 8)
        data_dirs.append((rva, size))

    sec_off = opt_off + size_opt_hdr
    sections: list[dict[str, Any]] = []
    for i in range(num_sections):
        off = sec_off + i * 40
        if off + 40 > len(data):
            raise VerifyError("Truncated PE section table")
        raw_name, vsize, vaddr, raw_size, raw_ptr, _, _, _, _, sec_chars = struct.unpack_from("<8sIIIIIIHHI", data, off)
        name = raw_name.split(b"\x00", 1)[0].decode("ascii", errors="replace")
        sections.append(
            {
                "name": name,
                "vsize": vsize,
                "vaddr": vaddr,
                "raw_size": raw_size,
                "raw_ptr": raw_ptr,
                "characteristics": sec_chars,
            }
        )

    return {
        "e_lfanew": e_lfanew,
        "image_base": image_base,
        "entry_rva": entry_rva,
        "data_dirs": data_dirs,
        "sections": sections,
    }


def pe_rva_to_offset(pe: dict[str, Any], rva: int) -> int:
    for sec in pe["sections"]:
        span = max(sec["vsize"], sec["raw_size"])
        if sec["vaddr"] <= rva < sec["vaddr"] + span:
            return sec["raw_ptr"] + (rva - sec["vaddr"])
    raise VerifyError(f"PE RVA 0x{rva:x} not mapped in any section")


def verify_pdb_msf7(pdb_path: Path, expected_guid: bytes, expected_age: int) -> dict[str, Any]:
    if not pdb_path.exists():
        raise VerifyError(f"Companion PDB file not found: {pdb_path}")
    data = pdb_path.read_bytes()
    msf_magic = b"Microsoft C/C++ MSF 7.00\r\n\x1aDS\x00\x00\x00"
    if len(data) < 56 or data[:32] != msf_magic:
        raise VerifyError(f"Invalid MSF 7.00 magic in {pdb_path}")

    block_size, fpm_block, num_blocks, num_dir_bytes, _, block_map_addr = struct.unpack_from("<IIIIII", data, 32)
    if block_size not in (512, 1024, 2048, 4096):
        raise VerifyError(f"Invalid MSF block_size={block_size}")
    if len(data) < num_blocks * block_size:
        raise VerifyError(f"PDB truncated: len={len(data)} < num_blocks*block_size={num_blocks * block_size}")

    num_dir_blocks = (num_dir_bytes + block_size - 1) // block_size
    map_off = block_map_addr * block_size
    if map_off + num_dir_blocks * 4 > len(data):
        raise VerifyError("PDB directory block map out of bounds")
    dir_blocks = struct.unpack_from(f"<{num_dir_blocks}I", data, map_off)

    dir_buf = bytearray()
    for blk in dir_blocks:
        if blk >= num_blocks:
            raise VerifyError(f"PDB directory block index {blk} >= num_blocks {num_blocks}")
        dir_buf.extend(data[blk * block_size : (blk + 1) * block_size])
    dir_bytes = bytes(dir_buf[:num_dir_bytes])

    num_streams = struct.unpack_from("<I", dir_bytes, 0)[0]
    if num_streams < 7:
        raise VerifyError(f"PDB expected >= 7 streams (0..6), got {num_streams}")
    stream_sizes = list(struct.unpack_from(f"<{num_streams}I", dir_bytes, 4))
    cursor = 4 + num_streams * 4
    stream_blocks: list[list[int]] = []
    for sz in stream_sizes:
        if sz == 0xFFFFFFFF or sz == 0:
            stream_blocks.append([])
        else:
            cnt = (sz + block_size - 1) // block_size
            blks = list(struct.unpack_from(f"<{cnt}I", dir_bytes, cursor))
            cursor += cnt * 4
            stream_blocks.append(blks)

    def read_stream(idx: int) -> bytes:
        sz = stream_sizes[idx]
        if sz == 0 or sz == 0xFFFFFFFF:
            return b""
        buf = bytearray()
        for b in stream_blocks[idx]:
            if b >= num_blocks:
                raise VerifyError(f"Stream {idx} references invalid block {b}")
            buf.extend(data[b * block_size : (b + 1) * block_size])
        return bytes(buf[:sz])

    # Stream 1: PDB Info Stream
    s1 = read_stream(1)
    if len(s1) < 28:
        raise VerifyError(f"PDB Stream 1 too short: {len(s1)} bytes")
    info_ver, info_sig, info_age = struct.unpack_from("<III", s1, 0)
    info_guid = s1[12:28]
    if info_ver != 20000404:
        raise VerifyError(f"PDB Stream 1 Version expected 20000404, got {info_ver}")
    if info_guid != expected_guid:
        raise VerifyError(
            f"PDB Stream 1 GUID mismatch: RSDS={expected_guid.hex()} vs PDB={info_guid.hex()}"
        )
    if info_age != expected_age:
        raise VerifyError(f"PDB Stream 1 Age mismatch: RSDS={expected_age} vs PDB={info_age}")

    # Stream 3: DBI Stream (verify SymRecordStream == 5 and ModInfo.ModuleSymStream == 6)
    s3 = read_stream(3)
    if len(s3) < 64:
        raise VerifyError(f"PDB Stream 3 (DBI) too short: {len(s3)} bytes")
    ver_sig, ver_hdr, dbi_age, _, _, _, _, sym_record_stream = struct.unpack_from("<iIIHHHHH", s3, 0)
    if ver_sig != -1:
        raise VerifyError(f"PDB DBI VersionSignature expected -1, got {ver_sig}")
    if sym_record_stream != 5:
        raise VerifyError(f"PDB DBI SymRecordStream expected 5, got {sym_record_stream}")
    mod_info_size, sec_contrib_size = struct.unpack_from("<II", s3, 24)
    if mod_info_size >= 64:
        mod_sym_stream = struct.unpack_from("<H", s3, 64 + 34)[0]
        if mod_sym_stream != 6:
            raise VerifyError(f"PDB DBI ModInfo.ModuleSymStream expected 6, got {mod_sym_stream}")

    # Stream 5: Public Symbols (strictly S_PUB32 = 0x110E records)
    s5 = read_stream(5)
    if len(s5) < 4:
        raise VerifyError("PDB Stream 5 (S_PUB32) is empty")
    pub_symbols: list[str] = []
    off = 0
    while off + 4 <= len(s5):
        reclen, rectyp = struct.unpack_from("<HH", s5, off)
        if reclen < 2 or off + 2 + reclen > len(s5):
            raise VerifyError(f"Invalid CodeView record in Stream 5 at offset {off}: reclen={reclen}")
        if rectyp != 0x110E:  # S_PUB32
            raise VerifyError(
                f"PDB Stream 5 must contain strictly S_PUB32 (0x110E) records, found 0x{rectyp:04x}"
            )
        if reclen < 13:
            raise VerifyError(f"S_PUB32 record too short ({reclen}) at offset {off}")
        name, _ = read_cstr(s5[: off + 2 + reclen], off + 14)
        pub_symbols.append(name)
        off += 2 + reclen
    if not pub_symbols:
        raise VerifyError("PDB Stream 5 contains zero S_PUB32 symbols")

    # Stream 6: Module Stream (CodeView signature == 4 + C13 DEBUG_S_LINES 0xF2)
    s6 = read_stream(6)
    if len(s6) < 12:
        raise VerifyError(f"PDB Stream 6 (Module Stream) too short: {len(s6)} bytes")
    cv_sig = struct.unpack_from("<I", s6, 0)[0]
    if cv_sig != 4:
        raise VerifyError(f"PDB Stream 6 expected CodeView C13 signature 4, got {cv_sig}")

    # Walk Stream 6 after symbol bytes (or C13 subsections directly after signature / syms)
    found_c13_lines = False
    c13_line_count = 0

    def scan_c13(buf: bytes, start: int) -> tuple[bool, int]:
        pos = start
        seen_lines = False
        total_lines = 0
        while pos + 8 <= len(buf):
            sub_type, sub_len = struct.unpack_from("<II", buf, pos)
            pos += 8
            if sub_len > len(buf) - pos:
                return False, 0
            if sub_type == 0xF2:  # DEBUG_S_LINES
                seen_lines = True
                if sub_len >= 12:
                    # CV_DebugSLinesHeader_t (12B) + CV_DebugSLinesFileBlockHeader_t (12B) + lines (8B each)
                    pos_in = pos + 12
                    while pos_in + 12 <= pos + sub_len:
                        _, n_lines, block_byte_size = struct.unpack_from("<III", buf, pos_in)
                        if block_byte_size < 12 or pos_in + block_byte_size > pos + sub_len:
                            break
                        total_lines += n_lines
                        pos_in += block_byte_size
            pos += (sub_len + 3) & ~3
        return seen_lines, total_lines

    found_c13_lines, c13_line_count = scan_c13(s6, 4)
    if not found_c13_lines and len(s3) >= 64 + 64:
        sym_byte_size = struct.unpack_from("<I", s3, 64 + 36)[0]
        if 4 <= sym_byte_size < len(s6):
            found_c13_lines, c13_line_count = scan_c13(s6, sym_byte_size)
    if not found_c13_lines:
        raise VerifyError("PDB Stream 6 missing C13 DEBUG_S_LINES (0xF2) subsection")

    return {
        "streams": num_streams,
        "pub_symbols": pub_symbols,
        "c13_line_count": c13_line_count,
    }


def verify_pe_debug_pair(debug_exe: Path, release_exe: Path | None = None) -> dict[str, Any]:
    if not debug_exe.exists():
        raise VerifyError(f"Debug PE executable not found: {debug_exe}")
    pe_bytes = debug_exe.read_bytes()
    pe = parse_pe_headers(pe_bytes)
    if len(pe["data_dirs"]) <= 6:
        raise VerifyError("PE OptionalHeader has fewer than 7 DataDirectory entries")
    dbg_rva, dbg_size = pe["data_dirs"][6]
    if dbg_rva == 0 or dbg_size < 28:
        raise VerifyError(f"Debug PE DataDirectory[6] is empty/invalid: RVA=0x{dbg_rva:x}, Size={dbg_size}")

    dbg_off = pe_rva_to_offset(pe, dbg_rva)
    _, _, _, _, dbg_type, size_of_data, addr_raw, ptr_raw = struct.unpack_from("<IIHHIIII", pe_bytes, dbg_off)
    if dbg_type != 2:
        raise VerifyError(f"Expected IMAGE_DEBUG_TYPE_CODEVIEW (2), got {dbg_type}")
    if size_of_data < 25:
        raise VerifyError(f"CodeView RSDS SizeOfData too small: {size_of_data}")

    rsds_off = ptr_raw if ptr_raw != 0 else pe_rva_to_offset(pe, addr_raw)
    if rsds_off + size_of_data > len(pe_bytes):
        raise VerifyError("CodeView RSDS record extends past EOF")
    rsds = pe_bytes[rsds_off : rsds_off + size_of_data]
    if rsds[:4] != b"RSDS":
        raise VerifyError(f"Expected RSDS signature, got {rsds[:4]!r}")
    rsds_guid = rsds[4:20]
    rsds_age = struct.unpack_from("<I", rsds, 20)[0]
    pdb_name, _ = read_cstr(rsds, 24)
    if not pdb_name:
        raise VerifyError("Empty PDB filename in RSDS record")

    pdb_path = debug_exe.with_suffix(".pdb")
    if not pdb_path.exists():
        cand = debug_exe.parent / Path(pdb_name).name
        if cand.exists():
            pdb_path = cand
    pdb_info = verify_pdb_msf7(pdb_path, rsds_guid, rsds_age)

    sym_path = debug_exe.with_suffix(".sym")
    if not sym_path.exists():
        raise VerifyError(f"Companion .sym file not found: {sym_path}")
    sym_json = json.loads(sym_path.read_text(encoding="utf-8"))
    for key in ("entry_rva", "image_base", "functions", "lines"):
        if key not in sym_json:
            raise VerifyError(f".sym JSON missing required key: {key}")
    if not sym_json["functions"] or not sym_json["lines"]:
        raise VerifyError(".sym JSON must contain non-empty 'functions' and 'lines'")

    if release_exe is not None:
        rel_pe = parse_pe_headers(release_exe.read_bytes())
        if len(rel_pe["data_dirs"]) > 6:
            r_rva, r_sz = rel_pe["data_dirs"][6]
            if r_rva != 0 or r_sz != 0:
                raise VerifyError(
                    f"Non-debug PE build must omit DataDirectory[6], got RVA=0x{r_rva:x}, Size={r_sz}"
                )

    return {
        "rsds_pdb": pdb_name,
        "guid": rsds_guid.hex(),
        "pdb_streams": pdb_info["streams"],
        "pub_symbols": len(pdb_info["pub_symbols"]),
        "c13_lines": pdb_info["c13_line_count"],
        "sym_functions": len(sym_json["functions"]),
        "sym_lines": len(sym_json["lines"]),
    }


# =============================================================================
# 2. ELF64 / ELF-ARM64 Header, Sections & DWARF v4 .debug_line Parser (R3)
# =============================================================================


def parse_elf64(data: bytes) -> dict[str, Any]:
    if len(data) < 64 or data[:4] != b"\x7fELF":
        raise VerifyError("Invalid ELF magic")
    if data[4] != 2 or data[5] != 1:
        raise VerifyError(f"Expected 64-bit little-endian ELF, got class={data[4]}, data={data[5]}")
    (
        e_ident,
        e_type,
        e_machine,
        e_version,
        e_entry,
        e_phoff,
        e_shoff,
        e_flags,
        e_ehsize,
        e_phentsize,
        e_phnum,
        e_shentsize,
        e_shnum,
        e_shstrndx,
    ) = struct.unpack_from("<16sHHIQQQIHHHHHH", data, 0)

    phdrs: list[dict[str, Any]] = []
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        if off + 56 > len(data):
            raise VerifyError("Truncated ELF64 program header")
        p_type, p_flags, p_offset, p_vaddr, p_paddr, p_filesz, p_memsz, p_align = struct.unpack_from("<IIQQQQQQ", data, off)
        phdrs.append(
            {
                "type": p_type,
                "flags": p_flags,
                "offset": p_offset,
                "vaddr": p_vaddr,
                "paddr": p_paddr,
                "filesz": p_filesz,
                "memsz": p_memsz,
                "align": p_align,
            }
        )

    shdrs: list[dict[str, Any]] = []
    if e_shoff != 0 and e_shnum > 0:
        if e_shentsize != 64:
            raise VerifyError(f"Unexpected ELF64 e_shentsize={e_shentsize}")
        for i in range(e_shnum):
            off = e_shoff + i * e_shentsize
            if off + 64 > len(data):
                raise VerifyError("Truncated ELF64 section header")
            sh_name, sh_type, sh_flags, sh_addr, sh_offset, sh_size, sh_link, sh_info, sh_addralign, sh_entsize = (
                struct.unpack_from("<IIQQQQIIQQ", data, off)
            )
            shdrs.append(
                {
                    "index": i,
                    "name_off": sh_name,
                    "name": "",
                    "type": sh_type,
                    "flags": sh_flags,
                    "addr": sh_addr,
                    "offset": sh_offset,
                    "size": sh_size,
                    "link": sh_link,
                    "info": sh_info,
                    "addralign": sh_addralign,
                    "entsize": sh_entsize,
                }
            )
        if e_shstrndx < len(shdrs):
            str_sec = shdrs[e_shstrndx]
            shstr = data[str_sec["offset"] : str_sec["offset"] + str_sec["size"]]
            for s in shdrs:
                s["name"], _ = read_cstr(shstr, s["name_off"])

    return {
        "e_type": e_type,
        "e_machine": e_machine,
        "e_entry": e_entry,
        "e_phoff": e_phoff,
        "e_shoff": e_shoff,
        "e_shentsize": e_shentsize,
        "e_shnum": e_shnum,
        "e_shstrndx": e_shstrndx,
        "phdrs": phdrs,
        "shdrs": shdrs,
        "sections_by_name": {s["name"]: s for s in shdrs if s["name"]},
    }


def elf_vaddr_to_offset(elf: dict[str, Any], vaddr: int) -> int:
    for p in elf["phdrs"]:
        if p["type"] == 1 and p["vaddr"] <= vaddr < p["vaddr"] + p["filesz"]:
            return p["offset"] + (vaddr - p["vaddr"])
    raise VerifyError(f"ELF vaddr 0x{vaddr:x} not within any PT_LOAD file range")


def decode_dwarf_v4_debug_line(sec_data: bytes, expected_min_insn_len: int) -> dict[str, Any]:
    if len(sec_data) < 20:
        raise VerifyError(f".debug_line section too short ({len(sec_data)} bytes)")
    unit_length = struct.unpack_from("<I", sec_data, 0)[0]
    if unit_length == 0xFFFFFFFF:
        raise VerifyError("64-bit DWARF unit_length unsupported or unexpected")
    if 4 + unit_length > len(sec_data):
        raise VerifyError(f"DWARF .debug_line unit_length={unit_length} exceeds section size {len(sec_data)}")
    unit_end = 4 + unit_length

    version, header_length = struct.unpack_from("<HI", sec_data, 4)
    if version != 4:
        raise VerifyError(f"Expected DWARF .debug_line version == 4, got {version}")

    hdr_body_start = 10
    hdr_end = hdr_body_start + header_length
    if hdr_end > unit_end:
        raise VerifyError(f"DWARF header_length ({header_length}) exceeds unit_end ({unit_end})")

    min_insn_len, max_ops_per_insn, default_is_stmt = struct.unpack_from("<BBB", sec_data, hdr_body_start)
    line_base = struct.unpack_from("<b", sec_data, hdr_body_start + 3)[0]
    line_range, opcode_base = struct.unpack_from("<BB", sec_data, hdr_body_start + 4)

    if min_insn_len != expected_min_insn_len:
        raise VerifyError(
            f"DWARF minimum_instruction_length expected {expected_min_insn_len}, got {min_insn_len}"
        )
    if max_ops_per_insn != 1:
        raise VerifyError(f"DWARF v4 maximum_operations_per_instruction expected 1, got {max_ops_per_insn}")

    pos = hdr_body_start + 6
    std_op_lens = list(sec_data[pos : pos + opcode_base - 1])
    pos += opcode_base - 1

    include_dirs: list[str] = []
    while pos < hdr_end and sec_data[pos] != 0:
        d, pos = read_cstr(sec_data, pos)
        include_dirs.append(d)
    pos += 1  # null terminator

    file_names: list[dict[str, Any]] = []
    while pos < hdr_end and sec_data[pos] != 0:
        fname, pos = read_cstr(sec_data, pos)
        dir_idx, pos = read_uleb128(sec_data, pos)
        mtime, pos = read_uleb128(sec_data, pos)
        fsize, pos = read_uleb128(sec_data, pos)
        file_names.append({"name": fname, "dir_index": dir_idx, "mtime": mtime, "size": fsize})
    if pos >= hdr_end or sec_data[pos] != 0:
        raise VerifyError("DWARF v4 file_names table missing terminating 0 byte")
    if not file_names:
        raise VerifyError("DWARF v4 .debug_line file_names table is empty")

    # Line Number Program State Machine
    prog_pos = hdr_end
    address = 0
    op_index = 0
    file_idx = 1
    line = 1
    column = 0
    is_stmt = bool(default_is_stmt)
    end_sequences = 0
    rows: list[dict[str, Any]] = []

    def reset_regs() -> None:
        nonlocal address, op_index, file_idx, line, column, is_stmt
        address = 0
        op_index = 0
        file_idx = 1
        line = 1
        column = 0
        is_stmt = bool(default_is_stmt)

    while prog_pos < unit_end:
        op = sec_data[prog_pos]
        prog_pos += 1
        if op == 0:
            ext_len, prog_pos = read_uleb128(sec_data, prog_pos)
            ext_end = prog_pos + ext_len
            if ext_len == 0 or ext_end > unit_end:
                raise VerifyError("Invalid DWARF extended opcode length")
            subop = sec_data[prog_pos]
            prog_pos += 1
            if subop == 1:  # DW_LNE_end_sequence
                rows.append({"address": address, "file": file_idx, "line": line, "end_sequence": True})
                end_sequences += 1
                reset_regs()
            elif subop == 2:  # DW_LNE_set_address
                if ext_end - prog_pos == 8:
                    address = struct.unpack_from("<Q", sec_data, prog_pos)[0]
                elif ext_end - prog_pos == 4:
                    address = struct.unpack_from("<I", sec_data, prog_pos)[0]
                else:
                    raise VerifyError(f"Unsupported DW_LNE_set_address size: {ext_end - prog_pos}")
                op_index = 0
            elif subop == 3:  # DW_LNE_define_file
                fname, p2 = read_cstr(sec_data, prog_pos)
                d_idx, p2 = read_uleb128(sec_data, p2)
                mt, p2 = read_uleb128(sec_data, p2)
                fs, p2 = read_uleb128(sec_data, p2)
                file_names.append({"name": fname, "dir_index": d_idx, "mtime": mt, "size": fs})
            prog_pos = ext_end
        elif op < opcode_base:
            if op == 1:  # DW_LNS_copy
                rows.append({"address": address, "file": file_idx, "line": line, "end_sequence": False})
            elif op == 2:  # DW_LNS_advance_pc
                adv, prog_pos = read_uleb128(sec_data, prog_pos)
                address += adv * min_insn_len
            elif op == 3:  # DW_LNS_advance_line
                adv, prog_pos = read_sleb128(sec_data, prog_pos)
                line += adv
            elif op == 4:  # DW_LNS_set_file
                file_idx, prog_pos = read_uleb128(sec_data, prog_pos)
            elif op == 5:  # DW_LNS_set_column
                column, prog_pos = read_uleb128(sec_data, prog_pos)
            elif op == 6:  # DW_LNS_negate_stmt
                is_stmt = not is_stmt
            elif op == 7:  # DW_LNS_set_basic_block
                pass
            elif op == 8:  # DW_LNS_const_add_pc
                adj = 255 - opcode_base
                address += (adj // line_range) * min_insn_len
            elif op == 9:  # DW_LNS_fixed_advance_pc
                adv = struct.unpack_from("<H", sec_data, prog_pos)[0]
                prog_pos += 2
                address += adv
            elif op in (10, 11):
                pass
            elif op == 12:
                _, prog_pos = read_uleb128(sec_data, prog_pos)
            else:
                argc = std_op_lens[op - 1] if op - 1 < len(std_op_lens) else 0
                for _ in range(argc):
                    _, prog_pos = read_uleb128(sec_data, prog_pos)
        else:
            adj = op - opcode_base
            addr_adv = (adj // line_range) * min_insn_len
            line_adv = line_base + (adj % line_range)
            address += addr_adv
            line += line_adv
            rows.append({"address": address, "file": file_idx, "line": line, "end_sequence": False})

    non_end_rows = [r for r in rows if not r["end_sequence"]]
    if not non_end_rows:
        raise VerifyError("DWARF v4 .debug_line decoded zero line rows")
    if end_sequences == 0:
        raise VerifyError("DWARF v4 .debug_line missing DW_LNE_end_sequence")

    return {
        "version": version,
        "min_insn_len": min_insn_len,
        "max_ops_per_insn": max_ops_per_insn,
        "files": [f["name"] for f in file_names],
        "rows": non_end_rows,
    }


def verify_elf_debug_binary(debug_elf: Path, expected_machine: int, release_elf: Path | None = None) -> dict[str, Any]:
    if not debug_elf.exists():
        raise VerifyError(f"Debug ELF binary not found: {debug_elf}")
    data = debug_elf.read_bytes()
    elf = parse_elf64(data)
    if elf["e_machine"] != expected_machine:
        raise VerifyError(f"ELF e_machine expected {expected_machine}, got {elf['e_machine']}")
    if elf["e_shoff"] == 0 or elf["e_shnum"] == 0:
        raise VerifyError("Debug ELF has no section header table (e_shoff/e_shnum == 0)")

    secs = elf["sections_by_name"]
    for req in (".text", ".symtab", ".strtab", ".debug_line"):
        if req not in secs:
            raise VerifyError(f"Debug ELF missing required section {req} (found: {list(secs.keys())})")

    text_shndx = secs[".text"]["index"]
    sym_sec = secs[".symtab"]
    str_sec = secs[".strtab"]
    str_bytes = data[str_sec["offset"] : str_sec["offset"] + str_sec["size"]]

    if sym_sec["entsize"] != 24:
        raise VerifyError(f"Expected .symtab sh_entsize == 24, got {sym_sec['entsize']}")
    n_syms = sym_sec["size"] // 24
    func_syms: list[dict[str, Any]] = []
    for i in range(n_syms):
        st_name, st_info, st_other, st_shndx, st_value, st_size = struct.unpack_from(
            "<IBBHQQ", data, sym_sec["offset"] + i * 24
        )
        name, _ = read_cstr(str_bytes, st_name)
        if (st_info & 0xF) == 2 and name:  # STT_FUNC
            if st_shndx != text_shndx:
                raise VerifyError(
                    f"ELF STT_FUNC symbol '{name}' has st_shndx={st_shndx}, expected text_shndx={text_shndx}"
                )
            func_syms.append({"name": name, "value": st_value, "size": st_size})

    if not func_syms:
        raise VerifyError("ELF .symtab contains zero STT_FUNC symbols")

    dl_sec = secs[".debug_line"]
    dl_bytes = data[dl_sec["offset"] : dl_sec["offset"] + dl_sec["size"]]
    min_insn_len = 1 if expected_machine == 62 else 4
    dwarf_info = decode_dwarf_v4_debug_line(dl_bytes, min_insn_len)

    if release_elf is not None:
        rel_elf = parse_elf64(release_elf.read_bytes())
        if ".debug_line" in rel_elf["sections_by_name"]:
            raise VerifyError("Non-debug ELF build must omit .debug_line")

    return {
        "machine": expected_machine,
        "text_shndx": text_shndx,
        "func_symbols": len(func_syms),
        "dwarf_files": dwarf_info["files"],
        "dwarf_rows": len(dwarf_info["rows"]),
    }


# =============================================================================
# 3. SIMD & Float Physical Register Coloring Verifier (R4)
# =============================================================================


def extract_x64_text_bytes(path: Path) -> bytes:
    data = path.read_bytes()
    if data[:2] == b"MZ":
        pe = parse_pe_headers(data)
        for sec in pe["sections"]:
            if sec["name"] == ".text":
                return data[sec["raw_ptr"] : sec["raw_ptr"] + sec["raw_size"]]
        raise VerifyError(f"PE missing .text section: {path}")
    if data[:4] == b"\x7fELF":
        elf = parse_elf64(data)
        if ".text" in elf["sections_by_name"]:
            s = elf["sections_by_name"][".text"]
            return data[s["offset"] : s["offset"] + s["size"]]
        for p in elf["phdrs"]:
            if p["type"] == 1 and (p["flags"] & 1):  # PT_LOAD with PF_X
                return data[p["offset"] : p["offset"] + p["filesz"]]
        raise VerifyError(f"ELF missing executable .text/PT_LOAD: {path}")
    raise VerifyError(f"Unknown binary format for x64 code scan: {path}")


def scan_x64_sse2_and_xmm(code: bytes) -> dict[str, Any]:
    xmm6_15_movsd = 0
    mulpd_offsets: list[int] = []
    addpd_offsets: list[int] = []
    unpckhpd_offsets: list[int] = []
    simd_xmm6_15_hits = 0

    n = len(code)
    i = 0
    while i + 3 < n:
        b0 = code[i]
        # Scalar movsd with XMM6..XMM15: F2 [40..4F]? 0F (10|11) modrm
        if b0 == 0xF2:
            j = i + 1
            rex = 0
            if j < n and 0x40 <= code[j] <= 0x4F:
                rex = code[j]
                j += 1
            if j + 2 < n and code[j] == 0x0F and code[j + 1] in (0x10, 0x11):
                modrm = code[j + 2]
                mod = (modrm >> 6) & 3
                reg = ((rex & 4) << 1) | ((modrm >> 3) & 7)
                rm = ((rex & 1) << 3) | (modrm & 7)
                if (6 <= reg <= 15) or (mod == 3 and 6 <= rm <= 15):
                    xmm6_15_movsd += 1

        # Packed SSE2: 66 [REX]? 0F (59|58|15) modrm
        if b0 == 0x66:
            j = i + 1
            rex = 0
            if j < n and 0x40 <= code[j] <= 0x4F:
                rex = code[j]
                j += 1
            if j + 2 < n and code[j] == 0x0F and code[j + 1] in (0x59, 0x58, 0x15):
                op = code[j + 1]
                modrm = code[j + 2]
                mod = (modrm >> 6) & 3
                reg = ((rex & 4) << 1) | ((modrm >> 3) & 7)
                rm = ((rex & 1) << 3) | (modrm & 7)
                if mod == 3:  # packed reg-reg instruction
                    if op == 0x59:
                        mulpd_offsets.append(i)
                    elif op == 0x58:
                        addpd_offsets.append(i)
                    elif op == 0x15:
                        unpckhpd_offsets.append(i)
                    if reg >= 6 or rm >= 6:
                        simd_xmm6_15_hits += 1
        i += 1

    # Verify there exists a tight SIMD kernel cluster containing mulpd + addpd + unpckhpd
    # using ONLY xmm0..xmm5
    cluster_found = False
    for m_off in mulpd_offsets:
        near_add = any(abs(a_off - m_off) <= 96 for a_off in addpd_offsets)
        near_unpck = any(0 < (u_off - m_off) <= 160 for u_off in unpckhpd_offsets)
        if near_add and near_unpck:
            cluster_found = True
            break

    if xmm6_15_movsd == 0:
        raise VerifyError("x64 machine code has zero SSE2 movsd instructions referencing XMM6..XMM15")
    if not mulpd_offsets or not addpd_offsets or not unpckhpd_offsets or not cluster_found:
        raise VerifyError(
            f"x64 machine code missing packed SSE2 SIMD kernel cluster "
            f"(mulpd={len(mulpd_offsets)}, addpd={len(addpd_offsets)}, unpckhpd={len(unpckhpd_offsets)})"
        )
    if simd_xmm6_15_hits > 0:
        raise VerifyError(
            f"Packed SSE2 SIMD instructions must use ONLY xmm0..xmm5, found {simd_xmm6_15_hits} XMM6..XMM15 hits"
        )

    return {
        "xmm6_15_movsd": xmm6_15_movsd,
        "mulpd": len(mulpd_offsets),
        "addpd": len(addpd_offsets),
        "unpckhpd": len(unpckhpd_offsets),
    }


def extract_arm64_text_bytes(path: Path) -> bytes:
    data = path.read_bytes()
    if data[:4] == b"\x7fELF":
        elf = parse_elf64(data)
        if ".text" in elf["sections_by_name"]:
            s = elf["sections_by_name"][".text"]
            return data[s["offset"] : s["offset"] + s["size"]]
        for p in elf["phdrs"]:
            if p["type"] == 1 and (p["flags"] & 1):
                return data[p["offset"] : p["offset"] + p["filesz"]]
        raise VerifyError(f"ELF-ARM64 missing executable .text/PT_LOAD: {path}")
    magic = struct.unpack_from("<I", data, 0)[0]
    if magic == 0xFEEDFACF:
        macho = parse_macho64(data)
        for sec in macho["sections"]:
            if sec["segname"] == "__TEXT" and sec["sectname"] == "__text":
                return data[sec["offset"] : sec["offset"] + sec["size"]]
        for seg in macho["segments"]:
            if seg["segname"] == "__TEXT":
                return data[seg["fileoff"] : seg["fileoff"] + seg["filesize"]]
        raise VerifyError(f"Mach-O missing __TEXT,__text: {path}")
    raise VerifyError(f"Unknown ARM64 binary format: {path}")


def scan_arm64_fp_and_neon(code: bytes) -> dict[str, Any]:
    d8_15_ops = 0
    neon_fmul_2d = 0
    neon_fadd_2d = 0
    neon_faddp_2d = 0

    for off in range(0, len(code) - (len(code) % 4), 4):
        insn = struct.unpack_from("<I", code, off)[0]

        # FMOV Dd, Xn (0x9E670000) / FMOV Xd, Dn (0x9E660000) / FMOV Dd, Dn (0x1E604000)
        if (insn & 0xFFFFFC00) == 0x9E670000:
            dd = insn & 0x1F
            if 8 <= dd <= 15:
                d8_15_ops += 1
        elif (insn & 0xFFFFFC00) == 0x9E660000:
            dn = (insn >> 5) & 0x1F
            if 8 <= dn <= 15:
                d8_15_ops += 1
        elif (insn & 0xFFE0FC00) == 0x1E604000:
            dd = insn & 0x1F
            dn = (insn >> 5) & 0x1F
            if (8 <= dd <= 15) or (8 <= dn <= 15):
                d8_15_ops += 1
        # Double-precision scalar FP arithmetic FADD/FSUB/FMUL/FDIV/FCMP:
        elif (insn & 0xFFE00C00) in (0x1E600800, 0x1E601800, 0x1E602800, 0x1E603800):
            dd = insn & 0x1F
            dn = (insn >> 5) & 0x1F
            dm = (insn >> 16) & 0x1F
            if any(8 <= r <= 15 for r in (dd, dn, dm)):
                d8_15_ops += 1
        # STR/LDR Dt, [Xn, ...] (unsigned offset 0xFD000000 / 0xFD400000, unscaled 0xFC000000 / 0xFC400000)
        elif (insn & 0xFFC00000) in (0xFD000000, 0xFD400000) or (insn & 0xFFE00C00) in (0xFC000000, 0xFC400000):
            dt = insn & 0x1F
            if 8 <= dt <= 15:
                d8_15_ops += 1

        # NEON 2D:
        # FMUL Vd.2D, Vn.2D, Vm.2D -> 0x6E60DC00 (bits 31..21=01101110011, bits 15..10=110111)
        if (insn & 0xFFE0FC00) == 0x6E60DC00:
            neon_fmul_2d += 1
        # FADD Vd.2D, Vn.2D, Vm.2D -> 0x4E60D400 (bits 31..21=01001110011, bits 15..10=110101)
        elif (insn & 0xFFE0FC00) == 0x4E60D400:
            neon_fadd_2d += 1
        # FADDP Dd, Vn.2D -> 0x7E30D800 (e.g. FADDP D0, V0.2D == 0x7E30D800)
        elif (insn & 0xFFFFFC00) == 0x7E30D800:
            neon_faddp_2d += 1

    if d8_15_ops == 0:
        raise VerifyError("ARM64 machine code has zero D8..D15 callee-saved FP register opcodes")
    if neon_fmul_2d == 0 or neon_fadd_2d == 0 or neon_faddp_2d == 0:
        raise VerifyError(
            f"ARM64 machine code missing NEON 2D opcodes "
            f"(FMUL.2D={neon_fmul_2d}, FADD.2D={neon_fadd_2d}, FADDP.2D={neon_faddp_2d})"
        )

    return {
        "d8_15_ops": d8_15_ops,
        "neon_fmul_2d": neon_fmul_2d,
        "neon_fadd_2d": neon_fadd_2d,
        "neon_faddp_2d": neon_faddp_2d,
    }


def verify_simd_ir(compiler: Path, source_path: Path) -> list[str]:
    proc = run_ling(compiler, ["dump-ir", str(source_path)])
    regs: set[str] = set()
    for m in re.finditer(r"#\s*RegAlloc=\[([^\]]*)\]", proc.stdout):
        for tok in re.findall(r"\bxmm(?:[6-9]|1[0-5])\b", m.group(1)):
            regs.add(tok)
    if not regs:
        raise VerifyError(f"`dump-ir` output for {source_path} contains no xmm6..xmm15 in # RegAlloc=[...]")
    return sorted(regs)


# =============================================================================
# 4. ELF64 / ELF-ARM64 Dynamic Linking Verifier (R5)
# =============================================================================


def verify_elf_dynamic_binary(
    dyn_elf: Path, expected_machine: int, static_elf: Path | None = None
) -> dict[str, Any]:
    if not dyn_elf.exists():
        raise VerifyError(f"Dynamic ELF binary not found: {dyn_elf}")
    data = dyn_elf.read_bytes()
    elf = parse_elf64(data)
    if elf["e_machine"] != expected_machine:
        raise VerifyError(f"ELF e_machine expected {expected_machine}, got {elf['e_machine']}")
    if elf["e_type"] != 2:
        raise VerifyError(f"Expected ET_EXEC (e_type == 2), got {elf['e_type']}")

    pt_interp = [p for p in elf["phdrs"] if p["type"] == 3]
    pt_dynamic = [p for p in elf["phdrs"] if p["type"] == 2]
    if not pt_interp:
        raise VerifyError("Dynamic ELF missing PT_INTERP program header")
    if not pt_dynamic:
        raise VerifyError("Dynamic ELF missing PT_DYNAMIC program header")

    interp_p = pt_interp[0]
    interp_str, _ = read_cstr(data[interp_p["offset"] : interp_p["offset"] + interp_p["filesz"]], 0)
    expected_interp = "/lib64/ld-linux-x86-64.so.2" if expected_machine == 62 else "/lib/ld-linux-aarch64.so.1"
    if interp_str != expected_interp:
        raise VerifyError(f"PT_INTERP expected {expected_interp!r}, got {interp_str!r}")

    dyn_p = pt_dynamic[0]
    dyn_entries: list[tuple[int, int]] = []
    for off in range(dyn_p["offset"], dyn_p["offset"] + dyn_p["filesz"], 16):
        d_tag, d_val = struct.unpack_from("<qQ", data, off)
        if d_tag == 0:  # DT_NULL
            break
        dyn_entries.append((d_tag, d_val))

    dyn_map: dict[int, int] = {}
    needed_offs: list[int] = []
    for tag, val in dyn_entries:
        if tag == 1:  # DT_NEEDED
            needed_offs.append(val)
        else:
            dyn_map[tag] = val

    for req_tag, label in (
        (5, "DT_STRTAB"),
        (6, "DT_SYMTAB"),
        (10, "DT_STRSZ"),
        (23, "DT_JMPREL"),
        (2, "DT_PLTRELSZ"),
        (20, "DT_PLTREL"),
        (3, "DT_PLTGOT"),
    ):
        if req_tag not in dyn_map:
            raise VerifyError(f"PT_DYNAMIC missing {label} (tag={req_tag})")
    if dyn_map[20] != 7:
        raise VerifyError(f"Expected DT_PLTREL == 7 (DT_RELA), got {dyn_map[20]}")

    dynstr_off = elf_vaddr_to_offset(elf, dyn_map[5])
    dynstr = data[dynstr_off : dynstr_off + dyn_map[10]]
    needed_libs = [read_cstr(dynstr, noff)[0] for noff in needed_offs]
    if "libc.so.6" not in needed_libs:
        raise VerifyError(f"DT_NEEDED missing 'libc.so.6' (found: {needed_libs})")

    dynsym_off = elf_vaddr_to_offset(elf, dyn_map[6])
    jmprel_off = elf_vaddr_to_offset(elf, dyn_map[23])
    pltrelsz = dyn_map[2]
    if pltrelsz < 24 * 3:
        raise VerifyError(f"DT_PLTRELSZ too small ({pltrelsz}) for dlopen/dlsym/dlclose")

    # Determine dynsym count from section header or max symbol index referenced by DT_JMPREL
    expected_r_type = 7 if expected_machine == 62 else 1026
    jmprel_syms: list[str] = []
    max_sym_idx = 0
    for i in range(pltrelsz // 24):
        r_offset, r_info, _ = struct.unpack_from("<QQq", data, jmprel_off + i * 24)
        r_type = r_info & 0xFFFFFFFF
        r_sym = r_info >> 32
        max_sym_idx = max(max_sym_idx, r_sym)
        if r_type != expected_r_type:
            raise VerifyError(
                f".rela.plt[{i}] expected JUMP_SLOT type {expected_r_type}, got {r_type}"
            )
        st_name, st_info, _, st_shndx, _, _ = struct.unpack_from("<IBBHQQ", data, dynsym_off + r_sym * 24)
        sname, _ = read_cstr(dynstr, st_name)
        jmprel_syms.append(sname)

    dynsym_names: set[str] = set()
    sym_count = max_sym_idx + 1
    if ".dynsym" in elf["sections_by_name"]:
        sym_count = max(sym_count, elf["sections_by_name"][".dynsym"]["size"] // 24)
    for idx in range(sym_count):
        if dynsym_off + (idx + 1) * 24 > len(data):
            break
        st_name, st_info, _, st_shndx, _, _ = struct.unpack_from("<IBBHQQ", data, dynsym_off + idx * 24)
        sname, _ = read_cstr(dynstr, st_name)
        if sname:
            dynsym_names.add(sname)

    for req_sym in ("dlopen", "dlsym", "dlclose"):
        if req_sym not in dynsym_names:
            raise VerifyError(f".dynsym missing '{req_sym}' (found: {sorted(dynsym_names)})")
        if req_sym not in jmprel_syms:
            raise VerifyError(f".rela.plt missing JUMP_SLOT for '{req_sym}' (found: {jmprel_syms})")

    # Check .plt and .got.plt presence if section headers exist, plus executable code trampoline
    secs = elf["sections_by_name"]
    if secs:
        for req_sec in (".plt", ".got.plt"):
            if req_sec not in secs:
                raise VerifyError(f"Dynamic ELF section table missing {req_sec}")

    # Check executable segment for mprotect(PROT_RX) + callback trampoline opcodes
    exec_bytes = b""
    for p in elf["phdrs"]:
        if p["type"] == 1 and (p["flags"] & 1):
            exec_bytes += data[p["offset"] : p["offset"] + p["filesz"]]

    if expected_machine == 62:
        # sys_mprotect: mov eax, 10 (B8 0A 00 00 00) + syscall (0F 05) nearby, plus 48 B8 ... FF E0
        has_mprotect = False
        idx = 0
        while True:
            idx = exec_bytes.find(b"\xb8\x0a\x00\x00\x00", idx)
            if idx == -1:
                break
            window = exec_bytes[max(0, idx - 32) : idx + 32]
            if b"\x0f\x05" in window:
                has_mprotect = True
                break
            idx += 1
        has_trampoline = False
        idx = 0
        while True:
            idx = exec_bytes.find(b"\x48\xb8", idx)
            if idx == -1:
                break
            if idx + 12 <= len(exec_bytes) and exec_bytes[idx + 10 : idx + 12] == b"\xff\xe0":
                has_trampoline = True
                break
            # Also match storing 0x48 0xB8 ... 0xFF 0xE0 as immediate writes
            idx += 1
        if not has_trampoline:
            # Check immediate emission of 0xB848 and 0xE0FF in builder code or literal bytes
            has_trampoline = (b"\x48\xb8" in exec_bytes and b"\xff\xe0" in exec_bytes)
        if not has_mprotect:
            raise VerifyError("Dynamic ELF64 missing sys_mprotect (eax=10, syscall) callback RX protection")
        if not has_trampoline:
            raise VerifyError("Dynamic ELF64 missing x64 callback trampoline (48 B8 <ptr> FF E0)")
    else:
        # AArch64: mov x8, #226 (0xD2801C48) + svc #0 (0xD4000001) + LDR X16,#8 (0x58000050) + BR X16 (0xD61F0200)
        words = [
            struct.unpack_from("<I", exec_bytes, off)[0]
            for off in range(0, len(exec_bytes) - (len(exec_bytes) % 4), 4)
        ]
        has_mprotect = any(
            w == 0xD2801C48 and 0xD4000001 in words[max(0, i - 8) : i + 12]
            for i, w in enumerate(words)
        )
        # Look for 0x58000050 / 0xD61F0200 either as instructions or 32-bit literal constants (MOVZ/MOVK)
        has_ldr_x16 = (0x58000050 in words) or (b"\x50\x00\x00\x58" in exec_bytes)
        has_br_x16 = (0xD61F0200 in words) or (b"\x00\x02\x1f\xd6" in exec_bytes)
        if not has_mprotect:
            raise VerifyError("Dynamic ELF-ARM64 missing sys_arm_mprotect (x8=226, svc #0)")
        if not (has_ldr_x16 and has_br_x16):
            # In AArch64 codegen, constants 0x58000050 and 0xD61F0200 may be materialized via MOVZ/MOVK!
            # Check MOVZ/MOVK pair for 0x5800 (hw=16 -> 0xD2AB0000|rd) and 0xD61F (hw=16 -> 0xD2BAC3E0|rd)
            has_movk_5800 = any((w & 0xFFE00000) == 0xF2A00000 and ((w >> 5) & 0xFFFF) == 0x5800 for w in words)
            has_movk_d61f = any((w & 0xFFE00000) == 0xF2A00000 and ((w >> 5) & 0xFFFF) == 0xD61F for w in words)
            if not (has_movk_5800 and has_movk_d61f):
                raise VerifyError(
                    "Dynamic ELF-ARM64 missing AArch64 callback trampoline constants (LDR X16,#8 / BR X16)"
                )

    if static_elf is not None:
        st_elf = parse_elf64(static_elf.read_bytes())
        if any(p["type"] == 3 for p in st_elf["phdrs"]):
            raise VerifyError(f"Static ELF binary {static_elf} must NOT emit PT_INTERP")

    return {
        "machine": expected_machine,
        "interp": interp_str,
        "needed": needed_libs,
        "jmprel_syms": jmprel_syms,
    }


# =============================================================================
# 5. Mach-O ARM64 Dynamic Linking & Code Signature Verifier (R5)
# =============================================================================


def parse_macho64(data: bytes) -> dict[str, Any]:
    if len(data) < 32:
        raise VerifyError("Mach-O file too short")
    magic, cputype, cpusubtype, filetype, ncmds, sizeofcmds, flags, reserved = struct.unpack_from("<IIIIIIII", data, 0)
    if magic != 0xFEEDFACF:
        raise VerifyError(f"Expected Mach-O 64-bit magic 0xFEEDFACF, got 0x{magic:08x}")
    if cputype != 0x0100000C:
        raise VerifyError(f"Expected CPU_TYPE_ARM64 (0x0100000C), got 0x{cputype:08x}")

    segments: list[dict[str, Any]] = []
    sections: list[dict[str, Any]] = []
    load_commands: list[dict[str, Any]] = []
    off = 32
    for _ in range(ncmds):
        if off + 8 > len(data):
            raise VerifyError("Truncated Mach-O load command")
        cmd, cmdsize = struct.unpack_from("<II", data, off)
        if cmdsize < 8 or off + cmdsize > len(data):
            raise VerifyError(f"Invalid Mach-O load command size {cmdsize} at {off}")
        load_commands.append({"cmd": cmd, "offset": off, "size": cmdsize})
        if cmd == 0x19:  # LC_SEGMENT_64
            segname_b, vmaddr, vmsize, fileoff, filesize, maxprot, initprot, nsects, seg_flags = struct.unpack_from(
                "<16sQQQQIIII", data, off + 8
            )
            segname = segname_b.split(b"\x00", 1)[0].decode("ascii", errors="replace")
            segments.append(
                {
                    "index": len(segments),
                    "segname": segname,
                    "vmaddr": vmaddr,
                    "vmsize": vmsize,
                    "fileoff": fileoff,
                    "filesize": filesize,
                    "nsects": nsects,
                }
            )
            sec_off = off + 72
            for _ in range(nsects):
                s_name_b, sg_name_b, s_addr, s_size, s_offset, s_align, s_reloff, s_nreloc, s_flags, r1, r2, r3 = (
                    struct.unpack_from("<16s16sQQIIIIIIII", data, sec_off)
                )
                sections.append(
                    {
                        "sectname": s_name_b.split(b"\x00", 1)[0].decode("ascii", errors="replace"),
                        "segname": sg_name_b.split(b"\x00", 1)[0].decode("ascii", errors="replace"),
                        "addr": s_addr,
                        "size": s_size,
                        "offset": s_offset,
                        "flags": s_flags,
                        "reserved1": r1,
                    }
                )
                sec_off += 80
        off += cmdsize

    return {
        "filetype": filetype,
        "ncmds": ncmds,
        "sizeofcmds": sizeofcmds,
        "flags": flags,
        "segments": segments,
        "sections": sections,
        "load_commands": load_commands,
    }


def decode_dyld_bind_opcodes(opcodes: bytes) -> list[dict[str, Any]]:
    binds: list[dict[str, Any]] = []
    ordinal = 0
    sym_name = ""
    bind_type = 1
    seg_idx = 0
    seg_off = 0
    pos = 0
    while pos < len(opcodes):
        b = opcodes[pos]
        pos += 1
        opcode = b & 0xF0
        imm = b & 0x0F
        if opcode == 0x00:  # BIND_OPCODE_DONE
            break
        elif opcode == 0x10:  # BIND_OPCODE_SET_DYLIB_ORDINAL_IMM
            ordinal = imm
        elif opcode == 0x20:  # BIND_OPCODE_SET_DYLIB_ORDINAL_ULEB
            ordinal, pos = read_uleb128(opcodes, pos)
        elif opcode == 0x30:  # BIND_OPCODE_SET_DYLIB_SPECIAL_IMM
            ordinal = imm - 16 if imm else 0
        elif opcode == 0x40:  # BIND_OPCODE_SET_SYMBOL_TRAILING_FLAGS_IMM
            sym_name, pos = read_cstr(opcodes, pos)
        elif opcode == 0x50:  # BIND_OPCODE_SET_TYPE_IMM
            bind_type = imm
        elif opcode == 0x60:  # BIND_OPCODE_SET_ADDEND_SLEB
            _, pos = read_sleb128(opcodes, pos)
        elif opcode == 0x70:  # BIND_OPCODE_SET_SEGMENT_AND_OFFSET_ULEB
            seg_idx = imm
            seg_off, pos = read_uleb128(opcodes, pos)
        elif opcode == 0x80:  # BIND_OPCODE_ADD_ADDR_ULEB
            add, pos = read_uleb128(opcodes, pos)
            seg_off = (seg_off + add) & 0xFFFFFFFFFFFFFFFF
        elif opcode == 0x90:  # BIND_OPCODE_DO_BIND
            binds.append({"ordinal": ordinal, "symbol": sym_name, "type": bind_type, "seg_index": seg_idx, "seg_offset": seg_off})
            seg_off += 8
        elif opcode == 0xA0:  # BIND_OPCODE_DO_BIND_ADD_ADDR_ULEB
            binds.append({"ordinal": ordinal, "symbol": sym_name, "type": bind_type, "seg_index": seg_idx, "seg_offset": seg_off})
            add, pos = read_uleb128(opcodes, pos)
            seg_off += 8 + add
        elif opcode == 0xB0:  # BIND_OPCODE_DO_BIND_ADD_ADDR_IMM_SCALED
            binds.append({"ordinal": ordinal, "symbol": sym_name, "type": bind_type, "seg_index": seg_idx, "seg_offset": seg_off})
            seg_off += 8 + imm * 8
        elif opcode == 0xC0:  # BIND_OPCODE_DO_BIND_ULEB_TIMES_SKIPPING_ULEB
            count, pos = read_uleb128(opcodes, pos)
            skip, pos = read_uleb128(opcodes, pos)
            for _ in range(count):
                binds.append({"ordinal": ordinal, "symbol": sym_name, "type": bind_type, "seg_index": seg_idx, "seg_offset": seg_off})
                seg_off += 8 + skip
        else:
            raise VerifyError(f"Unknown dyld bind opcode 0x{b:02x}")
    return binds


def verify_macho_code_signature(data: bytes, dataoff: int, datasize: int) -> dict[str, Any]:
    if dataoff + datasize > len(data) or datasize < 20:
        raise VerifyError(f"Invalid LC_CODE_SIGNATURE range: off={dataoff}, size={datasize}, len={len(data)}")
    sb_magic, sb_len, sb_count = struct.unpack_from(">III", data, dataoff)
    if sb_magic != 0xFADE0CC0:
        raise VerifyError(f"Expected CS_SuperBlob magic 0xFADE0CC0, got 0x{sb_magic:08x}")

    cd_off = None
    for i in range(sb_count):
        b_type, b_off = struct.unpack_from(">II", data, dataoff + 12 + i * 8)
        if b_type == 0:  # CSSLOT_CODEDIRECTORY
            cd_off = dataoff + b_off
            break
    if cd_off is None:
        raise VerifyError("LC_CODE_SIGNATURE SuperBlob missing CSSLOT_CODEDIRECTORY")

    (
        cd_magic,
        cd_len,
        cd_ver,
        cd_flags,
        hash_offset,
        ident_offset,
        n_special,
        n_code_slots,
        code_limit,
        hash_size,
        hash_type,
        platform,
        page_size_shift,
        spare2,
    ) = struct.unpack_from(">IIIIIIIIIBBBBI", data, cd_off)

    if cd_magic != 0xFADE0C02:
        raise VerifyError(f"Expected CS_CodeDirectory magic 0xFADE0C02, got 0x{cd_magic:08x}")
    if hash_type != 2 or hash_size != 32:
        raise VerifyError(f"Expected SHA-256 CodeDirectory (hashType=2, hashSize=32), got ({hash_type}, {hash_size})")
    page_size = 1 << page_size_shift
    if page_size != 16384:
        raise VerifyError(f"Expected ARM64 Mach-O CodeDirectory 16KB page size, got {page_size}")
    if code_limit != dataoff:
        raise VerifyError(f"CodeDirectory codeLimit ({code_limit}) != LC_CODE_SIGNATURE dataoff ({dataoff})")

    expected_slots = (code_limit + page_size - 1) // page_size
    if n_code_slots != expected_slots:
        raise VerifyError(f"CodeDirectory nCodeSlots={n_code_slots}, expected {expected_slots}")

    hashes_start = cd_off + hash_offset
    for slot in range(n_code_slots):
        p_start = slot * page_size
        p_end = min((slot + 1) * page_size, code_limit)
        actual = hashlib.sha256(data[p_start:p_end]).digest()
        stored = data[hashes_start + slot * 32 : hashes_start + (slot + 1) * 32]
        if actual != stored:
            raise VerifyError(
                f"CodeDirectory SHA-256 mismatch at page {slot} ({p_start}..{p_end}): "
                f"stored={stored.hex()} actual={actual.hex()}"
            )

    return {"version": hex(cd_ver), "page_size": page_size, "code_slots": n_code_slots}


def verify_macho_dynamic_binary(macho_path: Path) -> dict[str, Any]:
    if not macho_path.exists():
        raise VerifyError(f"Mach-O dynamic binary not found: {macho_path}")
    data = macho_path.read_bytes()
    macho = parse_macho64(data)
    if macho["filetype"] != 2:
        raise VerifyError(f"Expected Mach-O MH_EXECUTE (2), got {macho['filetype']}")

    dylinker = None
    dylibs: list[str] = []
    dyld_info_off = None
    symtab_info = None
    cs_info = None

    for lc in macho["load_commands"]:
        cmd = lc["cmd"]
        off = lc["offset"]
        if cmd == 0x0E:  # LC_LOAD_DYLINKER
            str_off = struct.unpack_from("<I", data, off + 8)[0]
            dylinker, _ = read_cstr(data[: off + lc["size"]], off + str_off)
        elif cmd == 0x0C:  # LC_LOAD_DYLIB
            str_off = struct.unpack_from("<I", data, off + 8)[0]
            d_name, _ = read_cstr(data[: off + lc["size"]], off + str_off)
            dylibs.append(d_name)
        elif cmd == 0x80000022:  # LC_DYLD_INFO_ONLY
            rebase_off, rebase_sz, bind_off, bind_sz, weak_off, weak_sz, lazy_off, lazy_sz, exp_off, exp_sz = (
                struct.unpack_from("<IIIIIIIIII", data, off + 8)
            )
            dyld_info_off = (bind_off, bind_sz)
        elif cmd == 0x02:  # LC_SYMTAB
            symoff, nsyms, stroff, strsize = struct.unpack_from("<IIII", data, off + 8)
            symtab_info = (symoff, nsyms, stroff, strsize)
        elif cmd == 0x1D:  # LC_CODE_SIGNATURE
            dataoff, datasize = struct.unpack_from("<II", data, off + 8)
            cs_info = (dataoff, datasize)

    if dylinker != "/usr/lib/dyld":
        raise VerifyError(f"LC_LOAD_DYLINKER expected '/usr/lib/dyld', got {dylinker!r}")
    if "/usr/lib/libSystem.B.dylib" not in dylibs:
        raise VerifyError(f"LC_LOAD_DYLIB missing '/usr/lib/libSystem.B.dylib' (found: {dylibs})")
    if dyld_info_off is None:
        raise VerifyError("Mach-O missing LC_DYLD_INFO_ONLY (0x80000022)")
    if symtab_info is None:
        raise VerifyError("Mach-O missing LC_SYMTAB (0x02)")
    if cs_info is None:
        raise VerifyError("Mach-O missing LC_CODE_SIGNATURE (0x1D)")

    got_secs = [s for s in macho["sections"] if s["segname"] == "__DATA" and s["sectname"] == "__got"]
    stub_secs = [s for s in macho["sections"] if s["segname"] == "__TEXT" and s["sectname"] == "__stubs"]
    if not got_secs:
        raise VerifyError("Mach-O missing __DATA,__got section")
    if not stub_secs:
        raise VerifyError("Mach-O missing __TEXT,__stubs section")
    got_sec = got_secs[0]
    stub_sec = stub_secs[0]
    if (got_sec["flags"] & 0xFF) != 0x6:
        raise VerifyError(f"__DATA,__got expected S_NON_LAZY_SYMBOL_POINTERS (0x6), got 0x{got_sec['flags'] & 0xFF:x}")
    if got_sec["size"] < 24:
        raise VerifyError(f"__DATA,__got size too small ({got_sec['size']} < 24)")
    if stub_sec["size"] < 36:
        raise VerifyError(f"__TEXT,__stubs size too small ({stub_sec['size']} < 36)")

    bind_off, bind_sz = dyld_info_off
    binds = decode_dyld_bind_opcodes(data[bind_off : bind_off + bind_sz])
    data_segs = [s for s in macho["segments"] if s["segname"] == "__DATA"]
    data_seg_idx = data_segs[0]["index"] if data_segs else 2
    if data_seg_idx != 2:
        raise VerifyError(f"Expected __DATA seg_index == 2, got {data_seg_idx}")

    bound_syms = {b["symbol"]: b for b in binds}
    for req_sym in ("_dlopen", "_dlsym", "_dlclose"):
        if req_sym not in bound_syms:
            raise VerifyError(f"LC_DYLD_INFO_ONLY bind opcodes missing '{req_sym}' (found: {list(bound_syms.keys())})")
        if bound_syms[req_sym]["seg_index"] != 2:
            raise VerifyError(
                f"Bind for '{req_sym}' expected seg_index == 2 (__DATA), got {bound_syms[req_sym]['seg_index']}"
            )

    symoff, nsyms, stroff, strsize = symtab_info
    strtab = data[stroff : stroff + strsize]
    sym_names: dict[str, int] = {}
    for i in range(nsyms):
        n_strx, n_type, n_sect, n_desc, n_value = struct.unpack_from("<IBBHQ", data, symoff + i * 16)
        name, _ = read_cstr(strtab, n_strx)
        if name:
            sym_names[name] = n_type
    for req_sym in ("_dlopen", "_dlsym", "_dlclose"):
        if req_sym not in sym_names:
            raise VerifyError(f"LC_SYMTAB missing '{req_sym}'")
        if (sym_names[req_sym] & 0x0F) != 0x01:
            raise VerifyError(f"LC_SYMTAB symbol '{req_sym}' expected N_EXT|N_UNDF (0x01), got 0x{sym_names[req_sym]:02x}")

    sig_res = verify_macho_code_signature(data, cs_info[0], cs_info[1])
    return {
        "dylinker": dylinker,
        "dylibs": dylibs,
        "binds": list(bound_syms.keys()),
        "code_signature": sig_res,
    }


# =============================================================================
# CLI Orchestration
# =============================================================================


def build_cli_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(
        description="Verify Ling-Lang binary structures & compiler features (PE/PDB, ELF/DWARF, SIMD/XMM/NEON, ELF/Mach-O Dynamic FFI)."
    )
    p.add_argument("--compiler", help="Path to ling compiler executable (default: dist/ling_dev.exe or bootstrap/seed/ling_win64.exe)")
    p.add_argument("--all", action="store_true", help="Run all 5 binary feature verification suites")
    p.add_argument("--check-pe-debug", action="store_true", help="Verify R3 Win64 PE32+ RSDS + MSF 7.00 .pdb + .sym")
    p.add_argument("--check-elf-debug", action="store_true", help="Verify R3 ELF64 & ELF-ARM64 .symtab + DWARF v4 .debug_line")
    p.add_argument("--check-simd", action="store_true", help="Verify R4 XMM6..XMM15 / D8..D15 coloring & SSE2/NEON vector opcodes")
    p.add_argument("--check-elf-dyn", action="store_true", help="Verify R5 ELF64 & ELF-ARM64 PT_INTERP + GOT/PLT + trampoline")
    p.add_argument("--check-macho-dyn", action="store_true", help="Verify R5 Mach-O ARM64 LC_DYLD_INFO_ONLY + __DATA,__got + CS SHA-256")

    # Optional pre-built artifact overrides for isolated milestone testing
    p.add_argument("--pe-debug", help="Pre-built --debug PE32+ executable path")
    p.add_argument("--pe-release", help="Pre-built non-debug PE32+ executable path")
    p.add_argument("--elf64-debug", help="Pre-built --debug ELF64 executable path")
    p.add_argument("--elf64-release", help="Pre-built non-debug ELF64 executable path")
    p.add_argument("--elf-arm64-debug", help="Pre-built --debug ELF-ARM64 executable path")
    p.add_argument("--elf-arm64-release", help="Pre-built non-debug ELF-ARM64 executable path")
    p.add_argument("--simd-source", help="Source .ling file for SIMD & RegAlloc checks")
    p.add_argument("--simd-pe", help="Pre-built PE32+ executable for SIMD check")
    p.add_argument("--simd-elf64", help="Pre-built ELF64 executable for SIMD check")
    p.add_argument("--simd-arm64", help="Pre-built ARM64 (ELF or Mach-O) executable for SIMD check")
    p.add_argument("--elf64-dyn", help="Pre-built dynamic ELF64 executable path")
    p.add_argument("--elf64-static", help="Pre-built static ELF64 executable path")
    p.add_argument("--elf-arm64-dyn", help="Pre-built dynamic ELF-ARM64 executable path")
    p.add_argument("--elf-arm64-static", help="Pre-built static ELF-ARM64 executable path")
    p.add_argument("--macho-dyn", help="Pre-built dynamic Mach-O ARM64 executable path")
    return p


def main(argv: list[str] | None = None) -> int:
    parser = build_cli_parser()
    args = parser.parse_args(argv)

    run_pe_dbg = args.all or args.check_pe_debug
    run_elf_dbg = args.all or args.check_elf_debug
    run_simd = args.all or args.check_simd
    run_elf_dyn = args.all or args.check_elf_dyn
    run_macho_dyn = args.all or args.check_macho_dyn

    if not any((run_pe_dbg, run_elf_dbg, run_simd, run_elf_dyn, run_macho_dyn)):
        parser.print_help()
        return 2

    compiler: Path | None = None
    needs_build = any(
        [
            run_pe_dbg and not args.pe_debug,
            run_elf_dbg and (not args.elf64_debug or not args.elf_arm64_debug),
            run_simd and (not args.simd_pe or not args.simd_elf64 or not args.simd_arm64 or not args.simd_source),
            run_elf_dyn and (not args.elf64_dyn or not args.elf_arm64_dyn),
            run_macho_dyn and not args.macho_dyn,
        ]
    )
    if needs_build or args.compiler:
        compiler = default_compiler_path(args.compiler)

    with tempfile.TemporaryDirectory(prefix="ling_bin_verify_") as tmpdir_str:
        tmp = Path(tmpdir_str)
        failures: list[str] = []

        def report_pass(label: str, detail: dict[str, Any]) -> None:
            print(f"[PASS] {label}: {json.dumps(detail, ensure_ascii=False)}")

        def report_fail(label: str, exc: Exception) -> None:
            msg = f"[FAIL] {label}: {exc}"
            print(msg, file=sys.stderr)
            failures.append(msg)

        if run_pe_dbg:
            try:
                if args.pe_debug:
                    dbg_exe = Path(args.pe_debug)
                    rel_exe = Path(args.pe_release) if args.pe_release else None
                else:
                    src = resolve_example(["examples/31_堆栈回溯与布尔一致.ling"])
                    dbg_exe = tmp / "dbg_win64.exe"
                    rel_exe = tmp / "rel_win64.exe"
                    assert compiler is not None
                    run_ling(compiler, ["build", str(src), "--backend", "stage7", "--debug", "--no-cache", "-o", str(dbg_exe)])
                    run_ling(compiler, ["build", str(src), "--backend", "stage7", "--no-cache", "-o", str(rel_exe)])
                res = verify_pe_debug_pair(dbg_exe, rel_exe)
                report_pass("PE32+ Debug (RSDS + MSF 7.00 PDB + .sym)", res)
            except Exception as exc:
                report_fail("PE32+ Debug", exc)

        if run_elf_dbg:
            for arch_name, backend, machine, d_arg, r_arg in (
                ("ELF64", "elf64", 62, args.elf64_debug, args.elf64_release),
                ("ELF-ARM64", "elf-arm64", 183, args.elf_arm64_debug, args.elf_arm64_release),
            ):
                try:
                    if d_arg:
                        dbg_elf = Path(d_arg)
                        rel_elf = Path(r_arg) if r_arg else None
                    else:
                        src = resolve_example(["examples/31_堆栈回溯与布尔一致.ling"])
                        dbg_elf = tmp / f"dbg_{backend}"
                        rel_elf = tmp / f"rel_{backend}"
                        assert compiler is not None
                        run_ling(compiler, ["build", str(src), "--backend", backend, "--debug", "--no-cache", "-o", str(dbg_elf)])
                        run_ling(compiler, ["build", str(src), "--backend", backend, "--no-cache", "-o", str(rel_elf)])
                    res = verify_elf_debug_binary(dbg_elf, machine, rel_elf)
                    report_pass(f"{arch_name} Debug (.symtab + DWARF v4 .debug_line)", res)
                except Exception as exc:
                    report_fail(f"{arch_name} Debug", exc)

        if run_simd:
            try:
                simd_src = (
                    Path(args.simd_source)
                    if args.simd_source
                    else resolve_example(["examples/34_浮点着色与SIMD向量加速.ling"])
                )
                assert compiler is not None
                regs = verify_simd_ir(compiler, simd_src)

                pe_simd = Path(args.simd_pe) if args.simd_pe else tmp / "simd_win64.exe"
                elf_simd = Path(args.simd_elf64) if args.simd_elf64 else tmp / "simd_elf64"
                arm_simd = Path(args.simd_arm64) if args.simd_arm64 else tmp / "simd_arm64"
                if not args.simd_pe:
                    run_ling(compiler, ["build", str(simd_src), "--backend", "stage7", "--no-cache", "-o", str(pe_simd)])
                if not args.simd_elf64:
                    run_ling(compiler, ["build", str(simd_src), "--backend", "elf64", "--no-cache", "-o", str(elf_simd)])
                if not args.simd_arm64:
                    run_ling(compiler, ["build", str(simd_src), "--backend", "elf-arm64", "--no-cache", "-o", str(arm_simd)])

                pe_res = scan_x64_sse2_and_xmm(extract_x64_text_bytes(pe_simd))
                elf_res = scan_x64_sse2_and_xmm(extract_x64_text_bytes(elf_simd))
                arm_res = scan_arm64_fp_and_neon(extract_arm64_text_bytes(arm_simd))
                report_pass(
                    "SIMD & Float Register Coloring (XMM6..XMM15 / D8..D15 + SSE2/NEON)",
                    {"ir_regs": regs, "stage7": pe_res, "elf64": elf_res, "arm64": arm_res},
                )
            except Exception as exc:
                report_fail("SIMD & Float Register Coloring", exc)

        if run_elf_dyn:
            for arch_name, backend, machine, dyn_arg, st_arg in (
                ("ELF64", "elf64", 62, args.elf64_dyn, args.elf64_static),
                ("ELF-ARM64", "elf-arm64", 183, args.elf_arm64_dyn, args.elf_arm64_static),
            ):
                try:
                    if dyn_arg:
                        dyn_bin = Path(dyn_arg)
                        st_bin = Path(st_arg) if st_arg else None
                    else:
                        dyn_src = resolve_example(["examples/35_跨平台动态链接与GUI结构.ling"])
                        st_src = resolve_example(["examples/31_堆栈回溯与布尔一致.ling"])
                        dyn_bin = tmp / f"dyn_{backend}"
                        st_bin = tmp / f"static_{backend}"
                        assert compiler is not None
                        run_ling(compiler, ["build", str(dyn_src), "--backend", backend, "--no-cache", "-o", str(dyn_bin)])
                        run_ling(compiler, ["build", str(st_src), "--backend", backend, "--no-cache", "-o", str(st_bin)])
                    res = verify_elf_dynamic_binary(dyn_bin, machine, st_bin)
                    report_pass(f"{arch_name} Dynamic Linking (PT_INTERP + GOT/PLT + mprotect trampoline)", res)
                except Exception as exc:
                    report_fail(f"{arch_name} Dynamic Linking", exc)

        if run_macho_dyn:
            try:
                if args.macho_dyn:
                    macho_bin = Path(args.macho_dyn)
                else:
                    dyn_src = resolve_example(["examples/35_跨平台动态链接与GUI结构.ling"])
                    macho_bin = tmp / "dyn_macho_arm64"
                    assert compiler is not None
                    run_ling(compiler, ["build", str(dyn_src), "--backend", "macho-arm64", "--no-cache", "-o", str(macho_bin)])
                res = verify_macho_dynamic_binary(macho_bin)
                report_pass("Mach-O ARM64 Dynamic Linking (dyld + LC_DYLD_INFO_ONLY + __got + CS SHA-256)", res)
            except Exception as exc:
                report_fail("Mach-O ARM64 Dynamic Linking", exc)

        if failures:
            return 1
        return 0


if __name__ == "__main__":
    raise SystemExit(main())
