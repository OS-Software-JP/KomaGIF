//! Sequential GIF composition. The canvas remains in display state between calls.

use crate::format::read::Image;
use crate::limits::filled;
use crate::{Error, ErrorKind, Result};

#[derive(Clone, Copy)]
pub(crate) struct Rect {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

impl Rect {
    pub(crate) fn clip(image: &Image, width: u16, height: u16) -> Self {
        // Clip before adding the extent so an edge near 65535 cannot wrap.
        Self {
            x: usize::from(image.left.min(width)),
            y: usize::from(image.top.min(height)),
            width: usize::from(image.width.min(width.saturating_sub(image.left))),
            height: usize::from(image.height.min(height.saturating_sub(image.top))),
        }
    }

    pub(crate) fn pixels(self) -> usize {
        self.width * self.height
    }
}

pub(crate) struct Canvas {
    width: u16,
    height: u16,
    pub(crate) rgba: Vec<u8>,
    saved: Vec<u8>,
    previous: Option<(u8, Rect)>,
}

impl Canvas {
    // The preflight pass has checked both buffer lengths and their combined budget.
    pub(crate) fn new(width: u16, height: u16, saved_bytes: usize) -> Result<Self> {
        Ok(Self {
            width,
            height,
            rgba: filled(usize::from(width) * usize::from(height) * 4, 0)?,
            saved: filled(saved_bytes, 0)?,
            previous: None,
        })
    }

    fn prepare(&mut self, image: &Image) {
        let stride = usize::from(self.width) * 4;
        if let Some((method @ (2 | 3), rect)) = self.previous {
            let bytes = rect.width * 4;
            for row in 0..rect.height {
                let start = (rect.y + row) * stride + rect.x * 4;
                let target = &mut self.rgba[start..start + bytes];
                if method == 2 {
                    target.fill(0);
                } else {
                    target.copy_from_slice(&self.saved[row * bytes..(row + 1) * bytes]);
                }
            }
        }

        let rect = Rect::clip(image, self.width, self.height);
        if image.control.disposal == 3 {
            let bytes = rect.width * 4;
            for row in 0..rect.height {
                let start = (rect.y + row) * stride + rect.x * 4;
                self.saved[row * bytes..(row + 1) * bytes]
                    .copy_from_slice(&self.rgba[start..start + bytes]);
            }
        }
        self.previous = Some((image.control.disposal, rect));
    }

    /// Accept indices in compressed order. Clipping never changes which source
    /// row is decoded next or how many indices the LZW stream must provide.
    pub(crate) fn painter<'a>(
        &'a mut self,
        image: &'a Image,
        palette: &'a [u8],
    ) -> impl FnMut(u8, usize) -> Result<()> + 'a {
        self.prepare(image);
        let left = usize::from(image.left);
        let top = usize::from(image.top);
        let right = left + usize::from(image.width);
        let height = usize::from(image.height);
        let mut x = left;
        let mut row = 0;
        let mut pass = 0;
        let interlaced = image.interlaced();

        move |color, offset| {
            let y = top + row;
            if Some(color) != image.control.transparent {
                let src = usize::from(color) * 3;
                let rgb = palette
                    .get(src..src + 3)
                    .ok_or_else(|| Error::at(ErrorKind::InvalidData, offset))?;
                if x < usize::from(self.width) && y < usize::from(self.height) {
                    let dst = (y * usize::from(self.width) + x) * 4;
                    self.rgba[dst..dst + 3].copy_from_slice(rgb);
                    self.rgba[dst + 3] = 255;
                }
            }
            x += 1;
            if x == right {
                x = left;
                if interlaced {
                    const START: [usize; 4] = [0, 4, 2, 1];
                    const STEP: [usize; 4] = [8, 8, 4, 2];
                    row += STEP[pass];
                    while row >= height && pass < 3 {
                        pass += 1;
                        row = START[pass];
                    }
                } else {
                    row += 1;
                }
            }
            Ok(())
        }
    }
}
