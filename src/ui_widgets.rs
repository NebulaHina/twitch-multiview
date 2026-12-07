use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2};

// 原版 panel.html 深紫主題精確色票
pub const COL_BG: Color32 = Color32::from_rgb(11, 11, 14);
pub const COL_CARD: Color32 = Color32::from_rgb(22, 22, 27);
pub const COL_CARD_ITEM: Color32 = Color32::from_rgb(18, 18, 23);
pub const COL_INPUT: Color32 = Color32::from_rgb(15, 15, 19);
pub const COL_BTN: Color32 = Color32::from_rgb(34, 34, 42);
pub const COL_BTN_HOVER: Color32 = Color32::from_rgb(45, 45, 56);
pub const COL_LINE: Color32 = Color32::from_rgb(42, 42, 51);
pub const COL_LINE2: Color32 = Color32::from_rgb(54, 54, 66);
pub const COL_PURPLE: Color32 = Color32::from_rgb(145, 71, 255);
pub const COL_PURPLE_SOFT: Color32 = Color32::from_rgb(169, 112, 255);
pub const COL_PURPLE_BG: Color32 = Color32::from_rgba_premultiplied(36, 22, 58, 255);
pub const COL_GREEN: Color32 = Color32::from_rgb(0, 214, 143);
pub const COL_RED: Color32 = Color32::from_rgb(235, 4, 0);
pub const COL_YT: Color32 = Color32::from_rgb(255, 61, 61);
pub const COL_AMBER: Color32 = Color32::from_rgb(240, 163, 42);
pub const COL_TX: Color32 = Color32::from_rgb(239, 239, 241);
pub const COL_TX2: Color32 = Color32::from_rgb(173, 173, 184);
pub const COL_TX3: Color32 = Color32::from_rgb(113, 113, 124);

/// 套用與原版 panel.html 一致的深黑紫全域樣式
pub fn apply_panel_theme(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(8.0, 6.0);
    style.spacing.button_padding = Vec2::new(11.0, 6.0);
    style.spacing.text_edit_width = 240.0;

    let mut v = egui::Visuals::dark();
    v.window_fill = COL_BG;
    v.panel_fill = COL_BG;
    v.extreme_bg_color = COL_INPUT;
    v.faint_bg_color = COL_CARD_ITEM;
    v.selection.bg_fill = COL_PURPLE;
    v.selection.stroke = Stroke::new(1.0_f32, COL_PURPLE_SOFT);

    v.widgets.noninteractive.bg_fill = COL_CARD;
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, COL_LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, COL_TX);
    v.widgets.noninteractive.rounding = egui::Rounding::same(8.0);

    v.widgets.inactive.bg_fill = COL_BTN;
    v.widgets.inactive.weak_bg_fill = COL_BTN;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, COL_LINE2);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, COL_TX);
    v.widgets.inactive.rounding = egui::Rounding::same(8.0);

    v.widgets.hovered.bg_fill = COL_BTN_HOVER;
    v.widgets.hovered.weak_bg_fill = COL_BTN_HOVER;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(76, 76, 92));
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.hovered.rounding = egui::Rounding::same(8.0);

    v.widgets.active.bg_fill = COL_PURPLE;
    v.widgets.active.weak_bg_fill = COL_PURPLE;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, COL_PURPLE_SOFT);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, Color32::WHITE);
    v.widgets.active.rounding = egui::Rounding::same(8.0);

    style.visuals = v;
    ctx.set_style(style);
}

/// 在視窗背景繪製柔和的頂部紫紅氛圍光暈
pub fn paint_ambient_backdrop(ui: &Ui) {
    let rect = ui.max_rect();
    let p = ui.painter();
    p.circle_filled(
        Pos2::new(rect.left() + 140.0, rect.top() - 40.0),
        340.0,
        Color32::from_rgba_unmultiplied(145, 71, 255, 22),
    );
    p.circle_filled(
        Pos2::new(rect.right() - 80.0, rect.top() - 20.0),
        280.0,
        Color32::from_rgba_unmultiplied(255, 61, 110, 12),
    );
}

/// 卡片外框（對應 CSS `.card`）
pub fn panel_card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(COL_CARD)
        .rounding(12.0)
        .stroke(Stroke::new(1.0_f32, COL_LINE))
        .inner_margin(egui::Margin::symmetric(15.0, 13.0))
}

/// 卡片標題列（帶淡紫圓角圖示盒與右側狀態文字）
pub fn card_header(ui: &mut Ui, glyph: &str, title: &str, right_meta: Option<&str>) {
    ui.horizontal(|ui| {
        let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
        ui.painter().rect_filled(icon_rect, 6.0, COL_PURPLE_BG);
        ui.painter().text(
            icon_rect.center(),
            egui::Align2::CENTER_CENTER,
            glyph,
            egui::FontId::proportional(12.0),
            COL_PURPLE_SOFT,
        );
        ui.label(
            egui::RichText::new(title)
                .size(13.5)
                .strong()
                .color(COL_TX2),
        );
        if let Some(meta) = right_meta {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(egui::RichText::new(meta).size(12.0).color(COL_TX3));
            });
        }
    });
    ui.add_space(10.0);
}

/// 頂部左上角應用程式自訂 Icon 圖示（40×40）
pub fn app_icon_badge(ui: &mut Ui, texture: &egui::TextureHandle) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
    ui.painter().image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Twitch 紫色主要按鈕（對應 `.btn.pri`）
pub fn purple_button(ui: &mut Ui, text: &str, min_h: f32) -> Response {
    ui.add(
        egui::Button::new(
            egui::RichText::new(text)
                .strong()
                .size(13.0)
                .color(Color32::WHITE),
        )
        .fill(COL_PURPLE)
        .stroke(Stroke::new(1.0_f32, COL_PURPLE))
        .rounding(8.0)
        .min_size(Vec2::new(0.0, min_h)),
    )
}

/// 深灰次要按鈕（對應 `.btn`）
pub fn subtle_button(ui: &mut Ui, text: &str, min_h: f32) -> Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(12.5).color(COL_TX))
            .fill(COL_BTN)
            .stroke(Stroke::new(1.0_f32, COL_LINE2))
            .rounding(8.0)
            .min_size(Vec2::new(0.0, min_h)),
    )
}

/// 綠色「已登入」狀態膠囊按鈕（對應 `.btn.done`）
pub fn green_done_pill(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(egui::RichText::new(text).size(12.0).color(COL_GREEN))
            .fill(Color32::from_rgba_unmultiplied(0, 214, 143, 22))
            .stroke(Stroke::new(1.0_f32, Color32::from_rgb(31, 95, 69)))
            .rounding(7.0)
            .min_size(Vec2::new(0.0, 28.0)),
    )
}

/// 自繪 Twitch 紫色滑動開關（對應 CSS `.sw`）
pub fn purple_toggle_switch(ui: &mut Ui, on: &mut bool) -> Response {
    let desired = Vec2::new(36.0, 20.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let how_on = ui.ctx().animate_bool_responsive(resp.id, *on);
    let track_col = if *on {
        COL_PURPLE
    } else {
        Color32::from_rgb(58, 58, 69)
    };
    let radius = rect.height() * 0.5;
    ui.painter().rect_filled(rect, radius, track_col);
    let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
    ui.painter().circle_filled(
        Pos2::new(knob_x, rect.center().y),
        radius - 3.0,
        Color32::WHITE,
    );
    resp
}

/// 自繪 Twitch 紫色圓角勾選框（對應 CSS `accent-color: var(--pu)`）
pub fn purple_checkbox(ui: &mut Ui, checked: &mut bool) -> Response {
    let size = Vec2::splat(17.0);
    let (rect, mut resp) = ui.allocate_exact_size(size, Sense::click());
    if resp.clicked() {
        *checked = !*checked;
        resp.mark_changed();
    }
    let p = ui.painter();
    if *checked {
        p.rect_filled(rect, 4.0, COL_PURPLE);
        // 繪製俐落白色勾勾
        let c = rect.center();
        p.line_segment(
            [Pos2::new(c.x - 4.0, c.y + 0.2), Pos2::new(c.x - 1.2, c.y + 3.2)],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
        p.line_segment(
            [Pos2::new(c.x - 1.2, c.y + 3.2), Pos2::new(c.x + 4.3, c.y - 3.2)],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
    } else {
        let stroke_col = if resp.hovered() {
            COL_PURPLE_SOFT
        } else {
            Color32::from_rgb(70, 70, 84)
        };
        p.rect(rect, 4.0, COL_INPUT, Stroke::new(1.2_f32, stroke_col));
    }
    resp
}

/// 兩段式膠囊切換器（對應 CSS `.pill`，例如「勾選的 | 全部」）
pub fn segmented_pill(ui: &mut Ui, first_selected: &mut bool, left_lbl: &str, right_lbl: &str) {
    egui::Frame::none()
        .fill(COL_INPUT)
        .rounding(8.0)
        .stroke(Stroke::new(1.0_f32, COL_LINE2))
        .inner_margin(egui::Margin::same(1.0))
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(108.0, 28.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let l_btn = egui::Button::new(
                        egui::RichText::new(left_lbl)
                            .size(12.0)
                            .color(if *first_selected { Color32::WHITE } else { COL_TX2 }),
                    )
                    .fill(if *first_selected { COL_PURPLE } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .rounding(egui::Rounding {
                        nw: 7.0,
                        sw: 7.0,
                        ne: 0.0,
                        se: 0.0,
                    })
                    .min_size(Vec2::new(56.0, 28.0));
                    if ui.add(l_btn).clicked() {
                        *first_selected = true;
                    }

                    let r_btn = egui::Button::new(
                        egui::RichText::new(right_lbl)
                            .size(12.0)
                            .color(if !*first_selected { Color32::WHITE } else { COL_TX2 }),
                    )
                    .fill(if !*first_selected { COL_PURPLE } else { Color32::TRANSPARENT })
                    .stroke(Stroke::NONE)
                    .rounding(egui::Rounding {
                        nw: 0.0,
                        sw: 0.0,
                        ne: 7.0,
                        se: 7.0,
                    })
                    .min_size(Vec2::new(50.0, 28.0));
                    if ui.add(r_btn).clicked() {
                        *first_selected = false;
                    }
                },
            );
        });
}

/// 2×2 開啟方式選擇卡（對應 CSS `.seg label`；明確切換為垂直排版＋自動換行）
pub fn mode_option_card(
    ui: &mut Ui,
    width: f32,
    selected: bool,
    title: &str,
    tag_opt: Option<&str>,
    desc: &str,
) -> Response {
    let fill = if selected {
        Color32::from_rgba_unmultiplied(145, 71, 255, 34)
    } else {
        Color32::from_rgb(17, 17, 22)
    };
    let border_col = if selected { COL_PURPLE_SOFT } else { COL_LINE2 };
    let border_w = if selected { 1.5_f32 } else { 1.0_f32 };
    let content_w = (width - 24.0).max(110.0);

    let inner = egui::Frame::none()
        .fill(fill)
        .rounding(10.0)
        .stroke(Stroke::new(border_w, border_col))
        .inner_margin(egui::Margin::symmetric(12.0, 10.0))
        .show(ui, |ui| {
            // 重要：外層在 horizontal_top 中為 left_to_right，Frame 會繼承佈局，
            // 因此此處必須明確切換為 top_down + Wrap，標題與說明才會上下排列且正常折行。
            ui.allocate_ui_with_layout(
                Vec2::new(content_w, 58.0),
                egui::Layout::top_down(egui::Align::LEFT),
                |ui| {
                    ui.set_width(content_w);
                    ui.set_min_height(58.0);
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(
                            egui::RichText::new(title)
                                .size(13.0)
                                .strong()
                                .color(COL_TX),
                        );
                        if let Some(tag) = tag_opt {
                            egui::Frame::none()
                                .fill(COL_PURPLE)
                                .rounding(99.0)
                                .inner_margin(egui::Margin::symmetric(6.0, 1.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(tag)
                                            .size(10.0)
                                            .strong()
                                            .color(Color32::WHITE),
                                    );
                                });
                        }
                    });
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(desc).size(11.5).color(COL_TX3))
                            .wrap(),
                    );
                },
            );
        });

    inner
        .response
        .interact(Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 繪製 36×36 圓形實況主頭像（有貼圖則畫圓形圖，無貼圖畫原版暗紅／暗灰首字圓形；開台時加紅圈）
pub fn avatar_circle(
    ui: &mut Ui,
    texture: Option<&egui::TextureHandle>,
    initial: &str,
    is_youtube: bool,
    is_live: bool,
) {
    let size = Vec2::splat(36.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();

    if let Some(tex) = texture {
        p.image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        let (bg, fg) = if is_youtube {
            (Color32::from_rgb(58, 20, 20), Color32::from_rgb(255, 112, 112))
        } else {
            (Color32::from_rgb(42, 42, 51), Color32::WHITE)
        };
        p.circle_filled(rect.center(), 18.0, bg);
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            initial,
            egui::FontId::proportional(14.5),
            fg,
        );
    }

    if is_live {
        p.circle_stroke(rect.center(), 18.5, Stroke::new(2.0_f32, COL_RED));
    }
}

/// 繪製「離線」或紅色「直播中」膠囊（對應 CSS `.live`）
pub fn live_status_pill(ui: &mut Ui, text: &str, is_live: bool) {
    let (bg, fg) = if is_live {
        (COL_RED, Color32::WHITE)
    } else {
        (Color32::from_rgb(36, 36, 44), Color32::from_rgb(122, 122, 134))
    };
    egui::Frame::none()
        .fill(bg)
        .rounding(99.0)
        .inner_margin(egui::Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(10.5).strong().color(fg));
        });
}

/// 將解碼後的頭像 RGBA 裁成抗鋸齒正圓形
pub fn make_circle_avatar(src: image::RgbaImage) -> image::RgbaImage {
    let (w, h) = src.dimensions();
    let side = w.min(h);
    if side == 0 {
        return src;
    }
    let ox = (w - side) / 2;
    let oy = (h - side) / 2;
    let mut out = image::RgbaImage::new(side, side);
    let center = (side as f32 - 1.0) * 0.5;
    let radius = side as f32 * 0.5 - 0.5;
    for y in 0..side {
        for x in 0..side {
            let mut px = *src.get_pixel(x + ox, y + oy);
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist >= radius + 0.5 {
                px[3] = 0;
            } else if dist > radius - 0.5 {
                let cov = (radius + 0.5 - dist).clamp(0.0, 1.0);
                px[3] = ((px[3] as f32) * cov).round() as u8;
            }
            out.put_pixel(x, y, px);
        }
    }
    out
}
