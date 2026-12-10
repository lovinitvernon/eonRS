#!/usr/bin/env python3
"""Cross-check `eonrs_diff::arm_ref` against `unicorn-engine` (ARMv6K / ARM1176) on:
  1. The 20 matched leaf ARM functions from Alpha Sapphire v1.4 (10 trials each = 200 runs)
  2. 200 random ARMv6K instruction sequences (data-processing, shifts, MUL/MLA, LDR/STR/H/B/SB/SH,
     LDM/STM, CLZ, SXTH/UXTH/SXTB/UXTB, conditionals).
  3. 200 random VFPv2 sequences (every supported VFP form, NaN/inf/denormal/-0 inputs,
     random FPSCR RMode/FZ/DN), comparing d0..d15 and FPSCR bit-for-bit as well.
Compares ALL r0..r14 registers, N/Z/C/V CPSR flags, and guest memory.

  4. 200 random Thumb-1 sequences, including BL/BLX and ARM/Thumb interworking.
  5. 200 additional random Thumb switch8 callers executing the real ARM helper.
  6. 200 random ARMv6 media/DSP sequences (parallel add/sub, SEL, SSAT/USAT(16), extends,
     REV*, PKH, USAD8, signed halfword / dual / most-significant multiplies, QADD family,
     UMAAL, MSR/MRS APSR), comparing the GE bits and the Q flag as well.
Usage: verify_arm_ref_unicorn.py [--parts arm,vfp,thumb,media]
"""

import argparse
import json
import os
import random
import struct
import subprocess
import sys
from pathlib import Path

from unicorn import Uc, UC_ARCH_ARM, UC_MODE_ARM
from unicorn.arm_const import (
    UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3,
    UC_ARM_REG_R4, UC_ARM_REG_R5, UC_ARM_REG_R6, UC_ARM_REG_R7,
    UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
    UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR, UC_ARM_REG_PC,
    UC_ARM_REG_CPSR, UC_ARM_REG_D0, UC_ARM_REG_FPEXC, UC_ARM_REG_FPSCR, UC_CPU_ARM_1176,
)

UC_REGS = [
    UC_ARM_REG_R0, UC_ARM_REG_R1, UC_ARM_REG_R2, UC_ARM_REG_R3,
    UC_ARM_REG_R4, UC_ARM_REG_R5, UC_ARM_REG_R6, UC_ARM_REG_R7,
    UC_ARM_REG_R8, UC_ARM_REG_R9, UC_ARM_REG_R10, UC_ARM_REG_R11,
    UC_ARM_REG_R12, UC_ARM_REG_SP, UC_ARM_REG_LR,
]

RETURN_SENTINEL = 0xDEAD0000
RAM_BASE = 0x08000000
RAM_SIZE = 0x4000
OBJ_ADDR = RAM_BASE + 0x0100
SP_ADDR = RAM_BASE + 0x3F00

MATCHED_20 = [
    ("DllBattle", 0x000502EC, 12, "f_DllBattle_000502EC", "scalar"),
    ("DllBattle", 0x000A748C, 12, "f_DllBattle_000A748C", "scalar"),
    ("DllBattle", 0x00015D64, 20, "f_DllBattle_00015D64", "scalar"),
    ("DllBattle", 0x000CDEFC, 24, "f_DllBattle_000CDEFC", "scalar"),
    ("DllField",  0x000D9E8C, 12, "f_DllField_000D9E8C",  "scalar"),
    ("DllBattle", 0x0004660C, 28, "f_DllBattle_0004660C", "this"),
    ("DllBattle", 0x0004F578, 28, "f_DllBattle_0004F578", "this"),
    ("DllField",  0x000152A4, 28, "f_DllField_000152A4",  "this"),
    ("DllField",  0x000271B0, 28, "f_DllField_000271B0",  "this"),
    ("DllField",  0x000871F4, 28, "f_DllField_000871F4",  "this_bool"),
    ("DllField",  0x0008AED4, 28, "f_DllField_0008AED4",  "this_idx4"),
    ("DllField",  0x000D8E40, 28, "f_DllField_000D8E40",  "this"),
    ("DllBattle", 0x00003ED0, 24, "f_DllBattle_00003ED0", "this"),
    ("DllBattle", 0x0002BE58, 24, "f_DllBattle_0002BE58", "this"),
    ("DllField",  0x00026BCC, 24, "f_DllField_00026BCC",  "this"),
    ("DllField",  0x00037B0C, 24, "f_DllField_00037B0C",  "this"),
    ("DllField",  0x00039808, 24, "f_DllField_00039808",  "this_bool"),
    ("DllField",  0x0007F2E8, 24, "f_DllField_0007F2E8",  "this"),
    ("DllBattle", 0x000508A8, 20, "f_DllBattle_000508A8", "this"),
    ("DllField",  0x000E5E98, 12, "f_DllField_000E5E98",  "this_idx4"),
]


def run_unicorn(entry_addr: int, code: bytes, regs: list[int], flags: tuple[bool, bool, bool, bool], mem_bytes: bytes,
                vfp: list[int] | None = None, fpscr: int = 0, thumb: bool = False, qge: tuple[bool, int] | None = None):
    mu = Uc(UC_ARCH_ARM, UC_MODE_ARM)
    mu.ctl_set_cpu_model(UC_CPU_ARM_1176)
    code_page = entry_addr & ~0xFFF
    code_end_page = (entry_addr + len(code) + 0xFFF) & ~0xFFF
    code_map_size = max(0x1000, code_end_page - code_page)
    mu.mem_map(code_page, code_map_size)
    mu.mem_write(entry_addr, code)
    mu.mem_map(RAM_BASE, RAM_SIZE)
    mu.mem_write(RAM_BASE, mem_bytes)
    mu.mem_map(RETURN_SENTINEL, 0x1000)

    for reg_id, val in zip(UC_REGS, regs):
        mu.reg_write(reg_id, val)
    mu.reg_write(UC_ARM_REG_LR, RETURN_SENTINEL)

    n, z, c, v = flags
    base_cpsr = mu.reg_read(UC_ARM_REG_CPSR) & 0x0FFFFFFF
    cpsr = base_cpsr | (int(n) << 31) | (int(z) << 30) | (int(c) << 29) | (int(v) << 28)
    if qge is not None:
        cpsr = (cpsr & ~((1 << 27) | (0xF << 16))) | (int(qge[0]) << 27) | ((qge[1] & 0xF) << 16)
    mu.reg_write(UC_ARM_REG_CPSR, cpsr)
    if vfp is not None:
        mu.reg_write(UC_ARM_REG_FPEXC, 0x40000000)  # FPEXC.EN, otherwise every VFP op UNDEFs
        for i in range(16):
            mu.reg_write(UC_ARM_REG_D0 + i, vfp[2 * i] | (vfp[2 * i + 1] << 32))
        mu.reg_write(UC_ARM_REG_FPSCR, fpscr)

    mu.emu_start(entry_addr | int(thumb), RETURN_SENTINEL, count=4096)
    assert mu.reg_read(UC_ARM_REG_PC) == RETURN_SENTINEL, "Unicorn did not return"

    out_r = [mu.reg_read(rid) & 0xFFFFFFFF for rid in UC_REGS]
    out_cpsr = mu.reg_read(UC_ARM_REG_CPSR)
    out_flags = (
        bool((out_cpsr >> 31) & 1),
        bool((out_cpsr >> 30) & 1),
        bool((out_cpsr >> 29) & 1),
        bool((out_cpsr >> 28) & 1),
    )
    out_mem = bytes(mu.mem_read(RAM_BASE, RAM_SIZE))
    if vfp is not None:
        out_vfp = []
        for i in range(16):
            d = mu.reg_read(UC_ARM_REG_D0 + i)
            out_vfp += [d & 0xFFFFFFFF, d >> 32]
        return out_r, out_flags, out_mem, out_vfp, mu.reg_read(UC_ARM_REG_FPSCR) & 0xFFFFFFFF
    if thumb:
        return out_r, out_flags, out_mem, bool(out_cpsr & 32)
    if qge is not None:
        return out_r, out_flags, out_mem, bool((out_cpsr >> 27) & 1), (out_cpsr >> 16) & 0xF
    return out_r, out_flags, out_mem


def gen_random_arm_seq(rng: random.Random, length: int = 8) -> bytes:
    """Generate a valid random ARMv6K instruction sequence using r0..r8 (with r9=OBJ_ADDR base) + bx lr."""
    words = []
    for _ in range(length):
        cond = 0xE if rng.random() < 0.7 else rng.randint(0, 0xD)
        kind = rng.choice(["dp_imm", "dp_reg_imm", "dp_reg_reg", "mul", "ldst", "ldst_h", "ext", "clz", "pushpop"])
        if kind == "dp_imm":
            op = rng.randint(0, 15)
            s = 1 if op in (8, 9, 10, 11) else rng.randint(0, 1)
            rn = 0 if op in (13, 15) else rng.randint(0, 8)
            rd = 0 if op in (8, 9, 10, 11) else rng.randint(0, 8)
            rot = rng.randint(0, 15)
            imm8 = rng.randint(0, 255)
            w = (cond << 28) | (1 << 25) | (op << 21) | (s << 20) | (rn << 16) | (rd << 12) | (rot << 8) | imm8
        elif kind == "dp_reg_imm":
            op = rng.randint(0, 15)
            s = 1 if op in (8, 9, 10, 11) else rng.randint(0, 1)
            rn = 0 if op in (13, 15) else rng.randint(0, 8)
            rd = 0 if op in (8, 9, 10, 11) else rng.randint(0, 8)
            imm5 = rng.randint(0, 31)
            stype = rng.randint(0, 3)
            rm = rng.randint(0, 8)
            w = (cond << 28) | (op << 21) | (s << 20) | (rn << 16) | (rd << 12) | (imm5 << 7) | (stype << 5) | rm
        elif kind == "dp_reg_reg":
            op = rng.randint(0, 15)
            s = 1 if op in (8, 9, 10, 11) else rng.randint(0, 1)
            rn = 0 if op in (13, 15) else rng.randint(0, 8)
            rd = 0 if op in (8, 9, 10, 11) else rng.randint(0, 8)
            rs = rng.randint(0, 8)
            stype = rng.randint(0, 3)
            rm = rng.randint(0, 8)
            w = (cond << 28) | (op << 21) | (s << 20) | (rn << 16) | (rd << 12) | (rs << 8) | (stype << 5) | (1 << 4) | rm
        elif kind == "mul":
            acc = rng.randint(0, 1)
            s = rng.randint(0, 1)
            rd = rng.randint(0, 8)
            rn = 0 if acc == 0 else rng.randint(0, 8)
            rs = rng.randint(0, 8)
            rm = rng.randint(0, 8)
            w = (cond << 28) | (acc << 21) | (s << 20) | (rd << 16) | (rn << 12) | (rs << 8) | 0x90 | rm
        elif kind == "ldst":
            load = rng.randint(0, 1)
            byte = rng.randint(0, 1)
            rd = rng.randint(0, 8)
            off = rng.randrange(0, 0x200, 4)
            # Use r9 = OBJ_ADDR (pre-indexed, add, no writeback so r9 stays valid)
            w = (cond << 28) | (0b010 << 25) | (1 << 24) | (1 << 23) | (byte << 22) | (load << 20) | (9 << 16) | (rd << 12) | off
        elif kind == "ldst_h":
            load = rng.randint(0, 1)
            sh = rng.choice([1, 2, 3]) if load else 1
            rd = rng.randint(0, 8)
            off = rng.randrange(0, 0xFC, 2)
            w = (cond << 28) | (1 << 24) | (1 << 23) | (1 << 22) | (load << 20) | (9 << 16) | (rd << 12) | ((off >> 4) << 8) | (1 << 7) | (sh << 5) | (1 << 4) | (off & 0xF)
        elif kind == "ext":
            u = rng.randint(0, 1)
            h = rng.randint(0, 1)
            rd = rng.randint(0, 8)
            rm = rng.randint(0, 8)
            rot = rng.randint(0, 3)
            w = (cond << 28) | 0x06AF0070 | (u << 22) | (h << 20) | (rd << 12) | (rot << 10) | rm
        elif kind == "clz":
            rd = rng.randint(0, 8)
            rm = rng.randint(0, 8)
            w = (cond << 28) | 0x016F0F10 | (rd << 12) | rm
        else:  # push/pop pair preserving SP
            mask = rng.randint(1, 0x1F)
            words.append(0xE92D0000 | mask)  # push {mask}
            words.append(0xE8BD0000 | mask)  # pop {mask}
            continue
        words.append(w)
    words.append(0xE12FFF1E)  # bx lr
    return b"".join(struct.pack("<I", w) for w in words)


MEDIA_LANE_SPECIALS = [0x00, 0x01, 0x7F, 0x80, 0xFF, 0x7FFF, 0x8000, 0xFFFF, 0x7FFFFFFF, 0x80000000, 0xFFFFFFFF]


def rand_media_reg(rng: random.Random) -> int:
    """Register values biased toward lane boundaries so saturation and GE edges are hit."""
    k = rng.random()
    if k < 0.4:
        return rng.getrandbits(32)
    if k < 0.6:
        return rng.choice(MEDIA_LANE_SPECIALS)
    if k < 0.8:
        return (rng.choice([0x0000, 0x0001, 0x7FFF, 0x8000, 0xFFFF, 0x8001]) << 16) | rng.choice([0x0000, 0x0001, 0x7FFF, 0x8000, 0xFFFF, 0x7FFE])
    return int.from_bytes(bytes(rng.choice([0x00, 0x01, 0x7F, 0x80, 0xFF, 0xFE]) for _ in range(4)), "little")


def gen_random_media_seq(rng: random.Random, length: int) -> bytes:
    """Random ARMv6 media/DSP sequence on r0..r8, with flag-setting ADDS/CMP for conditions."""
    words = []
    r = lambda: rng.randint(0, 8)

    def two_distinct():
        a = r()
        b = r()
        while b == a:
            b = r()
        return a, b

    for _ in range(length):
        cond = 0xE if rng.random() < 0.75 else rng.randint(0, 0xD)
        c = cond << 28
        kind = rng.randrange(17)
        if kind == 0:
            prefix = rng.choice([1, 2, 3, 5, 6, 7])
            op = rng.choice([0, 1, 2, 3, 4, 7])
            w = c | 0x06000F10 | (prefix << 20) | (r() << 16) | (r() << 12) | (op << 5) | r()
        elif kind == 1:
            w = c | 0x06800FB0 | (r() << 16) | (r() << 12) | r()
        elif kind == 2:
            w = c | 0x06800010 | (r() << 16) | (r() << 12) | (rng.randint(0, 31) << 7) | (rng.randint(0, 1) << 6) | r()
        elif kind == 3:
            w = c | 0x06A00010 | (rng.randint(0, 1) << 22) | (rng.randint(0, 31) << 16) | (r() << 12) | (rng.randint(0, 31) << 7) | (rng.randint(0, 1) << 6) | r()
        elif kind == 4:
            w = c | 0x06A00F30 | (rng.randint(0, 1) << 22) | (rng.randint(0, 15) << 16) | (r() << 12) | r()
        elif kind == 5:
            w = c | rng.choice([0x06BF0F30, 0x06BF0FB0, 0x06FF0FB0]) | (r() << 12) | r()
        elif kind == 6:
            rn = rng.choice([15, r()])
            w = c | 0x06800070 | (rng.choice([0, 2, 3, 4, 6, 7]) << 20) | (rn << 16) | (r() << 12) | (rng.randint(0, 3) << 10) | r()
        elif kind == 7:
            ra = rng.choice([15, r()])
            w = c | 0x07800010 | (r() << 16) | (ra << 12) | (r() << 8) | r()
        elif kind == 8:
            op = rng.randint(0, 3)
            x = rng.randint(0, 1)
            if op == 2:
                hi, lo = two_distinct()
            else:
                hi, lo = r(), (0 if op == 3 or (op == 1 and x) else r())
            w = c | 0x01000080 | (op << 21) | (hi << 16) | (lo << 12) | (r() << 8) | (rng.randint(0, 1) << 6) | (x << 5) | r()
        elif kind == 9:
            long = rng.randint(0, 1)
            if long:
                hi, lo = two_distinct()
            else:
                hi, lo = r(), rng.choice([15, r()])
            w = c | 0x07000010 | (long << 22) | (hi << 16) | (lo << 12) | (r() << 8) | (rng.randint(0, 1) << 6) | (rng.randint(0, 1) << 5) | r()
        elif kind == 10:
            sub = rng.randint(0, 1)
            ra = r() if sub else rng.choice([15, r()])
            w = c | 0x07500010 | (r() << 16) | (ra << 12) | (r() << 8) | (0xC0 if sub else 0) | (rng.randint(0, 1) << 5) | r()
        elif kind == 11:
            w = c | 0x01000050 | (rng.randint(0, 3) << 21) | (r() << 16) | (r() << 12) | r()
        elif kind == 12:
            hi, lo = two_distinct()
            w = c | 0x00400090 | (hi << 16) | (lo << 12) | (r() << 8) | r()
        elif kind == 13:
            mask = rng.choice([8, 4, 12])
            if rng.random() < 0.5:
                w = c | 0x0120F000 | (mask << 16) | r()
            else:
                w = c | 0x0320F000 | (mask << 16) | (rng.randint(0, 15) << 8) | rng.randint(0, 255)
        elif kind == 14:
            rd = r()
            words.append(c | 0x010F0000 | (rd << 12))  # MRS rd, APSR
            w = 0xE1A00820 | (rd << 12) | rd  # LSR #16: keep NZCVQ / GE, drop mode bits
        elif kind == 15:
            hi, lo = two_distinct()
            w = c | 0x00800090 | (rng.randint(0, 3) << 21) | (rng.randint(0, 1) << 20) | (hi << 16) | (lo << 12) | (r() << 8) | r()
        else:
            # ADDS / SUBS / CMP rn, rm for interesting NZCV
            op = rng.choice([0x4, 0x2, 0xA])
            w = 0xE0100000 | (op << 21) | (r() << 16) | ((0 if op == 0xA else r()) << 12) | r()
        words.append(w)
    words.append(0xE12FFF1E)  # bx lr
    return b"".join(struct.pack("<I", w) for w in words)


def gen_random_thumb_seq(rng: random.Random, length: int) -> bytes:
    # r0..r5 scratch, r6 data base, r7 aligned offset. Preserve LR around calls.
    hs = [0xB500]
    for _ in range(length):
        d, n = rng.randrange(6), rng.randrange(6)
        kind = rng.randrange(19)
        if kind == 0:
            hs.append((rng.randrange(3) << 11) | (rng.randrange(32) << 6) | (n << 3) | d)
        elif kind == 1:
            hs.append(0x1800 | (rng.randrange(4) << 9) | (rng.randrange(6) << 6) | (n << 3) | d)
        elif kind == 2:
            hs.append(0x2000 | (rng.randrange(4) << 11) | (d << 8) | rng.randrange(256))
        elif kind == 3:
            hs.append(0x4000 | (rng.randrange(16) << 6) | (n << 3) | d)
        elif kind == 4:
            hs.append(0x5000 | (rng.randrange(8) << 9) | (7 << 6) | (6 << 3) | d)
        elif kind == 5:
            hs.append(0x6000 | (rng.randrange(4) << 11) | (rng.randrange(32) << 6) | (6 << 3) | d)
        elif kind == 6:
            hs.append(0x8000 | (rng.randrange(2) << 11) | (rng.randrange(32) << 6) | (6 << 3) | d)
        elif kind == 7:
            mask = rng.randrange(1, 64)
            hs += [0xB400 | mask, 0xBC00 | mask]
        elif kind == 8:
            hs += [0xB084, 0x9000 | (d << 8) | rng.randrange(4), 0x9800 | (n << 8) | rng.randrange(4), 0xB004]
        elif kind == 9:
            hs += [0xA000 | (d << 8) | rng.randrange(256), 0x4478 | n]  # ADR; add rn, pc
        elif kind == 10:
            hs.append(0x4400 | (rng.randrange(3) << 8) | (n << 3) | d)
        elif kind == 11:
            hs.append(0xB200 | (rng.randrange(4) << 6) | (n << 3) | d)
        elif kind == 12:
            hs += [0xD000 | (rng.randrange(14) << 8), 0x2000 | (d << 8) | rng.randrange(256)]
        elif kind == 13:
            hs += [0x4678, 0x3002, 0x4687]  # mov r0,pc; adds r0,2; mov pc,r0
        elif kind == 15:
            hs += [0xF000, 0xF801, 0xE001, 0x3000 | rng.randrange(256), 0x4770]
        elif kind == 16:
            # BLX immediate to an inline ARM add/bx-lr stub, then back to Thumb.
            if len(hs) & 1:
                hs.append(0x46C0)
            hs += [0xF000, 0xE802, 0xE004, 0x46C0, rng.randrange(256), 0xE280, 0xFF1E, 0xE12F]
        elif kind == 18:
            hs.append(0xBA00 | (rng.choice([0, 1, 3]) << 6) | (n << 3) | d)
        elif kind == 17:
            hs += [0x467D, 0x3507, 0x47A8, 0xE002, 0x46C0, 0x3000 | rng.randrange(256), 0x4770]
        else:
            # STM/LDM with base writeback restored through high r8.
            mask = rng.randrange(1, 64)
            hs += [0x46B0, 0xC600 | mask, 0x4646, 0xCE00 | mask, 0x4646]
    hs += [0xBD00]  # pop pc; return to ARM sentinel
    return b"".join(struct.pack("<H", h) for h in hs)


def gen_switch8_seq(rng: random.Random) -> bytes:
    # Real ARM helper at +0x100; the Thumb caller's LR addresses its inline table.
    count = rng.randint(1, 32)
    first = (8 + count + 3) & ~1
    offsets = [(first + 4 * i - 8) // 2 for i in range(count + 1)]
    rng.shuffle(offsets)
    code = bytearray(struct.pack("<4H", 0xB500, 0x0003, 0xF000, 0xE87C))
    code += bytes([count] + offsets)
    code += bytes(first - len(code))
    for _ in range(count + 1):
        code += struct.pack("<2H", 0x2000 | rng.randrange(256), 0xBD00)
    code += bytes(0x100 - len(code))
    code += struct.pack("<6I", 0xE55EC001, 0xE153000C, 0x27DE300C, 0x37DE3003, 0xE08EC083, 0xE12FFF1C)
    return bytes(code)


F32_SPECIALS = [
    0x00000000, 0x80000000, 0x7F800000, 0xFF800000, 0x7FC00000, 0xFFC00000, 0x3F800000, 0xBF800000,
    0x3F000000, 0xBF000000, 0x3FC00000, 0x40200000, 0x00800000, 0x80800000, 0x7F7FFFFF, 0xFF7FFFFF,
    0x4F000000, 0xCF000000, 0x4F800000, 0x4EFFFFFF, 0xCF000001, 0x00000001, 0x807FFFFF, 0x34000000,
]
F64_SPECIALS = [
    0x0000000000000000, 0x8000000000000000, 0x7FF0000000000000, 0xFFF0000000000000, 0x7FF8000000000000,
    0x3FF0000000000000, 0xBFF0000000000000, 0x3FE0000000000000, 0x3FF8000000000000, 0x0010000000000000,
    0x7FEFFFFFFFFFFFFF, 0x41E0000000000000, 0xC1E0000000000000, 0x41F0000000000000, 0x41DFFFFFFFC00000,
    0x0000000000000001, 0x800FFFFFFFFFFFFF, 0x47EFFFFFE0000000, 0x3810000000000000, 0x36A0000000000000,
]


def rand_f32(rng: random.Random) -> int:
    k = rng.random()
    if k < 0.30:
        return rng.choice(F32_SPECIALS)
    sign = rng.getrandbits(1) << 31
    if k < 0.40:
        return sign | 0x7F800000 | rng.randint(1, 0x3FFFFF)  # signalling NaN
    if k < 0.48:
        return sign | 0x7FC00000 | rng.getrandbits(22)  # quiet NaN with payload
    if k < 0.60:
        return sign | rng.randint(1, 0x7FFFFF)  # denormal
    if k < 0.75:
        return struct.unpack("<I", struct.pack("<f", float(rng.randint(-3000, 3000)) / rng.choice([1, 2, 4, 3])))[0]
    return sign | (rng.randint(1, 254) << 23) | rng.getrandbits(23)


def rand_f64(rng: random.Random) -> int:
    k = rng.random()
    if k < 0.30:
        return rng.choice(F64_SPECIALS) ^ (rng.getrandbits(1) << 63)
    sign = rng.getrandbits(1) << 63
    if k < 0.40:
        return sign | 0x7FF0000000000000 | rng.randint(1, (1 << 51) - 1)
    if k < 0.48:
        return sign | 0x7FF8000000000000 | rng.getrandbits(51)
    if k < 0.60:
        return sign | rng.randint(1, (1 << 52) - 1)
    if k < 0.75:
        return struct.unpack("<Q", struct.pack("<d", float(rng.randint(-3_000_000, 3_000_000)) / rng.choice([1, 2, 4, 3])))[0]
    return sign | (rng.randint(1, 2046) << 52) | rng.getrandbits(52)


def rand_vfp_bank(rng: random.Random) -> list[int]:
    bank = []
    for _ in range(16):
        if rng.random() < 0.5:
            d = rand_f64(rng)
            bank += [d & 0xFFFFFFFF, d >> 32]
        else:
            bank += [rand_f32(rng), rand_f32(rng)]
    return bank


def vfp_dp(cond: int, opc1: int, o6: int, sz: int, d: int, n: int, m: int, o7: int | None = None) -> int:
    """VFP data-processing word; d/n/m are s-indices for sz=0 or d-indices for sz=1 (n may be an opc2 field)."""
    def split(x):
        return (x, 0) if sz else (x >> 1, x & 1)
    vd, bd = split(d)
    vm, bm = split(m)
    vn, bn = split(n)
    if o7 is not None:
        bn = o7
    return ((cond << 28) | (0b1110 << 24) | ((opc1 >> 2) << 23) | (bd << 22) | ((opc1 & 3) << 20) | (vn << 16)
            | (vd << 12) | (0b101 << 9) | (sz << 8) | (bn << 7) | (o6 << 6) | (bm << 5) | vm)


def vfp_other(cond: int, opc2: int, o7: int, sz: int, d: int, m: int, d_sz: int | None = None, m_sz: int | None = None) -> int:
    d_sz = sz if d_sz is None else d_sz
    m_sz = sz if m_sz is None else m_sz
    vd, bd = (d, 0) if d_sz else (d >> 1, d & 1)
    vm, bm = (m, 0) if m_sz else (m >> 1, m & 1)
    return ((cond << 28) | 0x0EB00A40 | (bd << 22) | (opc2 << 16) | (vd << 12) | (sz << 8) | (o7 << 7)
            | (bm << 5) | vm)


def gen_random_vfp_seq(rng: random.Random, length: int) -> bytes:
    """Random VFPv2 program; r9 = OBJ_ADDR data base, r10 = OBJ_ADDR+0x400 block base, r0..r8 scratch."""
    words: list[int] = []
    literals: list[tuple[int, int]] = []  # (word index of vldr, literal slot)
    for _ in range(length):
        cond = 0xE if rng.random() < 0.75 else rng.randint(0, 0xD)
        sz = rng.randint(0, 1)
        nregs = 16 if sz else 32
        r = lambda: rng.randrange(nregs)
        kind = rng.choice(["arith", "arith", "arith", "unary", "cmp", "cmpz", "cvtf", "cvtfi", "cvtif", "vmov_core",
                           "vmov_pair", "vmov_scalar", "vmrs", "vmsr", "ldst", "ldst_lit", "block", "pushpop",
                           "vmrs_apsr"])
        if kind == "arith":
            opc1, o6 = rng.choice([(0, 0), (0, 1), (1, 0), (1, 1), (2, 0), (2, 1), (3, 0), (3, 1), (4, 0)])
            words.append(vfp_dp(cond, opc1, o6, sz, r(), r(), r()))
        elif kind == "unary":
            opc2, o7 = rng.choice([(0, 0), (0, 1), (1, 0), (1, 1)])
            words.append(vfp_other(cond, opc2, o7, sz, r(), r()))
        elif kind == "cmp":
            words.append(vfp_other(cond, 0b0100, rng.randint(0, 1), sz, r(), r()))
        elif kind == "cmpz":
            words.append(vfp_other(cond, 0b0101, rng.randint(0, 1), sz, r(), 0))
        elif kind == "cvtf":
            # sz = source precision; destination is the other one.
            words.append(vfp_other(cond, 0b0111, 1, sz, rng.randrange(32 if sz else 16), r(), d_sz=1 - sz))
        elif kind == "cvtfi":
            words.append(vfp_other(cond, 0b1000, rng.randint(0, 1), sz, r(), rng.randrange(32), m_sz=0))
        elif kind == "cvtif":
            opc2 = rng.choice([0b1100, 0b1101])
            words.append(vfp_other(cond, opc2, rng.randint(0, 1), sz, rng.randrange(32), r(), d_sz=0))
        elif kind == "vmov_core":
            s, rt, l = rng.randrange(32), rng.randint(0, 8), rng.randint(0, 1)
            words.append((cond << 28) | 0x0E000A10 | (l << 20) | ((s >> 1) << 16) | (rt << 12) | ((s & 1) << 7))
        elif kind == "vmov_pair":
            l = rng.randint(0, 1)
            rt, rt2 = rng.sample(range(9), 2)
            if sz:
                m, bm = rng.randrange(16), 0
            else:
                s = rng.randrange(31)
                m, bm = s >> 1, s & 1
            words.append((cond << 28) | 0x0C400A10 | (l << 20) | (rt2 << 16) | (rt << 12) | (sz << 8) | (bm << 5) | m)
        elif kind == "vmov_scalar":
            l, h, dn, rt = rng.randint(0, 1), rng.randint(0, 1), rng.randrange(16), rng.randint(0, 8)
            words.append((cond << 28) | 0x0E000B10 | (h << 21) | (l << 20) | (dn << 16) | (rt << 12))
        elif kind == "vmrs":
            words.append((cond << 28) | 0x0EF10A10 | (rng.randint(0, 8) << 12))
        elif kind == "vmrs_apsr":
            words.append(0xEEF1FA10)
            words.append((rng.randint(0, 0xD) << 28) | 0x02800001 | (rng.randint(0, 8) << 12) | (rng.randint(0, 8) << 16))
        elif kind == "vmsr":
            # Keep LEN/STRIDE zero: build the source in r8 first (bic r8, r8, #0x370000).
            words.append(0xE3C88837)
            words.append((cond << 28) | 0x0EE10A10 | (8 << 12))
        elif kind == "ldst":
            l, u = rng.randint(0, 1), 1
            dd = r()
            vd, bd = (dd, 0) if sz else (dd >> 1, dd & 1)
            imm8 = rng.randint(0, 0x7E)
            words.append((cond << 28) | 0x0D000A00 | (u << 23) | (bd << 22) | (l << 20) | (9 << 16) | (vd << 12)
                         | (sz << 8) | imm8)
        elif kind == "ldst_lit":
            dd = r()
            vd, bd = (dd, 0) if sz else (dd >> 1, dd & 1)
            literals.append((len(words), rng.randrange(4)))
            words.append((cond << 28) | 0x0D9F0A00 | (bd << 22) | (vd << 12) | (sz << 8))  # offset patched below
        elif kind == "block":
            l, wb = rng.randint(0, 1), rng.randint(0, 1)
            cnt = rng.randint(1, 6)
            first = rng.randrange(nregs - cnt + 1)
            vd, bd = (first, 0) if sz else (first >> 1, first & 1)
            imm8 = cnt * 2 if sz else cnt
            words.append((cond << 28) | 0x0C800A00 | (bd << 22) | (wb << 21) | (l << 20) | (10 << 16) | (vd << 12)
                         | (sz << 8) | imm8)
            if wb:
                words.append(0xE1A0A009)  # mov r10, r9 (restore base)
                words.append(0xE28AAB01)  # add r10, r10, #0x400
        else:  # vpush / vpop pair (cond AL so SP stays balanced)
            cnt = rng.randint(1, 4)
            first = rng.randrange(nregs - cnt + 1)
            vd, bd = (first, 0) if sz else (first >> 1, first & 1)
            imm8 = cnt * 2 if sz else cnt
            words.append(0xED2D0A00 | (bd << 22) | (vd << 12) | (sz << 8) | imm8)  # vpush
            first2 = rng.randrange(nregs - cnt + 1)
            vd2, bd2 = (first2, 0) if sz else (first2 >> 1, first2 & 1)
            words.append(0xECBD0A00 | (bd2 << 22) | (vd2 << 12) | (sz << 8) | imm8)  # vpop
    words.append(0xE12FFF1E)  # bx lr
    lit_base = len(words)
    for idx, slot in literals:
        pc8 = idx * 4 + 8
        off = (lit_base + slot) * 4 - pc8
        words[idx] |= off // 4
    for _ in range(5):
        words.append(rand_f32(rng))
    return b"".join(struct.pack("<I", w) for w in words)


def main():
    repo = Path(__file__).resolve().parents[1]
    # Ask cargo for the target dir: .cargo/config.local.toml or CARGO_TARGET_DIR may move it off <repo>/target.
    meta = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--manifest-path", str(repo / "Cargo.toml")],
        capture_output=True, text=True,
    )
    target = Path(json.loads(meta.stdout)["target_directory"]) if meta.returncode == 0 else repo / "target"
    runner = target / "debug" / "arm_ref_runner.exe"
    if not runner.is_file():
        runner = target / "release" / "arm_ref_runner.exe"
    if not runner.is_file():
        print("Build arm_ref_runner first: cargo build -p eonrs-diff --bin arm_ref_runner")
        sys.exit(1)

    ap = argparse.ArgumentParser()
    ap.add_argument("--parts", default="arm,vfp,thumb,media")
    parts = set(ap.parse_args().parts.split(","))

    orig_dir = Path(os.environ.get("ORAS_ORIG_DIR", repo.parent / "oras-decomp" / "orig" / "as-v1.4"))
    proc = subprocess.Popen(
        [str(runner)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )

    def run_ref(entry_addr, code, regs, flags, mem_bytes, vfp=None, fpscr=0, thumb=False, qge=None):
        req = {
            "entry_addr": entry_addr,
            "thumb": thumb,
            "code_hex": code.hex(),
            "r": regs,
            "n": flags[0], "z": flags[1], "c": flags[2], "v": flags[3],
            "mem_base": RAM_BASE,
            "mem_hex": mem_bytes.hex(),
        }
        if vfp is not None:
            req["vfp"] = vfp
            req["fpscr"] = fpscr
        if qge is not None:
            req["q"], req["ge"] = qge
        proc.stdin.write(json.dumps(req) + "\n")
        proc.stdin.flush()
        resp = json.loads(proc.stdout.readline())
        if vfp is not None:
            if not resp["ok"]:
                return None
            return (resp["r"], (resp["n"], resp["z"], resp["c"], resp["v"]), bytes.fromhex(resp["mem_hex"]),
                    resp["vfp"], resp["fpscr"])
        assert resp["ok"], f"arm_ref error: {resp['error']}"
        result = resp["r"], (resp["n"], resp["z"], resp["c"], resp["v"]), bytes.fromhex(resp["mem_hex"])
        if qge is not None:
            return result + (resp["q"], resp["ge"])
        return result + (resp["thumb"],) if thumb else result

    rng = random.Random(0x5EED_0005)

    # Part 1: 20 matched leaf functions (10 trials each = 200 runs)
    cro_cache = {}
    fn_agreed = 0
    fn_mismatches = []
    for mod, addr, sz, sym, kind in (MATCHED_20 if "arm" in parts else []):
        if mod not in cro_cache:
            cro_cache[mod] = (orig_dir / "romfs" / f"{mod}.cro").read_bytes()
        code = cro_cache[mod][addr:addr + sz]
        ok = True
        for t in range(10):
            regs = [rng.getrandbits(32) for _ in range(13)] + [SP_ADDR, RETURN_SENTINEL]
            if kind == "this":
                regs[0] = OBJ_ADDR
            elif kind == "this_bool":
                regs[0] = OBJ_ADDR
                regs[1] = t & 1
            elif kind == "this_idx4":
                regs[0] = OBJ_ADDR
                regs[1] = t % 4
            flags = tuple(bool(rng.getrandbits(1)) for _ in range(4))
            mem = rng.randbytes(RAM_SIZE)
            r_ref, f_ref, m_ref = run_ref(addr, code, regs, flags, mem)
            r_uc, f_uc, m_uc = run_unicorn(addr, code, regs, flags, mem)
            if (r_ref, f_ref, m_ref) != (r_uc, f_uc, m_uc):
                ok = False
                fn_mismatches.append((sym, t, r_ref == r_uc, f_ref == f_uc, m_ref == m_uc))
                break
        if ok:
            fn_agreed += 1

    # Part 2: 200 random ARMv6K instruction sequences
    seq_agreed = 0
    seq_mismatches = []
    for s_idx in range(200 if "arm" in parts else 0):
        code = gen_random_arm_seq(rng, length=rng.randint(6, 12))
        entry = 0x00100000
        regs = [rng.getrandbits(32) for _ in range(9)] + [OBJ_ADDR, 0, 0, 0, SP_ADDR, RETURN_SENTINEL]
        flags = tuple(bool(rng.getrandbits(1)) for _ in range(4))
        mem = rng.randbytes(RAM_SIZE)
        r_ref, f_ref, m_ref = run_ref(entry, code, regs, flags, mem)
        r_uc, f_uc, m_uc = run_unicorn(entry, code, regs, flags, mem)
        if (r_ref, f_ref, m_ref) != (r_uc, f_uc, m_uc):
            seq_mismatches.append((s_idx, code.hex(), r_ref == r_uc, f_ref == f_uc, m_ref == m_uc, f_ref, f_uc))
        else:
            seq_agreed += 1

    # Part 3: 200 random VFPv2 sequences (separate RNG so parts stay reproducible independently)
    vrng = random.Random(0x5EED_0006)
    vfp_agreed = 0
    vfp_mismatches = []
    for s_idx in range(200 if "vfp" in parts else 0):
        code = gen_random_vfp_seq(vrng, length=vrng.randint(8, 16))
        entry = 0x00100000
        regs = ([vrng.getrandbits(32) for _ in range(9)] + [OBJ_ADDR, OBJ_ADDR + 0x400, 0, 0, SP_ADDR,
                                                             RETURN_SENTINEL])
        flags = tuple(bool(vrng.getrandbits(1)) for _ in range(4))
        mem = vrng.randbytes(RAM_SIZE)
        vfp = rand_vfp_bank(vrng)
        # Random RMode (23:22), FZ (24), DN (25), NZCV and cumulative flags; LEN/STRIDE stay zero.
        fpscr = (vrng.getrandbits(32) & 0xF3C0009F) if vrng.random() < 0.8 else 0
        ref = run_ref(entry, code, regs, flags, mem, vfp, fpscr)
        uc = run_unicorn(entry, code, regs, flags, mem, vfp, fpscr)
        if ref is not None and tuple(ref) == tuple(uc):
            vfp_agreed += 1
            continue
        detail = {"idx": s_idx, "code": code.hex(), "fpscr_in": hex(fpscr)}
        if ref is None:
            detail["arm_ref_error"] = True
        else:
            names = ["r", "flags", "mem", "vfp", "fpscr"]
            detail["differs"] = [n for n, a, b in zip(names, ref, uc) if a != b]
            detail["vfp_diff"] = [(i, hex(a), hex(b)) for i, (a, b) in enumerate(zip(ref[3], uc[3])) if a != b][:4]
            detail["fpscr"] = (hex(ref[4]), hex(uc[4]))
        vfp_mismatches.append(detail)

    trng = random.Random(0x5EED_0007)
    thumb_agreed = 0
    thumb_mismatches = []
    for idx in range(200 if "thumb" in parts else 0):
        code = gen_random_thumb_seq(trng, trng.randint(15, 35))
        regs = [trng.getrandbits(32) for _ in range(6)] + [OBJ_ADDR, trng.randrange(0, 128, 4)] + [0] * 5 + [SP_ADDR, RETURN_SENTINEL]
        flags = tuple(bool(trng.getrandbits(1)) for _ in range(4))
        mem = trng.randbytes(RAM_SIZE)
        ref = run_ref(0x100000, code, regs, flags, mem, thumb=True)
        uc = run_unicorn(0x100000, code, regs, flags, mem, thumb=True)
        if ref == uc:
            thumb_agreed += 1
        else:
            thumb_mismatches.append((idx, code.hex(), [name for name,a,b in zip(["regs", "flags", "mem", "thumb"], ref, uc) if a != b]))

    switch_agreed = 0
    switch_mismatches = []
    for idx in range(200 if "thumb" in parts else 0):
        code = gen_switch8_seq(trng)
        regs = [trng.getrandbits(32) for _ in range(13)] + [SP_ADDR, RETURN_SENTINEL]
        count = code[8]
        regs[0] = trng.choice([0, count - 1, count, count + 1, 0xFFFFFFFF, trng.randrange(count + 1)])
        flags = tuple(bool(trng.getrandbits(1)) for _ in range(4))
        mem = trng.randbytes(RAM_SIZE)
        ref = run_ref(0x100000, code, regs, flags, mem, thumb=True)
        uc = run_unicorn(0x100000, code, regs, flags, mem, thumb=True)
        if ref == uc:
            switch_agreed += 1
        else:
            switch_mismatches.append((idx, regs[0], code.hex()))

    mrng = random.Random(0x5EED_0008)
    media_agreed = 0
    media_mismatches = []
    for idx in range(200 if "media" in parts else 0):
        code = gen_random_media_seq(mrng, mrng.randint(8, 16))
        regs = [rand_media_reg(mrng) for _ in range(9)] + [OBJ_ADDR, 0, 0, 0, SP_ADDR, RETURN_SENTINEL]
        flags = tuple(bool(mrng.getrandbits(1)) for _ in range(4))
        qge = (bool(mrng.getrandbits(1)), mrng.getrandbits(4))
        mem = mrng.randbytes(RAM_SIZE)
        ref = run_ref(0x100000, code, regs, flags, mem, qge=qge)
        uc = run_unicorn(0x100000, code, regs, flags, mem, qge=qge)
        if tuple(ref) == tuple(uc):
            media_agreed += 1
        else:
            names = ["regs", "nzcv", "mem", "q", "ge"]
            media_mismatches.append((idx, code.hex(), [n for n, a, b in zip(names, ref, uc) if a != b],
                                     [(i, hex(a), hex(b)) for i, (a, b) in enumerate(zip(ref[0], uc[0])) if a != b][:3],
                                     (ref[3], uc[3], ref[4], uc[4])))

    proc.stdin.close()
    proc.wait()

    print(f"=== arm_ref vs Unicorn 2.1.4 (ARM1176) ===")
    ok = True
    if "arm" in parts:
        print(f"  20 matched leaf functions (10 trials each): {fn_agreed} / {len(MATCHED_20)} agreed")
        print(f"  200 random ARMv6K instruction sequences   : {seq_agreed} / 200 agreed")
        if fn_mismatches:
            print("  Function mismatches:", fn_mismatches[:5])
        if seq_mismatches:
            print("  Sequence mismatches (first 5):", seq_mismatches[:5])
        ok &= fn_agreed == len(MATCHED_20) and seq_agreed == 200
    if "vfp" in parts:
        print(f"  200 random VFPv2 sequences (bit-exact d0-d15 + FPSCR): {vfp_agreed} / 200 agreed")
        for m in vfp_mismatches[:8]:
            print("   ", m)
        ok &= vfp_agreed == 200
    if "thumb" in parts:
        print(f"  200 random Thumb-1 sequences: {thumb_agreed} / 200 agreed")
        for mismatch in thumb_mismatches[:5]:
            print(mismatch)
        print(f"  200 random Thumb switch8 sequences: {switch_agreed} / 200 agreed")
        for mismatch in switch_mismatches[:5]:
            print(mismatch)
        ok &= thumb_agreed == 200 and switch_agreed == 200
    if "media" in parts:
        print(f"  200 random ARMv6 media/DSP sequences (regs, NZCV, Q, GE, memory): {media_agreed} / 200 agreed")
        for mismatch in media_mismatches[:8]:
            print("   ", mismatch)
        ok &= media_agreed == 200
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
