mod thumb_cases;
include!(concat!(env!("OUT_DIR"), "/thumb_tests.rs"));
use eonrs_diff::arm_ref::{run_arm_ref_with_calls, RETURN_SENTINEL};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};

fn callee(target: u32, cpu: &mut CpuState, _: &mut GuestMemory, _: &mut dyn eonrs_runtime::Rt) {
    assert_eq!(target, 0x2000);
    assert!(!cpu.thumb);
    cpu.r[0] = cpu.r[0].wrapping_add(17);
    cpu.thumb = cpu.r[14] & 1 != 0;
}

#[test]
fn compiled_thumb_matches_independent_reference() {
    for ((name, halfwords), function) in thumb_cases::THUMB_CASES.iter().zip(FUNCTIONS) {
        let bytes: Vec<u8> = halfwords.iter().flat_map(|h| h.to_le_bytes()).collect();
        for seed in 0..32u32 {
            let mut cpu = CpuState::default();
            for i in 0..13 {
                cpu.r[i] = seed.wrapping_mul(0x9e3779b9).rotate_left(i as u32);
            }
            cpu.r[5] = 0x2000;
            cpu.r[6] = 0x8100;
            cpu.r[7] = 4;
            cpu.r[13] = 0x8f00;
            cpu.r[14] = RETURN_SENTINEL;
            cpu.thumb = true;
            cpu.c = seed & 1 != 0;
            cpu.v = seed & 2 != 0;
            cpu.n = seed & 4 != 0;
            cpu.z = seed & 8 != 0;
            let mut mem = GuestMemory {
                base_vaddr: 0x8000,
                data: vec![0xa5; 4096],
                wrap_addresses: false, paged: None,
            };
            let mut expected = cpu.clone();
            let mut expected_mem = mem.clone();
            run_arm_ref_with_calls(
                0x1000,
                &bytes,
                &mut expected,
                &mut expected_mem,
                1000,
                &mut |target, cpu, mem| callee(target, cpu, mem, &mut RuntimeCtx::default()),
            )
            .unwrap();
            let mut rt = RuntimeCtx::default();
            rt.max_blocks = 1000;
            rt.dispatch
                .register(0x2000, |cpu, mem, rt| callee(0x2000, cpu, mem, rt));
            function(&mut cpu, &mut mem, &mut rt);
            assert!(!rt.timed_out, "{name}");
            assert_eq!(&cpu.r[..15], &expected.r[..15], "{name} seed {seed}");
            assert_eq!(
                (cpu.n, cpu.z, cpu.c, cpu.v, cpu.thumb),
                (
                    expected.n,
                    expected.z,
                    expected.c,
                    expected.v,
                    expected.thumb
                ),
                "{name} seed {seed}"
            );
            assert_eq!(mem.data, expected_mem.data, "{name} seed {seed}");
        }
    }
}

#[test]
fn arm_to_thumb_interworking_executes_lifted_callee() {
    let cases: &[(eonrs_runtime::LiftedFn, &[u32])] = &[
        (arm_calls_thumb_imm, &[0xe92d4000, 0xfa0003fd, 0xe8bd8000]),
        (arm_calls_thumb_reg, &[0xe92d4000, 0xe12fff35, 0xe8bd8000]),
        (arm_bx_thumb, &[0xe12fff15]),
    ];
    for &(function, words) in cases {
        let mut code = vec![0; 0x1004];
        for (i, w) in words.iter().enumerate() {
            code[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        code[0x1000..].copy_from_slice(&[1, 0x30, 0x70, 0x47]);
        let mut cpu = CpuState::default();
        cpu.r[0] = 41;
        cpu.r[5] = 0x2001;
        cpu.r[13] = 0x8f00;
        cpu.r[14] = RETURN_SENTINEL;
        let mut mem = GuestMemory {
            base_vaddr: 0x8000,
            data: vec![0; 4096],
            wrap_addresses: false, paged: None,
        };
        let mut expected = cpu.clone();
        let mut expected_mem = mem.clone();
        eonrs_diff::arm_ref::run_arm_ref(0x1000, &code, &mut expected, &mut expected_mem, 100)
            .unwrap();
        let mut rt = RuntimeCtx::default();
        rt.dispatch.register(0x2000, thumb_callee);
        function(&mut cpu, &mut mem, &mut rt);
        assert_eq!(cpu.r[0], 42);
        assert!(!cpu.thumb);
        assert_eq!(&cpu.r[..15], &expected.r[..15]);
        assert_eq!(mem.data, expected_mem.data);
    }
}

#[test]
fn switch8_matches_raw_arm_helper_including_default_and_flags() {
    let bytes = thumb_cases::switch8_bytes();
    for index in [0, 1, 2, 3, 4, 255, u32::MAX] {
        let mut cpu = CpuState::default();
        cpu.thumb = true;
        cpu.r[0] = index;
        cpu.r[13] = 0x8f00;
        cpu.r[14] = RETURN_SENTINEL;
        let mut mem = GuestMemory {
            base_vaddr: 0x8000,
            data: vec![0; 4096],
            wrap_addresses: false, paged: None,
        };
        let mut expected = cpu.clone();
        let mut expected_mem = mem.clone();
        eonrs_diff::arm_ref::run_arm_ref(0x1000, &bytes, &mut expected, &mut expected_mem, 100)
            .unwrap();
        thumb_switch8(&mut cpu, &mut mem, &mut RuntimeCtx::default());
        assert_eq!(cpu.r[0], [11, 22, 33, 44][index.min(3) as usize]);
        assert_eq!(&cpu.r[..15], &expected.r[..15]);
        assert_eq!(
            (cpu.n, cpu.z, cpu.c, cpu.v, cpu.thumb),
            (
                expected.n,
                expected.z,
                expected.c,
                expected.v,
                expected.thumb
            )
        );
        assert_eq!(mem.data, expected_mem.data);
        let mut intrinsic = CpuState::default();
        intrinsic.thumb = true;
        intrinsic.r[0] = index;
        intrinsic.r[13] = 0x8f00;
        intrinsic.r[14] = RETURN_SENTINEL;
        let mut intrinsic_mem = GuestMemory {
            base_vaddr: 0x8000,
            data: vec![0; 4096],
            wrap_addresses: false, paged: None,
        };
        eonrs_diff::arm_ref::run_arm_ref_with_switch8(
            0x1000,
            &bytes,
            &mut intrinsic,
            &mut intrinsic_mem,
            100,
            &[0x1100],
            &mut |_, _, _| panic!("unexpected external call"),
        )
        .unwrap();
        assert_eq!(&intrinsic.r[..15], &expected.r[..15]);
    }
}
