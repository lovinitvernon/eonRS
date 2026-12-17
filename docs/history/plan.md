# eonRS Static Recompilation & `oras-decomp` Replacement Plan

> Historical Step 1 design proposal. See [Project state](../PROJECT_STATE.md) for implemented runtime behavior and [Roadmap](../ROADMAP.md) for current priorities.

## 1. Goal

`eonRS` statically recompiles Pokémon Omega Ruby / Alpha Sapphire (`code.bin` + 145 `CRO0` dynamic modules) into native PC code, while progressively replacing statically recompiled functions with **matching decompiled C++ functions from `oras-decomp`** as they are matched and verified.

This hybrid model gives us two properties at once:
1. **Playability early:** Static recompilation covers all ~74,085 functions across `code.bin` and the 145 CROs so the full game can boot and run on PC long before decompilation reaches 100%.
2. **Clean, maintainable PC code over time:** Every function matched in `oras-decomp` (compiled by `armcc 4.1` to identical 3DS ARMv6 bytes) can replace its lifted counterpart, unlocking native debugging, clean refactoring, widescreen/60 FPS fixes, and readable source without brittle binary patches.

---

## 2. Canonical Function Identity

Both `eonRS` and `oras-decomp` identify functions by a **module-relative key** rather than a runtime virtual address:

```text
FunctionKey = (module_name, module_relative_offset)
```

| Source | Example in `code.bin` | Example in CRO |
|---|---|---|
| `oras-decomp` `config/as-v1.4/matched.csv` (`where`) | `code.bin:0x002DB6F4` | `DllBattle:0x000021F0` |
| Progress Atlas (`atlas.sqlite3` / `records/*.json`) | `("main", 0x002DB6F4)` | `("DllBattle", 0x000021F0)` |
| `eonRS` normalized key | `("main", 0x002DB6F4)` | `("DllBattle", 0x000021F0)` |

Why module-relative keys are mandatory:
- **CRO dynamic relocation:** On 3DS, `ldr:ro` loads each `.cro` at a dynamic base address at runtime. Keying by `(cro_name, file_offset)` (where `.text` begins at `seg[0].offset`, typically `0x180`) is completely independent of runtime load base.
- **Version independence:** `as-v1.4` and `or-v1.4` share identical `DllField` and `DllBattle` layouts while differing in select `code.bin` addresses. Version-specific manifests map `(version, module, offset)` to the same logical C++ symbol.
- **Rename stability:** `oras-decomp` starts with placeholder names (`f_DllBattle_000021F0`, `Unk_...`) and renames them as semantics are discovered. The `(module, offset)` key never changes when a symbol is renamed.

---

## 3. Dispatch & Override Architecture

When the static recompiler (Step 2+) lifts `code.bin` and the 145 CROs, every function entry is registered with a runtime dispatch table (`FunctionDispatchTable`) alongside a priority-ordered override table (`FunctionOverrideTable`):

```text
Guest Call (BL / BLX / vtable slot / CRO import veneer)
        │
        ▼
FunctionDispatchTable::resolve(module_id, offset)
        │
        ├── 1. Decomp override (oras-decomp matched & PC-verified)   [highest priority]
        ├── 2. Runtime HLE / native hook (SVC, IPC, widescreen, etc.)
        ├── 3. Statically recompiled ARM/Thumb function              [default]
        └── 4. ARMv6/Thumb interpreter fallback                      [unindexed / dynamic]
```

### Direct Calls vs Indirect Calls
- **Direct calls (`BL` inside `code.bin` or within a CRO):** The lifter emits a call to a thin stub or indirect slot `DISPATCH[module_id][fn_index]` (or weak-linked C/Rust symbol overridden at link time for `code.bin`). Because indirect table dispatch costs a single predicted load on modern x86-64/ARM64, it allows **hot-swapping** or **CLI-toggling** (`--disable-decomp-overrides`, `--only-override=...`) without regenerating lifted code.
- **Indirect calls (`BLX Rm`, `ldr pc, [...]`, vtable calls):** Look up the target guest virtual address in the active address-space map (`code.bin` static range or currently loaded CRO base ranges) → convert to `(module_id, offset)` → dispatch through the same table.
- **CRO imports/exports (`static.crs` and `*.cro`):** When `ldr:ro` links a CRO, import veneers (`ldr pc, [pc, #-4]` at `0x180+`) resolve to the target `(module_id, offset)`. If the target function has a decomp override, CRO callers automatically hit the decomp override too.

---

## 4. Bridging the 32-bit ARMv6 / 64-bit PC Impedance Mismatch

`oras-decomp` C++ is written to match `armcc 4.1` targeting **32-bit ARMv6 (`sizeof(void*) == 4`)**, while `eonRS` runs natively on **64-bit PC (`sizeof(void*) == 8`)**. A recompiled function and a decomp-matched function MUST be able to operate on the **exact same live game objects** in memory.

### Memory Model: Shared 32-bit Guest Arena
All game RAM (linear heap, `.data`, `.bss`, CRO data/BSS, guest stack) lives inside a contiguous 32-bit guest address space (`GuestMemory`, e.g. a 4 GiB virtual reservation or paged software translation).

### Two-Tier Integration of `oras-decomp` Functions

1. **Tier 1 — ABI Wrapper + `GuestPtr<T>` Portability Layer (Primary Path)**
   - `oras-decomp` headers/sources are compiled for the host PC compiler (`clang++` / `msvc`) with a lightweight compatibility header (`oras_host_compat.h`).
   - All 32-bit pointer fields inside game structs are represented as `GuestPtr<T>` (a 4-byte `uint32_t` wrapper whose `operator->()` and `operator*()` translate through the thread-local guest memory base).
   - Compile-time `static_assert(sizeof(T) == EXPECTED_SIZE)` and `offsetof` checks guarantee **exact binary layout parity** with the 3DS structs mutated by still-recompiled functions.
   - An auto-generated **AAPCS trampoline** bridges `CpuState` to the C++ function:
     - **Recompiled → Decomp:** Unpacks `r0..r3` (including `this` in `r0`), `s0..s15` / `d0..d7` (VFP), and stack arguments `[sp + 0..]` from `CpuState` into C++ parameters, calls the decomp function, writes the return value back to `r0` (or `r0:r1` / `s0` / `d0`), and returns to `lr`.
     - **Decomp → Recompiled:** For any callee not yet matched in `oras-decomp`, a generated reverse-trampoline packs C++ arguments into `CpuState`, invokes `FunctionDispatchTable::call(callee_module, callee_offset)`, and extracts the return value.

2. **Tier 2 — Pure-Value Leaf Functions (Fastest Wins)**
   - Many early `oras-decomp` matches are pure math, bitfield, accessor, or state-query functions that take only scalar registers (`u32`, `i32`, `f32`, `bool`) or read/write primitive fields at fixed offsets from `r0`.
   - These require almost zero struct definitions and can be enabled immediately via thin generated trampolines.

### Virtual Calls & Vtables
`oras-decomp/config/as-v1.4/vtables.csv` (7,086 vtable slots) maps each `(module, vtable_offset, slot)` to its target function.
- Guest objects keep their **original 32-bit vtable pointer** in guest RAM.
- A decomp function performing a virtual call reads the 32-bit vtable pointer + slot from guest RAM and dispatches via `FunctionDispatchTable::call_vaddr(slot_vaddr)`.
- Result: **partial class decompilation works cleanly**—a class can have 2 matched virtual methods running native decomp C++ and 10 unmatched virtual methods running statically recompiled code, sharing the exact same object instance.

---

## 5. Verification Gate (Differential Testing)

A function being listed in `oras-decomp/config/as-v1.4/matched.csv` proves that `armcc 4.1` compiles it to the exact 3DS ARMv6 bytes, **not** that the host 64-bit C++ build is free of UB, signedness, struct-padding, or ABI-trampoline bugs.

Therefore, every decomp replacement passes a **3-stage promotion gate**:

1. **Upstream Match Gate (`oras-decomp`):**
   - `python -I tools/match.py check ...` reports `MATCH`
   - `python -I tools/honest.py src` reports zero forbidden tricks
   - Entry is recorded in `config/as-v1.4/matched.csv` with its content `key`.
2. **Host Portability & Layout Gate (`eonRS`):**
   - Compiles cleanly under host C++ (`-Wall -Werror`) with `GuestPtr<T>` layout `static_assert`s.
3. **Differential Equivalence Gate (`eonRS`):**
   - A test harness snapshots `(CpuState, GuestMemory)` (from synthetic edge-case inputs and/or recorded live game frames).
   - Runs the **statically recompiled** function on snapshot A and the **decomp-replaced** function on snapshot B.
   - Asserts bit-exact equivalence of:
     - return registers (`r0..r3`, `s0..s15`, CPSR flags where relevant),
     - callee-saved registers (`r4..r11`, `sp`, `lr`),
     - every modified byte in `GuestMemory`,
     - the ordered sequence of outbound calls (callee key + arguments) for non-leaf functions.

Only functions passing all 3 gates are enabled in `overrides/decomp_manifest.json`.

---

## 6. Repository Boundary & Build Workflow

`oras-decomp` and `eonRS` remain **separate repositories**:
- `oras-decomp` stays focused on 100% matching 3DS C++ with `armcc 4.1` and zero PC runtime dependencies.
- `eonRS` consumes `oras-decomp` as a read-only sibling checkout (`--oras-decomp-dir ../oras-decomp`) or pinned commit reference, plus an `eonRS`-owned `overrides/decomp_manifest.json` listing:
  - `(module, offset)` key
  - `oras-decomp` source path & `matched.csv` content hash (`key`)
  - ABI signature for trampoline generation
  - differential test status (`verified` / `disabled`)

When `oras-decomp` updates a matched function (e.g., renaming fields or improving readability), `eonRS` detects the `matched.csv` `key` change and automatically re-runs the differential equivalence gate before accepting the update.

---

## 7. Roadmap Beyond Step 1

1. **Step 1 (Current):** `code.bin` + CRO0/CRS binary loader, Progress Atlas boundary & jump-table importer, coverage gap report, and this replacement plan.
2. **Step 2:** Complete function boundary & jump-table recovery (close the Atlas jump-table gap, verify CRO relocation targets, cross-check `oras-decomp/config/as-v1.4/functions.csv` vs `atlas.sqlite3`).
3. **Step 3:** ARMv6 / Thumb-1 / VFPv2 static lifter emitting native Rust/C functions wired to `FunctionDispatchTable`.
4. **Step 4:** Enable the first batch of pure-leaf `oras-decomp` matched functions through the differential test harness and `FunctionOverrideTable`.
