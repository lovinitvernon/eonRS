//! Differential test suite: runs 20 lifted ARMv6K Rust functions against their
//! unmodified matched C++ counterparts from `oras-decomp` on identical randomized
//! inputs and guest memory, asserting bit-exact agreement on registers and memory.

#![cfg(has_diff_targets)]

use eonrs_diff::{
    cpp_f_DllBattle_00003ED0, cpp_f_DllBattle_00015D64, cpp_f_DllBattle_0002BE58,
    cpp_f_DllBattle_0004660C, cpp_f_DllBattle_0004F578, cpp_f_DllBattle_000502EC,
    cpp_f_DllBattle_000508A8, cpp_f_DllBattle_000A748C, cpp_f_DllBattle_000CDEFC,
    cpp_f_DllField_000152A4, cpp_f_DllField_00026BCC, cpp_f_DllField_000271B0,
    cpp_f_DllField_00037B0C, cpp_f_DllField_00039808, cpp_f_DllField_0007F2E8,
    cpp_f_DllField_000871F4, cpp_f_DllField_0008AED4, cpp_f_DllField_000D8E40,
    cpp_f_DllField_000D9E8C, cpp_f_DllField_000E5E98, lifted,
};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};

/// Deterministic xorshift64* PRNG (no external crate dependency needed).
struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(4) {
            let v = self.next_u32().to_le_bytes();
            for (dst, &src) in chunk.iter_mut().zip(v.iter()) {
                *dst = src;
            }
        }
    }
}

const RAM_BASE: u32 = 0x0800_0000;
const RAM_SIZE: usize = 0x4000; // 16 KiB covers all object offsets (up to 0x1080) + stack
const OBJ_OFF: usize = 0x0100;
const OBJ_ADDR: u32 = RAM_BASE + OBJ_OFF as u32;
const SP_ADDR: u32 = RAM_BASE + 0x3F00;
const TRIALS: usize = 200;

fn setup_cpu(r0: u32, r1: u32, r2: u32, r3: u32, rng: &mut Rng) -> CpuState {
    let mut cpu = CpuState::default();
    cpu.r[0] = r0;
    cpu.r[1] = r1;
    cpu.r[2] = r2;
    cpu.r[3] = r3;
    // Populate callee-saved registers r4..r11 with random sentinels to verify preservation.
    for reg in 4..=11 {
        cpu.r[reg] = rng.next_u32();
    }
    cpu.r[12] = rng.next_u32();
    cpu.r[13] = SP_ADDR;
    cpu.r[14] = 0x0010_0000;
    cpu
}

fn check_callee_saved(before: &CpuState, after: &CpuState, name: &str) {
    for reg in 4..=11 {
        assert_eq!(
            before.r[reg], after.r[reg],
            "{name}: callee-saved r{reg} clobbered"
        );
    }
    assert_eq!(before.r[13], after.r[13], "{name}: SP clobbered");
}

#[test]
fn differential_20_matched_arm_functions() {
    let mut rng = Rng(0xE04E_5253_DEAD_BEEF);
    let mut passed = 0usize;
    let total = 20usize;

    // 1. f_DllBattle_000502EC(u32 value) -> u32
    for t in 0..TRIALS {
        let v = if t == 0 { 0 } else if t == 1 { u32::MAX } else { rng.next_u32() };
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        let mem_c = mem_r.clone();
        let cpu0 = setup_cpu(v, 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_000502EC(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_000502EC(v) };
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_000502EC");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_000502EC trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 2. f_DllBattle_000A748C(s32 a, s32 b) -> s32
    for t in 0..TRIALS {
        let (a, b) = match t {
            0 => (i32::MIN, i32::MAX),
            1 => (i32::MAX, i32::MIN),
            2 => (-1, 0),
            3 => (42, 42),
            _ => (rng.next_u32() as i32, rng.next_u32() as i32),
        };
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        let cpu0 = setup_cpu(a as u32, b as u32, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_000A748C(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_000A748C(a, b) } as u32;
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_000A748C");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_000A748C trial {t}");
    }
    passed += 1;

    // 3. f_DllBattle_00015D64(s32 value) -> bool
    for t in 0..TRIALS {
        let v = match t {
            0..=5 => t as i32,
            6 => -2,
            _ => rng.next_u32() as i32,
        };
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        let cpu0 = setup_cpu(v as u32, 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_00015D64(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_00015D64(v) };
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_00015D64");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_00015D64 trial {t}");
    }
    passed += 1;

    // 4. f_DllBattle_000CDEFC(u32, u32, u32 kind, u32, u32 id) -> bool (5th arg on guest stack!)
    for t in 0..TRIALS {
        let (kind, id) = match t {
            0 => (4, 0x6A),
            1 => (4, 0x6B),
            2 => (3, 0x6A),
            _ => (rng.next_u32() & 7, rng.next_u32() & 0x7F),
        };
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        mem_r.write_u32(SP_ADDR, id);
        let mem_c = mem_r.clone();
        let a = rng.next_u32();
        let b = rng.next_u32();
        let d = rng.next_u32();
        let cpu0 = setup_cpu(a, b, kind, d, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_000CDEFC(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_000CDEFC(a, b, kind, d, id) };
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_000CDEFC");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_000CDEFC trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 5. f_DllField_000D9E8C() -> u32 (PC-relative literal pool constant 0x5247)
    for t in 0..TRIALS {
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        let cpu0 = setup_cpu(rng.next_u32(), 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_000D9E8C(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllField_000D9E8C() };
        check_callee_saved(&cpu0, &cpu, "f_DllField_000D9E8C");
        assert_eq!(cpu.r[0], expected, "f_DllField_000D9E8C trial {t}");
    }
    passed += 1;

    // Helper macro for void-method(this) functions
    macro_rules! test_void_method {
        ($name:literal, $lifted:path, $cpp:path) => {{
            for t in 0..TRIALS {
                let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
                rng.fill_bytes(&mut mem_r.data);
                let mut mem_c = mem_r.clone();
                let cpu0 = setup_cpu(OBJ_ADDR, rng.next_u32(), rng.next_u32(), rng.next_u32(), &mut rng);
                let mut cpu = cpu0.clone();
                let mut rt = RuntimeCtx::default();
                $lifted(&mut cpu, &mut mem_r, &mut rt);
                unsafe { $cpp(mem_c.data.as_mut_ptr().add(OBJ_OFF)) };
                check_callee_saved(&cpu0, &cpu, $name);
                assert_eq!(mem_r.data, mem_c.data, "{} memory mismatch trial {t}", $name);
            }
            passed += 1;
        }};
    }

    // 6. f_DllBattle_0004660C (PC-relative literal + strb + strh [r3, r0])
    test_void_method!("f_DllBattle_0004660C", lifted::f_DllBattle_0004660C, cpp_f_DllBattle_0004660C);

    // 7. f_DllBattle_0004F578 (this -> u32, bitfield check)
    for t in 0..TRIALS {
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        if t % 2 == 0 {
            let v = (rng.next_u32() & !0xF) | 1;
            mem_r.write_u32(OBJ_ADDR, v);
        }
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_0004F578(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_0004F578(mem_c.data.as_mut_ptr().add(OBJ_OFF)) };
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_0004F578");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_0004F578 trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 8. f_DllField_000152A4
    test_void_method!("f_DllField_000152A4", lifted::f_DllField_000152A4, cpp_f_DllField_000152A4);

    // 9. f_DllField_000271B0
    test_void_method!("f_DllField_000271B0", lifted::f_DllField_000271B0, cpp_f_DllField_000271B0);

    // 10. f_DllField_000871F4(this, bool on)
    for t in 0..TRIALS {
        let on = (t & 1) as u32;
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, on, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_000871F4(&mut cpu, &mut mem_r, &mut rt);
        unsafe { cpp_f_DllField_000871F4(mem_c.data.as_mut_ptr().add(OBJ_OFF), on) };
        check_callee_saved(&cpu0, &cpu, "f_DllField_000871F4");
        assert_eq!(mem_r.data, mem_c.data, "f_DllField_000871F4 trial {t}");
    }
    passed += 1;

    // 11. f_DllField_0008AED4(this, s32 i) -> u32
    for t in 0..TRIALS {
        let i = (t % 4) as i32;
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        if t % 2 == 0 {
            mem_r.write_u8(OBJ_ADDR + 0x1C0 + i as u32, 1);
        }
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, i as u32, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_0008AED4(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllField_0008AED4(mem_c.data.as_mut_ptr().add(OBJ_OFF), i) };
        check_callee_saved(&cpu0, &cpu, "f_DllField_0008AED4");
        assert_eq!(cpu.r[0], expected, "f_DllField_0008AED4 trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 12. f_DllField_000D8E40
    test_void_method!("f_DllField_000D8E40", lifted::f_DllField_000D8E40, cpp_f_DllField_000D8E40);

    // 13. f_DllBattle_00003ED0
    test_void_method!("f_DllBattle_00003ED0", lifted::f_DllBattle_00003ED0, cpp_f_DllBattle_00003ED0);

    // 14. f_DllBattle_0002BE58(this) -> bool
    for t in 0..TRIALS {
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        match t % 4 {
            0 => { mem_r.write_u8(OBJ_ADDR + 0x50, 0); mem_r.write_u8(OBJ_ADDR + 0x64, 0); }
            1 => { mem_r.write_u8(OBJ_ADDR + 0x50, 0); }
            2 => { mem_r.write_u8(OBJ_ADDR + 0x64, 0); }
            _ => {}
        }
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllBattle_0002BE58(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllBattle_0002BE58(mem_c.data.as_mut_ptr().add(OBJ_OFF)) };
        check_callee_saved(&cpu0, &cpu, "f_DllBattle_0002BE58");
        assert_eq!(cpu.r[0], expected, "f_DllBattle_0002BE58 trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 15. f_DllField_00026BCC
    test_void_method!("f_DllField_00026BCC", lifted::f_DllField_00026BCC, cpp_f_DllField_00026BCC);

    // 16. f_DllField_00037B0C
    test_void_method!("f_DllField_00037B0C", lifted::f_DllField_00037B0C, cpp_f_DllField_00037B0C);

    // 17. f_DllField_00039808(this, bool on)
    for t in 0..TRIALS {
        let on = (t & 1) as u32;
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, on, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_00039808(&mut cpu, &mut mem_r, &mut rt);
        unsafe { cpp_f_DllField_00039808(mem_c.data.as_mut_ptr().add(OBJ_OFF), on) };
        check_callee_saved(&cpu0, &cpu, "f_DllField_00039808");
        assert_eq!(mem_r.data, mem_c.data, "f_DllField_00039808 trial {t}");
    }
    passed += 1;

    // 18. f_DllField_0007F2E8(this) -> bool (0xFFFF check via sub #0xff00 + subs #0xff)
    for t in 0..TRIALS {
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        if t % 3 == 0 {
            mem_r.write_u32(OBJ_ADDR + 0x7E4, 0xFFFF);
        } else if t % 3 == 1 {
            mem_r.write_u32(OBJ_ADDR + 0x7E4, 0xFF00);
        }
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, 0, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_0007F2E8(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllField_0007F2E8(mem_c.data.as_mut_ptr().add(OBJ_OFF)) };
        check_callee_saved(&cpu0, &cpu, "f_DllField_0007F2E8");
        assert_eq!(cpu.r[0], expected, "f_DllField_0007F2E8 trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    // 19. f_DllBattle_000508A8(this) (tst #0x1000000 + orrne #0x10000000 + strne)
    test_void_method!("f_DllBattle_000508A8", lifted::f_DllBattle_000508A8, cpp_f_DllBattle_000508A8);

    // 20. f_DllField_000E5E98(this, s32 i) -> u32
    for t in 0..TRIALS {
        let i = (t % 4) as i32;
        let mut mem_r = GuestMemory::new(RAM_BASE, RAM_SIZE);
        rng.fill_bytes(&mut mem_r.data);
        let mut mem_c = mem_r.clone();
        let cpu0 = setup_cpu(OBJ_ADDR, i as u32, 0, 0, &mut rng);
        let mut cpu = cpu0.clone();
        let mut rt = RuntimeCtx::default();
        lifted::f_DllField_000E5E98(&mut cpu, &mut mem_r, &mut rt);
        let expected = unsafe { cpp_f_DllField_000E5E98(mem_c.data.as_mut_ptr().add(OBJ_OFF), i) };
        check_callee_saved(&cpu0, &cpu, "f_DllField_000E5E98");
        assert_eq!(cpu.r[0], expected, "f_DllField_000E5E98 trial {t}");
        assert_eq!(mem_r.data, mem_c.data);
    }
    passed += 1;

    println!(
        "=== Step 4 Differential Result: {passed} / {total} matched ARM functions agreed bit-for-bit across {} trials each ({} total runs) ===",
        TRIALS,
        passed * TRIALS
    );
    assert_eq!(passed, total);
}
