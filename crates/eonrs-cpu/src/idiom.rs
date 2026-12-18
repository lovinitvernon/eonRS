//! ARM code idioms the lifter (`eonrs-lift`) and the reference interpreter
//! (`eonrs-diff::interp`) must read the same way.

/// The return address of an ARM PC write at `x` that is a call: within the 8 words before
/// it, LR was last set by `mov lr, pc` or `add lr, pc, #K` to an address `R` after `x`, so
/// the routine it reaches returns to `R` and the code goes on there. This is the pre-BLX
/// call idiom; the movie codec at main 0x001BC6E4 calls its macroblock routines so, through
/// `bx r4`, computed `add pc, rA, rB` jumps and conditional branches, some returning past
/// the next instruction. `word(a)` gives the function's ARM word at `a`, or `None` outside
/// it. The setting instruction is unconditional or has the jump's own condition
/// (`addeq lr, pc, #K; beq ..`, a conditional call). The scan passes conditional branches
/// without link (they leave LR alone) and stops, answering `None`, at anything else that
/// may write LR or PC.
pub fn lr_call_return(x: u32, word: impl Fn(u32) -> Option<u32>) -> Option<u32> {
    let cond = word(x)? >> 28;
    for back in 1..=8u32 {
        let y = x.checked_sub(4 * back)?;
        let w = word(y)?;
        let body = w & 0x0FFF_FFFF;
        let r = if body == 0x01A0_E00F {
            Some(y.wrapping_add(8))
        } else if body & 0x0FFF_FF00 == 0x028F_E000 {
            Some(y.wrapping_add(8).wrapping_add(w & 0xFF))
        } else {
            None
        };
        if let Some(r) = r {
            let applies = w >> 28 == 0xE || w >> 28 == cond;
            return (applies && r > x).then_some(r);
        }
        let conditional_branch = (w >> 25) & 7 == 0b101 && (w >> 24) & 1 == 0 && w >> 28 < 0xE;
        if !conditional_branch && may_write_lr_or_branch(w) {
            return None;
        }
    }
    None
}

fn may_write_lr_or_branch(w: u32) -> bool {
    if w >> 28 == 0xF {
        return true;
    }
    let rd = (w >> 12) & 0xF;
    let load = (w >> 20) & 1 != 0;
    match (w >> 25) & 7 {
        0b101 => true,
        0b100 => load && w & 0xC000 != 0,
        0b010 | 0b011 => load && rd >= 14,
        0b000 | 0b001 => {
            if w & 0x0FFF_FFD0 == 0x012F_FF10 {
                return true;
            }
            let op = (w >> 21) & 0xF;
            let test = (0x8..=0xB).contains(&op) && (w >> 20) & 1 != 0;
            !test && rd >= 14
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(words: &[u32]) -> impl Fn(u32) -> Option<u32> + '_ {
        move |a: u32| words.get((a / 4) as usize).copied()
    }

    #[test]
    fn calls_and_tail_calls() {
        // add lr, pc, #0; bx r4 -> call returning to 8
        assert_eq!(lr_call_return(4, at(&[0xE28F_E000, 0xE12F_FF14])), Some(8));
        // mov lr, pc; bx r4
        assert_eq!(lr_call_return(4, at(&[0xE1A0_E00F, 0xE12F_FF14])), Some(8));
        // add lr, pc, #0xc; bne ..; sub r6, pc, #..; ldr r7, ..; add pc, r6, r7 (0x10)
        let codec = [0xE28F_E00C, 0x1AFF_FFEE, 0xE24F_6FD7, 0xE796_710C, 0xE086_F007];
        assert_eq!(lr_call_return(0x10, at(&codec)), Some(0x14));
        // ... and the conditional branch at 4 returns there too
        assert_eq!(lr_call_return(4, at(&codec)), Some(0x14));
        // LR reloaded in between -> not a call
        assert_eq!(lr_call_return(0x10, at(&[0xE28F_E00C, 0xE59F_E000, 0xE1A0_7007, 0xE1A0_7007, 0xE086_F007])), None);
        // LR pointing back -> not a call
        assert_eq!(lr_call_return(0x10, at(&[0xE1A0_E00F, 0, 0, 0, 0xE12F_FF14])), None);
        // no LR set: a tail call
        assert_eq!(lr_call_return(4, at(&[0xE1A0_0000, 0xE12F_FF14])), None);
        // addeq lr, pc, #0xc; beq ..; cmp; addne; blne (0x10 is the return point)
        let cond_call = [0x028F_E00C, 0x0A00_0C94, 0xE356_0000, 0x1084_4006, 0x1B00_0C91];
        assert_eq!(lr_call_return(4, at(&cond_call)), Some(0x14));
        // a conditional LR set does not make a jump with another condition a call
        assert_eq!(lr_call_return(4, at(&[0x028F_E00C, 0x1A00_0C94])), None);
        // an unconditional branch in between ends the scan
        assert_eq!(lr_call_return(8, at(&[0xE28F_E004, 0xEA00_0000, 0xE12F_FF14])), None);
    }
}
