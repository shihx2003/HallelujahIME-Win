//! Direct2D 1.1 + DirectWrite candidate window renderer with cached brushes and text layouts.

use hallelujah_protocol::PanelSnapshot;
use windows::core::{w, Interface, Result as WinResult};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1RenderTarget,
    ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_OPTIONS,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteInlineObject, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::layout::{compute_panel_layout, format_annotation, PanelLayout, FOOTER_PADDING_X};
use crate::Theme;

const WORD_FONT_SIZE: f32 = 15.0;
const NUMBER_FONT_SIZE: f32 = 12.0;
const DETAIL_FONT_SIZE: f32 = 14.0;
const NUMBER_GAP_DIP: f32 = 5.0;

/// Convert `0xRRGGBB` hex color + alpha into Direct2D `D2D1_COLOR_F`.
pub(crate) fn rgb_to_colorf(hex: u32, alpha: f32) -> D2D1_COLOR_F {
    let r = ((hex >> 16) & 0xFF) as f32 / 255.0;
    let g = ((hex >> 8) & 0xFF) as f32 / 255.0;
    let b = (hex & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r, g, b, a: alpha }
}

/// Convert `0xRRGGBB` hex color into Win32 `COLORREF` (`0x00BBGGRR`).
pub(crate) fn rgb_to_colorref(hex: u32) -> u32 {
    let r = (hex >> 16) & 0xFF;
    let g = (hex >> 8) & 0xFF;
    let b = hex & 0xFF;
    (b << 16) | (g << 8) | r
}

/// Linearly blend two `0xRRGGBB` colors (`t = 0.0` => `a`, `t = 1.0` => `b`).
fn lerp_rgb(a: u32, b: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> u32 {
        let ca = ((a >> shift) & 0xFF) as f32;
        let cb = ((b >> shift) & 0xFF) as f32;
        (ca + (cb - ca) * t).round().clamp(0.0, 255.0) as u32
    };
    (mix(16) << 16) | (mix(8) << 8) | mix(0)
}

fn to_utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn completion_range(word: &str, prefix: &str) -> Option<DWRITE_TEXT_RANGE> {
    if prefix.is_empty()
        || !prefix.is_ascii()
        || word.len() <= prefix.len()
        || !word.get(..prefix.len())?.eq_ignore_ascii_case(prefix)
    {
        return None;
    }
    Some(DWRITE_TEXT_RANGE {
        startPosition: prefix.len() as u32,
        length: word[prefix.len()..].encode_utf16().count() as u32,
    })
}

// Assign Chinese glyphs explicitly instead of relying on the host locale's fallback.
// DirectWrite positions are UTF-16 units, including supplementary characters.
fn style_chinese_range(
    layout: &IDWriteTextLayout,
    text: &str,
    offset_utf16: u32,
    size: f32,
) -> WinResult<()> {
    let mut start = None;
    let mut pos = offset_utf16;
    for ch in text.chars().chain(std::iter::once('\0')) {
        if matches!(ch as u32, 0x3000..=0x303f|0x3400..=0x9fff|0xf900..=0xfaff|0xff01..=0xff60|0x20000..=0x323af)
        {
            start.get_or_insert(pos);
        } else if let Some(first) = start.take() {
            let range = DWRITE_TEXT_RANGE {
                startPosition: first,
                length: pos - first,
            };
            unsafe {
                layout.SetFontFamilyName(w!("Microsoft YaHei UI"), range)?;
                layout.SetFontSize(size, range)?;
            }
        }
        pos += ch.len_utf16() as u32;
    }
    Ok(())
}

fn style_chinese(layout: &IDWriteTextLayout, text: &str, size: f32) -> WinResult<()> {
    style_chinese_range(layout, text, 0, size)
}

struct CachedBrushes {
    border: ID2D1SolidColorBrush,
    word: ID2D1SolidColorBrush,
    word_active: ID2D1SolidColorBrush,
    number: ID2D1SolidColorBrush,
    number_active: ID2D1SolidColorBrush,
    pill: ID2D1SolidColorBrush,
    pill_hover: ID2D1SolidColorBrush,
    annotation: ID2D1SolidColorBrush,
}

impl CachedBrushes {
    fn create(rt: &ID2D1RenderTarget, theme: &Theme) -> WinResult<Self> {
        let hover_hex = lerp_rgb(theme.background, theme.pill, 0.55);
        // SAFETY: `rt` is a valid live render target on the UI thread.
        unsafe {
            Ok(Self {
                border: rt.CreateSolidColorBrush(&rgb_to_colorf(theme.border, 1.0), None)?,
                word: rt.CreateSolidColorBrush(&rgb_to_colorf(theme.word, 1.0), None)?,
                word_active: rt
                    .CreateSolidColorBrush(&rgb_to_colorf(theme.word_active, 1.0), None)?,
                number: rt.CreateSolidColorBrush(&rgb_to_colorf(theme.number, 1.0), None)?,
                number_active: rt
                    .CreateSolidColorBrush(&rgb_to_colorf(theme.number_active, 1.0), None)?,
                pill: rt.CreateSolidColorBrush(&rgb_to_colorf(theme.pill, 1.0), None)?,
                pill_hover: rt.CreateSolidColorBrush(&rgb_to_colorf(hover_hex, 1.0), None)?,
                annotation: rt.CreateSolidColorBrush(&rgb_to_colorf(theme.word, 1.0), None)?,
            })
        }
    }
}

pub(crate) struct CachedCellVisual {
    pub(crate) word_layout: IDWriteTextLayout,
    pub(crate) digit_layout: Option<IDWriteTextLayout>,
}

#[derive(Default)]
pub(crate) struct CachedScene {
    pub(crate) vertical: bool,
    pub(crate) layout: PanelLayout,
    pub(crate) cells: Vec<CachedCellVisual>,
    pub(crate) footer_layout: Option<IDWriteTextLayout>,
}

struct SharedFormats {
    dwrite_factory: IDWriteFactory,
    word_fmt: IDWriteTextFormat,
    word_trim_sign: IDWriteInlineObject,
    number_fmt: IDWriteTextFormat,
    detail_fmt: IDWriteTextFormat,
    number_gutter_dip: f32,
}

struct DrawOptions {
    origin: D2D_POINT_2F,
    hovered_index: Option<usize>,
    draw_border: bool,
    clear_target: bool,
}

impl SharedFormats {
    fn new(dwrite_factory: IDWriteFactory) -> WinResult<Self> {
        // SAFETY: DirectWrite factory is a valid shared COM object on the UI thread.
        unsafe {
            let word_fmt = dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                WORD_FONT_SIZE,
                w!("en-US"),
            )?;
            word_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            word_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            word_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;

            let word_trim_sign = dwrite_factory.CreateEllipsisTrimmingSign(&word_fmt)?;
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            word_fmt.SetTrimming(&trimming, Some(&word_trim_sign))?;

            let number_fmt = dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                NUMBER_FONT_SIZE,
                w!("en-US"),
            )?;
            number_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            number_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            number_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;

            let detail_fmt = dwrite_factory.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                DETAIL_FONT_SIZE,
                w!("en-US"),
            )?;
            detail_fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            detail_fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
            detail_fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR)?;

            let digit_sample = to_utf16("9");
            let digit_layout =
                dwrite_factory.CreateTextLayout(&digit_sample, &number_fmt, 64.0, 64.0)?;
            let mut metrics = DWRITE_TEXT_METRICS::default();
            digit_layout.GetMetrics(&mut metrics)?;
            let number_gutter_dip = metrics.widthIncludingTrailingWhitespace + NUMBER_GAP_DIP;

            Ok(Self {
                dwrite_factory,
                word_fmt,
                word_trim_sign,
                number_fmt,
                detail_fmt,
                number_gutter_dip,
            })
        }
    }

    fn build_scene(
        &self,
        snapshot: &PanelSnapshot,
        show_annotations: bool,
        max_work_width_dip: f32,
    ) -> WinResult<CachedScene> {
        let count = snapshot.candidates.len();
        if count == 0 {
            return Ok(CachedScene::default());
        }

        let columns = crate::layout::clamp_grid_columns(snapshot.grid_columns);
        let total_rows = count.div_ceil(columns);
        let rendered_rows = if snapshot.grid_expanded {
            total_rows.min(crate::layout::GRID_MAX_VISIBLE_ROWS)
        } else {
            1
        };
        let max_row_offset = total_rows.saturating_sub(rendered_rows);
        let visible_row_offset = if snapshot.grid_expanded {
            snapshot.visible_row_offset.min(max_row_offset)
        } else {
            0
        };
        let first = visible_row_offset * columns;
        let range = if snapshot.vertical {
            crate::layout::list_range(snapshot)
        } else {
            first..count.min(first + rendered_rows * columns)
        };
        let (first_index, last_index) = (range.start, range.end);
        let gutter = if snapshot.vertical {
            crate::layout::LIST_GUTTER
        } else {
            self.number_gutter_dip
        };
        let row_height = if snapshot.vertical {
            crate::layout::LIST_ROW_HEIGHT
        } else {
            crate::layout::ROW_HEIGHT
        };

        // Measure only the visible window; keep Vec parallel to `snapshot.candidates`.
        let mut cell_content_widths = vec![0.0_f32; count];
        let mut measured_words: Vec<(usize, IDWriteTextLayout)> =
            Vec::with_capacity(last_index.saturating_sub(first_index));

        // SAFETY: `dwrite_factory` and formats are valid UI-thread COM objects.
        unsafe {
            for (idx, item) in snapshot
                .candidates
                .iter()
                .enumerate()
                .take(last_index)
                .skip(first_index)
            {
                let mut line = item.word.clone();
                let mut detail_start_utf16: Option<u32> = None;
                let mut detail_text = String::new();
                if snapshot.vertical {
                    let annotation = snapshot
                        .page_annotations
                        .get(idx - first_index)
                        .and_then(Option::as_ref);
                    if let Some(detail) = format_annotation(annotation, show_annotations) {
                        line.push_str("  ");
                        detail_start_utf16 = Some(line.encode_utf16().count() as u32);
                        detail_text = detail.replace(['\r', '\n'], " ");
                        line.push_str(&detail_text);
                    }
                }
                let utf16 = to_utf16(&line);
                let text_layout = self.dwrite_factory.CreateTextLayout(
                    &utf16,
                    &self.word_fmt,
                    2048.0,
                    row_height,
                )?;
                if snapshot.vertical {
                    let word_len = item.word.encode_utf16().count() as u32;
                    text_layout.SetFontSize(
                        17.0,
                        DWRITE_TEXT_RANGE {
                            startPosition: 0,
                            length: word_len,
                        },
                    )?;
                    // Preserve 17.0 size for main Chinese candidate words.
                    style_chinese_range(&text_layout, &item.word, 0, 17.0)?;
                    // Apply 14.5 styling strictly to the annotation/gloss suffix.
                    if let Some(detail_start) = detail_start_utf16 {
                        let detail_len = detail_text.encode_utf16().count() as u32;
                        if detail_len > 0 {
                            text_layout.SetFontSize(
                                14.5,
                                DWRITE_TEXT_RANGE {
                                    startPosition: detail_start,
                                    length: detail_len,
                                },
                            )?;
                            style_chinese_range(&text_layout, &detail_text, detail_start, 14.5)?;
                        }
                    }
                } else {
                    style_chinese_range(&text_layout, &line, 0, 14.5)?;
                }
                if let Some(range) = completion_range(&item.word, &snapshot.typed_prefix) {
                    text_layout.SetFontWeight(DWRITE_FONT_WEIGHT_BOLD, range)?;
                }
                let mut metrics = DWRITE_TEXT_METRICS::default();
                text_layout.GetMetrics(&mut metrics)?;
                cell_content_widths[idx] = gutter + metrics.widthIncludingTrailingWhitespace.ceil();
                measured_words.push((idx, text_layout));
            }
        }

        let annotation_text = format_annotation(
            snapshot.active_annotation.as_ref(),
            show_annotations && !snapshot.vertical,
        );

        let mut footer_unwrapped_width = 0.0_f32;
        let mut footer_layout: Option<IDWriteTextLayout> = None;
        if let Some(ref text) = annotation_text {
            let utf16 = to_utf16(text);
            // SAFETY: Valid UI-thread DirectWrite objects.
            unsafe {
                let single_line = self.dwrite_factory.CreateTextLayout(
                    &utf16,
                    &self.detail_fmt,
                    4096.0,
                    256.0,
                )?;
                style_chinese(&single_line, text, 13.5)?;
                single_line.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let mut metrics = DWRITE_TEXT_METRICS::default();
                single_line.GetMetrics(&mut metrics)?;
                footer_unwrapped_width = metrics.widthIncludingTrailingWhitespace.ceil();

                let wrap_layout = self.dwrite_factory.CreateTextLayout(
                    &utf16,
                    &self.detail_fmt,
                    4096.0,
                    256.0,
                )?;
                style_chinese(&wrap_layout, text, 13.5)?;
                footer_layout = Some(wrap_layout);
            }
        }

        let dwrite_factory_ref = &self.dwrite_factory;
        let detail_fmt_ref = &self.detail_fmt;
        let layout = compute_panel_layout(
            snapshot,
            &cell_content_widths,
            annotation_text.clone(),
            footer_unwrapped_width,
            |wrap_w| {
                let Some(ref fl) = footer_layout else {
                    return 0.0;
                };
                // SAFETY: Valid UI-thread DirectWrite text layout.
                unsafe {
                    let _ = fl.SetMaxWidth(wrap_w);
                    let _ = fl.SetMaxHeight(256.0);
                    let mut metrics = DWRITE_TEXT_METRICS::default();
                    if fl.GetMetrics(&mut metrics).is_ok() {
                        metrics.height.ceil()
                    } else if let Some(ref text) = annotation_text {
                        let utf16 = to_utf16(text);
                        dwrite_factory_ref
                            .CreateTextLayout(&utf16, detail_fmt_ref, wrap_w, 256.0)
                            .ok()
                            .and_then(|tmp| {
                                let mut m = DWRITE_TEXT_METRICS::default();
                                tmp.GetMetrics(&mut m).ok().map(|()| m.height.ceil())
                            })
                            .unwrap_or(20.0)
                    } else {
                        20.0
                    }
                }
            },
            max_work_width_dip,
        );

        let trimming = DWRITE_TRIMMING {
            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
            delimiter: 0,
            delimiterCount: 0,
        };
        let mut word_iter = measured_words.into_iter();
        let mut cached_cells = Vec::with_capacity(layout.cells.len());

        for cell in &layout.cells {
            let word_layout = loop {
                match word_iter.next() {
                    Some((idx, wl)) if idx == cell.index => break wl,
                    Some(_) => continue,
                    None => {
                        let utf16 = to_utf16(&snapshot.candidates[cell.index].word);
                        unsafe {
                            break self.dwrite_factory.CreateTextLayout(
                                &utf16,
                                &self.word_fmt,
                                2048.0,
                                cell.text_rect.height,
                            )?;
                        }
                    }
                }
            };

            let max_word_w = (cell.text_rect.width - gutter).max(1.0);
            unsafe {
                let _ = word_layout.SetMaxWidth(max_word_w);
                let _ = word_layout.SetMaxHeight(cell.text_rect.height.max(1.0));
                let _ = word_layout.SetTrimming(&trimming, Some(&self.word_trim_sign));
            }

            let digit_layout = if let Some(digit) = cell.digit {
                let s = if snapshot.vertical {
                    format!("{digit}.")
                } else {
                    digit.to_string()
                };
                let utf16 = to_utf16(&s);
                unsafe {
                    let dl = self.dwrite_factory.CreateTextLayout(
                        &utf16,
                        &self.number_fmt,
                        gutter.max(8.0),
                        cell.text_rect.height.max(1.0),
                    )?;
                    if snapshot.vertical {
                        dl.SetFontSize(
                            16.0,
                            DWRITE_TEXT_RANGE {
                                startPosition: 0,
                                length: utf16.len() as u32,
                            },
                        )?;
                    }
                    Some(dl)
                }
            } else {
                None
            };

            cached_cells.push(CachedCellVisual {
                word_layout,
                digit_layout,
            });
        }

        Ok(CachedScene {
            vertical: snapshot.vertical,
            layout,
            cells: cached_cells,
            footer_layout,
        })
    }

    fn draw_scene(
        &self,
        rt: &ID2D1RenderTarget,
        brushes: &CachedBrushes,
        theme: &Theme,
        scene: &CachedScene,
        opts: DrawOptions,
    ) {
        let origin = opts.origin;
        let hovered_index = opts.hovered_index;
        let draw_border = opts.draw_border;
        let layout = &scene.layout;
        let vertical = scene.vertical;
        let pill_radius = (theme.corner_radius - 2.0).max(0.0);
        let bg_color = rgb_to_colorf(theme.background, 1.0);

        // SAFETY: All Direct2D/DirectWrite objects belong to this UI thread and remain alive.
        unsafe {
            if opts.clear_target {
                rt.Clear(Some(&bg_color));
            } else if layout.width > 0.0 && layout.height > 0.0 {
                let bg_brush = rt.CreateSolidColorBrush(&bg_color, None);
                if let Ok(bg_brush) = bg_brush {
                    let rrect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: origin.x,
                            top: origin.y,
                            right: origin.x + layout.width,
                            bottom: origin.y + layout.height,
                        },
                        radiusX: theme.corner_radius,
                        radiusY: theme.corner_radius,
                    };
                    rt.FillRoundedRectangle(&rrect, &bg_brush);
                }
            }

            if draw_border && layout.width > 1.0 && layout.height > 1.0 {
                let border_rect = D2D_RECT_F {
                    left: origin.x + 0.5,
                    top: origin.y + 0.5,
                    right: origin.x + layout.width - 0.5,
                    bottom: origin.y + layout.height - 0.5,
                };
                let rrect = D2D1_ROUNDED_RECT {
                    rect: border_rect,
                    radiusX: theme.corner_radius,
                    radiusY: theme.corner_radius,
                };
                rt.DrawRoundedRectangle(&rrect, &brushes.border, 1.0, None);
            }

            for (cell, visual) in layout.cells.iter().zip(scene.cells.iter()) {
                let is_hovered = !cell.active && hovered_index == Some(cell.index);
                if cell.active || is_hovered {
                    let pill_rrect = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: origin.x + cell.pill_rect.x,
                            top: origin.y + cell.pill_rect.y,
                            right: origin.x + cell.pill_rect.right(),
                            bottom: origin.y + cell.pill_rect.bottom(),
                        },
                        radiusX: pill_radius,
                        radiusY: pill_radius,
                    };
                    let fill_brush = if cell.active {
                        &brushes.pill
                    } else {
                        &brushes.pill_hover
                    };
                    rt.FillRoundedRectangle(&pill_rrect, fill_brush);
                }

                if let Some(ref digit_layout) = visual.digit_layout {
                    let num_brush = if cell.active {
                        &brushes.number_active
                    } else {
                        &brushes.number
                    };
                    let pt = D2D_POINT_2F {
                        x: origin.x + cell.text_rect.x,
                        y: origin.y + cell.text_rect.y + 0.5,
                    };
                    rt.DrawTextLayout(pt, digit_layout, num_brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }

                let word_brush = if cell.active {
                    &brushes.word_active
                } else {
                    &brushes.word
                };
                let word_origin = D2D_POINT_2F {
                    x: origin.x
                        + cell.text_rect.x
                        + if vertical {
                            crate::layout::LIST_GUTTER
                        } else {
                            self.number_gutter_dip
                        },
                    y: origin.y + cell.text_rect.y,
                };
                rt.DrawTextLayout(
                    word_origin,
                    &visual.word_layout,
                    word_brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }

            if let Some(div_y) = layout.divider_y {
                let p0 = D2D_POINT_2F {
                    x: origin.x + FOOTER_PADDING_X,
                    y: origin.y + div_y + 0.5,
                };
                let p1 = D2D_POINT_2F {
                    x: origin.x + (layout.width - FOOTER_PADDING_X).max(FOOTER_PADDING_X),
                    y: origin.y + div_y + 0.5,
                };
                rt.DrawLine(p0, p1, &brushes.border, 1.0, None);
            }

            if let (Some(text_rect), Some(ref footer_layout)) =
                (layout.footer_text_rect, &scene.footer_layout)
            {
                let pt = D2D_POINT_2F {
                    x: origin.x + text_rect.x,
                    y: origin.y + text_rect.y,
                };
                rt.DrawTextLayout(
                    pt,
                    footer_layout,
                    &brushes.annotation,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }
}

/// Reusable live candidate panel renderer for Preferences so previews match the popup 1:1.
pub(crate) struct CandidatePreview {
    formats: SharedFormats,
    theme: Theme,
}

impl CandidatePreview {
    pub(crate) fn new(dwrite_factory: IDWriteFactory, theme: Theme) -> WinResult<Self> {
        Ok(Self {
            formats: SharedFormats::new(dwrite_factory)?,
            theme,
        })
    }

    pub(crate) fn shape(
        &self,
        snapshot: &PanelSnapshot,
        show_annotations: bool,
        max_width_dip: f32,
    ) -> WinResult<CachedScene> {
        self.formats
            .build_scene(snapshot, show_annotations, max_width_dip)
    }

    pub(crate) fn draw(
        &self,
        rt: &ID2D1RenderTarget,
        scene: &CachedScene,
        origin: D2D_POINT_2F,
    ) -> WinResult<()> {
        let brushes = CachedBrushes::create(rt, &self.theme)?;
        self.formats.draw_scene(
            rt,
            &brushes,
            &self.theme,
            scene,
            DrawOptions {
                origin,
                hovered_index: None,
                draw_border: true,
                clear_target: false,
            },
        );
        Ok(())
    }
}

/// Owns Direct2D/DirectWrite factories, cached text formats, cached theme brushes,
/// and the pre-shaped text layouts for the currently displayed candidate snapshot.
pub(crate) struct Renderer {
    hwnd: HWND,
    d2d_factory: ID2D1Factory,
    formats: SharedFormats,
    theme: Theme,
    dpi: u32,
    draw_fallback_border: bool,
    rt: Option<ID2D1HwndRenderTarget>,
    brushes: Option<CachedBrushes>,
    scene: CachedScene,
}

impl Renderer {
    pub(crate) fn new(
        hwnd: HWND,
        theme: Theme,
        dpi: u32,
        draw_fallback_border: bool,
    ) -> WinResult<Self> {
        let dpi = dpi.max(72);
        // SAFETY: Direct2D/DirectWrite factories are single-thread/shared safe COM objects.
        unsafe {
            let d2d_factory: ID2D1Factory = D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS::default()),
            )?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let formats = SharedFormats::new(dwrite_factory)?;

            Ok(Self {
                hwnd,
                d2d_factory,
                formats,
                theme,
                dpi,
                draw_fallback_border,
                rt: None,
                brushes: None,
                scene: CachedScene::default(),
            })
        }
    }

    pub(crate) fn layout(&self) -> &PanelLayout {
        &self.scene.layout
    }

    pub(crate) fn theme(&self) -> Theme {
        self.theme
    }

    pub(crate) fn set_fallback_border(&mut self, enabled: bool) {
        self.draw_fallback_border = enabled;
    }

    pub(crate) fn set_theme(&mut self, theme: Theme) {
        if self.theme == theme {
            return;
        }
        self.theme = theme;
        if let Some(rt) = &self.rt {
            if let Ok(base) = rt.cast::<ID2D1RenderTarget>() {
                self.brushes = CachedBrushes::create(&base, &self.theme).ok();
            }
        }
    }

    pub(crate) fn set_dpi(&mut self, dpi: u32) {
        let clamped = dpi.max(72);
        if self.dpi == clamped {
            return;
        }
        self.dpi = clamped;
        if let Some(rt) = &self.rt {
            // SAFETY: Valid render target on UI thread.
            unsafe {
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
            }
        }
    }

    pub(crate) fn clear_scene(&mut self) {
        self.scene = CachedScene::default();
    }

    /// Measure visible candidates and annotation, rebuild cached DirectWrite text layouts,
    /// and store the computed [`PanelLayout`].
    pub(crate) fn rebuild_layout(
        &mut self,
        snapshot: &PanelSnapshot,
        show_annotations: bool,
        max_work_width_dip: f32,
    ) -> WinResult<&PanelLayout> {
        self.scene = self
            .formats
            .build_scene(snapshot, show_annotations, max_work_width_dip)?;
        Ok(&self.scene.layout)
    }

    pub(crate) fn resize_render_target(&mut self, pixel_w: u32, pixel_h: u32) -> WinResult<()> {
        let pixel_w = pixel_w.max(1);
        let pixel_h = pixel_h.max(1);
        if self.rt.is_none() {
            self.create_render_target(pixel_w, pixel_h)?;
            return Ok(());
        }
        if let Some(rt) = &self.rt {
            let size = D2D_SIZE_U {
                width: pixel_w,
                height: pixel_h,
            };
            // SAFETY: Valid UI-thread render target.
            unsafe {
                rt.Resize(&size)?;
                rt.SetDpi(self.dpi as f32, self.dpi as f32);
            }
        }
        Ok(())
    }

    /// Paint the cached layout into `self.hwnd`, automatically recreating the render target
    /// once if `D2DERR_RECREATE_TARGET` is returned.
    pub(crate) fn render(
        &mut self,
        pixel_w: u32,
        pixel_h: u32,
        hovered_index: Option<usize>,
    ) -> WinResult<()> {
        for attempt in 0..2 {
            if self.rt.is_none() || self.brushes.is_none() {
                self.create_render_target(pixel_w.max(1), pixel_h.max(1))?;
            } else if attempt == 0 {
                let _ = self.resize_render_target(pixel_w.max(1), pixel_h.max(1));
            }

            let err = self.render_once(hovered_index);
            match err {
                Ok(()) => return Ok(()),
                Err(e) if e.code() == D2DERR_RECREATE_TARGET && attempt == 0 => {
                    self.drop_render_target();
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn create_render_target(&mut self, pixel_w: u32, pixel_h: u32) -> WinResult<()> {
        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_IGNORE,
            },
            dpiX: self.dpi as f32,
            dpiY: self.dpi as f32,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U {
                width: pixel_w.max(1),
                height: pixel_h.max(1),
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: `self.hwnd` is live and owned by this UI thread.
        let rt = unsafe {
            let rt = self
                .d2d_factory
                .CreateHwndRenderTarget(&rt_props, &hwnd_props)?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE);
            rt
        };
        let base: ID2D1RenderTarget = rt.cast()?;
        let brushes = CachedBrushes::create(&base, &self.theme)?;
        self.rt = Some(rt);
        self.brushes = Some(brushes);
        Ok(())
    }

    fn drop_render_target(&mut self) {
        self.brushes = None;
        self.rt = None;
    }

    fn render_once(&self, hovered_index: Option<usize>) -> WinResult<()> {
        let (Some(rt), Some(brushes)) = (&self.rt, &self.brushes) else {
            return Ok(());
        };
        let base: ID2D1RenderTarget = rt.cast()?;
        // SAFETY: All Direct2D/DirectWrite objects belong to this UI thread and remain alive.
        unsafe {
            base.BeginDraw();
            self.formats.draw_scene(
                &base,
                brushes,
                &self.theme,
                &self.scene,
                DrawOptions {
                    origin: D2D_POINT_2F { x: 0.0, y: 0.0 },
                    hovered_index,
                    draw_border: self.draw_fallback_border,
                    clear_target: true,
                },
            );
            base.EndDraw(None, None)
        }
    }
}

// Keep unused Interface import check clean if needed in future Direct2D 1.1 upgrades.
#[allow(dead_code)]
fn _assert_d2d_interface_available() {
    let _ = ID2D1Factory::IID;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn emphasis_uses_only_the_untyped_suffix() {
        let range = completion_range("Problem", "prob").unwrap();
        assert_eq!((range.startPosition, range.length), (4, 3));
        assert!(completion_range("butter", "buter").is_none());
        assert!(completion_range("测试", "ceshi").is_none());
        assert!(completion_range("prob", "prob").is_none());
        assert!(completion_range("problem", "").is_none());
    }
}
