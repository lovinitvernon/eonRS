#!/usr/bin/env python3
"""Reproduce AS v1.4 atlas Thumb ISA/boundary corrections using Capstone.

Seeds are the ARM reset entry, indexed PUSH prologues, and aligned ARM PUSH
{...,lr} prologues in .text. Follow direct branches/calls and fallthrough, stop
at returns/dynamic PC writes, and consult verified recovered switch targets.
An entry is changed to ARM only if reached in ARM and not reached in Thumb.
The small reviewed override list handles literal-pool boundaries and ARM blocks
behind indirect control flow. All output is pinned to the exact input hashes.
No files in oras-decomp are modified.
"""
import argparse
import collections
import csv
import hashlib
import io
import json
from pathlib import Path

from capstone import Cs, CS_ARCH_ARM, CS_MODE_ARM, CS_MODE_THUMB, CS_GRP_INT
from capstone.arm import (ARM_INS_B, ARM_INS_BL, ARM_INS_BLX, ARM_INS_BX,
    ARM_INS_LDM, ARM_INS_LDMDA, ARM_INS_LDMDB, ARM_INS_LDMIB, ARM_INS_POP,
    ARM_INS_SVC, ARM_OP_IMM, ARM_OP_REG, ARM_REG_PC, ARM_CC_AL, ARM_CC_INVALID)

# Original address -> (corrected start, ISA, aligned first-word bytes, evidence).
# These are AS 1.4 byte-reviewed exceptions, not a permissive decode fallback.
REVIEWED = {
    0x130014: (0x13001C, "arm", "14ac6200", "two literals after POP-PC then ARM PUSH prologue"),
    0x2E0064: (0x2E0064, "arm", "00c0a0e3", "ARM MOV-IP in STR-R4-SP prologue body at 002E0058"),
    0x3E1EB0: (0x3E1EB0, "arm", "a715feeb", "ARM BL followed by VFP VMOV and ARM MOV operands"),
    0x3E3630: (0x3E3630, "arm", "1c00a0e3", "ARM MOV-NOP-B block following ARM BL at 003E362C"),
    0x43005E: (0x430060, "arm", "44fa5d00", "last literal halfword followed by aligned ARM PUSH prologue"),
    0x45636E: (0x45636C, "arm", "0210a013", "second halfword of ARM MOVNE in CMPNE-STRBNE-BEQ block"),
    0x456460: (0x456460, "arm", "005efceb", "ARM BL between ARM stack load and LDR-LDRB-ADD block"),
    0x456574: (0x456574, "arm", "0b34f3eb", "ARM BL-CMP-NOP-BLNE block"),
    0x456E48: (0x456E48, "arm", "06b1a0e1", "ARM LSL-ADD-LDR-CMP-BEQ block"),
    0x457264: (0x457264, "arm", "680ab0ee", "ARM VFP VMOV between stack loads and ARM BLX-R2"),
    0x457460: (0x457460, "arm", "060000ea", "ARM B in MOV-B switch case block"),
    0x4FFFFE: (0x4FFFFC, "data", "24f35300", "pointer table words spanning 004FFFF0-0050003C"),
    0x50004E: (0x50004C, "data", "1ce52600", "pointer table words spanning 00500040-00500060"),
    0x525264: (0x525264, "arm", "c30afcee", "ARM VCVT-VMOV-VMLA VFP block"),
}

def main():
    repo = Path(__file__).resolve().parents[1]
    ap = argparse.ArgumentParser()
    ap.add_argument("--decomp", type=Path, default=repo.parent / "oras-decomp")
    ap.add_argument("--jump-tables", type=Path, default=repo / ".cache/jump_tables.json")
    ap.add_argument("--out", type=Path, default=repo / "config/as-v1.4/thumb_atlas_corrections.csv")
    args = ap.parse_args()
    orig = args.decomp / "orig/as-v1.4"
    binary = (orig / "exefs/code.bin").read_bytes()
    header = (orig / "exheader.bin").read_bytes()
    base = int.from_bytes(header[0x10:0x14], "little")
    end = base + int.from_bytes(header[0x18:0x1C], "little")
    csv_bytes = (args.decomp / "config/as-v1.4/functions.csv").read_bytes()
    rows = list(csv.DictReader(io.StringIO(csv_bytes.decode())))
    decoders = {False: Cs(CS_ARCH_ARM, CS_MODE_ARM), True: Cs(CS_ARCH_ARM, CS_MODE_THUMB)}
    for decoder in decoders.values():
        decoder.detail = True
    table_bytes = args.jump_tables.read_bytes()
    tables = {t["dispatch_address"]: t["targets"] for t in json.loads(table_bytes)["jump_tables"]
              if t["module"] == "main" and t["verified"]}
    pending = [(base, False)]
    seen, evidence = {}, {}
    for row in rows:
        if row["module"] != "code.bin":
            continue
        addr = int(row["start"], 16)
        word = int.from_bytes(binary[addr-base:addr-base+4], "little")
        if row["mode"] == "arm" and addr % 4 == 0 and word & 0xFFFF0000 == 0xE92D0000:
            pending.append((addr, False))
        if row["mode"] == "thumb" and word & 0xFE00 == 0xB400:
            pending.append((addr, True))
    for offset in range(0, end-base-4, 4):
        word = int.from_bytes(binary[offset:offset+4], "little")
        if word & 0xFFFF4000 == 0xE92D4000:
            pending.append((base+offset, False))

    def visit(target, thumb, source):
        pending.append((target, thumb))
        evidence.setdefault((target, thumb), source)

    while pending:
        addr, thumb = pending.pop()
        if (addr, thumb) in seen or not base <= addr < end:
            continue
        ins = next(decoders[thumb].disasm(binary[addr-base:addr-base+4], addr, count=1), None)
        if ins is None or (thumb and ins.size == 4 and ins.id not in (ARM_INS_BL, ARM_INS_BLX)):
            continue
        seen[addr, thumb] = ins.size
        if not thumb:
            for target in tables.get(addr, []):
                visit(target, False, addr)
        next_addr = addr + ins.size
        conditional = ins.cc not in (ARM_CC_AL, ARM_CC_INVALID)
        if ins.id in (ARM_INS_B, ARM_INS_BL, ARM_INS_BLX) and ins.operands[0].type == ARM_OP_IMM:
            visit(ins.operands[0].imm & 0xFFFFFFFF, not thumb if ins.id == ARM_INS_BLX else thumb, addr)
            if ins.id != ARM_INS_B or conditional:
                visit(next_addr, thumb, addr)
        elif ((ins.id in (ARM_INS_LDM, ARM_INS_LDMDA, ARM_INS_LDMDB, ARM_INS_LDMIB, ARM_INS_POP)
               and any(o.type == ARM_OP_REG and o.reg == ARM_REG_PC for o in ins.operands))
              or ins.id == ARM_INS_BX
              or (ins.operands and ins.operands[0].type == ARM_OP_REG and ins.operands[0].reg == ARM_REG_PC)):
            if conditional:
                visit(next_addr, thumb, addr)
        elif ins.id == ARM_INS_SVC or not ins.group(CS_GRP_INT):
            visit(next_addr, thumb, addr)

    corrections = []
    counts = collections.Counter()
    for row in rows:
        if row["module"] != "code.bin" or row["mode"] != "thumb":
            continue
        addr, size = int(row["start"], 16), int(row["body"])
        arm, thumb = (addr & ~3, False) in seen, (addr, True) in seen
        assert not (arm and thumb), f"conflicting ISA evidence at {addr:08X}"
        if addr in REVIEWED:
            corrected, mode, expected, reason = REVIEWED[addr]
            assert binary[(addr & ~3)-base:(addr & ~3)-base+4].hex() == expected
            source = corrected
        elif arm:
            corrected, mode = addr & ~3, "arm"
            source = evidence.get((corrected, False), corrected)
            reason = "ARM instruction reached from prologue or reset control flow"
        else:
            counts["remaining_thumb"] += 1
            continue
        corrected_size = ((addr + size + 3) & ~3) - corrected
        counts[mode] += 1
        if corrected != addr:
            counts["boundary_changes"] += 1
        digest = hashlib.sha256(binary[addr-base:addr-base+size]).hexdigest()
        corrections.append([f"{addr:08X}", size, f"{corrected:08X}", corrected_size, mode,
                            f"{source:08X}", binary[source-base:source-base+4].hex(), reason, digest])
    args.out.parent.mkdir(parents=True, exist_ok=True)
    with args.out.open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["original", "size", "corrected", "corrected_size", "mode", "evidence_address",
                         "evidence_word", "reason", "body_sha256"])
        writer.writerows(corrections)
    metadata = {"code_sha256": hashlib.sha256(binary).hexdigest(),
                "functions_sha256": hashlib.sha256(csv_bytes).hexdigest(),
                "jump_tables_sha256": hashlib.sha256(table_bytes).hexdigest(), "counts": dict(counts)}
    args.out.with_suffix(".json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(json.dumps(metadata, indent=2))

if __name__ == "__main__":
    main()
