//! Running PICA200 command lists on the software renderer (`eonrs-pica`, feature
//! `pica-sw`), or with shading on the GPU (`eonrs-gpu`, feature `gpu`, `BootConfig::gpu`).
//! The renderer addresses memory physically, as the GPU registers do; this adapter maps
//! FCRAM, VRAM and DSP RAM back to the title's virtual addresses.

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
    fn advance_write_epoch(&mut self) -> Option<u64> {
        Some(self.mem.pages().advance_write_epoch())
    }
    fn range_written_since(&mut self, paddr: u32, len: u32, since: u64) -> bool {
        match self.map(paddr, len as usize) {
            Some(v) => self.mem.pages().range_written_since(v, len, since),
            None => true,
        }
    }
}

impl Os {
    /// Pick the renderer: with `cfg.gpu` (and feature `gpu`) the GPU renderer shades in
    /// place of the software one.
    pub(super) fn init_renderer(&mut self, cfg: &super::BootConfig) {
        self.renderer_note = format!("software ({} threads)", self.pica.threads);
        if !cfg.gpu {
            return;
        }
        #[cfg(feature = "gpu")]
        match eonrs_gpu::device::GpuRenderer::with_cache_dir(Some(&eonrs_loader::paths::work_dir().join("gpu-cache"))) {
            Ok(mut g) => {
                g.sync_on_flush = cfg.gpu_sync_flush;
                g.profile_lists = cfg.profile_every > 0;
                self.renderer_note = format!("GPU: {}{}", g.adapter_name, if g.sync_on_flush { ", targets written back at every flush" } else { "" });
                self.pica.sink = Some(Box::new(g));
            }
            Err(e) => {
                self.renderer_note = format!("software (GPU requested but unavailable: {e})");
                eprintln!("renderer: {}", self.renderer_note);
            }
        }
        #[cfg(not(feature = "gpu"))]
        {
            self.renderer_note = "software (GPU requested but this build has no feature `gpu`)".into();
            eprintln!("renderer: {}", self.renderer_note);
        }
    }

    /// Guest memory `[va, va + len)` is about to be read by a GX command:
    /// render targets kept on the GPU write their pixels back first.
    pub(super) fn gpu_sync(&mut self, mem: &mut GuestMemory, va: u32, len: u32) {
        if self.pica.sink.is_none() || len == 0 {
            return;
        }
        let Some(pa) = self.vaddr_to_paddr(va) else { return };
        let mut phys = PhysMem { mem, linear_base: self.linear_base };
        let t = super::profile::start();
        self.pica.sync_for_read(&mut phys, pa, len);
        super::profile::end(super::profile::Cat::Sync, t);
    }

    /// Guest memory `[va, va + len)` is about to be completely overwritten by a GX command
    /// (e.g. `GX::MemoryFill`): discard fully-covered GPU targets without a read-back.
    pub(super) fn gpu_sync_overwrite(&mut self, mem: &mut GuestMemory, va: u32, len: u32) {
        if self.pica.sink.is_none() || len == 0 {
            return;
        }
        let Some(pa) = self.vaddr_to_paddr(va) else { return };
        let mut phys = PhysMem { mem, linear_base: self.linear_base };
        let t = super::profile::start();
        self.pica.sync_for_overwrite(&mut phys, pa, len);
        super::profile::end(super::profile::Cat::Sync, t);
    }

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
        let t = super::profile::start();
        self.pica.run_command_list(&words, &mut phys);
        super::profile::end(super::profile::Cat::Render, t);
        let s = &self.pica.stats;
        format!("rendered: {} draws, {} triangles, {} fragments", s.draws - before.draws, s.triangles - before.triangles, s.fragments - before.fragments)
    }
}
