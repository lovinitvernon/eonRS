//! Replay the vertex shader captures of `EONRS_PROBE_VS_DIR` (`vs_<hash>.bin`, written by
//! `vs_probe`) on one thread: time per vertex for each program, and an FNV hash of every
//! output bit, so an interpreter change can be checked for identical results and timed.
//!
//!     cargo run --release -p eonrs-pica --example vs_bench -- <probe dir> [rounds]
//!
//! The captures are game code: keep the folder outside the repository.

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = std::path::PathBuf::from(args.next().expect("probe dir"));
    let rounds: usize = args.next().map_or(20, |r| r.parse().expect("rounds"));
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("read dir").filter_map(|e| e.ok()).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "bin")).collect();
    files.sort();
    let (mut total_ns, mut total_v, mut all) = (0u128, 0u64, 0xCBF2_9CE4_8422_2325u64);
    for path in &files {
        let Some((unit, inputs)) = eonrs_pica::vs_probe::load_capture(&std::fs::read(path).unwrap()) else { continue };
        let mut h = 0xCBF2_9CE4_8422_2325u64;
        for out in inputs.iter().map(|i| unit.run(i)) {
            for f in out.iter().flatten() {
                h = (h ^ u64::from(f.to_bits())).wrapping_mul(0x100_0000_01B3);
            }
        }
        let t = Instant::now();
        for _ in 0..rounds {
            for i in &inputs {
                std::hint::black_box(unit.run(std::hint::black_box(i)));
            }
        }
        let ns = t.elapsed().as_nanos();
        let v = (inputs.len() * rounds) as u64;
        total_ns += ns;
        total_v += v;
        all = (all ^ h).wrapping_mul(0x100_0000_01B3);
        println!("{}\t{:.0} ns/vertex\toutputs {h:016X}", path.file_stem().unwrap().to_string_lossy(), ns as f64 / v.max(1) as f64);
    }
    println!("ALL\t{} programs\t{:.1} ns/vertex\toutputs {all:016X}", files.len(), total_ns as f64 / total_v.max(1) as f64);
}
