//! Running PICA200 command lists on the software renderer (`eonrs-pica`, feature
//! `pica-sw`). The renderer addresses memory physically, as the GPU registers do; this
//! adapter maps FCRAM, VRAM and DSP RAM back to the title's virtual addresses.

use eonrs_pica::GpuMem;

use super::{phys_to_virt, Os};
use crate::GuestMemory;

struct PhysMem<'a> {
    mem: &'a mut GuestMemory,
    linear_base: u32,
}

impl PhysMem<'_> {
    fn map(&self, paddr: u32, len: usize) -> Option<u32> {
        let start = phys_to_virt(self.linear_base, paddr)?;
        let last = phys_to_virt(self.linear_base, paddr.checked_add(len.max(1) as u32 - 1)?)?;
        (last.wrapping_sub(start) as usize == len.max(1) - 1).then_some(start)
    }
}

impl GpuMem for PhysMem<'_> {
    fn read(&mut self, paddr: u32, out: &mut [u8]) -> bool {
        match self.map(paddr, out.len()) {
            Some(v) if self.mem.pages().is_range_mapped(v, out.len() as u32) => {
                self.mem.read_bytes(v, out);
                true
            }
            _ => false,
        }
    }
    fn write(&mut self, paddr: u32, data: &[u8]) -> bool {
        match self.map(paddr, data.len()) {
            Some(v) if self.mem.pages().is_range_mapped(v, data.len() as u32) => {
                self.mem.write_bytes(v, data);
                true
            }
            _ => false,
        }
    }
}

impl Os {
    /// GX command 1: render the command list at virtual address `va`, `size` bytes.
    pub fn gsp_render_command_list(&mut self, mem: &mut GuestMemory, va: u32, size: u32) -> String {
        let size = size & !7;
        if size == 0 || size > 0x0100_0000 || !mem.pages().is_range_mapped(va, size) {
            return "(unmapped, not rendered)".into();
        }
        let mut bytes = vec![0u8; size as usize];
        mem.read_bytes(va, &mut bytes);
        let words: Vec<u32> = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
        let before = self.pica.stats.clone();
        let mut phys = PhysMem { mem, linear_base: self.linear_base };
        self.pica.run_command_list(&words, &mut phys);
        let s = &self.pica.stats;
        format!("rendered: {} draws, {} triangles, {} fragments", s.draws - before.draws, s.triangles - before.triangles, s.fragments - before.fragments)
    }
}
