//! Colours, spacing and the egui style: a neutral dark workspace (like a video editor, so the
//! picture reads true), one accent for actions and selection, a hue per donor, semantic colours
//! for the states.

use eframe::egui::{self, Color32, CornerRadius, Stroke, Visuals};

pub const BG: Color32 = Color32::from_rgb(17, 19, 23);
pub const PANEL: Color32 = Color32::from_rgb(24, 27, 32);
pub const RAISED: Color32 = Color32::from_rgb(31, 35, 41);
pub const BAR: Color32 = Color32::from_rgb(21, 24, 28);
pub const LINE: Color32 = Color32::from_rgb(43, 48, 56);
pub const LINE_SOFT: Color32 = Color32::from_rgb(34, 38, 44);
pub const TEXT: Color32 = Color32::from_rgb(230, 232, 235);
pub const TEXT_2: Color32 = Color32::from_rgb(201, 206, 212);
pub const MUTED: Color32 = Color32::from_rgb(148, 155, 165);
pub const FAINT: Color32 = Color32::from_rgb(125, 132, 142);
pub const ACCENT: Color32 = Color32::from_rgb(91, 156, 245);
pub const ON_ACCENT: Color32 = Color32::from_rgb(13, 15, 18);
pub const SELECT: Color32 = Color32::from_rgb(36, 56, 79);
pub const GOOD: Color32 = Color32::from_rgb(82, 194, 122);
pub const GOOD_BG: Color32 = Color32::from_rgb(21, 34, 26);
pub const GOOD_LINE: Color32 = Color32::from_rgb(44, 74, 54);
pub const WARN: Color32 = Color32::from_rgb(240, 180, 41);
pub const WARN_TEXT: Color32 = Color32::from_rgb(243, 212, 138);
pub const WARN_BG: Color32 = Color32::from_rgb(42, 36, 22);
pub const BAD: Color32 = Color32::from_rgb(239, 107, 107);
pub const BAD_BG: Color32 = Color32::from_rgb(45, 24, 24);
/// Original audio filling a gap (hatched).
pub const FILL: Color32 = Color32::from_rgb(224, 160, 80);
pub const FILL_DARK: Color32 = Color32::from_rgb(58, 44, 26);
pub const PROBE: Color32 = Color32::from_rgb(242, 210, 138);
pub const PLAYHEAD: Color32 = Color32::from_rgb(245, 245, 245);
pub const PICTURE_BG: Color32 = Color32::BLACK;

/// Donor hues, in donor order (teal, violet, rose, lime), then repeating.
const DONORS: [Color32; 4] = [
    Color32::from_rgb(63, 183, 166),
    Color32::from_rgb(179, 156, 242),
    Color32::from_rgb(232, 128, 160),
    Color32::from_rgb(160, 200, 90),
];

pub fn donor(i: usize) -> Color32 {
    DONORS[i % DONORS.len()]
}

pub const RADIUS: u8 = 6;
pub const CARD_RADIUS: u8 = 8;

/// Font family of the wordmark (Schibsted Grotesk Bold, OFL); nothing else uses it.
pub const WORDMARK: &str = "wordmark";

pub fn apply(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        WORDMARK.into(),
        egui::FontData::from_static(include_bytes!("../../../assets/fonts/SchibstedGrotesk-Bold.ttf")).into(),
    );
    fonts.families.insert(egui::FontFamily::Name(WORDMARK.into()), vec![WORDMARK.into()]);
    ctx.set_fonts(fonts);
    let mut v = Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = RAISED;
    v.extreme_bg_color = BG;
    v.faint_bg_color = RAISED;
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = Color32::from_rgb(156, 195, 255);
    v.selection.bg_fill = SELECT;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    let r = CornerRadius::same(RADIUS);
    for w in [
        &mut v.widgets.noninteractive,
        &mut v.widgets.inactive,
        &mut v.widgets.hovered,
        &mut v.widgets.active,
        &mut v.widgets.open,
    ] {
        w.corner_radius = r;
    }
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE_SOFT);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = RAISED;
    v.widgets.inactive.weak_bg_fill = RAISED;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_2);
    v.widgets.hovered.bg_fill = Color32::from_rgb(40, 45, 52);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(40, 45, 52);
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(70, 78, 90));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = SELECT;
    v.widgets.active.weak_bg_fill = SELECT;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.item_spacing = egui::vec2(8.0, 6.0);
        s.spacing.button_padding = egui::vec2(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.text_styles.insert(egui::TextStyle::Body, egui::FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Button, egui::FontId::proportional(13.5));
        s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(11.5));
        s.text_styles.insert(egui::TextStyle::Monospace, egui::FontId::monospace(12.5));
        s.text_styles.insert(egui::TextStyle::Heading, egui::FontId::proportional(19.0));
    });
}

/// Frame of a pill-shaped control group (track switcher, A/B toggle): one height and baseline.
pub fn pill_frame() -> egui::Frame {
    egui::Frame::new().fill(RAISED).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(16).inner_margin(3)
}

/// Placeholder text: dimmed and italic, so it never reads as a value.
pub fn hint(text: impl Into<String>) -> egui::RichText {
    egui::RichText::new(text).color(FAINT).italics()
}

/// Primary action button (accent fill).
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.to_string()).color(ON_ACCENT).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .min_size(egui::vec2(0.0, 34.0))
}

/// Secondary button.
pub fn secondary(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text.to_string()).color(TEXT)).min_size(egui::vec2(0.0, 34.0))
}

/// Small uppercase section label.
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(egui::RichText::new(text.to_uppercase()).size(11.0).color(MUTED).strong().extra_letter_spacing(0.7));
}

/// Hatched rectangle: original audio fills this stretch.
pub fn hatch(p: &egui::Painter, r: egui::Rect) {
    p.rect_filled(r, 0.0, FILL_DARK);
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    let step = 5.0;
    let mut x = r.left() - r.height();
    while x < r.right() {
        p.line_segment([egui::pos2(x, r.bottom()), egui::pos2(x + r.height(), r.top())], Stroke::new(1.6_f32, FILL));
        x += step;
    }
}

/// Drawn icons (one stroke weight), so no font glyph stands in for an icon.
pub mod icon {
    use super::*;
    use egui::{Painter, Pos2, Rect, Shape, pos2};

    /// Play: a triangle with softened corners (a same-colour stroke rounds the tips).
    pub fn play_round(p: &Painter, r: Rect, c: Color32) {
        let h = r.height() * 0.34;
        let w = h * 1.05;
        let o = r.center() + egui::vec2(w * 0.12, 0.0);
        let pts =
            vec![pos2(o.x - w / 2.0, o.y - h / 2.0), pos2(o.x + w / 2.0, o.y), pos2(o.x - w / 2.0, o.y + h / 2.0)];
        p.add(Shape::convex_polygon(pts.clone(), c, Stroke::NONE));
        p.add(Shape::closed_line(pts, Stroke::new(2.0_f32, c)));
    }

    /// Pause: two rounded bars.
    pub fn pause_round(p: &Painter, r: Rect, c: Color32) {
        let (w, h) = (r.width() * 0.11, r.height() * 0.34);
        let m = r.center();
        for dx in [-w * 1.05, w * 1.05] {
            p.rect_filled(Rect::from_center_size(pos2(m.x + dx, m.y), egui::vec2(w, h)), w / 2.0, c);
        }
    }

    /// Previous (`dir < 0`) / next spot to check: a chevron and the diamond that marks spots.
    pub fn mark_step(p: &Painter, r: Rect, c: Color32, dir: f32) {
        // The chevron sits on the side it points to, the diamond behind it: "‹◆" back, "◆›" on.
        let m = r.center();
        let s = Stroke::new(1.8_f32, c);
        let k = r.height() * 0.15;
        let tip = m.x + dir * r.width() * 0.2;
        let back = tip - dir * k * 0.9;
        p.line_segment([pos2(back, m.y - k), pos2(tip, m.y)], s);
        p.line_segment([pos2(tip, m.y), pos2(back, m.y + k)], s);
        diamond(p, pos2(m.x - dir * r.width() * 0.1, m.y), r.height() * 0.28, c);
    }

    /// Loop: an open circle with an arrow head.
    pub fn loop_arrow(p: &Painter, c: Pos2, size: f32, color: Color32) {
        let r = size * 0.36;
        let s = Stroke::new(1.6_f32, color);
        let pts: Vec<Pos2> = (0..=24)
            .map(|k| {
                let a = 0.35 + k as f32 / 24.0 * (std::f32::consts::TAU - 0.9);
                pos2(c.x + r * a.cos(), c.y + r * a.sin())
            })
            .collect();
        let end = *pts.last().unwrap();
        p.add(Shape::line(pts, s));
        p.line_segment([end, pos2(end.x + size * 0.2, end.y - size * 0.02)], s);
        p.line_segment([end, pos2(end.x + size * 0.04, end.y + size * 0.2)], s);
    }

    /// Picture split: a frame with a vertical (`vertical`) or horizontal divider.
    pub fn split(p: &Painter, c: Pos2, size: f32, color: Color32, vertical: bool) {
        let r = Rect::from_center_size(c, egui::vec2(size * 0.8, size * 0.56));
        p.rect_stroke(r, 2.0, Stroke::new(1.4_f32, color), egui::StrokeKind::Middle);
        if vertical {
            p.line_segment([pos2(c.x, r.top()), pos2(c.x, r.bottom())], Stroke::new(1.4_f32, color));
            p.rect_filled(Rect::from_min_max(pos2(c.x, r.top()), r.max), 1.0, color.gamma_multiply(0.45));
        } else {
            p.line_segment([pos2(r.left(), c.y), pos2(r.right(), c.y)], Stroke::new(1.4_f32, color));
            p.rect_filled(Rect::from_min_max(pos2(r.left(), c.y), r.max), 1.0, color.gamma_multiply(0.45));
        }
    }

    /// The app icon at small sizes (`assets/icon/driftless-small.svg`): two tyre-track arcs in the
    /// first two donor hues, without the tile, filling a square of side `size` centred on `c`.
    pub fn brand(p: &Painter, c: Pos2, size: f32) {
        // SVG units: the arcs span about (26..86, 28..87) of the 100 unit tile; centre them.
        let k = size / 62.0;
        let at = |x: f32, y: f32| pos2(c.x + (x - 56.0) * k, c.y + (y - 57.5) * k);
        let arc = |cx: f32, cy: f32, r: f32, a0: f32, a1: f32, color: Color32| {
            let pts: Vec<Pos2> = (0..=24)
                .map(|i| {
                    let a = (a0 + (a1 - a0) * i as f32 / 24.0).to_radians();
                    at(cx + r * a.cos(), cy + r * a.sin())
                })
                .collect();
            p.add(Shape::line(pts, Stroke::new(11.0 * k, color)));
            for end in [a0, a1] {
                let a = end.to_radians();
                p.circle_filled(at(cx + r * a.cos(), cy + r * a.sin()), 5.5 * k, color);
            }
        };
        // Both arcs share the centre (88, 90), as in the SVG; angles run clockwise from +x.
        arc(88.0, 90.0, 58.0, 192.1, 257.9, donor(0));
        arc(88.0, 90.0, 38.0, 192.0, 258.0, donor(1));
    }

    pub fn check(p: &Painter, c: Pos2, size: f32, color: Color32) {
        let s = Stroke::new(1.8_f32, color);
        let a = pos2(c.x - size * 0.32, c.y + size * 0.02);
        let b = pos2(c.x - size * 0.08, c.y + size * 0.26);
        let d = pos2(c.x + size * 0.34, c.y - size * 0.24);
        p.line_segment([a, b], s);
        p.line_segment([b, d], s);
    }

    /// A diamond: "check here" marker.
    pub fn diamond(p: &Painter, c: Pos2, size: f32, color: Color32) {
        let h = size / 2.0;
        p.add(Shape::convex_polygon(
            vec![pos2(c.x, c.y - h), pos2(c.x + h, c.y), pos2(c.x, c.y + h), pos2(c.x - h, c.y)],
            color,
            Stroke::NONE,
        ));
    }

    pub fn cross(p: &Painter, r: Rect, c: Color32) {
        let s = Stroke::new(1.5_f32, c);
        let k = r.width().min(r.height()) * 0.22;
        let m = r.center();
        p.line_segment([pos2(m.x - k, m.y - k), pos2(m.x + k, m.y + k)], s);
        p.line_segment([pos2(m.x - k, m.y + k), pos2(m.x + k, m.y - k)], s);
    }
}

/// A round button with a drawn icon; `fill` makes it the primary (accent) control.
pub fn round_button(
    ui: &mut egui::Ui,
    diameter: f32,
    fill: Option<Color32>,
    enabled: bool,
    tooltip: &str,
    draw: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(diameter, diameter), sense);
    let resp = resp.on_hover_text(tooltip);
    let p = ui.painter();
    let fill = fill.map(|f| if enabled { f } else { f.gamma_multiply(0.4) });
    let (bg, fg, stroke) = match fill {
        Some(f) => (if resp.hovered() { f.gamma_multiply(1.15) } else { f }, ON_ACCENT, Stroke::NONE),
        None => (
            if resp.hovered() { Color32::from_rgb(40, 45, 52) } else { Color32::TRANSPARENT },
            if enabled { TEXT } else { FAINT },
            Stroke::new(1.0_f32, LINE),
        ),
    };
    p.circle(rect.center(), diameter / 2.0, bg, stroke);
    draw(p, rect, fg);
    resp
}

/// A pill toggle with a drawn icon and a short label.
pub fn pill_toggle(
    ui: &mut egui::Ui,
    on: bool,
    enabled: bool,
    text: &str,
    tooltip: &str,
    draw: impl FnOnce(&egui::Painter, egui::Pos2, Color32),
) -> egui::Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), egui::FontId::proportional(13.0), TEXT);
    let size = egui::vec2(galley.size().x + 40.0, 30.0);
    let sense = if enabled { egui::Sense::click() } else { egui::Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let resp = resp.on_hover_text(tooltip);
    let p = ui.painter();
    let (bg, fg, stroke) = if !enabled {
        (RAISED, FAINT, Stroke::new(1.0_f32, LINE_SOFT))
    } else if on {
        (SELECT, Color32::from_rgb(230, 240, 255), Stroke::new(1.0_f32, ACCENT))
    } else if resp.hovered() {
        (Color32::from_rgb(40, 45, 52), TEXT, Stroke::new(1.0_f32, LINE))
    } else {
        (RAISED, TEXT_2, Stroke::new(1.0_f32, LINE))
    };
    p.rect(rect, CornerRadius::same(15), bg, stroke, egui::StrokeKind::Inside);
    draw(p, egui::pos2(rect.left() + 17.0, rect.center().y), fg);
    p.text(
        egui::pos2(rect.left() + 31.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        text,
        egui::FontId::proportional(13.0),
        fg,
    );
    resp
}

/// A button showing a drawn icon.
pub fn icon_button(
    ui: &mut egui::Ui,
    size: egui::Vec2,
    fill: Option<Color32>,
    tooltip: &str,
    draw: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let resp = resp.on_hover_text(tooltip);
    let v = ui.style().interact(&resp);
    let painter = ui.painter();
    let (bg, fg) = match fill {
        Some(f) => (if resp.hovered() { f.gamma_multiply(1.15) } else { f }, ON_ACCENT),
        None => (v.bg_fill, v.fg_stroke.color),
    };
    painter.rect(
        rect,
        CornerRadius::same(RADIUS),
        bg,
        if fill.is_some() { Stroke::NONE } else { v.bg_stroke },
        egui::StrokeKind::Inside,
    );
    draw(painter, rect, fg);
    resp
}
