//! Set-of-marks: numbered boxes drawn over the screenshot so the model can
//! answer "element 14" instead of guessing pixel coordinates.
use crate::a11y::Element;
use ab_glyph::{FontArc, PxScale};
use image::{Rgb, RgbImage};
use imageproc::drawing::{draw_filled_rect_mut, draw_hollow_rect_mut, draw_text_mut, text_size};
use imageproc::rect::Rect;

const PALETTE: [[u8; 3]; 6] = [[230, 25, 75], [0, 130, 200], [60, 160, 60], [245, 130, 48], [145, 30, 180], [0, 128, 128]];

pub fn load_font() -> Option<FontArc> {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
        "C:\\Windows\\Fonts\\arialbd.ttf",
    ];
    candidates.iter().find_map(|p| std::fs::read(p).ok()).and_then(|b| FontArc::try_from_vec(b).ok())
}

pub fn draw(img: &RgbImage, elements: &[Element], font: Option<&FontArc>) -> RgbImage {
    let mut out = img.clone();
    let (iw, ih) = (out.width() as i32, out.height() as i32);
    let scale = PxScale::from(15.0);
    for el in elements.iter().filter(|e| e.interactive) {
        let Some((x, y, w, h)) = el.rect else { continue };
        if x >= iw || y >= ih || x + w <= 0 || y + h <= 0 { continue; }
        let c = Rgb(PALETTE[el.id % PALETTE.len()]);
        let r = Rect::at(x.max(0), y.max(0)).of_size(w.min(iw - x.max(0)).max(1) as u32, h.min(ih - y.max(0)).max(1) as u32);
        draw_hollow_rect_mut(&mut out, r, c);
        if let Some(f) = font {
            let label = el.id.to_string();
            let (tw, th) = text_size(scale, f, &label);
            let lx = x.max(0);
            let ly = (y - th as i32 - 4).max(0);
            draw_filled_rect_mut(&mut out, Rect::at(lx, ly).of_size(tw + 6, th + 4), c);
            draw_text_mut(&mut out, Rgb([255, 255, 255]), lx + 3, ly + 1, scale, f, &label);
        }
    }
    out
}

pub fn to_jpeg(img: &RgbImage, quality: u8) -> anyhow::Result<Vec<u8>> {
    let mut buf = Vec::new();
    let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, quality);
    img.write_with_encoder(enc)?;
    Ok(buf)
}
