use gpui::{
    Anchor, BoxShadow, Context, Div, Entity, Focusable, FontWeight, IntoElement, Render,
    SharedString, Subscription, Window, div, point, prelude::*, px,
};
use gpui_kit::base::Popover;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use tuclaw_core::model::ChannelId;
use tuclaw_core::v3::{self, GroupId};

use crate::agent_settings::{Settings, Target};
use crate::control::{self, Size, Tone, action, button, row_button};
use crate::feed::agent_count;
use crate::form::field_frame;
use crate::icon::{Glyph, icon};
use crate::link;
use crate::state::{AppState, Direction};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Adding {
    Closed,
    Open,
}

struct Editing {
    group: GroupId,
    input: Entity<InputState>,
    _subscription: Subscription,
}

pub struct ChannelsView {
    state: Entity<AppState>,
    new_group: Entity<InputState>,
    adding: Adding,
    editing: Option<Editing>,
    deleting: Option<GroupId>,
    _subscriptions: Vec<Subscription>,
}

struct Shelf {
    group: Option<v3::Group>,
    surfaces: Vec<v3::Surface>,
}

#[derive(Clone)]
struct Dragged {
    channel: ChannelId,
    name: SharedString,
}

impl Render for Dragged {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(7.))
            .rounded(px(10.))
            .bg(theme::raised())
            .text_color(theme::text_primary())
            .border_1()
            .border_color(theme::accent())
            .shadow(vec![BoxShadow {
                color: theme::shadow(),
                offset: point(px(0.), px(4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_size(px(13.5))
            .font_weight(FontWeight::MEDIUM)
            .child(icon(Glyph::Channel, px(14.), theme::text_muted()))
            .child(self.name.clone())
    }
}

pub fn summary(state: &AppState) -> String {
    let channels = link::sidebar_order(state.surfaces(), state.groups()).len();
    let groups = state.groups().len();
    let channels = match channels {
        1 => "1 channel".to_string(),
        count => format!("{count} channels"),
    };
    let groups = match groups {
        1 => "1 group".to_string(),
        count => format!("{count} groups"),
    };
    format!("{channels} · {groups}")
}

impl ChannelsView {
    pub fn new(
        state: Entity<AppState>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ChannelsView {
        let new_group = cx.new(|cx| {
            control::field(InputState::new(window, cx), cx)
                .placeholder("New group, e.g. 🎬 Movie nights")
        });
        let subscriptions = vec![
            cx.observe(&state, |_view, _state, cx| cx.notify()),
            cx.subscribe_in(&new_group, window, Self::on_new_group),
        ];
        ChannelsView {
            state,
            new_group,
            adding: Adding::Closed,
            editing: None,
            deleting: None,
            _subscriptions: subscriptions,
        }
    }

    pub fn start_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = Adding::Open;
        self.new_group
            .update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        cx.notify();
    }

    fn on_new_group(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter {
                secondary: _,
                shift: _,
            } => self.add_group(window, cx),
            InputEvent::Blur => {
                if self.new_group.read(cx).value().trim().is_empty() {
                    self.adding = Adding::Closed;
                    cx.notify();
                }
            }
            InputEvent::Change => {}
            InputEvent::Focus => {}
        }
    }

    fn add_group(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.new_group.read(cx).value().to_string();
        if line.trim().is_empty() {
            return;
        }
        self.state
            .update(cx, |state, cx| state.create_group(line, cx));
        self.new_group
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.adding = Adding::Closed;
        cx.notify();
    }

    fn edit(&mut self, group: GroupId, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let input =
            cx.new(|cx| control::field(InputState::new(window, cx), cx).default_value(value));
        let subscription = cx.subscribe_in(&input, window, Self::on_edit);
        input.update(cx, |input, cx| input.focus_handle(cx).focus(window, cx));
        self.editing = Some(Editing {
            group,
            input,
            _subscription: subscription,
        });
        cx.notify();
    }

    fn on_edit(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::PressEnter {
                secondary: _,
                shift: _,
            } => self.save_edit(cx),
            InputEvent::Blur => self.save_edit(cx),
            InputEvent::Change => {}
            InputEvent::Focus => {}
        }
    }

    fn save_edit(&mut self, cx: &mut Context<Self>) {
        let Some(Editing {
            group,
            input,
            _subscription: _,
        }) = self.editing.take()
        else {
            return;
        };
        let value = input.read(cx).value().to_string();
        self.state
            .update(cx, |state, cx| state.rename_group(group, value, cx));
        cx.notify();
    }

    fn editor(&self, group: GroupId) -> Option<Entity<InputState>> {
        let editing = self.editing.as_ref()?;
        if editing.group != group {
            return None;
        }
        Some(editing.input.clone())
    }

    fn shelves(state: &AppState) -> (Vec<Shelf>, Vec<v3::Surface>) {
        let mut groups = state.groups().to_vec();
        groups.sort_by_key(|group| (group.sort_order, group.id));
        let mut shelves = vec![Shelf {
            group: None,
            surfaces: Vec::new(),
        }];
        for group in groups {
            shelves.push(Shelf {
                group: Some(group),
                surfaces: Vec::new(),
            });
        }
        for surface in link::sidebar_order(state.surfaces(), state.groups()) {
            for shelf in &mut shelves {
                let id = shelf.group.as_ref().map(|group| group.id);
                if id == surface.group_id {
                    shelf.surfaces.push(surface.clone());
                }
            }
        }
        let mut archived = Vec::new();
        for surface in state.surfaces() {
            if surface.archived_at.is_some() {
                archived.push(surface.clone());
            }
        }
        (shelves, archived)
    }

    fn shelf_header(&self, group: Option<&v3::Group>, count: usize, cx: &mut Context<Self>) -> Div {
        let row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_h(px(30.))
            .px(px(4.));
        let Some(group) = group else {
            return row
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("No group"),
                )
                .child(count_label(count));
        };
        let id = group.id;
        if let Some(input) = self.editor(id) {
            return row.child(
                field_frame(false)
                    .flex_1()
                    .text_size(px(13.))
                    .child(Input::new(&input)),
            );
        }
        let row = row
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(SharedString::from(link::group_title(group))),
            )
            .child(count_label(count));
        if self.deleting == Some(id) {
            let v3::GroupId(raw) = id;
            return row
                .child(
                    action(
                        format!("group-delete-cancel-{raw}"),
                        Tone::Outline,
                        Size::Small,
                    )
                    .on_click(cx.listener(|view, _event, _window, cx| {
                        view.deleting = None;
                        cx.notify();
                    }))
                    .child("Cancel"),
                )
                .child(
                    action(
                        format!("group-delete-confirm-{raw}"),
                        Tone::Primary,
                        Size::Small,
                    )
                    .on_click(cx.listener(move |view, _event, _window, cx| {
                        view.deleting = None;
                        view.state
                            .update(cx, |state, cx| state.delete_group(id, cx));
                    }))
                    .child("Delete group"),
                );
        }
        row.child(self.group_menu(group, cx))
    }

    fn group_menu(&self, group: &v3::Group, cx: &mut Context<Self>) -> impl IntoElement {
        let v3::GroupId(raw) = group.id;
        let id = group.id;
        let title = link::group_title(group);
        let view = cx.entity();
        Popover::new(SharedString::from(format!("group-menu-{raw}")))
            .anchor(Anchor::TopRight)
            .offset(px(4.))
            .trigger(
                button(format!("group-menu-{raw}-trigger"))
                    .accessibility_label(format!("Menu of {title}"))
                    .w(px(28.))
                    .h(px(26.))
                    .rounded(px(7.))
                    .hover(|style| style.bg(theme::sunken()))
                    .child(icon(Glyph::More, px(15.), theme::text_secondary())),
            )
            .content(move |_popover, _window, cx| {
                let popover = cx.entity();
                let mut menu = div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .p(px(6.))
                    .w(px(200.))
                    .rounded(px(10.))
                    .bg(theme::raised())
                    .border_1()
                    .border_color(theme::border());
                for (item, glyph, label) in [
                    (Item::Rename, Glyph::Rename, "Rename"),
                    (Item::Up, Glyph::Up, "Move up"),
                    (Item::Down, Glyph::Down, "Move down"),
                    (Item::Delete, Glyph::Close, "Delete group"),
                ] {
                    let view = view.clone();
                    let popover = popover.clone();
                    let title = title.clone();
                    menu = menu.child(
                        row_button(format!("group-{}-{raw}", item.key()))
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .hover(|style| style.bg(theme::sunken()))
                            .on_click(move |_event, window, cx| {
                                popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                                view.update(cx, |view, cx| match item {
                                    Item::Rename => view.edit(id, title.clone(), window, cx),
                                    Item::Up => view.state.update(cx, |state, cx| {
                                        state.move_group(id, Direction::Up, cx)
                                    }),
                                    Item::Down => view.state.update(cx, |state, cx| {
                                        state.move_group(id, Direction::Down, cx)
                                    }),
                                    Item::Delete => {
                                        view.deleting = Some(id);
                                        cx.notify();
                                    }
                                });
                            })
                            .child(icon(glyph, px(13.), theme::text_secondary()))
                            .child(label),
                    );
                }
                menu
            })
    }

    fn channel_row(
        &self,
        surface: &v3::Surface,
        open: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let channel = link::channel_id(surface.id);
        let v3::SurfaceId(raw) = surface.id;
        let group = surface.group_id;
        let agents = self.state.read(cx).wired_agents(channel);
        let name = SharedString::from(surface.name.clone());
        let mut label = div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .items_baseline()
            .gap(px(8.))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .child(name.clone()),
            );
        if surface.display_name.is_some() {
            label = label.child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(format!("from {}", surface.topic_name))),
            );
        }
        let row = row_button(format!("channel-row-{raw}"))
            .gap(px(10.))
            .px(px(12.))
            .py(px(9.))
            .rounded(px(10.))
            .border_1()
            .on_click(cx.listener(move |view, _event, _window, cx| {
                view.state
                    .update(cx, |state, cx| state.open_channel_settings(channel, cx));
            }))
            .on_drag(
                Dragged {
                    channel,
                    name: name.clone(),
                },
                |dragged, _offset, _window, cx| cx.new(|_cx| dragged.clone()),
            )
            .drag_over::<Dragged>(|style, _dragged, _window, _cx| {
                style.border_color(theme::accent()).bg(theme::accent_wash())
            })
            .on_drop(cx.listener(move |view, dragged: &Dragged, _window, cx| {
                view.state.update(cx, |state, cx| {
                    state.place_channel(dragged.channel, group, Some(channel), cx)
                });
            }))
            .child(icon(Glyph::Grip, px(15.), theme::text_muted()))
            .child(icon(Glyph::Channel, px(14.), theme::text_muted()))
            .child(label)
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(agent_count(agents)),
            )
            .child(icon(Glyph::Closed, px(14.), theme::text_muted()));
        if open == Some(channel) {
            row.bg(theme::accent_wash()).border_color(theme::accent())
        } else {
            row.border_color(theme::hairline())
                .hover(|style| style.bg(theme::sunken()))
        }
    }

    fn archived_row(&self, surface: &v3::Surface, cx: &mut Context<Self>) -> Div {
        let channel = link::channel_id(surface.id);
        let v3::SurfaceId(raw) = surface.id;
        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(10.))
            .text_color(theme::text_secondary())
            .child(icon(Glyph::Channel, px(14.), theme::text_muted()))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.5))
                    .child(SharedString::from(surface.name.clone())),
            )
            .child(
                action(
                    format!("channel-restore-{raw}"),
                    Tone::Outline,
                    Size::Medium,
                )
                .text_color(theme::text_secondary())
                .on_click(cx.listener(move |view, _event, _window, cx| {
                    view.state
                        .update(cx, |state, cx| state.archive_channel(channel, false, cx))
                }))
                .child(icon(Glyph::Restore, px(12.), theme::text_secondary()))
                .child("Restore"),
            )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Rename,
    Up,
    Down,
    Delete,
}

impl Item {
    fn key(self) -> &'static str {
        match self {
            Item::Rename => "rename",
            Item::Up => "up",
            Item::Down => "down",
            Item::Delete => "delete",
        }
    }
}

fn count_label(count: usize) -> Div {
    div()
        .flex_1()
        .text_size(px(12.5))
        .text_color(theme::text_muted())
        .child(count.to_string())
}

impl Render for ChannelsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let (shelves, archived) = Self::shelves(state);
        let error = state.channels_error().map(str::to_string);
        let open = match state.settings() {
            Some(Settings {
                target: Target::Channel(channel),
                back: _,
            }) => Some(channel),
            Some(_) => None,
            None => None,
        };
        let mut body = div()
            .id("channels-body")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .gap(px(18.))
            .overflow_y_scroll()
            .px(px(24.))
            .py(px(18.));
        if let Some(error) = error {
            body = body.child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::accent())
                    .child(SharedString::from(error)),
            );
        }
        match self.adding {
            Adding::Open => {
                body = body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(
                            field_frame(false)
                                .id("new-group")
                                .debug_selector(|| "new-group".to_string())
                                .flex_1()
                                .text_size(px(13.))
                                .child(Input::new(&self.new_group)),
                        )
                        .child(
                            action("new-group-add", Tone::Solid, Size::Medium)
                                .on_click(cx.listener(|view, _event, window, cx| {
                                    view.add_group(window, cx)
                                }))
                                .child("Add group"),
                        ),
                );
            }
            Adding::Closed => {}
        }
        for shelf in shelves {
            let Shelf { group, surfaces } = shelf;
            if group.is_none() && surfaces.is_empty() {
                continue;
            }
            let target = group.as_ref().map(|group| group.id);
            let key = match target {
                Some(v3::GroupId(raw)) => format!("shelf-{raw}"),
                None => "shelf-none".to_string(),
            };
            let selector = key.clone();
            let mut column = div()
                .id(SharedString::from(key))
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .gap(px(6.))
                .rounded(px(12.))
                .drag_over::<Dragged>(|style, _dragged, _window, _cx| style.bg(theme::sunken()))
                .on_drop(cx.listener(move |view, dragged: &Dragged, _window, cx| {
                    view.state.update(cx, |state, cx| {
                        state.place_channel(dragged.channel, target, None, cx)
                    });
                }))
                .child(self.shelf_header(group.as_ref(), surfaces.len(), cx));
            if surfaces.is_empty() {
                column = column.child(
                    div()
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(theme::hairline())
                        .text_size(px(12.5))
                        .text_color(theme::text_muted())
                        .child("Empty. Drag channels here."),
                );
            }
            for surface in &surfaces {
                column = column.child(self.channel_row(surface, open, cx));
            }
            body = body.child(column);
        }
        if !archived.is_empty() {
            let mut column = div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .pt(px(12.))
                .border_t_1()
                .border_color(theme::hairline())
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(4.))
                        .min_h(px(30.))
                        .child(icon(Glyph::Archive, px(15.), theme::text_muted()))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme::text_secondary())
                                .child("Archived"),
                        )
                        .child(count_label(archived.len())),
                );
            for surface in &archived {
                column = column.child(self.archived_row(surface, cx));
            }
            body = body.child(column);
        }
        div()
            .id("channels")
            .debug_selector(|| "channels".to_string())
            .flex()
            .flex_col()
            .size_full()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use gpui::{
        Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext, point, px,
    };
    use tuclaw_core::v3::SurfaceId;

    use crate::agent_settings::{Settings, Target};
    use crate::link;
    use crate::shell::Shell;
    use crate::state::{AppState, View};
    use crate::testing::{channel_named, loaded};

    fn page(cx: &mut TestAppContext) -> (Entity<AppState>, &mut VisualTestContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        click(cx, "sidebar-channels");
        (state, cx)
    }

    fn center(cx: &mut VisualTestContext, selector: String) -> Point<Pixels> {
        cx.debug_bounds(Box::leak(selector.clone().into_boxed_str()))
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .center()
    }

    fn drag(cx: &mut VisualTestContext, from: String, to: String) {
        let end = center(cx, to);
        drag_to(cx, from, end);
    }

    fn drag_to(cx: &mut VisualTestContext, from: String, end: Point<Pixels>) {
        let start = center(cx, from);
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        let middle = point(start.x + px(20.), start.y + px(20.));
        cx.simulate_mouse_move(middle, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
    }

    fn order(state: &Entity<AppState>, cx: &mut VisualTestContext) -> Vec<String> {
        state.read_with(cx, |state, _cx| {
            let mut names = Vec::new();
            for channel in state.channels() {
                names.push(channel.name.clone());
            }
            names
        })
    }

    fn group_named(
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
        line: &str,
    ) -> tuclaw_core::v3::GroupId {
        state.update(cx, |state, cx| state.create_group(line.into(), cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let mut found = None;
            for group in state.groups() {
                if line.ends_with(&group.name) {
                    found = Some(group.id);
                }
            }
            found.expect("the group was created")
        })
    }

    #[gpui::test]
    fn a_channel_row_opens_its_settings_beside_the_page(cx: &mut TestAppContext) {
        let (state, cx) = page(cx);
        let magnet = channel_named(&state, cx, "Magnet Feed");
        click(cx, "channel-row-2");
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.view(), View::Channels);
            assert_eq!(
                state.settings(),
                Some(Settings {
                    target: Target::Channel(magnet),
                    back: None,
                })
            );
        });
        assert!(cx.debug_bounds("channel-settings-name").is_some());
        assert!(cx.debug_bounds("channels").is_some());
    }

    #[gpui::test]
    fn dragging_a_channel_onto_another_puts_it_before_that_one(cx: &mut TestAppContext) {
        let (state, cx) = page(cx);
        assert_eq!(order(&state, cx), ["General", "Magnet Feed", "Smart Home"]);
        drag(cx, "channel-row-3".into(), "channel-row-1".into());
        assert_eq!(order(&state, cx), ["Smart Home", "General", "Magnet Feed"]);
    }

    #[gpui::test]
    fn dragging_a_channel_onto_a_group_files_it_at_its_end(cx: &mut TestAppContext) {
        let (state, cx) = page(cx);
        let group = group_named(&state, cx, "🎬 Movie nights");
        let tuclaw_core::v3::GroupId(raw) = group;
        drag(cx, "channel-row-2".into(), format!("shelf-{raw}"));
        assert_eq!(
            group_of(&state, cx, "Magnet Feed"),
            Some("🎬  Movie nights".to_string())
        );
        let shelf = format!("shelf-{raw}");
        let header = cx
            .debug_bounds(Box::leak(shelf.into_boxed_str()))
            .expect("the group is drawn");
        let top = point(header.left() + px(40.), header.top() + px(10.));
        drag_to(cx, "channel-row-1".into(), top);
        assert_eq!(order(&state, cx), ["Smart Home", "Magnet Feed", "General"]);
    }

    #[gpui::test]
    fn the_group_menu_moves_and_deletes_a_group(cx: &mut TestAppContext) {
        let (state, cx) = page(cx);
        let first = group_named(&state, cx, "Daily");
        let second = group_named(&state, cx, "Tools");
        let tuclaw_core::v3::GroupId(raw) = first;
        let names = |state: &Entity<AppState>, cx: &mut VisualTestContext| {
            state.read_with(cx, |state, _cx| {
                let mut groups = state.groups().to_vec();
                groups.sort_by_key(|group| (group.sort_order, group.id));
                let mut ids = Vec::new();
                for group in groups {
                    ids.push(group.id);
                }
                ids
            })
        };
        assert_eq!(names(&state, cx), [first, second]);
        click_string(cx, format!("group-menu-{raw}-trigger"));
        click_string(cx, format!("group-down-{raw}"));
        assert_eq!(names(&state, cx), [second, first]);
        click_string(cx, format!("group-menu-{raw}-trigger"));
        click_string(cx, format!("group-delete-{raw}"));
        assert_eq!(names(&state, cx), [second, first]);
        click_string(cx, format!("group-delete-cancel-{raw}"));
        assert_eq!(names(&state, cx), [second, first]);
        click_string(cx, format!("group-menu-{raw}-trigger"));
        click_string(cx, format!("group-delete-{raw}"));
        click_string(cx, format!("group-delete-confirm-{raw}"));
        assert_eq!(names(&state, cx), [second]);
    }

    #[gpui::test]
    fn the_bar_adds_a_group_from_the_line_it_opens(cx: &mut TestAppContext) {
        let (state, cx) = page(cx);
        assert!(cx.debug_bounds("new-group").is_none());
        click(cx, "bar-new-group");
        cx.simulate_input("🎬 Movie nights");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.groups().len(), 1);
            assert_eq!(state.groups()[0].name, "Movie nights");
        });
        assert!(cx.debug_bounds("new-group").is_none());
    }

    fn click_string(cx: &mut VisualTestContext, selector: String) {
        click(cx, Box::leak(selector.into_boxed_str()));
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn group_of(
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
        name: &str,
    ) -> Option<String> {
        state.read_with(cx, |state, _cx| {
            let mut group = None;
            for channel in state.channels() {
                if channel.name == name {
                    group = Some(channel.group.clone());
                }
            }
            group.expect("the channel is in the sidebar")
        })
    }

    #[gpui::test]
    fn channels_are_grouped_renamed_archived_and_restored(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        click(cx, "sidebar-channels");
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Channels));
        assert!(cx.debug_bounds("channels").is_some());
        assert!(cx.debug_bounds("channel-row-2").is_some());

        state.update(cx, |state, cx| {
            state.create_group("🎬 Movie nights".into(), cx)
        });
        cx.run_until_parked();
        let group = state.read_with(cx, |state, _cx| state.groups()[0].clone());
        assert_eq!(group.emoji.as_deref(), Some("🎬"));
        assert_eq!(group.name, "Movie nights");

        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| {
            state.file_channel(magnet, Some(group.id), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            group_of(&state, cx, "Magnet Feed"),
            Some("🎬  Movie nights".to_string())
        );

        state.update(cx, |state, cx| {
            state.rename_channel(magnet, "Torrents".into(), cx)
        });
        cx.run_until_parked();
        assert_eq!(
            group_of(&state, cx, "Torrents"),
            Some("🎬  Movie nights".to_string())
        );

        state.update(cx, |state, cx| state.archive_channel(magnet, true, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            for channel in state.channels() {
                assert_ne!(channel.id, magnet);
            }
        });
        let restore: &'static str =
            Box::leak(format!("channel-restore-{}", link::surface_id(magnet).0).into_boxed_str());
        click(cx, restore);
        assert_eq!(
            group_of(&state, cx, "Torrents"),
            Some("🎬  Movie nights".to_string())
        );
        assert_eq!(link::surface_id(magnet), SurfaceId(2));
    }
}
