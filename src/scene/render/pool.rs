//! Pictures that are only needed for a moment. Layers take one after the other, so they can share a few of them.

use crate::Result;
use crate::gpu::{Gpu, Surface};
use std::cell::{Cell, RefCell};
use std::ops::Deref;
use std::rc::{Rc, Weak};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// The number of frames after which a picture that nobody took is thrown away.
const PATIENCE: u64 = 120;

pub struct Pool {
    gpu: Gpu,
    free: RefCell<Vec<(Surface, u64)>>,
    frame: Cell<u64>,
    this: Weak<Self>,
}

/// A surface that goes back to the pool when nobody uses it anymore.
pub struct Lent {
    surface: Surface,
    pool: Weak<Pool>,
}

impl Pool {
    pub fn new(gpu: &Gpu) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            gpu: gpu.clone(),
            free: RefCell::default(),
            frame: Cell::new(0),
            this: this.clone(),
        })
    }

    /// Hands out a surface with whatever was drawn to it before.
    pub fn take(&self, [width, height]: [u32; 2], format: DXGI_FORMAT, mipmapped: bool) -> Result<Rc<Lent>> {
        let (width, height) = (width.max(1), height.max(1));
        let fits = |surface: &Surface| {
            (surface.width, surface.height, surface.format) == (width, height, format)
                && (surface.mips > 1) == (mipmapped && width.max(height) > 1)
        };
        let mut free = self.free.borrow_mut();
        let surface = match free.iter().position(|(surface, _)| fits(surface)) {
            Some(index) => free.swap_remove(index).0,
            None => self
                .gpu
                .surface(width, height, format, mipmapped)
                .map_err(|error| format!("there is no room for a picture of {width} x {height}: {error}"))?,
        };
        Ok(Rc::new(Lent { surface, pool: self.this.clone() }))
    }

    /// Ends a frame, and throws away what has not been used for a while.
    pub fn end_frame(&self) {
        let frame = self.frame.get() + 1;
        self.frame.set(frame);
        self.free.borrow_mut().retain(|&(_, since)| frame - since < PATIENCE);
    }

    /// Throws away everything that is not in use.
    pub fn clear(&self) {
        self.free.borrow_mut().clear();
    }
}

impl Deref for Lent {
    type Target = Surface;

    fn deref(&self) -> &Surface {
        &self.surface
    }
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Some(pool) = self.pool.upgrade() {
            pool.free.borrow_mut().push((self.surface.clone(), pool.frame.get()));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

    #[test]
    fn shares() {
        let pool = Pool::new(&Gpu::new().unwrap());
        let take = |size| pool.take(size, DXGI_FORMAT_R8G8B8A8_UNORM, false).unwrap();
        let first = take([8, 4]);
        let second = take([8, 4]);
        assert!(first.texture != second.texture);
        let texture = first.texture.clone();
        drop(first);
        assert!(take([4, 8]).texture != texture);
        assert!(take([8, 4]).texture == texture);
        for _ in 0..PATIENCE {
            pool.end_frame();
        }
        assert!(pool.free.borrow().is_empty());
    }
}
