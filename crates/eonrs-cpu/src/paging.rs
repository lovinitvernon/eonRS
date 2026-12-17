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
/// Table-entry flag: the page holds a watched range (`--watch-mem`); writes take a slow path.
const WATCHED: u32 = 0x4000_0000;
const FLAGS: u32 = READ_ONLY | WATCHED;

/// One guest write that changed a watched range (debugging aid; see [`PageMap::watch`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WatchHit {
    /// Start of the watched range.
    pub watch: u32,
    /// Address and width of the guest write.
    pub addr: u32,
    pub width: u32,
    /// Watched range contents (up to 4 bytes, little-endian) before and after.
    pub before: u32,
    pub after: u32,
    /// Most recently entered guest function when the write happened.
    pub function: u32,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PageMap {
    /// Virtual page number -> frame index (`UNMAPPED` if none).
    table: Vec<u32>,
    frames: Vec<Box<[u8; PAGE_SIZE as usize]>>,
    /// Per-frame write epoch (updated on every write through `frame_mut_raw`).
    frame_gen: Vec<u64>,
    /// Current write epoch; bumped by `advance_write_epoch`.
    write_epoch: u64,
    /// Watched `(address, length <= 4)` ranges.
    watches: Vec<(u32, u32)>,
    /// Writes that changed a watched range, oldest first (bounded by `watch_limit`).
    pub watch_log: Vec<WatchHit>,
    pub watch_limit: usize,
    /// Total watched-range changes (including ones past `watch_limit`).
    pub watch_hits: u64,
    /// Set by the runtime to the function being entered while watches are active.
    pub watch_function: u32,
    /// While set, writes to read-only pages are allowed: system services (the RO
    /// sysmodule applying relocations to code.bin) map a process's code pages writable.
    /// Guest code never runs with this set.
    privileged: bool,
    /// Byte-level write journal (`eonrs-boot --compare` only; `None` otherwise).
    journal: Option<Journal>,
}

/// One journaled byte write: the value before and after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalEntry {
    pub addr: u32,
    pub old: u8,
    pub new: u8,
}

/// Write journal with stable logical positions: `base` counts entries already dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Journal {
    base: usize,
    entries: Vec<JournalEntry>,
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
            frame_gen: Vec::new(),
            write_epoch: 1,
            watches: Vec::new(),
            watch_log: Vec::new(),
            watch_limit: 10_000,
            watch_hits: 0,
            watch_function: 0,
            privileged: false,
            journal: None,
        }
    }

    /// Start or stop journaling every guest write (old and new byte values). Used by
    /// `eonrs-boot --compare` to undo one side of a lifted/interpreted run; off by default.
    pub fn set_journaling(&mut self, on: bool) {
        self.journal = on.then(Journal::default);
    }

    pub fn journaling(&self) -> bool {
        self.journal.is_some()
    }

    /// Logical position of the next journal entry (0 when journaling is off).
    pub fn journal_pos(&self) -> usize {
        self.journal.as_ref().map_or(0, |j| j.base + j.entries.len())
    }

    /// Entries from logical position `from` on (empty if they were dropped).
    pub fn journal_since(&self, from: usize) -> &[JournalEntry] {
        match &self.journal {
            Some(j) if from >= j.base => &j.entries[(from - j.base).min(j.entries.len())..],
            _ => &[],
        }
    }

    /// Whether every entry from `from` on is still held.
    pub fn journal_holds(&self, from: usize) -> bool {
        self.journal.as_ref().is_some_and(|j| from >= j.base)
    }

    /// Undo every write from logical position `from` on (newest first) and drop those
    /// entries. Restores bytes directly, ignoring read-only flags and watches.
    pub fn journal_undo(&mut self, from: usize) {
        let Some(mut j) = self.journal.take() else { return };
        let keep = from.saturating_sub(j.base).min(j.entries.len());
        for e in j.entries[keep..].iter().rev() {
            self.poke(e.addr, e.old);
        }
        j.entries.truncate(keep);
        self.journal = Some(j);
    }

    /// Drop every entry (positions keep counting up). For when no open undo point is left.
    pub fn journal_drop_all(&mut self) {
        if let Some(j) = &mut self.journal {
            j.base += j.entries.len();
            j.entries.clear();
        }
    }

    /// Drop entries before logical position `pos` (none of them can be undone afterwards).
    pub fn journal_drop_before(&mut self, pos: usize) {
        if let Some(j) = &mut self.journal {
            let n = pos.saturating_sub(j.base).min(j.entries.len());
            j.entries.drain(..n);
            j.base += n;
        }
    }

    /// Like [`PageMap::poke`], but journaled when journaling is on (replaying a recorded
    /// write so that enclosing undo points still cover it).
    pub fn journal_poke(&mut self, addr: u32, val: u8) {
        if !self.is_mapped(addr) {
            return;
        }
        if self.journal.is_some() {
            let old = self.read_u8(addr);
            self.journal.as_mut().unwrap().entries.push(JournalEntry { addr, old, new: val });
        }
        self.poke(addr, val);
    }

    /// Identity of the byte backing `addr` (frame and offset), the same for every alias of
    /// that frame; `None` when unmapped.
    pub fn backing(&self, addr: u32) -> Option<u64> {
        let f = self.table[(addr >> 12) as usize];
        (f != UNMAPPED).then(|| (u64::from(f & !FLAGS) << 12) | u64::from(addr & 0xFFF))
    }

    /// Store one byte straight into its frame (no protection, watch or journal).
    pub fn poke(&mut self, addr: u32, val: u8) {
        let f = self.table[(addr >> 12) as usize];
        if f != UNMAPPED {
            self.frames[(f & !FLAGS) as usize][(addr & 0xFFF) as usize] = val;
        }
    }

    /// Journal a write, then perform it with the usual protection/watch checks.
    #[cold]
    fn journaled_write(&mut self, addr: u32, bytes: &[u8]) {
        if (0..bytes.len() as u32).all(|i| self.is_mapped(addr.wrapping_add(i))) {
            for (i, &new) in bytes.iter().enumerate() {
                let a = addr.wrapping_add(i as u32);
                let old = self.read_u8(a);
                self.journal.as_mut().expect("journal").entries.push(JournalEntry { addr: a, old, new });
            }
        }
        self.write_bytes_plain(addr, bytes);
    }

    /// Longest range one [`PageMap::watch`] call accepts.
    pub const MAX_WATCH_LEN: u32 = 0x10_0000;

    /// Record every guest write that changes `[addr, addr+len)` in [`PageMap::watch_log`].
    /// The range is tracked as aligned words (one log entry per word a write changes; the
    /// first and last pieces may be shorter), so `len` may be anything up to
    /// [`PageMap::MAX_WATCH_LEN`]. Only writes through this virtual address are seen (not
    /// writes through an alias of the same frame). Off unless asked for: unwatched pages
    /// keep the fast path.
    pub fn watch(&mut self, addr: u32, len: u32) {
        let end = addr as u64 + u64::from(len.clamp(1, Self::MAX_WATCH_LEN));
        let end = end.min(1 << 32);
        let mut a = addr as u64;
        while a < end {
            let piece = (4 - (a & 3)).min(end - a);
            self.watches.push((a as u32, piece as u32));
            a += piece;
        }
        self.watches.sort_unstable();
        self.watches.dedup();
        self.rewatch();
    }

    /// Watched words that overlap `[addr, end)` (`watches` is sorted and every piece is
    /// at most 4 bytes, so pieces starting before `addr - 3` cannot overlap).
    fn watches_overlapping(&self, addr: u32, end: u64) -> &[(u32, u32)] {
        let lo = self.watches.partition_point(|&(w, _)| w < addr.saturating_sub(3));
        let hi = self.watches.partition_point(|&(w, _)| (w as u64) < end);
        &self.watches[lo..hi.max(lo)]
    }

    /// Allow (or stop allowing) writes to read-only pages: set only while a system service
    /// that maps the process's code writable runs (see the `privileged` field).
    pub fn set_privileged(&mut self, on: bool) {
        self.privileged = on;
    }

    /// Whether any watch is active.
    pub fn watching(&self) -> bool {
        !self.watches.is_empty()
    }

    fn watched_value(&self, addr: u32, len: u32) -> u32 {
        let mut v = 0u32;
        for i in 0..len {
            let a = addr.wrapping_add(i);
            let f = self.table[(a >> 12) as usize];
            let b = if f == UNMAPPED { 0 } else { self.frames[(f & !FLAGS) as usize][(a & 0xFFF) as usize] };
            v |= u32::from(b) << (8 * i);
        }
        v
    }

    /// Slow path for a write touching a watched page.
    #[cold]
    #[inline(never)]
    fn watched_write(&mut self, addr: u32, bytes: &[u8]) {
        let end = addr as u64 + bytes.len() as u64;
        let hit: Vec<(u32, u32, u32)> = self
            .watches_overlapping(addr, end)
            .iter()
            .filter(|&&(w, l)| (w as u64) < end && (addr as u64) < w as u64 + l as u64)
            .map(|&(w, l)| (w, l, self.watched_value(w, l)))
            .collect();
        for (i, &b) in bytes.iter().enumerate() {
            let a = addr.wrapping_add(i as u32);
            let off = (a & 0xFFF) as usize;
            self.frame_mut_raw(a, bytes.len() as u32)[off] = b;
        }
        for (w, l, before) in hit {
            let after = self.watched_value(w, l);
            if after != before {
                self.watch_hits += 1;
                if self.watch_log.len() < self.watch_limit {
                    let function = self.watch_function;
                    self.watch_log.push(WatchHit { watch: w, addr, width: bytes.len() as u32, before, after, function });
                }
            }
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
                self.frame_gen.push(self.write_epoch);
            }
        }
        self.rewatch();
    }

    /// Alias `[src, src+size)` at `dst` (both page aligned): the pages share frames.
    /// Returns false (and maps nothing) if any source page is unmapped.
    pub fn alias(&mut self, dst: u32, src: u32, size: u32) -> bool {
        let pages = size.div_ceil(PAGE_SIZE);
        if !self.is_range_mapped(src, size) {
            return false;
        }
        for i in 0..pages {
            let f = self.table[((src >> 12) + i) as usize] & !WATCHED;
            self.table[((dst >> 12) + i) as usize] = f;
        }
        self.rewatch();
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

    /// Re-apply watch flags after the table changed.
    fn rewatch(&mut self) {
        if self.watches.is_empty() {
            return;
        }
        for i in 0..self.watches.len() {
            let (w, l) = self.watches[i];
            for a in [w, w.wrapping_add(l - 1)] {
                let e = &mut self.table[(a >> 12) as usize];
                if *e != UNMAPPED {
                    *e |= WATCHED;
                }
            }
        }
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
            d != UNMAPPED && d & !FLAGS == self.table[((src >> 12) + i) as usize] & !FLAGS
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
        &self.frames[(f & !FLAGS) as usize]
    }

    /// Bump and return the monotonic write epoch. Any subsequent write to a page stamps
    /// its frame with `>= returned_epoch`.
    pub fn advance_write_epoch(&mut self) -> u64 {
        self.write_epoch += 1;
        self.write_epoch
    }

    /// True if any page overlapping `[addr, addr + size)` is unmapped or was written at
    /// or after `since` (an epoch returned by [`Self::advance_write_epoch`]).
    pub fn range_written_since(&self, addr: u32, size: u32, since: u64) -> bool {
        if size == 0 {
            return false;
        }
        let first = addr >> 12;
        let last = (addr as u64 + size as u64 - 1).min(u32::MAX as u64) as u32 >> 12;
        for p in first..=last {
            let e = self.table[p as usize];
            if e == UNMAPPED || self.frame_gen[(e & !FLAGS) as usize] >= since {
                return true;
            }
        }
        false
    }

    #[inline]
    fn frame_mut_raw(&mut self, addr: u32, width: u32) -> &mut [u8; PAGE_SIZE as usize] {
        let f = self.table[(addr >> 12) as usize];
        if f == UNMAPPED {
            fault(addr, width, true);
        }
        if f & READ_ONLY != 0 && !self.privileged {
            read_only_write(addr, width);
        }
        let idx = (f & !FLAGS) as usize;
        self.frame_gen[idx] = self.write_epoch;
        &mut self.frames[idx]
    }

    /// Whether a write of `len` bytes at `addr` touches a watched page.
    #[inline]
    fn hits_watch(&self, addr: u32, len: u32) -> bool {
        let a = self.table[(addr >> 12) as usize];
        let b = self.table[(addr.wrapping_add(len - 1) >> 12) as usize];
        (a | b) & WATCHED != 0 && a != UNMAPPED && b != UNMAPPED
    }

    /// Copy `out.len()` bytes from `addr`, a page at a time. Faults like byte reads: at
    /// the first byte of the first unmapped page.
    pub fn read_bytes(&self, addr: u32, out: &mut [u8]) {
        let mut a = addr;
        let mut done = 0;
        while done < out.len() {
            let off = (a & 0xFFF) as usize;
            let n = (out.len() - done).min(PAGE_SIZE as usize - off);
            out[done..done + n].copy_from_slice(&self.frame(a, 1, false)[off..off + n]);
            done += n;
            a = a.wrapping_add(n as u32);
        }
    }

    #[inline]
    pub fn read_u8(&self, addr: u32) -> u8 {
        self.frame(addr, 1, false)[(addr & 0xFFF) as usize]
    }

    #[inline]
    pub fn write_u8(&mut self, addr: u32, val: u8) {
        if self.journal.is_some() {
            return self.journaled_write(addr, &[val]);
        }
        if self.hits_watch(addr, 1) {
            return self.watched_write(addr, &[val]);
        }
        self.frame_mut_raw(addr, 1)[(addr & 0xFFF) as usize] = val;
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
        if self.journal.is_some() {
            return self.journaled_write(addr, &val.to_le_bytes());
        }
        if self.hits_watch(addr, 2) {
            return self.watched_write(addr, &val.to_le_bytes());
        }
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFE {
            self.frame_mut_raw(addr, 2)[off..off + 2].copy_from_slice(&val.to_le_bytes());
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
        if self.journal.is_some() {
            return self.journaled_write(addr, &val.to_le_bytes());
        }
        if self.hits_watch(addr, 4) {
            return self.watched_write(addr, &val.to_le_bytes());
        }
        let off = (addr & 0xFFF) as usize;
        if off <= 0xFFC {
            self.frame_mut_raw(addr, 4)[off..off + 4].copy_from_slice(&val.to_le_bytes());
        } else {
            for (i, x) in val.to_le_bytes().into_iter().enumerate() {
                self.write_u8(addr.wrapping_add(i as u32), x);
            }
        }
    }

    pub fn write_bytes(&mut self, addr: u32, bytes: &[u8]) {
        if self.journal.is_some() {
            return self.journaled_write(addr, bytes);
        }
        self.write_bytes_plain(addr, bytes);
    }

    fn write_bytes_plain(&mut self, addr: u32, bytes: &[u8]) {
        let mut a = addr;
        let mut rest = bytes;
        while !rest.is_empty() {
            let off = (a & 0xFFF) as usize;
            let n = rest.len().min(PAGE_SIZE as usize - off);
            if self.hits_watch(a, n as u32) {
                self.watched_write(a, &rest[..n]);
                rest = &rest[n..];
                a = a.wrapping_add(n as u32);
                continue;
            }
            self.frame_mut_raw(a, n as u32)[off..off + n].copy_from_slice(&rest[..n]);
            rest = &rest[n..];
            a = a.wrapping_add(n as u32);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journal_undo_restores_and_aliases_share_backing() {
        let mut m = PageMap::new();
        m.map_new(0x1000_0000, 0x1000);
        assert!(m.alias(0x2000_0000, 0x1000_0000, 0x1000));
        assert_eq!(m.backing(0x1000_0804), m.backing(0x2000_0804));
        assert_eq!(m.backing(0x3000_0000), None);

        m.write_u32(0x1000_0800, 0x1122_3344);
        m.set_journaling(true);
        let start = m.journal_pos();
        m.write_u16(0x2000_0800, 0xBEEF);
        m.journal_poke(0x1000_0803, 0x99);
        assert_eq!(m.read_u32(0x1000_0800), 0x9922_BEEF);
        assert_eq!(m.journal_since(start).len(), 3);
        m.journal_undo(start);
        assert_eq!(m.read_u32(0x2000_0800), 0x1122_3344);
        assert!(m.journal_since(start).is_empty());
    }

    #[test]
    fn bulk_reads_cross_pages_and_fault_at_the_first_unmapped_byte() {
        let mut m = PageMap::new();
        m.map_new(0x0800_0000, 0x2000);
        let data: Vec<u8> = (0..0x1800u32).map(|i| (i * 7) as u8).collect();
        m.write_bytes(0x0800_0400, &data);
        let mut out = vec![0u8; data.len()];
        m.read_bytes(0x0800_0400, &mut out);
        assert_eq!(out, data);
        let r = std::panic::catch_unwind(|| {
            let mut buf = [0u8; 0x20];
            m.read_bytes(0x0800_1FF0, &mut buf);
        });
        assert!(matches!(r.unwrap_err().downcast_ref::<Halt>(), Some(Halt::Fault { addr: 0x0800_2000, write: false, .. })));
    }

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
        // A system service with the process's code mapped writable may patch it.
        m.set_privileged(true);
        m.write_u32(0x0010_1000, 0x1775);
        m.set_privileged(false);
        assert_eq!(m.read_u32(0x0010_1000), 0x1775);
        assert!(m.is_read_only(0x0010_1000), "still read-only for the guest");
        // A write straddling into the read-only page is refused too.
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| m.write_u32(0x0010_0FFE, 0)));
        assert!(r.is_err());
    }

    #[test]
    fn long_watch_ranges_are_tracked_word_by_word() {
        let mut m = PageMap::new();
        m.map_new(0x0800_0000, 0x3000);
        // 0x0800_0FFE..0x0800_1012: crosses a page and starts/ends off word alignment.
        m.watch(0x0800_0FFE, 0x14);
        assert_eq!(m.watches.first(), Some(&(0x0800_0FFE, 2)));
        assert_eq!(m.watches.last(), Some(&(0x0800_1010, 2)));
        m.write_u32(0x0800_100C, 0xAABB_CCDD); // inside, second page
        m.write_u32(0x0800_1014, 1); // just past the end: not logged
        m.write_u8(0x0800_0FFF, 3); // first piece, first page
        m.write_bytes(0x0800_1000, &[1; 8]); // one write over two words: two entries
        let hits: Vec<(u32, u32)> = m.watch_log.iter().map(|h| (h.watch, h.after)).collect();
        assert_eq!(
            hits,
            vec![(0x0800_100C, 0xAABB_CCDD), (0x0800_0FFE, 0x0300), (0x0800_1000, 0x0101_0101), (0x0800_1004, 0x0101_0101)]
        );
        // Overlapping requests do not double-log.
        m.watch(0x0800_1000, 4);
        m.write_u32(0x0800_1000, 2);
        assert_eq!(m.watch_log.len(), 5);
        // Pages mapped after the watch are covered too.
        m.watch(0x0900_0000, 0x2000);
        m.map_new(0x0900_0000, 0x2000);
        m.write_u16(0x0900_1FFE, 7);
        assert_eq!(m.watch_log.last().map(|h| (h.watch, h.after)), Some((0x0900_1FFC, 0x0007_0000)));
    }

    #[test]
    fn watched_writes_are_logged_with_before_and_after() {
        let mut m = PageMap::new();
        m.map_new(0x0800_0000, 0x2000);
        m.write_u32(0x0800_0100, 5);
        m.watch(0x0800_0100, 4);
        m.watch_function = 0x0010_2000;
        m.write_u32(0x0800_0104, 9); // same page, outside the range: not logged
        m.write_u8(0x0800_0101, 0x12);
        m.write_u32(0x0800_0100, 0x0000_1205); // no change: not logged
        m.write_bytes(0x0800_00FE, &[0, 0, 7, 7]);
        assert_eq!(m.read_u32(0x0800_0104), 9);
        assert_eq!(m.watch_log.len(), 2);
        assert_eq!((m.watch_log[0].before, m.watch_log[0].after, m.watch_log[0].function), (5, 0x1205, 0x0010_2000));
        assert_eq!((m.watch_log[1].addr, m.watch_log[1].width, m.watch_log[1].after), (0x0800_00FE, 4, 0x0707));
        // Mapping more pages keeps the watch; reads and aliases see the right frames.
        m.map_new(0x0900_0000, 0x1000);
        assert!(m.alias(0x0A00_0000, 0x0800_0000, 0x1000));
        assert_eq!(m.read_u32(0x0A00_0100), 0x0707);
        assert!(m.shares_frames(0x0A00_0000, 0x0800_0000, 0x1000));
    }
}
