#!/usr/bin/env python3
"""Cross-check `eonrs_diff::arm_ref` against `unicorn-engine` (ARMv6K / ARM1176) on:
  1. The 20 matched leaf ARM functions from Alpha Sapphire v1.4 (10 trials each = 200 runs)
  2. 200 random ARMv6K instruction sequences (data-processing, shifts, MUL/MLA, LDR/STR/H/B/SB/SH,
     LDM/STM, CLZ, SXTH/UXTH/SXTB/UXTB, conditionals).
Compares ALL r0..r14 registers, N/Z/C/V CPSR flags, and guest memory.
"""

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
    UC_ARM_REG_CPSR, UC_CPU_ARM_1176,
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


def run_unicorn(entry_addr: int, code: bytes, regs: list[int], flags: tuple[bool, bool, bool, bool], mem_bytes: bytes):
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
    mu.reg_write(UC_ARM_REG_CPSR, cpsr)

    mu.emu_start(entry_addr, RETURN_SENTINEL, count=4096)

    out_r = [mu.reg_read(rid) & 0xFFFFFFFF for rid in UC_REGS]
    out_cpsr = mu.reg_read(UC_ARM_REG_CPSR)
    out_flags = (
        bool((out_cpsr >> 31) & 1),
        bool((out_cpsr >> 30) & 1),
        bool((out_cpsr >> 29) & 1),
        bool((out_cpsr >> 28) & 1),
    )
    out_mem = bytes(mu.mem_read(RAM_BASE, RAM_SIZE))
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


def main():
    repo = Path(__file__).resolve().parents[1]
    runner = repo / "target" / "debug" / "arm_ref_runner.exe"
    if not runner.is_file():
        runner = repo / "target" / "release" / "arm_ref_runner.exe"
    if not runner.is_file():
        print("Build arm_ref_runner first: cargo build -p eonrs-diff --bin arm_ref_runner")
        sys.exit(1)

    orig_dir = Path(os.environ.get("ORAS_ORIG_DIR", r"e:\Projects\oras-decomp\orig\as-v1.4"))
    proc = subprocess.Popen(
        [str(runner)],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
    )

    def run_ref(entry_addr, code, regs, flags, mem_bytes):
        req = {
            "entry_addr": entry_addr,
            "code_hex": code.hex(),
            "r": regs,
            "n": flags[0], "z": flags[1], "c": flags[2], "v": flags[3],
            "mem_base": RAM_BASE,
            "mem_hex": mem_bytes.hex(),
        }
        proc.stdin.write(json.dumps(req) + "\n")
        proc.stdin.flush()
        resp = json.loads(proc.stdout.readline())
        assert resp["ok"], f"arm_ref error: {resp['error']}"
        return resp["r"], (resp["n"], resp["z"], resp["c"], resp["v"]), bytes.fromhex(resp["mem_hex"])

    rng = random.Random(0x5EED_0005)

    # Part 1: 20 matched leaf functions (10 trials each = 200 runs)
    cro_cache = {}
    fn_agreed = 0
    fn_mismatches = []
    for mod, addr, sz, sym, kind in MATCHED_20:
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
    for s_idx in range(200):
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

    proc.stdin.close()
    proc.wait()

    print(f"=== Step 5(a): arm_ref vs Unicorn 2.1.4 (ARM1176) ===")
    print(f"  20 matched leaf functions (10 trials each): {fn_agreed} / {len(MATCHED_20)} agreed")
    print(f"  200 random ARMv6K instruction sequences   : {seq_agreed} / 200 agreed")
    if fn_mismatches:
        print("  Function mismatches:", fn_mismatches[:5])
    if seq_mismatches:
        print("  Sequence mismatches (first 5):", seq_mismatches[:5])
    sys.exit(0 if fn_agreed == len(MATCHED_20) and seq_agreed == 200 else 1)


if __name__ == "__main__":
    main()
