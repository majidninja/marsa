//! Colour emoji from the system's bitmap emoji font (Noto Color Emoji's
//! CBDT tables on Linux, Apple Color Emoji's sbix on macOS), as RGBA
//! images. egui draws glyphs from outlines in one colour only, so the panes
//! paint these images in the cells instead.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui;

use crate::fonts;

static FONT: OnceLock<Option<Emoji>> = OnceLock::new();

/// The system's colour emoji font, read once on first use.
pub fn system_font() -> Option<&'static Emoji> {
    FONT.get_or_init(Emoji::system).as_ref()
}

/// Pictures already made into textures (or known to be missing), per
/// character, kept in each egui context's memory.
type Textures = Arc<Mutex<HashMap<char, Option<egui::TextureHandle>>>>;

/// The texture of `c`'s colour picture in `ctx`, made on first use; `None`
/// when there is no colour emoji font or it has no picture for `c`.
pub fn texture(ctx: &egui::Context, c: char) -> Option<egui::TextureHandle> {
    let id = egui::Id::new("wharfterm-emoji-textures");
    let textures = ctx.data_mut(|d| d.get_temp_mut_or_default::<Textures>(id).clone());
    let mut textures = textures.lock().ok()?;
    if let Some(known) = textures.get(&c) {
        return known.clone();
    }
    let made = system_font().and_then(|font| font.image(c)).map(|image| {
        let size = [image.width as usize, image.height as usize];
        let pixels = egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba);
        // Mipmaps: the pictures are 100+ pixels, drawn at the cell's size.
        let options = egui::TextureOptions {
            mipmap_mode: Some(egui::TextureFilter::Linear),
            ..egui::TextureOptions::LINEAR
        };
        ctx.load_texture(format!("emoji-{c}"), pixels, options)
    });
    textures.insert(c, made.clone());
    made
}

/// An RGBA image, row by row, `width * height * 4` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// A colour emoji font.
pub struct Emoji {
    font: fonts::Loaded,
}

impl Emoji {
    /// The system's colour emoji font, if it has one this can read.
    pub fn system() -> Option<Self> {
        fonts::load_color_emoji().and_then(Self::new)
    }

    /// `font` if it parses as a font face.
    pub fn new(font: fonts::Loaded) -> Option<Self> {
        ttf_parser::Face::parse(&font.bytes, font.index).ok()?;
        Some(Self { font })
    }

    /// The colour picture of `c` at the font's largest size, or `None` when
    /// the font has no bitmap for it.
    pub fn image(&self, c: char) -> Option<Image> {
        let face = ttf_parser::Face::parse(&self.font.bytes, self.font.index).ok()?;
        let glyph = face.glyph_index(c)?;
        let raster = face.glyph_raster_image(glyph, u16::MAX)?;
        if raster.format != ttf_parser::RasterImageFormat::PNG {
            return None;
        }
        decode_png(raster.data)
    }
}

/// A PNG as 8-bit RGBA, whatever its colour type and depth.
pub fn decode_png(data: &[u8]) -> Option<Image> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(
        png::Transformations::normalize_to_color8() | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::GrayscaleAlpha => {
            buf.as_chunks::<2>().0.iter().flat_map(|&[g, a]| [g, g, g, a]).collect()
        }
        _ => return None,
    };
    Some(Image { width: info.width, height: info.height, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn encode(color: png::ColorType, width: u32, pixels: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, 1);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(pixels).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn pngs_become_rgba() {
        let rgba = encode(png::ColorType::Rgba, 2, &[255, 0, 0, 255, 0, 0, 255, 128]);
        let image = decode_png(&rgba).unwrap();
        assert_eq!((image.width, image.height), (2, 1));
        assert_eq!(image.rgba, [255, 0, 0, 255, 0, 0, 255, 128]);
        // Grey with alpha and plain RGB (no alpha: made opaque).
        let grey = decode_png(&encode(png::ColorType::GrayscaleAlpha, 1, &[9, 99])).unwrap();
        assert_eq!(grey.rgba, [9, 9, 9, 99]);
        let rgb = decode_png(&encode(png::ColorType::Rgb, 1, &[1, 2, 3])).unwrap();
        assert_eq!(rgb.rgba, [1, 2, 3, 255]);
        assert_eq!(decode_png(b"not a png"), None);
    }

    #[test]
    fn non_fonts_are_refused() {
        let font = fonts::Loaded { bytes: b"not a font".to_vec(), index: 0 };
        assert!(Emoji::new(font).is_none());
    }

    /// Only where the system has a colour emoji font (the build machine's
    /// Fedora has Noto Color Emoji); quiet elsewhere.
    #[test]
    fn system_font_gives_colour_pictures() {
        let Some(emoji) = Emoji::system() else { return };
        let image = emoji.image('😀').expect("a grinning face");
        assert!(image.width >= 64 && image.height >= 64, "{}x{}", image.width, image.height);
        assert_eq!(image.rgba.len() as u32, image.width * image.height * 4);
        // Colour: some pixel is neither grey nor transparent.
        let colourful = image.rgba.as_chunks::<4>().0.iter().any(|&[r, _, b, a]| a > 0 && r != b);
        assert!(colourful);
        assert_eq!(emoji.image('a'), None);
    }

    #[test]
    fn textures_are_made_once_per_character() {
        let ctx = egui::Context::default();
        assert!(texture(&ctx, 'a').is_none());
        if system_font().is_none() {
            return;
        }
        let first = texture(&ctx, '🚀').expect("a rocket");
        assert_eq!(texture(&ctx, '🚀').map(|t| t.id()), Some(first.id()));
        assert_ne!(texture(&ctx, '🐧').map(|t| t.id()), Some(first.id()));
    }
}
