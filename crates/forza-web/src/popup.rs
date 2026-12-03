//! The popup layer of an offscreen page (the list of a `<select>`, a `<datalist>`, ...).
//!
//! In windowless mode CEF does not put such a widget into the view's picture: it calls
//! `on_popup_show` / `on_popup_size` and then paints it with its own buffer (`PET_POPUP`). The
//! helper publishes one picture, so it lays the popup over the page itself. [`Popup`] keeps what
//! that needs and nothing more; while no popup is open it holds nothing and the view's buffer goes
//! to the shared memory untouched (no copy, so the overlay's frame path costs the same as before).
//! [`blit_over`] is the pure part (clip, alpha), tested here.

/// A popup's top left in the view, in CSS px (what `on_popup_size` reports).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct CssPos {
    pub x: i32,
    pub y: i32,
}

/// A BGRA picture borrowed from the popup state: pixels, width, height (device px).
pub type Picture<'a> = (&'a [u8], usize, usize);

#[derive(Default)]
pub struct Popup {
    /// Between `on_popup_show(true)` and `on_popup_show(false)`.
    pub shown: bool,
    /// Where the popup's top left is, CSS px.
    pos: CssPos,
    /// The newest popup paint (BGRA premultiplied) and its size in device px; empty until painted.
    buf: Vec<u8>,
    bw: usize,
    bh: usize,
    /// The page without the popup: the picture that was up when the popup opened, then each view
    /// paint. The popup is laid over a copy of it, so the next paint starts from a clean page.
    clean: Vec<u8>,
    cw: usize,
    ch: usize,
    /// The composite (reused, so a popup that repaints on every mouse move allocates once).
    out: Vec<u8>,
}

impl Popup {
    /// The popup opens. `clean` is the picture published so far (a page without a popup), if any.
    pub fn open(&mut self, clean: Option<Picture>) {
        self.shown = true;
        self.buf.clear();
        self.bw = 0;
        self.bh = 0;
        self.set_clean(clean);
    }

    /// The popup closes and its memory is given back. Returns the clean page, which the caller
    /// publishes at once so the list is gone without waiting for the page's next paint.
    pub fn close(&mut self) -> Option<Picture<'_>> {
        self.shown = false;
        self.buf = Vec::new();
        self.out = Vec::new();
        self.bw = 0;
        self.bh = 0;
        (self.cw > 0).then_some((&self.clean[..], self.cw, self.ch))
    }

    pub fn set_pos(&mut self, pos: CssPos) {
        self.pos = pos;
    }

    /// The page without the popup (a view paint while the popup is open). `None` forgets it.
    pub fn set_clean(&mut self, clean: Option<Picture>) {
        match clean {
            Some((px, w, h)) if w > 0 && h > 0 && px.len() >= w * h * 4 => {
                self.clean.clear();
                self.clean.extend_from_slice(&px[..w * h * 4]);
                self.cw = w;
                self.ch = h;
            }
            _ => {
                self.cw = 0;
                self.ch = 0;
            }
        }
    }

    /// A popup paint: keep the buffer (`w` x `h` device px).
    pub fn set_buffer(&mut self, px: &[u8], w: usize, h: usize) {
        if w == 0 || h == 0 || px.len() < w * h * 4 {
            return;
        }
        self.buf.clear();
        self.buf.extend_from_slice(&px[..w * h * 4]);
        self.bw = w;
        self.bh = h;
    }

    /// The clean page with the popup laid over it (just the page while the popup has not painted).
    /// `scale` is the view's device scale: the popup's CSS px position becomes device px.
    pub fn composite(&mut self, scale: f32) -> Option<Picture<'_>> {
        if self.cw == 0 {
            return None;
        }
        self.out.clear();
        self.out.extend_from_slice(&self.clean);
        if self.bw > 0 {
            let dx = (self.pos.x as f32 * scale).round() as i32;
            let dy = (self.pos.y as f32 * scale).round() as i32;
            blit_over(&mut self.out, self.cw, self.ch, &self.buf, self.bw, self.bh, dx, dy);
        }
        Some((&self.out[..], self.cw, self.ch))
    }
}

/// Lay `src` (BGRA premultiplied, `sw` x `sh`) over `dst` (`dw` x `dh`) with its top left at
/// (`dx`, `dy`), source-over. The part outside `dst` is cut off; nothing is read or written out of
/// bounds, whatever the position or sizes.
#[allow(clippy::too_many_arguments)]
pub fn blit_over(dst: &mut [u8], dw: usize, dh: usize, src: &[u8], sw: usize, sh: usize, dx: i32, dy: i32) {
    if dst.len() < dw * dh * 4 || src.len() < sw * sh * 4 {
        return;
    }
    // The visible part of the source, in source coordinates.
    let (dx, dy) = (dx as i64, dy as i64);
    let x0 = (-dx).max(0);
    let y0 = (-dy).max(0);
    let x1 = (sw as i64).min(dw as i64 - dx);
    let y1 = (sh as i64).min(dh as i64 - dy);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    for sy in y0..y1 {
        let ty = (sy + dy) as usize;
        let tx = (x0 + dx) as usize;
        let srow = sy as usize * sw;
        let s = &src[(srow + x0 as usize) * 4..(srow + x1 as usize) * 4];
        let d = &mut dst[(ty * dw + tx) * 4..][..s.len()];
        for (dp, sp) in d.chunks_exact_mut(4).zip(s.chunks_exact(4)) {
            let a = sp[3] as u32;
            if a == 255 {
                dp.copy_from_slice(sp);
            } else if a != 0 {
                for c in 0..4 {
                    dp[c] = (sp[c] as u32 + (dp[c] as u32 * (255 - a) + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, px: [u8; 4]) -> Vec<u8> {
        px.iter().copied().cycle().take(w * h * 4).collect()
    }

    fn at(buf: &[u8], w: usize, x: usize, y: usize) -> [u8; 4] {
        let i = (y * w + x) * 4;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    const BG: [u8; 4] = [10, 20, 30, 255];
    const FG: [u8; 4] = [200, 100, 50, 255];

    #[test]
    fn an_opaque_popup_replaces_its_pixels_only() {
        let mut d = solid(6, 4, BG);
        blit_over(&mut d, 6, 4, &solid(2, 2, FG), 2, 2, 3, 1);
        assert_eq!(at(&d, 6, 3, 1), FG);
        assert_eq!(at(&d, 6, 4, 2), FG);
        assert_eq!(at(&d, 6, 2, 1), BG);
        assert_eq!(at(&d, 6, 5, 1), BG);
        assert_eq!(at(&d, 6, 3, 3), BG);
    }

    #[test]
    fn a_popup_past_any_edge_is_clipped_without_touching_memory_outside() {
        for (dx, dy) in [(-1, -1), (5, 3), (4, -1), (-1, 3), (6, 0), (0, 4), (-9, 0), (0, -9), (100, 100), (i32::MIN, i32::MAX)] {
            let mut d = solid(6, 4, BG);
            blit_over(&mut d, 6, 4, &solid(3, 3, FG), 3, 3, dx, dy);
            assert_eq!(d.len(), 6 * 4 * 4);
        }
        let mut d = solid(6, 4, BG);
        blit_over(&mut d, 6, 4, &solid(3, 3, FG), 3, 3, -1, -1);
        assert_eq!(at(&d, 6, 0, 0), FG);
        assert_eq!(at(&d, 6, 1, 1), FG);
        assert_eq!(at(&d, 6, 2, 2), BG);
        let mut d = solid(6, 4, BG);
        blit_over(&mut d, 6, 4, &solid(3, 3, FG), 3, 3, 5, 3);
        assert_eq!(at(&d, 6, 5, 3), FG);
        assert_eq!(at(&d, 6, 4, 3), BG);
        assert_eq!(at(&d, 6, 5, 2), BG);
    }

    #[test]
    fn alpha_is_source_over_premultiplied() {
        let mut d = solid(1, 1, [100, 100, 100, 255]);
        blit_over(&mut d, 1, 1, &[50, 0, 0, 128], 1, 1, 0, 0); // half blue over grey
        assert_eq!(at(&d, 1, 0, 0), [50 + 50, 50, 50, 255]);
        let mut d = solid(1, 1, BG);
        blit_over(&mut d, 1, 1, &[1, 2, 3, 0], 1, 1, 0, 0); // fully transparent: nothing
        assert_eq!(at(&d, 1, 0, 0), BG);
    }

    #[test]
    fn a_short_buffer_is_ignored() {
        let mut d = solid(2, 2, BG);
        blit_over(&mut d, 2, 2, &[1, 2, 3], 2, 2, 0, 0);
        assert_eq!(d, solid(2, 2, BG));
    }

    #[test]
    fn the_popup_follows_the_device_scale_and_the_clean_page_stays_clean() {
        let page = solid(8, 8, BG);
        let mut p = Popup::default();
        p.open(Some((&page, 8, 8)));
        p.set_pos(CssPos { x: 2, y: 1 });
        // No paint yet: the page as it is.
        assert_eq!(p.composite(2.0).unwrap().0, &page[..]);
        p.set_buffer(&solid(2, 2, FG), 2, 2);
        let (px, w, _) = p.composite(2.0).unwrap();
        assert_eq!(at(px, w, 4, 2), FG); // (2, 1) CSS px at scale 2 is (4, 2)
        assert_eq!(at(px, w, 3, 2), BG);
        // A new view paint is the new clean page; the earlier composite left no trace in it.
        let page2 = solid(8, 8, [1, 1, 1, 255]);
        p.set_clean(Some((&page2, 8, 8)));
        let (px, w, _) = p.composite(2.0).unwrap();
        assert_eq!(at(px, w, 4, 2), FG);
        assert_eq!(at(px, w, 0, 0), [1, 1, 1, 255]);
        // Closing hands back the clean page.
        let (px, _, _) = p.close().unwrap();
        assert_eq!(at(px, 8, 4, 2), [1, 1, 1, 255]);
        assert!(!p.shown);
    }

    #[test]
    fn without_a_clean_page_nothing_is_composited() {
        let mut p = Popup::default();
        p.open(None);
        p.set_buffer(&solid(2, 2, FG), 2, 2);
        assert!(p.composite(1.0).is_none());
        assert!(p.close().is_none());
    }
}
