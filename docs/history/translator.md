# eonRS ARMv6K / Thumb-1 to Rust Static Lifter Design

> **Status:** Implemented through Step 7 (first boot); see the step sections at the end.

## 1. Pipeline Overview

The static lifter (`eonrs-lift`, planned for Step 4) consumes only the verified outputs of Steps 1–3 and emits self-contained Rust modules:

```text
User Dump (code.bin + static.crs + 145 CRO0s)   ──▶ eonrs-loader (GameImage)
Progress Atlas (atlas.sqlite3 + records/*.json) ──▶ eonrs-atlas  (AtlasData, 0 overlaps)
Recovered Switch Tables (jump_tables.json)      ──▶ eonrs-atlas  (1,738 JumpTables)
                                                         │
                                                         ▼
                                            1. Per-Function CFG Builder
                                               (ARMv6K + Thumb-1 + VFPv2 decode,
                                                jump_tables.json edges, literal pools)
                                                         │
                                                         ▼
                                            2. Minimal Typed Lifter IR
                                               (explicit PC, CPSR flags, GuestPtr loads/stores)
                                                         │
                                                         ▼
                                            3. Rust Codegen (one crate per module / shard)
                                               (calls via FunctionDispatchTable)
```

Design goals:
- **Zero dependency on `3dsrecomp` C layout:** Emitted Rust functions have one clean signature `pub fn f_<mod>_<off>(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx)`.
- **LLVM-friendly output:** Use local `u32` / `bool` temporaries inside basic blocks and spill back to `cpu` only across calls/blocks so `rustc`/`LLVM` optimizes away dead flag computations and register traffic.
- **CRO position independence:** Every CRO function is lifted using **module-relative offsets** (`0x180..`). At runtime, `RuntimeCtx` supplies the CRO's active `load_base` so PC-relative data/BSS accesses and internal relocations resolve dynamically without re-lifting.

---

## 2. Register File (`CpuState`)

3DS (ARM11 MPCore) executes **ARMv6K + Thumb-1 + VFPv2** in userland (no NEON, no Thumb-2 except 32-bit `BL`/`BLX`).

```rust
#[repr(C)]
pub struct CpuState {
    /// General-purpose registers r0..r15 (r13 = SP, r14 = LR, r15 = PC).
    pub r: [u32; 16],

    /// Unpacked CPSR condition & mode flags (see Section 3).
    pub n: bool, // Negative (bit 31)
    pub z: bool, // Zero     (bit 30)
    pub c: bool, // Carry    (bit 29)
    pub v: bool, // Overflow (bit 28)
    pub q: bool, // Sticky saturation (bit 27, QADD/QSUB/SMLAxy)
    pub thumb: bool, // T bit (bit 5)

    /// VFPv2 register bank: 32 single-precision (s0..s31) aliased as 16 double-precision (d0..d15).
    /// Stored as raw `u32` lanes to preserve exact IEEE-754 NaN payloads and bit-casts (`VMOV`).
    pub vfp: [u32; 32],
    pub fpscr: u32,

    /// ARM11 user-read-only thread ID register (`MRC p15, 0, Rt, c13, c0, 3`),
    /// pointing to the 3DS thread-local storage (TLS) block in guest memory.
    pub tpidruro: u32,

    /// Local exclusive monitor for ARMv6K `LDREX`/`STREX` (including `LDREXB`/`LDREXH`/`LDREXD`).
    pub exclusive_addr: Option<u32>,
}
```

Key conventions:
- **PC pipelining:** Inside lifted code, reading `r15` (`PC`) evaluates to the compile-time constant `insn_addr + 8` (ARM) or `insn_addr + 4` (Thumb), plus `module_base` for CROs. `cpu.r[15]` is only written on dynamic jumps, returns, or before falling back to the interpreter.
- **VFPv2 aliasing:** `s(i)` reads/writes `f32::from_bits(cpu.vfp[i])`; `d(k)` reads/writes `f64::from_bits((cpu.vfp[2*k] as u64) | ((cpu.vfp[2*k + 1] as u64) << 32))`. Keeping raw `u32` lanes avoids UB and preserves exact NaN bit patterns across `VMOV` / `VLDM` / `VSTM`.
- **VFP vector mode (`FPSCR.LEN`/`STRIDE`):** **Approximation:** every VFP data-processing op is lifted (and interpreted in `arm_ref`) as scalar. Non-zero `LEN`/`STRIDE` is not modelled; no matched or atlas function writes them, and the cross-check clears them before `VMSR`.
- **Float ABI:** the game uses hard-float AAPCS (`s0..s15`/`d0..d7` carry float arguments/results, `s16..s31`/`d8..d15` are callee-saved, e.g. `vpush {d8}` prologues). There is no softfp marshalling in lifted code.

### VFPv2 semantics (Step 6A)
- All arithmetic goes through one bit-exact softfloat core, `eonrs_runtime::vfp`, which both the lifter output and the independent `arm_ref` decoder call. It never uses host FP, so host rounding mode or FTZ/DAZ cannot leak in.
- Semantics match the ARM ARM / QEMU softfloat: FPSCR `RMode` (all 4 modes), `FZ` (denormal inputs flushed with `IDC`; tiny results flushed before rounding with `UFC`), `DN` default NaN, and NaN propagation priority (SNaN op1, SNaN op2, QNaN op1, QNaN op2, quietened).
- `VMLA`/`VMLS`/`VNMLA`/`VNMLS` round twice (multiply, then add), as VFPv2 does — they are not fused. `VMOV`/`VABS`/`VNEG` are pure bit operations.
- `VCMP` raises `IOC` only on SNaN; `VCMPE` on any NaN. `VCVT` float→int honours `RMode` or round-to-zero (the `R`/`Z` bit), saturates with `IOC`, and maps NaN to 0 with `IOC`.
- PC-relative `VLDR` literals are folded into the lifted function as constants.
- Supported: `VLDR/VSTR`, `VLDM/VSTM` (IA/DB, writeback, `VPUSH`/`VPOP`), `VMOV` (immediate excluded as VFPv3; register, core↔single, 2 core↔2 singles, 2 core↔double, core↔scalar), `VADD/VSUB/VMUL/VDIV/VNMUL/VMLA/VMLS/VNMLA/VNMLS`, `VNEG/VABS/VSQRT`, `VCMP/VCMPE` (incl. `#0`), `VMRS` (incl. `APSR_nzcv`), `VMSR`, `VCVT` f32↔f64, int↔float (signed/unsigned, `R`/`Z` rounding). VFPv3-only forms decode as `Unknown`.
- Unicorn note: the ARM1176 model rejects every VFP instruction until `FPEXC.EN` (`0x40000000`) is written.

---

## 3. CPSR Flags & Conditional Execution

### Representation
Unpacking `N`, `Z`, `C`, `V` into separate `bool` fields (rather than bit-twiddling a single `u32` `cpsr`) lets LLVM's dead-store elimination delete unused flag writes automatically whenever a later flag-setting instruction overwrites them before any read. `cpsr_u32()` / `set_cpsr_u32()` pack/unpack on `MRS`/`MSR` only.

### Exact Flag Semantics
- **Logical ops (`ANDS`, `ORRS`, `EORS`, `BICS`, `MOVS`, `MVNS`, `TST`, `TEQ`):**
  - `n = (res as i32) < 0`
  - `z = res == 0`
  - `c = shifter_carry_out` (for unshifted register or `#imm` with `rot == 0`, `c` is unchanged)
  - `v` unchanged.
- **Addition (`ADDS`, `CMN`, `ADCS`):**
  - `let (sum, carry1) = a.overflowing_add(b);` (plus `carry_in` for `ADCS`)
  - `c = carry_out`
  - `v = ((!(a ^ b)) & (a ^ res)) >> 31 != 0`
- **Subtraction (`SUBS`, `CMP`, `RSBS`, `SBCS`, `RSCS`):**
  - ARM uses **inverted borrow** (`C = 1` when *no borrow*, i.e., `a >= b` unsigned).
  - `let (res, borrow) = a.overflowing_sub(b);` → `c = !borrow`
  - `v = ((a ^ b) & (a ^ res)) >> 31 != 0`
- **VFP comparisons (`VCMP` + `VMRS APSR_nzcv, FPSCR`):**
  - `VCMP` updates `fpscr[31:28]`; `VMRS r15, fpscr` copies those 4 bits directly into `cpu.n/z/c/v`.

### Conditional Execution (`cond != AL`)
- Every ARMv6 instruction carries a 4-bit condition (`EQ..LE`).
- For a single conditional instruction (e.g., `moveq r0, #1`), emit `if cond_eq(cpu) { ... }`.
- For runs of consecutive instructions sharing the same condition (without modifying flags), group them under one `if cond(cpu) { ... }` block to keep emitted Rust clean and branch-predictor friendly.

---

## 4. Memory Access via `GuestPtr` & `GuestMemory`

All 3DS guest memory (`code.bin`, loaded CROs, linear heap, stack, TLS, shared memory) resides in a 32-bit guest address space managed by `GuestMemory`, which is **shared verbatim** with `oras-decomp` C++ overrides (see [docs/history/plan.md](plan.md)).

### `GuestPtr<T>` Abstraction
```rust
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct GuestPtr<T> {
    pub addr: u32,
    _marker: core::marker::PhantomData<T>,
}
```
- `GuestPtr<T>` is always **4 bytes** (`u32` guest virtual address), matching 3DS pointer width.
- `GuestMemory` exposes checked fast-path accessors:
  - `read_u8(addr)`, `read_u16(addr)`, `read_u32(addr)`, `read_u64(addr)`
  - `write_u8(addr, v)`, `write_u16(addr, v)`, `write_u32(addr, v)`, `write_u64(addr, v)`
  - `ptr<T>(addr: GuestPtr<T>) -> *mut T` (backed by a software page table `[Option<*mut u8>; 1 << 20]` or a reserved 4 GiB host virtual arena so fast-path loads compile to a single base+offset memory access).

### ARMv6 Memory Rules
- **Little-endian:** 3DS userland is always little-endian (`CPSR.E == 0`).
- **Unaligned accesses:** ARMv6 supports unaligned `LDR`/`STR`/`LDRH`/`STRH` natively (no ARMv5 rotation quirk when `SCTLR.U == 1`, which is standard on 3DS); `GuestMemory::read_u32` uses `read_unaligned` on page-interior accesses and splits across a 4 KiB page boundary only when `(addr & 0xFFF) > 0xFFC`.
- **Block transfers (`LDM`/`STM`/`PUSH`/`POP`/`VLDM`/`VSTM`):** Unrolled at lift time into sequential `read_u32`/`write_u32` calls on the computed base address, with base-register writeback (`!`) applied according to ARMv6 rules (handling `r15` in `LDM` as a return/branch with ARMv6 interworking `thumb = target & 1 != 0`).
- **CRO PC-relative literal pools & internal relocations:**
  - Inside `code.bin`, PC-relative `LDR Rt, [pc, #imm]` loads from `GuestMemory` at the static address (or folds read-only `.text` constants directly if the word is not relocated).
  - Inside a CRO, if the literal-pool address has an entry in `cro.internal_relocations` (`R_ARM_ABS32` pointing to segment `S` + `addend`), the lifter emits `rt.cro_seg_base(module_id, S).wrapping_add(addend)` — or reads from the already-relocated CRO image in `GuestMemory`.

---

## 5. Calls & Dispatch Through `FunctionDispatchTable`

Every inter-function control transfer routes through `FunctionDispatchTable` so that **`oras-decomp` C++ replacements**, **HLE runtime hooks**, **statically lifted Rust functions**, and the **interpreter fallback** interoperate seamlessly:

```rust
pub type LiftedFn = fn(&mut CpuState, &mut GuestMemory, &mut RuntimeCtx);

pub struct FunctionDispatchTable {
    /// Dense per-module table indexed by dense function index (for direct BL calls).
    pub by_module: Vec<Vec<LiftedFn>>,
    /// Address lookup for indirect calls (`BLX Rm`, vtable slots, `LDR pc, [...]`, CRO imports).
    /// Maps active guest virtual address -> LiftedFn (updated on CRO load/unload).
    pub by_vaddr: AddressDispatchMap,
}
```

### Resolution Priority (per `(module_id, offset)`)
1. **`oras-decomp` matched C++ override** (wrapped in an AAPCS `CpuState` trampoline, enabled via `overrides/decomp_manifest.json`)
2. **Runtime HLE / native hook** (e.g., widescreen projection hook, 60 FPS timing hook, SVC/IPC bridge)
3. **Statically lifted Rust function** (generated by `eonrs-lift`)
4. **ARMv6K/Thumb-1 interpreter fallback** (for unindexed/dynamic code or debugging)

### Call & Return Lifting Rules
- **Direct `BL target` (within same module):**
  ```rust
  cpu.r[14] = return_addr;
  rt.dispatch.call_direct(MODULE_ID, TARGET_FN_IDX, cpu, mem, rt);
  ```
- **Direct tail-call `B target` (target outside current function bounds):**
  ```rust
  return rt.dispatch.call_direct(MODULE_ID, TARGET_FN_IDX, cpu, mem, rt);
  ```
- **Indirect `BLX Rm` / `BLX label`:**
  ```rust
  let target = cpu.r[rm];
  cpu.r[14] = return_addr;
  cpu.thumb = (target & 1) != 0;
  rt.dispatch.call_vaddr(target & !1, cpu, mem, rt);
  ```
- **CRO import veneers (`ldr pc, [pc, #-4]` at `0x180+`):** Resolved at CRO load time into `by_vaddr` pointing directly to the target `(module_id, offset)` entry (which automatically hits any `oras-decomp` override on the target).
- **Function returns (`bx lr`, `pop {..., pc}`, `mov pc, lr`):** Simply `return;` in Rust — the host call stack mirrors the guest call stack for standard calls. If a `pop {..., pc}` or `bx` jumps to an address *other* than the expected `lr` (e.g., `longjmp` / coroutine / exception unwind), fall back to `rt.dispatch.call_vaddr(target, ...)`!
- **Supervisor calls (`SVC #imm`):** Emit `rt.hle_svc(imm, cpu, mem);`.

---

## 6. Jump Tables from `jump_tables.json`

The Step 2–3 recovery pass produces `jump_tables.json` covering **1,738 / 1,738 (100%)** detected ARM switch sites across `code.bin` (546) and all 145 CROs (1,192), with 16,476 validated case targets.

During CFG construction and Rust codegen:
1. When the decoder encounters a `dispatch_address` present in `jump_tables.json`:
   - It marks `[table_address, table_address + entry_count * 4)` as **non-code data** (for `ArmAbs32`) or **dispatch trampoline** (for `ArmBranchTable`), preventing the decoder from treating pointer tables as instructions.
   - It adds all `jt.targets` as intra-function basic-block leaders in the CFG.
2. At the dispatch site, instead of an opaque indirect `pc` write, the lifter emits a direct Rust `match`:
   - **For `ArmAbs32` (`ldr{cond} pc, [pc, Rm, lsl #2]`):**
     ```rust
     if cond_cc(cpu) { // or cond_ls(cpu)
         match cpu.r[rm] {
             0 => { pc = 0x0010_7630; continue; }
             1 => { pc = 0x0010_7600; continue; }
             // ...
             _ => return rt.trap_oob_switch(MODULE_ID, 0x0010_75D4, cpu.r[rm]),
         }
     }
     // fall-through to `b default` at dispatch + 4
     ```
   - **For `ArmBranchTable` (`add pc, pc, r12, lsl #2` in `f_00183EF0` / `f_0057959C`):**
     ```rust
     match cpu.r[12] {
         0 => { pc = 0x0018_3F7C; continue; }
         1 => { pc = 0x0018_3F80; continue; }
         2 => { pc = 0x0018_3F70; continue; }
         3 => { pc = 0x0018_3F70; continue; }
         _ => return rt.trap_oob_switch(MODULE_ID, 0x0018_3F5C, cpu.r[12]),
     }
     ```
   - Because LLVM lowers dense `match` expressions on a `u32` directly into native host jump tables, every 3DS switch runs at full native speed with zero runtime hash-table lookups.

---

## 7. Intra-Function Control Flow & Large Functions

- Each lifted function's basic blocks are emitted as a `let mut pc: u32 = ENTRY; loop { match pc { ... } }` state machine (or straight-line code for single-block leaf functions).
- **The 61 large ("truncated") functions** (up to ~20 KB in `f_001586E0` and ~16 KB in `DllField:0x0003C1E4`) are lifted directly from `code.bin` / CRO bytes using Step 3(c)'s byte-verified boundaries rather than host COFF disassembly, so zero instructions are dropped.
- **Thumb-1 functions (`1,191` + relabeled `[ISA REVIEW]` entries):** Decoded with a dedicated 16-bit Thumb-1 + 32-bit `BL`/`BLX` pair decoder into the exact same Lifter IR; `BX`/`BLX` updates `cpu.thumb = (target & 1) != 0` and dispatches via `FunctionDispatchTable`.

---

## 8. Verification Plan (Before Step 4 Codegen Ships)

1. **Instruction-level unit tests:** Exhaustive flag/edge-case tests (`ADDS`/`SUBS`/`RSBS`/`ADCS`/`SBCS`, barrel shifter carry-out for `LSL`/`LSR`/`ASR`/`ROR`/`RRX`, `LDM`/`STM` writeback, VFPv2 NaN/rounding/conversions).
2. **Differential lockstep against ARMv6 reference:** Run lifted Rust functions and a minimal ARMv6K reference interpreter on identical `(CpuState, GuestMemory)` snapshots and assert bit-exact register/flag/memory equality.
3. **Differential lockstep against `oras-decomp`:** Once Step 4 lifts a module, run the same snapshots against `oras-decomp` C++ overrides as specified in [docs/history/plan.md](plan.md).
4. **VFP (Step 6A):** `scripts/verify_arm_ref_unicorn.py --parts vfp` runs 200 random VFP sequences (including NaN/SNaN, ±inf, denormals, −0, and random RMode/FZ/DN) through `arm_ref` and Unicorn, comparing d0–d15 and FPSCR bit-for-bit. `tests/diff_vfp_50.rs` runs 50 VFP functions (every matched VFP function plus atlas functions picked for op coverage) lifted vs `arm_ref`. Lifted runs get B blocks and `arm_ref` gets B×(insn count) steps, so a one-sided timeout is only reported as a disagreement when it is provable.

### Thumb-1 implementation (Step 6B-1)

`eonrs_lift::lift_thumb_function` accepts halfword-aligned Thumb code and lowers
`thumb_decode::decode_thumb` output into the existing integer code generator.
Instruction widths remain 2 bytes except paired BL/BLX (4 bytes). High-register
ADD/MOV read PC+4 without word alignment; ADR and literal LDR use aligned PC+4.
MOV/ADD to PC stay in Thumb; BX/BLX and POP PC apply interworking. External calls
use the existing dispatch table, with the target ISA set in `cpu.thumb` and the
caller ISA restored on return. A function slice has one ISA; ARM and Thumb
callees are lifted separately and registered in the dispatch table.

The independent reference interpreter selects its initial ISA from `cpu.thumb`
and follows interworking within its byte range. Unsupported system instructions
and malformed long-branch pairs are rejected. No Thumb-2 support is implied.
`verify_arm_ref_unicorn.py --parts thumb` checks 200 seeded random sequences,
including mixed ARM/Thumb calls, registers, NZCV, memory, and the final T bit.
`diff_thumb.rs` compiles synthetic lifted programs and checks PC idioms, literal
pools, arithmetic, transfers, loops, long branches and interworking in both
directions without requiring game assets. Atlas-wide Thumb lifting is outside
this step.

### Atlas Thumb lifting and switch8 (Step 6B-2)

The original `functions.csv` has 1,191 Thumb-labelled records. A reproducible
Capstone control-flow audit plus byte-reviewed exceptions corrects 647 records
to ARM and two to data; 294 records also need boundary adjustments. These are
record corrections, not 647 newly discovered ARM functions: many records split
an ARM instruction or an existing function. The source atlas is not rewritten.
`config/as-v1.4/thumb_atlas_corrections.csv` preserves each original address and
size, corrected ISA/bounds, evidence word/address, explanation and body SHA-256.
The adjacent JSON pins the original binary, function CSV and jump-table inputs.
Reproduce it with `python scripts/audit_thumb_atlas.py` (requires Capstone and
the local dump plus the recovered `.cache/jump_tables.json`). Build-time hash
checks reject stale corrections rather than applying them to another dump.

All 542 remaining Thumb entries are lifted and compiled by `eonrs-diff/build.rs`.
The generated `OUT_DIR/thumb_atlas_report.csv` accounts for all 1,191 original
records; reclassified ARM/data records are not counted as Thumb lift successes.
The build fails on any remaining Thumb lift error or unaccounted record. This
step does not expand ARM instruction support for the reclassified records.

Thumb code discovery follows direct control flow instead of decoding trailing
padding or literal pools as instructions. `lift_thumb_function_with_switch8`
accepts verified common-switch8 helper addresses. The build locates the exact
six-instruction ARM helper signature (AS 1.4: `0x004F2E74`) and lowers its Thumb
BLX call, inline count/byte table, unsigned default selection, NZCV, r3, r12,
and LR effects into local dispatch. The real call site is `0x00104358` in the
function at `0x00104324`. Table destinations become reachable instruction
leaders; table bytes are never decoded as code. Malformed/truncated tables
are rejected. The independent reference implementation reads the same table
and applies the helper's instruction effects without using the lifter IR.

Validation adds 200 randomized switch8 callers with the actual ARM helper in
the code image to the existing 200 random Thumb sequences. Unicorn and the raw
reference interpreter execute those helper instructions, independently checking
the optimized helper path used by the atlas test. Synthetic compiled tests cover
case/default boundaries and flags. The atlas differential selects the 50 largest
16–256-byte PUSH-LR Thumb bodies (with the switch8 caller forced into the set)
before running any trials. It compares r0–r14, NZCV/T, 64 KiB RAM and ordered
external-call arguments/modes, using a deterministic external-call stub and
20 small-input trials per function. Of 1,000 matching trials, 900 terminate and
100 match at an identical 10,000-instruction budget, including PC. No timeout
is skipped or counted as a completed return. This is bounded differential
validation, not proof of complete game behavior or real external callee effects.

### First boot (Step 7)

**Whole-atlas lift.** `cargo lift` (`crates/eonrs-gen`) lifts every Progress Atlas record
(`functions.csv`, 74,085 records: code.bin plus all 145 CROs; ARM, Thumb and VFP) from
the player's prepared files. The generator (`crates/eonrs-gen/src/lift_all.rs`) applies
the Step 6B-2 Thumb→ARM/data corrections (hash-checked), attaches recovered jump tables,
and splits the functions into 16 shard crates (`crates/eonrs-game/shards/sNN`) so rustc
compiles them in parallel. Inputs are
`$ORAS_ORIG_DIR`, then `<data>\as-v1.4` (`$EONRS_DATA_DIR`, default `<work>\data`), then `%LOCALAPPDATA%\eonRS\data\as-v1.4`, then
`../oras-decomp/orig/as-v1.4`; without a dump (or with `EONRS_SKIP_LIFT=1`) the tables
are empty and everything still builds. See "Build workflow" below for where the output
goes and when shards recompile.

Lifting uses `lift_with_options` in boot mode:
- An instruction the lifter cannot translate becomes `rt.lift_gap(module, addr, word)`
  (a `Halt::LiftGap` stop) and is listed, with its address and a coarse class, in the
  shard's `GAPS` table. A function whose byte slice cannot be decoded at all (e.g. an
  odd-sized "ARM" record) is listed in `FAILED`. Nothing fails the build.
  ARM bodies are decoded linearly, so unreferenced trailing data in a record also
  shows up as gap sites; the boot report separates gaps in functions that actually ran.
- CRO functions are position independent: `entry_addr` stays the module offset, the
  prologue reads `let base = rt.module_base(slot)`, every materialised code/data
  address is `base + offset`, and PC-relative literal words are read from relocated
  guest memory instead of being folded.
- ARM `LDR PC, [...]` (other than `ldr pc, [sp], #4`) and `MOV PC, Rm` (other than
  `lr`) dispatch to their target instead of being treated as returns (CRO import
  veneers, tail calls through pointers).
- `MRC p15, 0, Rd, c13, c0, 3` (TPIDRURO) is decoded and reads `cpu.tpidruro`.
- In boot mode the block budget (`rt.max_blocks`) stops the run with `Halt::Budget`.
- New decodes: `LDREX`/`STREX` (+B/H/D), `CLREX`, `LDRD`/`STRD`, long multiplies, NOP-class
  hints and `PLD`. Other encodings in the multiply and misc spaces that used to alias
  ordinary data-processing or halfword instructions now decode as `Unknown`.

The atlas is not a perfect function list, so the generator also repairs entry points:
- **Derived entries.** A direct `BL`/`BLX`/`B` target, or a static-constructor target
  from the crt0 `.init_array` walk, that lands strictly inside a record becomes an extra
  entry lifted to the end of that record. The branch kind decides the ISA, because the
  record's label can be wrong (e.g. ARM→Thumb veneers inside Thumb records).
- **Fall-through extension.** If a record's last instruction (ignoring literal-pool
  words) can fall through, the slice is extended to the next unconditional terminator
  that lies past every forward branch seen (at most 16 KiB). This repairs functions
  whose tail the atlas split off as a separate, often wrongly labelled, record.

**Runtime.** `GuestMemory` gains a sparse 4 KiB page-table mode (`GuestMemory::new_paged`)
covering the full 32-bit space; pages can alias one frame, which the RO service needs.
Stops are raised as `Halt` panic payloads from inside lifted code and caught by the
runner; `RuntimeCtx::call_stack` is left intact by the unwind and doubles as a backtrace.

**CRO loader (`eonrs_runtime::ro`).** Mirrors the 3DS `ldr:ro` service as reimplemented
by Citra/Azahar's `CROHelper`: `Initialize` aliases the game's `static.crs` buffer at its
mapped address and rebases it; `LoadCRO`/`LoadCRO_New` alias the CRO buffer, rebase the
header and tables, point `.data`/`.bss` at the caller's buffers, reset external
relocations to `OnUnresolved`, apply static-anonymous symbols to the CRS, internal
relocations (data-segment targets in the original in-file copy) and the
`__aeabi_atexit → nnroAeabiAtexit_` exit relocation, then (with auto-link) resolve named,
indexed and anonymous imports against the CRS + auto-link list and export this module's
symbols to the already loaded ones, register it in the list and apply `fix_level`.
Branch-type relocations (10/28/29/42) are skipped as in the reference, but recorded. When
a module is mapped, its lifted functions are registered at `base + offset` and its slot's
base is set.

**HLE (`eonrs_runtime::hle`).** Kernel SVCs used during startup (memory, threads, sync
objects, timers, memory blocks, address arbiters, IPC, tick/info queries) and the
services `srv:`, `fs:USER` (RomFS archive 3 served from a level-3 image built from the
extracted `romfs/`, in-memory save data), `apt:*`, `gsp::Gpu` (accepted, no GPU work;
waits on its interrupt event receive VBlank interrupts), `hid:*`, `cfg:*`, `ptm:*`,
`ndm:*` and `ldr:ro`. Every call is logged with its name and raw arguments. Unknown
calls answer success with zeroed outputs and are marked unimplemented; the first one
is reported. Guest threads are created but not scheduled yet, so an infinite wait
that only another thread could satisfy stops the run with a description of the wait.

**Runner.** `cargo run -p eonrs-boot [-- --orig <dir> --out <dir> --max-blocks N]` maps
code.bin (`.text`/`.rodata`/`.data`/`.bss`), the main stack below `0x1000_0000` (size
from the ExHeader), config memory, the shared page and TLS, registers the code.bin
functions, starts at the entry point and writes `boot_report.{md,json}`,
`hle_calls.csv`, `lift_gaps.csv` and `lift_failed_functions.csv` (default
`<work>\boot-report`).

### Media, DSP and threads (Step 8)

**ARMv6 media/DSP.** The ARM decoder and `crates/eonrs-diff/src/arm_ref.rs` (an
independent implementation) now cover the 011 media space and the DSP parts of the misc
space: parallel add/sub (S/Q/SH/U/UQ/UH × ADD8/SUB8/ADD16/SUB16/ASX/SAX; S and U set
the GE flags), `SEL`, `SSAT`/`USAT`(16), `SXTB`/`SXTH`/`UXTB`/`UXTH` with the `A` and `16`
forms, `REV`/`REV16`/`REVSH`, `PKHBT`/`PKHTB`, `USAD8`/`USADA8`, `QADD`/`QSUB`/`QDADD`/`QDSUB`,
`SMULxy`/`SMLAxy`/`SMULWy`/`SMLAWy`/`SMLALxy`, `SMUAD`/`SMUSD`/`SMLAD`/`SMLSD` (+X),
`SMLALD`/`SMLSLD`, `SMMUL`/`SMMLA`/`SMMLS` (+R), `UMAAL`, `MRS`/`MSR` (CPSR flags), and the
CP15 barriers (`DSB`/`DMB`/flush prefetch, no-ops). `CpuState` gains `ge` (CPSR bits
19:16); `q` is CPSR bit 27. Semantics live in `eonrs_runtime::media`, which the
generated code calls. Thumb-1 has no encodings for these beyond SXT*/UXT*/REV*, which
were already supported.

**Cross-checks.** `crates/eonrs-diff/tests/diff_media.rs` runs 200 random media/DSP
sequences (seed `0x5EED_0008`), each through the lifter and through `arm_ref` on 10 random
register files, comparing registers, NZCV, Q, GE and memory bit for bit.
`python -I scripts/verify_arm_ref_unicorn.py --parts media` runs the same 200
sequences through `arm_ref` and Unicorn: 200/200 agree (Q set in 63 of them, GE changed
in 86).

**Reachability decoding.** In boot mode ARM bodies are decoded from the entry along
reachable paths (worklist, as for Thumb), stopping at unconditional `B`, `BX`, pops and
loads into `pc`, data-processing writes to `pc` and undecodable words; jump-table targets
are seeded. Literal pools and data after a function are no longer decoded, so they stop
showing up as gaps. Untranslated sites in the whole lift (the generator also counts the
old linear decode, `LINEAR_GAP_*`):

| | sites | functions |
|---|---|---|
| Step 7 decoder, linear | 17,254 | 1,283 |
| Step 8 decoder, linear | 3,962 | 753 |
| Step 8 decoder, reachable only | 24 | 24 |

**Scheduler (`eonrs_runtime::hle::sched`).** Each guest thread runs on its own host
thread, but a baton lets only one run at a time (cooperative round robin). Switches
happen only inside `svc`: `SleepThread`, a `WaitSynchronization*` or `ArbitrateAddress`
that would block, or a finite timeout (other threads get one turn, then the wait times
out). A blocked wait yields and is retried when the thread gets the baton back.
`CreateThread` maps the thread's TLS and starts it; `ExitThread` ends it. A stop in any
thread is carried back to the runner with that thread's backtrace. If no thread can make
progress, the run stops with a description of every wait. The report lists each thread's
state.

**Boot fixes.** Service names are matched case-insensitively (`APT:A` was not served),
`fs:USER::InitializeWithSdkVersion` (0x0861) is handled, and `APT::GetSharedFont` returns
a block mapped at `0x1800_0000` whose header says "loaded" but whose font data is zero
(the system font is not part of the prepared files). With that, boot reaches the
title's font setup, which reports a fatal error through `err:f` (result `0xC8804471`)
and spins: the next blocker is real shared-font data.

### System font and full RomFS (Step 9)

**Shared font (`eonrs_loader::sysfont`).** The player supplies their own system font in
the launcher (Settings → System font) or to the bridge (`set_system_font`, or
`system_font_path` in `prepare_build`). Accepted forms: `cbf_std.bcfnt.lz` from the
system font archive (LZ11), a plain `.bcfnt`, or a `shared_font.bin` memory dump. The
bridge decompresses it, checks the CFNT header, the section chain (FINF/TGLP/CWDH/CMAP),
that every internal pointer agrees on one base and lands on the right section, and that
the glyph sheets fit; it then writes the block NS would build (0x80-byte header:
status 2 = loaded, region 1, font size; the font at 0x80 with file-relative offsets) to
`<work>\data\system\shared_font.bin` (the data folder). Nothing is written to the repository.

`APT:GetSharedFont` maps that block at `0x1800_0000` and, on the first call, rewrites
the font's offsets into absolute addresses for the font at `0x1800_0080` (FINF
TGLP/CWDH/CMAP pointers, TGLP sheet data, the CWDH and CMAP `next` chains; 0 ends a
chain and stays 0) and changes the magic to `CFNU`, as the 3DS does. Later calls return
the same block and handle. Without a font the block stays empty (status 2 only) and the
call is logged as stubbed. `eonrs-boot` picks up the prepared font automatically, or
takes `--font <file>`.

**Full RomFS.** `prepare_from_containers` now extracts every RomFS file of the base
game and lays the update's RomFS over it (655 files, 1.87 GB for AS v1.4), streaming one
file at a time. The result matches the prepared `original-hashes.json` file for file
(count, sizes, SHA-256) and the reference dump's CROs/CRS byte for byte. The HLE builds
the level-3 RomFS image from that tree with only the metadata in memory; file data is
read from the extracted files on demand.

**Linear heap base.** The kernel maps a title's linear (FCRAM) heap at `0x1400_0000` when
its ExHeader asks for a kernel older than 2.44 and at `0x3000_0000` otherwise; ORAS asks
for 2.39, so the HLE now reads the kernel version from the ExHeader and uses
`0x1400_0000` (`GetProcessInfo(20)`, the linear-to-physical offset, follows it).

**Graphics init (the "allocator returned 0x47006640" stop).** The allocator was fine; the
code calling it was not the code in code.bin any more. ORAS maps the shared font with
`svcMapMemoryBlock(handle, 0, ...)`, and address 0 means the block's own address
(0x18000000 for the font). The HLE aliased the 3.2 MB block at address 0, replacing
code.bin pages 0x100000-0x332000 (`.text` and literal pools) with font data, so a later
literal load produced the bogus pointer. Fixes:
- `KObj::MemBlock` carries the block's own address; `MapMemoryBlock` with address 0 uses
  it (and refuses a block without one), and never replaces mapped pages
  (`RESULT_INVALID_ADDRESS`), since the kernel only maps into free address space.
- code.bin `.text`/`.rodata` are read-only pages (`PageMap::protect`); a guest write
  stops the run with `Halt::ReadOnlyWrite` instead of corrupting code.
- The ExHeader's static mappings are mapped (`exheader_static_mappings`: VRAM
  0x1F000000-0x1F600000 and the two DSP windows for ORAS).
- `GetProcessInfo(20)` is the signed `0x20000000 - linear base`; memory SVCs log their
  arguments and results.

**GSP, just enough for init (`eonrs_runtime::hle::gsp`).** VBlank (PDC0+PDC1) arrives
only after the other runnable threads have had a turn and moves time on one frame, so the
GSP interrupt thread no longer starves the main thread. `TriggerCmdReqQueue` runs the GX
command queue in shared memory: DMA copies and memory fills are carried out, command
lists/display transfers/texture copies are acknowledged without rendering, and each
command raises its completion interrupt (DMA, PSC0/PSC1, P3D, PPF).

Boot now finishes graphics initialisation and stops after the first DSP calls
(`dsp::DSP` LoadComponent / RegisterInterruptEvents / GetSemaphoreEventHandle are not
implemented yet) with a null-pointer write at 0x1A in `0x1643B8`.

### Build workflow and fast boot debugging

Building the lifted game is two steps:

```powershell
cargo lift
cargo build -p eonrs-boot
```

**`cargo lift`** (an alias for `cargo run -p eonrs-gen --`) writes the generated Rust to
the gen dir: `$EONRS_GEN_DIR`, else `<work>\gen` (`<work>` is `$EONRS_WORK_DIR`, else `%TEMP%\eonRS`). Nothing
generated goes into the repository. Per shard it writes `sNN.rs` and `sNN.key`; the key is
a hash of the shard's function list plus the lifter fingerprint (the sources of
`eonrs-lift` and `eonrs-gen`). A shard whose key is unchanged is not lifted again, and a
file is only rewritten when its bytes change. `--force` regenerates everything. The
generator also writes `meta.rs` (module names, gaps, failed records, switch8 helpers, the
fingerprint) and `functions.bin` (the function list the interpreter uses).

**Why shards no longer rebuild on HLE changes.** Cargo recompiles a crate whenever its
build script runs again, even if the output is identical, so the shards no longer lift in
their build scripts. Their build script only points `include!` at `<gen>\sNN.rs` and
watches that one file. The shards depend only on `crates/eonrs-cpu` (CPU state, guest
memory, paging, VFP and media helpers, and the `Rt` trait). Lifted code calls the
runtime through `&mut dyn eonrs_cpu::Rt`, which `eonrs-runtime` implements, so editing
the runtime or the HLE never touches a shard. A lifter change recompiles only the shards
whose generated text changed. If the lifter sources are newer than the last `cargo lift`,
`eonrs-boot` warns that the lift is stale.

**Profiles and linking.** `.cargo/config.toml` links with `rust-lld.exe` (it ships with
the Rust toolchain). In the dev profile the shards build at `opt-level = 0` with no debug
info and no incremental cache; the generator, lifter, loader and atlas run at
`opt-level = 3` because `cargo lift` runs them over the whole game.

**`eonrs-boot --interp`.** Runs guest code through the `eonrs-diff` reference interpreter
(`arm_ref`: ARM, Thumb, VFP and media) with the same HLE, memory, scheduler and module
loader as the lifted build. Every function in `functions.bin` is registered with an
interpreter thunk (`crates/eonrs-boot/src/exec.rs`), and `eonrs_diff::interp::run_function`
copies the lifter's function-scoped rules: returns are checked against the entry LR,
a Thumb `BL` inside the same function is a jump, any other indirect PC write is a tail
call unless it lands inside the function (jump tables), and SVC, TPIDRURO,
`LDREX`/`STREX`/`CLREX` and the switch8 helper are handled by the interpreter itself.
An HLE-only debug loop needs no shards at all:

```powershell
cargo lift
cargo build -p eonrs-boot --no-default-features
eonrs-boot --interp
```

`--no-default-features` turns off the `lifted` feature, so `eonrs-game` is built
without shards. `--interp` still needs `cargo lift` for the function list. Without
`lifted`, `eonrs-boot` refuses to run unless `--interp` is given.

**`eonrs-boot --compare`.** Runs each guest call twice: lifted first, then interpreted,
and stops with `Halt::Divergence` at the first call whose registers (r0–r14, CPSR flags,
VFP) or memory writes differ. The lifted body runs under a recording `Rt` that logs the
calls and SVCs it makes, with registers before and after, and the memory writes they
cause. `GuestMemory` keeps a byte-level write journal in this mode, so the lifted
writes are undone and the interpreter then runs from the same state, with the
recorded callee and SVC effects replayed instead of being executed again. A call is
not compared (and is counted as skipped) when a thread switch happened inside it or
when its journal grows past 8M entries.

**Debug flags.** Probe shortcuts stay opt-in flags: `--watch-mem`, `--trace-gx`,
`--trace-hle`, `--trace-calls`, `--trace-entry` and `--peek 0xADDR` (repeatable). `--peek` replaces the old `EONRS_PEEK` environment
variable, and `EONRS_TRACE` is gone too: no probe or trace is switched on by an environment
variable.

### Thread 6 "spin", HID input, framebuffers (Step 10)

**The thread 6 stop was not a spin.** `main:0x00132FC4` is the SDK critical-section
*Leave* (LDREX/negate/STREX, then `ArbitrateAddress` signal through `0x0015EB64` when
waiters are queued; its partner *Enter* is `0x001184C4`). Thread 6 is the DSP/sound
thread: per audio frame it waits on the DSP interrupt event and then takes and releases
about 20 object locks (an `--interp --trace-entry 0x132FC4 --trace-hle` run attributes
exactly one Leave per lock for each of thread 6's 10,216 wake-ups in a 20M-block run). The 200M-block budget
simply ran out while thread 6 was in that function. Every thread was cycling normally;
the main thread sat in `DllLangSelect` (Language Select) for the whole 542 s, and nothing
in the HLE ever changed the HID shared memory it polls.

**`hid:USER` shared memory** (`hle/hid.rs`). `GetIPCHandles` now records the block and
the pad0/pad1 events. Every VBlank the HLE writes the next pad entry (held, pressed,
released, centred circle pad) and touch entry, the newest index, the current buttons at
0x1C, stamps the index-reset ticks when an index wraps to 0, and signals pad0/pad1
(layout and update order follow 3dbrew and Azahar's `hid.cpp`). Real HID updates at
~234 Hz; once per VBlank is enough for a title that polls per frame. Input only comes from
`eonrs-boot --input-script FILE` (testing aid): `<vblank> <A+B+..|none> [touch X Y]`,
each state holding until the next line. The game's pad reader is `main:0x002E1DF8`
(touch: `0x002E1FCC`): every second VBlank it reads the index/ticks and the newest
entry; `main:0x00202B50` derives trigger/release from the held bits.

**Framebuffers and `--dump-frames N`** (`hle/display.rs`, `png.rs`). Scan-out buffers are
tracked from `WriteHWRegs(WithMask)` to the LCD framebuffer registers (this title's
initial setup), `SetBufferSwap`, and the dirty framebuffer-info entries in GSP shared
memory (applied at VBlank, `dirty` cleared). A display transfer into a known framebuffer
marks it presented and supplies its output format and tiling. At VBlank a presented frame
is decoded (RGBA8/RGB8/RGB565/RGB5A1/RGBA4, native 240-pixel rows rotated to display
orientation, 8x8 tiles when the transfer flags say tiled) and written as a 400x480 PNG
(top over bottom) to `<work>\frames`, up to N files, at least `--dump-every K` VBlanks
apart, skipping frames identical to the previous dump. ORAS scans out RGB8 (stride 0x2D0)
from VRAM `0x1F300000` (top) and `0x1F000000` (bottom).

**`frd:u` and `boss:U`** answer as an offline console with nothing stored: success, zeroed
outputs, zero-filled static-buffer outputs, response sizes from Azahar's handlers
(`frd.cpp`, `boss.cpp`). Logged as `stubbed` with the note `stub: offline, empty data`.

**Frontier after Step 10** (`--interp`, A held VBlanks 180-185): see PROJECT_STATE.md.
The press reaches the game (the copy at `0x08C47A24` goes 0 → 1, trigger/release
follow), but no guest function runs a different number of times than in a run without
input, and the same holds for D-pad, START, B, X and bottom-screen taps. The scene does
not branch on input in its current state. The frames are black: the only writes to the
VRAM colour buffers are the two clear fills (value 0), because PICA200 command lists are
acknowledged but not rendered.

### Language Select to the title screen (Step 10b)

The Language Select "ignores input" result above was wrong about the cause. The scene
was not waiting for input: it was waiting on a **thread handle**. `DllLangSelect` runs
its setup in a job thread and waits on that thread's handle; a kernel thread object is
signalled once the thread exits (and stays signalled; waiting does not consume it), but
the HLE never treated `KObj::Thread` as ready. `Os::try_acquire`/`is_ready` now ask
the scheduler (`Scheduler::has_exited`). With that fixed, the scene's save and extdata
setup runs to the end. The scene still needs input after that: one A press (VBlank 180)
does not leave it; pressing A once a second does, with the unload about 260 frames in,
after the second press.

The next blockers, in order:

- **Extra data.** After formatting the save (`FormatSaveData`; geometry kept for
  `GetFormatInfo`) and writing `/main`, the game opens archive 6 (ExtSaveData), expects
  `NOT_FOUND`, creates it (`CreateExtSaveData` 0x0851), then queries it
  (`GetFormatInfo` 0x0845, now archive-aware) and makes its directories. Extdata files live
  in the same in-memory store as save data under an `ext:` key prefix.
  `DeleteExtSaveData` (0x0852) clears them. Directory session commands 0x0801/0x0802 are
  now named (Read/Close).
- **Lifted ranges.** An atlas record that mislabelled Thumb code as ARM hid a Thumb tail
  branch target (`0x100C5C`). `derive_entries` now derives entries from Thumb
  unconditional branches that leave their record, not just from `BL`s.
- **Falling off a slice.** Deriving more entries split `0x18EC70`, which ends `pop
  {r4-r6, lr}; mov r0, r0` and runs straight into the function at `0x18EC9C`: a
  compiler tail-merge. In boot mode the lifter now emits a tail call
  (`rt.call_vaddr(end)`) when the last decoded instruction falls through to the slice
  end, rather than an implicit return. `eonrs-diff`'s `run_function` does the same
  when the PC reaches `end`.
- **Scene change.** Leaving Language Select calls `ldr:ro::UnloadCRO`. It is now
  handled: the module leaves the CRS list it was in (`CroHelper::unregister`, the inverse
  of `register`) and its mapping is removed; the report marks it `(unloaded)`. Azahar
  also unlinks the imports other modules took from it and un-rebases the buffer.
  Neither is done here yet; no run has needed them so far.

Measured on 2026-12-08: `--interp --max-blocks 20000000` with A pressed once a second
(release build). `DllLangSelect` loads, then unloads after the second press (about
4.4 s). Then `DllSequence`,
`DllBackGround`, `DllFieldDemo` and `DllTitle` load at the same base, and the run ends
on the block budget at 6.7 s emulated (402 VBlanks, 114 threads created) with no
unimplemented call. Without input (or with a single press) the run stays in
Language Select until the budget runs out (43 s emulated). A new eonrs-boot flag,
`--dump-mem 0xADDR:LEN`, writes `mem_ADDR.bin` to the output directory after the stop;
unmapped pages read as zero.

### Software PICA200 renderer (Step 11)

**Crate and feature.** `crates/eonrs-pica` is a dependency-free software renderer for the
PICA200. `eonrs-runtime` uses it only with feature `pica-sw` (`eonrs-boot` forwards the
feature: `cargo build -p eonrs-boot --features pica-sw`). With the feature, GX command 1
(`ProcessCommandList`) reads the list from guest memory and runs it before the P3D
interrupt (`hle/gpu.rs`); without it lists are acknowledged as before. The renderer
addresses memory physically, as the GPU registers do; `hle/gpu.rs` maps FCRAM, VRAM and
DSP RAM back to the title's virtual addresses (`phys_to_virt`). The boot report gains a
"GPU (software)" line: command lists, draws, triangles, fragments, immediate-mode vertices
and the features draws needed that are not implemented.

**Pipeline.** Command words write registers with byte masks (consecutive and repeated
forms); writes trigger shader code/descriptor/uniform uploads (float24 and float32),
default and immediate-mode attributes (`FIXEDATTRIB_*`), and `DRAWARRAYS`/`DRAWELEMENTS`.
A draw loads attributes through the twelve loaders (s8/u8/s16/f32, padding entries,
per-element alignment, fixed attributes), applies the input permutation, runs the vertex
shader interpreter (all format-1/1i/1u/1c/2/3/5 opcodes, CALL/IF/LOOP/BREAK frames,
address registers, `0 * x = 0`), maps outputs by `SH_OUTMAP_Oi` over the enabled output
registers, assembles lists/strips/fans, clips against `-w <= x, y <= w, -w <= z <= 0,
w > 0`, applies the viewport and depth map, culls, scissors and rasterizes with a top-left
rule and perspective-correct attributes. Fragments get texture units 0-2 (all 14 formats,
8x8 Morton tiles, ETC1/ETC1A4, wrap modes, nearest/bilinear, projective unit 0), the six
TEV stages with the combiner buffer, alpha test, stencil, depth (D16/D24/D24S8), blending
or logic op and the write masks. Render targets are loaded once per command list and
written back at a flush, at a target change and at the end of the list.

**Orientation, measured.** Render targets and textures store their top row first (window
y = height - 1 is the first stored row). Evidence: the title clears a 256x512 colour buffer
at VRAM `0x1F070800` but display-transfers from `0x1F08C800` (top screen) and `0x1F0A0800`
(bottom), exactly 112 = 512 - 400 and 192 = 512 - 320 rows in, so the visible rows are the
last ones the viewport (corner 0, 240x400) covers. With textures stored bottom row first,
the Language Select text had every glyph upside down while its line order was right.

**Not implemented** (counted in the report when a draw needs them): geometry shaders,
fragment lighting, fog/gas, procedural textures, cube and shadow textures, mipmaps,
32x32 block render targets. None of them was needed up to the title logo.

Sources: GBATEK's 3DS GPU chapters (register fields, formats, shader encoding), 3dbrew
(GPU, LCD layout), and the Citra/Azahar software renderer's documented conventions for
what those leave open (float24 word packing, TEV buffer delay, vertex loader alignment).
Nothing was copied from them.

### Geometry shaders and renderer diagnostics (Step 11b)

**Shader unit as GS.** `ShaderUnit` now decodes writes by their offset in a shader block,
so one type serves the geometry shader (0x280-0x2AD) and the vertex shader (0x2B0-0x2DD);
the blocks share one layout (bool/int uniforms, `INPUTBUFFER_CONFIG`, entry point, input
permutation, output mask, float uniforms, code and descriptor FIFOs). With
`VSH_COM_MODE` (0x244) bit 0 clear and no GS in use, vertex shader writes also land in the
GS unit (GBATEK: the GS unit reuses the VS configuration). `GEOSTAGE_CONFIG` (0x229)
bits 0-1 = 2 enables the GS. 0x229 bit 8 and `GEOSTAGE_CONFIG2` (0x253) bits 0/8 are
input-stage hints (draw arrays vs elements, immediate mode) that the renderer derives
from the draw itself. `INPUTBUFFER_CONFIG` bit 27 marks a GS unit; a draw that enables
the GS without it is counted in the report.

**Input modes** (`geometry.rs`). Each VS output vertex is reduced to its enabled output
registers in order (`VSH_OUTMAP_TOTAL1` + 1 of them). `GSH_MISC0` (0x252) bits 0-7 pick
the mode: 0 point, where attributes go to the GS input registers through its permutation
and the GS runs when `INPUTBUFFER_CONFIG` bits 0-3 + 1 attributes are in; 2 fixed, where
`bits 8-11` + 1 vertices of `bits 12-15` + 1 uniforms each are written to float uniforms
from `bits 16-23`, then the GS runs; 1 variable, where an indexed draw's first index of
each batch is its extra-vertex count, written to c0, and that many plus
`GSH_MISC1` (0x254) + 1 vertices follow into c1 onward. The bit split is the Citra/Azahar
convention; it decodes GBATEK's sample values (0x01004302 for particles: fixed, 4
vertices, stride 5, from c0) and matches GBATEK's 0x254 subdivision types (2 Loop = 3 main
vertices, 3 Catmull-Clark = 4).

**EMIT/SETEMIT.** SETEMIT (0x2B) sets the vertex slot (bits 24-25), the primitive flag
(bit 23) and the winding flag (bit 22); EMIT (0x2A) copies the output registers into the
slot and, with the primitive flag, sends slots 0-2 as a triangle. Slots are not cleared,
so primitives can share vertices (GBATEK/3dbrew). Emitted vertices are mapped with the
GS output mask (0x28D) and `SH_OUTMAP_Oi`, then assembled in geometry mode: threes like a
list, with the winding flag swapping the first two vertices of the next triangle.
Geometry primitive mode without a GS assembles the same way. Tests:
`crates/eonrs-pica/tests/geometry.rs` (one per mode, winding, shared configuration) and
the emitter unit test in `shader.rs`.

**Diagnostics.** The report's GPU line adds GS draws/invocations/triangles, renderer time
(total, per VBlank, slowest list, and the split between attribute loading + VS, GS, and
triangle setup + fragments) and a `Dropped` line: triangles clipped away or culled, and
fragments rejected by scissor, alpha, stencil or depth tests or masked. With
`--dump-frames`, `frames.tsv` in the frames directory logs those counters per dumped
frame (change since the previous dump).

**Finding.** With the GS and geometry mode in, nothing in 82 s of boot is unsupported.
The opening after Language Select submits no draws at all for ~19 s (until an A press),
and the intro draws only its text boxes; the depth test never rejects a fragment. The
missing scenes are not drawn by the game, not lost in the renderer.

That finding was wrong; see Step 11c: the scenes were drawn through command buffer jumps,
which the renderer did not follow.

### Command buffer jumps and the stereo camera block (Step 11c)

**Measurement.** `--trace-hle --trace-from-vblank 264` over the black opening showed no
blocked wait: the main thread loads assets through one short-lived worker thread per
`file::Read` (all full length, done by VBlank 358), then runs its frame loop (an address
arbiter woken ~1.3 times per VBlank, a command list per frame). The scene module in
`--trace-calls` was DllFieldDemo, driven by DllSequence. Its command lists were
0x20-0x6E0 bytes with no draw register: a probe counting writes to
`CMDBUF_JUMP0/1` (0x23C/0x23D) found 400 by VBlank 560, all ignored.

**Fix 1: jumps** (`eonrs-pica/src/lib.rs`). `CMDBUF_SIZEn` (0x238/0x239) and
`CMDBUF_ADDRn` (0x23A/0x23B) hold size and physical address in bits 1-20/1-28 counting
16-byte units (GBATEK "Command Lists"); a write to `CMDBUF_JUMPn` (0x23C/0x23D) continues
execution in that buffer. A jump replaces the list being run (the Citra/Azahar
convention; GBATEK does not describe a return): the rest of the current list is not
run, and buffers return by jumping back. A `FINALIZE` in any buffer ends the list; more
than 65536 jumps in one list are counted as a loop. With jumps: 1.5M jumps, 168k draws
and 23.7M triangles in 82 s instead of 47k and 0.3M.

**Measurement 2.** Almost every 3D triangle was then clipped away. `--probe-clipped N`
(prints fully clipped triangles from `--trace-from-vblank`, re-runs one NaN vertex with an
instruction trace, and logs float uniform uploads that decode to non-finite values)
showed NaN positions from `DP4` against c90-c92, which the title uploads as float32 NaN
words (0x7FC00000), along with c3-c5 and c87: its matrices were computed as NaN.

**Fix 2: CFG block 0x00050005** (`hle/services.rs`). The title reads the stereo camera
settings block (0x20 bytes) once; the HLE answered zeros, which the title's stereo
projection turns into NaN. The block now holds the console defaults
[62.0, 289.0, 76.8, 46.08, 10.0, 5.0, 55.58, 21.57] (f32), as Azahar ships them
(`src/core/hle/service/cfg/cfg_defaults.cpp`, `DEFAULT_STEREO_CAMERA_SETTINGS`, noted
there as fixing NaN uniforms; the meaning of each value is undocumented). 3dbrew's
Config Savegame page could not be fetched to cross-check.

**Result.** The title shows the POKéMON logo and Primal Kyogre's model; the intro shows
Birch on his stage, Azurill and the forest scene. Lifted frames match `--interp` byte for
byte. Remaining: fragment lighting (counted on 4.5M triangles; lit models such as the
Pokémon in the forest render black), the opening before the title still presents black
frames although it now draws (8M triangles, 339M fragments), and the intro's stage renders
as an inset rectangle with a patterned area beside it.

New debug flags (off by default, observe only): `--trace-from-vblank N` and
`--trace-until-vblank N` bound `--trace-hle`/`--trace-calls` (HLE lines now carry the
VBlank and IPC lines the session handle); `--probe-clipped N`.


**`diff_vfp_50` cases pinned.** The test failed after oras-decomp commit `1df16fd`
("Match 20 medium loop/switch functions in DllBattle"). That commit matched
`DllBattle:0x0008C024`, so the harness picked it up as a matched VFP case. With random
inputs (trial 19) the function overwrites its saved return address, and the reference
interpreter then reported "PC outside code range" while the lifted code returned to the
same address. Two changes:
- The cases are now read from `crates/eonrs-diff/cases/vfp50.csv`, generated from
  oras-decomp `8ba557b` and committed. Decomp work no longer changes the test.
  Regenerate on purpose with `EONRS_REGEN_VFP_CASES=1 cargo test -p eonrs-diff --test diff_vfp_50`.
- A trial where both sides leave the function at the same non-sentinel PC counts as
  agreement ("clobbered return addresses" in the summary). Inputs are seeded per case,
  so adding or removing a case does not change the others.

**Lifter: whole ARM instructions.** Since `546a019` (`derive_entries`), atlas records
whose size is not a multiple of 4 were lifted with their last ARM instruction cut off;
the lifted boot then stopped at an unregistered `main:0x003730F0`. `align_arm_size` in
`lift_all.rs` rounds ARM record sizes up to whole instructions.

**`--compare` across a CRO unmap.** A lifted call that unloads a CRO cannot be replayed
on the reference, which would run into the unmapped module. `Os::unmaps` counts unmaps
and the recorder skips calls during which it changed; the report counts them
as "with an unmap".
`UnloadCRO` now also clears the module's base in `module_bases`. Before, once
`DllSequence` was loaded where `DllLangSelect` had been, `--compare` looked up
`0x006F3E4C` as the unloaded `DllLangSelect:0x0E4C` and ran that module's lifted body on
`DllSequence`'s bytes, which showed up as a divergence at 4.50 s. Plain lifted runs
were not affected: their dispatch table is keyed by address and the later load
overwrote it.

**Frontier at the end of Step 11** (release, `pica-sw`, A once a second from VBlank 180). `--compare` to 20M blocks agrees with the lifted run to 5.37 s (1,757,736 calls compared).
`--interp` to 100M blocks reaches 53.9 s (3234 VBlanks) in the opening sequence
(`DllSangoIntro`). Frames show Language Select, then the "ALPHA SAPPHIRE" subtitle at
VBlank 486 with the rest of the title screen missing, then the intro dialogue box on a
black top screen. 801 draws in geometry primitive mode and 112 geometry-shader draws were
skipped. The lifted build reaches 5.37 s at 20M blocks with no unregistered entry.

### Fragment lighting, render target coherency, switch case extension (Step 11d)

**Fragment lighting** (`eonrs-pica/src/lighting.rs`, registers 0x140-0x1D9, enabled by
0x08F bit 0). Register layouts from GBATEK "3DS GPU Internal Registers - Fragment
Lighting Registers": light colours (blue 0-7, green 10-17, red 20-27), position as
float1.5.10, spot direction as negated fixed1.1.11, distance attenuation bias/scale as
float1.7.12, CONFIG0 (fresnel selector 2-3, environment 4-7, bump unit 22-23, clamp
highlights 27, bump mode 28-29, no-renormalize 30), CONFIG1 (per-light shadow/spot/
distance-attenuation disables, per-LUT disables 16-22), LUT index (entry 0-7, table 8-12:
D0 0, D1 1, FR 3, RB 4, RG 5, RR 6, SP 8-15, DA 16-23) and data (value 0-11, difference
12-23), LUT input abs/select/scale and the light permutation. The environment table
(which LUTs exist per configuration) is GBATEK's. GBATEK gives no equation; the shading
model follows Citra/Azahar's software rasterizer conventions, re-derived (module doc
comment): normal from the interpolated quaternion (semantics 4-7, flipped to the
shorter arc per triangle), view vector (0x12-0x14), positional vs directional lights,
LUT lookup with linear interpolation by the difference field, distance attenuation and
spot LUTs, geometric factor, reflection RR/RG/RB, Fresnel to primary/secondary alpha,
bump and tangent maps. Shadow attenuation (needs shadow textures) is counted as
unsupported. Result: the boot report counts no unsupported feature over 82 s; lit models
(e.g. the truck in the intro forest) render shaded instead of black.

**Target/texture coherency** (`fragment.rs`, `texture.rs`, `raster.rs`). Colour and
depth targets are cached host-side and written back on flush or target change. A draw
whose texture overlaps a dirty target now writes the target back first, and every write
back evicts overlapping decoded textures. Test: `a_texture_read_sees_what_an_earlier_
draw_rendered_into_it`. No frame of the 82 s boot changed: the title already flushes
before sampling its offscreen targets and depth buffer.

**Intro "inset".** `--trace-draws` (with `--trace-from-vblank/--trace-until-vblank`)
prints each draw's colour/depth target, viewport, scissor, texture 0 and lighting/GS/cull
state. Over VBlanks 2280-2292 the intro renders a 2D layout into an offscreen 256x512
target (0x18256A00), then a lit 3D scene into the top buffer whose screen quad samples
that target, then three full-screen passes sampling 0x180FD000 and the bound depth buffer
(0x18419800) as RGBA8. Later frames (VBlank 3030) show the camera pulled back from an
in-world handheld whose screen carries the stage, so the inset framing is the scene,
not a viewport bug. Whether the screen's content (pattern left, black right) is complete
needs a reference capture. No draw targets the bottom buffer during the intro.

**Lifted fault `f88_00000EF8`** (DllStrInput 0xEF8, a 24-case switch). The atlas record
is 192 bytes; case bodies run to 0x1624. `extend_to_switch_targets` (`eonrs-gen`) walks
from the record end for an unconditional terminator past every forward branch, but a
forward branch beyond the cases kept raising that bound past its 16 KiB cap, so it gave
up and left the cases unlifted. It now falls back to the first terminator at or after
the furthest case. Separately, the lifter emitted every case as `pc = target; continue`
even when the target is not a block of the function (panic "unexpected pc"); cases
outside the function are now tail calls through `call_vaddr`, like other branches out
(test `switch_cases_outside_the_function_are_tail_calls`). With only the codegen change
the run stopped at "unregistered call target DllStrInput:0x1358" (VBlank 6260); with the
extension the case bodies are lifted (1836 bytes). The extended slice then contained a
second switch (dispatched from the 0x1600 record) whose case 16 lands at 0x1BB0, inside
another record: the run stopped at "unregistered call target DllStrInput:0x1BB0"
(VBlank 6980). `derive_entries` now also registers every switch target outside the
dispatching slice as a derived entry, as it does for direct branches into a record.
Lifted boot after both: no lift fault up to VBlank 23030, where it was stopped on the
naming keyboard (the input script only presses A).

**`diff_arm_200` case set pinned.** The 200 matched ARM functions (plus 5 `code.bin`
jump-table functions) were chosen at build time from the live `oras-decomp`
`matched.csv`, which the build script did not declare as an input: a decomp merge
(commit `8933132`, 2026-12-09) changed the set on the next unrelated rebuild and brought
in 5 failing cases. The selection is now `crates/eonrs-diff/cases/arm200.csv`, read on
every build and regenerated only with `EONRS_REGEN_ARM200_CASES=1 cargo test -p
eonrs-diff --test diff_arm_200` (header records the decomp commit), like `vfp50.csv`.
The build script declares `<decomp>/config/*/matched.csv`, the case file and
`.cache/jump_tables.json` as rerun triggers.

The 5 failures (DllBattleMatch 0xBFC0, DllBattleVideoPlayer 0xDE6C/0xE614, DllField
0xEC08C, DllGts 0xC050: one 60-byte recursive list walk) were harness artifacts, not lift
bugs: the reference interpreter ran an ARM `BL` into the function's own range inline
(real recursion over random memory, which need not terminate) while the lifted code
calls it, and the harness mocks callees. `arm_ref` now treats every ARM `BL` as a call
(Thumb in-range `BL` stays the long-branch idiom the lifter jumps through). Running those
cases to completion shifted the shared RNG and exposed two more artifacts: the lifted
block budget (512) was smaller than the reference's 4096 steps, and a random pointer
store can overwrite the saved return address, so both engines `pop {pc}` to garbage,
which the reference reported as an error. `diff_arm_200` now runs the reference with
`run_arm_ref_to_exit` (an indirect branch out of the code ends the run, and r15 must then
match the lifted run's), gives the lifted run 4096 blocks, and skips a trial that hits
either budget (the units differ). Result: 200/200 and 5/5 agree; 135 trials skipped for
budget (76 before, when only double timeouts were skipped).


### Interworking veneers as derived entries

`add rX, pc, #imm` followed by `bx rX` enters the code at pc + 8 + imm, in Thumb when the
result is odd (main:0x00100938 into Thumb at 0x00100940, reached after the naming screen).
`derive_entries` now records that target, and entry derivation repeats over each round's
new jobs (up to 4 rounds), so entries found inside derived entries are lifted too.

### Timed waits keep one clock (live mode, 2026-12-09)

Emulated time moves only when a thread waits: a VBlank or DSP wait jumps the tick to the
next event. `SleepThread` and waits with a timeout used to add their whole timeout to the
shared tick at once, so a local-wireless thread sleeping 1.54 s every round pushed the
clock 1.5 s ahead each time (1444 s of ticks in 187 s of VBlanks). Now a timed wait sets a
per-thread deadline and retries while the others run; the clock skips to the deadline only
when no other thread can move (none runnable, or a whole round of blocked calls since the
last progress). Test: `a_sleeping_thread_does_not_move_the_clock_for_the_others`.

### Live mode (`eonrs-boot --window`)

`hle::Live` is called on the emulation thread once per VBlank, before the HID update, with
the newly presented frame (decoded and composed only when a swap or a transfer into a
framebuffer happened). It returns the input to merge over `--input-script` and sleeps to
pace the run to 60 Hz; a run more than 250 ms behind is not caught up. The window
(`crates/eonrs-boot/src/live.rs`) only copies frames and collects input. HID gains the
circle pad (ring entry position, CPAD direction bits 28-31 past 40% deflection) and
`--input-record`, which keeps every change of the merged state and writes it back in the
script format.

### Local wireless and friends offline (2026-12-09)

`nwm::UDS` answers as a console with wireless on and no player in range
(`services.rs`, `uds_call`): Initialize/InitializeWithVersion succeed and hand out the
connection-status event; RecvBeaconBroadcastData/ScanOnConnection write an empty reply
header (max size, size 0xC, no entries); BeginHostingNetwork makes the title a lone host
(status 6, node 1); DestroyNetwork when not hosting and DisconnectNetwork as host return
0xC8A111EA (UDS module 68, wrong status 490, InvalidState, Status); GetConnectionStatus
returns the 0x30-byte status (3 = not connected); GetNodeInformation finds no node;
Shutdown ends the session. Layouts and codes follow libctru (`uds.c`, `uds.h`) and Azahar
(`nwm_uds.cpp`, `nwm_uds.h`, `result.h`); no code taken. Unknown command 0x0023 gets the
result word and is logged as stubbed. `frd:u` stays the offline handler: not logged in,
not online, no friends, zero keys.

ORAS's local-wireless thread hosts and scans in a loop (SetProbeResponseParam,
BeginHostingNetwork, sleep, DestroyNetwork, one to three scans) whatever the replies are;
it stops only when its object's stop byte (+0x28) is set. The main thread polls it with a
zero-timeout wait every frame, which is routine, not a hang.

`--trace-entry` now also prints the innermost ten guest callers.

### The clock "black screen" is the game's own pause; replays check the picture (2026-12-10)

Pressing A at the bedroom clock was recorded as "both screens stay black". It is not a
bug. Traced with `--trace-calls` (natives called by the AMX VM: callees returning to
`main:0x00505A8C`) and `--trace-entry`, the clock script runs, after "You've got to set
the time!":

| VBlank | Script step (native) |
|---|---|
| 14522-14674 | message wait (`DllField+0x584FC`) |
| 14674-14766 | fade to black (`main:0x00370A00`); the immediate-mode full-screen quad's alpha goes 0.36 -> 1.0 |
| 14766-14852 | wait (`DllField+0x961A0`) |
| 14852-15220 | play `SEQ_SE_FLD_300` and loop "wait one frame while it plays" (`DllField+0x52184` -> `main:0x0044C90C` checks sound handles 4-14 for item 0x010002F7; `main:0x001E2C1C` is the frame wait) |
| ~15280 | fade in, then "The hour hand was set to 12 and the minute hand to 04!" (~15370) |

The earlier runs stopped at VBlank 14980, inside the ~7.5 s the game keeps the screen
black. During it the draw lists and GX queues match the house frame before the fade draw
for draw (same targets, viewport, textures); only the overlay alpha differs. The sound
name comes from the BCSAR string tree (`romfs/sound/sango_sound.bcsar`, item 0x2F7).

Date/time: the game reads the shared-page time reference every 10 VBlanks
(`main:0x00119CE8`, via `main:0x001463DC`): slot `timeref_cnt & 1` at 0x1FF81020/40,
fields ms since 1900, update tick, `sysclock_hz` (low word used), drift (libctru
`osTimeRef_s`; 3dbrew was unreachable). The clock shows 12:04 from our 12:00 start plus
~4 minutes of emulated time, so the time path works. `sysclock_hz` now holds
268111856 (it held a 0x0FFC0000 placeholder, 0.02% off).

Replay picture check: the boot report gains `top_screen` (FNV-1a hash and distinct
colours, capped at 4096, of the top screen at the stop) when the renderer drew the stop.
Built with `--features pica-sw`, `tests/replays.rs` renders the last 30 VBlanks of each
replay and fails a top screen of one colour. `02-clock` now stops at 15460 (message on
screen); new replays `03-outside` (20200), `04-may` (27740) and `05-route101` (32880)
continue to Birch on Route 101.

### Renderer speed: threaded shading, texture cache, dev recording (Step 12, 2026-12-10)

Measured first (release, lifted, `01-house.txt` replay, draws from VBlank 8900 to 9200 in
the truck, headless). Before: 42.6 s of renderer time for 301 VBlanks (142 ms each);
triangle setup + fragments 38.9 s (91%), vertex load + vertex shader 1.1 s (2.6%), the rest
command-list overhead. The fragment loop was the cost, so it was split across threads; the
shader interpreter was left as it is (see "uncertainty" below).

- **Batches.** A draw (or an immediate-mode run) no longer shades triangle by triangle.
  `raster::begin_batch` snapshots what every triangle shares (registers, render target,
  texture units, lighting setup, TEV registers decoded once), `setup_triangle` clips,
  projects and culls into a list, and `Pica::flush_batch` shades the list. Any register
  write other than `FIXEDATTRIB_DATA` (immediate-mode vertex data), the end of a draw and
  the end of a list flush the batch, so a batch never sees two register states.
- **Bands.** A batch whose triangle boxes cover 4096 pixels or more is shaded on a rayon
  pool: the colour and depth buffers are split at stored 8-pixel tile rows
  (`Targets::bands`, disjoint byte ranges), each band shades the triangles that touch its
  rows, in order. Each pixel is still written by one thread in triangle order, so the
  result is the same as one thread (test `threaded_shading_matches_one_thread_byte_for_byte`;
  the truck frames above are byte-identical across the old build, 1 thread and 16).
  `--render-threads N` sets the pool (default: logical CPUs; 1 = on the emulation thread).
- **Texture cache across lists.** Decoded textures used to live for one command list. Now
  `TextureCache` keeps them: the first use in each list reads the raw bytes and compares
  them with the bytes they were decoded from (a read and a compare instead of a decode);
  render-target write-backs that overlap an entry force that check again within a list.
  Truck run: 43 decodes, 11507 reuses.
- **Bulk guest reads.** `GuestMemory::read_bytes` copied byte by byte with a page lookup
  each; it now copies a page at a time (`PageMap::read_bytes`), which every render-target
  load, texture read and screen decode uses.

After (same run): 1 thread 32.5 s (108 ms per VBlank, -24%); 16 threads 8.8 s
(29.3 ms, 4.8x faster), of which setup + fragments 5.8 s and vertex 1.0 s.

**GPU start (`crates/eonrs-gpu`).** `raster::BatchSink` receives every batch as
window-space vertices (`BatchView`) before software shading; `eonrs-gpu` translates the
batch registers to a wgpu pipeline (blend factors and equations, depth function and
writes, colour mask, alpha test, TEV stage 0 as vertex colour, texture 0 or their product)
and draws into one GPU colour/depth target per PICA colour address. Behind feature `wgpu`;
`cargo test -p eonrs-gpu --features wgpu` draws a depth-tested scene both ways and compares
(0 of 4096 pixels differ on an RTX 3060). Not wired into the runtime: GPU targets are not
written back to guest memory, and TEV stages 1-5, lighting, stencil, logic ops and
textures 1-2 are counted as unsupported.

**Dev recording (feature `dev`).** `--dev-record` with `--window` records the merged input
to `replays/auto/<UTC time>.txt`, shows `REC <file>` in the title and prints the path at
exit. F5 marks a checkpoint: the VBlank and the FNV-1a hash of the last presented frame,
appended as `# checkpoint <vblank> <hash>` comment lines (the file stays a valid input
script). `--verify-checkpoints FILE` replays FILE headless through a `Live` front end that
hashes the same frame at each checkpoint. Player builds compile neither the flags nor the
key. `dev-play.bat` wraps it (see `docs/player/dev-play.md`).

Uncertainty: the shader interpreter decodes each instruction's fields per vertex; with
2-3% of renderer time in the vertex stage, caching decoded shaders was not worth the risk
in this step. It becomes worth measuring once fragments move to the GPU.

### GPU renderer behind `--gpu` (Step 13, 2026-12-10)

`eonrs-boot --window --gpu` (or headless `--gpu`) shades on the GPU through
`crates/eonrs-gpu` (wgpu, Vulkan on Windows). Off by default; builds with feature `window`
(which now includes `gpu`) or `gpu`. `--gpu` in a build without the feature is an error. If
no adapter is found the runtime falls back to the software renderer and says so in the
report (`Renderer:` line).

**Replace mode.** `raster::BatchSink` gained `replaces_shading()`. When the sink replaces
shading, `eonrs-pica` still runs vertex loading, the vertex/geometry shaders, clipping and
triangle setup, then hands the batch (`BatchView`: window-space vertices with colour, three
texture coordinates, w0, quaternion and view vector; the registers; up to three decoded
texture units; the lighting setup and LUTs) to the sink and skips software shading and
its render-target loads. `begin_list`/`end_list` bracket each command list; `end_list`
submits the queued GPU work.

**Surfaces.** A render target lives on the GPU as a *surface* keyed by (address, width,
height, colour format, depth format), with a copy of the guest bytes it was uploaded from
or last written back to. At the first use in each command list the copy is compared with
guest memory; if the CPU changed it, the surface is uploaded again (colour by
`write_texture`, depth and stencil by a full-screen pass from an R32Uint texture plus 8
stencil-bit passes, since wgpu cannot write the stencil aspect by copy). A drawn surface
is marked dirty.

**Write-back** (copy to buffer, map, re-tile into 8x8 Morton tiles top row first, write
to guest memory, refresh the copy) happens when the guest needs the pixels:
- GSP display transfer, texture copy, memory fill and DMA (`gsp.rs`, both ranges);
- a texture read that overlaps a dirty surface (in `begin_batch`, before decode; written
  textures are evicted from the texture cache);
- a surface aliasing another one at the same address with another size or format.

`RENDERBUFFER_FLUSH` (0x111) write-back is opt-in (`--gpu-sync-flush`). Deviation from
the Step 13 brief: the game writes the flush register 840035 times in the 301-VBlank truck
run (2.6 per draw), and syncing on each made the GPU path slower than software (49.5 ms
per VBlank). Flushes are counted; the sync points above cover every guest consumer seen
in this game. Not covered: a CPU read of a dirty target without one of these GX commands
in between (not observed; `--gpu-sync-flush` is the fallback if a scene shows stale
pixels).

**Translation (`convert.rs`).** One WGSL shader is generated per `ShaderKey` (the six TEV
stages, buffer update bits, which texture units are used, texture 0 projective, lighting
on/off) and one pipeline per `PipelineKey` (shader, blend, depth compare and write,
stencil, colour mask). Everything else is per draw in a 93-row uniform block (dynamic
offset): TEV constants and buffer colour, alpha test, scissor, texture unit setup, lighting.
- TEV stages 0-5 are computed on 8-bit integers like the software combiner (sources,
  operands, all ten combine ops including DOT3, scales, buffer updates), so results match
  bit for bit apart from interpolation.
- Textures 0-2 are decoded by `eonrs-pica`'s `TextureCache` and uploaded as Rgba8Uint;
  the shader samples by hand (`textureLoad`, the PICA wrap modes, border colour, bilinear
  with the software renderer's weights), texture 0 projective included.
- Stencil uses `Depth32FloatStencil8`; the compare is mirrored (PICA tests stored-op-ref,
  wgpu ref-op-stored).
- Fragment lighting is the software lighting ported to WGSL (up to 8 lights, all LUT
  inputs, spot/distance attenuation, Fresnel, clamp highlights, bump and tangent maps); the
  LUTs live in a storage buffer, re-uploaded when their write counter changes.
- Depth is stored as integer x 2^-24 (exact in f32); the shader writes
  `floor(clamp(z) * max) / 2^24` with z interpolated screen-linearly as PICA does, so
  write-back to D16/D24/D24S8 is exact.
- With blending off, colour output is quantised to the target format in the shader so
  RGB565/RGBA5551/RGBA4 targets get the software renderer's values.
- Logic op `Copy` only; blending with both constant colour and constant alpha factors
  where they differ is counted.

Anything not translated is counted per reason (`convert::Unsupported`) and the batch is
drawn as close as possible; the report prints `GPU not translated: ...`. Reasons: logic op
other than copy, blend with constant colour and constant alpha, stencil test without a
stencil format, texture unit without a decodable texture, more than 8 lights. The truck
run reports none.

**Encoding.** Draws are queued and encoded at the end of the list with one vertex buffer
and one uniform buffer; consecutive draws on the same surfaces share a render pass
(truck: 8700 batches in 450 passes). Pipelines are compiled through a wgpu
`PipelineCache` saved to `<work>\gpu-cache\wgpu_pipeline_cache_vulkan_<vendor>_<device>.bin`
(pipeline creation 1.04 s cold without it, 44 ms with an empty cache file and 24 ms warm
for 9 pipelines; the uncached compile showed as a ~0.9 s live stall).

**Measurements (RTX 3060, Vulkan, `replays/01-house.txt`, release `--features window`).**
- Truck, headless `--render-from-vblank 8900 --stop-at-vblank 9200`, renderer time from
  the boot report: software 26.2 ms per VBlank on the same binary (27.6 ms in Step 12),
  GPU **16.2 ms** (warm pipeline cache; 16.5 ms cold), slowest list 28 ms. Of the GPU
  run: waiting for the GPU 0.8 s, write-back re-tiling 0.27 s, surface checks and uploads
  0.49 s; 450 write-backs (300 for GX commands, 150 for texture reads), 451 uploads.
  8900-9500: software 25.6 ms, GPU 17.3 ms (before the pipeline cache).
- Live `--window --gpu`: truck 21-23 fps, 70-76% speed (software: 14-18 fps, 46-60%);
  after the truck (VBlank 9454+, Littleroot) 14-15 fps, 46-50%. The window shows the
  lit truck interior and Littleroot.
- Frame differences against software, 118 frames dumped by both (`--dump-frames`,
  8900-9500, matched by VBlank, compared per channel):
  - more than 8 levels: 8893 of 22656000 pixels (0.039%); median 6 pixels per frame,
    worst VBlank 9266 with 202; isolated triangle-edge pixels (coverage rule differs) and
    one column at x=277 on the bottom screen (a sprite edge);
  - any difference: 25.0% of pixels, largest 91 levels, 2 of 118 frames identical. Most
    are off by 1-2 from blend rounding (the GPU blends in float with the target's
    rounding, the software renderer in integers) and interpolation precision.
- `cargo test -p eonrs-gpu --features wgpu` draws six scenes both ways (depth test,
  textures plus six TEV stages into RGB565, stencil, lighting with a LUT, texture read of
  a GPU target within a list, memory changed between lists) and compares decoded colour
  within 2 levels (more for 4-6-bit formats) and depth within 0x1000, allowing 4% of
  pixels to differ; actual: at most 7 colour and 13 depth pixels in one scene.

Uncertainty: blend rounding is the main source of small differences; exact integer
blending would need programmable blending (not in wgpu). GPU execution time itself is
not measured (no timer queries); the report's GPU wait is CPU time spent blocked. The Step 12 hint that the
vertex stage (1.0 s per 301 VBlanks) and list overhead are next still holds.

### Live frame profile and the memory fill fix (2026-12-10)

`--profile-frames N` (opt-in, any mode) prints where the emulation thread's wall time
goes every N VBlanks: lifted game code (outside SVCs), HLE, guest thread hand-offs,
renderer stages (vertex, geometry, triangle setup, batches, rest of the list), GPU target
write-back before GX commands, screen decode, frame hand-over and pacing sleep, with the
GPU wait and the window thread's present time beside them. A second line per period lists
DSP audio frames and the SVCs, IPC requests and GX commands that took the most time
(inclusive). Probes are relaxed atomics, off unless the flag is given
(`crates/eonrs-runtime/src/hle/profile.rs`).

Live `--window --gpu`, `01-house`, RTX 3060, ms per VBlank (the game presents every
second VBlank):

| | truck (8880-9420) | Littleroot (9420-9780) |
|---|---|---|
| total | 22.1 | 33.5 |
| renderer (vertex / setup / batches / list rest) | 8.8 (3.0 / 1.9 / 2.1 / 1.8) | 16.7 (7.0 / 3.4 / 2.5 / 3.8) |
| HLE without the renderer | 7.5 | 9.9 |
| GPU target write-back for GX commands | 2.5 | 3.3 |
| game code | 2.1 | 2.0 |
| pacing / screen decode / thread wake | 0.6 / 0.5 / 0.2 | 0.9 / 0.5 / 0.2 |

Nearly all HLE time was `GSP::TriggerCmdReqQueue` running GX MemoryFill: 5.5-10 ms per
VBlank (8 ms even with draws skipped), because `gsp_fill` built its buffer byte by byte
with a modulo per byte. It now builds one page of the pattern and copies it a page at a
time (`fill_pattern`, unit-tested against a byte-by-byte fill). Frames of the whole
`01-house` replay (VBlank 0-12700, 377 dumps, software and `--gpu`) are byte-identical
before and after. After: truck 18.3 ms per VBlank, 28.2 fps (94%, up from 22.6 fps /
75%); Littleroot 22.8 ms, 21.9 fps (73%, up from about 15 fps / 50%); HLE 1.8-2.2 ms.

Also seen: the pacer sleeps 0.3-1 ms per VBlank even when the run is behind, because it
paces each VBlank and cheap and expensive VBlanks alternate.

**Vertex shader per draw on all cores.** Without a geometry shader, a draw now reads all
its indices first, loads each distinct vertex once in first-use order (on the calling
thread: guest memory access is not shared), runs the vertex shader on them on the
renderer pool (`par_iter` in chunks of at least 32, draws of 128+ distinct vertices; the
shader keeps no state between vertices, so outputs equal a serial run) and assembles in
index order. An unmapped index buffer still stops the draw after the vertices before it.
The boot report and `--profile-frames` show the load part separately. Headless truck
(`--gpu`, 8900-9200): vertex 1.0 s -> 0.53 s (load 0.06 s), renderer 17.6 -> 13.9 ms per
VBlank. `01-house` frames (377 dumps, software and `--gpu`) byte-identical. Live:
truck 28.2 -> 29.8 fps (100%, paced, 4.4 ms per VBlank to spare); Littleroot 21.9 ->
28.2 fps (94%), 17.8 ms per VBlank of which vertex 3.2, setup 3.1, batches 2.1, list rest
2.1, GX write-back 3.0, game 1.9, HLE 1.7.

Not done: caching vertex loads across frames. Loading is 0.06 s of the 0.53 s (0.2 ms per
VBlank) and a safe cache would have to compare the buffer bytes each draw anyway, so it
would save only the decode. Loads now all happen before the draw's first triangle opens a
batch; a vertex buffer that overlaps a render target written back by that batch's texture
sync would see the older bytes (not seen in this game).

### Vtable targets behind padding and fall-through; touch checked (2026-12-10)

The first battle (`replays/07-first-battle.txt`) stopped at VBlank 33999 on
"unregistered call target main:0x003397FC", reached through a vtable word at 0x005DC9D0
from DllBattle. The atlas record 0x003397F8-0x00339824 starts with one padding
`mov r0, r0`; the function starts after it. `data_pointer_targets` (`eonrs-gen`) derives
an entry for a `.rodata`/`.data` pointer into a record only when the word before the
target is an unconditional terminator, so it skipped this one. It now skips padding NOPs
(ARM `mov r0, r0`, Thumb `mov r8, r8`) before that check and accepts a target preceded
only by padding back to the record start. With that, the run stopped on main:0x00339784
(vtable 0x005DC9D4): the function in record 0x00339734 ends `pop {r4-r6, lr}` and falls
through a NOP into it, so no terminator precedes it at all. A pointer target whose first
instruction pushes `lr` (`push {.., lr}`, `str lr, [sp, #-4]!`, Thumb `push {.., lr}`)
now counts as a function start too. `cargo lift`: 4 shards changed (these two entries plus
three more pointer targets the rule found); the battle then runs to the end.

Touch: the `01-house` naming taps (VBlank 6440-6560) type into the keyboard, and in
battle FIGHT and the move are chosen by touch, so touch input reaches the game. A tap on
the starter ball (265, 112) for 9 VBlanks did nothing; the D-pad works there. Not
investigated further.

The starter selection's top screen shows olive horizontal bars over the background;
the software renderer draws them too (`--gpu` against software, VBlank 33500-33780: 0.012%
of pixels differ by more than 8 levels), so they are not a GPU renderer difference.
Whether they are the game's own design needs a reference capture.
# Alpha Sapphire save reload investigation

The isolated player snapshot contains a complete 483,328-byte `/main`.
The existing legacy Bug Lab PKHeX provider (26.10.18, `validate`) accepted
its title, structure, and block checksums. The same provider rejected a
scratch copy with one byte changed, confirming the integrity check was active.
Native reload opened the save archive and read every requested `/main` range
at the requested length. The on-disk snapshot hash stayed stable across the
diagnostic relaunch. This narrows the investigation to the runtime response
or guest validation after reading.

Three mechanisms were checked in order: damaged saved bytes (validate an
extracted copy), truncation or a missing range (compare read offsets and
returned lengths), and incomplete archive IPC state (trace commands after
the last read). The third check identified a definite protocol mismatch.
FS command `0x086F` for slot `0x1000` fell through the unknown-command reply,
which wrote only the result and left the other words untouched. The documented
response carries a found flag, a gamecard flag and a 64-bit value after the
result. Native HLE now implements that reply and stores values set by
`0x086E` in the same player snapshot as the save files. Existing snapshots
without the field have no stored secure values. Guest integrity checks still
run normally.

Regression procedure: use the existing legacy validator in read-only mode
on an isolated snapshot's extracted `/main`. Run the runtime test
`this_save_secure_value_replies_with_full_ipc_shape` and boot test
`player_snapshot_round_trips_and_locks_until_session_ends`. Open a copy
with the lifted boot, save inside the game, close normally, and reopen the
same copy. Compare the boot reports and observe whether the game offers
Continue. The snapshot currently flushes on clean exit. Archive commit
durability during abrupt termination is a separate open issue.

The full secure-value reply alone did not remove the warning. A fresh boot
traced five ExtData directory creates. On reload the native directory read
returned an empty listing because the creates were discarded. Native HLE now
stores save directories, enumerates them in the guest IPC format, and includes
them in the existing snapshot. The owner confirmed that the original save
loaded from an isolated copy seeded with the five directory entries from the
legacy implementation. The runtime test
`extdata_root_lists_guest_created_directory_once` and the extended snapshot
round-trip test passed. Fresh guest-created directory persistence still needs
the full live save and reload check.

## Renderer milestones and live diagnostics

Step 11: a software PICA200 renderer (`crates/eonrs-pica`, feature `pica-sw`). With it
the boot renders Language Select, the title logo and the opening dialogue. See "Software
PICA200 renderer (Step 11)" in [translator.md](translator.md). Step 11b adds geometry
shaders (point, fixed and variable input modes, EMIT/SETEMIT) and geometry primitive mode,
plus renderer stage timings and drop counters in the boot report; see "Geometry shaders
and renderer diagnostics (Step 11b)". Step 11c follows command buffer jumps (0x238-0x23D) and fills CFG block 0x00050005 (stereo camera settings), which brought the 3D title and intro scenes; see "Command buffer jumps and the stereo camera block (Step 11c)". Step 11d adds fragment lighting, render-target/texture coherency, `--trace-draws`, fixes switch cases the atlas split off (lifted fault at VBlank 6250) and pins the `diff_arm_200` case set; see "Fragment lighting, render target coherency, switch case extension (Step 11d)". Step 12 makes the
renderer fast enough for live play in most scenes: a draw's triangles are shaded as one
batch split into row bands across threads (byte-identical to one thread), decoded textures
are kept across command lists, guest bulk reads copy a page at a time; a wgpu renderer is
started in `crates/eonrs-gpu` (feature `wgpu`, not wired in) and developer builds record
every live session (`dev-play.bat`, [dev-play.md](../player/dev-play.md)); see "Renderer speed:
threaded shading, texture cache, dev recording (Step 12)". Step 13 wires
`crates/eonrs-gpu` in behind `--gpu` (off by default): fragments are shaded on the GPU
(TEV stages 0-5, textures 0-2, stencil, fragment lighting) into GPU-resident render
targets written back to guest memory at GX commands and texture reads; the truck runs at
16.2 ms per VBlank (software 26.2) and 21-23 fps live; see "GPU renderer behind `--gpu`
(Step 13)". Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Live mode: `cargo build --release -p eonrs-boot --features window`, then
`eonrs-boot --window` shows both screens in a window (top over bottom, scaled and
centred), paced to 60 Hz, with fps, emulated speed and VBlank in the title. Keyboard
(A=A, S=B, Z=X, X=Y, Q/W=L/R, M or Enter=Start, N or Backspace=Select, T/F/G/H=D-pad,
arrows=circle pad), gamepads (positional, left stick=circle pad) and the mouse on the
bottom screen (touch). `--input-record FILE` saves the merged input in the input-script
format (`<vblank> <buttons> [touch x y] [circle x y]`), so a session replays with
`--input-script FILE`. `--render-from-vblank N` also works live, to skip to a scene. Headless sessions:
`--render-threads N` sets the renderer's threads (default: logical CPUs).
Developer builds (`--features dev`, never player builds) add `--dev-record`: each
`--window` session writes `replays/auto/<UTC time>.txt`, F5 marks a checkpoint (VBlank +
frame hash), and `--verify-checkpoints FILE` replays it headless and compares the frames;
`dev-play.bat` builds and starts this. `--input-follow FILE` reads lines appended to FILE while the run goes (current VBlank in
`FILE.vblank`; creating `FILE.stop` ends the run; while `FILE.until` holds a VBlank the
run has reached it waits there and writes the screens to `FILE.png`) and `--stop-at-vblank N` stops at a
VBlank. `crates/eonrs-diff/examples/ref_call.rs` runs one guest function under the
reference interpreter on memory dumps.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`,
`--trace-from-vblank N`/`--trace-until-vblank N` (bound `--trace-hle`/`--trace-calls`), `--probe-clipped N`, `--trace-draws`.
Build with `--features pica-sw` to render.

