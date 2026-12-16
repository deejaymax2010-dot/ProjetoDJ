use egui::{
    Color32, CornerRadius, FontFamily, FontId, Frame, Pos2, Rect, RichText, Sense, Stroke,
    TextStyle, Ui, Vec2, Visuals,
};

// Stage Console Pro Palette (Obsidian Matte + Warm Amber Deck A + Electric Cyan Deck B)
pub const BG_MAIN: Color32 = Color32::from_rgb(14, 16, 20);
pub const BG_PANEL: Color32 = Color32::from_rgb(22, 26, 34);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(31, 37, 48);
pub const BG_HOVER: Color32 = Color32::from_rgb(42, 50, 65);
pub const BG_ACTIVE: Color32 = Color32::from_rgb(52, 62, 82);
pub const BG_INPUT: Color32 = Color32::from_rgb(11, 13, 17);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(40, 48, 64);
pub const BORDER_STRONG: Color32 = Color32::from_rgb(61, 73, 96);

pub const DECK_A: Color32 = Color32::from_rgb(245, 158, 11); // Warm Amber Gold (ON AIR)
pub const DECK_B: Color32 = Color32::from_rgb(6, 182, 212);  // Electric Cyan (STANDBY)
pub const KEY_LOCK_GREEN: Color32 = Color32::from_rgb(16, 185, 129);
pub const AUTOMIX_PURPLE: Color32 = Color32::from_rgb(168, 85, 247);
pub const WARN_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const WARN_RED: Color32 = Color32::from_rgb(239, 68, 68);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(241, 245, 249);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(196, 205, 218);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(132, 144, 166);
pub const DARK_TEXT_ON_ACCENT: Color32 = Color32::from_rgb(12, 14, 18);

pub fn scaled(base: f32, scale: f32) -> f32 {
    (base * scale).round()
}

pub fn apply_studio_theme(ctx: &egui::Context, font_scale: f32) {
    let scale = font_scale.clamp(0.85, 1.35);
    ctx.set_theme(egui::Theme::Dark);

    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_PANEL;
    visuals.window_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.window_corner_radius = CornerRadius::same(8);
    visuals.menu_corner_radius = CornerRadius::same(6);
    visuals.panel_fill = BG_MAIN;
    visuals.faint_bg_color = Color32::from_rgb(20, 20, 23);
    visuals.extreme_bg_color = BG_INPUT;
    visuals.striped = true;

    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.weak_bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(7);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(7);

    visuals.widgets.hovered.bg_fill = BG_HOVER;
    visuals.widgets.hovered.weak_bg_fill = BG_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, DECK_A);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, Color32::WHITE);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(7);

    visuals.widgets.active.bg_fill = BG_ACTIVE;
    visuals.widgets.active.weak_bg_fill = BG_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, DECK_A);
    visuals.widgets.active.fg_stroke = Stroke::new(1.2_f32, Color32::WHITE);
    visuals.widgets.active.corner_radius = CornerRadius::same(7);

    visuals.widgets.open.bg_fill = BG_ELEVATED;
    visuals.widgets.open.weak_bg_fill = BG_ELEVATED;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, BORDER_STRONG);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.open.corner_radius = CornerRadius::same(7);

    visuals.selection.bg_fill = Color32::from_rgba_premultiplied(0, 210, 255, 58);
    visuals.selection.stroke = Stroke::new(1.2_f32, DECK_A);

    ctx.all_styles_mut(|style| {
        style.visuals = visuals.clone();
        style.text_styles = [
            (
                TextStyle::Small,
                FontId::new(12.5 * scale, FontFamily::Proportional),
            ),
            (
                TextStyle::Body,
                FontId::new(14.5 * scale, FontFamily::Proportional),
            ),
            (
                TextStyle::Button,
                FontId::new(14.0 * scale, FontFamily::Proportional),
            ),
            (
                TextStyle::Monospace,
                FontId::new(14.0 * scale, FontFamily::Monospace),
            ),
            (
                TextStyle::Heading,
                FontId::new(20.0 * scale, FontFamily::Proportional),
            ),
        ]
        .into();
        style.spacing.item_spacing = Vec2::new(8.0, 6.0);
        style.spacing.button_padding = Vec2::new(10.0, 6.0);
        style.spacing.interact_size = Vec2::new(36.0, 26.0 * scale);
        style.spacing.slider_rail_height = 6.0;
        style.interaction.selectable_labels = false;
    });
}

pub fn draw_pill(
    ui: &mut Ui,
    text: &str,
    fg: Color32,
    bg: Color32,
    border: Option<Color32>,
    font_size: f32,
) {
    let mut frame = Frame::new()
        .fill(bg)
        .corner_radius(6.0)
        .inner_margin(Vec2::new(8.0, 3.0));
    if let Some(b_col) = border {
        frame = frame.stroke(Stroke::new(1.0_f32, b_col));
    }
    frame.show(ui, |ui| {
        ui.label(RichText::new(text).size(font_size).strong().color(fg));
    });
}

pub fn format_time(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00".to_string();
    }
    let total = secs.floor() as u64;
    let mins = total / 60;
    let rem = total % 60;
    format!("{mins:02}:{rem:02}")
}

pub fn format_time_tenths(secs: f64) -> String {
    if !secs.is_finite() || secs <= 0.0 {
        return "00:00.0".to_string();
    }
    let total_tenths = (secs * 10.0).floor() as u64;
    let tenths = total_tenths % 10;
    let total_secs = total_tenths / 10;
    let mins = total_secs / 60;
    let rem = total_secs % 60;
    format!("{mins:02}:{rem:02}.{tenths}")
}

pub fn draw_vu_meter(ui: &mut Ui, left: f32, right: f32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, BG_INPUT);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(2.5);
    let col_w = ((inner.width() - 2.0) * 0.5).max(2.0);
    let levels = [left.clamp(0.0, 1.0), right.clamp(0.0, 1.0)];
    let segments = ((inner.height() / 5.5).floor() as usize).clamp(8, 14);
    let seg_gap = 1.5;
    let seg_h =
        ((inner.height() - (segments as f32 - 1.0) * seg_gap) / segments as f32).max(1.5);

    for (ch_idx, level) in levels.into_iter().enumerate() {
        let x0 = inner.min.x + ch_idx as f32 * (col_w + 2.0);
        let lit_count = (level * segments as f32).ceil() as usize;
        for s in 0..segments {
            let y1 = inner.max.y - s as f32 * (seg_h + seg_gap);
            let y0 = (y1 - seg_h).max(inner.min.y);
            let seg_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x0 + col_w, y1));
            let active = s < lit_count;
            let color = if !active {
                Color32::from_rgb(22, 27, 38)
            } else if s >= segments - 2 {
                WARN_RED
            } else if s >= segments - 5 {
                Color32::from_rgb(255, 200, 48)
            } else {
                KEY_LOCK_GREEN
            };
            painter.rect_filled(seg_rect, 1.5, color);
        }
    }
}

pub fn draw_vu_meter_horizontal(ui: &mut Ui, left: f32, right: f32, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, BG_INPUT);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(2.0);
    let row_gap = 1.5;
    let row_h = ((inner.height() - row_gap) * 0.5).max(2.0);
    let levels = [left.clamp(0.0, 1.0), right.clamp(0.0, 1.0)];
    let segments = 12usize;
    let seg_gap = 1.2;
    let seg_w =
        ((inner.width() - (segments as f32 - 1.0) * seg_gap) / segments as f32).max(1.5);

    for (ch_idx, level) in levels.into_iter().enumerate() {
        let y0 = inner.min.y + ch_idx as f32 * (row_h + row_gap);
        let y1 = (y0 + row_h).min(inner.max.y);
        let lit_count = (level * segments as f32).ceil() as usize;
        for s in 0..segments {
            let x0 = inner.min.x + s as f32 * (seg_w + seg_gap);
            let x1 = (x0 + seg_w).min(inner.max.x);
            let seg_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1));
            let active = s < lit_count;
            let color = if !active {
                Color32::from_rgb(22, 27, 38)
            } else if s >= segments - 2 {
                WARN_RED
            } else if s >= segments - 4 {
                Color32::from_rgb(255, 200, 48)
            } else {
                KEY_LOCK_GREEN
            };
            painter.rect_filled(seg_rect, 1.0, color);
        }
    }
}

/// Vertical segmented LED LUFS loudness meter (-48 to 0 LUFS) with target reference line (e.g. -14 LUFS).
pub fn draw_lufs_meter_vertical(
    ui: &mut Ui,
    momentary_lufs: f32,
    short_term_lufs: f32,
    target_lufs: f32,
    width: f32,
    height: f32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 5.0, BG_INPUT);
    painter.rect_stroke(
        rect,
        5.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink(3.0);
    let min_lufs = -48.0_f32;
    let max_lufs = 0.0_f32;
    let norm = |v: f32| ((v - min_lufs) / (max_lufs - min_lufs)).clamp(0.0, 1.0);

    let m_level = norm(momentary_lufs);
    let s_level = norm(short_term_lufs);
    let target_norm = norm(target_lufs);

    let col_w = ((inner.width() - 3.0) * 0.5).max(4.0);
    let segments = ((inner.height() / 5.5).floor() as usize).clamp(12, 22);
    let seg_gap = 1.5;
    let seg_h =
        ((inner.height() - (segments as f32 - 1.0) * seg_gap) / segments as f32).max(1.5);

    let levels = [m_level, s_level];
    for (ch_idx, level) in levels.into_iter().enumerate() {
        let x0 = inner.min.x + ch_idx as f32 * (col_w + 3.0);
        let lit = (level * segments as f32).ceil() as usize;
        for s in 0..segments {
            let y1 = inner.max.y - s as f32 * (seg_h + seg_gap);
            let y0 = (y1 - seg_h).max(inner.min.y);
            let seg_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x0 + col_w, y1));
            let frac = (s as f32 + 0.5) / segments as f32;
            let seg_lufs = min_lufs + frac * (max_lufs - min_lufs);
            let color = if s >= lit {
                Color32::from_rgb(20, 24, 33)
            } else if seg_lufs >= -6.0 {
                WARN_RED
            } else if seg_lufs >= -11.0 {
                WARN_AMBER
            } else {
                KEY_LOCK_GREEN
            };
            painter.rect_filled(seg_rect, 1.5, color);
        }
    }

    // Crisp horizontal reference marker at target LUFS (e.g. -14 LUFS)
    let target_y = inner.max.y - target_norm * inner.height();
    painter.line_segment(
        [
            Pos2::new(rect.min.x + 1.0, target_y),
            Pos2::new(rect.max.x - 1.0, target_y),
        ],
        Stroke::new(1.5_f32, Color32::WHITE),
    );
}

pub fn draw_waveform(
    ui: &mut Ui,
    peaks: &[u8],
    progress: f32,
    cue_progress: Option<f32>,
    fade_zone_start: Option<f32>,
    accent: Color32,
    height: f32,
) -> Option<f32> {
    let width = ui.available_width().max(120.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click_and_drag());
    let painter = ui.painter_at(rect);

    painter.rect_filled(rect, 7.0, BG_INPUT);
    painter.rect_stroke(
        rect,
        7.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink2(Vec2::new(4.0, 5.0));
    let mid_y = inner.center().y;

    // Subtle center zero-axis line
    painter.line_segment(
        [Pos2::new(inner.min.x, mid_y), Pos2::new(inner.max.x, mid_y)],
        Stroke::new(1.0_f32, Color32::from_rgb(26, 33, 46)),
    );

    // Optional automix fade zone indicator at end of track
    if let Some(fz) = fade_zone_start {
        let fz = fz.clamp(0.0, 1.0);
        let fx = inner.min.x + fz * inner.width();
        let fade_rect = Rect::from_min_max(Pos2::new(fx, inner.min.y), inner.max);
        painter.rect_filled(
            fade_rect,
            0.0,
            Color32::from_rgba_unmultiplied(185, 104, 255, 32),
        );
        painter.line_segment(
            [Pos2::new(fx, inner.min.y), Pos2::new(fx, inner.max.y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(185, 104, 255, 140)),
        );
    }

    if peaks.is_empty() {
        painter.line_segment(
            [Pos2::new(inner.min.x, mid_y), Pos2::new(inner.max.x, mid_y)],
            Stroke::new(1.0_f32, BORDER_STRONG),
        );
    } else {
        let bars = (inner.width() / 2.6).floor().max(32.0) as usize;
        let bar_w = inner.width() / bars as f32;
        let played_dim = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 88);
        let glow_col = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 55);

        for i in 0..bars {
            let frac = i as f32 / bars as f32;
            let p_idx = ((frac * peaks.len() as f32) as usize).min(peaks.len() - 1);
            let amp = (peaks[p_idx] as f32 / 255.0).max(0.06);
            let half_h = amp * (inner.height() * 0.47);
            let x = inner.min.x + i as f32 * bar_w;
            let x1 = (x + bar_w - 0.8).max(x + 1.1);

            if frac > progress {
                let outer_rect =
                    Rect::from_min_max(Pos2::new(x, mid_y - half_h), Pos2::new(x1, mid_y + half_h));
                painter.rect_filled(outer_rect, 1.0, glow_col);
            }

            let col = if frac <= progress { played_dim } else { accent };
            let core_h = (half_h * 0.86).max(1.5);
            let bar_rect =
                Rect::from_min_max(Pos2::new(x, mid_y - core_h), Pos2::new(x1, mid_y + core_h));
            painter.rect_filled(bar_rect, 1.0, col);
        }
    }

    // Cue marker + top cap
    if let Some(cue) = cue_progress {
        let cx = inner.min.x + cue.clamp(0.0, 1.0) * inner.width();
        painter.line_segment(
            [Pos2::new(cx, rect.min.y + 2.0), Pos2::new(cx, rect.max.y - 2.0)],
            Stroke::new(1.6_f32, KEY_LOCK_GREEN),
        );
        painter.rect_filled(
            Rect::from_center_size(Pos2::new(cx, rect.min.y + 4.0), Vec2::new(6.0, 4.0)),
            1.0,
            KEY_LOCK_GREEN,
        );
    }

    // Playhead cursor with soft glow + caps
    let px = inner.min.x + progress.clamp(0.0, 1.0) * inner.width();
    painter.line_segment(
        [Pos2::new(px, rect.min.y + 1.5), Pos2::new(px, rect.max.y - 1.5)],
        Stroke::new(4.5_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
    );
    painter.line_segment(
        [Pos2::new(px, rect.min.y + 1.5), Pos2::new(px, rect.max.y - 1.5)],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(px, rect.min.y + 3.5), Vec2::new(7.0, 4.0)),
        1.5,
        Color32::WHITE,
    );
    painter.rect_filled(
        Rect::from_center_size(Pos2::new(px, rect.max.y - 3.5), Vec2::new(7.0, 4.0)),
        1.5,
        Color32::WHITE,
    );

    if (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let frac = ((pos.x - inner.min.x) / inner.width().max(1.0)).clamp(0.0, 1.0);
        return Some(frac);
    }

    None
}
