use egui::{Color32, CornerRadius, Pos2, Rect, Sense, Stroke, Ui, Vec2, Visuals};

pub const BG_MAIN: Color32 = Color32::from_rgb(18, 20, 24);
pub const BG_PANEL: Color32 = Color32::from_rgb(27, 31, 38);
pub const BG_ELEVATED: Color32 = Color32::from_rgb(36, 41, 50);
pub const BORDER_SUBTLE: Color32 = Color32::from_rgb(52, 59, 71);

pub const DECK_A: Color32 = Color32::from_rgb(41, 182, 246);
pub const DECK_B: Color32 = Color32::from_rgb(255, 167, 38);
pub const KEY_LOCK_GREEN: Color32 = Color32::from_rgb(46, 204, 113);
pub const AUTOMIX_PURPLE: Color32 = Color32::from_rgb(171, 71, 188);
pub const WARN_RED: Color32 = Color32::from_rgb(239, 83, 80);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(236, 240, 245);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(154, 164, 178);

pub fn apply_studio_theme(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = BG_PANEL;
    visuals.panel_fill = BG_MAIN;
    visuals.faint_bg_color = BG_PANEL;
    visuals.extreme_bg_color = Color32::from_rgb(13, 15, 18);
    visuals.widgets.noninteractive.bg_fill = BG_PANEL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = BG_ELEVATED;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_SUBTLE);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(48, 55, 68);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, DECK_A);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2_f32, Color32::WHITE);

    visuals.widgets.active.bg_fill = Color32::from_rgb(58, 67, 82);
    visuals.widgets.active.bg_stroke = Stroke::new(1.2_f32, DECK_A);

    visuals.selection.bg_fill = Color32::from_rgba_premultiplied(41, 182, 246, 65);
    visuals.selection.stroke = Stroke::new(1.0_f32, DECK_A);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(6.0, 5.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    ctx.set_style(style);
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
    painter.rect_filled(rect, 2.0, Color32::from_rgb(10, 12, 15));
    painter.rect_stroke(rect, 2.0, Stroke::new(1.0_f32, BORDER_SUBTLE), egui::StrokeKind::Inside);

    let inner = rect.shrink(2.0);
    let col_w = ((inner.width() - 2.0) * 0.5).max(2.0);
    let levels = [left.clamp(0.0, 1.0), right.clamp(0.0, 1.0)];
    let segments = 14;
    let seg_gap = 1.5;
    let seg_h = ((inner.height() - (segments as f32 - 1.0) * seg_gap) / segments as f32).max(1.5);

    for (ch_idx, level) in levels.into_iter().enumerate() {
        let x0 = inner.min.x + ch_idx as f32 * (col_w + 2.0);
        let lit_count = (level * segments as f32).ceil() as usize;
        for s in 0..segments {
            let y1 = inner.max.y - s as f32 * (seg_h + seg_gap);
            let y0 = (y1 - seg_h).max(inner.min.y);
            let seg_rect = Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x0 + col_w, y1));
            let active = s < lit_count;
            let color = if !active {
                Color32::from_rgb(28, 32, 39)
            } else if s >= segments - 2 {
                WARN_RED
            } else if s >= segments - 5 {
                Color32::from_rgb(255, 202, 40)
            } else {
                KEY_LOCK_GREEN
            };
            painter.rect_filled(seg_rect, 1.0, color);
        }
    }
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

    painter.rect_filled(rect, 4.0, Color32::from_rgb(13, 15, 19));
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0_f32, BORDER_SUBTLE),
        egui::StrokeKind::Inside,
    );

    let inner = rect.shrink2(Vec2::new(3.0, 4.0));
    let mid_y = inner.center().y;

    // Optional automix fade zone indicator at end of track
    if let Some(fz) = fade_zone_start {
        let fz = fz.clamp(0.0, 1.0);
        let fx = inner.min.x + fz * inner.width();
        let fade_rect = Rect::from_min_max(Pos2::new(fx, inner.min.y), inner.max);
        painter.rect_filled(
            fade_rect,
            0.0,
            Color32::from_rgba_unmultiplied(171, 71, 188, 35),
        );
    }

    if peaks.is_empty() {
        painter.line_segment(
            [Pos2::new(inner.min.x, mid_y), Pos2::new(inner.max.x, mid_y)],
            Stroke::new(1.0_f32, BORDER_SUBTLE),
        );
    } else {
        let bars = (inner.width() / 2.5).floor().max(32.0) as usize;
        let bar_w = inner.width() / bars as f32;
        let played_dim = Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 100);

        for i in 0..bars {
            let frac = i as f32 / bars as f32;
            let p_idx = ((frac * peaks.len() as f32) as usize).min(peaks.len() - 1);
            let amp = (peaks[p_idx] as f32 / 255.0).max(0.05);
            let half_h = amp * (inner.height() * 0.48);
            let x = inner.min.x + i as f32 * bar_w;
            let col = if frac <= progress { played_dim } else { accent };
            let bar_rect = Rect::from_min_max(
                Pos2::new(x, mid_y - half_h),
                Pos2::new((x + bar_w - 0.7).max(x + 1.0), mid_y + half_h),
            );
            painter.rect_filled(bar_rect, 0.5, col);
        }
    }

    // Cue marker
    if let Some(cue) = cue_progress {
        let cx = inner.min.x + cue.clamp(0.0, 1.0) * inner.width();
        painter.line_segment(
            [Pos2::new(cx, inner.min.y), Pos2::new(cx, inner.max.y)],
            Stroke::new(1.5_f32, KEY_LOCK_GREEN),
        );
    }

    // Playhead cursor
    let px = inner.min.x + progress.clamp(0.0, 1.0) * inner.width();
    painter.line_segment(
        [Pos2::new(px, rect.min.y + 1.0), Pos2::new(px, rect.max.y - 1.0)],
        Stroke::new(2.0_f32, Color32::WHITE),
    );

    if (response.clicked() || response.dragged())
        && let Some(pos) = response.interact_pointer_pos()
    {
        let frac = ((pos.x - inner.min.x) / inner.width().max(1.0)).clamp(0.0, 1.0);
        return Some(frac);
    }

    None
}
