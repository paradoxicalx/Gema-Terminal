//! Shape of the remote pointer, validated because it comes from the server.

use std::fmt;

/// Largest pointer accepted per side; real ones are 16 to 128 pixels.
const MAX_SIDE: u16 = 256;

/// A pointer image (tightly packed RGBA) and the pixel in it that points.
#[derive(Clone, PartialEq, Eq)]
pub struct CursorShape {
    size: (u16, u16),
    hotspot: (u16, u16),
    rgba: Vec<u8>,
}

impl CursorShape {
    /// `None` when there is nothing to draw: empty, fully transparent, larger
    /// than any real pointer, or not matching its own size.
    pub fn new(size: (u16, u16), hotspot: (u16, u16), rgba: Vec<u8>) -> Option<Self> {
        let (width, height) = size;
        let usable = (1..=MAX_SIDE).contains(&width)
            && (1..=MAX_SIDE).contains(&height)
            && rgba.len() == usize::from(width) * usize::from(height) * 4
            && rgba.iter().skip(3).step_by(4).any(|alpha| *alpha != 0);
        usable.then(|| Self {
            size,
            hotspot: (hotspot.0.min(width - 1), hotspot.1.min(height - 1)),
            rgba,
        })
    }

    pub fn width(&self) -> u16 {
        self.size.0
    }

    pub fn height(&self) -> u16 {
        self.size.1
    }

    pub fn hotspot(&self) -> (u16, u16) {
        self.hotspot
    }

    pub fn rgba(&self) -> &[u8] {
        &self.rgba
    }
}

impl fmt::Debug for CursorShape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CursorShape")
            .field("size", &self.size)
            .field("hotspot", &self.hotspot)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unusable_shapes_are_rejected_and_the_hotspot_stays_inside() {
        let opaque = |n: usize| vec![255u8; n * 4];
        assert!(CursorShape::new((0, 0), (0, 0), Vec::new()).is_none());
        assert!(CursorShape::new((2, 2), (0, 0), opaque(3)).is_none());
        assert!(CursorShape::new((2, 2), (0, 0), vec![0; 16]).is_none());
        assert!(CursorShape::new((257, 1), (0, 0), opaque(257)).is_none());
        let shape = CursorShape::new((2, 2), (60_000, 1), opaque(4)).unwrap();
        assert_eq!(shape.hotspot(), (1, 1));
    }
}
