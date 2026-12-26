//! CPU-side RGBA framebuffer kept in sync with the remote desktop.

use crate::RemoteEvent;

/// Largest framebuffer we will allocate (8192x8192 would be 256 MiB).
pub const MAX_PIXELS: usize = 8_294_400;
const MAX_DIMENSION: u16 = 8192;

/// Whether a server may ask for a screen of this size. Sizes come from the
/// network, so check before allocating anything for them.
pub(crate) fn size_allowed(width: u16, height: u16) -> bool {
    (1..=MAX_DIMENSION).contains(&width)
        && (1..=MAX_DIMENSION).contains(&height)
        && usize::from(width) * usize::from(height) <= MAX_PIXELS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Default)]
pub struct Framebuffer {
    width: u16,
    height: u16,
    rgba: Vec<u8>,
}

impl std::fmt::Debug for Framebuffer {
    // Never print pixel data.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Framebuffer")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Framebuffer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn width(&self) -> u16 {
        self.width
    }

    pub fn height(&self) -> u16 {
        self.height
    }

    /// Tightly packed RGBA bytes, row-major.
    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }

    /// Applies an event. Returns the dirty rect when pixels changed (or the
    /// whole surface on resize). Invalid or out-of-bounds updates are ignored
    /// so a hostile server cannot make us panic or over-allocate.
    pub fn apply(&mut self, event: &RemoteEvent) -> Option<Rect> {
        match event {
            RemoteEvent::Resize { width, height } => self.resize(*width, *height),
            RemoteEvent::Frame { rect, rgba } => self.blit(*rect, rgba),
            RemoteEvent::Copy { dst, src } => self.copy(*dst, *src),
            _ => None,
        }
    }

    fn resize(&mut self, width: u16, height: u16) -> Option<Rect> {
        if !size_allowed(width, height) {
            return None;
        }
        let pixels = usize::from(width) * usize::from(height);
        // Servers re-announce an unchanged size; that must not blank the screen.
        if (self.width, self.height) != (width, height) {
            self.width = width;
            self.height = height;
            // Opaque black until the first update arrives.
            self.rgba = [0, 0, 0, 255].repeat(pixels);
        }
        Some(Rect {
            x: 0,
            y: 0,
            width,
            height,
        })
    }

    fn contains(&self, rect: Rect) -> bool {
        rect.width > 0
            && rect.height > 0
            && u32::from(rect.x) + u32::from(rect.width) <= u32::from(self.width)
            && u32::from(rect.y) + u32::from(rect.height) <= u32::from(self.height)
    }

    fn blit(&mut self, rect: Rect, rgba: &[u8]) -> Option<Rect> {
        let row = usize::from(rect.width) * 4;
        if !self.contains(rect) || rgba.len() != row * usize::from(rect.height) {
            return None;
        }
        for (dy, src_row) in rgba.chunks_exact(row).enumerate() {
            let start = self.offset(rect.x, rect.y + dy as u16);
            let dst_row = &mut self.rgba[start..start + row];
            dst_row.copy_from_slice(src_row);
            // Servers leave the alpha byte undefined; the surface is opaque.
            for px in dst_row.as_chunks_mut::<4>().0 {
                px[3] = 255;
            }
        }
        Some(rect)
    }

    fn copy(&mut self, dst: Rect, src: Rect) -> Option<Rect> {
        if dst.width != src.width
            || dst.height != src.height
            || !self.contains(dst)
            || !self.contains(src)
        {
            return None;
        }
        let row = usize::from(dst.width) * 4;
        // Copy through a scratch buffer so overlapping rects behave correctly.
        let mut scratch = Vec::with_capacity(row * usize::from(src.height));
        for dy in 0..src.height {
            let start = self.offset(src.x, src.y + dy);
            scratch.extend_from_slice(&self.rgba[start..start + row]);
        }
        for (dy, src_row) in scratch.chunks_exact(row).enumerate() {
            let start = self.offset(dst.x, dst.y + dy as u16);
            self.rgba[start..start + row].copy_from_slice(src_row);
        }
        Some(dst)
    }

    fn offset(&self, x: u16, y: u16) -> usize {
        (usize::from(y) * usize::from(self.width) + usize::from(x)) * 4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(fb: &Framebuffer, x: u16, y: u16) -> [u8; 4] {
        let i = fb.offset(x, y);
        fb.rgba[i..i + 4].try_into().unwrap()
    }

    fn sized(w: u16, h: u16) -> Framebuffer {
        let mut fb = Framebuffer::new();
        fb.apply(&RemoteEvent::Resize {
            width: w,
            height: h,
        });
        fb
    }

    #[test]
    fn announcing_the_same_size_again_keeps_the_pixels() {
        let mut fb = sized(2, 1);
        fb.apply(&RemoteEvent::Frame {
            rect: Rect {
                x: 0,
                y: 0,
                width: 2,
                height: 1,
            },
            rgba: vec![9, 8, 7, 0, 6, 5, 4, 0],
        });
        fb.apply(&RemoteEvent::Resize {
            width: 2,
            height: 1,
        });
        assert_eq!(px(&fb, 0, 0), [9, 8, 7, 255]);
        // A real size change still starts from black.
        fb.apply(&RemoteEvent::Resize {
            width: 3,
            height: 1,
        });
        assert_eq!(px(&fb, 0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn resize_allocates_opaque_black_and_reports_full_dirty_rect() {
        let mut fb = Framebuffer::new();
        let dirty = fb.apply(&RemoteEvent::Resize {
            width: 4,
            height: 3,
        });
        assert_eq!(
            dirty,
            Some(Rect {
                x: 0,
                y: 0,
                width: 4,
                height: 3
            })
        );
        assert_eq!(fb.rgba().len(), 4 * 3 * 4);
        assert_eq!(px(&fb, 3, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn resize_rejects_zero_and_oversized_surfaces() {
        let mut fb = Framebuffer::new();
        assert_eq!(
            fb.apply(&RemoteEvent::Resize {
                width: 0,
                height: 10
            }),
            None
        );
        assert_eq!(
            fb.apply(&RemoteEvent::Resize {
                width: 8192,
                height: 8192
            }),
            None
        );
        assert_eq!(fb.width(), 0);
    }

    #[test]
    fn frame_blits_at_offset_and_forces_alpha_opaque() {
        let mut fb = sized(4, 4);
        let rect = Rect {
            x: 1,
            y: 2,
            width: 2,
            height: 1,
        };
        let data = vec![10, 20, 30, 0, 40, 50, 60, 7];
        assert_eq!(
            fb.apply(&RemoteEvent::Frame { rect, rgba: data }),
            Some(rect)
        );
        assert_eq!(px(&fb, 1, 2), [10, 20, 30, 255]);
        assert_eq!(px(&fb, 2, 2), [40, 50, 60, 255]);
        assert_eq!(px(&fb, 0, 2), [0, 0, 0, 255]);
    }

    #[test]
    fn frame_with_wrong_length_or_out_of_bounds_is_ignored() {
        let mut fb = sized(2, 2);
        let rect = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        assert_eq!(
            fb.apply(&RemoteEvent::Frame {
                rect,
                rgba: vec![1; 8]
            }),
            None
        );
        let outside = Rect {
            x: 1,
            y: 1,
            width: 2,
            height: 2,
        };
        assert_eq!(
            fb.apply(&RemoteEvent::Frame {
                rect: outside,
                rgba: vec![1; 16]
            }),
            None
        );
        assert_eq!(px(&fb, 0, 0), [0, 0, 0, 255]);
    }

    #[test]
    fn copy_moves_pixels_and_handles_overlap() {
        let mut fb = sized(4, 1);
        let all = Rect {
            x: 0,
            y: 0,
            width: 4,
            height: 1,
        };
        fb.apply(&RemoteEvent::Frame {
            rect: all,
            rgba: vec![1, 0, 0, 255, 2, 0, 0, 255, 3, 0, 0, 255, 4, 0, 0, 255],
        });
        let src = Rect {
            x: 0,
            y: 0,
            width: 3,
            height: 1,
        };
        let dst = Rect {
            x: 1,
            y: 0,
            width: 3,
            height: 1,
        };
        assert_eq!(fb.apply(&RemoteEvent::Copy { dst, src }), Some(dst));
        let reds: Vec<u8> = (0..4).map(|x| px(&fb, x, 0)[0]).collect();
        assert_eq!(reds, vec![1, 1, 2, 3]);
    }

    #[test]
    fn copy_rejects_mismatched_or_out_of_bounds_rects() {
        let mut fb = sized(2, 2);
        let a = Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        };
        let b = Rect {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        };
        let oob = Rect {
            x: 2,
            y: 0,
            width: 1,
            height: 1,
        };
        assert_eq!(fb.apply(&RemoteEvent::Copy { dst: a, src: b }), None);
        assert_eq!(fb.apply(&RemoteEvent::Copy { dst: oob, src: a }), None);
    }

    #[test]
    fn debug_does_not_print_pixels() {
        let fb = sized(2, 2);
        assert!(!format!("{fb:?}").contains("rgba"));
    }
}
