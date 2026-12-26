//! Aparência do launcher: cores, fontes e as peças repetidas (botões, etiquetas, cartões).
//!
//! As cores saem da logo: noite violeta, lua lilás e o creme das janelas acesas.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Frame, Margin, Response, RichText, Sense, Stroke, TextStyle, Ui, Vec2,
};
use std::sync::Arc;

pub const NIGHT: Color32 = Color32::from_rgb(0x12, 0x08, 0x26); // fundo das páginas e silhueta da cidade
pub const DEEP: Color32 = Color32::from_rgb(0x0c, 0x05, 0x1b); // console e campos de texto
pub const PANEL: Color32 = Color32::from_rgb(0x1d, 0x10, 0x3a);
pub const PANEL_HI: Color32 = Color32::from_rgb(0x2c, 0x19, 0x55);
pub const LINE: Color32 = Color32::from_rgb(0x3a, 0x26, 0x66);
pub const TEXT: Color32 = Color32::from_rgb(0xf4, 0xec, 0xff);
pub const MUTED: Color32 = Color32::from_rgb(0xb0, 0x9d, 0xd2);
pub const MOON: Color32 = Color32::from_rgb(0xd3, 0x8d, 0xff);
pub const MOON_HI: Color32 = Color32::from_rgb(0xe6, 0xb9, 0xff);
pub const LAMP: Color32 = Color32::from_rgb(0xff, 0xdf, 0x9e);
pub const GREEN: Color32 = Color32::from_rgb(0x86, 0xe8, 0xb0);
pub const AMBER: Color32 = Color32::from_rgb(0xff, 0xc0, 0x6a);
pub const RED: Color32 = Color32::from_rgb(0xff, 0x7d, 0x92);
/// Letra sobre os botões claros.
pub const INK: Color32 = Color32::from_rgb(0x1c, 0x08, 0x36);

/// Largura de leitura das páginas de formulário.
pub const COLUMN: f32 = 860.0;

pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

pub fn semi() -> FontFamily {
    FontFamily::Name("semi".into())
}

pub fn install(ctx: &egui::Context) {
    // As fontes padrão do egui ficam atrás, para os símbolos que faltarem.
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let files: [(&str, &'static [u8], FontFamily); 3] = [
        ("unbounded", include_bytes!("../assets/fonts/Unbounded-ExtraBold.ttf"), display()),
        ("figtree", include_bytes!("../assets/fonts/Figtree-Regular.ttf"), FontFamily::Proportional),
        ("figtree-semi", include_bytes!("../assets/fonts/Figtree-SemiBold.ttf"), semi()),
    ];
    for (name, bytes, family) in files {
        fonts.font_data.insert(name.to_owned(), Arc::new(FontData::from_static(bytes)));
        let mut list = vec![name.to_owned()];
        list.extend(fallback.iter().cloned());
        fonts.families.insert(family, list);
    }
    ctx.set_fonts(fonts);

    let mut v = egui::Visuals::dark();
    v.panel_fill = NIGHT;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0_f32, LINE);
    v.window_corner_radius = CornerRadius::same(18);
    v.extreme_bg_color = DEEP;
    v.faint_bg_color = PANEL;
    v.hyperlink_color = MOON_HI;
    v.selection.bg_fill = MOON.gamma_multiply(0.4);
    v.selection.stroke = Stroke::new(1.0_f32, MOON_HI);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = CornerRadius::same(10);
        w.expansion = 0.0;
        w.bg_fill = PANEL_HI;
        w.weak_bg_fill = PANEL_HI;
        w.bg_stroke = Stroke::new(1.0_f32, LINE);
        w.fg_stroke = Stroke::new(1.5_f32, TEXT);
    }
    let lit = Color32::from_rgb(0x3d, 0x25, 0x72);
    v.widgets.hovered.bg_fill = lit;
    v.widgets.hovered.weak_bg_fill = lit;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, MOON);
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, MOON_HI);
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.interaction.selectable_labels = false;
        s.spacing.item_spacing = Vec2::new(10.0, 8.0);
        s.spacing.button_padding = Vec2::new(14.0, 7.0);
        s.spacing.interact_size.y = 30.0;
        s.spacing.icon_width = 18.0;
        s.text_styles.insert(TextStyle::Heading, FontId::new(26.0, display()));
        s.text_styles.insert(TextStyle::Body, FontId::proportional(15.5));
        s.text_styles.insert(TextStyle::Button, FontId::new(15.0, semi()));
        s.text_styles.insert(TextStyle::Small, FontId::proportional(13.0));
        s.text_styles.insert(TextStyle::Monospace, FontId::monospace(12.5));
    });
}

pub fn title(ui: &mut Ui, t: &str) {
    ui.label(RichText::new(t).heading());
}

pub fn bold(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).family(semi())
}

pub fn muted(t: impl Into<String>) -> RichText {
    RichText::new(t.into()).color(MUTED).size(14.0)
}

pub fn small(color: Color32, t: impl Into<String>) -> RichText {
    RichText::new(t.into()).color(color).size(14.0)
}

/// Título de um cartão.
pub fn caption(ui: &mut Ui, t: &str) {
    ui.label(bold(t).size(17.0));
}

pub fn pill(ui: &mut Ui, color: Color32, text: &str) {
    Frame::new().fill(color.gamma_multiply(0.16)).corner_radius(CornerRadius::same(20)).inner_margin(Margin::symmetric(10, 3)).show(ui, |ui| {
        ui.label(bold(text).color(color).size(13.0));
    });
}

/// Cartão da largura disponível.
pub fn card<R>(ui: &mut Ui, selected: bool, add: impl FnOnce(&mut Ui) -> R) -> egui::InnerResponse<R> {
    let (fill, line) = if selected { (PANEL_HI, MOON) } else { (PANEL, PANEL) };
    Frame::new().fill(fill).stroke(Stroke::new(1.5_f32, line)).corner_radius(CornerRadius::same(14)).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        // `Ui::columns` justifica o texto; os cartões não.
        ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), add).inner
    })
}

/// Caixas de marcar com letra de texto corrido e cantos próprios (o raio dos botões as deixaria redondas).
pub fn form(ui: &mut Ui) {
    let s = ui.style_mut();
    s.override_font_id = Some(FontId::proportional(15.0));
    s.spacing.item_spacing.y = 4.0;
    let w = &mut s.visuals.widgets;
    for w in [&mut w.inactive, &mut w.hovered, &mut w.active, &mut w.noninteractive] {
        w.corner_radius = CornerRadius::same(5);
        w.bg_fill = DEEP;
    }
}

/// Campo de texto de uma linha.
pub fn field(value: &mut String) -> egui::TextEdit<'_> {
    egui::TextEdit::singleline(value).margin(Margin::symmetric(10, 7))
}

/// Cartão que se escolhe com um clique ou pelo teclado.
pub fn choice(ui: &mut Ui, id: &str, selected: bool, min_height: f32, add: impl FnOnce(&mut Ui)) -> bool {
    let r = card(ui, selected, |ui| {
        ui.set_min_height(min_height);
        add(ui);
    });
    let r = ui.interact(r.response.rect, ui.id().with(id), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    if !selected && (r.hovered() || r.has_focus()) {
        ui.painter().rect_stroke(r.rect, CornerRadius::same(14), Stroke::new(1.5_f32, LINE), egui::StrokeKind::Inside);
    }
    r.clicked()
}

/// O botão principal: claro como a lua, com o brilho dela em volta.
pub fn moon_button(ui: &mut Ui, text: &str, fill: Color32, size: Vec2) -> Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let on = ui.ctx().animate_bool(r.id, r.hovered() || r.has_focus());
    let radius = CornerRadius::same((size.y / 2.0) as u8);
    let p = ui.painter();
    p.add(egui::Shadow { offset: [0, 0], blur: 22 + (14.0 * on) as u8, spread: 0, color: fill.gamma_multiply(0.35 + 0.25 * on) }.as_shape(rect, radius));
    let body = if r.is_pointer_button_down_on() { rect.shrink(1.5) } else { rect };
    p.rect_filled(body, radius, fill.lerp_to_gamma(Color32::WHITE, 0.3 * on));
    if r.has_focus() {
        p.rect_stroke(rect.expand(4.0), CornerRadius::same((size.y / 2.0 + 4.0) as u8), Stroke::new(2.0_f32, TEXT), egui::StrokeKind::Outside);
    }
    p.text(body.center(), Align2::CENTER_CENTER, text, FontId::new((size.y * 0.33).round(), display()), INK);
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, text));
    r
}

/// Botão grande secundário.
pub fn quiet_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(bold(text).size(16.0)).fill(PANEL_HI).stroke(Stroke::new(1.0_f32, LINE)).corner_radius(CornerRadius::same(23)).min_size(Vec2::new(0.0, 46.0))
}
