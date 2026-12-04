//! The settings app's look: the website's colours, roomier spacing, and the
//! small building blocks the pages are made of (cards, rows, a switch).
//!
//! Everything here is set once at startup or painted as plain shapes. Nothing
//! animates or asks for extra frames: the app still only redraws on input.

use eframe::egui::{
    self, Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Response,
    RichText, Sense, Stroke, TextStyle, Theme, Ui, Vec2, Visuals, WidgetText,
};

const fn hex(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

// Same palette as site/style.css.
pub const BG: Color32 = hex(0x0b0f15);
pub const SIDEBAR: Color32 = hex(0x0e131b);
pub const CARD: Color32 = hex(0x151c27);
pub const LINE: Color32 = hex(0x233042);
pub const MUTED: Color32 = hex(0x98a4b6);
pub const TEXT: Color32 = hex(0xe8edf5);
pub const ACCENT: Color32 = hex(0x34d27b);
pub const WARN: Color32 = hex(0xf2b544);
pub const ERROR: Color32 = hex(0xf26d6d);

const FIELD: Color32 = hex(0x1c2533);
const HOVER: Color32 = hex(0x253043);
const PRESS: Color32 = hex(0x2d3a50);

pub fn apply(ctx: &egui::Context) {
    // Always dark, whatever the Windows app theme: the palette is made for it.
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        use FontFamily::{Monospace, Proportional};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(24.0, Proportional)),
            (TextStyle::Body, FontId::new(14.5, Proportional)),
            (TextStyle::Button, FontId::new(14.5, Proportional)),
            (TextStyle::Small, FontId::new(12.0, Proportional)),
            (TextStyle::Monospace, FontId::new(13.5, Monospace)),
        ]
        .into();

        let s = &mut style.spacing;
        s.item_spacing = Vec2::new(8.0, 8.0);
        s.button_padding = Vec2::new(12.0, 5.0);
        s.interact_size.y = 26.0;
        s.combo_width = 200.0;
        s.menu_margin = Margin::same(6);

        let v = &mut style.visuals;
        *v = Visuals::dark();
        v.override_text_color = None;
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0_f32, LINE);
        v.window_corner_radius = CornerRadius::same(12);
        v.menu_corner_radius = CornerRadius::same(8);
        v.extreme_bg_color = FIELD; // text edits
        v.faint_bg_color = CARD;
        v.code_bg_color = FIELD;
        v.warn_fg_color = WARN;
        v.error_fg_color = ERROR;
        v.hyperlink_color = ACCENT;
        v.selection.bg_fill = ACCENT.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
        v.text_edit_bg_color = Some(FIELD);

        let w = &mut v.widgets;
        let radius = CornerRadius::same(6);
        w.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE); // separators
        w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
        w.noninteractive.corner_radius = radius;
        for (state, fill, fg) in [
            (&mut w.inactive, FIELD, TEXT),
            (&mut w.hovered, HOVER, TEXT),
            (&mut w.active, PRESS, TEXT),
            (&mut w.open, HOVER, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.fg_stroke = Stroke::new(1.5_f32, fg);
            state.corner_radius = radius;
        }
        w.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
        w.hovered.bg_stroke = Stroke::new(1.0_f32, MUTED.gamma_multiply(0.6));
        w.active.bg_stroke = Stroke::new(1.0_f32, ACCENT);
        w.open.bg_stroke = Stroke::new(1.0_f32, LINE);
        w.hovered.expansion = 0.0;
        w.active.expansion = 0.0;
    });
}

/// Title and one-line description at the top of a page.
pub fn page_header(ui: &mut Ui, title: &str, blurb: &str) {
    ui.label(RichText::new(title).heading().color(TEXT));
    ui.label(RichText::new(blurb).color(MUTED));
    ui.add_space(10.0);
}

/// A rounded panel holding one group of settings.
pub fn card<R>(ui: &mut Ui, title: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    let r = Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, LINE))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(18, 14))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !title.is_empty() {
                ui.label(RichText::new(title).size(15.5).strong().color(TEXT));
                ui.add_space(2.0);
            }
            add(ui)
        })
        .inner;
    ui.add_space(12.0);
    r
}

/// Muted explanatory text.
pub fn hint(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(MUTED).size(13.0));
}

/// Thin line between rows of a card.
pub fn divider(ui: &mut Ui) {
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(2.0);
}

/// One setting: name (and optional explanation) on the left, its control on
/// the right.
pub fn row<R>(
    ui: &mut Ui,
    label: &str,
    hint_text: Option<&str>,
    control: impl FnOnce(&mut Ui) -> R,
) -> R {
    ui.horizontal(|ui| {
        match hint_text {
            // A single line sits centred on the control.
            None => {
                ui.label(RichText::new(label).color(TEXT));
            }
            Some(h) => {
                let text_width = (ui.available_width() - 230.0).max(220.0);
                ui.vertical(|ui| {
                    ui.set_max_width(text_width);
                    ui.label(RichText::new(label).color(TEXT));
                    ui.add_space(-4.0);
                    hint(ui, h);
                });
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), control)
            .inner
    })
    .inner
}

/// A row whose control is an on/off switch. Returns the switch's response.
pub fn toggle_row(ui: &mut Ui, on: &mut bool, label: &str, hint_text: Option<&str>) -> Response {
    row(ui, label, hint_text, |ui| ui.add(Switch(on)))
}

/// An on/off switch. Flips instantly: no animation, so no extra frames.
pub struct Switch<'a>(pub &'a mut bool);

impl egui::Widget for Switch<'_> {
    fn ui(self, ui: &mut Ui) -> Response {
        let size = Vec2::new(40.0, 22.0);
        let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
        if response.clicked() {
            *self.0 = !*self.0;
            response.mark_changed();
        }
        let on = *self.0;
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::WidgetType::Checkbox, ui.is_enabled(), on, "")
        });
        if ui.is_rect_visible(rect) {
            let enabled = ui.is_enabled();
            let hovered = response.hovered() && enabled;
            let (track, knob) = match (on, hovered) {
                (true, false) => (ACCENT, BG),
                (true, true) => (ACCENT.gamma_multiply(1.15), BG),
                (false, false) => (FIELD, MUTED),
                (false, true) => (HOVER, TEXT),
            };
            let fade = |c: Color32| if enabled { c } else { c.gamma_multiply(0.4) };
            let radius = rect.height() / 2.0;
            let painter = ui.painter();
            let stroke = if on {
                Stroke::NONE
            } else {
                Stroke::new(1.0_f32, fade(LINE))
            };
            painter.rect(rect, radius, fade(track), stroke, egui::StrokeKind::Inside);
            let x = if on {
                rect.right() - radius
            } else {
                rect.left() + radius
            };
            painter.circle_filled(egui::pos2(x, rect.center().y), radius - 4.0, fade(knob));
        }
        response
    }
}

/// The app's main call to action (Save, Enter gaming mode…).
pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(BG).strong())
        .fill(ACCENT)
        .stroke(Stroke::NONE)
}

/// A button for something that can't be undone.
pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(RichText::new(text).color(ERROR))
        .stroke(Stroke::new(1.0_f32, ERROR.gamma_multiply(0.6)))
}

/// A coloured dot followed by text, for states (agent, mode, TV).
pub fn status(ui: &mut Ui, color: Color32, text: impl Into<WidgetText>) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 4.0, color);
        ui.label(text);
    });
}

/// Full-width message strip (warning, error or success) at the top of a page.
pub fn banner(ui: &mut Ui, color: Color32, add: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(color.gamma_multiply(0.12))
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.5)))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(add);
        });
    ui.add_space(12.0);
}

/// A shortcut drawn as keycaps: [Ctrl] + [Alt] + [G].
pub fn keycaps(ui: &mut Ui, shortcut: &str) {
    ui.spacing_mut().item_spacing.x = 4.0;
    for (i, key) in shortcut.split('+').enumerate() {
        if i > 0 {
            ui.label(RichText::new("+").color(MUTED));
        }
        Frame::new()
            .fill(FIELD)
            .stroke(Stroke::new(1.0_f32, LINE))
            .corner_radius(CornerRadius::same(5))
            .inner_margin(Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.label(RichText::new(key).monospace().strong().color(TEXT));
            });
    }
}
