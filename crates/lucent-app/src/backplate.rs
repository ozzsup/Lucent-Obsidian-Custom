//! Collect a single background plate before the popup becomes visible. This
//! preserves window capture in remote sessions without sampling our own pixels.
//! No desktop buffers are written to disk or shared with the event bus.
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Gdi::*;

pub struct Plate {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}
impl Plate {
    pub fn lum(&self) -> f32 {
        crate::pill_luminance(&self.pixels, self.width, [0, 0, self.width, self.height]).0
    }

    pub fn read(rect: RECT) -> Option<Self> {
        let w = rect.right.checked_sub(rect.left)?;
        let h = rect.bottom.checked_sub(rect.top)?;
        if w < 2 || h < 2 || w > 4096 || h > 4096 || w * h > 4_194_304 {
            return None;
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        // Top-down 32-bit DIB, no intermediate desktop-sized bitmap.
        unsafe {
            let display = GetDC(None);
            if display.is_invalid() {
                return None;
            }
            let dc = CreateCompatibleDC(Some(display));
            if dc.is_invalid() {
                ReleaseDC(None, display);
                return None;
            }
            let mut raw = std::ptr::null_mut();
            let out = if let Ok(bitmap) =
                CreateDIBSection(Some(display), &info, DIB_RGB_COLORS, &mut raw, None, 0)
            {
                let old = SelectObject(dc, bitmap.into());
                let ok = !raw.is_null()
                    && !old.is_invalid()
                    && BitBlt(
                        dc,
                        0,
                        0,
                        w,
                        h,
                        Some(display),
                        rect.left,
                        rect.top,
                        SRCCOPY | CAPTUREBLT,
                    )
                    .is_ok()
                    && GdiFlush().as_bool();
                let result = ok.then(|| {
                    let mut pixels =
                        std::slice::from_raw_parts(raw.cast::<u8>(), (w * h * 4) as usize).to_vec();
                    for px in pixels.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                    Plate {
                        width: w as u32,
                        height: h as u32,
                        pixels,
                    }
                });
                SelectObject(dc, old);
                let _ = DeleteObject(bitmap.into());
                result
            } else {
                None
            };
            let _ = DeleteDC(dc);
            ReleaseDC(None, display);
            out
        }
    }
}

#[test]
fn rejects_empty_and_unbounded_surfaces() {
    for extent in [-1, 0, 1, 4097, i32::MAX] {
        assert!(
            Plate::read(RECT {
                left: 0,
                top: 0,
                right: extent,
                bottom: extent
            })
            .is_none()
        );
    }
}
