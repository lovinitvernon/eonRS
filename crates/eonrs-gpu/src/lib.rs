//! Start of a GPU renderer for the PICA200, on wgpu (Vulkan, DX12 or Metal).
//!
//! It reuses everything `eonrs-pica` decodes: command lists, registers, vertex loading,
//! the vertex and geometry shaders, primitive assembly, clipping and culling. What it
//! takes over is the costly part, shading fragments: `eonrs-pica` hands each triangle
//! batch to a [`eonrs_pica::raster::BatchSink`] as window-space vertices with the batch's
//! registers ([`eonrs_pica::raster::BatchView`]), and this crate draws them on the GPU.
//!
//! - [`convert`] (always built, unit-tested): batch registers to pipeline state (blending,
//!   depth test, write masks, alpha test) and window-space vertices to clip space.
//! - [`device`] (feature `wgpu`): the wgpu device, one pipeline per state, one colour and
//!   depth texture per PICA render target address, and read-back for comparison.
//!
//! Status: a start. Fragments get the vertex colour, modulated by texture unit 0 when it
//! is on; the six TEV stages, fragment lighting, stencil, logic ops and textures 1-2 are
//! not translated yet ([`convert::Unsupported`] lists what a batch used). Render targets
//! live on the GPU only: nothing is written back to guest memory, so the software
//! renderer stays the one the game sees. Wiring it into `--window` needs GPU-resident
//! targets synchronised with guest memory at display transfers and texture reads.

pub mod convert;
#[cfg(feature = "wgpu")]
pub mod device;
