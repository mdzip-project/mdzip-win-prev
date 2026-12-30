//! Draws a thumbnail, in software: Direct2D and DirectWrite on a WIC bitmap,
//! with the layout and colours of mdzip-linux-prev's `mdzip-thumbnailer`.
//!
//! A cover is decoded by WIC (PNG, JPEG, GIF, BMP, TIFF; WebP, AVIF and HEIC
//! where Windows has their codec) or, for SVG, by Direct2D's own SVG
//! renderer. A cover neither can draw is left out, and the page is drawn
//! without one.

use windows::Win32::Foundation::{E_FAIL, HANDLE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateDIBSection, DIB_RGB_COLORS, HBITMAP,
};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{Error, Interface, PCWSTR, Result, w};
use windows_numerics::{Matrix3x2, Vector2};

use crate::svg_check;
use crate::thumbnail::Page;

/// The .mdz file icon, the one MDZip Studio registers.
static ICON: &[u8] = include_bytes!("../assets/mdz.ico");

/// A cover with more pixels isn't decoded.
const MAX_COVER_PIXELS: u64 = 100_000_000;
/// An SVG cover scaled to more units than this isn't drawn: its own size is
/// all but zero, or its sides differ absurdly.
const MAX_SVG_SIDE: f32 = 1e6;
/// A larger SVG isn't parsed.
const MAX_SVG_BYTES: usize = 4 * 1024 * 1024;

const PAGE: D2D1_COLOR_F = rgba(1.0, 1.0);
const PANEL: D2D1_COLOR_F = rgba(1.0, 0.92);
const EDGE: D2D1_COLOR_F = rgba(0.0, 0.3);
const INK: D2D1_COLOR_F = rgba(0.17, 1.0);
const MUTED: D2D1_COLOR_F = rgba(0.37, 1.0);
const RULE: D2D1_COLOR_F = rgba(0.82, 1.0);

/// A shade of grey.
const fn rgba(shade: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: shade, g: shade, b: shade, a }
}

/// Premultiplied BGRA pixels, top row first.
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Picture {
    /// As a 32-bit DIB section, which the caller owns.
    pub fn to_hbitmap(&self) -> Result<HBITMAP> {
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: self.width as i32,
                biHeight: -(self.height as i32), // top row first
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let bitmap = unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, Some(HANDLE::default()), 0) }?;
        if bits.is_null() {
            return Err(E_FAIL.into());
        }
        unsafe { std::ptr::copy_nonoverlapping(self.pixels.as_ptr(), bits.cast(), self.pixels.len()) };
        Ok(bitmap)
    }
}

/// Draws `page` as a thumbnail `size` pixels high.
pub fn render(page: &Page, size: u32) -> Result<Picture> {
    let height = size.clamp(16, 1024);
    let width = (height as f32 * 0.78).round() as u32;
    let wic: IWICImagingFactory = unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }?;
    let target =
        unsafe { wic.CreateBitmap(width, height, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad) }?;
    Canvas::new(&wic, &target)?.draw(page, width as f32, height as f32)?;

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    unsafe { target.CopyPixels(std::ptr::null(), width * 4, &mut pixels) }?;
    Ok(Picture { width, height, pixels })
}

struct Canvas<'a> {
    wic: &'a IWICImagingFactory,
    d2d: ID2D1Factory,
    dc: ID2D1DeviceContext5,
    dwrite: IDWriteFactory,
}

/// Text laid out, and its height.
struct Text {
    layout: IDWriteTextLayout,
    height: f32,
}

/// A cover, ready to draw over the whole page.
enum Cover {
    Bitmap(ID2D1Bitmap),
    Svg { document: ID2D1SvgDocument, origin: Vector2 },
}

impl<'a> Canvas<'a> {
    fn new(wic: &'a IWICImagingFactory, target: &IWICBitmap) -> Result<Self> {
        let d2d: ID2D1Factory = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }?;
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        // ID2D1DeviceContext5 (SVG) is in every Windows 10 from 1703 on.
        let dc: ID2D1DeviceContext5 = unsafe { d2d.CreateWicBitmapRenderTarget(target, &properties) }?.cast()?;
        // ClearType needs an opaque, unscaled surface; this is neither.
        unsafe { dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
        let dwrite = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }?;
        Ok(Canvas { wic, d2d, dc, dwrite })
    }

    fn draw(&self, page: &Page, width: f32, height: f32) -> Result<()> {
        let size = height;
        let small = size < 96.0;
        let title_px = size * if small { 0.13 } else { 0.1 };
        let meta_px = size * 0.075;
        let meta = page.meta.as_deref().filter(|_| !small);
        let mark = (size * 0.2).floor().max(12.0);
        let radius = (size * 0.03).max(1.0);
        let outline = rounded(0.5, 0.5, width - 1.0, height - 1.0, radius);
        let cover = page.cover.as_deref().and_then(|bytes| self.cover(bytes, width as u32, height as u32));

        unsafe {
            self.dc.BeginDraw();
            self.dc.Clear(None);
            // Everything but the edge is kept inside the page's outline.
            let mask: ID2D1Geometry = self.d2d.CreateRoundedRectangleGeometry(&outline)?.cast()?;
            let layer = D2D1_LAYER_PARAMETERS1 {
                contentBounds: rect(0.0, 0.0, width, height),
                geometricMask: std::mem::ManuallyDrop::new(Some(mask)),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: 1.0,
                ..Default::default()
            };
            self.dc.PushLayer(&layer, None);
            drop(std::mem::ManuallyDrop::into_inner(layer.geometricMask));
        }
        self.fill(rect(0.0, 0.0, width, height), &PAGE)?;

        let (mark_x, mark_y);
        if let Some(cover) = &cover {
            self.draw_cover(cover, width, height)?;
            // The title, in a strip along the bottom.
            let pad = size * 0.06;
            let inner = width - 2.0 * pad;
            let title = self.text(&page.title, inner, title_px * 0.9, DWRITE_FONT_WEIGHT_SEMI_BOLD, 2)?;
            let meta = meta.map(|m| self.text(m, inner, meta_px, DWRITE_FONT_WEIGHT_NORMAL, 1)).transpose()?;
            let strip = title.height + meta.as_ref().map_or(0.0, |m| m.height) + pad * 2.0;
            let top = (height - strip).round();
            self.fill(rect(0.0, top, width, height - top), &PANEL)?;
            self.draw_text(&title, pad, top + pad, &INK)?;
            if let Some(meta) = &meta {
                self.draw_text(meta, pad, top + pad + title.height, &MUTED)?;
            }
            mark_x = (width - mark - size * 0.05).round();
            mark_y = (size * 0.05).round();
            let panel = rounded(mark_x - 2.0, mark_y - 2.0, mark + 4.0, mark + 4.0, radius);
            unsafe { self.dc.FillRoundedRectangle(&panel, &self.brush(&PANEL)?) };
        } else {
            let pad = size * 0.1;
            let inner = width - 2.0 * pad;
            let mut y = pad;
            let title =
                self.text(&page.title, inner, title_px, DWRITE_FONT_WEIGHT_SEMI_BOLD, if small { 2 } else { 3 })?;
            self.draw_text(&title, pad, y, &INK)?;
            y += title.height;
            if let Some(meta) = meta {
                y += size * 0.03;
                let meta = self.text(meta, inner, meta_px, DWRITE_FONT_WEIGHT_NORMAL, 1)?;
                self.draw_text(&meta, pad, y, &MUTED)?;
                y += meta.height;
            }
            // A few lines of "text" below, where there's room.
            y += size * 0.09;
            let bottom = height - mark - size * 0.1;
            let bar = (size * 0.025).max(1.0);
            for line in 0..6 {
                if small || y + bar > bottom {
                    break;
                }
                self.fill(rect(pad, y, inner * if line % 3 == 2 { 0.7 } else { 1.0 }, bar), &RULE)?;
                y += size * 0.07;
            }
            mark_x = (width - mark - size * 0.06).round();
            mark_y = (height - mark - size * 0.06).round();
        }
        self.draw_icon(mark_x, mark_y, mark)?;

        unsafe {
            self.dc.PopLayer();
            self.dc.DrawRoundedRectangle(&outline, &self.brush(&EDGE)?, 1.0, None);
            self.dc.EndDraw(None, None)
        }
    }

    fn brush(&self, color: &D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(color, None) }
    }

    fn fill(&self, area: D2D_RECT_F, color: &D2D1_COLOR_F) -> Result<()> {
        unsafe { self.dc.FillRectangle(&area, &self.brush(color)?) };
        Ok(())
    }

    /// Wrapped text, at most `lines` lines, ending in "…" when there's more.
    fn text(&self, value: &str, width: f32, px: f32, weight: DWRITE_FONT_WEIGHT, lines: u32) -> Result<Text> {
        // Segoe UI's own line height, set for every line: characters from a
        // fallback font (Chinese, emoji) would otherwise make theirs taller.
        let line = px * 1.33;
        let value: Vec<u16> = value.encode_utf16().collect();
        unsafe {
            let format = self.dwrite.CreateTextFormat(
                w!("Segoe UI"),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                px,
                w!(""),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;
            format.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, line, px * 1.08)?;
            let more = self.dwrite.CreateEllipsisTrimmingSign(&format)?;
            let trimming = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() };
            format.SetTrimming(&trimming, &more)?;
            let layout = self.dwrite.CreateTextLayout(&value, &format, width.max(1.0), line * lines as f32 + 0.5)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            Ok(Text { layout, height: line * metrics.lineCount.min(lines) as f32 })
        }
    }

    fn draw_text(&self, text: &Text, x: f32, y: f32, color: &D2D1_COLOR_F) -> Result<()> {
        let options = D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT;
        let target: &ID2D1RenderTarget = &self.dc;
        unsafe { target.DrawTextLayout(Vector2 { X: x, Y: y }, &text.layout, &self.brush(color)?, options) };
        Ok(())
    }

    /// The smallest icon at least `mark` pixels wide, scaled to it.
    fn draw_icon(&self, x: f32, y: f32, mark: f32) -> Result<()> {
        let decoder = self.decoder(ICON)?;
        let mut best: Option<(u32, IWICBitmapFrameDecode)> = None;
        for index in 0..unsafe { decoder.GetFrameCount() }? {
            let frame = unsafe { decoder.GetFrame(index) }?;
            let (width, _) = dimensions(&frame)?;
            let better = match &best {
                None => true,
                Some((have, _)) if (*have as f32) < mark => width > *have,
                Some((have, _)) => width as f32 >= mark && width < *have,
            };
            if better {
                best = Some((width, frame));
            }
        }
        let (_, frame) = best.ok_or(E_FAIL)?;
        let icon = self.scaled(&frame, mark as u32, mark as u32)?;
        self.draw_bitmap(&icon, rect(x, y, mark, mark));
        Ok(())
    }

    fn draw_bitmap(&self, bitmap: &ID2D1Bitmap, area: D2D_RECT_F) {
        let target: &ID2D1RenderTarget = &self.dc;
        unsafe { target.DrawBitmap(bitmap, Some(&area), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
    }

    fn decoder(&self, bytes: &[u8]) -> Result<IWICBitmapDecoder> {
        let stream = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or(E_FAIL)?;
        unsafe { self.wic.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand) }
    }

    /// `source` scaled to cover `width` × `height`, cropped evenly to it.
    /// WIC works in rows as they're asked for, so what the crop leaves out,
    /// however large, is never held in memory.
    fn covering(&self, source: &IWICBitmapSource, width: u32, height: u32) -> Result<IWICBitmapSource> {
        let (w, h) = dimensions(source)?;
        if w == 0 || h == 0 {
            return Err(E_FAIL.into());
        }
        let scale = (width as f64 / w as f64).max(height as f64 / h as f64);
        let scaled = |length: u32, at_least: u32| {
            let length = (length as f64 * scale).round().max(at_least as f64);
            if length > i32::MAX as f64 { Err(Error::from(E_FAIL)) } else { Ok(length as u32) }
        };
        let (scaled_w, scaled_h) = (scaled(w, width)?, scaled(h, height)?);
        unsafe {
            let scaler = self.wic.CreateBitmapScaler()?;
            scaler.Initialize(source, scaled_w, scaled_h, WICBitmapInterpolationModeFant)?;
            let clipper = self.wic.CreateBitmapClipper()?;
            let area = WICRect {
                X: ((scaled_w - width) / 2) as i32,
                Y: ((scaled_h - height) / 2) as i32,
                Width: width as i32,
                Height: height as i32,
            };
            clipper.Initialize(&scaler, &area)?;
            to_pbgra(self.wic, &clipper.cast()?)
        }
    }

    fn scaled(&self, source: &IWICBitmapSource, width: u32, height: u32) -> Result<ID2D1Bitmap> {
        let source = self.covering(source, width, height)?;
        self.bitmap(&source)
    }

    fn bitmap(&self, source: &IWICBitmapSource) -> Result<ID2D1Bitmap> {
        let target: &ID2D1RenderTarget = &self.dc;
        unsafe { target.CreateBitmapFromWicBitmap(source, None) }
    }

    /// The cover, or `None` when this PC can't draw it.
    fn cover(&self, bytes: &[u8], width: u32, height: u32) -> Option<Cover> {
        match self.bitmap_cover(bytes, width, height) {
            Ok(bitmap) => Some(Cover::Bitmap(bitmap)),
            Err(_) => self.svg_cover(bytes, width as f32, height as f32),
        }
    }

    fn bitmap_cover(&self, bytes: &[u8], width: u32, height: u32) -> Result<ID2D1Bitmap> {
        let frame = unsafe { self.decoder(bytes)?.GetFrame(0) }?;
        let (w, h) = dimensions(&frame)?;
        if w as u64 * h as u64 > MAX_COVER_PIXELS {
            return Err(E_FAIL.into());
        }
        let turn = orientation(&frame);
        if turn == WICBitmapTransformRotate0 {
            return self.scaled(&frame, width, height);
        }
        // Scaled first, on its side if need be, then turned.
        let sideways = turn.0 & WICBitmapTransformRotate90.0 != 0;
        let (w, h) = if sideways { (height, width) } else { (width, height) };
        unsafe {
            let upright = self.wic.CreateBitmapFromSource(&self.covering(&frame, w, h)?, WICBitmapCacheOnLoad)?;
            let rotator = self.wic.CreateBitmapFlipRotator()?;
            rotator.Initialize(&upright, turn)?;
            self.bitmap(&rotator)
        }
    }

    /// Direct2D draws SVG 1.1's shapes, gradients, clips and embedded images,
    /// and skips the rest without saying so: see [`svg_check`].
    fn svg_cover(&self, bytes: &[u8], width: f32, height: f32) -> Option<Cover> {
        if bytes.len() > MAX_SVG_BYTES {
            return None;
        }
        let bytes = svg_check::without_dashes(bytes);
        let pixels = |image: &[u8]| {
            let frame = unsafe { self.decoder(image)?.GetFrame(0) }?;
            dimensions(&frame).map(|(w, h)| w as u64 * h as u64)
        };
        if !svg_check::is_drawable(&bytes, |image| pixels(image).unwrap_or(0)) {
            return None;
        }
        let stream = unsafe { SHCreateMemStream(Some(&bytes)) }?;
        let viewport = |width, height| D2D_SIZE_F { width, height };
        unsafe {
            let document = self.dc.CreateSvgDocument(&stream, viewport(width, height)).ok()?;
            let root = document.GetRoot().ok()?;
            let mut view = D2D1_SVG_VIEWBOX::default();
            let has_view = root.IsAttributeSpecified(w!("viewBox"), None).as_bool()
                && root
                    .GetAttributeValue2(
                        w!("viewBox"),
                        D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX,
                        (&raw mut view).cast(),
                        size_of::<D2D1_SVG_VIEWBOX>() as u32,
                    )
                    .is_ok();
            // The picture's own size: width and height, or else the viewBox's.
            let own_w = svg_length(&root, w!("width")).or(has_view.then_some(view.width))?;
            let own_h = svg_length(&root, w!("height")).or(has_view.then_some(view.height))?;
            if !(own_w.is_finite() && own_h.is_finite() && own_w > 0.0 && own_h > 0.0) {
                return None;
            }
            if !has_view {
                let view = D2D1_SVG_VIEWBOX { x: 0.0, y: 0.0, width: own_w, height: own_h };
                root.SetAttributeValue2(
                    w!("viewBox"),
                    D2D1_SVG_ATTRIBUTE_POD_TYPE_VIEWBOX,
                    (&raw const view).cast(),
                    size_of::<D2D1_SVG_VIEWBOX>() as u32,
                )
                .ok()?;
            }
            let scale = (width / own_w).max(height / own_h);
            let (w, h) = (own_w * scale, own_h * scale);
            if !(w <= MAX_SVG_SIDE && h <= MAX_SVG_SIDE) {
                return None;
            }
            for (name, value) in [(w!("width"), w), (w!("height"), h)] {
                let length = D2D1_SVG_LENGTH { value, units: D2D1_SVG_LENGTH_UNITS_NUMBER };
                root.SetAttributeValue2(
                    name,
                    D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
                    (&raw const length).cast(),
                    size_of::<D2D1_SVG_LENGTH>() as u32,
                )
                .ok()?;
            }
            document.SetViewportSize(viewport(w, h)).ok()?;
            Some(Cover::Svg { document, origin: Vector2 { X: (width - w) / 2.0, Y: (height - h) / 2.0 } })
        }
    }

    fn draw_cover(&self, cover: &Cover, width: f32, height: f32) -> Result<()> {
        match cover {
            Cover::Bitmap(bitmap) => self.draw_bitmap(bitmap, rect(0.0, 0.0, width, height)),
            Cover::Svg { document, origin } => unsafe {
                self.dc.SetTransform(&Matrix3x2::translation(origin.X, origin.Y));
                self.dc.DrawSvgDocument(document);
                self.dc.SetTransform(&Matrix3x2::identity());
            },
        }
        Ok(())
    }
}

/// A `width` or `height` given as a plain length, not a percentage.
fn svg_length(root: &ID2D1SvgElement, name: PCWSTR) -> Option<f32> {
    let mut length = D2D1_SVG_LENGTH::default();
    unsafe {
        if !root.IsAttributeSpecified(name, None).as_bool() {
            return None;
        }
        root.GetAttributeValue2(
            name,
            D2D1_SVG_ATTRIBUTE_POD_TYPE_LENGTH,
            (&raw mut length).cast(),
            size_of::<D2D1_SVG_LENGTH>() as u32,
        )
        .ok()?;
    }
    (length.units == D2D1_SVG_LENGTH_UNITS_NUMBER).then_some(length.value)
}

/// How to turn a photo upright: the EXIF orientation a camera writes.
fn orientation(frame: &IWICBitmapFrameDecode) -> WICBitmapTransformOptions {
    let read = || -> Result<u16> {
        unsafe {
            let mut value = PROPVARIANT::default();
            frame.GetMetadataQueryReader()?.GetMetadataByName(w!("/app1/ifd/{ushort=274}"), &mut value)?;
            let orientation = u16::try_from(&value);
            let _ = PropVariantClear(&mut value);
            orientation
        }
    };
    let flip = WICBitmapTransformFlipHorizontal.0;
    match read().unwrap_or(1) {
        2 => WICBitmapTransformFlipHorizontal,
        3 => WICBitmapTransformRotate180,
        4 => WICBitmapTransformFlipVertical,
        5 => WICBitmapTransformOptions(WICBitmapTransformRotate90.0 | flip),
        6 => WICBitmapTransformRotate90,
        7 => WICBitmapTransformOptions(WICBitmapTransformRotate270.0 | flip),
        8 => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    }
}

fn dimensions(source: &IWICBitmapSource) -> Result<(u32, u32)> {
    let (mut width, mut height) = (0, 0);
    unsafe { source.GetSize(&mut width, &mut height) }?;
    Ok((width, height))
}

/// Converts to the premultiplied BGRA that Direct2D takes.
fn to_pbgra(wic: &IWICImagingFactory, source: &IWICBitmapSource) -> Result<IWICBitmapSource> {
    unsafe {
        let converter = wic.CreateFormatConverter()?;
        converter.Initialize(
            source,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )?;
        converter.cast()
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> D2D_RECT_F {
    D2D_RECT_F { left: x, top: y, right: x + width, bottom: y + height }
}

fn rounded(x: f32, y: f32, width: f32, height: f32, radius: f32) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect: rect(x, y, width, height), radiusX: radius, radiusY: radius }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};

    /// Left half red, right half blue, stored on its side: upright, red is on top.
    static TURNED_JPEG: &[u8] = include_bytes!("../assets/test/turned.jpg");
    static WEBP: &[u8] = include_bytes!("../assets/test/red.webp");

    fn draw(title: &str, meta: Option<&str>, cover: Option<&[u8]>, size: u32) -> Picture {
        let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        let page = Page { title: title.into(), meta: meta.map(Into::into), cover: cover.map(Into::into) };
        render(&page, size).unwrap()
    }

    impl Picture {
        /// Red, green, blue and alpha at a point given as fractions of the size.
        fn at(&self, x: f32, y: f32) -> [u8; 4] {
            let column = (x * (self.width - 1) as f32).round() as usize;
            let row = (y * (self.height - 1) as f32).round() as usize;
            let i = (row * self.width as usize + column) * 4;
            [self.pixels[i + 2], self.pixels[i + 1], self.pixels[i], self.pixels[i + 3]]
        }

        /// How many pixels between two heights are darker than `below`.
        fn dark(&self, from: f32, to: f32, below: u8) -> usize {
            let row = |y: f32| (y * self.height as f32) as usize * self.width as usize * 4;
            self.pixels[row(from)..row(to)].chunks(4).filter(|p| p[3] == 255 && p[1] < below).count()
        }
    }

    fn is_red(p: [u8; 4]) -> bool {
        p[0] > 180 && p[1] < 80 && p[2] < 80 && p[3] == 255
    }

    fn is_blue(p: [u8; 4]) -> bool {
        p[2] > 180 && p[0] < 80 && p[1] < 80 && p[3] == 255
    }

    #[test]
    fn page_with_title_author_and_icon() {
        let page = draw("A title", Some("An author"), None, 256);
        assert_eq!((page.width, page.height), (200, 256));
        assert_eq!(page.at(0.0, 0.0)[3], 0, "round corner");
        assert_eq!(page.at(0.5, 0.05), [255; 4], "white page");
        assert!(page.dark(0.1, 0.23, 100) > 50, "title");
        let without = draw("A title", None, None, 256);
        assert!(page.dark(0.26, 0.36, 160) > 50 && without.dark(0.26, 0.33, 160) == 0, "author");
        assert_ne!(page.at(0.8, 0.85), [255; 4], "icon");
    }

    #[test]
    fn long_titles_stop_at_three_lines() {
        let line = 0.1 * 1.33;
        for title in ["many words that wrap ".repeat(20), "x".repeat(300), "字".repeat(300)] {
            let page = draw(&title, None, None, 256);
            assert!(page.dark(0.1 + 2.0 * line, 0.1 + 3.0 * line, 100) > 50, "third line: {title}");
            assert_eq!(page.dark(0.1 + 3.0 * line + 0.01, 0.1 + 3.0 * line + 0.08, 100), 0, "no fourth: {title}");
        }
    }

    #[test]
    fn every_size_draws() {
        for size in [1, 16, 32, 48, 96, 256, 768, 1024, 5000] {
            assert_eq!(draw("Title", Some("Author"), None, size).height, size.clamp(16, 1024));
        }
        draw("", None, None, 96);
    }

    #[test]
    fn jpeg_cover_fills_the_page_upright() {
        let page = draw("T", None, Some(TURNED_JPEG), 256);
        assert!(is_red(page.at(0.1, 0.2)) && is_red(page.at(0.6, 0.4)), "{:?}", page.at(0.6, 0.4));
        assert!(is_blue(page.at(0.1, 0.65)) && is_blue(page.at(0.9, 0.65)), "{:?}", page.at(0.9, 0.65));
        // The title's strip, and the icon's panel.
        assert!(page.at(0.9, 0.93)[0] > 200);
        assert!(page.dark(0.8, 0.97, 100) > 10);
    }

    #[test]
    fn webp_cover_or_the_plain_page() {
        // WebP needs Microsoft's extension, which not every PC has.
        let page = draw("T", None, Some(WEBP), 256);
        assert!(is_red(page.at(0.1, 0.5)) || page.at(0.05, 0.6) == [255; 4], "{:?}", page.at(0.1, 0.5));
    }

    #[test]
    fn svg_covers_fill_the_page() {
        let shapes = r##"<rect width="100" height="100" fill="#dc1414"/><rect x="100" width="100" height="100" fill="#1414dc"/>"##;
        for root in [
            r#"viewBox="0 0 200 100""#,
            r#"width="200" height="100""#,
            r#"width="400px" height="200px" viewBox="0 0 200 100""#,
            r#"width="100%" height="100%" viewBox="0 0 200 100""#,
        ] {
            let svg = format!(r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" {root}>{shapes}</svg>"#);
            let page = draw("T", None, Some(svg.as_bytes()), 256);
            assert!(is_red(page.at(0.05, 0.05)) && is_red(page.at(0.45, 0.5)), "{root}: {:?}", page.at(0.45, 0.5));
            assert!(is_blue(page.at(0.55, 0.5)) && is_blue(page.at(0.95, 0.6)), "{root}: {:?}", page.at(0.55, 0.5));
        }
    }

    #[test]
    fn svg_covers_are_drawn_without_their_text_and_outside_files() {
        let svg = |inner: &str| {
            format!(
                r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" viewBox="0 0 78 100"><rect width="78" height="100" fill="#dc1414"/>{inner}</svg>"##
            )
        };
        let shapes = draw("T", None, Some(svg("").as_bytes()), 256).pixels;
        let outside = concat!(env!("CARGO_MANIFEST_DIR"), r"\assets\test\turned.jpg");
        let url = format!("file:///{}", outside.replace('\\', "/"));
        for inner in [
            "<text x='9' y='50' fill='white'>Words</text>".to_owned(),
            format!("<image width='78' height='60' xlink:href='{outside}'/>"),
            format!("<image width='78' height='60' xlink:href='{url}'/><image width='78' height='60' href='{url}'/>"),
        ] {
            assert!(draw("T", None, Some(svg(&inner).as_bytes()), 256).pixels == shapes, "{inner}");
        }
    }

    #[test]
    fn covers_that_cannot_be_drawn_are_left_out() {
        let plain = draw("T", Some("A"), None, 256).pixels;
        let svg = |inner: &str| format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 9 9">{inner}</svg>"#);
        let bomb = format!(
            r#"<!DOCTYPE svg [<!ENTITY a "{}"><!ENTITY b "{}">]>{}"#,
            "x".repeat(1000),
            "&a;".repeat(1000),
            svg(&format!("<desc>{}</desc>", "&b;".repeat(1000)))
        );
        for cover in [
            "not an image".to_owned(),
            String::new(),
            svg("<defs><mask id='m'/></defs><rect mask='url(#m)' width='9' height='9'/>"),
            svg("<style>rect{fill:red}</style><rect width='9' height='9'/>"),
            svg("").replace("viewBox", "data-x"),
            svg("<rect").replace("</svg>", ""),
            svg("<rect width='9' height='9'/>").replace("viewBox", "width='1e30' height='1e-30' viewBox"),
            svg("<g id='a'><use href='#a'/></g><rect width='9' height='9'/>"),
            bomb,
        ] {
            let head: String = cover.chars().take(90).collect();
            assert!(draw("T", Some("A"), Some(cover.as_bytes()), 256).pixels == plain, "{head}");
        }
        assert!(draw("T", Some("A"), Some(&TURNED_JPEG[..200]), 256).pixels == plain);
    }
}
