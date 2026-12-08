//! Sparse 4 KiB page table over the full 32-bit guest address space.
//!
//! Used by the boot runtime, where the guest has several disjoint regions (code.bin at
//! `0x0010_0000`, heap, linear heap, stack, TLS, shared pages) and where the RO service
//! aliases a caller buffer at a second address (`ldr:ro` maps a CRO buffer at its
//! "mapped address" without copying). Two virtual pages may share one frame.

use crate::Halt;

pub const PAGE_SIZE: u32 = 0x1000;
const PAGE_COUNT: usize = 1 << 20;
const UNMAPPED: u32 = u32::MAX;
/// Table-entry flag: the page is read-only (frame indices stay far below this bit).
const READ_ONLY: u32 = 0x8000_0000;

#[derive(Clone, PartialEq, Eq)]
pub struct PageMap {
    /// Virtual page number -> frame index (`UNMAPPED` if none).
    table: Vec<u32>,
    frames: Vec<Box<[u8; PAGE_SIZE as usize]>>,
}

impl std::fmt::Debug for PageMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mapped = self.table.iter().filter(|&&e| e != UNMAPPED).count();
        write!(f, "PageMap {{ mapped_pages: {mapped}, frames: {} }}", self.frames.len())
    }
}

impl Default for PageMap {
    fn default() -> Self {
        Self::new()
    }
}

#[cold]
#[inline(never)]
fn read_only_write(addr: u32, width: u32) -> ! {
    std::panic::panic_any(Halt::ReadOnlyWrite { addr, width })
}

#[cold]
#[inline(never)]
fn fault(addr: u32, width: u32, write: bool) -> ! {
    std::panic::panic_any(Halt::Fault {
        addr,
        width,
        write,
    })
}

impl PageMap {
    pub fn new() -> Self {
        Self {
            table: vec![UNMAPPED; PAGE_COUNT],
            frames: Vec::new(),
        }
    }

    pub fn is_mapped(&self, addr: u32) -> bool {
        self.table[(addr >> 12) as usize] != UNMAPPED
    }

    /// True if every page touching `[addr, addr+size)` is mapped.
    pub fn is_range_mapped(&self, addr: u32, size: u32) -> bool {
        if size == 0 {
            return true;
        }
        let first = addr >> 12;
        let last = (addr as u64 + size as u64 - 1).min(u32::MAX as u64) as u32 >> 12;
        (first..=last).all(|p| self.table[p as usize] != UNMAPPED)
    }

    /// Map fresh zeroed frames over `[addr, addr+size)` (page-rounded). Pages that are
    /// already mapped are left untouched.
    pub fn map_new(&mut self, addr: u32, size: u32) {
        if size == 0 {
            return;
        }
        let first = addr >> 12;
        let last = ((addr as u64 + size as u64 - 1) >> 12) as u32;
        for p in first..=last {
            if self.table[p as usize] == UNMAPPED {
                self.table[p as usize] = self.frames.len() as u32;
                self.frames.push(Box::new([0; PAGE_SIZE as usize]));
            }
        }
    }

    /// Alias `[src, src+size)` at `dst` (both page aligned): the pages share frames.
    /// Returns false (and maps nothing) if any source page is unmapped.
    pub fn alias(&mut self, dst: u32, src: u32, size: u32) -> bool {
        let pages = size.div_ceil(PAGE_SIZE);
        if !self.is_range_mapped(src, size) {
            return false;
        }
        for i in 0..pages {
            let f = self.table[((src >> 12) + i) as usize];
            self.table[((dst >> 12) + i) as usize] = f;
        }
        true
    }

    /// Make the mapped pages over `[addr, addr+size)` read-only (or writable again). A guest
    /// write to a read-only page stops the run with `Halt::ReadOnlyWrite`, as the 3DS MMU
    /// faults on writes to a process's `.text`/`.rodata`.
    pub fn protect(&mut self, addr: u32, size: u32, read_only: bool) {
        if size == 0 {
            return;
        }
        let first = addr >> 12;
        let last = ((addr as u64 + size as u64 - 1) >> 12) as u32;
        for p in first..=last {
            let e = &mut self.table[p as usize];
            if *e != UNMAPPED {
                *e = if read_only { *e | READ_ONLY } else { *e & !READ_ONLY };
            }
        }
    }

    pub fn is_read_only(&self, addr: u32) -> bool {
        let e = self.table[(addr >> 12) as usize];
        e != UNMAPPED && e & READ_ONLY != 0
    }

    /// True if no page touching `[addr, addr+size)` is mapped.
    pub fn is_range_free(&self, addr: u32, size: u32) -> bool {
        if size == 0 {
            return true;
        }
        let first = addr >> 12;
        let last = (addr as u64 + size as u64 - 1).min(u32::MAX as u64) as u32 >> 12;
        (first..=last).all(|p| self.table[p as usize] == UNMAPPED)
    }

    /// True if `[dst, dst+size)` is already an alias of `[src, src+size)`.
    pub fn shares_frames(&self, dst: u32, src: u32, size: u32) -> bool {
        let pages = size.div_ceil(PAGE_SIZE);
        (0..pages).all(|i| {
            let d = self.table[((dst >> 12) + i) as usize];
            d != UNMAPPED && d == self.table[((src >> 12) + i) as usize]
        })
    }

    /// Remove mappings over `[addr, addr+size)` (frames are leaked; fine for a boot run).
    pub fn unmap(&mut self, addr: u32, size: u32) {
        let pages = size.div_ceil(PAGE_SIZE);
        for i in 0..pages {
            self.table[((addr >> 12) + i) as usize] = UNMAPPED;
        }
    }

    #[inline]
    fn frame(&self, addr: u32, width: u32, write: bool) -> &[u8; PAGE_SIZE as usize] {
        let f = self.table[(addr >> 12) as usize];
        if f == UNMAPPED {
            fault(addr, width, write);
        }
        &self.frames[(f & !READ_ONLY) as usize]
    }

    #[inline]
    fn frame_mut(&mut self, addr: u32, width: u32) -> &mut [u8; PAGE_SIZE as usize] {
        let f = self.table[(addr >> 12) as usize];
        if f == UNMAPPED {
            fault(addr, width, true);
        }
        if f & READ_ONLY != 0 {
            read_only_write(addr, width);
        }
        &mut self.frames[f as usize]
    }

    #[inline]
    pub fn read_u8(&self, addr: u32) -> u8 {
        self.frame(addr, 1, false)[(addr & 0xFFF) as usize]
    }

    #[inline]
    pub fn write_u8(&mut self, addr: u32, val: u8) {
        self.frame_mut(addr, 1)[(addr & 0xFFF) as usize] = val;
    }

    #[inline]
    pub fn read_u16(&self, addr: u32) -> u16 {
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFE {
            let f = self.frame(addr, 2, false);
            u16::from_le_bytes([f[off], f[off + 1]])
        } else {
            u16::from_le_bytes([self.read_u8(addr), self.read_u8(addr.wrapping_add(1))])
        }
    }

    #[inline]
    pub fn write_u16(&mut self, addr: u32, val: u16) {
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFE {
            self.frame_mut(addr, 2)[off..off + 2].copy_from_slice(&val.to_le_bytes());
        } else {
            let b = val.to_le_bytes();
            self.write_u8(addr, b[0]);
            self.write_u8(addr.wrapping_add(1), b[1]);
        }
    }

    #[inline]
    pub fn read_u32(&self, addr: u32) -> u32 {
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFC {
            let f = self.frame(addr, 4, false);
            u32::from_le_bytes([f[off], f[off + 1], f[off + 2], f[off + 3]])
        } else {
            let mut b = [0u8; 4];
            for (i, x) in b.iter_mut().enumerate() {
                *x = self.read_u8(addr.wrapping_add(i as u32));
            }
            u32::from_le_bytes(b)
        }
    }

    #[inline]
    pub fn write_u32(&mut self, addr: u32, val: u32) {
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFC {
            self.frame_mut(addr, 4)[off..off + 4].copy_from_slice(&val.to_le_bytes());
        } else {
            for (i, x) in val.to_le_bytes().into_iter().enumerate() {
                self.write_u8(addr.wrapping_add(i as u32), x);
            }
        }
    }

    pub fn write_bytes(&mut self, addr: u32, bytes: &[u8]) {
        let mut a = addr;
        let mut rest = bytes;
        while !rest.is_empty() {
            let off = (a & 0xFFF) as usize;
            let n = rest.len().min(PAGE_SIZE as usize - off);
            self.frame_mut(a, n as u32)[off..off + n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            a = a.wrapping_add(n as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alias_shares_frames_and_faults_are_halts() {
        let mut m = PageMap::new();
        m.map_new(0x0800_0000, 0x2000);
        m.write_u32(0x0800_0FFE, 0xAABB_CCDD); // straddles a page boundary
        assert_eq!(m.read_u32(0x0800_0FFE), 0xAABB_CCDD);
        assert!(m.alias(0x0040_0000, 0x0800_0000, 0x2000));
        assert_eq!(m.read_u32(0x0040_0FFE), 0xAABB_CCDD);
        m.write_u8(0x0040_0000, 7);
        assert_eq!(m.read_u8(0x0800_0000), 7);
        let r = std::panic::catch_unwind(|| PageMap::new().read_u32(0x1234));
        let payload = r.unwrap_err();
        assert!(matches!(payload.downcast_ref::<Halt>(), Some(Halt::Fault { addr: 0x1234, .. })));
    }

    #[test]
    fn writes_to_read_only_pages_halt() {
        let mut m = PageMap::new();
        m.map_new(0x0010_0000, 0x2000);
        m.write_u32(0x0010_1000, 0x1774);
        m.protect(0x0010_1000, 0x1000, true);
        assert!(m.is_read_only(0x0010_1FFF) && !m.is_read_only(0x0010_0000));
        assert_eq!(m.read_u32(0x0010_1000), 0x1774, "reads still work");
        m.write_u32(0x0010_0FFC, 1); // the page before stays writable
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.write_u8(0x0010_1002, 0)));
        let payload = r.unwrap_err();
        assert!(matches!(payload.downcast_ref::<Halt>(), Some(Halt::ReadOnlyWrite { addr: 0x0010_1002, width: 1 })));
        assert_eq!(m.read_u32(0x0010_1000), 0x1774, "nothing was written");
        // A write straddling into the read-only page is refused too.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.write_u32(0x0010_0FFE, 0)));
        assert!(r.is_err());
    }
}
