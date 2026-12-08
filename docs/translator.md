# eonRS ARMv6K / Thumb-1 to Rust Static Lifter Design

> **Status:** Design document only (Step 3). No CPU translator code is implemented yet.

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
- **VFP vector mode (`FPSCR.LEN`/`STRIDE`):** Checked statically/dynamically; if `LEN == 0` (the 99.9% scalar case), emit direct scalar ops; otherwise invoke a small runtime helper.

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

All 3DS guest memory (`code.bin`, loaded CROs, linear heap, stack, TLS, shared memory) resides in a 32-bit guest address space managed by `GuestMemory`, which is **shared verbatim** with `oras-decomp` C++ overrides (see [docs/plan.md](plan.md)).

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
3. **Differential lockstep against `oras-decomp`:** Once Step 4 lifts a module, run the same snapshots against `oras-decomp` C++ overrides as specified in [docs/plan.md](plan.md).
