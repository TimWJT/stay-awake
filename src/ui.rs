//! The main window's look: palette, layout (a list of shapes plus hit boxes, in DIPs) and the
//! Direct2D/DirectWrite renderer. Mirrors the WPF `MainWindow.xaml` + `App.xaml` styles.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_IGNORE, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_PIXEL_FORMAT, D2D1_FIGURE_END_CLOSED, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle, D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_SOFTWARE,
    D2D1_ROUNDED_RECT, D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP,
    DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::HDC;
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows_numerics::Vector2;

#[allow(non_snake_case)]
fn D2D_POINT_2F(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

use crate::controller::{Duration, NoticeKind};
use crate::power::BatteryStatus;

// ---------------------------------------------------------------------------------------------
// Palette
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub u32);

impl Color {
    fn d2d(self, opacity: f32) -> D2D1_COLOR_F {
        D2D1_COLOR_F {
            r: ((self.0 >> 16) & 0xff) as f32 / 255.0,
            g: ((self.0 >> 8) & 0xff) as f32 / 255.0,
            b: (self.0 & 0xff) as f32 / 255.0,
            a: opacity,
        }
    }
    /// For GDI (`COLORREF` is 0x00BBGGRR).
    pub fn colorref(self) -> u32 {
        ((self.0 & 0xff) << 16) | (self.0 & 0xff00) | ((self.0 >> 16) & 0xff)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color,
    pub card: Color,
    pub card_alt: Color,
    pub border: Color,
    pub text: Color,
    pub sub: Color,
    pub accent: Color,
    pub accent_text: Color,
    pub amber_bg: Color,
    pub amber_border: Color,
    pub amber_fg: Color,
    pub moon_bg: Color,
    pub moon_fg: Color,
    pub good_bg: Color,
    pub good_fg: Color,
    pub info_bg: Color,
    pub info_fg: Color,
    pub warn_bg: Color,
    pub warn_fg: Color,
    pub danger_bg: Color,
    pub danger_fg: Color,
    pub input_bg: Color,
}

impl Palette {
    /// Light = the WPF light theme. Dark = the WPF dark theme on the App Development dark tokens
    /// (#131417 canvas, #1e2025 cards, #272a31 elevated, #2b2e38 borders, #f0f1f5 / #9ea3b2 text).
    pub fn new(dark: bool) -> Palette {
        let c = |light: u32, dark_: u32| Color(if dark { dark_ } else { light });
        Palette {
            bg: c(0xF4F5F7, 0x131417),
            card: c(0xFFFFFF, 0x1E2025),
            card_alt: c(0xF8F9FB, 0x272A31),
            border: c(0xE2E5EA, 0x2B2E38),
            text: c(0x1A1D23, 0xF0F1F5),
            sub: c(0x5D6673, 0x9EA3B2),
            accent: c(0xD97706, 0xF59E0B),
            accent_text: c(0xFFFFFF, 0x141007),
            amber_bg: c(0xFEF3C7, 0x32260C),
            amber_border: c(0xF59E0B, 0xB47A14),
            amber_fg: c(0x92400E, 0xFCD34D),
            moon_bg: c(0xEBEEF3, 0x272A31),
            moon_fg: c(0x64748B, 0x94A3B8),
            good_bg: c(0xE7F6EC, 0x14301E),
            good_fg: c(0x166534, 0x6EE7A0),
            info_bg: c(0xE8F0FE, 0x172447),
            info_fg: c(0x1E40AF, 0x9DBBFF),
            warn_bg: c(0xFEF3C7, 0x3A2A08),
            warn_fg: c(0x92400E, 0xFCD34D),
            danger_bg: c(0xFEE2E2, 0x3B181A),
            danger_fg: c(0x991B1B, 0xFCA5A5),
            input_bg: c(0xFFFFFF, 0x131417),
        }
    }
}

/// Windows "apps use light theme" setting.
pub fn windows_uses_dark() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let mut value = 1u32;
    let mut size = 4u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            windows::core::w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            windows::core::w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut _ as *mut _),
            Some(&mut size),
        )
    };
    ok.is_ok() && value == 0
}

// ---------------------------------------------------------------------------------------------
// Layout
// ---------------------------------------------------------------------------------------------

pub const CLIENT_W: f32 = 502.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub l: f32,
    pub t: f32,
    pub r: f32,
    pub b: f32,
}

impl Rect {
    pub fn new(l: f32, t: f32, r: f32, b: f32) -> Rect {
        Rect { l, t, r, b }
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.l && x < self.r && y >= self.t && y < self.b
    }
    fn d2d(self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.l, top: self.t, right: self.r, bottom: self.b }
    }
    fn inset(self, d: f32) -> Rect {
        Rect::new(self.l + d, self.t + d, self.r - d, self.b - d)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Normal = 400,
    Medium = 500,
    SemiBold = 600,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    TurnOff,
    InstallUpdate,
    DismissNotice,
    Preset(usize),
    CustomStart,
    LockPc,
    ScreenOff,
    LidClosed,
    CheckUpdates,
    AutoUpdate,
    Quit,
}

pub enum Shape {
    Fill { r: Rect, radius: f32, color: Color, opacity: f32 },
    Stroke { r: Rect, radius: f32, color: Color, opacity: f32 },
    Text { r: Rect, text: String, size: f32, weight: Weight, color: Color, center: bool, wrap: bool, opacity: f32 },
    Sun { cx: f32, cy: f32 },
    Moon { cx: f32, cy: f32, color: Color },
    Check { r: Rect, on: bool, hover: bool },
}

pub struct Layout {
    pub shapes: Vec<Shape>,
    pub hits: Vec<(Rect, Action)>,
    /// Where the hours / minutes edit boxes go (the EDIT child windows sit inside these).
    pub edits: [Rect; 2],
    pub height: f32,
}

/// Everything the window shows.
pub struct View<'a> {
    pub pal: &'a Palette,
    pub active: bool,
    pub detail: String,
    pub active_preset: Option<Duration>,
    pub last_label: &'static str,
    pub screen_off: bool,
    pub state_lid: bool,
    pub lid_pref: bool,
    pub auto_update: bool,
    pub battery: BatteryStatus,
    pub update: Option<String>,
    pub installing: bool,
    pub checking: bool,
    pub notice: Option<(&'a str, NoticeKind)>,
    pub version: String,
    pub hover: Option<Action>,
    pub pressed: Option<Action>,
    pub edit_focus: Option<usize>,
}

pub trait Measure {
    /// (width, height) of `text`, wrapped at `max_w` if `wrap`.
    fn measure(&self, text: &str, size: f32, weight: Weight, max_w: f32, wrap: bool) -> (f32, f32);
}

struct Builder<'a> {
    m: &'a dyn Measure,
    v: &'a View<'a>,
    out: Layout,
}

/// WPF button looks.
#[derive(Clone, Copy)]
enum Style {
    Pill,
    ActivePill,
    Action,
    TurnOff,
}

impl Builder<'_> {
    fn line_h(&self, size: f32) -> f32 {
        self.m.measure("Ag", size, Weight::Normal, 1000.0, false).1
    }

    fn text(&mut self, r: Rect, text: &str, size: f32, weight: Weight, color: Color, wrap: bool) {
        self.out.shapes.push(Shape::Text {
            r,
            text: text.to_string(),
            size,
            weight,
            color,
            center: false,
            wrap,
            opacity: 1.0,
        });
    }

    /// Size of a button with this text and padding (border 1 included).
    fn button_size(&self, text: &str, size: f32, weight: Weight, pad_x: f32, pad_y: f32) -> (f32, f32) {
        let (w, _) = self.m.measure(text, size, weight, 1000.0, false);
        (w.ceil() + 2.0 * pad_x + 2.0, self.line_h(size).ceil() + 2.0 * pad_y + 2.0)
    }

    #[allow(clippy::too_many_arguments)]
    fn button(&mut self, r: Rect, text: &str, size: f32, style: Style, action: Action, enabled: bool) {
        let p = self.v.pal;
        let (bg, border, fg, weight) = match style {
            Style::Pill => (p.card_alt, p.border, p.text, Weight::Medium),
            Style::ActivePill => (p.accent, p.accent, p.accent_text, Weight::SemiBold),
            Style::Action => (p.card, p.border, p.text, Weight::Medium),
            Style::TurnOff => (p.danger_bg, p.danger_bg, p.danger_fg, Weight::SemiBold),
        };
        let hover = enabled && self.v.hover == Some(action);
        let opacity = if !enabled {
            0.5
        } else if self.v.pressed == Some(action) && hover {
            0.85
        } else {
            1.0
        };
        self.out.shapes.push(Shape::Fill { r, radius: 8.0, color: bg, opacity });
        self.out.shapes.push(Shape::Stroke {
            r: r.inset(0.5),
            radius: 7.5,
            color: if hover { p.accent } else { border },
            opacity,
        });
        self.out.shapes.push(Shape::Text {
            r,
            text: text.to_string(),
            size,
            weight,
            color: fg,
            center: true,
            wrap: false,
            opacity,
        });
        if enabled {
            self.out.hits.push((r, action));
        }
    }

    /// Accent-coloured text button (C# `LinkButton`): padding 4,2.
    fn link(&mut self, x: f32, cy: f32, text: &str, size: f32, color: Color, action: Action, enabled: bool) -> Rect {
        let (w, h) = self.m.measure(text, size, Weight::Normal, 1000.0, false);
        let r = Rect::new(x, cy - h / 2.0 - 2.0, x + w.ceil() + 8.0, cy + h / 2.0 + 2.0);
        let opacity = if !enabled {
            0.45
        } else if self.v.hover == Some(action) {
            0.78
        } else {
            1.0
        };
        self.out.shapes.push(Shape::Text {
            r,
            text: text.to_string(),
            size,
            weight: Weight::Normal,
            color,
            center: true,
            wrap: false,
            opacity,
        });
        if enabled {
            self.out.hits.push((r, action));
        }
        r
    }

    /// Check box + label; returns the row's right edge.
    fn checkbox(&mut self, x: f32, cy: f32, label: &str, size: f32, color: Color, on: bool, action: Action) -> f32 {
        let boxr = Rect::new(x, cy - 8.0, x + 16.0, cy + 8.0);
        let hover = self.v.hover == Some(action);
        self.out.shapes.push(Shape::Check { r: boxr, on, hover });
        let (w, h) = self.m.measure(label, size, Weight::Normal, 1000.0, false);
        let tr = Rect::new(x + 22.0, cy - h / 2.0, x + 22.0 + w.ceil() + 1.0, cy + h / 2.0);
        self.text(tr, label, size, Weight::Normal, color, false);
        self.out.hits.push((Rect::new(x, cy - h / 2.0 - 2.0, tr.r, cy + h / 2.0 + 2.0), action));
        tr.r
    }

    fn card(&mut self, r: Rect, fill: Color, border: Color) {
        self.out.shapes.push(Shape::Fill { r, radius: 12.0, color: fill, opacity: 1.0 });
        self.out.shapes.push(Shape::Stroke { r: r.inset(0.5), radius: 11.5, color: border, opacity: 1.0 });
    }

    fn divider(&mut self, x0: f32, x1: f32, y: f32) {
        let c = self.v.pal.border;
        self.out.shapes.push(Shape::Fill { r: Rect::new(x0, y, x1, y + 1.0), radius: 0.0, color: c, opacity: 1.0 });
    }
}

pub fn layout(v: &View, m: &dyn Measure) -> Layout {
    let mut b = Builder {
        m,
        v,
        out: Layout { shapes: Vec::with_capacity(96), hits: Vec::new(), edits: [Rect::new(0., 0., 0., 0.); 2], height: 0.0 },
    };
    let p = *v.pal;
    let (x0, x1) = (22.0f32, CLIENT_W - 22.0);
    let mut y = 20.0f32;

    // ---- Hero status card ----
    {
        let (ix0, ix1) = (x0 + 19.0, x1 - 19.0);
        let text_x0 = ix0 + 50.0 + 15.0;
        let mut text_x1 = ix1;
        let mut button = None;
        if v.active {
            let (bw, bh) = b.button_size("Turn off", 13.5, Weight::SemiBold, 14.0, 8.0);
            text_x1 = ix1 - bw - 12.0;
            button = Some((bw, bh));
        }
        let title = if v.active { "Staying awake" } else { "Off" };
        let tw = text_x1 - text_x0;
        let (_, title_h) = m.measure(title, 20.0, Weight::SemiBold, tw, true);
        let (_, detail_h) = m.measure(&v.detail, 13.0, Weight::Normal, tw, true);
        let text_h = title_h + 3.0 + detail_h;
        let inner_h = text_h.max(50.0).max(button.map_or(0.0, |b| b.1));
        let card = Rect::new(x0, y, x1, y + inner_h + 34.0);
        b.card(card, if v.active { p.amber_bg } else { p.card }, if v.active { p.amber_border } else { p.border });
        let cy = y + 17.0 + inner_h / 2.0;
        b.out.shapes.push(Shape::Fill {
            r: Rect::new(ix0, cy - 25.0, ix0 + 50.0, cy + 25.0),
            radius: 25.0,
            color: if v.active { p.card } else { p.moon_bg },
            opacity: 1.0,
        });
        if v.active {
            b.out.shapes.push(Shape::Sun { cx: ix0 + 25.0, cy });
        } else {
            b.out.shapes.push(Shape::Moon { cx: ix0 + 25.0, cy, color: p.moon_fg });
        }
        let ty = cy - text_h / 2.0;
        b.text(Rect::new(text_x0, ty, text_x1, ty + title_h), title, 20.0, Weight::SemiBold, if v.active { p.amber_fg } else { p.text }, true);
        b.text(Rect::new(text_x0, ty + title_h + 3.0, text_x1, ty + text_h), &v.detail, 13.0, Weight::Normal, p.sub, true);
        if let Some((bw, bh)) = button {
            b.button(Rect::new(ix1 - bw, cy - bh / 2.0, ix1, cy + bh / 2.0), "Turn off", 13.5, Style::TurnOff, Action::TurnOff, true);
        }
        y = card.b;
    }

    // ---- Update banner ----
    if let Some(version) = &v.update {
        y += 12.0;
        let (ix0, ix1) = (x0 + 14.0, x1 - 14.0);
        let label = if v.installing { "Downloading…".to_string() } else { format!("Install v{version}") };
        let (bw, bh) = b.button_size(&label, 12.5, Weight::SemiBold, 12.0, 6.0);
        let text = format!("Stay Awake v{version} is available.");
        let tw = ix1 - bw - 10.0 - ix0;
        let (_, th) = m.measure(&text, 13.5, Weight::Medium, tw, true);
        let inner = th.max(bh);
        let r = Rect::new(x0, y, x1, y + inner + 20.0);
        b.out.shapes.push(Shape::Fill { r, radius: 10.0, color: p.info_bg, opacity: 1.0 });
        let cy = y + 10.0 + inner / 2.0;
        b.text(Rect::new(ix0, cy - th / 2.0, ix0 + tw, cy + th / 2.0), &text, 13.5, Weight::Medium, p.info_fg, true);
        b.button(Rect::new(ix1 - bw, cy - bh / 2.0, ix1, cy + bh / 2.0), &label, 12.5, Style::ActivePill, Action::InstallUpdate, !v.installing);
        y = r.b;
    }

    // ---- Notice banner ----
    if let Some((text, kind)) = v.notice {
        y += 12.0;
        let (bg, fg) = match kind {
            NoticeKind::Warning => (p.warn_bg, p.warn_fg),
            NoticeKind::Error => (p.danger_bg, p.danger_fg),
            NoticeKind::Info => (p.info_bg, p.info_fg),
        };
        let (ix0, ix1) = (x0 + 14.0, x1 - 14.0);
        let (xw, xh) = m.measure("✕", 13.0, Weight::Normal, 100.0, false);
        let link_w = xw.ceil() + 8.0;
        let tw = ix1 + 4.0 - link_w - 8.0 - ix0;
        let (_, th) = m.measure(text, 13.5, Weight::Normal, tw, true);
        let inner = th.max(xh + 2.0);
        let r = Rect::new(x0, y, x1, y + inner + 20.0);
        b.out.shapes.push(Shape::Fill { r, radius: 10.0, color: bg, opacity: 1.0 });
        let cy = y + 10.0 + inner / 2.0;
        b.text(Rect::new(ix0, cy - th / 2.0, ix0 + tw, cy + th / 2.0), text, 13.5, Weight::Normal, fg, true);
        let top = y + 10.0 - 2.0;
        b.link(ix1 + 4.0 - link_w, top + (xh + 4.0) / 2.0, "✕", 13.0, p.sub, Action::DismissNotice, true);
        y = r.b;
    }

    // ---- Keep PC awake card ----
    {
        y += 14.0;
        let top = y;
        let (ix0, ix1) = (x0 + 19.0, x1 - 19.0);
        let mut iy = y + 17.0;
        let (_, hh) = m.measure("Keep PC awake", 15.0, Weight::SemiBold, 1000.0, false);
        let heading = Rect::new(ix0, iy, ix1, iy + hh);
        iy += hh + 12.0;
        // Shapes for the card go first; remember where.
        let card_index = b.out.shapes.len();
        b.text(heading, "Keep PC awake", 15.0, Weight::SemiBold, p.text, false);

        let col = (ix1 - ix0 + 6.0) / 5.0;
        let pill_h = b.line_h(13.5).ceil() + 20.0;
        for (i, d) in Duration::ALL.iter().enumerate() {
            let bx = ix0 - 3.0 + i as f32 * col + 3.0;
            let selected = v.active && v.active_preset == Some(*d);
            b.button(
                Rect::new(bx, iy, bx + col - 6.0, iy + pill_h),
                d.button(),
                13.5,
                if selected { Style::ActivePill } else { Style::Pill },
                Action::Preset(i),
                true,
            );
        }
        iy += pill_h + 12.0;

        // Custom row
        let (sw, sh) = b.button_size("Start custom", 13.5, Weight::Medium, 14.0, 6.0);
        let edit_h = b.line_h(13.5).ceil() + 14.0;
        let row_h = sh.max(edit_h);
        let cy = iy + row_h / 2.0;
        let mut x = ix0;
        let label = |b: &mut Builder, x: &mut f32, text: &str, before: f32, after: f32| {
            *x += before;
            let (w, h) = m.measure(text, 13.5, Weight::Normal, 1000.0, false);
            b.text(Rect::new(*x, cy - h / 2.0, *x + w.ceil() + 1.0, cy + h / 2.0), text, 13.5, Weight::Normal, p.sub, false);
            *x += w.ceil() + after;
        };
        label(&mut b, &mut x, "Custom:", 0.0, 10.0);
        let edit = |b: &mut Builder, x: &mut f32, i: usize| {
            let r = Rect::new(*x, cy - edit_h / 2.0, *x + 48.0, cy + edit_h / 2.0);
            b.out.shapes.push(Shape::Fill { r, radius: 7.0, color: p.input_bg, opacity: 1.0 });
            let focused = v.edit_focus == Some(i);
            b.out.shapes.push(Shape::Stroke { r: r.inset(0.5), radius: 6.5, color: if focused { p.accent } else { p.border }, opacity: 1.0 });
            b.out.edits[i] = r;
            *x += 48.0;
        };
        edit(&mut b, &mut x, 0);
        label(&mut b, &mut x, "hr", 6.0, 12.0);
        edit(&mut b, &mut x, 1);
        label(&mut b, &mut x, "min", 6.0, 0.0);
        b.button(Rect::new(ix1 - sw, cy - sh / 2.0, ix1, cy + sh / 2.0), "Start custom", 13.5, Style::Pill, Action::CustomStart, true);
        iy += row_h + 14.0;
        b.divider(ix0, ix1, iy);
        iy += 15.0;

        let (_, ah) = b.button_size("Lock PC", 14.0, Weight::Medium, 14.0, 10.0);
        let lock = if v.active {
            "Lock PC (already staying awake)".to_string()
        } else {
            format!("Lock PC and stay awake {}", v.last_label)
        };
        b.button(Rect::new(ix0, iy, ix1, iy + ah), &lock, 14.0, Style::Action, Action::LockPc, true);
        iy += ah + 8.0;
        let screen = if v.active {
            if v.screen_off {
                "Screen goes dark after 1 min (click to cancel)".to_string()
            } else {
                "Turn screen off after 1 min (no password)".to_string()
            }
        } else {
            format!("Turn screen off, no password, stay awake {}", v.last_label)
        };
        b.button(Rect::new(ix0, iy, ix1, iy + ah), &screen, 14.0, Style::Action, Action::ScreenOff, true);
        iy += ah + 8.0;
        let hint = "Lock asks for your password when you come back. Screen off doesn't: the screen goes dark after 1 minute without use, and moving the mouse brings it back.";
        let (_, hint_h) = m.measure(hint, 12.5, Weight::Normal, ix1 - ix0, true);
        b.text(Rect::new(ix0, iy, ix1, iy + hint_h), hint, 12.5, Weight::Normal, p.sub, true);
        iy += hint_h;
        let card = Rect::new(x0, top, x1, iy + 17.0);
        // Card background goes under everything drawn for it.
        let fill = Shape::Fill { r: card, radius: 12.0, color: p.card, opacity: 1.0 };
        let stroke = Shape::Stroke { r: card.inset(0.5), radius: 11.5, color: p.border, opacity: 1.0 };
        b.out.shapes.insert(card_index, stroke);
        b.out.shapes.insert(card_index, fill);
        y = card.b;
    }

    // ---- Options and power status card ----
    {
        y += 14.0;
        let top = y;
        let card_index = b.out.shapes.len();
        let (ix0, ix1) = (x0 + 19.0, x1 - 19.0);
        let mut iy = y + 16.0;
        let lh = b.line_h(13.5);
        b.checkbox(ix0, iy + lh / 2.0, "Stay awake with the lid closed", 13.5, p.text, v.lid_pref, Action::LidClosed);
        iy += lh + 3.0;
        let hint = "On battery, Windows may still pause your jobs with the lid closed. Keep it open, or plug in. Never put a running laptop in a bag.";
        let (_, hh) = m.measure(hint, 12.5, Weight::Normal, ix1 - ix0 - 24.0, true);
        b.text(Rect::new(ix0 + 24.0, iy, ix1, iy + hh), hint, 12.5, Weight::Normal, p.sub, true);
        iy += hh + 13.0;
        b.divider(ix0, ix1, iy);
        iy += 14.0;

        // Battery safety row
        let bat = v.battery;
        let (badge_text, badge_bg, badge_fg) = if !bat.has_battery {
            ("Plugged in (desktop)".to_string(), p.card_alt, p.text)
        } else {
            let source = if bat.on_battery { "On battery" } else { "Plugged in" };
            let text = match bat.percent {
                Some(pct) => format!("{source} · {pct}%"),
                None => source.to_string(),
            };
            if bat.too_low {
                (text, p.warn_bg, p.warn_fg)
            } else if !bat.on_battery {
                (text, p.good_bg, p.good_fg)
            } else {
                (text, p.card_alt, p.text)
            }
        };
        let (_, h1) = m.measure("Battery safety", 13.5, Weight::Medium, 1000.0, false);
        let sub = "Automatically turns off at 20% on battery.";
        let (_, h2) = m.measure(sub, 12.5, Weight::Normal, 1000.0, false);
        let left_h = h1 + 1.0 + h2;
        let (bw, bh) = b.button_size(&badge_text, 12.5, Weight::Medium, 9.0, 3.0);
        let row_h = left_h.max(bh);
        let cy = iy + row_h / 2.0;
        let ly = cy - left_h / 2.0;
        b.text(Rect::new(ix0, ly, ix1 - bw - 10.0, ly + h1), "Battery safety", 13.5, Weight::Medium, p.text, false);
        b.text(Rect::new(ix0, ly + h1 + 1.0, ix1 - bw - 10.0, ly + left_h), sub, 12.5, Weight::Normal, p.sub, false);
        let badge = Rect::new(ix1 - bw, cy - bh / 2.0, ix1, cy + bh / 2.0);
        b.out.shapes.push(Shape::Fill { r: badge, radius: 6.0, color: badge_bg, opacity: 1.0 });
        b.out.shapes.push(Shape::Stroke { r: badge.inset(0.5), radius: 5.5, color: p.border, opacity: 1.0 });
        b.out.shapes.push(Shape::Text { r: badge, text: badge_text, size: 12.5, weight: Weight::Medium, color: badge_fg, center: true, wrap: false, opacity: 1.0 });
        iy += row_h + 12.0;
        b.divider(ix0, ix1, iy);
        iy += 13.0;

        let (_, h1) = m.measure("Windows power plan", 13.5, Weight::Medium, 1000.0, false);
        b.text(Rect::new(ix0, iy, ix1, iy + h1), "Windows power plan", 13.5, Weight::Medium, p.text, false);
        iy += h1 + 2.0;
        let plan = if v.active {
            let lid = if v.state_lid { " · Lid close: Do nothing" } else { "" };
            let screen = if v.screen_off { " · Dark screen after: 1 min" } else { "" };
            format!("Sleep & display timeout: Never (plugged in & battery){lid}{screen}. Originals saved and restored automatically.")
        } else {
            "Untouched — sleep settings are at your normal values.".to_string()
        };
        let (_, ph) = m.measure(&plan, 12.5, Weight::Normal, ix1 - ix0, true);
        b.text(Rect::new(ix0, iy, ix1, iy + ph), &plan, 12.5, Weight::Normal, p.sub, true);
        iy += ph;
        let card = Rect::new(x0, top, x1, iy + 16.0);
        b.out.shapes.insert(card_index, Shape::Stroke { r: card.inset(0.5), radius: 11.5, color: p.border, opacity: 1.0 });
        b.out.shapes.insert(card_index, Shape::Fill { r: card, radius: 12.0, color: p.card, opacity: 1.0 });
        y = card.b;
    }

    // ---- Footer ----
    {
        y += 14.0;
        let (fx0, fx1) = (x0 + 2.0, x1 - 2.0);
        let (qw, qh) = b.button_size("Quit", 12.5, Weight::Medium, 14.0, 5.0);
        let row_h = qh.max(b.line_h(12.5) + 4.0);
        let cy = y + row_h / 2.0;
        b.button(Rect::new(fx1 - qw, cy - qh / 2.0, fx1, cy + qh / 2.0), "Quit", 12.5, Style::Pill, Action::Quit, true);
        let mut x = fx0;
        let plain = |b: &mut Builder, x: &mut f32, text: &str| {
            let (w, h) = m.measure(text, 12.5, Weight::Normal, 1000.0, false);
            b.text(Rect::new(*x, cy - h / 2.0, *x + w.ceil() + 1.0, cy + h / 2.0), text, 12.5, Weight::Normal, p.sub, false);
            *x += w.ceil();
        };
        plain(&mut b, &mut x, &v.version);
        plain(&mut b, &mut x, " · ");
        let check_label = if v.checking { "Checking…" } else { "Check for updates" };
        let r = b.link(x, cy, check_label, 12.5, p.accent, Action::CheckUpdates, !v.checking && !v.installing);
        x = r.r;
        plain(&mut b, &mut x, " · ");
        b.checkbox(x + 2.0, cy, "Auto-check", 12.5, p.sub, v.auto_update, Action::AutoUpdate);
        y += row_h + 20.0;
    }

    b.out.height = y.ceil();
    b.out
}

// ---------------------------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------------------------

pub struct Renderer {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    formats: RefCell<HashMap<(u32, Weight), IDWriteTextFormat>>,
    rt: Option<ID2D1DCRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    round: ID2D1StrokeStyle,
}

impl Renderer {
    pub fn new() -> windows::core::Result<Renderer> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let round = d2d.CreateStrokeStyle(
                &D2D1_STROKE_STYLE_PROPERTIES {
                    startCap: D2D1_CAP_STYLE_ROUND,
                    endCap: D2D1_CAP_STYLE_ROUND,
                    ..Default::default()
                },
                None,
            )?;
            Ok(Renderer { d2d, dwrite, formats: RefCell::new(HashMap::new()), rt: None, brush: None, round })
        }
    }

    fn format(&self, size: f32, weight: Weight) -> Option<IDWriteTextFormat> {
        let key = ((size * 10.0) as u32, weight);
        if let Some(f) = self.formats.borrow().get(&key) {
            return Some(f.clone());
        }
        let family = crate::util::wide("Segoe UI");
        let locale = crate::util::wide("en-us");
        let f = unsafe {
            self.dwrite
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    None,
                    DWRITE_FONT_WEIGHT(weight as i32),
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size,
                    PCWSTR(locale.as_ptr()),
                )
                .ok()?
        };
        self.formats.borrow_mut().insert(key, f.clone());
        Some(f)
    }

    fn text_layout(&self, text: &str, size: f32, weight: Weight, w: f32, h: f32, wrap: bool, center: bool) -> Option<IDWriteTextLayout> {
        let fmt = self.format(size, weight)?;
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let l = self.dwrite.CreateTextLayout(&wide, &fmt, w.max(1.0), h.max(1.0)).ok()?;
            let _ = l.SetWordWrapping(if wrap { DWRITE_WORD_WRAPPING_WRAP } else { DWRITE_WORD_WRAPPING_NO_WRAP });
            let _ = l.SetTextAlignment(if center { DWRITE_TEXT_ALIGNMENT_CENTER } else { DWRITE_TEXT_ALIGNMENT_LEADING });
            let _ = l.SetParagraphAlignment(if center {
                windows::Win32::Graphics::DirectWrite::DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            Some(l)
        }
    }

    /// Frees the render target (and the GPU memory behind it) while the window is hidden.
    pub fn release(&mut self) {
        self.rt = None;
        self.brush = None;
    }

    /// The DC target is bound to the window's size on every paint; nothing to do here.
    pub fn resize(&mut self, _w: u32, _h: u32) {}

    pub fn set_dpi(&mut self, dpi: u32) {
        if let Some(rt) = &self.rt {
            unsafe { rt.SetDpi(dpi as f32, dpi as f32) };
        }
    }

    /// A software DC render target, bound to the paint DC each time. Unlike a software HWND
    /// target it keeps no second full-window buffer (Battery Check measured ~12 MB vs ~35 MB),
    /// and it keeps the graphics driver out of the process.
    fn ensure_target(&mut self, dpi: u32) -> Option<ID2D1DCRenderTarget> {
        if let Some(rt) = &self.rt {
            return Some(rt.clone());
        }
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
                ..Default::default()
            };
            let rt = self.d2d.CreateDCRenderTarget(&props).ok()?;
            rt.SetDpi(dpi as f32, dpi as f32);
            self.brush = rt.CreateSolidColorBrush(&Color(0).d2d(1.0), None).ok();
            self.rt = Some(rt.clone());
            Some(rt)
        }
    }

    fn brush(&self, c: Color, opacity: f32) -> Option<&ID2D1SolidColorBrush> {
        let b = self.brush.as_ref()?;
        unsafe { b.SetColor(&c.d2d(opacity)) };
        Some(b)
    }

    /// Draws into `hdc` (from BeginPaint).
    pub fn render(&mut self, hwnd: HWND, hdc: HDC, dpi: u32, bg: Color, shapes: &[Shape], pal: &Palette) {
        let Some(rt) = self.ensure_target(dpi) else { return };
        unsafe {
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            if rt.BindDC(hdc, &rc).is_err() {
                return;
            }
            rt.SetDpi(dpi as f32, dpi as f32);
            rt.BeginDraw();
            rt.Clear(Some(&bg.d2d(1.0)));
            for s in shapes {
                self.draw(&rt, s, pal);
            }
            if let Err(e) = rt.EndDraw(None, None) {
                // Device lost (or anything else): make a new target next paint.
                let _ = e.code() == windows::Win32::Foundation::D2DERR_RECREATE_TARGET;
                self.release();
            }
        }
    }

    unsafe fn draw(&self, rt: &ID2D1DCRenderTarget, s: &Shape, pal: &Palette) {
        unsafe {
            match s {
                Shape::Fill { r, radius, color, opacity } => {
                    let Some(b) = self.brush(*color, *opacity) else { return };
                    if *radius == 0.0 {
                        rt.FillRectangle(&r.d2d(), b);
                    } else {
                        rt.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: *radius, radiusY: *radius }, b);
                    }
                }
                Shape::Stroke { r, radius, color, opacity } => {
                    let Some(b) = self.brush(*color, *opacity) else { return };
                    rt.DrawRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: *radius, radiusY: *radius }, b, 1.0, None);
                }
                Shape::Text { r, text, size, weight, color, center, wrap, opacity } => {
                    let Some(l) = self.text_layout(text, *size, *weight, r.r - r.l, r.b - r.t, *wrap, *center) else { return };
                    let Some(b) = self.brush(*color, *opacity) else { return };
                    rt.DrawTextLayout(D2D_POINT_2F(r.l, r.t), &l, b, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                }
                Shape::Sun { cx, cy } => {
                    // The 32x32 sun from the WPF canvas, centred.
                    let Some(b) = self.brush(Color(0xF59E0B), 1.0) else { return };
                    let (ox, oy) = (cx - 16.0, cy - 16.0);
                    rt.FillEllipse(
                        &D2D1_ELLIPSE { point: D2D_POINT_2F(cx + 0.0, cy + 0.0), radiusX: 7.0, radiusY: 7.0 },
                        b,
                    );
                    let rays = [
                        (16.0, 2.0, 16.0, 5.5),
                        (16.0, 26.5, 16.0, 30.0),
                        (2.0, 16.0, 5.5, 16.0),
                        (26.5, 16.0, 30.0, 16.0),
                        (6.1, 6.1, 8.6, 8.6),
                        (23.4, 23.4, 25.9, 25.9),
                        (25.9, 6.1, 23.4, 8.6),
                        (8.6, 23.4, 6.1, 25.9),
                    ];
                    for (a, b_, c, d) in rays {
                        rt.DrawLine(
                            D2D_POINT_2F(ox + a, oy + b_),
                            D2D_POINT_2F(ox + c, oy + d),
                            b,
                            2.5,
                            &self.round,
                        );
                    }
                }
                Shape::Moon { cx, cy, color } => {
                    if let Some(g) = self.moon(*cx, *cy) {
                        if let Some(b) = self.brush(*color, 1.0) {
                            rt.FillGeometry(&g, b, None);
                        }
                    }
                }
                Shape::Check { r, on, hover } => {
                    let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: 3.0, radiusY: 3.0 };
                    if *on {
                        if let Some(b) = self.brush(pal.accent, 1.0) {
                            rt.FillRoundedRectangle(&rr, b);
                        }
                        if let Some(b) = self.brush(pal.accent_text, 1.0) {
                            let p = |x: f32, y: f32| D2D_POINT_2F(r.l + x, r.t + y);
                            rt.DrawLine(p(4.0, 8.5), p(7.0, 11.5), b, 2.0, &self.round);
                            rt.DrawLine(p(7.0, 11.5), p(12.5, 5.0), b, 2.0, &self.round);
                        }
                    } else {
                        if let Some(b) = self.brush(pal.input_bg, 1.0) {
                            rt.FillRoundedRectangle(&rr, b);
                        }
                        let inner = D2D1_ROUNDED_RECT { rect: r.inset(0.5).d2d(), radiusX: 2.5, radiusY: 2.5 };
                        if let Some(b) = self.brush(if *hover { pal.accent } else { pal.sub }, 1.0) {
                            rt.DrawRoundedRectangle(&inner, b, 1.0, None);
                        }
                    }
                }
            }
        }
    }

    /// The WPF crescent `M 19.5,14.8 A 9.5,9.5 0 1 1 9.2,4.5 A 7.5,7.5 0 0 0 19.5,14.8 Z`,
    /// stretched uniformly into 24x24 and centred.
    fn moon(&self, cx: f32, cy: f32) -> Option<ID2D1PathGeometry> {
        // Bounds of that path in its own units (computed once with GetBounds).
        const B: (f32, f32, f32, f32) = moon_bounds();
        let scale = 24.0 / (B.2 - B.0).max(B.3 - B.1);
        let ox = cx - (B.0 + B.2) / 2.0 * scale;
        let oy = cy - (B.1 + B.3) / 2.0 * scale;
        let p = |x: f32, y: f32| D2D_POINT_2F(ox + x * scale, oy + y * scale);
        unsafe {
            let g = self.d2d.CreatePathGeometry().ok()?;
            let sink = g.Open().ok()?;
            sink.BeginFigure(p(19.5, 14.8), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(9.2, 4.5),
                size: D2D_SIZE_F { width: 9.5 * scale, height: 9.5 * scale },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_LARGE,
            });
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(19.5, 14.8),
                size: D2D_SIZE_F { width: 7.5 * scale, height: 7.5 * scale },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(g)
        }
    }
}

/// Bounds (left, top, right, bottom) of the moon path. The big arc's circle has radius 9.5 and
/// centre (10.04, 13.96); the arc runs clockwise from 5° to 265°, so it reaches the circle's left
/// and bottom edges, and the two end points give the top and right.
const fn moon_bounds() -> (f32, f32, f32, f32) {
    (0.54, 4.5, 19.5, 23.46)
}

impl Measure for Renderer {
    fn measure(&self, text: &str, size: f32, weight: Weight, max_w: f32, wrap: bool) -> (f32, f32) {
        let Some(l) = self.text_layout(text, size, weight, max_w, 10_000.0, wrap, false) else {
            return (0.0, size * 1.33);
        };
        let mut m = DWRITE_TEXT_METRICS::default();
        unsafe {
            if l.GetMetrics(&mut m).is_err() {
                return (0.0, size * 1.33);
            }
        }
        (m.widthIncludingTrailingWhitespace, m.height)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Measure for Fixed {
        fn measure(&self, text: &str, size: f32, _: Weight, max_w: f32, wrap: bool) -> (f32, f32) {
            let w = text.chars().count() as f32 * size * 0.5;
            let lines = if wrap { (w / max_w).ceil().max(1.0) } else { 1.0 };
            (w.min(if wrap { max_w } else { f32::MAX }), lines * size * 1.33)
        }
    }

    fn view(pal: &Palette, active: bool, notice: Option<(&'static str, NoticeKind)>) -> Layout {
        let v = View {
            pal,
            active,
            detail: "Your Windows sleep settings are untouched.".into(),
            active_preset: active.then_some(Duration::OneHour),
            last_label: Duration::FourHours.label(),
            screen_off: false,
            state_lid: false,
            lid_pref: false,
            auto_update: true,
            battery: BatteryStatus::from_raw(1, 0, 80),
            update: active.then(|| "9.9.9".to_string()),
            installing: false,
            checking: false,
            notice,
            version: "v1.1.0".into(),
            hover: None,
            pressed: None,
            edit_focus: None,
        };
        layout(&v, &Fixed)
    }

    #[test]
    fn lays_out_every_control_and_grows_with_banners() {
        let pal = Palette::new(true);
        let off = view(&pal, false, None);
        let actions: Vec<Action> = off.hits.iter().map(|h| h.1).collect();
        for a in [Action::Preset(0), Action::Preset(4), Action::CustomStart, Action::LockPc, Action::ScreenOff, Action::LidClosed, Action::CheckUpdates, Action::AutoUpdate, Action::Quit] {
            assert!(actions.contains(&a), "{a:?}");
        }
        assert!(!actions.contains(&Action::TurnOff));
        let on = view(&pal, true, Some(("Something happened", NoticeKind::Warning)));
        let actions: Vec<Action> = on.hits.iter().map(|h| h.1).collect();
        for a in [Action::TurnOff, Action::InstallUpdate, Action::DismissNotice] {
            assert!(actions.contains(&a), "{a:?}");
        }
        assert!(on.height > off.height + 80.0);
        for h in &on.hits {
            assert!(h.0.l >= 0.0 && h.0.r <= CLIENT_W && h.0.b <= on.height, "{:?}", h);
        }
        assert!(off.edits[0].r <= off.edits[1].l);
    }
}
