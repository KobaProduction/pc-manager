use super::surface::Surface;
use crate::notices::NoticeItem;
use num_traits::ToPrimitive;
use std::io;
use windows_sys::Win32::Foundation::SIZE;
#[cfg(test)]
#[path = "render_tests.rs"]
mod tests;

use windows::{
    Win32::Graphics::{
        Direct2D::{
            Common::{D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT},
            D2D1_CAP_STYLE_ROUND, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
            D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES,
            D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE, D2D1CreateFactory, ID2D1DCRenderTarget,
            ID2D1Factory, ID2D1SolidColorBrush, ID2D1StrokeStyle,
        },
        DirectWrite::{
            DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_METRICS,
            DWRITE_WORD_WRAPPING_NO_WRAP, DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat,
            IDWriteTextLayout,
        },
        Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        Gdi::HDC as DrawingDC,
    },
    core::w,
};
use windows_numerics::Vector2;

const HEIGHT: f32 = 48.0;
const TEXT_LEFT: f32 = 46.0;
const TEXT_RIGHT: f32 = 16.0;
const MIN_WIDTH: f32 = 126.0;

pub(super) struct Painter {
    factory: ID2D1Factory,
    strokes: ID2D1StrokeStyle,
    text_factory: IDWriteFactory,
    text_format: IDWriteTextFormat,
}

impl Painter {
    #[allow(unsafe_code)]
    pub(super) fn new() -> windows::core::Result<Self> {
        // All graphics resources are created and released on the OSD thread.
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let strokes = Self::strokes(&factory)?;
            let text_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let text_format = Self::format(&text_factory)?;
            Ok(Self {
                factory,
                strokes,
                text_factory,
                text_format,
            })
        }
    }

    #[allow(unsafe_code)]
    fn strokes(factory: &ID2D1Factory) -> windows::core::Result<ID2D1StrokeStyle> {
        unsafe {
            factory.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    ..Default::default()
                },
                None,
            )
        }
    }

    #[allow(unsafe_code)]
    fn format(text_factory: &IDWriteFactory) -> windows::core::Result<IDWriteTextFormat> {
        unsafe {
            let text_format = text_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                16.0,
                w!(""),
            )?;
            text_format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            text_format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(text_format)
        }
    }

    pub(super) fn draw(
        &self,
        items: &[NoticeItem],
        dpi: u16,
        max_width_px: i32,
    ) -> io::Result<Surface> {
        let dpi = f32::from(dpi);
        let scale = dpi / 96.0;
        let max_width = max_width_px.to_f32().ok_or_else(invalid_size)? / scale;
        let text_width = (max_width - TEXT_LEFT - TEXT_RIGHT).max(1.0);
        let (layouts, widest) = self.measure(items, text_width)?;
        let width = (widest.ceil() + TEXT_LEFT + TEXT_RIGHT)
            .max(MIN_WIDTH)
            .min(max_width);
        let height = HEIGHT * items.len().to_f32().ok_or_else(invalid_size)?;
        let size = SIZE {
            cx: pixels(width * scale)?,
            cy: pixels(height * scale)?,
        };
        let surface = Surface::new(size)?;
        let target = self.bind(&surface, dpi)?;
        self.paint(&target, &card(size, scale)?, items, &layouts)?;
        Ok(surface)
    }

    #[allow(unsafe_code)]
    fn measure(
        &self,
        items: &[NoticeItem],
        text_width: f32,
    ) -> io::Result<(Vec<IDWriteTextLayout>, f32)> {
        let mut layouts = Vec::with_capacity(items.len());
        let mut widest = 0.0_f32;
        for item in items {
            let text: Vec<_> = item.text.encode_utf16().collect();
            let layout = unsafe {
                self.text_factory
                    .CreateTextLayout(&text, &self.text_format, text_width, HEIGHT)?
            };
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&raw mut metrics)? };
            widest = widest.max(metrics.width);
            layouts.push(layout);
        }
        Ok((layouts, widest))
    }

    #[allow(unsafe_code)]
    fn bind(&self, surface: &Surface, dpi: f32) -> windows::core::Result<ID2D1DCRenderTarget> {
        let bounds = surface.bounds();
        let properties = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        unsafe {
            let target = self.factory.CreateDCRenderTarget(&raw const properties)?;
            target.BindDC(DrawingDC(surface.dc()), &raw const bounds)?;
            Ok(target)
        }
    }

    #[allow(unsafe_code)]
    fn paint(
        &self,
        target: &ID2D1DCRenderTarget,
        card: &D2D1_ROUNDED_RECT,
        items: &[NoticeItem],
        layouts: &[IDWriteTextLayout],
    ) -> windows::core::Result<()> {
        unsafe {
            let foreground = target.CreateSolidColorBrush(&color([245, 245, 245]), None)?;
            let background = target.CreateSolidColorBrush(&color([40, 40, 43]), None)?;
            let border = target.CreateSolidColorBrush(&color([72, 72, 77]), None)?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            target.BeginDraw();
            target.Clear(Some(&D2D1_COLOR_F::default()));
            target.FillRoundedRectangle(card, &background);
            target.DrawRoundedRectangle(card, &border, 1.0, None);
            let mut top = 0.0;
            for (item, layout) in items.iter().zip(layouts) {
                self.symbol(target, &foreground, item, top);
                let origin = Vector2::new(TEXT_LEFT, top);
                target.DrawTextLayout(origin, layout, &foreground, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                top += HEIGHT;
            }
            target.EndDraw(None, None)
        }
    }

    #[allow(unsafe_code)]
    fn symbol(
        &self,
        target: &ID2D1DCRenderTarget,
        foreground: &ID2D1SolidColorBrush,
        item: &NoticeItem,
        top: f32,
    ) {
        let point = |(x, y)| Vector2::new(14.0 + x * 1.4, top + 14.2 + y * 1.4);
        for path in item.symbol.paths() {
            for segment in path.windows(2) {
                let start = point(segment[0]);
                let end = point(segment[1]);
                unsafe { target.DrawLine(start, end, foreground, 1.8, &self.strokes) };
            }
        }
    }
}

fn invalid_size() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid OSD dimensions")
}

fn pixels(value: f32) -> io::Result<i32> {
    value
        .ceil()
        .to_i32()
        .filter(|n| *n > 0)
        .ok_or_else(invalid_size)
}

fn card(size: SIZE, scale: f32) -> io::Result<D2D1_ROUNDED_RECT> {
    Ok(D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: 0.5,
            top: 0.5,
            right: size.cx.to_f32().ok_or_else(invalid_size)? / scale - 0.5,
            bottom: size.cy.to_f32().ok_or_else(invalid_size)? / scale - 0.5,
        },
        radiusX: 9.0,
        radiusY: 9.0,
    })
}

fn color(rgb: [u8; 3]) -> D2D1_COLOR_F {
    let [r, g, b] = rgb.map(|channel| f32::from(channel) / 255.0);
    D2D1_COLOR_F { r, g, b, a: 1.0 }
}
