//! Differential test crate (`eonrs-diff`): exposes the 20 lifted ARMv6K Rust functions,
//! the 20 natively compiled `oras-decomp` C++ shims, and an independent ARMv6K reference
//! interpreter for full register + CPSR-flag + guest-memory differential verification, which
//! [`interp`] also runs whole guest programs with (`eonrs-boot --interp` / `--compare`).

pub mod arm_ref;
pub mod interp;

#[cfg(has_diff_targets)]
pub mod lifted {
    include!(concat!(env!("OUT_DIR"), "/lifted_20.rs"));
}

#[cfg(has_diff_targets)]
pub mod lifted_200 {
    include!(concat!(env!("OUT_DIR"), "/lifted_200.rs"));
}

#[cfg(has_diff_targets)]
pub mod lifted_vfp50 {
    include!(concat!(env!("OUT_DIR"), "/lifted_vfp50.rs"));
}

#[cfg(has_diff_targets)]
#[link(name = "oras_matched_20", kind = "static")]
extern "C" {
    pub fn cpp_f_DllBattle_000502EC(value: u32) -> u32;
    pub fn cpp_f_DllBattle_000A748C(a: i32, b: i32) -> i32;
    pub fn cpp_f_DllBattle_00015D64(value: i32) -> u32;
    pub fn cpp_f_DllBattle_000CDEFC(a: u32, b: u32, kind: u32, d: u32, id: u32) -> u32;
    pub fn cpp_f_DllField_000D9E8C() -> u32;
    pub fn cpp_f_DllBattle_0004660C(obj: *mut u8);
    pub fn cpp_f_DllBattle_0004F578(obj: *mut u8) -> u32;
    pub fn cpp_f_DllField_000152A4(obj: *mut u8);
    pub fn cpp_f_DllField_000271B0(obj: *mut u8);
    pub fn cpp_f_DllField_000871F4(obj: *mut u8, on: u32);
    pub fn cpp_f_DllField_0008AED4(obj: *mut u8, i: i32) -> u32;
    pub fn cpp_f_DllField_000D8E40(obj: *mut u8);
    pub fn cpp_f_DllBattle_00003ED0(obj: *mut u8);
    pub fn cpp_f_DllBattle_0002BE58(obj: *mut u8) -> u32;
    pub fn cpp_f_DllField_00026BCC(obj: *mut u8);
    pub fn cpp_f_DllField_00037B0C(obj: *mut u8);
    pub fn cpp_f_DllField_00039808(obj: *mut u8, on: u32);
    pub fn cpp_f_DllField_0007F2E8(obj: *mut u8) -> u32;
    pub fn cpp_f_DllBattle_000508A8(obj: *mut u8);
    pub fn cpp_f_DllField_000E5E98(obj: *mut u8, i: i32) -> u32;
}

#[cfg(has_diff_targets)]
pub mod lifted_thumb {
    include!(concat!(env!("OUT_DIR"), "/lifted_thumb.rs"));
}
