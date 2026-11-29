// SPDX-License-Identifier: MIT OR Apache-2.0
use std::{io::Cursor, path::Path};

use anyhow::{Context, Result, anyhow, bail, ensure};
use erp_pdf::{Limit, PdfLimits};
use hayro::{
    PixmapSettings, RenderCache, RenderSettings, hayro_interpret::InterpreterSettings,
    hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE,
};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Rgb, RgbImage};
use serde::{Deserialize, Serialize};

use crate::{pdf, read_bounded};

const MAX_OCR_PAGES: usize = 200;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_IMAGE_EDGE: u32 = 8192;
const MAX_IMAGE_PIXELS: u64 = 24_000_000;
const MAX_RENDER_EDGE: f32 = 3200.0;
const PDF_RENDER_SCALE: f32 = 200.0 / 72.0;

#[derive(Clone, Copy, Deserialize)]
pub enum EngineKind {
    #[serde(rename = "pp-ocrv6-small")]
    PpOcrV6Small,
    #[serde(rename = "unlimited-ocr-2")]
    UnlimitedOcr2,
}

impl EngineKind {
    fn source(self) -> &'static str {
        match self {
            Self::PpOcrV6Small => "pp-ocrv6-small",
            Self::UnlimitedOcr2 => "unlimited-ocr-2",
        }
    }
}

#[derive(Serialize)]
pub struct ExtractedText {
    text: String,
    pages: Vec<PageText>,
}

#[derive(Serialize)]
struct PageText {
    page: u32,
    text: String,
    source: &'static str,
}

pub fn extract(input: &Path, media_type: &str, kind: EngineKind) -> Result<ExtractedText> {
    let limits = PdfLimits::default();
    let bytes = read_bounded(input, limits.get(Limit::InputBytes)).context("read OCR source")?;
    let mut engine = None;
    let recognize = |image| match &engine {
        Some(engine) => Engine::recognize(engine, image),
        None => engine.insert(Engine::load(kind)?).recognize(image),
    };
    extract_text(bytes, media_type, kind, recognize, &limits)
}

fn extract_text(
    bytes: Vec<u8>,
    media_type: &str,
    kind: EngineKind,
    mut recognize: impl FnMut(RgbImage) -> Result<String>,
    limits: &PdfLimits,
) -> Result<ExtractedText> {
    let pages = match media_type {
        "application/pdf" => extract_pdf(bytes, kind, &mut recognize, limits)?,
        "image/jpeg" | "image/png" => {
            let format = if media_type == "image/jpeg" {
                ImageFormat::Jpeg
            } else {
                ImageFormat::Png
            };
            let image = decode_image(&bytes, format)?;
            let text = recognize(image).context("recognize image")?;
            let text = text.trim();
            ensure!(
                text.len() <= MAX_TEXT_BYTES,
                "extracted text exceeds the {MAX_TEXT_BYTES}-byte limit"
            );
            vec![PageText {
                page: 1,
                text: text.to_owned(),
                source: kind.source(),
            }]
        }
        _ => bail!("unsupported OCR media type"),
    };
    let text = pages
        .iter()
        .map(|page| page.text.as_str())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(ExtractedText { text, pages })
}

fn charge_text(total: &mut usize, text: &str) -> Result<()> {
    *total += text.len() + 2;
    ensure!(
        *total <= MAX_TEXT_BYTES,
        "extracted text exceeds the {MAX_TEXT_BYTES}-byte limit"
    );
    Ok(())
}

fn extract_pdf(
    bytes: Vec<u8>,
    kind: EngineKind,
    recognize: &mut impl FnMut(RgbImage) -> Result<String>,
    limits: &PdfLimits,
) -> Result<Vec<PageText>> {
    let doc = pdf::load(&bytes, limits)?;
    let count = doc.page_iter().take(MAX_OCR_PAGES + 1).count();
    ensure!(count > 0, "PDF has no pages");
    ensure!(
        count <= MAX_OCR_PAGES,
        "PDF exceeds the {MAX_OCR_PAGES}-page OCR limit"
    );
    let mut pages = Vec::with_capacity(count);
    let mut text_bytes = 0;
    // Probe the text layer first. PDF rendering and model loading are both lazy.
    for page in 1..=u32::try_from(count)? {
        let text = text_layer(&doc, page, limits.get(Limit::DecodedBytes))
            .with_context(|| format!("extract PDF text on page {page}"))?;
        charge_text(&mut text_bytes, &text)?;
        pages.push(PageText {
            page,
            text,
            source: "text_layer",
        });
    }
    drop(doc);
    if pages.iter().any(|page| page.text.is_empty()) {
        let doc = Pdf::new(bytes).map_err(|error| anyhow!("load PDF for rendering: {error:?}"))?;
        ensure!(
            doc.pages().len() == count,
            "PDF page count differs between text extraction and rendering"
        );
        let cache = RenderCache::new();
        for (entry, page) in pages.iter_mut().zip(doc.pages().iter()) {
            if entry.text.is_empty() {
                let image = render_page(page, &cache)
                    .with_context(|| format!("render PDF page {}", entry.page))?;
                let text = recognize(image)
                    .with_context(|| format!("recognize PDF page {}", entry.page))?;
                let text = text.trim();
                charge_text(&mut text_bytes, text)?;
                entry.text = text.to_owned();
                entry.source = kind.source();
            }
        }
    }
    Ok(pages)
}

fn text_layer(doc: &lopdf::Document, page: u32, limit: usize) -> Result<String> {
    match doc.extract_text_with_limit(&[page], limit) {
        Ok(text)
            if text
                .chars()
                .any(|c| !c.is_whitespace() && !c.is_control() && c != '\u{fffd}') =>
        {
            Ok(text.trim().to_owned())
        }
        Ok(_) => Ok(String::new()),
        // An unreadable font encoding leaves raster OCR as the page's text source.
        Err(
            lopdf::Error::CharacterEncoding
            | lopdf::Error::TextStringDecode
            | lopdf::Error::ToUnicodeCMap(_)
            | lopdf::Error::InvalidEncodingDifferenceCode { .. }
            | lopdf::Error::InvalidEncodingDifferenceGlyph { .. },
        ) => Ok(String::new()),
        Err(error) => Err(error.into()),
    }
}

fn render_page<'a>(
    page: &'a hayro::hayro_syntax::page::Page<'a>,
    cache: &RenderCache<'a>,
) -> Result<RgbImage> {
    let (width, height) = page.render_dimensions();
    ensure!(
        width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0,
        "PDF page has invalid dimensions"
    );
    let scale = PDF_RENDER_SCALE.min(MAX_RENDER_EDGE / width.max(height));
    ensure!(
        (width * scale).min(height * scale) >= 1.0,
        "PDF page is too narrow to render"
    );
    let pixmap = hayro::render(
        page,
        cache,
        &InterpreterSettings::default(),
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let (pixels, remainder) = pixmap.data_as_u8_slice().as_chunks::<4>();
    ensure!(
        remainder.is_empty(),
        "PDF renderer returned incomplete pixels"
    );
    let rgb = pixels
        .iter()
        .flat_map(|[r, g, b, _]| [*r, *g, *b])
        .collect();
    RgbImage::from_raw(u32::from(pixmap.width()), u32::from(pixmap.height()), rgb)
        .context("PDF renderer returned an invalid pixel buffer")
}

fn decode_image(bytes: &[u8], format: ImageFormat) -> Result<RgbImage> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_EDGE);
    limits.max_image_height = Some(MAX_IMAGE_EDGE);
    limits.max_alloc = Some(MAX_IMAGE_PIXELS * 8);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().context("open OCR image")?;
    let (width, height) = decoder.dimensions();
    ensure!(
        width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_IMAGE_PIXELS,
        "OCR image exceeds the decoded pixel limit"
    );
    let orientation = decoder
        .orientation()
        .context("read OCR image orientation")?;
    let mut image = DynamicImage::from_decoder(decoder).context("decode OCR image")?;
    image.apply_orientation(orientation);
    if !image.color().has_alpha() {
        return Ok(image.into_rgb8());
    }
    let rgba = image.into_rgba8();
    Ok(RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, alpha] = rgba.get_pixel(x, y).0;
        let alpha = u16::from(alpha);
        Rgb([r, g, b].map(|value| ((u16::from(value) * alpha + 127) / 255 + 255 - alpha) as u8))
    }))
}

#[cfg(any(feature = "pp-ocrv6-small", feature = "unlimited-ocr-2"))]
fn model_directory(variable: &str) -> Result<std::path::PathBuf> {
    std::env::var_os(variable)
        .filter(|path| !path.is_empty())
        .map(Into::into)
        .with_context(|| format!("configure {variable} with a local model directory"))
}

#[cfg(feature = "unlimited-ocr-2")]
fn candle_device() -> Result<candle_core::Device> {
    let device = std::env::var_os("ERP_DOCUMENTS_UNLIMITED_DEVICE");
    match device.as_deref().and_then(std::ffi::OsStr::to_str) {
        None if device.is_none() => Ok(candle_core::Device::Cpu),
        Some("cpu") => Ok(candle_core::Device::Cpu),
        #[cfg(feature = "metal")]
        Some("metal") => candle_core::Device::new_metal(0).context("open Metal device"),
        #[cfg(not(feature = "metal"))]
        Some("metal") => bail!("this Documents worker was built without Metal support"),
        _ => bail!("ERP_DOCUMENTS_UNLIMITED_DEVICE must be cpu or metal"),
    }
}

enum Engine {
    #[cfg(feature = "pp-ocrv6-small")]
    PpOcrV6Small(Box<qppocr::Engine>),
    #[cfg(feature = "unlimited-ocr-2")]
    UnlimitedOcr2(Box<oar_ocr_vl::unlimited_ocr::UnlimitedOcr>),
}

impl Engine {
    fn load(kind: EngineKind) -> Result<Self> {
        match kind {
            #[cfg(feature = "pp-ocrv6-small")]
            EngineKind::PpOcrV6Small => {
                let path = model_directory("ERP_DOCUMENTS_PPOCR_MODEL_DIR")?;
                let engine = qppocr::Engine::new(qppocr::Tier::Small, path)
                    .context("load PP-OCRv6 Small")?;
                Ok(Self::PpOcrV6Small(Box::new(engine)))
            }
            #[cfg(feature = "unlimited-ocr-2")]
            EngineKind::UnlimitedOcr2 => {
                let path = model_directory("ERP_DOCUMENTS_UNLIMITED_MODEL_DIR")?;
                let engine =
                    oar_ocr_vl::unlimited_ocr::UnlimitedOcr::from_dir(path, candle_device()?)
                        .context("load Baidu Unlimited-OCR-2")?;
                Ok(Self::UnlimitedOcr2(Box::new(engine)))
            }
            #[allow(unreachable_patterns)]
            _ => bail!("this Documents worker was built without {}", kind.source()),
        }
    }

    fn recognize(&self, _image: RgbImage) -> Result<String> {
        match *self {
            #[cfg(feature = "pp-ocrv6-small")]
            Self::PpOcrV6Small(ref engine) => {
                let (width, height) = _image.dimensions();
                let image = qppocr::Image {
                    w: i32::try_from(width)?,
                    h: i32::try_from(height)?,
                    c: 3,
                    orig_w: i32::try_from(width)?,
                    orig_h: i32::try_from(height)?,
                    data: _image.into_raw(),
                };
                let page = engine.run(&image).context("run PP-OCRv6 Small")?;
                Ok(page
                    .lines
                    .into_iter()
                    .map(|line| line.text)
                    .collect::<Vec<_>>()
                    .join("\n"))
            }
            #[cfg(feature = "unlimited-ocr-2")]
            Self::UnlimitedOcr2(ref engine) => {
                use oar_ocr_vl::PageParser;
                let page = engine
                    .parse_page(&_image, &Default::default())
                    .context("run Baidu Unlimited-OCR-2")?;
                page.markdown
                    .context("Unlimited-OCR-2 returned no Markdown")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::fixture_pdf;

    #[test]
    fn mixed_pdf_recognizes_only_the_image_page() {
        let bytes = fixture_pdf(&[Some("Digital before"), None, Some("Digital after")]);
        let mut calls = 0;
        let result = extract_text(
            bytes,
            "application/pdf",
            EngineKind::PpOcrV6Small,
            |image| {
                calls += 1;
                assert_eq!(image.get_pixel(0, 0).0, [255, 255, 255]);
                assert!(image.pixels().any(|pixel| pixel.0 == [0, 0, 0]));
                Ok("Recognized scan".to_owned())
            },
            &PdfLimits::default(),
        )
        .unwrap();
        assert_eq!(calls, 1);
        assert_eq!(
            result.text,
            "Digital before\n\nRecognized scan\n\nDigital after"
        );
        assert_eq!(
            result
                .pages
                .iter()
                .map(|page| page.source)
                .collect::<Vec<_>>(),
            vec!["text_layer", "pp-ocrv6-small", "text_layer"],
        );
    }

    #[test]
    fn png_transparency_uses_white_background_and_reports_engine() {
        let mut source = Cursor::new(Vec::new());
        let image = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 0]));
        image.write_to(&mut source, ImageFormat::Png).unwrap();
        let result = extract_text(
            source.into_inner(),
            "image/png",
            EngineKind::UnlimitedOcr2,
            |decoded| {
                assert!(decoded.pixels().all(|pixel| pixel.0 == [255, 255, 255]));
                Ok("Image OCR".into())
            },
            &PdfLimits::default(),
        )
        .unwrap();
        assert_eq!(result.text, "Image OCR");
        assert_eq!(result.pages[0].source, "unlimited-ocr-2");
    }

    #[test]
    fn oversized_image_fails_before_model_loading() {
        let mut source = Cursor::new(Vec::new());
        let image = RgbImage::new(MAX_IMAGE_EDGE + 1, 1);
        image.write_to(&mut source, ImageFormat::Png).unwrap();
        let result = extract_text(
            source.into_inner(),
            "image/png",
            EngineKind::PpOcrV6Small,
            |_| panic!("oversized images must not load an engine"),
            &PdfLimits::default(),
        );
        assert!(result.is_err());
    }
}
