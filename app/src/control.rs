use std::sync::Arc;

use gpui::{
    Context, FontWeight, Hsla, Image, InteractiveElement, ParentElement, SharedString, Styled, phi,
    px,
};
use gpui_kit::base::input::{InputBaseState, InputEditorStyle, InputModeKind};
use gpui_kit::base::{
    Avatar, AvatarFallback, AvatarImage, Button, Switch, SwitchThumb, Toggle, ToggleGroup,
};
use gpui_kit::component::Theme;

use crate::theme;

pub fn button(selector: impl Into<SharedString>) -> Button {
    let selector = selector.into();
    let id = selector.clone();
    Button::new(id)
        .debug_selector(move || selector.to_string())
        .focusable(false)
        .cursor_pointer()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Primary,
    Solid,
    Outline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

pub fn action(selector: impl Into<SharedString>, tone: Tone, size: Size) -> Button {
    let (across, down, radius, text) = match size {
        Size::Small => (8., 2., 6., 11.5),
        Size::Medium => (10., 5., 7., 12.),
        Size::Large => (12., 6., 8., 12.5),
    };
    let action = button(selector)
        .flex_none()
        .gap(px(5.))
        .px(px(across))
        .py(px(down))
        .rounded(px(radius))
        .text_size(px(text));
    match tone {
        Tone::Primary => action
            .bg(theme::accent_fill())
            .text_color(theme::chip_text())
            .font_weight(FontWeight::SEMIBOLD),
        Tone::Solid => action
            .bg(theme::text_primary())
            .text_color(theme::card())
            .font_weight(FontWeight::SEMIBOLD),
        Tone::Outline => action
            .border_1()
            .border_color(theme::border())
            .hover(|style| style.bg(theme::sunken())),
    }
}

pub fn row_button(selector: impl Into<SharedString>) -> Button {
    button(selector).justify_start().line_height(phi())
}

pub fn segments(selector: &'static str) -> ToggleGroup {
    ToggleGroup::new(selector)
        .debug_selector(move || selector.to_string())
        .flex()
        .items_center()
}

pub fn segment(selector: &'static str, pressed: bool) -> Toggle {
    Toggle::new(selector)
        .debug_selector(move || selector.to_string())
        .pressed(pressed)
        .cursor_pointer()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::text_secondary())
        .styles(|styles| {
            styles.pressed(|style| style.bg(theme::pressed()).text_color(theme::text_primary()))
        })
}

#[derive(Clone, Copy)]
pub enum AvatarSize {
    Stack,
    Row,
    Header,
    Account,
    Message,
    Profile,
}

#[derive(Clone)]
pub struct Face {
    pub initials: SharedString,
    pub color: Hsla,
    pub picture: Option<Arc<Image>>,
}

pub fn avatar(face: Face, size: AvatarSize) -> Avatar {
    let Face {
        initials,
        color,
        picture,
    } = face;
    let (side, radius, text) = match size {
        AvatarSize::Stack => (20., 6., 8.5),
        AvatarSize::Row => (24., 7., 9.5),
        AvatarSize::Header => (26., 8., 10.),
        AvatarSize::Account => (30., 9., 11.),
        AvatarSize::Message => (34., 10., 11.),
        AvatarSize::Profile => (56., 15., 17.),
    };
    let avatar = Avatar::new()
        .flex_none()
        .size(px(side))
        .rounded(px(radius))
        .overflow_hidden()
        .bg(color);
    if let Some(picture) = picture {
        return avatar.image(AvatarImage::new(picture).size_full().rounded(px(radius)));
    }
    avatar.fallback(
        AvatarFallback::new()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(text))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme::chip_text())
            .child(initials),
    )
}

pub fn switch(selector: impl Into<SharedString>, checked: bool) -> Switch {
    let selector = selector.into();
    let id = selector.clone();
    Switch::new(id)
        .debug_selector(move || selector.to_string())
        .checked(checked)
        .flex_none()
        .flex()
        .items_center()
        .w(px(28.))
        .h(px(16.))
        .p(px(2.))
        .rounded_full()
        .cursor_pointer()
        .bg(theme::border())
        .styles(|styles| styles.checked(|style| style.bg(theme::status_idle())))
        .child(
            SwitchThumb::new(checked)
                .size(px(12.))
                .rounded_full()
                .bg(theme::thumb())
                .styles(|styles| styles.checked(|style| style.ml(px(12.)))),
        )
}

pub fn field<M: InputModeKind>(
    mut state: InputBaseState<M>,
    cx: &mut Context<InputBaseState<M>>,
) -> InputBaseState<M> {
    state.set_editor_style(editor_style());
    cx.observe_global::<Theme>(|state, _cx| state.set_editor_style(editor_style()))
        .detach();
    state
}

fn editor_style() -> InputEditorStyle {
    InputEditorStyle {
        selection: theme::text_selection(),
        ..InputEditorStyle::default()
    }
}
