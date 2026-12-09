//! CRO0 / CRS loader and linker operating on guest memory, modelled on the 3DS `ldr:ro`
//! service (as reimplemented by Citra/Azahar's `CROHelper`).
//!
//! The module image lives in guest memory at `module_address` (the RO service aliases the
//! caller's buffer there). `rebase` rewrites header and table offsets to absolute addresses,
//! points the `.data`/`.bss` segments at the caller-supplied buffers, resets external
//! relocations to the module's "unresolved" handler and applies internal relocations.
//! `link` resolves named, indexed and anonymous imports against every module in the
//! auto-link list (CRS first) and exports this module's symbols to the others.

use crate::GuestMemory;

pub const CRO_HEADER_SIZE: u32 = 0x138;
pub const MAGIC_CRO0: u32 = 0x304F_5243;
pub const MAGIC_FIXD: u32 = 0x4458_4946;

/// Header field indices (`0x80 + 4*i`).
pub mod field {
    pub const MAGIC: u32 = 0;
    pub const NAME_OFFSET: u32 = 1;
    pub const NEXT_CRO: u32 = 2;
    pub const PREVIOUS_CRO: u32 = 3;
    pub const FILE_SIZE: u32 = 4;
    pub const BSS_SIZE: u32 = 5;
    pub const FIXED_SIZE: u32 = 6;
    pub const ON_LOAD: u32 = 9;
    pub const ON_EXIT: u32 = 10;
    pub const ON_UNRESOLVED: u32 = 11;
    pub const CODE_OFFSET: u32 = 12;
    pub const CODE_SIZE: u32 = 13;
    pub const DATA_OFFSET: u32 = 14;
    pub const MODULE_NAME_OFFSET: u32 = 16;
    pub const MODULE_NAME_SIZE: u32 = 17;
    pub const SEGMENT_TABLE_OFFSET: u32 = 18;
    pub const SEGMENT_NUM: u32 = 19;
    pub const EXPORT_NAMED_OFFSET: u32 = 20;
    pub const EXPORT_NAMED_NUM: u32 = 21;
    pub const EXPORT_INDEXED_OFFSET: u32 = 22;
    pub const EXPORT_INDEXED_NUM: u32 = 23;
    pub const EXPORT_STRINGS_OFFSET: u32 = 24;
    pub const EXPORT_STRINGS_SIZE: u32 = 25;
    pub const EXPORT_TREE_OFFSET: u32 = 26;
    pub const EXPORT_TREE_NUM: u32 = 27;
    pub const IMPORT_MODULE_OFFSET: u32 = 28;
    pub const IMPORT_MODULE_NUM: u32 = 29;
    pub const EXTERNAL_RELOC_OFFSET: u32 = 30;
    pub const EXTERNAL_RELOC_NUM: u32 = 31;
    pub const IMPORT_NAMED_OFFSET: u32 = 32;
    pub const IMPORT_NAMED_NUM: u32 = 33;
    pub const IMPORT_INDEXED_OFFSET: u32 = 34;
    pub const IMPORT_INDEXED_NUM: u32 = 35;
    pub const IMPORT_ANON_OFFSET: u32 = 36;
    pub const IMPORT_ANON_NUM: u32 = 37;
    pub const IMPORT_STRINGS_OFFSET: u32 = 38;
    pub const IMPORT_STRINGS_SIZE: u32 = 39;
    pub const STATIC_ANON_OFFSET: u32 = 40;
    pub const STATIC_ANON_NUM: u32 = 41;
    pub const INTERNAL_RELOC_OFFSET: u32 = 42;
    pub const INTERNAL_RELOC_NUM: u32 = 43;
    pub const STATIC_RELOC_OFFSET: u32 = 44;
    pub const STATIC_RELOC_NUM: u32 = 45;
}
use field::*;

/// Entry size of each `(offset, count)` pair at field `12 + 2*i`.
const ENTRY_SIZE: [u32; 17] = [1, 1, 1, 12, 8, 4, 1, 8, 20, 12, 8, 8, 8, 1, 8, 12, 12];
const FIX_BARRIERS: [u32; 4] = [46, 40, 28, 20];

const SEG_DATA: u32 = 2;
const SEG_BSS: u32 = 3;

pub const ERROR_BUFFER_TOO_SMALL: u32 = 0xE0E1_2C1F;

/// RO "CRO format" error with the given description.
pub const fn format_error(desc: u32) -> u32 {
    0xD901_2C00 | desc
}

pub type RoResult<T> = Result<T, u32>;

/// Relocation types used by CRO tables.
pub mod reloc {
    pub const NOTHING: u8 = 0;
    pub const ABSOLUTE: u8 = 2;
    pub const RELATIVE: u8 = 3;
    pub const THUMB_BRANCH: u8 = 10;
    pub const ARM_BRANCH: u8 = 28;
    pub const MODIFY_ARM_BRANCH: u8 = 29;
    pub const ABSOLUTE2: u8 = 38;
    pub const ALIGNED_RELATIVE: u8 = 42;
}

/// Diagnostics gathered while linking (unsupported relocation kinds are skipped like the
/// reference implementation, but recorded here).
#[derive(Debug, Default, Clone)]
pub struct RoDiagnostics {
    pub unsupported_relocations: Vec<(u32, u8)>,
}

/// View of one loaded CRO/CRS image in guest memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CroHelper {
    pub module_address: u32,
}

impl CroHelper {
    pub fn new(module_address: u32) -> Self {
        Self { module_address }
    }

    pub fn get(&self, mem: &GuestMemory, f: u32) -> u32 {
        mem.read_u32(self.module_address + 0x80 + 4 * f)
    }

    pub fn set(&self, mem: &mut GuestMemory, f: u32, v: u32) {
        mem.write_u32(self.module_address + 0x80 + 4 * f, v)
    }

    pub fn module_name(&self, mem: &GuestMemory) -> String {
        let size = self.get(mem, MODULE_NAME_SIZE) as usize;
        mem.read_cstr(self.get(mem, MODULE_NAME_OFFSET), size.max(1))
    }

    pub fn is_loaded(&self, mem: &GuestMemory) -> bool {
        let m = self.get(mem, MAGIC);
        m == MAGIC_CRO0 || m == MAGIC_FIXD
    }

    fn entry_addr(&self, mem: &GuestMemory, table_field: u32, size: u32, i: u32) -> u32 {
        self.get(mem, table_field) + i * size
    }

    /// `(offset, size, type)` of segment `i` (offset absolute after rebase).
    pub fn segment(&self, mem: &GuestMemory, i: u32) -> (u32, u32, u32) {
        let a = self.entry_addr(mem, SEGMENT_TABLE_OFFSET, 12, i);
        (mem.read_u32(a), mem.read_u32(a + 4), mem.read_u32(a + 8))
    }

    fn set_segment_offset(&self, mem: &mut GuestMemory, i: u32, off: u32) {
        let a = self.entry_addr(mem, SEGMENT_TABLE_OFFSET, 12, i);
        mem.write_u32(a, off);
    }

    pub fn segment_tag_to_address(&self, mem: &GuestMemory, tag: u32) -> u32 {
        let index = tag & 0xF;
        let offset = tag >> 4;
        if index >= self.get(mem, SEGMENT_NUM) {
            return 0;
        }
        let (seg_off, seg_size, _) = self.segment(mem, index);
        if offset >= seg_size {
            return 0;
        }
        seg_off.wrapping_add(offset)
    }

    // ---- relocation primitives ------------------------------------------------------

    fn apply_relocation(
        mem: &mut GuestMemory,
        diag: &mut RoDiagnostics,
        target: u32,
        ty: u8,
        addend: u32,
        symbol: u32,
        future_target: u32,
    ) -> RoResult<()> {
        match ty {
            reloc::NOTHING => Ok(()),
            reloc::ABSOLUTE | reloc::ABSOLUTE2 => {
                mem.write_u32(target, symbol.wrapping_add(addend));
                Ok(())
            }
            reloc::RELATIVE => {
                mem.write_u32(target, symbol.wrapping_add(addend).wrapping_sub(future_target));
                Ok(())
            }
            reloc::THUMB_BRANCH | reloc::ARM_BRANCH | reloc::MODIFY_ARM_BRANCH | reloc::ALIGNED_RELATIVE => {
                diag.unsupported_relocations.push((target, ty));
                Ok(())
            }
            _ => Err(format_error(0x22)),
        }
    }

    fn apply_relocation_batch(
        &self,
        mem: &mut GuestMemory,
        diag: &mut RoDiagnostics,
        batch: u32,
        symbol: u32,
        reset: bool,
    ) -> RoResult<()> {
        if symbol == 0 && !reset {
            return Err(format_error(0x10));
        }
        let mut cur = batch;
        loop {
            let target = self.segment_tag_to_address(mem, mem.read_u32(cur));
            if target == 0 {
                return Err(format_error(0x12));
            }
            let ty = mem.read_u8(cur + 4);
            let addend = mem.read_u32(cur + 8);
            Self::apply_relocation(mem, diag, target, ty, addend, symbol, target)?;
            if mem.read_u8(cur + 5) != 0 {
                break;
            }
            cur += 12;
        }
        mem.write_u8(batch + 6, u8::from(!reset));
        Ok(())
    }

    // ---- rebase ---------------------------------------------------------------------

    fn rebase_header(&self, mem: &mut GuestMemory, cro_size: u32) -> RoResult<()> {
        let bad = Err(format_error(0x11));
        if self.get(mem, MAGIC) != MAGIC_CRO0 {
            return bad;
        }
        if self.get(mem, NEXT_CRO) != 0 || self.get(mem, PREVIOUS_CRO) != 0 {
            return bad;
        }
        if self.get(mem, FILE_SIZE) > 0x1000_0000 || self.get(mem, BSS_SIZE) > 0x1000_0000 {
            return bad;
        }
        if self.get(mem, FIXED_SIZE) != 0 {
            return bad;
        }
        if self.get(mem, CODE_OFFSET) < CRO_HEADER_SIZE {
            return bad;
        }
        let order = [
            CODE_OFFSET, MODULE_NAME_OFFSET, SEGMENT_TABLE_OFFSET, EXPORT_NAMED_OFFSET,
            EXPORT_TREE_OFFSET, EXPORT_INDEXED_OFFSET, EXPORT_STRINGS_OFFSET, IMPORT_MODULE_OFFSET,
            EXTERNAL_RELOC_OFFSET, IMPORT_NAMED_OFFSET, IMPORT_INDEXED_OFFSET, IMPORT_ANON_OFFSET,
            IMPORT_STRINGS_OFFSET, STATIC_ANON_OFFSET, INTERNAL_RELOC_OFFSET, STATIC_RELOC_OFFSET,
            DATA_OFFSET, FILE_SIZE,
        ];
        let mut prev = 0;
        for f in order {
            let v = self.get(mem, f);
            if v < prev {
                return bad;
            }
            prev = v;
        }
        let rebase = |mem: &mut GuestMemory, f: u32| {
            let v = self.get(mem, f);
            if v != 0 {
                self.set(mem, f, v.wrapping_add(self.module_address));
            }
        };
        rebase(mem, NAME_OFFSET);
        for i in 0..17 {
            rebase(mem, CODE_OFFSET + 2 * i);
        }
        let end = self.module_address.wrapping_add(cro_size);
        for i in 0..17u32 {
            let off = self.get(mem, CODE_OFFSET + 2 * i);
            let count = self.get(mem, CODE_OFFSET + 2 * i + 1);
            if off.wrapping_add(count.wrapping_mul(ENTRY_SIZE[i as usize])) > end {
                return bad;
            }
        }
        Ok(())
    }

    fn verify_string_table(&self, mem: &GuestMemory, off_field: u32, size_field: u32) -> RoResult<()> {
        let size = self.get(mem, size_field);
        if size != 0 && mem.read_u8(self.get(mem, off_field) + size - 1) != 0 {
            return Err(format_error(0x0B));
        }
        Ok(())
    }

    /// Returns the address of the original in-file `.data` contents.
    fn rebase_segment_table(
        &self,
        mem: &mut GuestMemory,
        cro_size: u32,
        data_addr: u32,
        data_size: u32,
        bss_addr: u32,
        bss_size: u32,
    ) -> RoResult<u32> {
        let mut prev_data = 0;
        for i in 0..self.get(mem, SEGMENT_NUM) {
            let (off, size, ty) = self.segment(mem, i);
            match ty {
                SEG_DATA => {
                    if size != 0 {
                        if size > data_size {
                            return Err(ERROR_BUFFER_TOO_SMALL);
                        }
                        prev_data = off;
                        self.set_segment_offset(mem, i, data_addr);
                    }
                }
                SEG_BSS => {
                    if size != 0 {
                        if size > bss_size {
                            return Err(ERROR_BUFFER_TOO_SMALL);
                        }
                        self.set_segment_offset(mem, i, bss_addr);
                    }
                }
                _ => {
                    let mut o = off;
                    if o != 0 {
                        o = o.wrapping_add(self.module_address);
                        self.set_segment_offset(mem, i, o);
                    }
                    if o > self.module_address.wrapping_add(cro_size) {
                        return Err(format_error(0x19));
                    }
                }
            }
        }
        Ok(prev_data.wrapping_add(self.module_address))
    }

    fn rebase_table_field(
        &self,
        mem: &mut GuestMemory,
        table: u32,
        num: u32,
        entry_size: u32,
        field_off: u32,
        range: (u32, u32),
        err: u32,
    ) -> RoResult<()> {
        for i in 0..self.get(mem, num) {
            let a = self.entry_addr(mem, table, entry_size, i) + field_off;
            let v = mem.read_u32(a);
            if v != 0 {
                let r = v.wrapping_add(self.module_address);
                mem.write_u32(a, r);
                if r < range.0 || r > range.1 {
                    return Err(format_error(err));
                }
            }
        }
        Ok(())
    }

    fn strings_range(&self, mem: &GuestMemory, off: u32, size: u32) -> (u32, u32) {
        let s = self.get(mem, off);
        (s, s + self.get(mem, size))
    }

    fn table_range(&self, mem: &GuestMemory, off: u32, num: u32, size: u32) -> (u32, u32) {
        let s = self.get(mem, off);
        (s, s + self.get(mem, num) * size)
    }

    fn reset_external_relocations(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics) -> RoResult<()> {
        let unresolved = self.segment_tag_to_address(mem, self.get(mem, ON_UNRESOLVED));
        let num = self.get(mem, EXTERNAL_RELOC_NUM);
        if num == 0 {
            return Ok(());
        }
        let table = self.get(mem, EXTERNAL_RELOC_OFFSET);
        if mem.read_u8(table + (num - 1) * 12 + 5) == 0 {
            return Err(format_error(0x12));
        }
        let mut batch_begin = true;
        for i in 0..num {
            let e = table + i * 12;
            let target = self.segment_tag_to_address(mem, mem.read_u32(e));
            if target == 0 {
                return Err(format_error(0x12));
            }
            let ty = mem.read_u8(e + 4);
            let addend = mem.read_u32(e + 8);
            Self::apply_relocation(mem, diag, target, ty, addend, unresolved, target)?;
            if batch_begin {
                mem.write_u8(e + 6, 0);
            }
            batch_begin = mem.read_u8(e + 5) != 0;
        }
        Ok(())
    }

    fn apply_internal_relocations(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics, old_data: u32) -> RoResult<()> {
        let segs = self.get(mem, SEGMENT_NUM);
        let table = self.get(mem, INTERNAL_RELOC_OFFSET);
        for i in 0..self.get(mem, INTERNAL_RELOC_NUM) {
            let e = table + i * 12;
            let tag = mem.read_u32(e);
            let target_b = self.segment_tag_to_address(mem, tag);
            if target_b == 0 {
                return Err(format_error(0x15));
            }
            let (_, _, target_ty) = self.segment(mem, tag & 0xF);
            let target = if target_ty == SEG_DATA { old_data.wrapping_add(tag >> 4) } else { target_b };
            let ty = mem.read_u8(e + 4);
            let symbol_segment = u32::from(mem.read_u8(e + 5));
            if symbol_segment >= segs {
                return Err(format_error(0x15));
            }
            let (symbol, _, _) = self.segment(mem, symbol_segment);
            let addend = mem.read_u32(e + 8);
            Self::apply_relocation(mem, diag, target, ty, addend, symbol, target_b)?;
        }
        Ok(())
    }

    fn apply_static_anonymous_symbols_to_crs(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics, crs: CroHelper) -> RoResult<()> {
        let (lo, hi) = self.table_range(mem, STATIC_RELOC_OFFSET, STATIC_RELOC_NUM, 12);
        let table = self.get(mem, STATIC_ANON_OFFSET);
        for i in 0..self.get(mem, STATIC_ANON_NUM) {
            let e = table + i * 8;
            let batch = mem.read_u32(e + 4).wrapping_add(self.module_address);
            if batch < lo || batch > hi {
                return Err(format_error(0x16));
            }
            let symbol = self.segment_tag_to_address(mem, mem.read_u32(e));
            crs.apply_relocation_batch(mem, diag, batch, symbol, false)?;
        }
        Ok(())
    }

    fn import_named(&self, mem: &GuestMemory, i: u32) -> (String, u32) {
        let e = self.get(mem, IMPORT_NAMED_OFFSET) + i * 8;
        (mem.read_cstr(mem.read_u32(e), 0x200), mem.read_u32(e + 4))
    }

    fn apply_exit_relocations(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics, crs: CroHelper) -> RoResult<()> {
        for i in 0..self.get(mem, IMPORT_NAMED_NUM) {
            let (name, batch) = self.import_named(mem, i);
            if name != "__aeabi_atexit" {
                continue;
            }
            for m in auto_link_list(mem, crs) {
                let addr = m.find_export_named_symbol(mem, "nnroAeabiAtexit_");
                if addr != 0 {
                    self.apply_relocation_batch(mem, diag, batch, addr, false)?;
                    break;
                }
            }
        }
        Ok(())
    }

    /// Rebase a freshly mapped module (see module docs).
    #[allow(clippy::too_many_arguments)]
    pub fn rebase(
        &self,
        mem: &mut GuestMemory,
        diag: &mut RoDiagnostics,
        crs: CroHelper,
        cro_size: u32,
        data_addr: u32,
        data_size: u32,
        bss_addr: u32,
        bss_size: u32,
        is_crs: bool,
    ) -> RoResult<()> {
        self.rebase_header(mem, cro_size)?;
        self.verify_string_table(mem, MODULE_NAME_OFFSET, MODULE_NAME_SIZE)?;
        let prev_data = if is_crs {
            0
        } else {
            self.rebase_segment_table(mem, cro_size, data_addr, data_size, bss_addr, bss_size)?
        };
        // Export named symbol names.
        let strings = self.strings_range(mem, EXPORT_STRINGS_OFFSET, EXPORT_STRINGS_SIZE);
        let strings = (strings.0, strings.1.saturating_sub(1));
        self.rebase_table_field(mem, EXPORT_NAMED_OFFSET, EXPORT_NAMED_NUM, 8, 0, strings, 0x11)?;
        // Export tree children must be in range.
        let tree_num = self.get(mem, EXPORT_TREE_NUM);
        for i in 0..tree_num {
            let e = self.get(mem, EXPORT_TREE_OFFSET) + i * 8;
            if (mem.read_u16(e + 2) & 0x7FFF) as u32 >= tree_num || (mem.read_u16(e + 4) & 0x7FFF) as u32 >= tree_num {
                return Err(format_error(0x11));
            }
        }
        self.verify_string_table(mem, EXPORT_STRINGS_OFFSET, EXPORT_STRINGS_SIZE)?;
        // Import module table.
        let istr = self.strings_range(mem, IMPORT_STRINGS_OFFSET, IMPORT_STRINGS_SIZE);
        let istr_incl = (istr.0, istr.1.saturating_sub(1));
        let indexed = self.table_range(mem, IMPORT_INDEXED_OFFSET, IMPORT_INDEXED_NUM, 8);
        let anon = self.table_range(mem, IMPORT_ANON_OFFSET, IMPORT_ANON_NUM, 8);
        self.rebase_table_field(mem, IMPORT_MODULE_OFFSET, IMPORT_MODULE_NUM, 20, 0, istr_incl, 0x18)?;
        self.rebase_table_field(mem, IMPORT_MODULE_OFFSET, IMPORT_MODULE_NUM, 20, 4, indexed, 0x18)?;
        self.rebase_table_field(mem, IMPORT_MODULE_OFFSET, IMPORT_MODULE_NUM, 20, 12, anon, 0x18)?;
        self.reset_external_relocations(mem, diag)?;
        let ext = self.table_range(mem, EXTERNAL_RELOC_OFFSET, EXTERNAL_RELOC_NUM, 12);
        self.rebase_table_field(mem, IMPORT_NAMED_OFFSET, IMPORT_NAMED_NUM, 8, 0, istr_incl, 0x1B)?;
        self.rebase_table_field(mem, IMPORT_NAMED_OFFSET, IMPORT_NAMED_NUM, 8, 4, ext, 0x1B)?;
        self.rebase_table_field(mem, IMPORT_INDEXED_OFFSET, IMPORT_INDEXED_NUM, 8, 4, ext, 0x14)?;
        self.rebase_table_field(mem, IMPORT_ANON_OFFSET, IMPORT_ANON_NUM, 8, 4, ext, 0x17)?;
        self.verify_string_table(mem, IMPORT_STRINGS_OFFSET, IMPORT_STRINGS_SIZE)?;
        if !is_crs {
            self.apply_static_anonymous_symbols_to_crs(mem, diag, crs)?;
        }
        self.apply_internal_relocations(mem, diag, prev_data)?;
        if !is_crs {
            self.apply_exit_relocations(mem, diag, crs)?;
        }
        Ok(())
    }

    // ---- symbol lookup and linking -------------------------------------------------

    /// Look a name up through the export patricia tree (0 if absent).
    pub fn find_export_named_symbol(&self, mem: &GuestMemory, name: &str) -> u32 {
        let tree_num = self.get(mem, EXPORT_TREE_NUM);
        if tree_num == 0 {
            return 0;
        }
        let tree = self.get(mem, EXPORT_TREE_OFFSET);
        let bytes = name.as_bytes();
        let node = |i: u32| tree + (i & 0x7FFF) * 8;
        let mut next = mem.read_u16(node(0) + 2);
        let found;
        let mut guard = 0;
        loop {
            let n = node(u32::from(next));
            if next & 0x8000 != 0 {
                found = u32::from(mem.read_u16(n + 6));
                break;
            }
            let test = mem.read_u16(n);
            let (byte, bit) = ((test >> 3) as usize, test & 7);
            next = if byte >= bytes.len() || (bytes[byte] >> bit) & 1 == 0 {
                mem.read_u16(n + 2)
            } else {
                mem.read_u16(n + 4)
            };
            guard += 1;
            if guard > tree_num + 1 {
                return 0;
            }
        }
        if found >= self.get(mem, EXPORT_NAMED_NUM) {
            return 0;
        }
        let e = self.get(mem, EXPORT_NAMED_OFFSET) + found * 8;
        let sname = mem.read_cstr(mem.read_u32(e), self.get(mem, EXPORT_STRINGS_SIZE).max(1) as usize);
        if sname != name {
            return 0;
        }
        self.segment_tag_to_address(mem, mem.read_u32(e + 4))
    }

    fn import_module(&self, mem: &GuestMemory, i: u32) -> (String, u32, u32, u32, u32) {
        let e = self.get(mem, IMPORT_MODULE_OFFSET) + i * 20;
        (
            mem.read_cstr(mem.read_u32(e), 0x100),
            mem.read_u32(e + 4),
            mem.read_u32(e + 8),
            mem.read_u32(e + 12),
            mem.read_u32(e + 16),
        )
    }

    /// Apply `importer`'s indexed and anonymous imports of module `exporter`.
    fn apply_module_imports_from(
        mem: &mut GuestMemory,
        diag: &mut RoDiagnostics,
        importer: CroHelper,
        exporter: CroHelper,
        entry: (String, u32, u32, u32, u32),
    ) -> RoResult<()> {
        let (_, idx_tab, idx_num, anon_tab, anon_num) = entry;
        for j in 0..idx_num {
            let e = idx_tab + j * 8;
            let index = mem.read_u32(e);
            let batch = mem.read_u32(e + 4);
            let ex = exporter.get(mem, EXPORT_INDEXED_OFFSET) + index * 4;
            let addr = exporter.segment_tag_to_address(mem, mem.read_u32(ex));
            importer.apply_relocation_batch(mem, diag, batch, addr, false)?;
        }
        for j in 0..anon_num {
            let e = anon_tab + j * 8;
            let addr = exporter.segment_tag_to_address(mem, mem.read_u32(e));
            let batch = mem.read_u32(e + 4);
            importer.apply_relocation_batch(mem, diag, batch, addr, false)?;
        }
        Ok(())
    }

    /// Resolve this module's imports and export its symbols to every loaded module.
    pub fn link(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics, crs: CroHelper, bug_fix: bool) -> RoResult<()> {
        let saved = if bug_fix && self.get(mem, SEGMENT_NUM) >= 2 {
            let (off, _, _) = self.segment(mem, 2);
            let data = self.get(mem, DATA_OFFSET);
            self.set_segment_offset(mem, 2, data);
            Some(off)
        } else {
            None
        };
        let r = self.link_inner(mem, diag, crs);
        if let Some(off) = saved {
            self.set_segment_offset(mem, 2, off);
        }
        r
    }

    fn link_inner(&self, mem: &mut GuestMemory, diag: &mut RoDiagnostics, crs: CroHelper) -> RoResult<()> {
        let modules = auto_link_list(mem, crs);
        // Named imports.
        for i in 0..self.get(mem, IMPORT_NAMED_NUM) {
            let (name, batch) = self.import_named(mem, i);
            if mem.read_u8(batch + 6) != 0 {
                continue;
            }
            for m in &modules {
                let addr = m.find_export_named_symbol(mem, &name);
                if addr != 0 {
                    self.apply_relocation_batch(mem, diag, batch, addr, false)?;
                    break;
                }
            }
        }
        // Indexed / anonymous imports by module.
        for i in 0..self.get(mem, IMPORT_MODULE_NUM) {
            let entry = self.import_module(mem, i);
            if let Some(&src) = modules.iter().find(|m| m.module_name(mem) == entry.0) {
                Self::apply_module_imports_from(mem, diag, *self, src, entry)?;
            }
        }
        // Export to the others.
        let my_name = self.module_name(mem);
        for target in &modules {
            for i in 0..target.get(mem, IMPORT_NAMED_NUM) {
                let (name, batch) = target.import_named(mem, i);
                if mem.read_u8(batch + 6) != 0 {
                    continue;
                }
                let addr = self.find_export_named_symbol(mem, &name);
                if addr != 0 {
                    target.apply_relocation_batch(mem, diag, batch, addr, false)?;
                }
            }
            for i in 0..target.get(mem, IMPORT_MODULE_NUM) {
                let entry = target.import_module(mem, i);
                if entry.0 == my_name {
                    Self::apply_module_imports_from(mem, diag, *target, *self, entry)?;
                }
            }
        }
        Ok(())
    }

    /// Insert into the CRS's auto-link (`NextCRO`) or manual (`PreviousCRO`) list.
    pub fn register(&self, mem: &mut GuestMemory, crs: CroHelper, auto_link: bool) -> RoResult<()> {
        let head_field = if auto_link { NEXT_CRO } else { PREVIOUS_CRO };
        let head = crs.get(mem, head_field);
        if head != 0 {
            let head = CroHelper::new(head);
            let tail = CroHelper::new(head.get(mem, PREVIOUS_CRO));
            if tail.get(mem, NEXT_CRO) != 0 {
                return Err(format_error(0x25));
            }
            self.set(mem, PREVIOUS_CRO, tail.module_address);
            tail.set(mem, NEXT_CRO, self.module_address);
            head.set(mem, PREVIOUS_CRO, self.module_address);
        } else {
            self.set(mem, PREVIOUS_CRO, self.module_address);
            crs.set(mem, head_field, self.module_address);
        }
        self.set(mem, NEXT_CRO, 0);
        Ok(())
    }

    /// Remove from whichever CRS list holds the module (inverse of [`CroHelper::register`]):
    /// each list is `head -> .. -> tail` through `NextCRO` (tail's is 0), and the head's
    /// `PreviousCRO` points at the tail. Returns false if the module is in neither list.
    pub fn unregister(&self, mem: &mut GuestMemory, crs: CroHelper) -> bool {
        let me = self.module_address;
        for head_field in [NEXT_CRO, PREVIOUS_CRO] {
            let head = crs.get(mem, head_field);
            // Find the module in this list (bounded walk: a corrupt list must not hang).
            let mut cur = head;
            let mut steps = 0;
            while cur != 0 && cur != me && steps < 4096 {
                cur = CroHelper::new(cur).get(mem, NEXT_CRO);
                steps += 1;
            }
            if cur != me {
                continue;
            }
            let prev = self.get(mem, PREVIOUS_CRO);
            let next = self.get(mem, NEXT_CRO);
            if me == head {
                if next != 0 {
                    // The new head inherits the pointer to the tail.
                    CroHelper::new(next).set(mem, PREVIOUS_CRO, prev);
                }
                crs.set(mem, head_field, next);
            } else {
                CroHelper::new(prev).set(mem, NEXT_CRO, next);
                if next != 0 {
                    CroHelper::new(next).set(mem, PREVIOUS_CRO, prev);
                } else {
                    // Removing the tail: the head's tail pointer moves back.
                    CroHelper::new(head).set(mem, PREVIOUS_CRO, prev);
                }
            }
            self.set(mem, NEXT_CRO, 0);
            self.set(mem, PREVIOUS_CRO, 0);
            return true;
        }
        false
    }

    /// Optionally discard link tables (`fix_level` 1..3); returns the fixed size.
    pub fn fix(&self, mem: &mut GuestMemory, level: u32) -> u32 {
        let level = level.min(3);
        let mut end = CRO_HEADER_SIZE.max(self.get(mem, CODE_OFFSET) + self.get(mem, CODE_SIZE));
        let mut f = MODULE_NAME_OFFSET;
        let mut k = 2;
        while f < FIX_BARRIERS[level as usize] {
            end = end.max(self.get(mem, f) + self.get(mem, f + 1) * ENTRY_SIZE[k]);
            f += 2;
            k += 1;
        }
        if level != 0 {
            self.set(mem, MAGIC, MAGIC_FIXD);
            let mut f = FIX_BARRIERS[level as usize];
            while f <= STATIC_RELOC_OFFSET {
                self.set(mem, f, end);
                self.set(mem, f + 1, 0);
                f += 2;
            }
        }
        let end = (end + 0xFFF) & !0xFFF;
        let fixed = end - self.module_address;
        self.set(mem, FIXED_SIZE, fixed);
        fixed
    }

    /// Address of the module's `OnLoad` hook (0 if none).
    pub fn on_load(&self, mem: &GuestMemory) -> u32 {
        self.segment_tag_to_address(mem, self.get(mem, ON_LOAD))
    }
}

/// CRS followed by every auto-linked CRO.
pub fn auto_link_list(mem: &GuestMemory, crs: CroHelper) -> Vec<CroHelper> {
    let mut out = Vec::new();
    let mut cur = crs.module_address;
    while cur != 0 && out.len() < 1024 {
        out.push(CroHelper::new(cur));
        cur = CroHelper::new(cur).get(mem, NEXT_CRO);
    }
    out
}

/// `ldr:ro Initialize`: the CRS is already mapped at `crs_address`.
pub fn init_crs(mem: &mut GuestMemory, diag: &mut RoDiagnostics, crs_address: u32, crs_size: u32) -> RoResult<CroHelper> {
    let crs = CroHelper::new(crs_address);
    crs.set(mem, NEXT_CRO, 0);
    crs.set(mem, PREVIOUS_CRO, 0);
    crs.rebase(mem, diag, CroHelper::new(0), crs_size, 0, 0, 0, 0, true)?;
    Ok(crs)
}

/// `ldr:ro LoadCRO`: rebase, (auto-)link, register and fix a CRO mapped at `cro_address`.
#[allow(clippy::too_many_arguments)]
pub fn load_cro(
    mem: &mut GuestMemory,
    diag: &mut RoDiagnostics,
    crs: CroHelper,
    cro_address: u32,
    cro_size: u32,
    data_addr: u32,
    data_size: u32,
    bss_addr: u32,
    bss_size: u32,
    auto_link: bool,
    fix_level: u32,
    bug_fix: bool,
) -> RoResult<u32> {
    let cro = CroHelper::new(cro_address);
    cro.rebase(mem, diag, crs, cro_size, data_addr, data_size, bss_addr, bss_size, false)?;
    if auto_link {
        cro.link(mem, diag, crs, bug_fix)?;
    }
    cro.register(mem, crs, auto_link)?;
    Ok(cro.fix(mem, fix_level))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(mem: &mut GuestMemory, a: u32, v: u32) {
        mem.write_u32(a, v);
    }

    /// Minimal exporter/importer pair: B imports A's indexed symbol 0 into its `.text`.
    fn build_module(mem: &mut GuestMemory, base: u32, name: &str, export: bool, import_from: Option<&str>) {
        mem.pages().map_new(base, 0x1000);
        let w = |m: &mut GuestMemory, f: u32, v: u32| put(m, base + 0x80 + 4 * f, v);
        w(mem, MAGIC, MAGIC_CRO0);
        w(mem, FILE_SIZE, 0x1000);
        w(mem, CODE_OFFSET, 0x200);
        w(mem, CODE_SIZE, 0x100);
        // Module name at 0x300.
        mem.write_bytes(base + 0x300, name.as_bytes());
        w(mem, MODULE_NAME_OFFSET, 0x300);
        w(mem, MODULE_NAME_SIZE, name.len() as u32 + 1);
        // One code segment.
        w(mem, SEGMENT_TABLE_OFFSET, 0x320);
        w(mem, SEGMENT_NUM, 1);
        put(mem, base + 0x320, 0x200);
        put(mem, base + 0x324, 0x100);
        put(mem, base + 0x328, 0);
        let t = 0x330;
        for f in [EXPORT_NAMED_OFFSET, EXPORT_TREE_OFFSET, EXPORT_INDEXED_OFFSET] {
            w(mem, f, t);
        }
        let mut t = t;
        if export {
            w(mem, EXPORT_INDEXED_OFFSET, t);
            w(mem, EXPORT_INDEXED_NUM, 1);
            put(mem, base + t, 0x10 << 4); // seg 0 + 0x10
            t += 4;
        }
        for f in [EXPORT_STRINGS_OFFSET, IMPORT_MODULE_OFFSET] {
            w(mem, f, t);
        }
        if let Some(src) = import_from {
            // import module entry (20 bytes) at t, ext reloc at t+20, indexed import at t+32,
            // strings at t+40.
            let (imod, ext, idx, strs) = (t, t + 20, t + 32, t + 40);
            w(mem, IMPORT_MODULE_OFFSET, imod);
            w(mem, IMPORT_MODULE_NUM, 1);
            put(mem, base + imod, strs);
            put(mem, base + imod + 4, idx);
            put(mem, base + imod + 8, 1);
            w(mem, EXTERNAL_RELOC_OFFSET, ext);
            w(mem, EXTERNAL_RELOC_NUM, 1);
            put(mem, base + ext, 0x20 << 4); // patch seg0+0x20
            mem.write_u8(base + ext + 4, reloc::ABSOLUTE);
            mem.write_u8(base + ext + 5, 1);
            put(mem, base + ext + 8, 4); // addend
            w(mem, IMPORT_NAMED_OFFSET, idx);
            w(mem, IMPORT_INDEXED_OFFSET, idx);
            w(mem, IMPORT_INDEXED_NUM, 1);
            put(mem, base + idx, 0);
            put(mem, base + idx + 4, ext);
            w(mem, IMPORT_ANON_OFFSET, strs);
            w(mem, IMPORT_STRINGS_OFFSET, strs);
            mem.write_bytes(base + strs, src.as_bytes());
            w(mem, IMPORT_STRINGS_SIZE, src.len() as u32 + 1);
            t = strs + 0x10;
        } else {
            for f in [EXTERNAL_RELOC_OFFSET, IMPORT_NAMED_OFFSET, IMPORT_INDEXED_OFFSET, IMPORT_ANON_OFFSET, IMPORT_STRINGS_OFFSET] {
                w(mem, f, t);
            }
        }
        for f in [STATIC_ANON_OFFSET, INTERNAL_RELOC_OFFSET, STATIC_RELOC_OFFSET, DATA_OFFSET] {
            w(mem, f, t);
        }
    }

    #[test]
    fn loads_links_and_exports_both_directions() {
        let mut mem = GuestMemory::new_paged();
        let mut d = RoDiagnostics::default();
        // A "CRS" with no tables.
        build_module(&mut mem, 0x0010_0000, "static", false, None);
        let crs = init_crs(&mut mem, &mut d, 0x0010_0000, 0x1000).unwrap();
        // Importer loaded first: its import stays unresolved until the exporter arrives.
        build_module(&mut mem, 0x0020_0000, "B", false, Some("A"));
        load_cro(&mut mem, &mut d, crs, 0x0020_0000, 0x1000, 0, 0, 0, 0, true, 0, false).unwrap();
        assert_eq!(mem.read_u32(0x0020_0220), 0x0020_0200 + 4, "OnUnresolved (tag 0 = seg0+0) + addend");
        build_module(&mut mem, 0x0030_0000, "A", true, None);
        let fixed = load_cro(&mut mem, &mut d, crs, 0x0030_0000, 0x1000, 0, 0, 0, 0, true, 0, false).unwrap();
        assert_eq!(fixed, 0x1000);
        assert_eq!(mem.read_u32(0x0020_0220), 0x0030_0210 + 4, "A's export applied to B");
        let list: Vec<u32> = auto_link_list(&mem, crs).iter().map(|m| m.module_address).collect();
        assert_eq!(list, vec![0x0010_0000, 0x0020_0000, 0x0030_0000]);
        assert_eq!(CroHelper::new(0x0030_0000).module_name(&mem), "A");
    }

    #[test]
    fn unregister_keeps_the_list_consistent() {
        let mut mem = GuestMemory::new_paged();
        let mut d = RoDiagnostics::default();
        build_module(&mut mem, 0x0010_0000, "static", false, None);
        let crs = init_crs(&mut mem, &mut d, 0x0010_0000, 0x1000).unwrap();
        for (i, n) in ["A", "B", "C"].iter().enumerate() {
            let base = 0x0020_0000 + 0x10_0000 * i as u32;
            build_module(&mut mem, base, n, false, None);
            load_cro(&mut mem, &mut d, crs, base, 0x1000, 0, 0, 0, 0, true, 0, false).unwrap();
        }
        let list = |mem: &GuestMemory| auto_link_list(mem, crs).iter().map(|m| m.module_address).collect::<Vec<_>>();
        // Middle, then tail, then head: the head's tail pointer must follow.
        assert!(CroHelper::new(0x0030_0000).unregister(&mut mem, crs));
        assert_eq!(list(&mem), vec![0x0010_0000, 0x0020_0000, 0x0040_0000]);
        assert!(CroHelper::new(0x0040_0000).unregister(&mut mem, crs));
        assert_eq!(CroHelper::new(crs.get(&mem, NEXT_CRO)).get(&mem, PREVIOUS_CRO), 0x0020_0000);
        assert!(!CroHelper::new(0x0040_0000).unregister(&mut mem, crs), "already gone");
        // A module loaded after removals links in at the tail again (fresh image: the
        // old one was rebased in place).
        mem.pages().unmap(0x0040_0000, 0x1000);
        build_module(&mut mem, 0x0040_0000, "C", false, None);
        load_cro(&mut mem, &mut d, crs, 0x0040_0000, 0x1000, 0, 0, 0, 0, true, 0, false).unwrap();
        assert_eq!(list(&mem), vec![0x0010_0000, 0x0020_0000, 0x0040_0000]);
    }
}
