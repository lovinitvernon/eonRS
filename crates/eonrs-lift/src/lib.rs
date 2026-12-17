//! ARMv6K-to-Rust static lifter (ARM/Thumb-1 with VFPv2; see `docs/history/translator.md`).

pub mod arm_decode;
pub mod codegen;
pub mod thumb_decode;
pub use thumb_decode::decode_thumb;

pub use arm_decode::{decode_arm, ArmInsn, DataOp, VfpArith, VfpInsn, VfpUnary};
pub use codegen::{
    lift_arm_function, lift_thumb_function, lift_thumb_function_with_switch8, lift_with_options, LiftInput,
    LiftOptions, LiftedFunction,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LiftError {
    #[error("unsupported instruction 0x{word:08X} at {module}:0x{addr:08X}")]
    UnsupportedInstruction {
        module: String,
        addr: u32,
        word: u32,
    },

    #[error("function {name} has empty or misaligned instruction byte slice ({len} bytes)")]
    InvalidSlice { name: String, len: usize },
}

pub type Result<T> = std::result::Result<T, LiftError>;
