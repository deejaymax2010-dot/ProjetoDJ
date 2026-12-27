//! Interface da aba lateral `SAMPLE` (Sideview direito, bancos A/B/C/D × 8 pads)
//! e do modal compacto `Editor do Pad` com waveform e Trim IN/OUT.

use crate::audio::sampler::{
    PADS_PER_BANK, PadTriggerMode, SAMPLER_BANKS, SampleAudio, SamplerConfig, SamplerHandle,
};
use crate::config::{ShortcutAction, ShortcutsConfig};
use crate::ui::browser_view::{DragHoverTarget, DragTrackRef, DraggedTracksPayload};
use crate::ui::theme::{
    AUTOMIX_PURPLE, BG_ELEVATED, BG_INPUT, BORDER_STRONG, BORDER_SUBTLE, DARK_TEXT_ON_ACCENT,
    DECK_A, DECK_B_TEXT, KEY_LOCK_GREEN, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER,
    WARN_RED, WARN_RED_BTN, scaled, slider_reset_on_double_click,
};
use egui::{
    Align, Button, Color32, DragAndDrop, Frame, Layout, Pos2, Rect, RichText, Sense, Slider,
    Stroke, StrokeKind, TextEdit, Ui, Vec2,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

pub const PAD_PALETTE: [Color32; 6] = [
    DECK_A,                             // 0: Ciano
    DECK_B_TEXT,                        // 1: Vermelho (legível em fundo escuro)
    KEY_LOCK_GREEN,                     // 2: Verde
    WARN_AMBER,                         // 3: Âmbar
    AUTOMIX_PURPLE,                     // 4: Roxo
    Color32::from_rgb(244, 114, 182),   // 5: Rosa
];

pub fn pad_color(idx: u8) -> Color32 {
    PAD_PALETTE[(idx as usize) % PAD_PALETTE.len()]
}

pub enum SamplerUiAction {
    SaveConfig,
    LoadPadFileDialog(usize),
    LoadPadFromPath { pad_idx: usize, path: PathBuf },
    ClearPad(usize),
    OpenPadEditor(usize),
    SyncPadParams(usize),
}

pub struct SamplerUiState {
    pub editor_pad_idx: Option<usize>,
    pub pad_waveforms: Vec<Option<Arc<SampleAudio>>>,
    held_mouse_pad: Option<usize>,
}

impl Default for SamplerUiState {
    fn default() -> Self {
        Self {
            editor_pad_idx: None,
            pad_waveforms: vec![None; crate::audio::sampler::TOTAL_SAMPLER_PADS],
            held_mouse_pad: None,
        }
    }
}

/// Painel compacto da aba `SAMPLE` dentro da coluna direita (Sideview).
#[allow(clippy::too_many_arguments)]
pub fn draw_sideview_sampler_panel(
    ui: &mut Ui,
    cfg: &mut SamplerConfig,
    handle: &SamplerHandle,
    shortcuts: &ShortcutsConfig,
    ui_state: &mut SamplerUiState,
    font_scale: f32,
    allow_drop: bool,
    drag_hover_target: &mut DragHoverTarget,
    pad_drop_rects: &mut Vec<(usize, Rect)>,
    avail_h: f32,
) -> Vec<SamplerUiAction> {
    let mut actions = Vec::new();
    let bank = cfg.active_bank.min(SAMPLER_BANKS - 1);
    let base_idx = bank * PADS_PER_BANK;

    let is_dragging_tracks =
        allow_drop && DragAndDrop::has_payload_of_type::<DraggedTracksPayload>(ui.ctx());
    let os_files_hovered = allow_drop && ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    let pointer_pos = if is_dragging_tracks || os_files_hovered {
        ui.ctx().input(|i| i.pointer.latest_pos())
    } else {
        None
    };

    // Cabeçalho: bancos [A] [B] [C] [D] + engrenagem do editor
    ui.horizontal(|ui| {
        for b in 0..SAMPLER_BANKS {
            let letter = (b'A' + b as u8) as char;
            let active = b == bank;
            let fill = if active { DECK_A } else { BG_ELEVATED };
            let fg = if active {
                DARK_TEXT_ON_ACCENT
            } else {
                TEXT_PRIMARY
            };
            if ui
                .add(
                    Button::new(
                        RichText::new(format!("[{letter}]"))
                            .size(scaled(11.5, font_scale))
                            .strong()
                            .color(fg),
                    )
                    .fill(fill)
                    .min_size(Vec2::new(34.0, scaled(23.0, font_scale))),
                )
                .on_hover_text(format!("Banco {letter}: {}", cfg.bank_names[b]))
                .clicked()
            {
                cfg.active_bank = b;
                actions.push(SamplerUiAction::SaveConfig);
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui
                .add(
                    Button::new(RichText::new("⚙").size(scaled(13.0, font_scale)))
                        .min_size(Vec2::new(26.0, scaled(23.0, font_scale))),
                )
                .on_hover_text("Abrir editor de Trim IN/OUT do primeiro pad ou clique com botão direito em qualquer pad")
                .clicked()
            {
                actions.push(SamplerUiAction::OpenPadEditor(base_idx));
            }
        });
    });

    ui.label(
        RichText::new(format!("Banco: {}  •  arraste áudios p/ os pads", cfg.bank_names[bank]))
            .size(scaled(10.5, font_scale))
            .color(TEXT_MUTED),
    );
    ui.add_space(3.0);

    // Grade 2x4 de pads grandes e coloridos
    let footer_h = scaled(56.0, font_scale);
    let grid_h = (avail_h - footer_h - scaled(58.0, font_scale)).max(150.0);
    let gap = 6.0;
    let pad_w = ((ui.available_width() - gap) * 0.5).max(96.0);
    let pad_h = ((grid_h - gap * 3.0) * 0.25).clamp(scaled(38.0, font_scale), scaled(78.0, font_scale));

    for row in 0..4 {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for col in 0..2 {
                let local_i = row * 2 + col;
                let pad_idx = base_idx + local_i;
                let pad_name = cfg.pads[pad_idx].name.clone();
                let pad_mode = cfg.pads[pad_idx].trigger_mode;
                let accent = pad_color(cfg.pads[pad_idx].color_idx);
                let loaded = handle.shared.is_pad_loaded(pad_idx);
                let active = handle.shared.is_pad_active(pad_idx);
                let progress = handle.shared.pad_progress(pad_idx);
                let sc_label = ShortcutAction::SAMPLE_PADS[local_i]
                    .get(shortcuts)
                    .display_label();

                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(pad_w, pad_h), Sense::click());
                pad_drop_rects.push((pad_idx, rect));

                let over_pad = pointer_pos.is_some_and(|p| rect.contains(p));
                let bg = if active {
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 64)
                } else if loaded {
                    BG_ELEVATED
                } else {
                    BG_INPUT
                };
                let border_col = if (is_dragging_tracks || os_files_hovered) && over_pad {
                    KEY_LOCK_GREEN
                } else if active {
                    accent
                } else if loaded {
                    Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 155)
                } else {
                    BORDER_SUBTLE
                };
                let border_w: f32 = if active || ((is_dragging_tracks || os_files_hovered) && over_pad) {
                    2.0
                } else {
                    1.1
                };

                let p = ui.painter_at(rect);
                p.rect_filled(rect, 7.0, bg);
                p.rect_stroke(
                    rect,
                    7.0,
                    Stroke::new(border_w, border_col),
                    StrokeKind::Inside,
                );
                // Barra de acento superior
                let top_bar = Rect::from_min_max(
                    rect.min + Vec2::new(1.0, 1.0),
                    Pos2::new(rect.max.x - 1.0, rect.min.y + 4.0),
                );
                p.rect_filled(
                    top_bar,
                    2.0,
                    if loaded {
                        accent
                    } else {
                        Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), 70)
                    },
                );

                // Badge do atalho no canto superior esquerdo
                p.text(
                    rect.min + Vec2::new(7.0, 8.0),
                    egui::Align2::LEFT_TOP,
                    format!("[{sc_label}]"),
                    egui::FontId::monospace(scaled(9.5, font_scale)),
                    if loaded { accent } else { TEXT_MUTED },
                );

                // Tag do modo no canto superior direito
                p.text(
                    Pos2::new(rect.max.x - 7.0, rect.min.y + 8.0),
                    egui::Align2::RIGHT_TOP,
                    pad_mode.short_label(),
                    egui::FontId::proportional(scaled(8.8, font_scale)),
                    if active { Color32::WHITE } else { TEXT_MUTED },
                );

                // Nome do sample centralizado
                let title_str = if pad_name.trim().is_empty() {
                    if loaded { "SAMPLE" } else { "+ arraste áudio" }
                } else {
                    pad_name.as_str()
                };
                let short_title: String = if title_str.chars().count() > 16 {
                    format!("{}…", title_str.chars().take(15).collect::<String>())
                } else {
                    title_str.to_string()
                };
                p.text(
                    rect.center() + Vec2::new(0.0, 3.0),
                    egui::Align2::CENTER_CENTER,
                    short_title,
                    egui::FontId::proportional(scaled(11.5, font_scale)),
                    if loaded {
                        Color32::WHITE
                    } else {
                        TEXT_SECONDARY
                    },
                );

                // Barra de progresso enquanto toca
                if active {
                    let bar_y = rect.max.y - 5.0;
                    let x0 = rect.min.x + 6.0;
                    let bw = (rect.width() - 12.0).max(4.0);
                    p.line_segment(
                        [Pos2::new(x0, bar_y), Pos2::new(x0 + bw, bar_y)],
                        Stroke::new(3.0_f32, Color32::from_black_alpha(120)),
                    );
                    p.line_segment(
                        [
                            Pos2::new(x0, bar_y),
                            Pos2::new(x0 + bw * progress.clamp(0.0, 1.0), bar_y),
                        ],
                        Stroke::new(3.0_f32, accent),
                    );
                }

                // Hover de drag interno ou OS
                if (is_dragging_tracks || os_files_hovered) && over_pad {
                    *drag_hover_target = DragHoverTarget::SamplePad {
                        pad_idx,
                        label: format!("[{sc_label}] {pad_name}"),
                    };
                    if is_dragging_tracks
                        && ui.ctx().input(|i| i.pointer.primary_released())
                        && let Some(payload) =
                            DragAndDrop::take_payload::<DraggedTracksPayload>(ui.ctx())
                        && let Some(first) = payload.items.first()
                    {
                        let path = match first {
                            DragTrackRef::LibraryTrack { track } => PathBuf::from(&track.path),
                            DragTrackRef::HdFile { path, .. } => path.clone(),
                        };
                        actions.push(SamplerUiAction::LoadPadFromPath { pad_idx, path });
                    }
                }

                // Libera pad HOLD se o usuário trocou de banco ou soltou o mouse fora do botão
                if let Some(held) = ui_state.held_mouse_pad
                    && (held / PADS_PER_BANK != cfg.active_bank
                        || !ui.ctx().input(|i| i.pointer.primary_down()))
                {
                    ui_state.held_mouse_pad = None;
                    handle.release_pad(held);
                }

                // Interação de disparo (suporta HOLD no mouse!)
                if loaded {
                    if pad_mode == PadTriggerMode::Hold {
                        if resp.is_pointer_button_down_on()
                            && ui_state.held_mouse_pad != Some(pad_idx)
                        {
                            ui_state.held_mouse_pad = Some(pad_idx);
                            handle.press_pad(pad_idx);
                        } else if ui_state.held_mouse_pad == Some(pad_idx)
                            && !resp.is_pointer_button_down_on()
                        {
                            ui_state.held_mouse_pad = None;
                            handle.release_pad(pad_idx);
                        }
                    } else if resp.clicked() {
                        handle.press_pad(pad_idx);
                    }
                } else if resp.clicked() {
                    actions.push(SamplerUiAction::LoadPadFileDialog(pad_idx));
                }

                resp.context_menu(|ui| {
                    if ui.button("✏ Editar / Trim IN-OUT").clicked() {
                        actions.push(SamplerUiAction::OpenPadEditor(pad_idx));
                        ui.close();
                    }
                    if ui.button("📁 Carregar arquivo de áudio...").clicked() {
                        actions.push(SamplerUiAction::LoadPadFileDialog(pad_idx));
                        ui.close();
                    }
                    let mut pfl = cfg.pads[pad_idx].pfl_cue;
                    if ui.checkbox(&mut pfl, "🎧 Ouvir somente no fone (PFL)").changed() {
                        cfg.pads[pad_idx].pfl_cue = pfl;
                        actions.push(SamplerUiAction::SyncPadParams(pad_idx));
                        actions.push(SamplerUiAction::SaveConfig);
                    }
                    ui.separator();
                    if ui
                        .button(RichText::new("🗑 Limpar Pad").color(WARN_RED))
                        .clicked()
                    {
                        actions.push(SamplerUiAction::ClearPad(pad_idx));
                        ui.close();
                    }
                });

                resp.on_hover_text(if loaded {
                    format!(
                        "{pad_name} • Modo: {}\nClique para disparar • Botão direito: editar/trim",
                        pad_mode.label_pt()
                    )
                } else {
                    "Pad vazio — clique ou arraste um arquivo .WAV / .MP3 / .FLAC".to_string()
                });
            }
        });
        if row < 3 {
            ui.add_space(gap);
        }
    }

    ui.add_space(6.0);
    ui.separator();

    // Rodapé compacto: VOL SAMPLER + DUCK + STOP ALL
    let mut vol = handle.shared.master_vol();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("VOL")
                .size(scaled(10.5, font_scale))
                .strong()
                .color(TEXT_MUTED),
        );
        ui.spacing_mut().slider_width = (ui.available_width() - 44.0).clamp(60.0, 180.0);
        let vr = ui
            .add(
                Slider::new(&mut vol, 0.0..=1.5)
                    .show_value(false)
                    .step_by(0.01),
            )
            .on_hover_text("Volume do Sampler (duplo clique = 100%)");
        if slider_reset_on_double_click(ui, &vr, &mut vol, 1.0) {
            handle.shared.set_master_vol(vol);
            cfg.master_volume = vol;
            actions.push(SamplerUiAction::SaveConfig);
        }
        ui.label(
            RichText::new(format!("{}%", (vol * 100.0).round() as i32))
                .size(scaled(10.5, font_scale))
                .monospace()
                .color(TEXT_SECONDARY),
        );
    });

    ui.horizontal(|ui| {
        let half_w = ((ui.available_width() - 6.0) * 0.5).max(80.0);
        let duck_on = handle.shared.duck_global.load(Ordering::Relaxed);
        if ui
            .add(
                Button::new(
                    RichText::new("DUCK")
                        .size(scaled(11.5, font_scale))
                        .strong()
                        .color(if duck_on {
                            DARK_TEXT_ON_ACCENT
                        } else {
                            AUTOMIX_PURPLE
                        }),
                )
                .fill(if duck_on {
                    AUTOMIX_PURPLE
                } else {
                    BG_ELEVATED
                })
                .stroke(Stroke::new(1.0_f32, AUTOMIX_PURPLE))
                .min_size(Vec2::new(half_w, scaled(26.0, font_scale))),
            )
            .on_hover_text("Abaixa levemente a música dos Decks enquanto qualquer sample toca")
            .clicked()
        {
            let next = !duck_on;
            handle.shared.duck_global.store(next, Ordering::Relaxed);
            cfg.duck_enabled = next;
            actions.push(SamplerUiAction::SaveConfig);
        }
        if ui
            .add(
                Button::new(
                    RichText::new("STOP ALL")
                        .size(scaled(11.5, font_scale))
                        .strong()
                        .color(Color32::WHITE),
                )
                .fill(WARN_RED_BTN)
                .min_size(Vec2::new(half_w, scaled(26.0, font_scale))),
            )
            .on_hover_text("Para todos os samples com fade suave anti-clique (atalho: F9)")
            .clicked()
        {
            handle.stop_all();
        }
    });

    actions
}

/// Modal compacto de edição do pad (waveform, Trim IN/OUT, Auto-cortar silêncio, modo, ganho, Mute Group, Duck, PFL).
pub fn draw_pad_editor_modal(
    ctx: &egui::Context,
    cfg: &mut SamplerConfig,
    handle: &SamplerHandle,
    ui_state: &mut SamplerUiState,
    font_scale: f32,
) -> Vec<SamplerUiAction> {
    let mut actions = Vec::new();
    let Some(pad_idx) = ui_state.editor_pad_idx else {
        return actions;
    };
    if pad_idx >= cfg.pads.len() {
        ui_state.editor_pad_idx = None;
        return actions;
    }

    let mut keep_open = true;
    let bank_char = (b'A' + (pad_idx / PADS_PER_BANK) as u8) as char;
    let slot_num = (pad_idx % PADS_PER_BANK) + 1;

    egui::Window::new(format!("🎛 Editor do Pad — Banco {bank_char} • Pad {slot_num}"))
        .open(&mut keep_open)
        .resizable(false)
        .collapsible(false)
        .default_width(490.0)
        .show(ctx, |ui| {
            let pad = &mut cfg.pads[pad_idx];
            let wf_audio = ui_state
                .pad_waveforms
                .get(pad_idx)
                .and_then(|o| o.as_ref())
                .cloned();
            let active = handle.shared.is_pad_active(pad_idx);
            let progress = handle.shared.pad_progress(pad_idx);

            // Waveform com marcadores IN / OUT
            Frame::new()
                .fill(BG_INPUT)
                .stroke(Stroke::new(1.0_f32, BORDER_SUBTLE))
                .corner_radius(8.0)
                .inner_margin(6.0)
                .show(ui, |ui| {
                    let w = ui.available_width().max(300.0);
                    let h = 92.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                    let p = ui.painter_at(rect);
                    let mid = rect.center().y;
                    p.line_segment(
                        [Pos2::new(rect.min.x, mid), Pos2::new(rect.max.x, mid)],
                        Stroke::new(1.0_f32, BORDER_STRONG),
                    );
                    if let Some(audio) = &wf_audio {
                        let peaks = &audio.waveform_peaks;
                        let n = peaks.len().max(1);
                        let bw = rect.width() / n as f32;
                        let accent = pad_color(pad.color_idx);
                        for (i, &pk) in peaks.iter().enumerate() {
                            let frac = i as f32 / n as f32;
                            let in_range = frac >= pad.trim_start && frac <= pad.trim_end;
                            let hh = (pk as f32 / 255.0).max(0.04) * (h * 0.44);
                            let x = rect.min.x + i as f32 * bw;
                            let col = if in_range {
                                accent
                            } else {
                                Color32::from_gray(75)
                            };
                            p.rect_filled(
                                Rect::from_min_max(
                                    Pos2::new(x, mid - hh),
                                    Pos2::new((x + bw - 0.8).max(x + 1.0), mid + hh),
                                ),
                                1.0,
                                col,
                            );
                        }
                        if active {
                            let span = (pad.trim_end - pad.trim_start).max(0.01);
                            let px = rect.min.x + (pad.trim_start + progress * span) * rect.width();
                            p.line_segment(
                                [Pos2::new(px, rect.min.y), Pos2::new(px, rect.max.y)],
                                Stroke::new(2.0_f32, Color32::WHITE),
                            );
                        }
                    } else {
                        p.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "Nenhum arquivo carregado neste pad",
                            egui::FontId::proportional(scaled(12.5, font_scale)),
                            TEXT_MUTED,
                        );
                    }
                    // Linhas IN (verde) e OUT (vermelho)
                    let in_x = rect.min.x + pad.trim_start.clamp(0.0, 0.98) * rect.width();
                    let out_x = rect.min.x + pad.trim_end.clamp(0.02, 1.0) * rect.width();
                    p.line_segment(
                        [Pos2::new(in_x, rect.min.y), Pos2::new(in_x, rect.max.y)],
                        Stroke::new(2.0_f32, KEY_LOCK_GREEN),
                    );
                    p.line_segment(
                        [Pos2::new(out_x, rect.min.y), Pos2::new(out_x, rect.max.y)],
                        Stroke::new(2.0_f32, WARN_RED),
                    );
                });

            let mut changed = false;
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("IN:").color(KEY_LOCK_GREEN).strong());
                if ui
                    .add(Slider::new(&mut pad.trim_start, 0.0..=0.95).show_value(false))
                    .changed()
                {
                    if pad.trim_end < pad.trim_start + 0.02 {
                        pad.trim_end = (pad.trim_start + 0.02).min(1.0);
                    }
                    changed = true;
                }
                ui.label(RichText::new("OUT:").color(WARN_RED).strong());
                if ui
                    .add(Slider::new(&mut pad.trim_end, 0.05..=1.0).show_value(false))
                    .changed()
                {
                    if pad.trim_start > pad.trim_end - 0.02 {
                        pad.trim_start = (pad.trim_end - 0.02).max(0.0);
                    }
                    changed = true;
                }
            });

            ui.horizontal(|ui| {
                if ui.button("✂ Auto-cortar silêncio").clicked()
                    && let Some(audio) = &wf_audio
                {
                    let (a_in, a_out) = audio.auto_trim_silence();
                    pad.trim_start = a_in;
                    pad.trim_end = a_out;
                    changed = true;
                }
                if ui.button("↺ Reset Trim").clicked() {
                    pad.trim_start = 0.0;
                    pad.trim_end = 1.0;
                    changed = true;
                }
                if ui.button("▶ Testar").clicked() {
                    handle.press_pad(pad_idx);
                }
                if ui.button("⏹ Parar").clicked() {
                    handle.stop_pad(pad_idx);
                }
                if let Some(audio) = &wf_audio {
                    let dur = audio.duration_secs();
                    let trim_dur = dur * (pad.trim_end - pad.trim_start).max(0.0) as f64;
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{trim_dur:.2}s / {dur:.2}s"))
                                .monospace()
                                .size(11.0)
                                .color(TEXT_MUTED),
                        );
                    });
                }
            });

            ui.separator();

            // Nome + cores
            ui.horizontal(|ui| {
                ui.label("Nome:");
                if ui
                    .add(TextEdit::singleline(&mut pad.name).desired_width(210.0))
                    .changed()
                {
                    actions.push(SamplerUiAction::SaveConfig);
                }
                ui.label("Cor:");
                for (ci, &col) in PAD_PALETTE.iter().enumerate() {
                    let selected = (pad.color_idx as usize) % PAD_PALETTE.len() == ci;
                    let (r, rp) = ui.allocate_exact_size(Vec2::splat(20.0), Sense::click());
                    ui.painter().circle_filled(r.center(), 8.0, col);
                    if selected {
                        ui.painter().circle_stroke(r.center(), 9.5, Stroke::new(2.0_f32, Color32::WHITE));
                    }
                    if rp.clicked() {
                        pad.color_idx = ci as u8;
                        actions.push(SamplerUiAction::SaveConfig);
                    }
                }
            });

            // Modo de disparo
            ui.horizontal(|ui| {
                ui.label("Modo:");
                for mode in [
                    PadTriggerMode::OneShot,
                    PadTriggerMode::Hold,
                    PadTriggerMode::Toggle,
                    PadTriggerMode::Loop,
                ] {
                    let sel = pad.trigger_mode == mode;
                    if ui
                        .add(
                            Button::new(
                                RichText::new(mode.label_pt())
                                    .strong()
                                    .color(if sel { DARK_TEXT_ON_ACCENT } else { TEXT_PRIMARY }),
                            )
                            .fill(if sel { DECK_A } else { BG_ELEVATED }),
                        )
                        .clicked()
                    {
                        pad.trigger_mode = mode;
                        changed = true;
                    }
                }
            });

            // Ganho & Grupo de Mute
            ui.horizontal(|ui| {
                ui.label("Ganho:");
                if ui
                    .add(Slider::new(&mut pad.gain_db, -12.0..=6.0).suffix(" dB"))
                    .changed()
                {
                    changed = true;
                }
                ui.label("Grupo Mute:");
                egui::ComboBox::from_id_salt("pad_mute_group_combo")
                    .selected_text(if pad.mute_group == 0 {
                        "Nenhum".to_string()
                    } else {
                        format!("Grupo {}", pad.mute_group)
                    })
                    .width(96.0)
                    .show_ui(ui, |ui| {
                        for g in 0..=4u8 {
                            let lbl = if g == 0 {
                                "Nenhum".to_string()
                            } else {
                                format!("Grupo {g}")
                            };
                            if ui.selectable_value(&mut pad.mute_group, g, lbl).changed() {
                                changed = true;
                            }
                        }
                    });
            });

            ui.horizontal(|ui| {
                if ui
                    .checkbox(&mut pad.duck_music, "Auto-Ducking na música ao disparar")
                    .changed()
                {
                    changed = true;
                }
                if ui
                    .checkbox(&mut pad.pfl_cue, "🎧 Ouvir somente no fone (PFL)")
                    .changed()
                {
                    changed = true;
                }
            });

            ui.separator();
            ui.horizontal(|ui| {
                if ui.button("📁 Carregar / Trocar arquivo...").clicked() {
                    actions.push(SamplerUiAction::LoadPadFileDialog(pad_idx));
                }
                if let Some(fp) = &pad.file_path {
                    ui.add(
                        egui::Label::new(
                            RichText::new(fp)
                                .size(scaled(10.5, font_scale))
                                .color(TEXT_MUTED),
                        )
                        .truncate(),
                    );
                }
            });

            if changed {
                actions.push(SamplerUiAction::SyncPadParams(pad_idx));
                actions.push(SamplerUiAction::SaveConfig);
            }
        });

    if !keep_open {
        ui_state.editor_pad_idx = None;
    }
    actions
}
