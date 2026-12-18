//! `--profile-frames N`: where the emulation thread's wall time goes, printed every N
//! VBlanks (`profile VBlank a-b: ...` on stderr). Off unless the flag is given; when off
//! each probe is one relaxed atomic load.
//!
//! Probes add wall time to a category. They nest only as described in [`Os::profile_vblank`]
//! (render, write-back, screen decode and the live hook all run inside an SVC), so the
//! report subtracts the inner ones from the SVC time to get HLE work. Time outside SVCs and
//! thread hand-offs is lifted game code. `Present` is measured on the window thread, which
//! runs beside the emulation thread, so it is not part of the split.
//!
//! [`Os::profile_vblank`]: super::Os

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, Instant};

static ENABLED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cat {
    /// `Os::svc` (everything the HLE does for one SVC, renderer included).
    Svc,
    /// `gsp_render_command_list`: one PICA command list.
    Render,
    /// GPU render target write-back before a GX command (`gpu_sync`).
    Sync,
    /// Decoding and composing the two screens for the live front end.
    ScreenDecode,
    /// The live front end's per-VBlank hook (frame hand-over and pacing).
    LiveHook,
    /// The part of `LiveHook` spent sleeping until the VBlank is due.
    Pacing,
    /// From one guest thread handing the baton on to the next one running.
    ThreadWake,
    /// Window thread: scaling and presenting a frame.
    Present,
    /// One DSP audio frame (inside an SVC, part of HLE).
    Dsp,
}

const CATS: usize = 9;
/// Per SVC number: total time (inclusive) and calls.
static SVC_NS: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];
static SVC_COUNT: [AtomicU64; 128] = [const { AtomicU64::new(0) }; 128];

static IPC: std::sync::Mutex<std::collections::BTreeMap<String, (u64, u64)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

/// One IPC request to `key` ("service:0xCMD") took `d` (inclusive).
pub fn add_ipc(key: String, d: Duration) {
    let mut m = IPC.lock().unwrap_or_else(|e| e.into_inner());
    let e = m.entry(key).or_default();
    e.0 += d.as_nanos() as u64;
    e.1 += 1;
}

/// The `n` IPC requests with the most time since the last call: (key, ms, calls); resets.
pub fn take_top_ipc(n: usize) -> Vec<(String, f64, u64)> {
    let m = std::mem::take(&mut *IPC.lock().unwrap_or_else(|e| e.into_inner()));
    let mut v: Vec<_> = m.into_iter().map(|(k, (ns, c))| (k, ns as f64 / 1e6, c)).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(n);
    v
}

/// End the probe around SVC `imm`: adds to [`Cat::Svc`] and to the per-SVC totals.
#[inline]
pub fn end_svc(imm: u32, t: Option<Instant>) {
    if let Some(t) = t {
        let d = t.elapsed();
        add(Cat::Svc, d);
        SVC_NS[imm as usize & 127].fetch_add(d.as_nanos() as u64, Relaxed);
        SVC_COUNT[imm as usize & 127].fetch_add(1, Relaxed);
    }
}
static NS: [AtomicU64; CATS] = [const { AtomicU64::new(0) }; CATS];
static COUNT: [AtomicU64; CATS] = [const { AtomicU64::new(0) }; CATS];

pub fn enable() {
    ENABLED.store(true, Relaxed);
}

#[inline]
pub fn on() -> bool {
    ENABLED.load(Relaxed)
}

/// Start a probe: `Some(now)` when profiling.
#[inline]
pub fn start() -> Option<Instant> {
    on().then(Instant::now)
}

/// End a probe started by [`start`].
#[inline]
pub fn end(cat: Cat, t: Option<Instant>) {
    if let Some(t) = t {
        add(cat, t.elapsed());
    }
}

pub fn add(cat: Cat, d: Duration) {
    NS[cat as usize].fetch_add(d.as_nanos() as u64, Relaxed);
    COUNT[cat as usize].fetch_add(1, Relaxed);
}

/// Totals so far: (nanoseconds, probe count) per category.
#[derive(Clone, Copy)]
pub struct Snapshot {
    ns: [u64; CATS],
    count: [u64; CATS],
    svc_ns: [u64; 128],
    svc_count: [u64; 128],
}

impl Default for Snapshot {
    fn default() -> Self {
        Self { ns: [0; CATS], count: [0; CATS], svc_ns: [0; 128], svc_count: [0; 128] }
    }
}

impl Snapshot {
    pub fn now() -> Self {
        let mut s = Self::default();
        for i in 0..CATS {
            s.ns[i] = NS[i].load(Relaxed);
            s.count[i] = COUNT[i].load(Relaxed);
        }
        for i in 0..128 {
            s.svc_ns[i] = SVC_NS[i].load(Relaxed);
            s.svc_count[i] = SVC_COUNT[i].load(Relaxed);
        }
        s
    }

    /// Milliseconds in `cat` since `earlier`.
    pub fn ms_since(&self, earlier: &Self, cat: Cat) -> f64 {
        (self.ns[cat as usize] - earlier.ns[cat as usize]) as f64 / 1e6
    }

    pub fn count_since(&self, earlier: &Self, cat: Cat) -> u64 {
        self.count[cat as usize] - earlier.count[cat as usize]
    }

    /// The `n` SVCs with the most time since `earlier`: (number, ms, calls).
    pub fn top_svcs(&self, earlier: &Self, n: usize) -> Vec<(usize, f64, u64)> {
        let mut v: Vec<_> = (0..128)
            .map(|i| (i, (self.svc_ns[i] - earlier.svc_ns[i]) as f64 / 1e6, self.svc_count[i] - earlier.svc_count[i]))
            .filter(|e| e.2 > 0)
            .collect();
        v.sort_by(|a, b| b.1.total_cmp(&a.1));
        v.truncate(n);
        v
    }
}

impl super::Os {
    /// Cumulative renderer stages (zero without `pica-sw`).
    pub(super) fn stage_totals(&self) -> [Duration; 12] {
        #[cfg(feature = "pica-sw")]
        {
            let t = &self.pica.stats.time;
            let wait = self.pica.sink.as_ref().map_or(Duration::ZERO, |s| s.stats().wait);
            [t.vertex, t.geometry, t.raster, t.shade, wait, t.vertex_load, t.command_walk, t.list_finish, t.batch_open, t.batch_bind, t.batch_sync, t.batch_textures]
        }
        #[cfg(not(feature = "pica-sw"))]
        [Duration::ZERO; 12]
    }

    /// Once per VBlank: print the split of the last `every` VBlanks when the period is full.
    ///
    /// Emulation thread wall time = game (lifted code, outside SVCs) + thread wake +
    /// SVC, and SVC = HLE + render + write-back + screen decode + live hook, live hook =
    /// hand-over + pacing. Render is split further with the renderer's own stage times;
    /// "list rest" is command parsing, the GPU sink's end of list (encode, submit, reading
    /// back targets for textures) and anything else inside a command list.
    pub(super) fn profile_vblank(&mut self) {
        let vblank = self.vblanks;
        let Some(p) = &self.profile else { return };
        if vblank < p.from_vblank + p.every {
            return;
        }
        let now = profile_now();
        let stages = self.stage_totals();
        let Some(p) = &mut self.profile else { return };
        let (wall, probes) = now;
        let n = (vblank - p.from_vblank) as f64;
        let ms = |c: Cat| probes.ms_since(&p.probes, c);
        let st = |i: usize| (stages[i] - p.stages[i]).as_secs_f64() * 1e3;
        let wall_ms = (wall - p.at).as_secs_f64() * 1e3;
        let (svc, render, sync, decode, hook, pacing, wake) =
            (ms(Cat::Svc), ms(Cat::Render), ms(Cat::Sync), ms(Cat::ScreenDecode), ms(Cat::LiveHook), ms(Cat::Pacing), ms(Cat::ThreadWake));
        let game = wall_ms - svc - wake;
        let hle = svc - render - sync - decode - hook;
        let (vertex, geometry, raster, shade, gpu_wait, vertex_load) = (st(0), st(1), st(2), st(3), st(4), st(5));
        let list_rest = render - vertex - geometry - raster;
        let present = ms(Cat::Present);
        let presents = probes.count_since(&p.probes, Cat::Present);
        let per = |x: f64| x / n;
        let top: Vec<String> = probes
            .top_svcs(&p.probes, 5)
            .iter()
            .map(|&(imm, t, c)| format!("0x{imm:02X} {:.2} ms x{:.1}", t / n, c as f64 / n))
            .collect();
        let ipc: Vec<String> = take_top_ipc(6).iter().map(|(k, t, c)| format!("{k} {:.2} ms x{:.1}", t / n, *c as f64 / n)).collect();
        eprintln!(
            "profile VBlank {}-{}: HLE detail per VBlank: DSP audio frames {:.2} ms x{:.1}; SVCs by time (inclusive): {}; IPC by time (inclusive): {}",
            p.from_vblank,
            vblank,
            ms(Cat::Dsp) / n,
            probes.count_since(&p.probes, Cat::Dsp) as f64 / n,
            top.join(", "),
            ipc.join(", ")
        );
        eprintln!(
            "profile VBlank {}-{}: {:.2} ms/VBlank wall = game {:.2} + HLE {:.2} + thread wake {:.2} ({:.1}/VBlank) + render {:.2} [vertex {:.2} (load {:.2}), GS {:.2}, setup {:.2} (batch open {:.2}), batches {:.2}, list rest {:.2}] + GX write-back {:.2} + screen decode {:.2} + hand-over {:.2} + pacing {:.2}; GPU wait {:.2} (inside render/write-back); SVCs {:.0}/VBlank; window thread: present {:.2} ms x {} frames",
            p.from_vblank,
            vblank,
            per(wall_ms),
            per(game),
            per(hle),
            per(wake),
            probes.count_since(&p.probes, Cat::ThreadWake) as f64 / n,
            per(render),
            per(vertex),
            per(vertex_load),
            per(geometry),
            per(raster - shade),
            per(st(8)),
            per(shade),
            per(list_rest),
            per(sync),
            per(decode),
            per(hook - pacing),
            per(pacing),
            per(gpu_wait),
            probes.count_since(&p.probes, Cat::Svc) as f64 / n,
            if presents > 0 { present / presents as f64 } else { 0.0 },
            presents,
        );
        eprintln!(
            "profile VBlank {}-{}: command traversal {:.2} ms/VBlank (including register work), list finish {:.2} ms/VBlank; batch open: targets {:.2}, write-back for textures {:.2}, texture lookup {:.2} ms/VBlank",
            p.from_vblank, vblank, per(st(6)), per(st(7)), per(st(9)), per(st(10)), per(st(11)),
        );
        #[cfg(feature = "pica-sw")]
        if let Some(sink) = &self.pica.sink {
            let stats = sink.stats();
            let counters: Vec<_> = stats.counters.iter()
                .filter(|(name, _)| matches!(*name,
                    "surface uploads" | "texture uploads" | "surface check + upload ms"
                    | "pipeline creation ms" | "pipeline cache bytes loaded" | "pipelines"
                    | "GPU submission us" | "GPU draw encoding us" | "texture read-back us" | "pipeline cache save us"
                ))
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            eprintln!("profile VBlank {}-{}: GPU cumulative: {}", p.from_vblank, vblank, counters.join(", "));
        }
        p.from_vblank = vblank;
        p.at = wall;
        p.probes = probes;
        p.stages = stages;
    }
}

fn profile_now() -> (Instant, Snapshot) {
    (Instant::now(), Snapshot::now())
}
