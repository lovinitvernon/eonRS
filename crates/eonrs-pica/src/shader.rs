//! A shader unit: program and uniform upload through registers, and an interpreter for
//! the PICA200 shader instruction set. The same unit type serves as the vertex shader
//! (registers 0x2B0-0x2DD) and the geometry shader (0x280-0x2AD); both blocks have the
//! same layout, so writes are decoded by their offset in the block ([`off`]). A geometry
//! shader run also takes an [`Emitter`] for EMIT/SETEMIT.
//!
//! Instruction and operand-descriptor layouts follow GBATEK's "3DS GPU Shader Instruction
//! Set" pages; the flow-control stack (CALL/IF/LOOP frames that end at a final address)
//! follows the model 3dbrew describes. Arithmetic is done in f32, except that a product
//! with a zero factor is zero even against infinity, as on the PICA.

use crate::float24::unpack_vec4;

pub type Vec4 = [f32; 4];

const PROGRAM_WORDS: usize = 4096;
/// Guard against shaders that never reach END.
const MAX_STEPS: usize = 1 << 16;

/// Register offsets inside a shader block (GBATEK "Shader registers"): add 0x280 for
/// the geometry shader, 0x2B0 for the vertex shader.
pub mod off {
    pub const BOOLUNIFORM: u32 = 0x00;
    pub const INTUNIFORM_I0: u32 = 0x01;
    pub const INTUNIFORM_I3: u32 = 0x04;
    pub const INPUTBUFFER_CONFIG: u32 = 0x09;
    pub const ENTRYPOINT: u32 = 0x0A;
    pub const ATTRIBUTES_PERMUTATION_LOW: u32 = 0x0B;
    pub const ATTRIBUTES_PERMUTATION_HIGH: u32 = 0x0C;
    pub const OUTMAP_MASK: u32 = 0x0D;
    pub const FLOATUNIFORM_INDEX: u32 = 0x10;
    pub const FLOATUNIFORM_DATA0: u32 = 0x11;
    pub const FLOATUNIFORM_DATA7: u32 = 0x18;
    pub const CODETRANSFER_INDEX: u32 = 0x1B;
    pub const CODETRANSFER_DATA0: u32 = 0x1C;
    pub const CODETRANSFER_DATA7: u32 = 0x23;
    pub const OPDESCS_INDEX: u32 = 0x25;
    pub const OPDESCS_DATA0: u32 = 0x26;
    pub const OPDESCS_DATA7: u32 = 0x2D;
    /// One past the last register of a block.
    pub const END: u32 = 0x2E;
}

/// One triangle a geometry shader emitted: the raw output registers of its three
/// vertices, and whether SETEMIT asked for the opposite winding.
#[derive(Debug, Clone, Copy)]
pub struct EmittedTriangle {
    pub winding: bool,
    pub vertices: [[Vec4; 16]; 3],
}

/// The geometry shader's output vertex buffer. SETEMIT picks a slot (VTXID) and the
/// primitive/winding flags; EMIT copies the output registers into that slot and, with
/// the primitive flag, sends slots 0-2 as a triangle. Slots are not cleared, so a later
/// primitive can reuse vertices of an earlier one (3dbrew/GBATEK). The buffer lives
/// across invocations of one draw.
#[derive(Debug, Clone)]
pub struct Emitter {
    slots: [[Vec4; 16]; 4],
    vertex_id: usize,
    prim_emit: bool,
    winding: bool,
    pub triangles: Vec<EmittedTriangle>,
}

impl Default for Emitter {
    fn default() -> Self {
        Self { slots: [[[0.0, 0.0, 0.0, 1.0]; 16]; 4], vertex_id: 0, prim_emit: false, winding: false, triangles: Vec::new() }
    }
}

/// Cap on triangles one invocation may emit (a runaway loop would otherwise fill memory).
const MAX_EMITTED: usize = 4096;

impl Emitter {
    fn set_emit(&mut self, instr: u32) {
        self.winding = instr >> 22 & 1 != 0;
        self.prim_emit = instr >> 23 & 1 != 0;
        self.vertex_id = ((instr >> 24) & 3) as usize;
    }

    fn emit(&mut self, out: &[Vec4; 16]) {
        self.slots[self.vertex_id] = *out;
        if self.prim_emit && self.triangles.len() < MAX_EMITTED {
            self.triangles.push(EmittedTriangle { winding: self.winding, vertices: [self.slots[0], self.slots[1], self.slots[2]] });
        }
    }
}

/// An operand descriptor decoded once: each source's component selectors and negation.
#[derive(Clone, Copy)]
struct Desc {
    raw: u32,
    sel: [[u8; 4]; 3],
    neg: [bool; 3],
}

impl Desc {
    fn decode(raw: u32) -> Self {
        let mut d = Desc { raw, sel: [[0; 4]; 3], neg: [false; 3] };
        for (n, (neg_bit, sel_shift)) in [(4, 5), (13, 14), (22, 23)].into_iter().enumerate() {
            let sel = (raw >> sel_shift) & 0xFF;
            d.neg[n] = raw >> neg_bit & 1 != 0;
            d.sel[n] = std::array::from_fn(|c| ((sel >> (6 - 2 * c)) & 3) as u8);
        }
        d
    }
}

/// Descriptors decoded by [`ShaderUnit::write_reg`]'s uploads (instructions address 128).
const DECODED_DESCS: usize = 128;

pub struct ShaderUnit {
    pub program: Vec<u32>,
    pub swizzles: Vec<u32>,
    /// `swizzles[..128]` decoded as they are uploaded; an entry whose `raw` differs from
    /// `swizzles` (written directly, as tests do) is decoded on use instead.
    descs: Vec<Desc>,
    pub floats: [Vec4; 96],
    pub bools: u16,
    pub ints: [[u8; 4]; 4],
    pub entry: u32,
    pub output_mask: u16,
    /// `INPUTBUFFER_CONFIG`: bits 0-3 input attribute count minus 1; bits 24-31 the
    /// unit's role (bit 27 set for a geometry shader, bits 29 and 31 for a vertex shader).
    pub input_config: u32,
    /// `ATTRIBUTES_PERMUTATION_LOW/HIGH`: input register for each attribute, 4 bits each.
    pub permutation: u64,
    /// Debug probe: print float uniform uploads that decode to a non-finite value.
    pub probe_uniforms: bool,
    float_index: usize,
    float_f32: bool,
    float_buf: [u32; 4],
    float_count: usize,
    code_index: usize,
    desc_index: usize,
}

impl Default for ShaderUnit {
    fn default() -> Self {
        Self {
            program: vec![0; PROGRAM_WORDS],
            swizzles: vec![0; PROGRAM_WORDS],
            descs: vec![Desc::decode(0); DECODED_DESCS],
            floats: [[0.0; 4]; 96],
            bools: 0,
            ints: [[0; 4]; 4],
            entry: 0,
            output_mask: 0,
            input_config: 0,
            permutation: 0,
            probe_uniforms: false,
            float_index: 0,
            float_f32: false,
            float_buf: [0; 4],
            float_count: 0,
            code_index: 0,
            desc_index: 0,
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Frame {
    final_addr: u32,
    return_addr: u32,
    repeat: u32,
    increment: i32,
    loop_addr: u32,
    is_loop: bool,
}

/// The control-flow stack (calls, ifs, loops), at most 16 deep: a fixed array, so a vertex
/// whose program branches allocates nothing.
#[derive(Default)]
struct Stack {
    items: [Frame; 16],
    len: usize,
}

impl Stack {
    fn len(&self) -> usize {
        self.len
    }
    fn push(&mut self, f: Frame) {
        if self.len < self.items.len() {
            self.items[self.len] = f;
            self.len += 1;
        }
    }
    fn pop(&mut self) -> Option<Frame> {
        self.len = self.len.checked_sub(1)?;
        Some(self.items[self.len])
    }
    fn last_mut(&mut self) -> Option<&mut Frame> {
        self.len.checked_sub(1).map(|i| &mut self.items[i])
    }
}

struct Exec<'a> {
    unit: &'a ShaderUnit,
    emitter: Option<&'a mut Emitter>,
    /// Debug: print each instruction and the registers it writes.
    trace: bool,
    input: &'a [Vec4; 16],
    temp: [Vec4; 16],
    out: [Vec4; 16],
    addr: [i32; 2],
    lp: i32,
    cond: [bool; 2],
}

fn mul(a: f32, b: f32) -> f32 {
    if a == 0.0 || b == 0.0 {
        0.0
    } else {
        a * b
    }
}

fn compare(op: u32, a: f32, b: f32) -> bool {
    match op {
        0 => a == b,
        1 => a != b,
        2 => a < b,
        3 => a <= b,
        4 => a > b,
        5 => a >= b,
        _ => true,
    }
}

impl ShaderUnit {
    /// A write to register `offset` of this unit's block (see [`off`]).
    pub fn write_reg(&mut self, offset: u32, value: u32) {
        match offset {
            off::BOOLUNIFORM => self.bools = value as u16,
            off::INTUNIFORM_I0..=off::INTUNIFORM_I3 => self.ints[(offset - off::INTUNIFORM_I0) as usize] = value.to_le_bytes(),
            off::INPUTBUFFER_CONFIG => self.input_config = value,
            off::ENTRYPOINT => self.entry = value & 0xFFFF,
            off::ATTRIBUTES_PERMUTATION_LOW => self.permutation = (self.permutation & !0xFFFF_FFFF) | u64::from(value),
            off::ATTRIBUTES_PERMUTATION_HIGH => self.permutation = (self.permutation & 0xFFFF_FFFF) | (u64::from(value) << 32),
            off::OUTMAP_MASK => self.output_mask = value as u16,
            off::FLOATUNIFORM_INDEX => {
                self.float_index = (value & 0xFF) as usize;
                self.float_f32 = value >> 31 != 0;
                self.float_count = 0;
            }
            off::FLOATUNIFORM_DATA0..=off::FLOATUNIFORM_DATA7 => {
                self.float_buf[self.float_count] = value;
                self.float_count += 1;
                let need = if self.float_f32 { 4 } else { 3 };
                if self.float_count == need {
                    self.float_count = 0;
                    let v = if self.float_f32 {
                        // W first, X last.
                        let b = self.float_buf;
                        [f32::from_bits(b[3]), f32::from_bits(b[2]), f32::from_bits(b[1]), f32::from_bits(b[0])]
                    } else {
                        unpack_vec4(&[self.float_buf[0], self.float_buf[1], self.float_buf[2]])
                    };
                    if self.probe_uniforms && v.iter().any(|x| !x.is_finite()) {
                        eprintln!("uniform c{} f32={} words {:08X?} -> {v:?}", self.float_index, self.float_f32, &self.float_buf[..need]);
                    }
                    if let Some(slot) = self.floats.get_mut(self.float_index) {
                        *slot = v;
                    }
                    self.float_index += 1;
                }
            }
            off::CODETRANSFER_INDEX => self.code_index = (value & 0xFFF) as usize,
            off::CODETRANSFER_DATA0..=off::CODETRANSFER_DATA7 => {
                if let Some(slot) = self.program.get_mut(self.code_index) {
                    *slot = value;
                }
                self.code_index += 1;
            }
            off::OPDESCS_INDEX => self.desc_index = (value & 0xFFF) as usize,
            off::OPDESCS_DATA0..=off::OPDESCS_DATA7 => {
                if let Some(slot) = self.swizzles.get_mut(self.desc_index) {
                    *slot = value;
                }
                if let Some(d) = self.descs.get_mut(self.desc_index) {
                    *d = Desc::decode(value);
                }
                self.desc_index += 1;
            }
            _ => {}
        }
    }

    /// Debug: run like [`ShaderUnit::run`], printing every instruction and register write
    /// to stderr.
    pub fn run_traced(&self, input: &[Vec4; 16]) -> [Vec4; 16] {
        eprintln!("shader trace from 0x{:X}, inputs {input:?}", self.entry);
        let mut e = Exec { unit: self, emitter: None, trace: true, input, temp: [[0.0; 4]; 16], out: [[0.0, 0.0, 0.0, 1.0]; 16], addr: [0; 2], lp: 0, cond: [false; 2] };
        e.run(self.entry);
        e.out
    }

    /// The input register (v0-v15) attribute `attr` is loaded into.
    pub fn input_register(&self, attr: usize) -> usize {
        ((self.permutation >> (4 * (attr % 16))) & 0xF) as usize
    }

    /// Number of input attributes (`INPUTBUFFER_CONFIG` bits 0-3, plus one).
    pub fn input_count(&self) -> usize {
        (self.input_config & 0xF) as usize + 1
    }

    /// Decode the operand descriptors again after writing `swizzles` directly (uploads
    /// through [`ShaderUnit::write_reg`] keep them decoded).
    pub fn refresh_descs(&mut self) {
        for (d, &raw) in self.descs.iter_mut().zip(&self.swizzles) {
            *d = Desc::decode(raw);
        }
    }

    /// Run the program from the entry point; returns the output registers o0-o15.
    pub fn run(&self, input: &[Vec4; 16]) -> [Vec4; 16] {
        self.run_with(input, None)
    }

    /// Run as a geometry shader: EMIT/SETEMIT go to `emitter`. Without an emitter (a
    /// vertex shader) they do nothing.
    pub fn run_with(&self, input: &[Vec4; 16], emitter: Option<&mut Emitter>) -> [Vec4; 16] {
        let mut e = Exec { unit: self, emitter, trace: false, input, temp: [[0.0; 4]; 16], out: [[0.0, 0.0, 0.0, 1.0]; 16], addr: [0; 2], lp: 0, cond: [false; 2] };
        e.run(self.entry);
        e.out
    }
}

impl Exec<'_> {
    fn src(&self, reg: u32, index: u32) -> Vec4 {
        match reg {
            0x00..=0x0F => self.input[reg as usize],
            0x10..=0x1F => self.temp[(reg - 0x10) as usize],
            _ => {
                let offset = match index {
                    1 => self.addr[0],
                    2 => self.addr[1],
                    3 => self.lp,
                    _ => 0,
                };
                let i = (reg as i32 - 0x20 + offset) & 0x7F;
                self.unit.floats.get(i as usize).copied().unwrap_or([0.0; 4])
            }
        }
    }

    /// Descriptor `i`, decoded.
    #[inline]
    fn desc(&self, i: usize) -> Desc {
        let raw = self.unit.swizzles[i];
        match self.unit.descs.get(i) {
            Some(d) if d.raw == raw => *d,
            _ => Desc::decode(raw),
        }
    }

    /// Source operand `n` (0-2) with the descriptor's swizzle and negation.
    #[inline]
    fn operand(&self, desc: &Desc, n: usize, reg: u32, index: u32) -> Vec4 {
        let v = self.src(reg, index);
        let sel = desc.sel[n];
        let x: Vec4 = std::array::from_fn(|c| v[sel[c] as usize]);
        if desc.neg[n] {
            x.map(|c| -c)
        } else {
            x
        }
    }

    fn write(&mut self, dest: u32, desc: u32, value: Vec4) {
        if self.trace {
            eprintln!("    -> {}{} = {value:?} (mask {:X})", if dest < 0x10 { "o" } else { "r" }, dest & 0xF, desc & 0xF);
        }
        let target = match dest {
            0x00..=0x0F => &mut self.out[dest as usize],
            0x10..=0x1F => &mut self.temp[(dest - 0x10) as usize],
            _ => return,
        };
        for (c, slot) in target.iter_mut().enumerate() {
            if desc >> (3 - c) & 1 != 0 {
                *slot = value[c];
            }
        }
    }

    fn condition(&self, instr: u32) -> bool {
        let refy = instr >> 24 & 1 != 0;
        let refx = instr >> 25 & 1 != 0;
        let (x, y) = (self.cond[0] == refx, self.cond[1] == refy);
        match (instr >> 22) & 3 {
            0 => x || y,
            1 => x && y,
            2 => x,
            _ => y,
        }
    }

    fn run(&mut self, entry: u32) {
        let mut stack = Stack::default();
        let mut pc = entry;
        for _ in 0..MAX_STEPS {
            if let Some(top) = stack.last_mut() {
                if pc == top.final_addr {
                    self.lp = self.lp.wrapping_add(top.increment);
                    if top.repeat == 0 {
                        pc = top.return_addr;
                        stack.pop();
                    } else {
                        top.repeat -= 1;
                        pc = top.loop_addr;
                    }
                    continue;
                }
            }
            let Some(&instr) = self.unit.program.get(pc as usize) else { return };
            if self.trace {
                eprintln!("  {pc:03X}: {instr:08X} op {:02X} desc {:08X} a0 {:?} aL {}", instr >> 26, self.unit.swizzles[(instr & 0x7F) as usize], self.addr, self.lp);
            }
            let opcode = instr >> 26;
            let mut next = pc + 1;
            let num = instr & 0xFF;
            let dst = (instr >> 10) & 0xFFF;
            let call = |stack: &mut Stack, offset: u32, count: u32, ret: u32| {
                if stack.len() < 16 {
                    stack.push(Frame { final_addr: offset + count, return_addr: ret, repeat: 0, increment: 0, loop_addr: offset, is_loop: false });
                }
            };
            match opcode {
                0x00..=0x13 => self.arith(instr, opcode, false),
                0x18..=0x1B => self.arith(instr, opcode, true),
                0x20 => {
                    // BREAK: leave the innermost loop.
                    while let Some(f) = stack.pop() {
                        if f.is_loop {
                            next = f.return_addr;
                            break;
                        }
                    }
                }
                0x21 => {}
                0x22 => return,
                0x23 => {
                    if self.condition(instr) {
                        while let Some(f) = stack.pop() {
                            if f.is_loop {
                                next = f.return_addr;
                                break;
                            }
                        }
                    }
                }
                0x24 => {
                    call(&mut stack, dst, num, pc + 1);
                    next = dst;
                }
                0x25 => {
                    if self.condition(instr) {
                        call(&mut stack, dst, num, pc + 1);
                        next = dst;
                    }
                }
                0x26 => {
                    if self.unit.bools >> ((instr >> 22) & 0xF) & 1 != 0 {
                        call(&mut stack, dst, num, pc + 1);
                        next = dst;
                    }
                }
                0x27 | 0x28 => {
                    let taken = if opcode == 0x27 { self.unit.bools >> ((instr >> 22) & 0xF) & 1 != 0 } else { self.condition(instr) };
                    if taken {
                        call(&mut stack, pc + 1, dst.wrapping_sub(pc + 1), dst + num);
                    } else {
                        call(&mut stack, dst, num, dst + num);
                        next = dst;
                    }
                }
                0x29 => {
                    let i = self.unit.ints[((instr >> 22) & 3) as usize];
                    self.lp = i32::from(i[1]);
                    if stack.len() < 16 {
                        stack.push(Frame {
                            final_addr: dst + 1,
                            return_addr: dst + 1,
                            repeat: u32::from(i[0]),
                            increment: i32::from(i[2] as i8),
                            loop_addr: pc + 1,
                            is_loop: true,
                        });
                    }
                }
                0x2A => {
                    if let Some(em) = self.emitter.as_deref_mut() {
                        em.emit(&self.out);
                    }
                }
                0x2B => {
                    if let Some(em) = self.emitter.as_deref_mut() {
                        em.set_emit(instr);
                    }
                }
                0x2C => {
                    if self.condition(instr) {
                        next = dst;
                    }
                }
                0x2D => {
                    let b = self.unit.bools >> ((instr >> 22) & 0xF) & 1 != 0;
                    if b == (num & 1 == 0) {
                        next = dst;
                    }
                }
                0x2E | 0x2F => {
                    let desc = self.desc((instr & 0x7F) as usize);
                    let a = self.operand(&desc, 0, (instr >> 12) & 0x7F, (instr >> 19) & 3);
                    let b = self.operand(&desc, 1, (instr >> 7) & 0x1F, 0);
                    self.cond = [compare((instr >> 24) & 7, a[0], b[0]), compare((instr >> 21) & 7, a[1], b[1])];
                }
                0x30..=0x3F => self.mad(instr, opcode < 0x38),
                _ => {}
            }
            pc = next;
        }
    }

    fn arith(&mut self, instr: u32, opcode: u32, inverted: bool) {
        let d = self.desc((instr & 0x7F) as usize);
        let desc = d.raw;
        let index = (instr >> 19) & 3;
        let (a, b) = if inverted {
            (self.operand(&d, 0, (instr >> 14) & 0x1F, 0), self.operand(&d, 1, (instr >> 7) & 0x7F, index))
        } else {
            (self.operand(&d, 0, (instr >> 12) & 0x7F, index), self.operand(&d, 1, (instr >> 7) & 0x1F, 0))
        };
        let dest = (instr >> 21) & 0x1F;
        let dot = |n: usize, a: Vec4, b: Vec4| (0..n).fold(0.0f32, |s, i| s + mul(a[i], b[i]));
        let r: Vec4 = match opcode {
            0x00 => std::array::from_fn(|i| a[i] + b[i]),
            0x01 => [dot(3, a, b); 4],
            0x02 => [dot(4, a, b); 4],
            0x03 | 0x18 => [dot(3, a, b) + b[3]; 4],
            0x04 | 0x19 => [1.0, mul(a[1], b[1]), a[2], b[3]],
            0x05 => [a[0].exp2(); 4],
            0x06 => [a[0].log2(); 4],
            0x07 => {
                // LITP: clamp to the lighting ranges.
                let y = a[1].clamp(-127.996_09, 127.996_09);
                [a[0].max(0.0), y, 0.0, a[3].max(0.0)]
            }
            0x08 => std::array::from_fn(|i| mul(a[i], b[i])),
            0x09 | 0x1A => std::array::from_fn(|i| if a[i] >= b[i] { 1.0 } else { 0.0 }),
            0x0A | 0x1B => std::array::from_fn(|i| if a[i] < b[i] { 1.0 } else { 0.0 }),
            0x0B => std::array::from_fn(|i| a[i].floor()),
            0x0C => std::array::from_fn(|i| if a[i] > b[i] { a[i] } else { b[i] }),
            0x0D => std::array::from_fn(|i| if a[i] < b[i] { a[i] } else { b[i] }),
            0x0E => [1.0 / a[0]; 4],
            0x0F => [1.0 / a[0].sqrt(); 4],
            0x12 => {
                if desc >> 3 & 1 != 0 {
                    self.addr[0] = a[0] as i32;
                }
                if desc >> 2 & 1 != 0 {
                    self.addr[1] = a[1] as i32;
                }
                return;
            }
            0x13 => a,
            _ => return,
        };
        self.write(dest, desc, r);
    }

    fn mad(&mut self, instr: u32, inverted: bool) {
        let d = self.desc((instr & 0x1F) as usize);
        let desc = d.raw;
        let index = (instr >> 22) & 3;
        let a = self.operand(&d, 0, (instr >> 17) & 0x1F, 0);
        let (b, c) = if inverted {
            (self.operand(&d, 1, (instr >> 12) & 0x1F, 0), self.operand(&d, 2, (instr >> 5) & 0x7F, index))
        } else {
            (self.operand(&d, 1, (instr >> 10) & 0x7F, index), self.operand(&d, 2, (instr >> 5) & 0x1F, 0))
        };
        let r = std::array::from_fn(|i| mul(a[i], b[i]) + c[i]);
        self.write((instr >> 24) & 0x1F, desc, r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Format-1 instruction word.
    fn op1(opcode: u32, dest: u32, src1: u32, src2: u32, desc: u32) -> u32 {
        (opcode << 26) | (dest << 21) | (src1 << 12) | (src2 << 7) | desc
    }
    /// Descriptor: write mask xyzw, identity swizzles.
    const IDENT: u32 = 0xF | (0x1B << 5) | (0x1B << 14) | (0x1B << 23);

    #[test]
    fn mov_dp4_and_mad() {
        let mut u = ShaderUnit::default();
        u.swizzles[0] = IDENT;
        u.floats[0] = [1.0, 2.0, 3.0, 4.0];
        u.floats[1] = [0.5; 4];
        // o0 = v0; o1.xyzw = dp4(c0, v1); r0 = v1 * c1 + v0 (MAD); o2 = r0; end
        u.program[0] = op1(0x13, 0x00, 0x00, 0, 0);
        u.program[1] = op1(0x02, 0x01, 0x20, 0x01, 0);
        u.program[2] = (0x38 << 26) | (0x10 << 24) | (0x01 << 17) | (0x21 << 10) | (0x00 << 5);
        u.program[3] = op1(0x13, 0x02, 0x10, 0, 0);
        u.program[4] = 0x22 << 26;
        let mut input = [[0.0; 4]; 16];
        input[0] = [9.0, 8.0, 7.0, 6.0];
        input[1] = [1.0, 1.0, 1.0, 1.0];
        let out = u.run(&input);
        assert_eq!(out[0], [9.0, 8.0, 7.0, 6.0]);
        assert_eq!(out[1], [10.0; 4]);
        assert_eq!(out[2], [9.5, 8.5, 7.5, 6.5]);
    }

    #[test]
    fn loop_counts_and_steps_al() {
        let mut u = ShaderUnit::default();
        u.swizzles[0] = IDENT;
        u.floats[0] = [1.0; 4];
        u.ints[0] = [2, 0, 1, 0]; // 3 iterations
        // r0 = 0 (mov from v0 = 0); loop i0 { r0 = r0 + c0 }; o0 = r0
        u.program[0] = op1(0x13, 0x10, 0x00, 0, 0);
        u.program[1] = (0x29 << 26) | (2 << 10);
        u.program[2] = op1(0x00, 0x10, 0x20, 0x10, 0);
        u.program[3] = op1(0x13, 0x00, 0x10, 0, 0);
        u.program[4] = 0x22 << 26;
        let out = u.run(&[[0.0; 4]; 16]);
        assert_eq!(out[0], [3.0; 4]);
    }

    #[test]
    fn float24_uniform_upload() {
        let mut u = ShaderUnit::default();
        u.write_reg(off::FLOATUNIFORM_INDEX, 5);
        // (1, 1, 1, 1) in float24 is 0x3F0000 per component.
        let one = 0x3F_0000u32;
        u.write_reg(off::FLOATUNIFORM_DATA0, (one << 8) | (one >> 16));
        u.write_reg(off::FLOATUNIFORM_DATA0, ((one & 0xFFFF) << 16) | (one >> 8));
        u.write_reg(off::FLOATUNIFORM_DATA0, ((one & 0xFF) << 24) | one);
        assert_eq!(u.floats[5], [1.0; 4]);
    }

    #[test]
    fn emit_keeps_slots_between_primitives() {
        // o0 = c0 emitted to slots 0, 1, 2 (primitive); then o0 = c1 into slot 2 only
        // (primitive): the second triangle reuses slots 0 and 1.
        let mut u = ShaderUnit::default();
        u.swizzles[0] = IDENT;
        u.floats[0] = [1.0; 4];
        u.floats[1] = [2.0; 4];
        let setemit = |v: u32, prim: u32| (0x2B << 26) | (v << 24) | (prim << 23);
        let code = [op1(0x13, 0, 0x20, 0, 0), setemit(0, 0), 0x2A << 26, setemit(1, 0), 0x2A << 26, setemit(2, 1), 0x2A << 26, op1(0x13, 0, 0x21, 0, 0), setemit(2, 1), 0x2A << 26, 0x22 << 26];
        u.program[..code.len()].copy_from_slice(&code);
        let mut em = Emitter::default();
        u.run_with(&[[0.0; 4]; 16], Some(&mut em));
        assert_eq!(em.triangles.len(), 2);
        let x = |t: usize, v: usize| em.triangles[t].vertices[v][0][0];
        assert_eq!([x(0, 0), x(0, 1), x(0, 2)], [1.0, 1.0, 1.0]);
        assert_eq!([x(1, 0), x(1, 1), x(1, 2)], [1.0, 1.0, 2.0]);
        // A vertex shader run ignores EMIT.
        assert_eq!(u.run(&[[0.0; 4]; 16])[0], [2.0; 4]);
    }
}
