use super::{Painter, Surface};
use crate::notices::{Notice, NoticeItem, StatusSymbol};
use crate::osd::{setup, show};
use domain::preferences::{OsdMonitor, OsdPosition};
use std::{fs, io, path::Path, slice};
use windows_sys::Win32::{
    Graphics::Gdi::GdiFlush,
    UI::WindowsAndMessaging::{DestroyWindow, IsWindowVisible},
};

const CASES: [(&str, &str, StatusSymbol); 6] = [
    ("quiet", "Тихий", StatusSymbol::Quiet),
    ("balanced", "Сбалансированный", StatusSymbol::Balanced),
    ("performance", "Производительный", StatusSymbol::Turbo),
    ("microphone", "Микрофон включён", StatusSymbol::Microphone),
    (
        "microphone-muted",
        "Микрофон отключён",
        StatusSymbol::MicrophoneMuted,
    ),
    ("refresh", "165 Гц", StatusSymbol::Display),
];

#[test]
fn renders_symbols_at_multiple_display_scales() -> io::Result<()> {
    check_frames(&Painter::new().map_err(io::Error::other)?, None)
}

fn check_frames(painter: &Painter, output: Option<&Path>) -> io::Result<()> {
    for dpi in [96, 144, 192] {
        for (id, label, symbol) in CASES {
            let item = NoticeItem {
                text: label.into(),
                symbol,
            };
            let frame = painter.draw(&[item], dpi, 1024)?;
            assert_eq!(frame.size.cy, 48 * i32::from(dpi) / 96);
            let pixels = frame_pixels(&frame);
            check_ink(pixels, usize::try_from(frame.size.cx).unwrap(), dpi, id);
            if let Some(output) = output {
                fs::create_dir_all(output)?;
                save(&output.join(format!("{id}-{dpi}.ppm")), &frame, pixels)?;
            }
        }
    }
    Ok(())
}

#[allow(unsafe_code)]
fn frame_pixels(frame: &Surface) -> &[u32] {
    let count = usize::try_from(frame.size.cx * frame.size.cy).unwrap();
    // The DIB belongs to this frame, including while its pixels are inspected.
    unsafe {
        GdiFlush();
        slice::from_raw_parts(frame.pixels, count)
    }
}

fn check_ink(pixels: &[u32], width: usize, dpi: u16, id: &str) {
    let dpi = usize::from(dpi);
    assert_eq!(pixels[0] >> 24, 0, "{id} needs transparent corners");
    let count_ink = |left, right| {
        pixels
            .chunks_exact(width)
            .flat_map(|row| &row[left * dpi / 96..right * dpi / 96])
            .filter(|&&pixel| pixel & 0xff > 0xa0)
            .count()
    };
    assert!(count_ink(14, 34) > 40, "{id} needs a visible icon");
    assert!(count_ink(46, 112) > 40, "{id} needs a visible label");
}

fn save(path: &Path, frame: &Surface, pixels: &[u32]) -> io::Result<()> {
    let mut ppm = format!("P6\n{} {}\n255\n", frame.size.cx, frame.size.cy).into_bytes();
    for &pixel in pixels {
        let backdrop = 28 * (255 - (pixel >> 24)) / 255;
        let [_, red, green, blue] = pixel.to_be_bytes();
        let gray = u8::try_from(backdrop).unwrap();
        ppm.extend([red, green, blue].map(|channel| channel.saturating_add(gray)));
    }
    fs::write(path, ppm)
}

fn combined_notice() -> Notice {
    Notice {
        items: vec![
            NoticeItem {
                text: "Сбалансированный".into(),
                symbol: StatusSymbol::Balanced,
            },
            NoticeItem {
                text: "165 Гц".into(),
                symbol: StatusSymbol::Display,
            },
        ],
        position: OsdPosition::default(),
        monitor: OsdMonitor::default(),
        visible: true,
        sound: false,
    }
}

#[test]
#[ignore = "requires a private Windows desktop"]
#[allow(unsafe_code)]
fn native_osd_draws_status_symbols_at_display_scale() -> io::Result<()> {
    let output = std::env::var_os("KOBA_OSD_CAPTURE_DIR").map(std::path::PathBuf::from);
    let (window, painter) = setup()?;
    let result = check_frames(&painter, output.as_deref())
        .and_then(|()| show(window, &painter, &combined_notice()));
    if result.is_ok() {
        assert_ne!(unsafe { IsWindowVisible(window) }, 0);
    }
    unsafe { DestroyWindow(window) };
    result
}
