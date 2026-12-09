//! The geometry shader input stage: how vertex shader outputs reach the geometry shader
//! and when it runs.
//!
//! With the geometry shader in use (`GEOSTAGE_CONFIG` bits 0-1 = 2), the second shader
//! unit runs the program uploaded through the 0x280-0x2AD block. Each vertex shader
//! output vertex is reduced to its enabled output registers, in register order
//! (`VSH_OUTMAP_TOTAL1` + 1 of them), and handed to this stage. Depending on the mode in
//! `GSH_MISC0` ([`GsMode`]) the attributes go to the GS input registers through its
//! permutation (point mode) or to its float uniforms (fixed and variable modes), and the
//! stage says when the GS should run. What the GS emits goes on to primitive assembly.
//!
//! Register meanings are from GBATEK; the mode split and the variable-mode count index
//! follow the Citra/Azahar convention (re-implemented, not copied).

use crate::regs::{GsConfig, GsMode};
use crate::shader::{Emitter, ShaderUnit, Vec4};

/// Input stage state for one draw (or one run of immediate-mode vertices).
#[derive(Default)]
pub struct GsInput {
    config: Option<GsConfig>,
    /// Point mode: attributes collected for the next run.
    attrs: Vec<Vec4>,
    /// Fixed and variable modes: next float uniform to fill.
    uniform: usize,
    /// Variable mode: vertices left in the current batch.
    remaining: u32,
    /// Variable mode: the next index is a batch's vertex count, not a vertex.
    need_index: bool,
    /// The output vertex buffer; it persists across the runs of one draw.
    pub emitter: Emitter,
}

impl GsInput {
    /// Start a draw with `config` (`None` for an undocumented mode, which feeds nothing).
    pub fn reset(&mut self, config: Option<GsConfig>) {
        self.config = config;
        self.attrs.clear();
        self.uniform = config.map_or(0, |c| if c.mode == GsMode::Fixed { c.start_index } else { 1 });
        self.remaining = 0;
        self.need_index = matches!(config, Some(GsConfig { mode: GsMode::Variable, .. }));
        self.emitter = Emitter::default();
    }

    /// Variable mode waits for a batch's count; only an indexed draw supplies it.
    pub fn needs_index(&self) -> bool {
        self.need_index
    }

    /// Variable mode: `value` is the number of extra vertices in the next batch. c0 gets
    /// the count, the vertices go to c1 onward.
    pub fn submit_index(&mut self, gs: &mut ShaderUnit, value: u32) {
        let Some(config) = self.config else { return };
        gs.floats[0] = [value as f32; 4];
        self.uniform = 1;
        self.remaining = value + config.main_vertices;
        self.need_index = false;
    }

    /// Feed one vertex's outputs. Returns the GS input registers when the GS should run.
    pub fn submit_vertex(&mut self, gs: &mut ShaderUnit, attrs: &[Vec4]) -> Option<[Vec4; 16]> {
        let config = self.config?;
        match config.mode {
            GsMode::Point => {
                self.attrs.extend_from_slice(attrs);
                let need = gs.input_count();
                if self.attrs.len() < need {
                    return None;
                }
                let mut input = [[0.0, 0.0, 0.0, 1.0]; 16];
                for (a, value) in self.attrs.iter().enumerate().take(need) {
                    input[gs.input_register(a)] = *value;
                }
                self.attrs.clear();
                Some(input)
            }
            GsMode::Fixed => {
                self.store(gs, attrs, config.stride);
                let end = config.start_index + config.stride * config.fixed_vertices;
                if self.uniform < end {
                    return None;
                }
                self.uniform = config.start_index;
                Some([[0.0, 0.0, 0.0, 1.0]; 16])
            }
            GsMode::Variable => {
                if self.need_index {
                    // A draw that never supplied a count (DRAWARRAYS): nothing to run.
                    return None;
                }
                self.store(gs, attrs, attrs.len());
                self.remaining = self.remaining.saturating_sub(1);
                if self.remaining > 0 {
                    return None;
                }
                self.need_index = true;
                Some([[0.0, 0.0, 0.0, 1.0]; 16])
            }
        }
    }

    /// Write `attrs` into float uniforms from the cursor, then advance it by `stride`.
    fn store(&mut self, gs: &mut ShaderUnit, attrs: &[Vec4], stride: usize) {
        for (i, value) in attrs.iter().take(stride).enumerate() {
            if let Some(slot) = gs.floats.get_mut(self.uniform + i) {
                *slot = *value;
            }
        }
        self.uniform += stride;
    }
}

/// The enabled output registers of a vertex shader run, in register order, at most
/// `count` of them: the attributes the geometry shader receives.
pub fn compact_outputs(out: &[Vec4; 16], mask: u16, count: usize) -> Vec<Vec4> {
    (0..16).filter(|r| mask >> r & 1 != 0).take(count).map(|r| out[r]).collect()
}
