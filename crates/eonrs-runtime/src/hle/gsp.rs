//! Just enough of the GSP for a title's graphics initialisation: the interrupt relay
//! queue and the GX command queue in the GSP shared memory block. Memory operations
//! (DMA, memory fill) are carried out; rendering commands (command lists, display
//! transfers, texture copies) are acknowledged with their completion interrupt but do no
//! GPU work.
//!
//! Shared memory layout (per thread index; this HLE gives the title index 0):
//! - `0x000 + 0x40 * i`: interrupt relay queue: `u8 start`, `u8 count`, `u8 missed`,
//!   `u8 flags`, then 0x34 one-byte interrupt ids from offset 0xC.
//! - `0x800 + 0x200 * i`: GX command queue: `u8 index`, `u8 count`, then from offset 0x20
//!   up to 15 commands of 0x20 bytes, consumed from `index`.

use super::{KObj, Os};
use crate::GuestMemory;

/// GSP interrupt ids.
pub mod irq {
    pub const PSC0: u8 = 0;
    pub const PSC1: u8 = 1;
    pub const PDC0: u8 = 2;
    pub const PDC1: u8 = 3;
    pub const PPF: u8 = 4;
    pub const P3D: u8 = 5;
    pub const DMA: u8 = 6;
}

const QUEUE_SLOTS: u32 = 0x34;
const CMD_BUFFER: u32 = 0x800;
const CMD_SLOTS: u32 = 15;

/// VRAM: physical 0x18000000, mapped at 0x1F000000 (6 MiB).
const VRAM_PADDR: u32 = 0x1800_0000;
const VRAM_VADDR: u32 = 0x1F00_0000;
const VRAM_SIZE: u32 = 0x60_0000;

impl Os {
    /// Physical address (as GX commands give them) to the title's virtual address.
    pub fn gsp_phys_to_virt(&self, paddr: u32) -> Option<u32> {
        if (VRAM_PADDR..VRAM_PADDR + VRAM_SIZE).contains(&paddr) {
            return Some(paddr - VRAM_PADDR + VRAM_VADDR);
        }
        let fcram = super::FCRAM_PADDR;
        if (fcram..fcram + 0x0800_0000).contains(&paddr) {
            return Some(paddr - fcram + self.linear_base);
        }
        None
    }

    /// Queue interrupt `id` for the title's interrupt thread and signal its event.
    pub fn gsp_interrupt(&mut self, mem: &mut GuestMemory, id: u8) {
        let Some((event, q)) = self.gsp else { return };
        let count = u32::from(mem.read_u8(q + 1));
        if count >= QUEUE_SLOTS {
            mem.write_u8(q + 2, 1); // missed
        } else {
            let start = u32::from(mem.read_u8(q));
            mem.write_u8(q + 0xC + (start + count) % QUEUE_SLOTS, id);
            mem.write_u8(q + 1, (count + 1) as u8);
        }
        if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&event) {
            *signaled = true;
        }
        self.gsp_interrupts[usize::from(id.min(6))] += 1;
    }

    /// `TriggerCmdReqQueue`: run every queued GX command. Returns a log note.
    pub fn gsp_run_commands(&mut self, mem: &mut GuestMemory) -> String {
        let Some((_, shmem)) = self.gsp else { return "no interrupt queue registered".into() };
        let buf = shmem + CMD_BUFFER;
        let index = u32::from(mem.read_u8(buf));
        let count = u32::from(mem.read_u8(buf + 1));
        let mut done = Vec::new();
        for k in 0..count.min(CMD_SLOTS) {
            let c = buf + 0x20 + 0x20 * ((index + k) % CMD_SLOTS);
            let w = |i: u32| mem.read_u32(c + 4 * i);
            let (id, p) = (w(0) & 0xFF, [w(1), w(2), w(3), w(4), w(5), w(6), w(7)]);
            match id {
                0 => {
                    // RequestDma(src, dst, size): virtual addresses.
                    let (src, dst, size) = (p[0], p[1], p[2]);
                    if size > 0 && size < 0x0400_0000 && mem.pages().is_range_mapped(src, size) && mem.pages().is_range_mapped(dst, size) {
                        let mut bytes = vec![0u8; size as usize];
                        mem.read_bytes(src, &mut bytes);
                        mem.write_bytes(dst, &bytes);
                    }
                    self.gsp_interrupt(mem, irq::DMA);
                    done.push(format!("DMA 0x{src:08X}->0x{dst:08X} 0x{size:X}"));
                }
                1 => {
                    self.gsp_interrupt(mem, irq::P3D);
                    done.push(format!("CmdList 0x{:08X}+0x{:X} (not rendered)", p[0], p[1]));
                }
                2 => {
                    // MemoryFill: (start, value, end) x2 in physical addresses, then the
                    // two 16-bit controls (bit 0 start, bits 8-9 width: 16/24/32 bits).
                    for (n, (start, value, end, control)) in
                        [(p[0], p[1], p[2], p[6] & 0xFFFF), (p[3], p[4], p[5], p[6] >> 16)].into_iter().enumerate()
                    {
                        if start == 0 {
                            continue;
                        }
                        self.gsp_fill(mem, start, end, value, control);
                        self.gsp_interrupt(mem, if n == 0 { irq::PSC0 } else { irq::PSC1 });
                        done.push(format!("Fill 0x{start:08X}..0x{end:08X}=0x{value:X}"));
                    }
                }
                3 | 4 => {
                    self.gsp_interrupt(mem, irq::PPF);
                    done.push(format!("{} (not rendered)", if id == 3 { "DisplayTransfer" } else { "TextureCopy" }));
                }
                5 => done.push("FlushCacheRegions".into()),
                other => done.push(format!("unknown GX command {other}")),
            }
        }
        mem.write_u8(buf, ((index + count) % CMD_SLOTS) as u8);
        mem.write_u8(buf + 1, 0);
        if done.is_empty() {
            "queue empty".into()
        } else {
            done.join("; ")
        }
    }

    fn gsp_fill(&self, mem: &mut GuestMemory, start: u32, end: u32, value: u32, control: u32) {
        let (Some(a), Some(b)) = (self.gsp_phys_to_virt(start), self.gsp_phys_to_virt(end)) else { return };
        if b <= a || b - a > VRAM_SIZE.max(0x0100_0000) || !mem.pages().is_range_mapped(a, b - a) {
            return;
        }
        let width = match (control >> 8) & 3 {
            0 => 2,
            1 | 3 => 3,
            _ => 4,
        };
        let pattern = value.to_le_bytes();
        let bytes: Vec<u8> = (0..(b - a) as usize).map(|i| pattern[i % width]).collect();
        mem.write_bytes(a, &bytes);
    }
}
