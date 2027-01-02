use gpui::{
    Anchor, Context, Div, Entity, FontWeight, Hsla, IntoElement, MouseButton, Render, SharedString,
    Subscription, Window, div, prelude::*, px,
};
use gpui_kit::base::{Button, Popover};
use tuclaw_core::model::{Agent, AgentId, AgentStatus, Channel, ChannelId, ChannelKind};
use tuclaw_core::v3::TaskStatus;

use crate::control::{AvatarSize, Face, avatar, button, row_button};
use crate::icon::{Glyph, icon};
use crate::link;
use crate::people::{Me, People};
use crate::state::{AppState, Segment, View};
use crate::theme;

const DIRECT_MESSAGES: &str = "Direct messages";

pub struct Sidebar {
    state: Entity<AppState>,
    _observation: Subscription,
}

struct Section {
    title: Option<SharedString>,
    rows: Vec<Row>,
}

struct Row {
    channel: ChannelId,
    name: SharedString,
    lead: Lead,
    unread: usize,
    replies: usize,
    marked: bool,
    muted: bool,
    working: Vec<String>,
    highlight: Highlight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nav {
    Agents,
    Automations,
    Channels,
}

#[derive(PartialEq, Eq)]
enum Highlight {
    On,
    Off,
}

enum Lead {
    Hash,
    Chip { face: Face, status: Status },
}

enum Status {
    Idle,
    Busy,
}

impl Sidebar {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Sidebar {
        let observation = cx.observe(&state, |_sidebar, _state, cx| cx.notify());
        Sidebar {
            state,
            _observation: observation,
        }
    }

    fn nav_row(&self, nav: Nav, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        let (selector, glyph, label, view) = match nav {
            Nav::Agents => ("sidebar-agents", Glyph::Agents, "Agents", View::Agents),
            Nav::Automations => (
                "sidebar-automations",
                Glyph::Automation,
                "Automations",
                View::Automations,
            ),
            Nav::Channels => (
                "sidebar-channels",
                Glyph::Channels,
                "Channels",
                View::Channels,
            ),
        };
        let highlight = if self.state.read(cx).view() == view {
            Highlight::On
        } else {
            Highlight::Off
        };
        let row = row_frame(selector)
            .py(px(6.))
            .on_click(cx.listener(move |sidebar, _event, _window, cx| {
                sidebar.state.update(cx, |state, cx| match nav {
                    Nav::Agents => state.activate_segment(Segment::Agents, cx),
                    Nav::Automations => state.activate_segment(Segment::Automations, cx),
                    Nav::Channels => state.open_channels(cx),
                });
            }))
            .child(icon(glyph, px(16.), theme::text_secondary()))
            .child(
                div()
                    .font_weight(match highlight {
                        Highlight::On => FontWeight::SEMIBOLD,
                        Highlight::Off => FontWeight::NORMAL,
                    })
                    .child(label),
            )
            .child(div().flex_1())
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(count.to_string()),
            );
        match highlight {
            Highlight::On => row.bg(theme::selection()),
            Highlight::Off => row,
        }
    }

    fn channel_row(&self, row: Row, cx: &mut Context<Self>) -> impl IntoElement {
        let Row {
            channel,
            name,
            lead,
            unread,
            replies,
            marked,
            muted,
            working,
            highlight,
        } = row;
        let offer = if marked || unread > 0 {
            Offer::Read
        } else {
            Offer::Unread
        };
        let unread = if muted { replies } else { unread };
        let attention = unread > 0 || marked;
        let selector = format!("sidebar-row-{name}");
        let selector_name = name.clone();
        let element = row_frame(selector)
            .py(px(5.))
            .on_click(cx.listener(move |sidebar, _event, _window, cx| {
                sidebar
                    .state
                    .update(cx, |state, cx| state.select(channel, cx));
            }))
            .child(lead_element(lead))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .font_weight(if attention {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if attention {
                        theme::text_primary()
                    } else if muted {
                        theme::text_label()
                    } else {
                        theme::text_secondary()
                    })
                    .child(name),
            );
        let element = if working.is_empty() {
            element
        } else {
            element.child(working_dot(&selector_name))
        };
        let element = if replies > 0 {
            element.child(count_badge(replies, theme::accent_fill()))
        } else if marked && unread > 0 {
            element.child(count_badge(unread, theme::accent_fill()))
        } else if marked {
            element.child(marked_dot(&selector_name))
        } else if unread > 0 {
            element.child(activity_badge(&selector_name, unread))
        } else {
            element
        };
        let element = match highlight {
            Highlight::On => element.bg(theme::selection()),
            Highlight::Off => element,
        };
        let state = self.state.clone();
        let ChannelId(raw) = channel;
        Popover::new(SharedString::from(format!("sidebar-menu-{raw}")))
            .mouse_button(MouseButton::Right)
            .anchor(Anchor::TopLeft)
            .offset(px(2.))
            .trigger(element)
            .content(move |_popover, _window, cx| {
                let popover = cx.entity();
                let state = state.clone();
                let (label, item) = match offer {
                    Offer::Read => ("Mark as read", format!("sidebar-menu-{raw}-read")),
                    Offer::Unread => ("Mark as unread", format!("sidebar-menu-{raw}-unread")),
                };
                div()
                    .flex()
                    .flex_col()
                    .p(px(6.))
                    .w(px(180.))
                    .rounded(px(10.))
                    .bg(theme::raised())
                    .border_1()
                    .border_color(theme::border())
                    .child(
                        row_button(item)
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .hover(|style| style.bg(theme::sunken()))
                            .on_click(move |_event, window, cx| {
                                state.update(cx, |state, cx| match offer {
                                    Offer::Read => state.mark_channel_read(channel, cx),
                                    Offer::Unread => state.mark_unread(channel, cx),
                                });
                                popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            })
                            .child(label),
                    )
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Offer {
    Read,
    Unread,
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let mut agents = 0;
        for agent in state.agents() {
            match agent.status {
                AgentStatus::Idle => agents += 1,
                AgentStatus::Busy(_) => agents += 1,
                AgentStatus::Archived => {}
            }
        }
        let mut automations = 0;
        for task in state.tasks() {
            match task.status {
                TaskStatus::Active => automations += 1,
                TaskStatus::Paused => automations += 1,
                TaskStatus::Completed => {}
                TaskStatus::Cancelled => {}
                TaskStatus::Unknown => {}
            }
        }
        let channel_count = state.channels().len();
        let sections = sections(state);
        let footer = footer(&state.people(), self.state.clone());
        let mut rows = div()
            .id("sidebar-rows")
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(0.))
            .overflow_y_scroll()
            .px(px(6.))
            .pt(px(2.))
            .pb(px(14.))
            .child(self.nav_row(Nav::Agents, agents, cx))
            .child(self.nav_row(Nav::Automations, automations, cx))
            .child(self.nav_row(Nav::Channels, channel_count, cx));
        for Section { title, rows: group } in sections {
            if let Some(title) = title {
                rows = rows.child(section_title(title));
            }
            for row in group {
                rows = rows.child(self.channel_row(row, cx));
            }
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .child(rows)
            .child(footer)
    }
}

fn sections(state: &AppState) -> Vec<Section> {
    let selected = match state.view() {
        View::Conversation => state.selected(),
        View::Agents => None,
        View::Automations => None,
        View::Channels => None,
    };
    let people = state.people();
    let mut sections: Vec<Section> = Vec::new();
    for Channel {
        id,
        name,
        group,
        kind,
        unread,
        replies,
        marked,
        muted,
        sort_index: _,
    } in state.channels()
    {
        let title = match kind {
            ChannelKind::Channel => group.clone().map(SharedString::from),
            ChannelKind::Direct(_) => Some(SharedString::new_static(DIRECT_MESSAGES)),
        };
        let lead = match kind {
            ChannelKind::Channel => Lead::Hash,
            ChannelKind::Direct(agent) => lead_of(&people, *agent),
        };
        let continues = match sections.last() {
            Some(Section {
                title: open,
                rows: _,
            }) => *open == title,
            None => false,
        };
        if !continues {
            sections.push(Section {
                title,
                rows: Vec::new(),
            });
        }
        let Some(Section { title: _, rows }) = sections.last_mut() else {
            continue;
        };
        let highlight = if Some(*id) == selected {
            Highlight::On
        } else {
            Highlight::Off
        };
        rows.push(Row {
            channel: *id,
            name: SharedString::from(name.clone()),
            lead,
            unread: *unread,
            replies: *replies,
            marked: *marked,
            muted: *muted,
            working: state.working(*id),
            highlight,
        });
    }
    sections
}

fn lead_of(people: &People, agent: AgentId) -> Lead {
    let mut found = None;
    for candidate in people.agents {
        if candidate.id == agent {
            found = Some(candidate);
            break;
        }
    }
    let Some(Agent {
        id: _,
        name: _,
        initials,
        role: _,
        status,
        sort_index,
        picture,
    }) = found
    else {
        return Lead::Hash;
    };
    let status = match status {
        AgentStatus::Idle => Status::Idle,
        AgentStatus::Busy(_) => Status::Busy,
        AgentStatus::Archived => Status::Idle,
    };
    Lead::Chip {
        face: Face {
            initials: SharedString::from(initials.clone()),
            color: theme::agent_chip(*sort_index as usize),
            picture: people.picture(picture.as_ref()),
        },
        status,
    }
}

fn row_frame(selector: impl Into<SharedString>) -> Button {
    row_button(selector)
        .gap(px(10.))
        .px(px(10.))
        .rounded(px(8.))
        .text_size(px(13.5))
        .hover(|style| style.bg(theme::sunken()))
}

fn lead_element(lead: Lead) -> Div {
    match lead {
        Lead::Hash => div()
            .w(px(16.))
            .flex_none()
            .flex()
            .justify_center()
            .child(icon(Glyph::Channel, px(14.), theme::text_label())),
        Lead::Chip { face, status } => div()
            .relative()
            .flex_none()
            .child(avatar(face, AvatarSize::Row))
            .child(status_dot(status)),
    }
}

fn status_dot(status: Status) -> Div {
    let tone = match status {
        Status::Idle => theme::status_idle(),
        Status::Busy => theme::status_busy(),
    };
    div()
        .absolute()
        .right(px(-3.))
        .bottom(px(-3.))
        .w(px(9.))
        .h(px(9.))
        .rounded_full()
        .bg(tone)
        .border_2()
        .border_color(theme::window())
}

fn working_dot(channel: &SharedString) -> impl IntoElement {
    let selector = format!("sidebar-working-{channel}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex_none()
        .size(px(8.))
        .mr(px(4.))
        .rounded_full()
        .bg(theme::status_busy())
}

fn marked_dot(channel: &SharedString) -> impl IntoElement {
    let selector = format!("sidebar-marked-{channel}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex_none()
        .size(px(9.))
        .mr(px(5.))
        .rounded_full()
        .bg(theme::accent())
}

fn activity_badge(channel: &SharedString, unread: usize) -> impl IntoElement {
    let selector = format!("sidebar-activity-{channel}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .child(count_badge(unread, theme::activity()))
}

fn count_badge(unread: usize, color: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .min_w(px(19.))
        .h(px(19.))
        .px(px(6.))
        .rounded_full()
        .bg(color)
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme::chip_text())
        .child(unread.to_string())
}

fn section_title(title: SharedString) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .pt(px(18.))
        .px(px(10.))
        .pb(px(6.))
        .text_size(px(12.))
        .text_color(theme::text_label())
        .child(title)
}

fn footer(people: &People, state: Entity<AppState>) -> Div {
    let Me {
        name,
        description,
        picture,
    } = people.me;
    let tagline = match description.lines().next() {
        Some(line) if !line.trim().is_empty() => SharedString::from(line.trim().to_string()),
        Some(_) => SharedString::new_static("the only human here"),
        None => SharedString::new_static("the only human here"),
    };
    let face = Face {
        initials: SharedString::from(link::initials(name)),
        color: theme::accent_fill(),
        picture: people.picture(picture.as_ref()),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(10.))
        .pt(px(10.))
        .px(px(12.))
        .pb(px(12.))
        .child(
            div()
                .relative()
                .flex_none()
                .child(avatar(face, AvatarSize::Account))
                .child(status_dot(Status::Idle)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(name.clone())),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme::text_label())
                        .text_ellipsis()
                        .child(tagline),
                ),
        )
        .child(
            button("sidebar-profile")
                .accessibility_label("Your profile")
                .flex_none()
                .p(px(5.))
                .rounded(px(7.))
                .hover(|style| style.bg(theme::sunken()))
                .on_click(move |_event, _window, cx| {
                    state.update(cx, |state, cx| state.open_profile(cx));
                })
                .child(icon(Glyph::Settings, px(15.), theme::text_secondary())),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
    use tuclaw_core::model::ChannelId;
    use tuclaw_core::v3::{self, SurfaceId};

    use super::{Highlight, Lead, Section, Sidebar, sections};
    use crate::state::{AppState, Segment, View};
    use crate::testing::{loaded, play};

    fn sidebar(cx: &mut TestAppContext) -> (Entity<AppState>, &mut VisualTestContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_sidebar, cx) = cx.add_window_view(move |_window, cx| Sidebar::new(built, cx));
        (state, cx)
    }

    #[gpui::test]
    fn a_long_name_is_cut_and_its_marker_stays_inside(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        cx.simulate_resize(gpui::size(gpui::px(250.), gpui::px(800.)));
        let long = "the-social-reckoning-2026-extended-directors-cut";
        let home = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for channel in state.channels() {
                if channel.name == "Smart Home" {
                    found = Some(channel.id);
                }
            }
            found.expect("the channel exists")
        });
        state.update(cx, |state, cx| {
            state.rename_channel(home, long.to_string(), cx);
        });
        cx.run_until_parked();
        state.update(cx, |state, cx| state.mark_unread(home, cx));
        cx.run_until_parked();
        let row: &'static str = Box::leak(format!("sidebar-row-{long}").into_boxed_str());
        let marker: &'static str = Box::leak(format!("sidebar-marked-{long}").into_boxed_str());
        let row = cx.debug_bounds(row).expect("the long row is drawn");
        let marker = cx.debug_bounds(marker).expect("its marker is drawn");
        assert!(
            row.right() <= gpui::px(250.),
            "the row stays inside the sidebar"
        );
        assert!(
            marker.right() <= row.right(),
            "the marker stays inside the row"
        );
    }

    #[gpui::test]
    fn a_muted_channel_shows_only_its_replies(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let built = state.clone();
        let (_sidebar, cx) = cx.add_window_view(move |_window, cx| Sidebar::new(built, cx));
        let home = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for channel in state.channels() {
                if channel.name == "Smart Home" {
                    found = Some(channel.id);
                }
            }
            found.expect("the channel exists")
        });
        state.update(cx, |state, cx| state.mute_channel(home, true, cx));
        play(&mock, cx);
        mock.automation_posts(SurfaceId(3), v3::AgentId(2), "Nightly check done.");
        play(&mock, cx);
        assert!(
            cx.debug_bounds("sidebar-activity-Smart Home").is_none(),
            "muted activity draws no number"
        );
        state.update(cx, |state, cx| state.mute_channel(home, false, cx));
        play(&mock, cx);
        assert!(
            cx.debug_bounds("sidebar-activity-Smart Home").is_some(),
            "unmuted, the activity counts again"
        );
    }

    #[gpui::test]
    fn a_channel_with_a_working_agent_carries_a_dot(cx: &mut TestAppContext) {
        let (_state, cx) = sidebar(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-working-Magnet Feed").is_some());
        assert!(cx.debug_bounds("sidebar-working-General").is_none());
    }

    #[gpui::test]
    fn drawing_the_sidebar_does_not_panic(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        state.read_with(cx, |state, _cx| assert_eq!(state.channels().len(), 3));
    }

    #[gpui::test]
    fn the_surfaces_form_one_untitled_section_in_order(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        state.read_with(cx, |state, _cx| {
            let sections = sections(state);
            assert_eq!(sections.len(), 1);
            let Some(Section { title, rows }) = sections.first() else {
                panic!("the section is built");
            };
            assert_eq!(*title, None);
            let mut names = Vec::new();
            for row in rows {
                names.push(row.name.to_string());
                match &row.lead {
                    Lead::Hash => {}
                    Lead::Chip { face: _, status: _ } => panic!("a surface row carries a hash"),
                }
            }
            assert_eq!(names, vec!["General", "Magnet Feed", "Smart Home"]);
            assert!(rows[0].highlight == Highlight::On);
            assert!(rows[1].highlight == Highlight::Off);
        });
    }

    #[gpui::test]
    fn the_agents_view_highlights_no_channel_row(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        state.update(cx, |state, cx| state.activate_segment(Segment::Agents, cx));
        state.read_with(cx, |state, _cx| {
            for Section { title: _, rows } in sections(state) {
                for row in rows {
                    assert!(
                        row.highlight == Highlight::Off,
                        "{} is highlighted",
                        row.name
                    );
                }
            }
        });
    }

    #[gpui::test]
    fn clicking_a_channel_row_selects_it_and_loads_its_history(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        let home = cx
            .debug_bounds("sidebar-row-Smart Home")
            .expect("the Smart Home row is drawn");
        cx.simulate_click(home.center(), Modifiers::default());
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let mut name = None;
            for channel in state.channels() {
                if Some(channel.id) == state.selected() {
                    name = Some(channel.name.clone());
                    break;
                }
            }
            assert_eq!(name, Some("Smart Home".to_string()));
            assert_eq!(state.messages().len(), 12);
        });
    }

    #[gpui::test]
    fn the_row_menu_marks_a_channel_unread_and_draws_a_dot(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-marked-Smart Home").is_none());
        let home = cx
            .debug_bounds("sidebar-row-Smart Home")
            .expect("the Smart Home row is drawn");
        cx.simulate_mouse_down(home.center(), MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(home.center(), MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        let raw = state.read_with(cx, |state, _cx| {
            let mut raw = None;
            for channel in state.channels() {
                if channel.name == "Smart Home" {
                    let tuclaw_core::model::ChannelId(id) = channel.id;
                    raw = Some(id);
                }
            }
            raw.expect("the channel exists")
        });
        let item: &'static str = Box::leak(format!("sidebar-menu-{raw}-unread").into_boxed_str());
        let item = cx
            .debug_bounds(item)
            .expect("the menu offers mark as unread");
        cx.simulate_click(item.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-marked-Smart Home").is_some());
    }

    #[gpui::test]
    fn the_row_menu_reads_a_channel_with_unread_messages_to_its_newest(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        mock.agent_posts(SurfaceId(3), v3::AgentId(2), "The heating is on.");
        mock.agent_posts(SurfaceId(3), v3::AgentId(2), "The vacuum is done.");
        play(&mock, cx);
        let unread = |state: &Entity<AppState>, cx: &mut VisualTestContext| {
            state.read_with(cx, |state, _cx| {
                let mut unread = None;
                for channel in state.channels() {
                    if channel.id == ChannelId(3) {
                        unread = Some((channel.unread, channel.marked));
                    }
                }
                unread.expect("Smart Home is listed")
            })
        };
        let built = state.clone();
        let (_sidebar, cx) = cx.add_window_view(move |_window, cx| Sidebar::new(built, cx));
        cx.run_until_parked();
        let (before, _marked) = unread(&state, cx);
        assert!(before >= 2, "{before} unread");
        let home = cx
            .debug_bounds("sidebar-row-Smart Home")
            .expect("the Smart Home row is drawn");
        cx.simulate_mouse_down(home.center(), MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(home.center(), MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-menu-3-unread").is_none());
        let item = cx
            .debug_bounds("sidebar-menu-3-read")
            .expect("the menu offers mark as read");
        cx.simulate_click(item.center(), Modifiers::default());
        mock.pump_control();
        mock.play_all();
        cx.run_until_parked();
        assert_eq!(unread(&state, cx), (0, false));
    }

    #[gpui::test]
    fn clicking_the_agents_row_activates_the_segment(cx: &mut TestAppContext) {
        let (state, cx) = sidebar(cx);
        let agents = cx
            .debug_bounds("sidebar-agents")
            .expect("the agents row is drawn");
        cx.simulate_click(agents.center(), Modifiers::default());
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Agents));
    }
}
