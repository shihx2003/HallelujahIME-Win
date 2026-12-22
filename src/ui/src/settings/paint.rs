//! Direct2D 1.1 / DirectWrite renderer for the Plan A Win11 Fluent Left-Sidebar Workbench.
//!
//! Renders into any `ID2D1RenderTarget` so both the live modeless window and offscreen capture
//! share the exact same drawing code path.

use windows::core::{w, Result as WinResult};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1RenderTarget, ID2D1SolidColorBrush, D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteInlineObject, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_MEDIUM, DWRITE_FONT_WEIGHT_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_TEXT_RANGE, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};

use super::model::{BannerKind, FocusId, PrefsLayout, PrefsPage, PrefsState, TABLE_HEADER_H};
use crate::layout::RectF;
use crate::renderer::{rgb_to_colorf, CandidatePreview};
use crate::Theme;

// Win11 Fluent Emerald palette (harmonized with Theme::verdant()).
const BG_SIDEBAR: u32 = 0xF2F6F5;
const BG_CANVAS: u32 = 0xF8FAFA;
const BG_CARD: u32 = 0xFFFFFF;
const BG_WELL: u32 = 0xF1F5F4;
const BG_SEG: u32 = 0xF1F5F4;
const BG_NAV_ACTIVE: u32 = 0xE6F4EE;
const BG_NAV_HOVER: u32 = 0xE9EFED;
const BG_ROW_HOVER: u32 = 0xF6FAF8;
const BG_ROW_SELECTED: u32 = 0xEAF7F1;
const BG_BTN_SEC: u32 = 0xF2F5F4;
const BG_BTN_SEC_HOVER: u32 = 0xE7ECEA;

const BORDER_SUBTLE: u32 = 0xE2E8E6;
const BORDER_INPUT: u32 = 0xCBD5D2;
const BORDER_CARD_ACTIVE: u32 = 0x009260;
const DIVIDER: u32 = 0xECF1EF;

const ACCENT: u32 = 0x009260;
const ACCENT_HOVER: u32 = 0x007C51;
const ACCENT_SOFT: u32 = 0xE6F5EF;
const ACCENT_SOFT_BORDER: u32 = 0xB6E3D0;
const ACCENT_INK: u32 = 0x007A54;
const FOCUS_RING: u32 = 0x00A26B;

const SWITCH_OFF: u32 = 0xC5CFD0;
const SWITCH_OFF_HOVER: u32 = 0xB3C0C2;

const INK: u32 = 0x182622;
const INK_MUTED: u32 = 0x5B6E68;
const INK_SUBTLE: u32 = 0x84938E;
const INK_DISABLED: u32 = 0x99A5A1;

const DANGER: u32 = 0xB42318;
const DANGER_SOFT: u32 = 0xFEF3F2;
const DANGER_BORDER: u32 = 0xFECDCA;
const WARNING: u32 = 0xB54708;
const WARNING_SOFT: u32 = 0xFFFAEB;
const WARNING_BORDER: u32 = 0xFEDF89;
const SCROLL_THUMB: u32 = 0xC2CECA;

fn to_d2d_rect(r: RectF) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.right(),
        bottom: r.bottom(),
    }
}

fn inflate(r: RectF, d: f32) -> RectF {
    RectF::new(r.x - d, r.y - d, r.width + d * 2.0, r.height + d * 2.0)
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3000..=0x303f
            | 0x3400..=0x9fff
            | 0xf900..=0xfaff
            | 0xff01..=0xff60
            | 0x20000..=0x323af
    )
}

fn apply_cjk_font(layout: &IDWriteTextLayout, text: &str, size: f32) {
    let mut start = None;
    let mut pos = 0u32;
    for ch in text.chars().chain(std::iter::once('\0')) {
        if is_cjk(ch) {
            start.get_or_insert(pos);
        } else if let Some(first) = start.take() {
            let range = DWRITE_TEXT_RANGE {
                startPosition: first,
                length: pos - first,
            };
            unsafe {
                let _ = layout.SetFontFamilyName(w!("Microsoft YaHei UI"), range);
                let _ = layout.SetFontSize(size, range);
            }
        }
        pos += ch.len_utf16() as u32;
    }
}

pub(crate) struct PrefsPainter {
    dwrite: IDWriteFactory,
    preview: CandidatePreview,
    title_fmt: IDWriteTextFormat,
    brand_fmt: IDWriteTextFormat,
    badge_fmt: IDWriteTextFormat,
    nav_fmt: IDWriteTextFormat,
    nav_active_fmt: IDWriteTextFormat,
    card_title_fmt: IDWriteTextFormat,
    body_fmt: IDWriteTextFormat,
    body_semi_fmt: IDWriteTextFormat,
    small_fmt: IDWriteTextFormat,
    small_semi_fmt: IDWriteTextFormat,
    btn_fmt: IDWriteTextFormat,
    center_fmt: IDWriteTextFormat,
    center_semi_fmt: IDWriteTextFormat,
    trim_sign: IDWriteInlineObject,
}

impl PrefsPainter {
    pub(crate) fn new() -> WinResult<Self> {
        unsafe {
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let preview = CandidatePreview::new(dwrite.clone(), Theme::verdant())?;

            let make_fmt =
                |size: f32, weight, align| -> WinResult<(IDWriteTextFormat, IDWriteInlineObject)> {
                    let fmt = dwrite.CreateTextFormat(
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
                    let sign = dwrite.CreateEllipsisTrimmingSign(&fmt)?;
                    fmt.SetTrimming(
                        &DWRITE_TRIMMING {
                            granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                            delimiter: 0,
                            delimiterCount: 0,
                        },
                        Some(&sign),
                    )?;
                    Ok((fmt, sign))
                };

            let (title_fmt, _) = make_fmt(
                21.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (brand_fmt, _) = make_fmt(
                13.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (badge_fmt, _) =
                make_fmt(17.0, DWRITE_FONT_WEIGHT_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER)?;
            let (nav_fmt, _) = make_fmt(
                13.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (nav_active_fmt, _) = make_fmt(
                13.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (card_title_fmt, _) = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (body_fmt, trim_sign) = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (body_semi_fmt, _) = make_fmt(
                13.0,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (small_fmt, _) = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (small_semi_fmt, _) = make_fmt(
                11.5,
                DWRITE_FONT_WEIGHT_MEDIUM,
                DWRITE_TEXT_ALIGNMENT_LEADING,
            )?;
            let (btn_fmt, _) = make_fmt(
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let (center_fmt, _) = make_fmt(
                12.5,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;
            let (center_semi_fmt, _) = make_fmt(
                12.5,
                DWRITE_FONT_WEIGHT_SEMI_BOLD,
                DWRITE_TEXT_ALIGNMENT_CENTER,
            )?;

            Ok(Self {
                dwrite,
                preview,
                title_fmt,
                brand_fmt,
                badge_fmt,
                nav_fmt,
                nav_active_fmt,
                card_title_fmt,
                body_fmt,
                body_semi_fmt,
                small_fmt,
                small_semi_fmt,
                btn_fmt,
                center_fmt,
                center_semi_fmt,
                trim_sign,
            })
        }
    }

    pub(crate) fn render(
        &self,
        rt: &ID2D1RenderTarget,
        state: &PrefsState,
        layout: &PrefsLayout,
        show_focus_ring: bool,
        draw_edit_placeholders: bool,
    ) -> WinResult<()> {
        let brush = unsafe { rt.CreateSolidColorBrush(&rgb_to_colorf(INK, 1.0), None)? };
        let ctx = DrawCtx {
            rt,
            brush: &brush,
            painter: self,
            state,
            layout,
            show_focus_ring,
            draw_edit_placeholders,
        };

        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&rgb_to_colorf(BG_CANVAS, 1.0)));
        }

        ctx.draw_sidebar();
        ctx.draw_page_title();

        match state.page {
            PrefsPage::Appearance => ctx.draw_appearance_page(),
            PrefsPage::Typing => ctx.draw_typing_page(),
            PrefsPage::Substitutions => ctx.draw_substitutions_page(),
        }

        ctx.draw_banner();
        ctx.draw_footer();

        unsafe { rt.EndDraw(None, None) }
    }
}

struct DrawCtx<'a> {
    rt: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    painter: &'a PrefsPainter,
    state: &'a PrefsState,
    layout: &'a PrefsLayout,
    show_focus_ring: bool,
    draw_edit_placeholders: bool,
}

impl<'a> DrawCtx<'a> {
    fn set_color(&self, hex: u32, alpha: f32) {
        let c: D2D1_COLOR_F = rgb_to_colorf(hex, alpha);
        unsafe {
            self.brush.SetColor(&c);
        }
    }

    fn fill_rect(&self, r: RectF, color: u32, alpha: f32) {
        self.set_color(color, alpha);
        unsafe {
            self.rt.FillRectangle(&to_d2d_rect(r), self.brush);
        }
    }

    fn fill_round(&self, r: RectF, radius: f32, color: u32, alpha: f32) {
        self.set_color(color, alpha);
        unsafe {
            self.rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: to_d2d_rect(r),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.brush,
            );
        }
    }

    fn stroke_round(&self, r: RectF, radius: f32, color: u32, width: f32, alpha: f32) {
        self.set_color(color, alpha);
        let inset = width * 0.5;
        let rr = RectF::new(
            r.x + inset,
            r.y + inset,
            (r.width - width).max(0.0),
            (r.height - width).max(0.0),
        );
        unsafe {
            self.rt.DrawRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: to_d2d_rect(rr),
                    radiusX: radius,
                    radiusY: radius,
                },
                self.brush,
                width,
                None,
            );
        }
    }

    fn draw_line(&self, x0: f32, y0: f32, x1: f32, y1: f32, color: u32, width: f32) {
        self.set_color(color, 1.0);
        unsafe {
            self.rt.DrawLine(
                D2D_POINT_2F { x: x0, y: y0 },
                D2D_POINT_2F { x: x1, y: y1 },
                self.brush,
                width,
                None,
            );
        }
    }

    fn draw_text(&self, text: &str, fmt: &IDWriteTextFormat, r: RectF, color: u32, alpha: f32) {
        self.set_color(color, alpha);
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(
                &utf16,
                fmt,
                &to_d2d_rect(r),
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                windows::Win32::Graphics::DirectWrite::DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    fn draw_text_cjk(
        &self,
        text: &str,
        fmt: &IDWriteTextFormat,
        r: RectF,
        color: u32,
        cjk_size: f32,
        alpha: f32,
    ) {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(tl) = self.painter.dwrite.CreateTextLayout(
                &utf16,
                fmt,
                r.width.max(1.0),
                r.height.max(1.0),
            ) else {
                self.draw_text(text, fmt, r, color, alpha);
                return;
            };
            apply_cjk_font(&tl, text, cjk_size);
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            let _ = tl.SetTrimming(&trimming, Some(&self.painter.trim_sign));
            self.set_color(color, alpha);
            self.rt.DrawTextLayout(
                D2D_POINT_2F { x: r.x, y: r.y },
                &tl,
                self.brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
            );
        }
    }

    fn measure_width(&self, text: &str, fmt: &IDWriteTextFormat, cjk_size: f32) -> f32 {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(tl) = self
                .painter
                .dwrite
                .CreateTextLayout(&utf16, fmt, 1024.0, 32.0)
            else {
                return text.len() as f32 * 7.5;
            };
            apply_cjk_font(&tl, text, cjk_size);
            let mut m = DWRITE_TEXT_METRICS::default();
            if tl.GetMetrics(&mut m).is_ok() {
                m.widthIncludingTrailingWhitespace.ceil()
            } else {
                text.len() as f32 * 7.5
            }
        }
    }

    fn draw_card(&self, r: RectF) {
        self.fill_round(r, 8.0, BG_CARD, 1.0);
        self.stroke_round(r, 8.0, BORDER_SUBTLE, 1.0, 1.0);
    }

    fn draw_focus_if(&self, id: FocusId, r: RectF, radius: f32) {
        if self.show_focus_ring && self.state.focused == Some(id) {
            self.stroke_round(inflate(r, 2.0), radius + 2.0, FOCUS_RING, 1.75, 1.0);
        }
    }

    fn draw_switch(&self, id: FocusId, r: RectF, on: bool) {
        let hovered = self.state.hovered == Some(id);
        let track = if on {
            if hovered {
                ACCENT_HOVER
            } else {
                ACCENT
            }
        } else if hovered {
            SWITCH_OFF_HOVER
        } else {
            SWITCH_OFF
        };
        let radius = r.height * 0.5;
        self.fill_round(r, radius, track, 1.0);
        let knob_d = r.height - 6.0;
        let knob_x = if on {
            r.right() - 3.0 - knob_d
        } else {
            r.x + 3.0
        };
        let knob = RectF::new(knob_x, r.y + 3.0, knob_d, knob_d);
        self.fill_round(knob, knob_d * 0.5, 0xFFFFFF, 1.0);
        self.draw_focus_if(id, r, radius);
    }

    fn draw_sidebar(&self) {
        let sb = self.layout.sidebar_rect;
        self.fill_rect(sb, BG_SIDEBAR, 1.0);
        self.draw_line(
            sb.right() - 0.5,
            0.0,
            sb.right() - 0.5,
            sb.bottom(),
            BORDER_SUBTLE,
            1.0,
        );

        // Emerald 'H' app badge + product name + version (no extra fluff).
        let badge = RectF::new(18.0, 20.0, 32.0, 32.0);
        self.fill_round(badge, 8.0, ACCENT, 1.0);
        self.draw_text("H", &self.painter.badge_fmt, badge, 0xFFFFFF, 1.0);
        self.draw_text(
            "HallelujahIME",
            &self.painter.brand_fmt,
            RectF::new(58.0, 17.0, 114.0, 20.0),
            INK,
            1.0,
        );
        self.draw_text(
            concat!("v", env!("CARGO_PKG_VERSION")),
            &self.painter.small_fmt,
            RectF::new(58.0, 35.0, 114.0, 17.0),
            INK_SUBTLE,
            1.0,
        );

        let nav_items = [
            (
                PrefsPage::Appearance,
                FocusId::NavAppearance,
                self.layout.nav_appearance,
                "Appearance",
                None,
            ),
            (
                PrefsPage::Typing,
                FocusId::NavTyping,
                self.layout.nav_typing,
                "Typing",
                None,
            ),
            (
                PrefsPage::Substitutions,
                FocusId::NavSubstitutions,
                self.layout.nav_substitutions,
                "Substitutions",
                Some(self.state.draft_substitutions.len()),
            ),
        ];

        for (page, focus_id, r, label, count) in nav_items {
            let active = self.state.page == page;
            let hovered = self.state.hovered == Some(focus_id);
            if active {
                self.fill_round(r, 7.0, BG_NAV_ACTIVE, 1.0);
                // Active Win11 left indicator pill.
                self.fill_round(
                    RectF::new(r.x + 3.0, r.y + 10.0, 3.0, r.height - 20.0),
                    1.5,
                    ACCENT,
                    1.0,
                );
            } else if hovered {
                self.fill_round(r, 7.0, BG_NAV_HOVER, 1.0);
            }

            let icon_color = if active { ACCENT_INK } else { INK_MUTED };
            self.draw_nav_icon(page, r.x + 15.0, r.y + r.height * 0.5, icon_color);

            let fmt = if active {
                &self.painter.nav_active_fmt
            } else {
                &self.painter.nav_fmt
            };
            let label_color = if active { INK } else { INK_MUTED };
            let text_w = if count.is_some() {
                r.width - 68.0
            } else {
                r.width - 42.0
            };
            self.draw_text(
                label,
                fmt,
                RectF::new(r.x + 36.0, r.y, text_w, r.height),
                label_color,
                1.0,
            );

            if let Some(n) = count {
                let text = n.to_string();
                let pw = (self.measure_width(&text, &self.painter.small_semi_fmt, 11.0) + 12.0)
                    .max(22.0);
                let pill = RectF::new(
                    r.right() - 8.0 - pw,
                    r.y + (r.height - 19.0) * 0.5,
                    pw,
                    19.0,
                );
                let (bg, fg) = if active {
                    (0xCBEBDD, ACCENT_INK)
                } else {
                    (0xE1E8E6, INK_MUTED)
                };
                self.fill_round(pill, 9.5, bg, 1.0);
                self.draw_text(&text, &self.painter.center_semi_fmt, pill, fg, 1.0);
            }

            self.draw_focus_if(focus_id, r, 7.0);
        }
    }

    fn draw_nav_icon(&self, page: PrefsPage, cx: f32, cy: f32, color: u32) {
        match page {
            PrefsPage::Appearance => {
                // Minimal window-layout glyph.
                self.stroke_round(
                    RectF::new(cx - 6.0, cy - 5.5, 12.0, 11.0),
                    2.0,
                    color,
                    1.25,
                    1.0,
                );
                self.draw_line(cx - 3.0, cy - 1.5, cx + 3.0, cy - 1.5, color, 1.25);
                self.draw_line(cx - 3.0, cy + 2.0, cx + 1.5, cy + 2.0, color, 1.25);
            }
            PrefsPage::Typing => {
                // Minimal keycaps glyph.
                self.stroke_round(
                    RectF::new(cx - 6.5, cy - 4.5, 13.0, 9.0),
                    2.0,
                    color,
                    1.25,
                    1.0,
                );
                self.fill_rect(RectF::new(cx - 4.0, cy - 2.0, 2.0, 1.5), color, 1.0);
                self.fill_rect(RectF::new(cx - 1.0, cy - 2.0, 2.0, 1.5), color, 1.0);
                self.fill_rect(RectF::new(cx + 2.0, cy - 2.0, 2.0, 1.5), color, 1.0);
                self.fill_rect(RectF::new(cx - 3.0, cy + 1.0, 6.0, 1.5), color, 1.0);
            }
            PrefsPage::Substitutions => {
                // Minimal right-arrow expand glyph.
                self.draw_line(cx - 6.0, cy, cx + 5.0, cy, color, 1.4);
                self.draw_line(cx + 1.5, cy - 3.5, cx + 5.2, cy, color, 1.4);
                self.draw_line(cx + 1.5, cy + 3.5, cx + 5.2, cy, color, 1.4);
            }
        }
    }

    fn draw_page_title(&self) {
        let title = match self.state.page {
            PrefsPage::Appearance => "Appearance",
            PrefsPage::Typing => "Typing",
            PrefsPage::Substitutions => "Substitutions",
        };
        self.draw_text(
            title,
            &self.painter.title_fmt,
            self.layout.title_rect,
            INK,
            1.0,
        );
    }

    fn draw_appearance_page(&self) {
        // 1. Live Preview (direct reuse of layout.rs + renderer.rs DirectWrite styling).
        if let Some(card) = self.layout.preview_card {
            self.fill_round(card, 10.0, BG_WELL, 1.0);
            self.stroke_round(card, 10.0, BORDER_SUBTLE, 1.0, 1.0);

            let snapshot = self.state.preview_snapshot();
            // Shape with realistic desktop width budget so long academic words never collapse
            // to `alg...`, then smoothly fit to the preview card with a D2D scale transform.
            let shape_max_w = if snapshot.vertical {
                (card.width - 28.0).max(160.0)
            } else {
                1280.0
            };
            if let Ok(scene) = self.painter.preview.shape(
                &snapshot,
                self.state.draft_config.show_annotation,
                shape_max_w,
            ) {
                let pw = scene.layout.width;
                let ph = scene.layout.height;
                let avail_w = (card.width - 24.0).max(120.0);
                let avail_h = (card.height - 16.0).max(60.0);
                let scale = (avail_w / pw.max(1.0)).min(avail_h / ph.max(1.0)).min(1.0);
                let draw_w = pw * scale;
                let draw_h = ph * scale;
                let ox = card.x + (card.width - draw_w) * 0.5;
                let oy = card.y + (card.height - draw_h) * 0.5;

                // Soft layered shadow under the floating candidate panel.
                self.fill_round(
                    RectF::new(ox - 1.0, oy + 4.0, draw_w + 2.0, draw_h + 2.0),
                    10.0 * scale,
                    0x0F2620,
                    0.05,
                );
                self.fill_round(
                    RectF::new(ox, oy + 2.0, draw_w, draw_h + 1.0),
                    9.0 * scale,
                    0x0F2620,
                    0.06,
                );

                // Clip strictly inside the preview card so nothing can ever bleed outside.
                unsafe {
                    let mut prev = windows::Foundation::Numerics::Matrix3x2::default();
                    self.rt.GetTransform(&mut prev);
                    self.rt.PushAxisAlignedClip(
                        &to_d2d_rect(card),
                        windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                    );
                    let transform = windows::Foundation::Numerics::Matrix3x2 {
                        M11: scale,
                        M12: 0.0,
                        M21: 0.0,
                        M22: scale,
                        M31: ox,
                        M32: oy,
                    };
                    self.rt.SetTransform(&transform);
                    let _ =
                        self.painter
                            .preview
                            .draw(self.rt, &scene, D2D_POINT_2F { x: 0.0, y: 0.0 });
                    self.rt.SetTransform(&prev);
                    self.rt.PopAxisAlignedClip();
                }
            }
        }

        // 2. Layout thumbnail cards (Vertical vs Horizontal).
        if let Some(r) = self.layout.layout_vertical_card {
            self.draw_layout_card(r, true, FocusId::LayoutVertical, "Vertical");
        }
        if let Some(r) = self.layout.layout_horizontal_card {
            self.draw_layout_card(r, false, FocusId::LayoutHorizontal, "Horizontal");
        }

        // 3. Grid columns (ONLY when Horizontal is selected).
        if let Some(card) = self.layout.grid_card {
            self.draw_card(card);
            self.draw_text(
                "Grid columns",
                &self.painter.body_fmt,
                RectF::new(card.x + 16.0, card.y, 140.0, card.height),
                INK,
                1.0,
            );
            self.draw_segmented(
                &self.layout.grid_buttons,
                self.state.draft_config.grid_columns.clamp(5, 9),
                true,
                FocusId::GridCol,
            );
        }

        // 4. Display toggles card.
        if let Some(card) = self.layout.appearance_toggles_card {
            self.draw_card(card);
        }
        if let (Some(row), Some(sw)) = (
            self.layout.toggle_annotations_row,
            self.layout.toggle_annotations_switch,
        ) {
            if self.state.hovered == Some(FocusId::ToggleAnnotations) {
                self.fill_round(
                    RectF::new(row.x + 2.0, row.y + 2.0, row.width - 4.0, row.height - 2.0),
                    6.0,
                    BG_ROW_HOVER,
                    1.0,
                );
            }
            self.draw_text(
                "Show pronunciation and translations",
                &self.painter.body_fmt,
                RectF::new(row.x + 16.0, row.y, row.width - 80.0, row.height),
                INK,
                1.0,
            );
            self.draw_switch(
                FocusId::ToggleAnnotations,
                sw,
                self.state.draft_config.show_annotation,
            );
            self.draw_line(
                row.x + 16.0,
                row.bottom(),
                row.right() - 16.0,
                row.bottom(),
                DIVIDER,
                1.0,
            );
        }
        if let (Some(row), Some(sw)) = (
            self.layout.toggle_highlight_row,
            self.layout.toggle_highlight_switch,
        ) {
            if self.state.hovered == Some(FocusId::ToggleHighlight) {
                self.fill_round(
                    RectF::new(row.x + 2.0, row.y + 1.0, row.width - 4.0, row.height - 3.0),
                    6.0,
                    BG_ROW_HOVER,
                    1.0,
                );
            }
            self.draw_text(
                "Bold suggested ending",
                &self.painter.body_fmt,
                RectF::new(row.x + 16.0, row.y, row.width - 80.0, row.height),
                INK,
                1.0,
            );
            self.draw_switch(
                FocusId::ToggleHighlight,
                sw,
                self.state.draft_config.highlight_completion,
            );
        }
    }

    fn draw_layout_card(&self, r: RectF, is_vertical: bool, id: FocusId, label: &str) {
        let selected = self.state.draft_config.vertical == is_vertical;
        let hovered = self.state.hovered == Some(id);
        let bg = if selected {
            0xF4FBF8
        } else if hovered {
            BG_ROW_HOVER
        } else {
            BG_CARD
        };
        let border = if selected {
            BORDER_CARD_ACTIVE
        } else if hovered {
            0xC8D4D0
        } else {
            BORDER_SUBTLE
        };
        let border_w = if selected { 1.75 } else { 1.0 };
        self.fill_round(r, 8.0, bg, 1.0);
        self.stroke_round(r, 8.0, border, border_w, 1.0);

        // Mini wireframe thumbnail.
        let thumb = RectF::new(r.x + 14.0, r.y + (r.height - 42.0) * 0.5, 68.0, 42.0);
        self.fill_round(thumb, 5.0, BG_WELL, 1.0);
        self.stroke_round(thumb, 5.0, 0xDCE5E2, 1.0, 1.0);

        if is_vertical {
            for i in 0..3 {
                let y = thumb.y + 6.0 + i as f32 * 10.5;
                if i == 1 {
                    self.fill_round(
                        RectF::new(thumb.x + 5.0, y - 1.5, thumb.width - 10.0, 9.0),
                        2.5,
                        ACCENT_SOFT,
                        1.0,
                    );
                }
                self.fill_round(
                    RectF::new(
                        thumb.x + 8.0,
                        y + 1.0,
                        if i == 1 { 26.0 } else { 20.0 },
                        4.0,
                    ),
                    2.0,
                    if i == 1 { ACCENT } else { 0x9BB0A9 },
                    1.0,
                );
                self.fill_round(
                    RectF::new(thumb.x + 38.0, y + 1.5, 20.0, 3.0),
                    1.5,
                    0xCBD5D2,
                    1.0,
                );
            }
        } else {
            let pill_y = thumb.y + 9.0;
            for i in 0..4 {
                let px = thumb.x + 6.0 + i as f32 * 14.5;
                if i == 1 {
                    self.fill_round(
                        RectF::new(px - 1.5, pill_y - 2.0, 13.0, 11.0),
                        2.5,
                        ACCENT_SOFT,
                        1.0,
                    );
                }
                self.fill_round(
                    RectF::new(px + 1.0, pill_y + 1.5, 8.5, 4.0),
                    2.0,
                    if i == 1 { ACCENT } else { 0x9BB0A9 },
                    1.0,
                );
            }
            self.draw_line(
                thumb.x + 6.0,
                thumb.y + 24.0,
                thumb.right() - 6.0,
                thumb.y + 24.0,
                0xDCE5E2,
                1.0,
            );
            self.fill_round(
                RectF::new(thumb.x + 7.0, thumb.y + 29.0, 38.0, 4.0),
                2.0,
                0xC1CCC9,
                1.0,
            );
        }

        let label_r = RectF::new(
            thumb.right() + 14.0,
            r.y,
            r.width - thumb.width - 54.0,
            r.height,
        );
        self.draw_text(
            label,
            &self.painter.card_title_fmt,
            label_r,
            if selected { ACCENT_INK } else { INK },
            1.0,
        );

        // Minimal radio check dot on right.
        let dot_r = 16.0;
        let dot = RectF::new(
            r.right() - 14.0 - dot_r,
            r.y + (r.height - dot_r) * 0.5,
            dot_r,
            dot_r,
        );
        if selected {
            self.fill_round(dot, dot_r * 0.5, ACCENT, 1.0);
            self.fill_round(inflate(dot, -5.0), 3.0, 0xFFFFFF, 1.0);
        } else {
            self.stroke_round(dot, dot_r * 0.5, 0xC6D1CE, 1.5, 1.0);
        }

        self.draw_focus_if(id, r, 8.0);
    }

    fn draw_segmented(
        &self,
        buttons: &[(usize, RectF)],
        active_val: usize,
        enabled: bool,
        make_id: impl Fn(usize) -> FocusId,
    ) {
        if buttons.is_empty() {
            return;
        }
        let first = buttons[0].1;
        let last = buttons[buttons.len() - 1].1;
        let group = RectF::new(
            first.x - 2.0,
            first.y - 2.0,
            last.right() - first.x + 4.0,
            first.height + 4.0,
        );
        let alpha = if enabled { 1.0 } else { 0.45 };
        self.fill_round(group, 6.0, BG_SEG, alpha);
        self.stroke_round(group, 6.0, BORDER_SUBTLE, 1.0, alpha);

        for &(val, r) in buttons {
            let id = make_id(val);
            let active = val == active_val;
            let hovered = enabled && self.state.hovered == Some(id);
            if active {
                self.fill_round(r, 4.5, ACCENT, alpha);
            } else if hovered {
                self.fill_round(r, 4.5, 0xE2EAE7, 1.0);
            }
            let text_color = if active {
                0xFFFFFF
            } else if enabled {
                INK
            } else {
                INK_DISABLED
            };
            let fmt = if active {
                &self.painter.center_semi_fmt
            } else {
                &self.painter.center_fmt
            };
            self.draw_text(&val.to_string(), fmt, r, text_color, alpha);
            if enabled {
                self.draw_focus_if(id, r, 4.5);
            }
        }
    }

    fn draw_typing_page(&self) {
        if let Some(card) = self.layout.typing_toggles_card {
            self.draw_card(card);
        }
        if let (Some(row), Some(sw)) = (
            self.layout.toggle_space_row,
            self.layout.toggle_space_switch,
        ) {
            if self.state.hovered == Some(FocusId::ToggleSpace) {
                self.fill_round(
                    RectF::new(row.x + 2.0, row.y + 2.0, row.width - 4.0, row.height - 2.0),
                    6.0,
                    BG_ROW_HOVER,
                    1.0,
                );
            }
            self.draw_text(
                "Append space after selecting a word",
                &self.painter.body_fmt,
                RectF::new(row.x + 16.0, row.y, row.width - 80.0, row.height),
                INK,
                1.0,
            );
            self.draw_switch(
                FocusId::ToggleSpace,
                sw,
                self.state.draft_config.commit_word_with_space,
            );
            self.draw_line(
                row.x + 16.0,
                row.bottom(),
                row.right() - 16.0,
                row.bottom(),
                DIVIDER,
                1.0,
            );
        }
        if let (Some(row), Some(sw)) = (
            self.layout.toggle_pinyin_row,
            self.layout.toggle_pinyin_switch,
        ) {
            if self.state.hovered == Some(FocusId::TogglePinyin) {
                self.fill_round(
                    RectF::new(row.x + 2.0, row.y + 1.0, row.width - 4.0, row.height - 3.0),
                    6.0,
                    BG_ROW_HOVER,
                    1.0,
                );
            }
            self.draw_text(
                "Enable pinyin lookup",
                &self.painter.body_fmt,
                RectF::new(row.x + 16.0, row.y, row.width - 80.0, row.height),
                INK,
                1.0,
            );
            self.draw_switch(FocusId::TogglePinyin, sw, self.state.draft_config.pinyin);
        }

        if let Some(card) = self.layout.pinyin_pos_card {
            let enabled = self.state.draft_config.pinyin;
            let alpha = if enabled { 1.0 } else { 0.5 };
            self.draw_card(card);
            self.draw_text(
                "Raw pinyin position",
                &self.painter.body_fmt,
                RectF::new(card.x + 16.0, card.y + 10.0, 175.0, 36.0),
                if enabled { INK } else { INK_DISABLED },
                1.0,
            );
            self.draw_segmented(
                &self.layout.raw_pos_buttons,
                self.state.draft_config.raw_position.clamp(1, 9),
                enabled,
                FocusId::RawPos,
            );

            if let Some(well) = self.layout.pinyin_chips_well {
                self.fill_round(well, 6.0, BG_WELL, alpha);
                let chips = self.state.pinyin_preview_chips();
                let mut cx = well.x + 10.0;
                for (num, word, is_raw) in chips {
                    let chip_text = format!("{num}. {word}");
                    let fmt = if is_raw {
                        &self.painter.small_semi_fmt
                    } else {
                        &self.painter.small_fmt
                    };
                    let cw = self.measure_width(&chip_text, fmt, 11.5) + 16.0;
                    let cr = RectF::new(cx, well.y + 6.0, cw, well.height - 12.0);
                    if is_raw {
                        self.fill_round(cr, 5.0, ACCENT_SOFT, alpha);
                        self.stroke_round(cr, 5.0, ACCENT_SOFT_BORDER, 1.0, alpha);
                    } else {
                        self.fill_round(cr, 5.0, BG_CARD, alpha);
                        self.stroke_round(cr, 5.0, BORDER_SUBTLE, 1.0, alpha);
                    }
                    let fg = if !enabled {
                        INK_DISABLED
                    } else if is_raw {
                        ACCENT_INK
                    } else {
                        INK
                    };
                    self.draw_text_cjk(
                        &chip_text,
                        fmt,
                        RectF::new(cr.x + 8.0, cr.y, cr.width - 12.0, cr.height),
                        fg,
                        11.5,
                        alpha,
                    );
                    cx += cw + 8.0;
                }
            }
        }

        if let Some(card) = self.layout.switch_shortcut_card {
            self.draw_card(card);
            self.draw_text(
                "Switch IME shortcut",
                &self.painter.body_fmt,
                RectF::new(card.x + 16.0, card.y, 200.0, card.height),
                INK,
                1.0,
            );
            if let Some(pill) = self.layout.switch_shortcut_pill {
                let recording = self.state.recording_shortcut;
                let hovered = self.state.hovered == Some(FocusId::SwitchShortcut);
                let shortcut = self.state.draft_config.switch_shortcut;
                let is_off = shortcut == hallelujah_protocol::SwitchShortcut::Disabled;
                let bg = if recording {
                    ACCENT_SOFT
                } else if hovered {
                    BG_ROW_HOVER
                } else {
                    BG_WELL
                };
                let border = if recording {
                    ACCENT
                } else if hovered {
                    0xB4C2BE
                } else {
                    BORDER_INPUT
                };
                let border_w = if recording { 1.75 } else { 1.0 };
                self.fill_round(pill, 6.0, bg, 1.0);
                self.stroke_round(pill, 6.0, border, border_w, 1.0);
                let label = if recording {
                    "Press shortcut…".to_owned()
                } else {
                    shortcut.display_label()
                };
                let fg = if recording {
                    ACCENT_INK
                } else if is_off {
                    INK_MUTED
                } else {
                    INK
                };
                let fmt = if recording || !is_off {
                    &self.painter.center_semi_fmt
                } else {
                    &self.painter.center_fmt
                };
                self.draw_text(&label, fmt, pill, fg, 1.0);
                self.draw_focus_if(FocusId::SwitchShortcut, pill, 6.0);
            }
            if let Some(clear_btn) = self.layout.switch_shortcut_clear_btn {
                let is_off = self.state.draft_config.switch_shortcut
                    == hallelujah_protocol::SwitchShortcut::Disabled;
                let hovered = !is_off && self.state.hovered == Some(FocusId::SwitchShortcutClear);
                let alpha = if is_off { 0.45 } else { 1.0 };
                let bg = if hovered { BG_ROW_HOVER } else { BG_CARD };
                self.fill_round(clear_btn, 6.0, bg, alpha);
                self.stroke_round(
                    clear_btn,
                    6.0,
                    if hovered { 0xB4C2BE } else { BORDER_SUBTLE },
                    1.0,
                    alpha,
                );
                self.draw_text(
                    "Clear",
                    &self.painter.center_fmt,
                    clear_btn,
                    if is_off { INK_DISABLED } else { INK_MUTED },
                    alpha,
                );
                if !is_off {
                    self.draw_focus_if(FocusId::SwitchShortcutClear, clear_btn, 6.0);
                }
            }
        }
    }

    fn draw_substitutions_page(&self) {
        let edit_boxes = [
            (
                self.layout.filter_edit_rect,
                FocusId::FilterEdit,
                "Filter",
                &self.state.filter_text,
            ),
            (
                self.layout.shortcut_edit_rect,
                FocusId::ShortcutEdit,
                "Shortcut",
                &self.state.shortcut_text,
            ),
            (
                self.layout.expansion_edit_rect,
                FocusId::ExpansionEdit,
                "Expansion",
                &self.state.expansion_text,
            ),
        ];
        for (maybe_r, id, cue, value) in edit_boxes {
            if let Some(r) = maybe_r {
                let focused = self.state.focused == Some(id);
                self.fill_round(r, 6.0, BG_CARD, 1.0);
                self.stroke_round(
                    r,
                    6.0,
                    if focused { ACCENT } else { BORDER_INPUT },
                    if focused { 1.5 } else { 1.0 },
                    1.0,
                );
                if self.draw_edit_placeholders {
                    let display = if value.is_empty() {
                        cue
                    } else {
                        value.as_str()
                    };
                    let color = if value.is_empty() { INK_SUBTLE } else { INK };
                    self.draw_text_cjk(
                        display,
                        &self.painter.body_fmt,
                        RectF::new(r.x + 9.0, r.y, (r.width - 16.0).max(8.0), r.height),
                        color,
                        13.0,
                        1.0,
                    );
                }
            }
        }

        if let Some(btn) = self.layout.sub_submit_btn {
            let label = if self.state.editing_key.is_some() {
                "Update"
            } else {
                "Add"
            };
            let hovered = self.state.hovered == Some(FocusId::SubSubmit);
            self.fill_round(btn, 6.0, if hovered { ACCENT_HOVER } else { ACCENT }, 1.0);
            self.draw_text(label, &self.painter.btn_fmt, btn, 0xFFFFFF, 1.0);
            self.draw_focus_if(FocusId::SubSubmit, btn, 6.0);
        }
        if let Some(btn) = self.layout.sub_cancel_edit_btn {
            let hovered = self.state.hovered == Some(FocusId::SubCancelEdit);
            self.fill_round(
                btn,
                6.0,
                if hovered {
                    BG_BTN_SEC_HOVER
                } else {
                    BG_BTN_SEC
                },
                1.0,
            );
            self.stroke_round(btn, 6.0, BORDER_SUBTLE, 1.0, 1.0);
            self.draw_text("Cancel", &self.painter.center_semi_fmt, btn, INK_MUTED, 1.0);
            self.draw_focus_if(FocusId::SubCancelEdit, btn, 6.0);
        }

        if let (Some(vr), Some(ref err)) =
            (self.layout.validation_rect, &self.state.validation_error)
        {
            self.draw_text(err, &self.painter.small_semi_fmt, vr, DANGER, 1.0);
        }

        let (Some(card), Some(header), Some(body)) = (
            self.layout.table_card,
            self.layout.table_header,
            self.layout.table_body,
        ) else {
            return;
        };

        self.draw_card(card);
        // Header band (rounded top corners approximated neatly inside card stroke).
        self.fill_round(
            RectF::new(
                header.x + 1.0,
                header.y + 1.0,
                header.width - 2.0,
                TABLE_HEADER_H - 1.0,
            ),
            7.0,
            0xF4F7F6,
            1.0,
        );
        self.fill_rect(
            RectF::new(
                header.x + 1.0,
                header.bottom() - 8.0,
                header.width - 2.0,
                8.0,
            ),
            0xF4F7F6,
            1.0,
        );
        self.draw_line(
            header.x + 1.0,
            header.bottom(),
            header.right() - 1.0,
            header.bottom(),
            BORDER_SUBTLE,
            1.0,
        );
        self.draw_text(
            "Shortcut",
            &self.painter.small_semi_fmt,
            RectF::new(header.x + 14.0, header.y, 100.0, header.height),
            INK_MUTED,
            1.0,
        );
        self.draw_text(
            "Expansion",
            &self.painter.small_semi_fmt,
            RectF::new(header.x + 122.0, header.y, 200.0, header.height),
            INK_MUTED,
            1.0,
        );

        let filtered_empty = self.state.filtered_indices().is_empty();
        if filtered_empty {
            let empty_text = if self.state.draft_substitutions.is_empty() {
                "No substitutions"
            } else {
                "No matches"
            };
            self.draw_text(empty_text, &self.painter.center_fmt, body, INK_SUBTLE, 1.0);
            return;
        }

        unsafe {
            self.rt.PushAxisAlignedClip(
                &to_d2d_rect(body),
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }

        for row in &self.layout.visible_rows {
            let Some((key, val)) = self.state.draft_substitutions.get(row.data_index) else {
                continue;
            };
            let is_editing = self.state.editing_key.as_deref() == Some(key.as_str());
            let is_selected = self.state.selected_key.as_deref() == Some(key.as_str());
            let row_hovered = matches!(
                self.state.hovered,
                Some(FocusId::RowEdit(i) | FocusId::RowDelete(i)) if i == row.data_index
            );

            if is_editing || is_selected {
                self.fill_rect(
                    RectF::new(
                        row.row_rect.x + 1.0,
                        row.row_rect.y,
                        row.row_rect.width - 2.0,
                        row.row_rect.height,
                    ),
                    BG_ROW_SELECTED,
                    1.0,
                );
            } else if row_hovered {
                self.fill_rect(
                    RectF::new(
                        row.row_rect.x + 1.0,
                        row.row_rect.y,
                        row.row_rect.width - 2.0,
                        row.row_rect.height,
                    ),
                    BG_ROW_HOVER,
                    1.0,
                );
            }

            self.draw_text(
                key,
                &self.painter.body_semi_fmt,
                row.shortcut_rect,
                ACCENT_INK,
                1.0,
            );
            self.draw_text_cjk(
                val,
                &self.painter.body_fmt,
                row.expansion_rect,
                INK,
                13.0,
                1.0,
            );

            let edit_hovered = self.state.hovered == Some(FocusId::RowEdit(row.data_index));
            if edit_hovered {
                self.fill_round(row.edit_btn, 4.5, ACCENT_SOFT, 1.0);
            }
            self.draw_text(
                "Edit",
                &self.painter.center_semi_fmt,
                row.edit_btn,
                if edit_hovered { ACCENT_INK } else { INK_MUTED },
                1.0,
            );
            self.draw_focus_if(FocusId::RowEdit(row.data_index), row.edit_btn, 4.5);

            let del_hovered = self.state.hovered == Some(FocusId::RowDelete(row.data_index));
            if del_hovered {
                self.fill_round(row.delete_btn, 4.5, DANGER_SOFT, 1.0);
            }
            self.draw_text(
                "Delete",
                &self.painter.center_semi_fmt,
                row.delete_btn,
                if del_hovered { DANGER } else { INK_SUBTLE },
                1.0,
            );
            self.draw_focus_if(FocusId::RowDelete(row.data_index), row.delete_btn, 4.5);

            self.draw_line(
                row.row_rect.x + 14.0,
                row.row_rect.bottom() - 0.5,
                row.row_rect.right() - 10.0,
                row.row_rect.bottom() - 0.5,
                DIVIDER,
                1.0,
            );
        }

        if let (Some(track), Some(thumb)) =
            (self.layout.scrollbar_track, self.layout.scrollbar_thumb)
        {
            self.fill_round(track, 2.5, 0xEFF3F2, 1.0);
            self.fill_round(thumb, 2.5, SCROLL_THUMB, 1.0);
        }

        unsafe {
            self.rt.PopAxisAlignedClip();
        }
    }

    fn draw_banner(&self) {
        let (Some(r), Some(ref banner)) = (self.layout.banner_rect, &self.state.banner) else {
            return;
        };
        let (bg, border, fg) = if banner.is_warning() {
            (WARNING_SOFT, WARNING_BORDER, WARNING)
        } else {
            (DANGER_SOFT, DANGER_BORDER, DANGER)
        };
        self.fill_round(r, 7.0, bg, 1.0);
        self.stroke_round(r, 7.0, border, 1.0, 1.0);
        let msg_w = if self.layout.banner_retry_btn.is_some() {
            r.width - 96.0
        } else {
            r.width - 24.0
        };
        self.draw_text(
            match banner {
                BannerKind::SaveError { message, .. } | BannerKind::PendingRule { message } => {
                    message
                }
            },
            &self.painter.small_semi_fmt,
            RectF::new(r.x + 12.0, r.y, msg_w.max(60.0), r.height),
            fg,
            1.0,
        );
        if let Some(btn) = self.layout.banner_retry_btn {
            let hovered = self.state.hovered == Some(FocusId::BannerRetry);
            self.fill_round(btn, 5.0, if hovered { 0xFEE4E2 } else { BG_CARD }, 1.0);
            self.stroke_round(btn, 5.0, border, 1.0, 1.0);
            self.draw_text("Retry", &self.painter.center_semi_fmt, btn, fg, 1.0);
            self.draw_focus_if(FocusId::BannerRetry, btn, 5.0);
        }
    }

    fn draw_footer(&self) {
        let fr = self.layout.footer_rect;
        self.fill_rect(fr, BG_CARD, 1.0);
        self.draw_line(fr.x, fr.y + 0.5, fr.right(), fr.y + 0.5, BORDER_SUBTLE, 1.0);

        // Blank when clean; dot + "Unsaved changes" ONLY when dirty.
        if self.state.is_dirty() {
            let dr = self.layout.dirty_rect;
            let dot = RectF::new(dr.x, dr.y + (dr.height - 7.0) * 0.5, 7.0, 7.0);
            self.fill_round(dot, 3.5, ACCENT, 1.0);
            self.draw_text(
                "Unsaved changes",
                &self.painter.small_semi_fmt,
                RectF::new(dr.x + 14.0, dr.y, dr.width - 14.0, dr.height),
                INK_MUTED,
                1.0,
            );
        }

        // Cancel button.
        let cb = self.layout.cancel_btn;
        let cancel_hover = self.state.hovered == Some(FocusId::Cancel);
        self.fill_round(
            cb,
            6.0,
            if cancel_hover {
                BG_BTN_SEC_HOVER
            } else {
                BG_BTN_SEC
            },
            1.0,
        );
        self.stroke_round(cb, 6.0, BORDER_SUBTLE, 1.0, 1.0);
        self.draw_text("Cancel", &self.painter.btn_fmt, cb, INK, 1.0);
        self.draw_focus_if(FocusId::Cancel, cb, 6.0);

        // Save button (disabled while saving).
        let sb = self.layout.save_btn;
        let saving = self.state.saving;
        let save_hover = !saving && self.state.hovered == Some(FocusId::Save);
        let save_bg = if saving {
            0x79C3AA
        } else if save_hover {
            ACCENT_HOVER
        } else {
            ACCENT
        };
        self.fill_round(sb, 6.0, save_bg, 1.0);
        self.draw_text(
            if saving { "Saving…" } else { "Save" },
            &self.painter.btn_fmt,
            sb,
            0xFFFFFF,
            1.0,
        );
        if !saving {
            self.draw_focus_if(FocusId::Save, sb, 6.0);
        }
    }
}
