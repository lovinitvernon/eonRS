//! Debug probe (opt-in, `EONRS_PROBE_VS_DIR=<dir>`): per distinct vertex shader program,
//! count draws, vertices and interpreter time, and keep the first draw's program, uniforms
//! and up to [`KEEP_INPUTS`] vertex inputs so the programs can be replayed offline. The
//! captures are game code: `<dir>` must be outside the repo. Written at `flush`.

use crate::shader::{ShaderUnit, Vec4};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

const KEEP_INPUTS: usize = 256;

pub fn dir() -> Option<&'static PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| std::env::var_os("EONRS_PROBE_VS_DIR").map(PathBuf::from)).as_ref()
}

#[derive(Default)]
struct Entry {
    order: usize,
    draws: u64,
    vertices: u64,
    time: Duration,
    capture: Vec<u8>,
}

#[derive(Default)]
pub struct VsProbe {
    programs: HashMap<u64, Entry>,
    hash_time: Duration,
}

fn fnv(words: impl Iterator<Item = u32>, mut h: u64) -> u64 {
    for w in words {
        h ^= u64::from(w);
        h = h.wrapping_mul(0x100_0000_01B3);
    }
    h
}

/// Program identity: code, operand descriptors, entry point. Uniforms are not part of it.
pub fn program_hash(vs: &ShaderUnit) -> u64 {
    let h = fnv(vs.program.iter().copied(), 0xCBF2_9CE4_8422_2325);
    fnv(vs.swizzles.iter().copied().chain([vs.entry]), h)
}

impl VsProbe {
    pub fn record(&mut self, vs: &ShaderUnit, inputs: &[[Vec4; 16]], time: Duration, hash_time: Duration) {
        self.hash_time += hash_time;
        let order = self.programs.len();
        let e = self.programs.entry(program_hash(vs)).or_insert_with(|| Entry { order, ..Default::default() });
        e.draws += 1;
        e.vertices += inputs.len() as u64;
        e.time += time;
        if e.capture.is_empty() && !inputs.is_empty() {
            // Layout (little-endian u32): entry, bools, ints[4], program[4096], swizzles[4096],
            // floats[96*4] (f32 bits), n, inputs[n*16*4] (f32 bits).
            let mut b = Vec::new();
            let mut put = |w: u32| b.extend_from_slice(&w.to_le_bytes());
            put(vs.entry);
            put(u32::from(vs.bools));
            for i in vs.ints {
                put(u32::from_le_bytes(i));
            }
            vs.program.iter().for_each(|&w| put(w));
            vs.swizzles.iter().for_each(|&w| put(w));
            vs.floats.iter().flatten().for_each(|f| put(f.to_bits()));
            let keep = &inputs[..inputs.len().min(KEEP_INPUTS)];
            put(keep.len() as u32);
            keep.iter().flatten().flatten().for_each(|f| put(f.to_bits()));
            e.capture = b;
        }
    }

    pub fn flush(&self) {
        let Some(dir) = dir() else { return };
        let _ = std::fs::create_dir_all(dir);
        let mut rows: Vec<(&u64, &Entry)> = self.programs.iter().collect();
        rows.sort_by_key(|(_, e)| std::cmp::Reverse(e.time));
        let Ok(mut f) = std::fs::File::create(dir.join("vs_programs.tsv")) else { return };
        let _ = writeln!(f, "# hash_time_ms\t{:.3}", self.hash_time.as_secs_f64() * 1e3);
        let _ = writeln!(f, "hash\tfirst_seen\tdraws\tvertices\ttime_ms\tns_per_vertex");
        for (h, e) in rows {
            let ns = if e.vertices > 0 { e.time.as_nanos() as f64 / e.vertices as f64 } else { 0.0 };
            let _ = writeln!(f, "{h:016X}\t{}\t{}\t{}\t{:.3}\t{ns:.1}", e.order, e.draws, e.vertices, e.time.as_secs_f64() * 1e3);
            let _ = std::fs::write(dir.join(format!("vs_{h:016X}.bin")), &e.capture);
        }
    }
}

/// A capture written by [`VsProbe::flush`] (`vs_<hash>.bin`): the unit it ran on and the
/// vertex inputs kept, for replaying the program offline (`examples/vs_bench.rs`).
pub fn load_capture(bytes: &[u8]) -> Option<(ShaderUnit, Vec<[Vec4; 16]>)> {
    let mut words = bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
    let mut next = || words.next();
    let mut u = ShaderUnit::default();
    u.entry = next()?;
    u.bools = next()? as u16;
    for i in &mut u.ints {
        *i = next()?.to_le_bytes();
    }
    for w in u.program.iter_mut() {
        *w = next()?;
    }
    for w in u.swizzles.iter_mut() {
        *w = next()?;
    }
    for f in u.floats.iter_mut().flatten() {
        *f = f32::from_bits(next()?);
    }
    u.refresh_descs();
    let n = next()? as usize;
    let mut inputs = vec![[[0.0f32; 4]; 16]; n];
    for f in inputs.iter_mut().flatten().flatten() {
        *f = f32::from_bits(next()?);
    }
    Some((u, inputs))
}

impl Drop for VsProbe {
    fn drop(&mut self) {
        self.flush();
    }
}
