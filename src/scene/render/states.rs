//! The settings of the graphics card for blending, depth and textures. There are only a few of each.

use crate::gpu::{Gpu, made};
use crate::scene::material::Blending;
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct3D11::*;
use windows::core::Result;

pub struct States {
    blending: RefCell<HashMap<(Blending, bool), ID3D11BlendState>>,
    culling: [ID3D11RasterizerState; 2],
    /// For what ignores the depth, for what only looks at it, and for what leaves its own.
    depth: [ID3D11DepthStencilState; 3],
    samplers: [ID3D11SamplerState; 4],
    comparison: ID3D11SamplerState,
}

impl States {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let device = &gpu.device;
        let culling = |mode| {
            // Wallpaper Engine lists the corners of what is in front counterclockwise.
            let description = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: mode,
                FrontCounterClockwise: true.into(),
                DepthClipEnable: true.into(),
                ScissorEnable: false.into(),
                ..Default::default()
            };
            made(|state| unsafe { device.CreateRasterizerState(&description, Some(state)) })
        };
        let depth = |test: bool, write: bool| {
            let description = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: test.into(),
                DepthWriteMask: if write { D3D11_DEPTH_WRITE_MASK_ALL } else { D3D11_DEPTH_WRITE_MASK_ZERO },
                // Closer things have more depth.
                DepthFunc: D3D11_COMPARISON_GREATER,
                ..Default::default()
            };
            made(|state| unsafe { device.CreateDepthStencilState(&description, Some(state)) })
        };
        let sampler = |filter, address, comparison| {
            let description = D3D11_SAMPLER_DESC {
                Filter: filter,
                AddressU: address,
                AddressV: address,
                AddressW: address,
                MaxAnisotropy: 1,
                ComparisonFunc: comparison,
                MaxLOD: D3D11_FLOAT32_MAX,
                ..Default::default()
            };
            made(|state| unsafe { device.CreateSamplerState(&description, Some(state)) })
        };
        let plain = |filter, address| sampler(filter, address, D3D11_COMPARISON_NEVER);
        Ok(Self {
            blending: RefCell::default(),
            culling: [culling(D3D11_CULL_NONE)?, culling(D3D11_CULL_BACK)?],
            depth: [depth(false, false)?, depth(true, false)?, depth(true, true)?],
            samplers: [
                plain(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_WRAP)?,
                plain(D3D11_FILTER_MIN_MAG_MIP_LINEAR, D3D11_TEXTURE_ADDRESS_CLAMP)?,
                plain(D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_TEXTURE_ADDRESS_WRAP)?,
                plain(D3D11_FILTER_MIN_MAG_MIP_POINT, D3D11_TEXTURE_ADDRESS_CLAMP)?,
            ],
            comparison: sampler(
                D3D11_FILTER_COMPARISON_MIN_MAG_MIP_LINEAR,
                D3D11_TEXTURE_ADDRESS_CLAMP,
                D3D11_COMPARISON_GREATER_EQUAL,
            )?,
        })
    }

    /// `color` is false for things that only leave their depth.
    pub fn blending(&self, gpu: &Gpu, mode: Blending, color: bool) -> Result<ID3D11BlendState> {
        if let Some(state) = self.blending.borrow().get(&(mode, color)) {
            return Ok(state.clone());
        }
        let description = describe(mode, color);
        let state = made(|state| unsafe { gpu.device.CreateBlendState(&description, Some(state)) })?;
        self.blending.borrow_mut().insert((mode, color), state.clone());
        Ok(state)
    }

    pub fn culling(&self, cull: bool) -> &ID3D11RasterizerState {
        &self.culling[usize::from(cull)]
    }

    /// What does not look at the depth does not leave its own either.
    pub fn depth(&self, test: bool, write: bool) -> &ID3D11DepthStencilState {
        &self.depth[usize::from(test) + usize::from(test && write)]
    }

    pub fn sampler(&self, unfiltered: bool, clamped: bool) -> &ID3D11SamplerState {
        &self.samplers[2 * usize::from(unfiltered) + usize::from(clamped)]
    }

    /// For shadows, which compare depths instead of reading them.
    pub fn comparison(&self) -> &ID3D11SamplerState {
        &self.comparison
    }
}

fn describe(mode: Blending, color: bool) -> D3D11_BLEND_DESC {
    const ONE: D3D11_BLEND = D3D11_BLEND_ONE;
    const ALPHA: D3D11_BLEND = D3D11_BLEND_SRC_ALPHA;
    const REST: D3D11_BLEND = D3D11_BLEND_INV_SRC_ALPHA;
    // What the new color and the old color are multiplied with.
    let (new, old, operation) = match mode {
        Blending::Normal | Blending::AlphaToCoverage => (ONE, D3D11_BLEND_ZERO, D3D11_BLEND_OP_ADD),
        Blending::Translucent => (ALPHA, REST, D3D11_BLEND_OP_ADD),
        Blending::Additive => (ALPHA, ONE, D3D11_BLEND_OP_ADD),
        Blending::Screen => (ONE, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_OP_ADD),
        Blending::Multiply => (D3D11_BLEND_DEST_COLOR, REST, D3D11_BLEND_OP_ADD),
        Blending::Subtractive => (ALPHA, ONE, D3D11_BLEND_OP_REV_SUBTRACT),
        Blending::Exclusion => (D3D11_BLEND_INV_DEST_COLOR, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_OP_ADD),
        Blending::Lighten => (ONE, ONE, D3D11_BLEND_OP_MAX),
        Blending::Darken => (ONE, ONE, D3D11_BLEND_OP_MIN),
        Blending::Modulate2x => (D3D11_BLEND_DEST_COLOR, D3D11_BLEND_SRC_COLOR, D3D11_BLEND_OP_ADD),
        Blending::NegativeTint => (D3D11_BLEND_INV_DEST_COLOR, REST, D3D11_BLEND_OP_ADD),
        Blending::InverseMultiply => (D3D11_BLEND_ZERO, D3D11_BLEND_INV_SRC_COLOR, D3D11_BLEND_OP_ADD),
        Blending::ModulatedAdditive => (D3D11_BLEND_DEST_COLOR, ONE, D3D11_BLEND_OP_ADD),
    };
    // Only drawing something opaque or see-through may change how much of the background shows. Everything else
    // changes the color of what is there.
    let (new_alpha, old_alpha) = match mode {
        Blending::Normal | Blending::AlphaToCoverage => (ONE, D3D11_BLEND_ZERO),
        Blending::Translucent => (ONE, REST),
        _ => (D3D11_BLEND_ZERO, ONE),
    };
    let mut description =
        D3D11_BLEND_DESC { AlphaToCoverageEnable: (mode == Blending::AlphaToCoverage).into(), ..Default::default() };
    description.RenderTarget[0] = D3D11_RENDER_TARGET_BLEND_DESC {
        BlendEnable: (!matches!(mode, Blending::Normal | Blending::AlphaToCoverage)).into(),
        SrcBlend: new,
        DestBlend: old,
        BlendOp: operation,
        SrcBlendAlpha: new_alpha,
        DestBlendAlpha: old_alpha,
        BlendOpAlpha: D3D11_BLEND_OP_ADD,
        RenderTargetWriteMask: if color { D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8 } else { 0 },
    };
    description
}
