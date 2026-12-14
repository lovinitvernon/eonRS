//! A GPU renderer for the PICA200, on wgpu (Vulkan, DX12 or Metal).
//!
//! It reuses everything `eonrs-pica` decodes: command lists, registers, vertex loading,
//! the vertex and geometry shaders, primitive assembly, clipping and culling, texture
//! decoding. What it takes over is the costly part, shading fragments: `eonrs-pica` hands
//! each triangle batch to a [`eonrs_pica::raster::BatchSink`] as window-space vertices with
//! the batch's registers, textures and lighting setup ([`eonrs_pica::raster::BatchView`]),
//! and this crate draws them on the GPU in place of the software renderer.
//!
//! - [`convert`] (always built, unit-tested): batch registers to pipeline state (blending,
//!   depth and stencil tests, write masks), the fragment uniform block, GPU vertices, and
//!   a WGSL fragment shader generated per TEV combiner setup (textures 0-2, fragment
//!   lighting, the six stages on 8-bit integers, alpha test, scissor).
//! - [`formats`] (always built): PICA render-target formats and 8x8 Morton tiling to and
//!   from the GPU's linear RGBA8 / integer depth + stencil.
//! - [`device`] (feature `wgpu`): the wgpu device, pipelines, and GPU-resident render
//!   targets kept in step with guest memory (uploaded when memory changed under them,
//!   written back when the guest needs the pixels).
//!
//! Not translated (counted per batch in [`convert::Unsupported`] and reported): logic ops
//! other than copy, a blend that needs both constant colour and constant alpha, stencil
//! without a GPU stencil format, more than 8 lights. What `eonrs-pica` itself lacks
//! (fog/gas, procedural and cube/shadow textures, lighting shadows) it counts as before.

pub mod convert;
#[cfg(feature = "wgpu")]
pub mod device;
pub mod formats;
