//! Controls drawn like the quickshell menus' (`~/.config/quickshell/menus`).
//! gpui has no stock widgets, so each one is a styled `div` or a canvas.

use std::{cell::Cell, rc::Rc};

use gpui::{
    App, Bounds, ClickEvent, Corners, PaintQuad, CursorStyle, DispatchPhase, ElementId, FontWeight, Hsla, HitboxBehavior,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    SharedString, Styled, Window, canvas, div, point, prelude::*, px, size,
};

use crate::theme;

/// Bold section heading (`MenuHeading`).
pub fn heading(text: impl Into<SharedString>) -> impl IntoElement {
    div().font_weight(FontWeight::BOLD).text_color(theme::text()).child(text.into())
}

/// "Label ........ value" row (`MenuInfoRow`).
pub fn info_row(label: impl Into<SharedString>, value: impl Into<SharedString>) -> impl IntoElement {
    div()
        .flex()
        .justify_between()
        .gap(theme::SPACING)
        .child(div().text_color(theme::dim()).child(label.into()))
        .child(div().text_color(theme::text()).child(value.into()))
}

/// Dim, wrapping note.
pub fn note(text: impl Into<SharedString>) -> impl IntoElement {
    div().text_size(theme::SMALL_FONT_SIZE).text_color(theme::dim()).child(text.into())
}

pub type OnPick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A row of equal buttons with the chosen one filled
/// (`PowerProfileSelector`). `selected` is the index of the current choice.
pub fn segmented(
    id: &'static str,
    options: &[&'static str],
    selected: Option<usize>,
    on_pick: OnPick,
) -> impl IntoElement {
    div().flex().gap(px(4.)).children(options.iter().enumerate().map(|(i, text)| {
        let chosen = selected == Some(i);
        let on_pick = on_pick.clone();
        div()
            .id(ElementId::NamedInteger(id.into(), i as u64))
            .flex_1()
            .h(theme::PILL_HEIGHT + px(4.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(theme::BUTTON_RADIUS)
            .text_size(theme::SMALL_FONT_SIZE)
            .when(chosen, |d| d.bg(theme::control_fill()).text_color(theme::control_text()))
            .when(!chosen, |d| {
                d.bg(theme::surface())
                    .text_color(theme::text())
                    .cursor_pointer()
                    .hover(|s| s.bg(theme::highlight()))
                    .on_click(move |_: &ClickEvent, window, cx| on_pick(i, window, cx))
            })
            .child(*text)
    }))
}

/// On/off switch (`MenuSwitch`). Clicking calls `on_toggle` and leaves the
/// state to its owner, so it follows the real setting.
pub fn switch(
    id: &'static str,
    checked: bool,
    on_toggle: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let knob = theme::SWITCH_HEIGHT - px(6.);
    div()
        .id(id)
        .flex_none()
        .w(theme::SWITCH_WIDTH)
        .h(theme::SWITCH_HEIGHT)
        .rounded_full()
        .cursor_pointer()
        .bg(if checked { theme::control_fill() } else { theme::surface() })
        .flex()
        .items_center()
        .px(px(3.))
        .when(checked, |d| d.justify_end())
        .on_click(on_toggle)
        .child(
            div()
                .size(knob)
                .rounded_full()
                .bg(if checked { theme::control_text() } else { theme::text() }),
        )
}

/// A label on the left and a control on the right.
pub fn control_row(label: impl Into<SharedString>, control: impl IntoElement) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .justify_between()
        .child(div().text_color(theme::dim()).child(label.into()))
        .child(control)
}

/// Called with the slider's new position (0 to 1) and whether the drag has
/// ended.
pub type OnSlide = Rc<dyn Fn(f32, bool, &mut Window, &mut App)>;

/// Horizontal slider (`MenuSlider`) at `position` (0 to 1). Pressing or
/// dragging anywhere on it moves the handle there. `dragging` is the
/// slider's own state, kept by its owner across frames.
pub fn slider(position: f32, dragging: Rc<Cell<bool>>, on_slide: OnSlide) -> impl IntoElement {
    let position = position.clamp(0.0, 1.0);
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let knob = theme::SLIDER_KNOB;
            // The handle's center travels between half a handle from each end.
            let travel = bounds.size.width - knob;
            let center_y = bounds.center().y;
            let track = Bounds::new(
                point(bounds.left(), center_y - theme::SLIDER_TRACK / 2.),
                size(bounds.size.width, theme::SLIDER_TRACK),
            );
            let knob_x = bounds.left() + travel * position;
            window.paint_quad(rounded(track, theme::surface(), theme::SLIDER_TRACK / 2.));
            let filled = Bounds::new(track.origin, size(knob_x - bounds.left() + knob / 2., track.size.height));
            window.paint_quad(rounded(filled, theme::slider_fill(), theme::SLIDER_TRACK / 2.));
            let knob_color: Hsla = if dragging.get() { theme::text() } else { theme::slider_knob() };
            window.paint_quad(
                rounded(Bounds::new(point(knob_x, center_y - knob / 2.), size(knob, knob)), knob_color, knob / 2.),
            );
            window.set_cursor_style(CursorStyle::PointingHand, &hitbox);

            let at = move |x: Pixels| ((x - bounds.left() - knob / 2.) / travel).clamp(0.0, 1.0);
            window.on_mouse_event({
                let (dragging, on_slide) = (dragging.clone(), on_slide.clone());
                move |e: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hitbox.is_hovered(window) {
                        dragging.set(true);
                        window.capture_pointer(hitbox.id);
                        on_slide(at(e.position.x), false, window, cx);
                    }
                }
            });
            window.on_mouse_event({
                let (dragging, on_slide) = (dragging.clone(), on_slide.clone());
                move |e: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && dragging.get() && e.pressed_button == Some(MouseButton::Left) {
                        on_slide(at(e.position.x), false, window, cx);
                    }
                }
            });
            window.on_mouse_event(move |e: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && dragging.get() {
                    dragging.set(false);
                    window.release_pointer();
                    on_slide(at(e.position.x), true, window, cx);
                }
            });
        },
    )
    .w_full()
    .h(theme::SLIDER_HEIGHT)
}

fn rounded(bounds: Bounds<Pixels>, color: Hsla, radius: Pixels) -> PaintQuad {
    PaintQuad { corner_radii: Corners::all(radius), background: color.into(), ..PaintQuad::new(bounds) }
}

/// A clickable surface pill, for the camera picker.
pub fn pill_button(
    id: &'static str,
    text: impl Into<SharedString>,
    trailing: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .h(theme::PILL_HEIGHT + px(4.))
        .px(px(10.))
        .flex()
        .items_center()
        .justify_between()
        .gap(theme::SPACING)
        .rounded(theme::BUTTON_RADIUS)
        .bg(theme::surface())
        .hover(|s| s.bg(theme::highlight()))
        .cursor_pointer()
        .text_color(theme::text())
        .on_click(on_click)
        .child(div().flex_1().overflow_hidden().text_ellipsis().whitespace_nowrap().child(text.into()))
        .child(div().text_color(theme::dim()).child(trailing))
}

/// An entry in an unfolded list: plain text, highlighted on hover, with the
/// chosen one in the accent colour and marked with a check.
pub fn list_entry(
    id: ElementId,
    text: impl Into<SharedString>,
    chosen: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .flex()
        .justify_between()
        .rounded(theme::BUTTON_RADIUS)
        .hover(|s| s.bg(theme::highlight()))
        .cursor_pointer()
        .text_color(if chosen { theme::accent() } else { theme::text() })
        .on_click(on_click)
        .child(text.into())
        .when(chosen, |d| d.child("✓"))
}

/// A round colour sample to pick; the chosen one is ringed.
pub fn swatch(
    id: ElementId,
    color: Hsla,
    chosen: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .size(px(26.))
        .rounded_full()
        .border_2()
        .border_color(if chosen { theme::accent() } else { theme::border() })
        .p(px(2.))
        .cursor_pointer()
        .on_click(on_click)
        .child(div().size_full().rounded_full().bg(color))
}
