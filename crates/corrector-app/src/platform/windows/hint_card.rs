//! What the hint looks like: the corrected text, and the keys that apply it.

use std::ops::Range;

use windows::Win32::Foundation::{COLORREF, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::{BOOL, PCWSTR, Result, w};
use windows_numerics::Vector2;

use crate::platform::HintContent;

// In points of 1/96 inch.
const MAX_TEXT_WIDTH: f32 = 480.0;
const MAX_LINES: usize = 10;
const PADDING_X: f32 = 14.0;
const PADDING_Y: f32 = 10.0;
const TEXT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = 22.0;
/// How far the highlight reaches beyond a fixed word.
const HIGHLIGHT: f32 = 2.0;
const KEY_TEXT_SIZE: f32 = 11.0;
const KEY_HEIGHT: f32 = 20.0;
const KEY_PADDING: f32 = 6.0;
const KEY_GAP: f32 = 4.0;
/// Between the text and the keys, beside each other or one below the other.
const GAP_BESIDE: f32 = 18.0;
const GAP_BELOW: f32 = 8.0;
const CORNER: f32 = 4.0;
const LABEL: &str = "to fix";

struct Colours {
    background: u32,
    border: u32,
    /// Unchanged text is quieter than the fixes.
    text: u32,
    key: u32,
    key_border: u32,
    key_text: u32,
    accent: u32,
    highlight: f32,
}

impl Colours {
    fn of_system() -> Self {
        // Windows derives shades of the accent colour that are readable on dark and on light.
        let shade = |index: usize, usual: u32| {
            accent_palette()
                .map_or(usual, |p| u32::from_be_bytes([0, p[index * 4], p[index * 4 + 1], p[index * 4 + 2]]))
        };
        if uses_dark_apps() { Self::dark(shade(0, 0x99EBFF)) } else { Self::light(shade(5, 0x003E92)) }
    }

    fn dark(accent: u32) -> Self {
        Self {
            background: 0x2C2C2C,
            border: 0x454545,
            text: 0xC9C9C9,
            key: 0x3A3A3A,
            key_border: 0x505050,
            key_text: 0xB8B8B8,
            accent,
            highlight: 0.16,
        }
    }

    fn light(accent: u32) -> Self {
        Self {
            background: 0xFBFBFB,
            border: 0xD6D6D6,
            text: 0x4A4A4A,
            key: 0xF1F1F1,
            key_border: 0xD2D2D2,
            key_text: 0x5E5E5E,
            accent,
            highlight: 0.10,
        }
    }
}

struct Key {
    text: IDWriteTextLayout,
    area: D2D_RECT_F,
}

/// Where everything goes. Everything but `size` is in points.
pub struct Card {
    /// In pixels.
    pub size: SIZE,
    dpi: f32,
    colours: Colours,
    text: IDWriteTextLayout,
    fixed: Vec<Range<u32>>,
    keys: Vec<Key>,
    label: IDWriteTextLayout,
    label_at: Vector2,
}

impl Card {
    pub fn new(content: &HintContent, dpi: u32) -> Result<Self> {
        Self::with_colours(content, dpi, Colours::of_system())
    }

    fn with_colours(content: &HintContent, dpi: u32, colours: Colours) -> Result<Self> {
        let fonts = Fonts::new()?;
        let mut text = Vec::new();
        let mut fixed = Vec::new();
        for piece in &content.preview {
            let start = text.len();
            text.extend(piece.text.encode_utf16());
            if piece.is_fixed {
                let spaces = piece.text.len() - piece.text.trim_end().len();
                fixed.push(start as u32..(text.len() - spaces) as u32);
            }
        }
        let layout = fonts.wrapped(&mut text)?;
        let measured = measure(&layout)?;

        let mut keys = Vec::new();
        let mut x = 0.0;
        for name in content.hotkey.split('+') {
            let text = fonts.line(name, &fonts.key)?;
            let width = (measure(&text)?.widthIncludingTrailingWhitespace + 2.0 * KEY_PADDING).max(KEY_HEIGHT).ceil();
            keys.push(Key { text, area: D2D_RECT_F { left: x, top: 0.0, right: x + width, bottom: KEY_HEIGHT } });
            x += width + KEY_GAP;
        }
        let label = fonts.line(LABEL, &fonts.label)?;
        let label_size = measure(&label)?;
        let label_x = x + 2.0;
        let keys_width = label_x + label_size.width;

        let is_beside = measured.lineCount == 1 && measured.width + GAP_BESIDE + keys_width <= MAX_TEXT_WIDTH;
        let text_width = measured.width.ceil();
        let (left, top, width, height) = if is_beside {
            let left = PADDING_X + text_width + GAP_BESIDE;
            (left, PADDING_Y + (LINE_HEIGHT - KEY_HEIGHT) / 2.0, left + keys_width, LINE_HEIGHT)
        } else {
            let below = measured.height + GAP_BELOW;
            (PADDING_X, PADDING_Y + below, PADDING_X + text_width.max(keys_width), below + KEY_HEIGHT)
        };
        for Key { area, .. } in &mut keys {
            *area = D2D_RECT_F { left: area.left + left, top, right: area.right + left, bottom: top + KEY_HEIGHT };
        }
        let scale = dpi as f32 / 96.0;
        let pixels = |points: f32| (points * scale).ceil() as i32;
        Ok(Self {
            size: SIZE { cx: pixels(width + PADDING_X), cy: pixels(height + 2.0 * PADDING_Y) },
            dpi: dpi as f32,
            colours,
            text: layout,
            fixed: fixed.into_iter().filter(|range| range.end <= text.len() as u32).collect(),
            keys,
            label,
            label_at: Vector2 { X: left + label_x, Y: top + (KEY_HEIGHT - label_size.height) / 2.0 },
        })
    }

    pub fn border(&self) -> COLORREF {
        let [_, red, green, blue] = self.colours.border.to_be_bytes();
        COLORREF(u32::from_be_bytes([0, blue, green, red]))
    }

    pub fn draw(&self, canvas: HDC) -> Result<()> {
        let colours = &self.colours;
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                dpiX: self.dpi,
                dpiY: self.dpi,
                ..Default::default()
            })?;
            target.BindDC(canvas, &RECT { left: 0, top: 0, right: self.size.cx, bottom: self.size.cy })?;
            let brush = |rgb: u32, alpha: f32| target.CreateSolidColorBrush(&colour(rgb, alpha), None);
            let (text, accent) = (brush(colours.text, 1.0)?, brush(colours.accent, 1.0)?);
            let highlight = brush(colours.accent, colours.highlight)?;
            let (key, key_border) = (brush(colours.key, 1.0)?, brush(colours.key_border, 1.0)?);
            let key_text = brush(colours.key_text, 1.0)?;

            target.BeginDraw();
            target.Clear(Some(&colour(colours.background, 1.0)));
            for range in &self.fixed {
                let characters = DWRITE_TEXT_RANGE { startPosition: range.start, length: range.end - range.start };
                self.text.SetDrawingEffect(&accent, characters)?;
                for area in self.areas(range)? {
                    target.FillRoundedRectangle(&rounded(area), &highlight);
                }
            }
            let origin = Vector2 { X: PADDING_X, Y: PADDING_Y };
            target.DrawTextLayout(origin, &self.text, &text, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);

            for Key { text, area } in &self.keys {
                target.FillRoundedRectangle(&rounded(*area), &key);
                // On the middle of a pixel, so that it is sharp.
                let line = D2D_RECT_F {
                    left: area.left + 0.5,
                    top: area.top + 0.5,
                    right: area.right - 0.5,
                    bottom: area.bottom - 0.5,
                };
                target.DrawRoundedRectangle(&rounded(line), &key_border, 1.0, None);
                let size = measure(text)?;
                let origin = Vector2 {
                    X: area.left + (area.right - area.left - size.width) / 2.0,
                    Y: area.top + (KEY_HEIGHT - size.height) / 2.0 - 0.5,
                };
                target.DrawTextLayout(origin, text, &key_text, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
            target.DrawTextLayout(self.label_at, &self.label, &key_text, D2D1_DRAW_TEXT_OPTIONS_NONE);
            target.EndDraw(None, None)
        }
    }

    /// What to highlight: one area for each line the characters are on.
    fn areas(&self, range: &Range<u32>) -> Result<Vec<D2D_RECT_F>> {
        let mut found = vec![DWRITE_HIT_TEST_METRICS::default(); MAX_LINES + 1];
        let mut count = 0;
        let length = range.end - range.start;
        unsafe {
            self.text.HitTestTextRange(range.start, length, PADDING_X, PADDING_Y, Some(&mut found), &mut count)?;
        }
        found.truncate(count as usize);
        Ok(found
            .iter()
            .map(|area| D2D_RECT_F {
                left: area.left - HIGHLIGHT,
                top: area.top + 1.5,
                right: area.left + area.width + HIGHLIGHT,
                bottom: area.top + area.height - 1.5,
            })
            .collect())
    }
}

fn rounded(rect: D2D_RECT_F) -> D2D1_ROUNDED_RECT {
    D2D1_ROUNDED_RECT { rect, radiusX: CORNER, radiusY: CORNER }
}

fn colour(rgb: u32, alpha: f32) -> D2D1_COLOR_F {
    let [_, r, g, b] = rgb.to_be_bytes().map(|part| f32::from(part) / 255.0);
    D2D1_COLOR_F { r, g, b, a: alpha }
}

fn measure(layout: &IDWriteTextLayout) -> Result<DWRITE_TEXT_METRICS> {
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe { layout.GetMetrics(&mut metrics)? };
    Ok(metrics)
}

struct Fonts {
    factory: IDWriteFactory,
    text: IDWriteTextFormat,
    key: IDWriteTextFormat,
    label: IDWriteTextFormat,
}

impl Fonts {
    fn new() -> Result<Self> {
        unsafe {
            let factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let mut installed = None;
            factory.GetSystemFontCollection(&mut installed, false)?;
            let is_installed = |name: PCWSTR| {
                let (mut index, mut exists) = (0, BOOL(0));
                let found = installed.as_ref().map(|fonts| fonts.FindFamilyName(name, &mut index, &mut exists));
                matches!(found, Some(Ok(()))) && exists.as_bool()
            };
            // The first one comes with Windows 11.
            let family = [w!("Segoe UI Variable Text"), w!("Segoe UI")].into_iter().find(|name| is_installed(*name));
            let format = |size: f32, weight: DWRITE_FONT_WEIGHT| {
                let (style, stretch) = (DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL);
                factory.CreateTextFormat(family.unwrap_or(w!("Segoe UI")), None, weight, style, stretch, size, w!(""))
            };
            let text = format(TEXT_SIZE, DWRITE_FONT_WEIGHT_NORMAL)?;
            text.SetLineSpacing(DWRITE_LINE_SPACING_METHOD_UNIFORM, LINE_HEIGHT, LINE_HEIGHT * 0.72)?;
            let key = format(KEY_TEXT_SIZE, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let label = format(KEY_TEXT_SIZE + 1.0, DWRITE_FONT_WEIGHT_NORMAL)?;
            Ok(Self { text, key, label, factory })
        }
    }

    fn line(&self, text: &str, format: &IDWriteTextFormat) -> Result<IDWriteTextLayout> {
        let text: Vec<u16> = text.encode_utf16().collect();
        unsafe { self.factory.CreateTextLayout(&text, format, 1000.0, 100.0) }
    }

    /// Cuts `text` off if it needs too many lines.
    fn wrapped(&self, text: &mut Vec<u16>) -> Result<IDWriteTextLayout> {
        let layout =
            |text: &[u16]| unsafe { self.factory.CreateTextLayout(text, &self.text, MAX_TEXT_WIDTH, f32::MAX) };
        let whole = layout(text)?;
        let count = measure(&whole)?.lineCount as usize;
        if count <= MAX_LINES {
            return Ok(whole);
        }
        let mut lines = vec![DWRITE_LINE_METRICS::default(); count];
        unsafe { whole.GetLineMetrics(Some(&mut lines), &mut 0)? };
        let end: u32 = lines[..MAX_LINES].iter().map(|line| line.length).sum();
        text.truncate((end as usize).saturating_sub(3));
        text.push('\u{2026}' as u16);
        layout(text)
    }
}

fn uses_dark_apps() -> bool {
    let (mut is_light, mut size) = (1u32, size_of::<u32>() as u32);
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
    let value = (&raw mut is_light).cast();
    let name = w!("AppsUseLightTheme");
    let result =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_DWORD, None, Some(value), Some(&mut size)) };
    result.is_ok() && is_light == 0
}

/// Shades of the user's accent colour from light to dark, four bytes each.
fn accent_palette() -> Option<[u8; 32]> {
    let mut palette = [0; 32];
    let mut size = palette.len() as u32;
    let key = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Accent");
    let value = (&raw mut palette).cast();
    let name = w!("AccentPalette");
    let result =
        unsafe { RegGetValueW(HKEY_CURRENT_USER, key, name, RRF_RT_REG_BINARY, None, Some(value), Some(&mut size)) };
    (result.is_ok() && size as usize == palette.len()).then_some(palette)
}

#[cfg(test)]
mod tests {
    use corrector_core::Piece;
    use windows::Win32::Graphics::Gdi::*;

    use super::*;
    use crate::platform::Bounds;

    /// `[` and `]` stand around the fixes.
    fn content(text: &str, hotkey: &str) -> HintContent {
        let pieces = text.split(['[', ']']).enumerate();
        let preview = pieces.map(|(i, text)| Piece { text: text.into(), is_fixed: i % 2 == 1 }).collect();
        HintContent { hotkey: hotkey.into(), preview, caret: Bounds { left: 0, top: 0, right: 0, bottom: 0 } }
    }

    #[test]
    fn a_very_long_text_is_cut_off() {
        let card = Card::new(&content(&"[word] and more ".repeat(400), "Ctrl+Space"), 96).unwrap();
        assert!(card.size.cy < 300 && card.size.cx < 520);
        assert!(!card.fixed.is_empty());
    }

    /// Run with `--ignored` to look at the hint. The pictures are in the folder that CORRECTOR_PICTURES names.
    #[test]
    #[ignore = "makes pictures"]
    fn pictures() {
        let folder = std::env::var("CORRECTOR_PICTURES").unwrap();
        let accent = |index: usize| {
            let p = accent_palette().unwrap();
            u32::from_be_bytes([0, p[index * 4], p[index * 4 + 1], p[index * 4 + 2]])
        };
        let long = "[Hola]. ¿[Qué] tal? Te escribo por que ayer [hablé] con mi hermano … no sabemos a donde ir porque \
                    [él] quiere ir [a la] playa pero yo prefiero la montaña";
        for (name, text, hotkey) in [
            ("short", "I got a letter [from] my friend", "Ctrl+Space"),
            ("comma", "Hello[,] can you help me[?]", "F8"),
            ("long", long, "Ctrl+Space"),
        ] {
            for (theme, colours) in [("dark", Colours::dark(accent(0))), ("light", Colours::light(accent(5)))] {
                let card = Card::with_colours(&content(text, hotkey), 144, colours).unwrap();
                save(&card, &format!("{folder}/{name}-{theme}.bmp"));
            }
        }
    }

    fn save(card: &Card, path: &str) {
        let SIZE { cx, cy } = card.size;
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: cx,
            biHeight: -cy,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let length = (cx * cy * 4) as usize;
        let mut file = b"BM".to_vec();
        file.extend((54 + length as u32).to_le_bytes());
        file.extend([0; 4]);
        file.extend(54u32.to_le_bytes());
        unsafe {
            file.extend(std::slice::from_raw_parts((&raw const header).cast::<u8>(), 40));
            let canvas = CreateCompatibleDC(None);
            let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
            let mut pixels = std::ptr::null_mut();
            let bitmap = CreateDIBSection(Some(canvas), &info, DIB_RGB_COLORS, &mut pixels, None, 0).unwrap();
            SelectObject(canvas, bitmap.into());
            card.draw(canvas).unwrap();
            let _ = GdiFlush();
            file.extend(std::slice::from_raw_parts(pixels.cast::<u8>(), length));
            let _ = DeleteDC(canvas);
            let _ = DeleteObject(bitmap.into());
        }
        std::fs::write(path, file).unwrap();
    }
}
