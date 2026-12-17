//! `softbuffer 0.4` surface presentation wrapper for X11/Win32/raw window handles.

use std::num::NonZeroU32;
use std::sync::Arc;

use lexigame_types::{LexiGameError, Result};
use raw_window_handle::{HasDisplayHandle, HasWindowHandle};

use crate::pixel::{rgba8_to_softbuffer_u32, validate_rgba_or_bgra_len};

/// Wraps a `softbuffer::Surface` and presents `RGBA8` framebuffers safely.
pub struct SoftbufferSurface<D: HasDisplayHandle + 'static, W: HasWindowHandle + 'static> {
    _context: softbuffer::Context<Arc<D>>,
    surface: softbuffer::Surface<Arc<D>, W>,
    size: (u32, u32),
}

impl<D: HasDisplayHandle + 'static, W: HasWindowHandle + 'static> SoftbufferSurface<D, W> {
    /// Creates a new `softbuffer` context and surface for the given display/window pair.
    pub fn new(display: Arc<D>, window: W) -> Result<Self> {
        let context = softbuffer::Context::new(display.clone()).map_err(|e| {
            LexiGameError::OsPlatform(format!("softbuffer context init failed: {e}"))
        })?;
        let surface = softbuffer::Surface::new(&context, window).map_err(|e| {
            LexiGameError::OsPlatform(format!("softbuffer surface init failed: {e}"))
        })?;
        Ok(Self {
            _context: context,
            surface,
            size: (0, 0),
        })
    }

    /// Presents tightly packed `RGBA8` pixels of size `width x height`.
    pub fn present_rgba(&mut self, width: u32, height: u32, rgba_bytes: &[u8]) -> Result<()> {
        validate_rgba_or_bgra_len(width, height, rgba_bytes)?;
        let Some(nw) = NonZeroU32::new(width) else {
            return Ok(());
        };
        let Some(nh) = NonZeroU32::new(height) else {
            return Ok(());
        };

        if self.size != (width, height) {
            self.surface.resize(nw, nh).map_err(|e| {
                LexiGameError::OsPlatform(format!(
                    "softbuffer resize({width}x{height}) failed: {e}"
                ))
            })?;
            self.size = (width, height);
        }

        let mut buffer = self
            .surface
            .buffer_mut()
            .map_err(|e| LexiGameError::OsPlatform(format!("softbuffer buffer_mut failed: {e}")))?;
        rgba8_to_softbuffer_u32(rgba_bytes, &mut buffer);
        buffer
            .present()
            .map_err(|e| LexiGameError::OsPlatform(format!("softbuffer present failed: {e}")))?;
        Ok(())
    }
}
