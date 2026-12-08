//! ARMv6K-to-Rust static lifter (ARM mode with VFPv2; see `docs/translator.md`).

pub mod arm_decode;
pub mod codegen;

pub use arm_decode::{decode_arm, ArmInsn, DataOp, VfpArith, VfpInsn, VfpUnary};
pub use codegen::{lift_arm_function, LiftInput, LiftedFunction};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum LiftError {
    #[error("unsupported ARM instruction 0x{word:08X} at {module}:0x{addr:08X}")]
    UnsupportedInstruction {
        module: String,
        addr: u32,
        word: u32,
    },

    #[error("function {name} has empty or misaligned ARM byte slice ({len} bytes)")]
    InvalidSlice { name: String, len: usize },
}

pub type Result<T> = std::result::Result<T, LiftError>;
