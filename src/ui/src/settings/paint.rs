//! Direct2D owner drawing for the native preferences dialog.
use super::*;
use crate::renderer::rgb_to_colorf;
use windows::core::Result;
use windows::Win32::Graphics::Direct2D::{Common::*, *};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::UI::Controls::{DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_SELECTED};
use windows::Win32::UI::HiDpi::GetDpiForWindow;

const INK: u32 = 0x192E29;
const MUTED: u32 = 0x596F69;
const GREEN: u32 = 0x007A54;
const PAPER: u32 = 0xFFFFFF;
const PALE: u32 = 0xE8F6F0;
const SOFT: u32 = 0xF2F6F5;

pub(super) struct Painter {
    write: IDWriteFactory,
    rt: ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    heading: IDWriteTextFormat,
    title: IDWriteTextFormat,
    body: IDWriteTextFormat,
    strong: IDWriteTextFormat,
    small: IDWriteTextFormat,
    button: IDWriteTextFormat,
    right: IDWriteTextFormat,
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

impl Painter {
    pub fn new() -> Result<Self> {
        unsafe {
            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let rt = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_IGNORE,
                },
                ..Default::default()
            })?;
            let brush = rt.CreateSolidColorBrush(&rgb_to_colorf(INK, 1.0), None)?;
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let font = |size, weight, align| -> Result<IDWriteTextFormat> {
                let fmt = write.CreateTextFormat(
                    w!("Segoe UI"),
                    None,
                    weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    w!("en-US"),
                )?;
                fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                fmt.SetTextAlignment(align)?;
                let dots = write.CreateEllipsisTrimmingSign(&fmt)?;
                fmt.SetTrimming(
                    &DWRITE_TRIMMING {
                        granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                        ..Default::default()
                    },
                    &dots,
                )?;
                Ok(fmt)
            };
            let semibold = DWRITE_FONT_WEIGHT_SEMI_BOLD;
            let normal = DWRITE_FONT_WEIGHT_NORMAL;
            let left = DWRITE_TEXT_ALIGNMENT_LEADING;
            Ok(Self {
                rt,
                brush,
                heading: font(22., semibold, left)?,
                title: font(16., semibold, left)?,
                body: font(13., normal, left)?,
                strong: font(13., semibold, left)?,
                small: font(12., normal, left)?,
                button: font(13., semibold, DWRITE_TEXT_ALIGNMENT_CENTER)?,
                right: font(12., normal, DWRITE_TEXT_ALIGNMENT_TRAILING)?,
                write,
            })
        }
    }
    fn text(&self, text: &str, fmt: &IDWriteTextFormat, color: u32, area: D2D_RECT_F) {
        unsafe {
            self.brush.SetColor(&rgb_to_colorf(color, 1.));
            self.rt.DrawText(
                &text.encode_utf16().collect::<Vec<_>>(),
                fmt,
                &area,
                &self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }
    fn fill(&self, area: D2D_RECT_F, r: f32, color: u32) {
        unsafe {
            self.brush.SetColor(&rgb_to_colorf(color, 1.));
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: area,
                    radiusX: r,
                    radiusY: r,
                },
                &self.brush,
            );
        }
    }

    fn preview(&self, hwnd: HWND, w: f32, h: f32) {
        self.fill(rect(0., 0., w, h), 9., SOFT);
        let vertical = index(hwnd, SKIN) == 0;
        let row = h / 3.;
        let cols = index(hwnd, COLUMNS) + 5;
        let gloss = checked(hwnd, DETAILS);
        let bold = checked(hwnd, HIGHLIGHT);
        let words = [
            "test",
            "testing",
            "tested",
            "tester",
            "tests",
            "testify",
            "testers",
            "testable",
            "testament",
        ];
        let n = if vertical { 3 } else { cols };
        let stride = (w - 16.) / n as f32;
        // Mirror the two real layouts using English-only sample data.
        for (i, word) in words.iter().take(n).enumerate() {
            let (x, y, width) = if vertical {
                (8., i as f32 * row, w - 16.)
            } else {
                (
                    8. + i as f32 * stride,
                    if gloss { h * 0.14 } else { row },
                    stride,
                )
            };
            let active = i == 1;
            if active {
                self.fill(rect(x, y + 1., width, row - 2.), 5., 0xD8F1E6);
            }
            let color = if active { GREEN } else { INK };
            self.text(
                &(i + 1).to_string(),
                &self.small,
                if active { GREEN } else { MUTED },
                rect(x + 5., y, 10., row),
            );
            let sample = if !vertical && n >= 8 {
                [
                    "in", "into", "ink", "inn", "inch", "info", "input", "index", "inlet",
                ][i]
            } else {
                word
            };
            let prefix = if !vertical && n >= 8 { 2 } else { 4 };
            unsafe {
                let text = sample.encode_utf16().collect::<Vec<_>>();
                if let Ok(layout) =
                    self.write
                        .CreateTextLayout(&text, &self.body, (width - 20.).max(1.), row)
                {
                    if bold && text.len() > prefix {
                        let _ = layout.SetFontWeight(
                            DWRITE_FONT_WEIGHT_BOLD,
                            DWRITE_TEXT_RANGE {
                                startPosition: prefix as u32,
                                length: (text.len() - prefix) as u32,
                            },
                        );
                    }
                    self.brush.SetColor(&rgb_to_colorf(color, 1.));
                    self.rt.DrawTextLayout(
                        D2D_POINT_2F { x: x + 18., y },
                        &layout,
                        &self.brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
            }
            if vertical && gloss {
                let notes = [
                    "/test/   n.   An examination",
                    "/ˈtestɪŋ/   n.   A process of evaluation",
                    "/ˈtestɪd/   adj.   Tried and proven",
                ];
                self.text(
                    notes[i],
                    &self.small,
                    if active { GREEN } else { MUTED },
                    rect(x + 98., y, width - 104., row),
                );
            }
        }
        if !vertical && gloss {
            self.fill(rect(13., h * 0.54, w - 26., 1.), 0., 0xDFE8E5);
            self.text(
                if n >= 8 {
                    "/ˈɪntuː/   prep.   To the inside of"
                } else {
                    "/ˈtestɪŋ/   n.   A process of evaluation"
                },
                &self.small,
                MUTED,
                rect(14., h * 0.55, w - 28., h * 0.41),
            );
        }
    }

    pub fn draw(&self, hwnd: HWND, item: &DRAWITEMSTRUCT, state: &State) -> Result<()> {
        let id = item.CtlID as i32;
        let selected = item.itemState.0 & ODS_SELECTED.0 != 0;
        let disabled = item.itemState.0 & ODS_DISABLED.0 != 0;
        let focus = item.itemState.0 & ODS_FOCUS.0 != 0;
        unsafe {
            self.rt.BindDC(item.hDC, &item.rcItem)?;
            let dpi = GetDpiForWindow(hwnd).max(72) as f32;
            self.rt.SetDpi(dpi, dpi);
            self.rt.BeginDraw();
            self.rt.Clear(Some(&rgb_to_colorf(PAPER, 1.)));
        }
        let size = unsafe { self.rt.GetSize() };
        let (w, h) = (size.width, size.height);
        let all = rect(0., 0., w, h);
        match id {
            1100 => {
                self.text("Preferences", &self.heading, INK, all);
                self.text(
                    concat!("HallelujahIME    v", env!("CARGO_PKG_VERSION")),
                    &self.right,
                    MUTED,
                    all,
                );
            }
            SKIN | COLUMNS | POSITION => {
                let i = if item.itemID == u32::MAX {
                    index(hwnd, id)
                } else {
                    item.itemID as usize
                };
                if selected || focus {
                    self.fill(all, 3., PALE);
                }
                if disabled {
                    self.fill(all, 2., SOFT);
                }
                let fg = if disabled { MUTED } else { INK };
                if id == SKIN {
                    self.fill(rect(7., (h - 12.) * 0.5, 12., 12.), 4., 0x00A26B);
                    if let Some(name) = SKINS.get(i) {
                        self.text(name, &self.strong, fg, rect(26., 0., w - 28., h));
                    }
                } else {
                    self.text(
                        &(i + if id == POSITION { 1 } else { 5 }).to_string(),
                        &self.button,
                        fg,
                        all,
                    );
                }
            }
            PREVIEW => self.preview(hwnd, w, h),
            1102 => {
                self.text("Substitutions", &self.title, INK, rect(0., 0., w, h * 0.54));
                self.text(
                    "Expand a shortcut into a word or phrase.",
                    &self.small,
                    MUTED,
                    rect(0., h * 0.53, w, h * 0.47),
                );
            }
            1103 => {
                self.fill(all, 5., SOFT);
                self.text(
                    "Shortcut",
                    &self.strong,
                    MUTED,
                    rect(10., 0., w * 0.27 - 12., h),
                );
                self.text(
                    "Expansion",
                    &self.strong,
                    MUTED,
                    rect(w * 0.27 + 6., 0., w * 0.73 - 10., h),
                );
            }
            1104 => self.fill(rect(0., 0., w, 1.), 0., 0xE1EAE6),
            ROWS => {
                let data = state.draft.borrow();
                if let Some((shortcut, expansion)) = data.get(item.itemID as usize) {
                    if selected || focus {
                        self.fill(all, 5., if selected { PALE } else { SOFT });
                    }
                    self.text(
                        shortcut,
                        &self.strong,
                        GREEN,
                        rect(10., 0., w * 0.27 - 12., h),
                    );
                    self.text(
                        expansion,
                        &self.body,
                        INK,
                        rect(w * 0.27 + 6., 0., w * 0.73 - 10., h),
                    );
                } else if data.is_empty() {
                    self.text(
                        "No substitutions yet",
                        &self.small,
                        MUTED,
                        rect(10., 0., w - 20., h),
                    );
                }
            }
            _ => {
                let (label, fg, bg) = match id {
                    ADD => ("Add", GREEN, PALE),
                    REMOVE => ("Remove", 0xA43232, 0xFFF1EF),
                    1 => ("Save", PAPER, GREEN),
                    _ => ("Cancel", INK, SOFT),
                };
                if focus {
                    self.fill(all, 8., 0x65BEA0);
                }
                let inset = if focus { 2. } else { 0. };
                self.fill(
                    rect(inset, inset, w - 2. * inset, h - 2. * inset),
                    6.,
                    if disabled {
                        SOFT
                    } else if selected {
                        0x125E47
                    } else {
                        bg
                    },
                );
                self.text(
                    label,
                    &self.button,
                    if disabled {
                        0x899692
                    } else if selected {
                        PAPER
                    } else {
                        fg
                    },
                    all,
                );
            }
        }
        unsafe { self.rt.EndDraw(None, None) }
    }
}
