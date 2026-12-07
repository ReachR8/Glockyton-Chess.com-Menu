use crate::themes::ThemePalette;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Vec2,
};

#[derive(Debug, Clone, Copy)]
pub struct UiPalette {
    pub accent: Color32,
    pub accent_light: Color32,
    pub bg_base: Color32,
    pub card_bg: Color32,
    pub card_border: Color32,
    pub pill_bg: Color32,
    pub text: Color32,
    pub muted: Color32,
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| -> u8 { (x as f32 + (y as f32 - x as f32) * t).round() as u8 };
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

impl UiPalette {
    pub fn from_theme(pal: ThemePalette) -> Self {
        let accent = Color32::from_rgb(pal.primary.r(), pal.primary.g(), pal.primary.b());
        let accent_light = lerp_color(accent, Color32::WHITE, 0.35);
        let dark_base = lerp_color(pal.bg_base, Color32::BLACK, 0.45);
        let card_bg = Color32::from_rgba_unmultiplied(dark_base.r(), dark_base.g(), dark_base.b(), 158);
        let pill_bg = Color32::from_rgba_unmultiplied(dark_base.r(), dark_base.g(), dark_base.b(), 198);
        let card_border = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64);
        Self {
            accent,
            accent_light,
            bg_base: pal.bg_base,
            card_bg,
            card_border,
            pill_bg,
            text: Color32::from_rgb(244, 246, 250),
            muted: Color32::from_rgb(168, 174, 188),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    AppLogo,
    Play,
    Openings,
    Themes,
    Account,
    Human,
    Shield,
    Clock,
    Explain,
    EvalBar,
    Star,
    MultiArrows,
    Target,
    Minimize,
    Close,
}

pub fn draw_icon(
    painter: &egui::Painter,
    center: Pos2,
    size: f32,
    kind: IconKind,
    color: Color32,
) {
    let r = size * 0.5;
    let stroke = Stroke::new(1.5, color);
    match kind {
        IconKind::AppLogo => {
            // Penrose triangle matching glockyton.cc website logo (split into convex quads)
            let p = |x: f32, y: f32| {
                Pos2::new(
                    center.x + (x - 32.0) / 28.0 * r,
                    center.y + (y - 32.0) / 28.0 * r,
                )
            };
            let teal_dark = Color32::from_rgb(15, 118, 110);
            let teal_light = Color32::from_rgb(94, 234, 212);
            for (quad, col) in [
                ([p(11.0, 53.2), p(53.0, 53.2), p(56.5, 47.1), p(21.5, 47.1)], teal_dark),
                ([p(11.0, 53.2), p(21.5, 47.1), p(32.0, 29.0), p(28.5, 22.9)], teal_dark),
                ([p(56.5, 47.1), p(35.5, 10.8), p(28.5, 10.8), p(46.0, 41.1)], teal_light),
                ([p(56.5, 47.1), p(46.0, 41.1), p(25.0, 41.1), p(21.5, 47.1)], teal_light),
                ([p(28.5, 10.8), p(7.5, 47.1), p(11.0, 53.2), p(28.5, 22.9)], color),
                ([p(28.5, 10.8), p(28.5, 22.9), p(39.0, 41.1), p(46.0, 41.1)], color),
            ] {
                painter.add(Shape::convex_polygon(quad.to_vec(), col, Stroke::NONE));
            }
        }
        IconKind::Play => {
            // Chess pawn silhouette
            painter.circle_filled(Pos2::new(center.x, center.y - r * 0.38), r * 0.28, color);
            let body = vec![
                Pos2::new(center.x - r * 0.18, center.y - r * 0.08),
                Pos2::new(center.x + r * 0.18, center.y - r * 0.08),
                Pos2::new(center.x + r * 0.44, center.y + r * 0.56),
                Pos2::new(center.x - r * 0.44, center.y + r * 0.56),
            ];
            painter.add(Shape::convex_polygon(body, color, Stroke::NONE));
        }
        IconKind::Openings => {
            // Open book
            let left = vec![
                Pos2::new(center.x, center.y - r * 0.42),
                Pos2::new(center.x - r * 0.65, center.y - r * 0.55),
                Pos2::new(center.x - r * 0.65, center.y + r * 0.45),
                Pos2::new(center.x, center.y + r * 0.56),
            ];
            let right = vec![
                Pos2::new(center.x, center.y - r * 0.42),
                Pos2::new(center.x + r * 0.65, center.y - r * 0.55),
                Pos2::new(center.x + r * 0.65, center.y + r * 0.45),
                Pos2::new(center.x, center.y + r * 0.56),
            ];
            painter.add(Shape::closed_line(left, stroke));
            painter.add(Shape::closed_line(right, stroke));
        }
        IconKind::Themes => {
            // Palette ring + dots
            painter.circle_stroke(center, r * 0.65, stroke);
            painter.circle_filled(Pos2::new(center.x - r * 0.25, center.y - r * 0.18), r * 0.14, color);
            painter.circle_filled(Pos2::new(center.x + r * 0.24, center.y - r * 0.18), r * 0.14, color);
            painter.circle_filled(Pos2::new(center.x - r * 0.15, center.y + r * 0.24), r * 0.16, color);
        }
        IconKind::Account => {
            // User head & shoulders
            painter.circle_stroke(Pos2::new(center.x, center.y - r * 0.28), r * 0.28, stroke);
            let arc = vec![
                Pos2::new(center.x - r * 0.55, center.y + r * 0.58),
                Pos2::new(center.x - r * 0.35, center.y + r * 0.18),
                Pos2::new(center.x + r * 0.35, center.y + r * 0.18),
                Pos2::new(center.x + r * 0.55, center.y + r * 0.58),
            ];
            painter.add(Shape::line(arc, stroke));
        }
        IconKind::Human => {
            // Crown
            let pts = vec![
                Pos2::new(center.x - r * 0.65, center.y + r * 0.45),
                Pos2::new(center.x - r * 0.72, center.y - r * 0.35),
                Pos2::new(center.x - r * 0.28, center.y + r * 0.05),
                Pos2::new(center.x, center.y - r * 0.55),
                Pos2::new(center.x + r * 0.28, center.y + r * 0.05),
                Pos2::new(center.x + r * 0.72, center.y - r * 0.35),
                Pos2::new(center.x + r * 0.65, center.y + r * 0.45),
            ];
            painter.add(Shape::closed_line(pts, stroke));
        }
        IconKind::Shield => {
            let pts = vec![
                Pos2::new(center.x, center.y - r * 0.68),
                Pos2::new(center.x + r * 0.56, center.y - r * 0.42),
                Pos2::new(center.x + r * 0.46, center.y + r * 0.22),
                Pos2::new(center.x, center.y + r * 0.68),
                Pos2::new(center.x - r * 0.46, center.y + r * 0.22),
                Pos2::new(center.x - r * 0.56, center.y - r * 0.42),
            ];
            painter.add(Shape::closed_line(pts, stroke));
        }
        IconKind::Clock => {
            painter.circle_stroke(center, r * 0.64, stroke);
            painter.line_segment([center, Pos2::new(center.x, center.y - r * 0.38)], stroke);
            painter.line_segment(
                [center, Pos2::new(center.x + r * 0.32, center.y + r * 0.14)],
                stroke,
            );
        }
        IconKind::Explain => {
            painter.circle_stroke(center, r * 0.66, stroke);
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "?",
                FontId::proportional(size * 0.78),
                color,
            );
        }
        IconKind::EvalBar => {
            let pill = Rect::from_center_size(center, Vec2::new(r * 0.68, r * 1.32));
            let top = Rect::from_min_max(pill.min, Pos2::new(pill.right(), center.y));
            painter.rect_filled(top, CornerRadius::same(2), color);
            painter.rect_stroke(pill, CornerRadius::same(3), stroke, StrokeKind::Inside);
        }
        IconKind::Star => {
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let rad = if i % 2 == 0 { r * 0.72 } else { r * 0.32 };
                let ang = -std::f32::consts::FRAC_PI_2
                    + (i as f32) * std::f32::consts::PI / 5.0;
                pts.push(Pos2::new(center.x + rad * ang.cos(), center.y + rad * ang.sin()));
            }
            painter.add(Shape::closed_line(pts, stroke));
        }
        IconKind::MultiArrows => {
            let a1 = Pos2::new(center.x - r * 0.55, center.y + r * 0.35);
            let a2 = Pos2::new(center.x + r * 0.55, center.y - r * 0.35);
            painter.line_segment([a1, a2], stroke);
            painter.line_segment([a2, Pos2::new(a2.x - r * 0.38, a2.y)], stroke);
            painter.line_segment([a2, Pos2::new(a2.x, a2.y + r * 0.38)], stroke);
            let b1 = Pos2::new(center.x - r * 0.25, center.y + r * 0.6);
            let b2 = Pos2::new(center.x + r * 0.55, center.y + r * 0.2);
            painter.line_segment([b1, b2], Stroke::new(1.2, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), 170)));
        }
        IconKind::Target => {
            let arm = r * 0.36;
            let d = r * 0.62;
            for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = Pos2::new(center.x + sx * d, center.y + sy * d);
                painter.line_segment([corner, Pos2::new(corner.x - sx * arm, corner.y)], stroke);
                painter.line_segment([corner, Pos2::new(corner.x, corner.y - sy * arm)], stroke);
            }
        }
        IconKind::Minimize => {
            painter.line_segment(
                [
                    Pos2::new(center.x - r * 0.45, center.y),
                    Pos2::new(center.x + r * 0.45, center.y),
                ],
                Stroke::new(1.8, color),
            );
        }
        IconKind::Close => {
            let d = r * 0.42;
            let st = Stroke::new(1.8, color);
            painter.line_segment(
                [Pos2::new(center.x - d, center.y - d), Pos2::new(center.x + d, center.y + d)],
                st,
            );
            painter.line_segment(
                [Pos2::new(center.x + d, center.y - d), Pos2::new(center.x - d, center.y + d)],
                st,
            );
        }
    }
}

pub fn glass_card<R>(
    ui: &mut egui::Ui,
    pal: &UiPalette,
    radius: u8,
    margin: Margin,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(pal.card_bg)
        .stroke(Stroke::new(1.0, pal.card_border))
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(margin)
        .show(ui, add_contents)
        .inner
}

pub fn hairline_divider(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left() + 8.0, rect.center().y),
            Pos2::new(rect.right() - 8.0, rect.center().y),
        ],
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 16)),
    );
}

#[allow(clippy::too_many_arguments)]
pub fn feature_tile(
    ui: &mut egui::Ui,
    icon: IconKind,
    title: &str,
    subtitle: &str,
    paid_locked: bool,
    value: &mut bool,
    hover_text: &str,
    pal: &UiPalette,
    size: Vec2,
) -> bool {
    let sense = if paid_locked { Sense::hover() } else { Sense::click() };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let mut changed = false;
    if !paid_locked && resp.clicked() {
        *value = !*value;
        changed = true;
    }

    let active = *value && !paid_locked;
    let how_on = ui
        .ctx()
        .animate_bool_responsive(resp.id.with("tile"), active);
    let fill = if active {
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 34)
    } else if !paid_locked && resp.hovered() {
        Color32::from_rgba_unmultiplied(255, 255, 255, 16)
    } else {
        pal.card_bg
    };
    let border = if active {
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 145)
    } else {
        Color32::from_rgba_unmultiplied(255, 255, 255, if paid_locked { 14 } else { 24 })
    };

    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(11), fill);
    p.rect_stroke(rect, CornerRadius::same(11), Stroke::new(1.0, border), StrokeKind::Inside);

    let icon_col = if paid_locked {
        Color32::from_rgb(108, 112, 124)
    } else if active {
        pal.accent_light
    } else {
        pal.muted
    };
    draw_icon(
        p,
        Pos2::new(rect.left() + 18.0, rect.top() + 17.0),
        14.0,
        icon,
        icon_col,
    );

    if paid_locked {
        let badge_rect = Rect::from_center_size(
            Pos2::new(rect.right() - 24.0, rect.top() + 14.0),
            Vec2::new(34.0, 15.0),
        );
        p.rect_filled(
            badge_rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(251, 191, 36, 35),
        );
        p.text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            "PAID",
            FontId::proportional(9.0),
            Color32::from_rgb(251, 191, 36),
        );
    } else {
        let dot_col = lerp_color(Color32::from_rgb(78, 82, 95), pal.accent_light, how_on);
        p.circle_filled(Pos2::new(rect.right() - 12.0, rect.top() + 12.0), 3.8, dot_col);
    }

    p.text(
        Pos2::new(rect.left() + 12.0, rect.bottom() - 23.0),
        egui::Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.5),
        if paid_locked {
            Color32::from_rgb(135, 140, 152)
        } else if active {
            Color32::WHITE
        } else {
            pal.text
        },
    );
    p.text(
        Pos2::new(rect.left() + 12.0, rect.bottom() - 10.0),
        egui::Align2::LEFT_CENTER,
        if paid_locked { "Paid Only" } else { subtitle },
        FontId::proportional(10.0),
        pal.muted,
    );

    if !hover_text.is_empty() {
        resp.on_hover_text(hover_text);
    }
    changed
}

#[allow(clippy::too_many_arguments)]
pub fn toggle_row(
    ui: &mut egui::Ui,
    icon: IconKind,
    label: &str,
    paid_locked: bool,
    value: &mut bool,
    hover_text: &str,
    pal: &UiPalette,
) -> bool {
    let row_h = 32.0;
    let (row_rect, row_resp) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), row_h),
        if paid_locked { Sense::hover() } else { Sense::click() },
    );
    if !paid_locked && row_resp.hovered() {
        ui.painter().rect_filled(
            row_rect,
            CornerRadius::same(6),
            Color32::from_rgba_unmultiplied(255, 255, 255, 10),
        );
    }

    let icon_col = if paid_locked {
        Color32::from_rgb(115, 118, 128)
    } else if *value {
        pal.accent
    } else {
        pal.muted
    };
    draw_icon(
        ui.painter(),
        Pos2::new(row_rect.left() + 16.0, row_rect.center().y),
        14.0,
        icon,
        icon_col,
    );

    let text_col = if paid_locked {
        Color32::from_rgb(135, 140, 152)
    } else {
        pal.text
    };
    ui.painter().text(
        Pos2::new(row_rect.left() + 34.0, row_rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        text_col,
    );

    if paid_locked {
        let badge_rect = Rect::from_center_size(
            Pos2::new(row_rect.right() - 70.0, row_rect.center().y),
            Vec2::new(36.0, 16.0),
        );
        ui.painter().rect_filled(
            badge_rect,
            CornerRadius::same(5),
            Color32::from_rgba_unmultiplied(251, 191, 36, 35),
        );
        ui.painter().text(
            badge_rect.center(),
            egui::Align2::CENTER_CENTER,
            "PAID",
            FontId::proportional(9.5),
            Color32::from_rgb(251, 191, 36),
        );
    }

    let switch_rect = Rect::from_center_size(
        Pos2::new(row_rect.right() - 25.0, row_rect.center().y),
        Vec2::new(42.0, 22.0),
    );
    let mut changed = false;
    if !paid_locked && row_resp.clicked() {
        *value = !*value;
        changed = true;
    }

    let how_on = ui
        .ctx()
        .animate_bool_responsive(row_resp.id.with("sw"), *value && !paid_locked);
    let p = ui.painter();
    let off_bg = Color32::from_rgba_unmultiplied(82, 86, 98, if !paid_locked { 155 } else { 85 });
    p.rect_filled(switch_rect, CornerRadius::same(11), off_bg);
    if how_on > 0.01 {
        let a = (how_on * 245.0).round() as u8;
        let l = Color32::from_rgba_unmultiplied(pal.accent_light.r(), pal.accent_light.g(), pal.accent_light.b(), a);
        let r_col = Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), a);
        p.rect_filled(switch_rect, CornerRadius::same(11), r_col);
        p.rect_filled(
            Rect::from_min_max(switch_rect.min, Pos2::new(switch_rect.center().x + 4.0, switch_rect.bottom())),
            CornerRadius::same(11),
            l,
        );
    }
    let thumb_x = egui::lerp((switch_rect.left() + 11.0)..=(switch_rect.right() - 11.0), how_on);
    let thumb_c = Pos2::new(thumb_x, switch_rect.center().y);
    p.circle_filled(
        thumb_c + Vec2::new(0.0, 1.0),
        8.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, 90),
    );
    p.circle_filled(
        thumb_c,
        8.5,
        if paid_locked {
            Color32::from_rgb(155, 160, 170)
        } else {
            Color32::WHITE
        },
    );

    if !hover_text.is_empty() {
        row_resp.on_hover_text(hover_text);
    }

    changed
}

pub fn elo_gradient_slider(
    ui: &mut egui::Ui,
    elo: &mut u16,
    min: u16,
    max: u16,
    pal: &UiPalette,
) -> bool {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 26.0), Sense::click_and_drag());
    let span = (max.saturating_sub(min)).max(1) as f32;
    let mut changed = false;

    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let pad = 10.0;
            let track_w = (rect.width() - pad * 2.0).max(1.0);
            let t = ((pos.x - (rect.left() + pad)) / track_w).clamp(0.0, 1.0);
            let new_val = (min as f32 + t * span).round() as u16;
            let clamped = new_val.clamp(min, max);
            if clamped != *elo {
                *elo = clamped;
                changed = true;
            }
        }
    }

    let pad = 10.0;
    let rail = Rect::from_min_max(
        Pos2::new(rect.left() + pad, rect.center().y - 3.5),
        Pos2::new(rect.right() - pad, rect.center().y + 3.5),
    );
    let t = ((*elo as f32 - min as f32) / span).clamp(0.0, 1.0);
    let knob_x = egui::lerp(rail.left()..=rail.right(), t);
    let p = ui.painter();

    // Inactive dark rail
    p.rect_filled(
        rail,
        CornerRadius::same(4),
        Color32::from_rgba_unmultiplied(60, 62, 72, 175),
    );

    // Smooth gradient fill on active left segment
    let segs = 12;
    let active_w = (knob_x - rail.left()).max(0.0);
    if active_w > 2.0 {
        for i in 0..segs {
            let f0 = i as f32 / segs as f32;
            let f1 = (i + 1) as f32 / segs as f32;
            let x0 = rail.left() + active_w * f0;
            let x1 = rail.left() + active_w * f1;
            let col = lerp_color(pal.accent_light, pal.accent, (f0 + f1) * 0.5);
            let cr = if i == 0 {
                CornerRadius { nw: 4, sw: 4, ne: 0, se: 0 }
            } else {
                CornerRadius::ZERO
            };
            p.rect_filled(
                Rect::from_min_max(Pos2::new(x0, rail.top()), Pos2::new(x1, rail.bottom())),
                cr,
                col,
            );
        }
    }

    // Glowing halo + crisp white circular thumb
    let knob = Pos2::new(knob_x, rail.center().y);
    p.circle_filled(
        knob,
        13.5,
        Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 65),
    );
    p.circle_filled(
        knob + Vec2::new(0.0, 1.0),
        9.5,
        Color32::from_rgba_unmultiplied(0, 0, 0, 110),
    );
    p.circle_filled(knob, 9.5, Color32::WHITE);

    changed
}

pub fn segmented_pills<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    items: &[(T, &str)],
    selected: &mut T,
    pal: &UiPalette,
    height: f32,
) -> bool {
    let width = ui.available_width();
    let (container_rect, container_resp) =
        ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    ui.painter().rect_filled(
        container_rect,
        CornerRadius::same(10),
        pal.pill_bg,
    );
    ui.painter().rect_stroke(
        container_rect,
        CornerRadius::same(10),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 22)),
        StrokeKind::Inside,
    );

    let count = items.len().max(1) as f32;
    let inner = container_rect.shrink(3.0);
    let slot_w = inner.width() / count;
    let mut changed = false;

    for (idx, (val, label)) in items.iter().enumerate() {
        let slot = Rect::from_min_max(
            Pos2::new(inner.left() + idx as f32 * slot_w, inner.top()),
            Pos2::new(inner.left() + (idx + 1) as f32 * slot_w, inner.bottom()),
        );
        let resp = ui.interact(slot, container_resp.id.with(("seg", idx)), Sense::click());
        let is_sel = *selected == *val;
        if resp.clicked() && !is_sel {
            *selected = *val;
            changed = true;
        }

        if is_sel {
            ui.painter().rect_filled(slot, CornerRadius::same(8), pal.accent);
            ui.painter().rect_stroke(
                slot,
                CornerRadius::same(8),
                Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 65)),
                StrokeKind::Inside,
            );
        } else if resp.hovered() {
            ui.painter().rect_filled(
                slot,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(255, 255, 255, 14),
            );
        }

        ui.painter().text(
            slot.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            FontId::proportional(12.5),
            if is_sel { Color32::WHITE } else { pal.muted },
        );
    }

    changed
}

pub fn nav_tab_bar<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    tabs: &[(T, IconKind, &str)],
    selected: &mut T,
    pal: &UiPalette,
) -> bool {
    let width = ui.available_width();
    let (bar_rect, bar_resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::hover());
    ui.painter().rect_filled(
        bar_rect,
        CornerRadius::same(11),
        pal.pill_bg,
    );
    ui.painter().rect_stroke(
        bar_rect,
        CornerRadius::same(11),
        Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)),
        StrokeKind::Inside,
    );

    let count = tabs.len().max(1) as f32;
    let inner = bar_rect.shrink(3.0);
    let slot_w = inner.width() / count;
    let mut changed = false;

    for (idx, (val, icon, label)) in tabs.iter().enumerate() {
        let slot = Rect::from_min_max(
            Pos2::new(inner.left() + idx as f32 * slot_w, inner.top()),
            Pos2::new(inner.left() + (idx + 1) as f32 * slot_w, inner.bottom()),
        );
        let resp = ui.interact(slot, bar_resp.id.with(("nav", idx)), Sense::click());
        let is_sel = *selected == *val;
        if resp.clicked() && !is_sel {
            *selected = *val;
            changed = true;
        }

        if is_sel {
            ui.painter().rect_filled(
                slot,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 38),
            );
            ui.painter().rect_stroke(
                slot,
                CornerRadius::same(8),
                Stroke::new(
                    1.0,
                    Color32::from_rgba_unmultiplied(pal.accent.r(), pal.accent.g(), pal.accent.b(), 110),
                ),
                StrokeKind::Inside,
            );
            ui.painter().line_segment(
                [
                    Pos2::new(slot.center().x - 12.0, slot.bottom() - 2.0),
                    Pos2::new(slot.center().x + 12.0, slot.bottom() - 2.0),
                ],
                Stroke::new(2.0, pal.accent_light),
            );
        } else if resp.hovered() {
            ui.painter().rect_filled(
                slot,
                CornerRadius::same(8),
                Color32::from_rgba_unmultiplied(255, 255, 255, 10),
            );
        }

        let col = if is_sel { pal.text } else { pal.muted };
        let icon_col = if is_sel { pal.accent } else { pal.muted };
        let total_w = 14.0 + label.len() as f32 * 6.4;
        let start_x = (slot.center().x - total_w * 0.5).max(slot.left() + 6.0);
        draw_icon(
            ui.painter(),
            Pos2::new(start_x + 5.0, slot.center().y),
            12.0,
            *icon,
            icon_col,
        );
        ui.painter().text(
            Pos2::new(start_x + 15.0, slot.center().y),
            egui::Align2::LEFT_CENTER,
            *label,
            FontId::proportional(11.8),
            col,
        );
    }

    changed
}

pub fn gradient_action_button(
    ui: &mut egui::Ui,
    label: &str,
    color: Color32,
    enabled: bool,
) -> Response {
    let width = ui.available_width();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 36.0), sense);
    let p = ui.painter();

    let fill = if !enabled {
        Color32::from_rgba_unmultiplied(60, 64, 74, 150)
    } else if resp.hovered() {
        lerp_color(color, Color32::WHITE, 0.14)
    } else {
        color
    };

    p.rect_filled(
        rect.translate(Vec2::new(0.0, 2.0)),
        CornerRadius::same(10),
        Color32::from_rgba_unmultiplied(0, 0, 0, 110),
    );
    p.rect_filled(rect, CornerRadius::same(10), fill);
    if enabled {
        p.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 70)),
            StrokeKind::Inside,
        );
    }
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.5),
        if enabled { Color32::WHITE } else { Color32::from_rgb(160, 165, 175) },
    );

    resp
}

pub fn glass_chip_button(ui: &mut egui::Ui, label: &str, enabled: bool, pal: &UiPalette) -> Response {
    let btn = egui::Button::new(
        egui::RichText::new(label)
            .size(12.0)
            .color(if enabled { pal.text } else { Color32::from_rgb(120, 124, 134) }),
    )
    .fill(Color32::from_rgba_unmultiplied(14, 12, 18, 178))
    .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 24)))
    .corner_radius(CornerRadius::same(8))
    .min_size(Vec2::new(0.0, 30.0));
    ui.add_enabled(enabled, btn)
}

pub fn styled_text_input(
    ui: &mut egui::Ui,
    text: &mut String,
    hint: &str,
    password: bool,
    enabled: bool,
    width: f32,
) -> Response {
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(8, 7, 11, 200))
        .stroke(Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 28)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.add_enabled(
                enabled,
                egui::TextEdit::singleline(text)
                    .password(password)
                    .hint_text(hint)
                    .frame(egui::Frame::NONE)
                    .desired_width(width),
            )
        })
        .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::themes::AppPreferences;

    #[test]
    fn test_ui_palette_from_theme() {
        let prefs = AppPreferences::default();
        let pal = UiPalette::from_theme(prefs.active_palette());
        assert_eq!(pal.accent.a(), 255);
        assert!(pal.card_bg.a() < 200);
        assert!(pal.card_bg.a() > 100);
    }
}
