//! What the scene is drawn to.

use super::layer::Scope;
use super::pass::{Bound, Painter};
use super::pool::Lent;
use crate::Result;
use crate::gpu::Surface;
use std::rc::Rc;
use windows::Win32::Graphics::Direct3D11::{D3D11_CLEAR_DEPTH, ID3D11DepthStencilView};

pub struct Canvas {
    pub surface: Surface,
    pub depth: Option<ID3D11DepthStencilView>,
    /// Copies of the canvas, for layers that need to see what is behind them while they are drawn to it. The second
    /// one has all smaller sizes too.
    copies: [Option<Rc<Lent>>; 2],
}

impl Canvas {
    pub fn new(surface: Surface, depth: Option<ID3D11DepthStencilView>) -> Self {
        Self { surface, depth, copies: [None, None] }
    }

    /// Gets ready for drawing to the canvas.
    pub fn begin(&mut self, painter: &Painter) {
        painter.draw_to(&self.surface, self.depth.as_ref());
        self.copies = [None, None];
    }

    pub fn clear(&mut self, painter: &Painter, [red, green, blue]: [f32; 3]) {
        self.begin(painter);
        unsafe { painter.gpu.context.ClearRenderTargetView(&self.surface.target, &[red, green, blue, 1.0]) };
        self.clear_depth(painter);
    }

    pub fn clear_depth(&self, painter: &Painter) {
        if let Some(depth) = &self.depth {
            unsafe { painter.gpu.context.ClearDepthStencilView(depth, D3D11_CLEAR_DEPTH.0, 1.0, 0) };
        }
    }

    /// What has been drawn so far. `while_drawing` is for a pass that draws to the canvas at the same time.
    pub fn behind(&mut self, scope: &Scope, mipmapped: bool, while_drawing: bool) -> Result<Bound> {
        if !mipmapped && !while_drawing {
            return Ok(Bound::surface(&self.surface));
        }
        let copy = &mut self.copies[usize::from(mipmapped)];
        if copy.is_none() {
            let Surface { width, height, format, .. } = self.surface;
            let surface = scope.pool.take([width, height], format, mipmapped)?;
            let context = &scope.painter.gpu.context;
            unsafe {
                context.CopySubresourceRegion(&surface.texture, 0, 0, 0, 0, &self.surface.texture, 0, None);
                if mipmapped {
                    context.GenerateMips(&surface.view);
                }
            }
            *copy = Some(surface);
        }
        Ok(Bound::surface(copy.as_ref().expect("it has just been made")))
    }
}
