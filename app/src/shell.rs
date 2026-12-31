use gpui::{
    AnyElement, App, BoxShadow, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight, Hsla,
    IntoElement, KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, Render, SharedString,
    Subscription, Window, actions, anchored, deferred, div, point, prelude::*, px, relative,
};
use gpui_kit::base::TextSelection;
use gpui_kit::base::input::Escape;

use crate::agent_settings::Target;
use crate::agents::{self, AgentsView};
use crate::automations_panel;
use crate::automations_view::{self, AutomationsView};
use crate::channel_panel::ChannelPanel;
use crate::channels_view::{self, ChannelsView};
use crate::control::{self, button};
use crate::feed::{self, Feed};
use crate::icon::{Glyph, icon};
use crate::inspector::{self, InspectorActions, InspectorInput, OnClose, OnFilter};
use crate::local;
use crate::profile_panel::ProfilePanel;
use crate::runlog::OnDisclose;
use crate::search::{self, SearchView};
use crate::settings_panel::{self, SettingsPanel};

#[derive(Clone)]
enum SlotPanel {
    Agent(Entity<SettingsPanel>),
    Me(Entity<ProfilePanel>),
    Channel(Entity<ChannelPanel>),
}
use crate::sidebar::Sidebar;
use crate::stamp::Stamp;
use crate::state::{AppState, Link, SidebarVisibility, StateEvent, View};
use crate::theme;
use crate::viewer;

actions!(tuclaw_shell, [ToggleSidebar, OpenSearch]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([KeyBinding::new("cmd-k", OpenSearch, None)]);
}

const TOOLBAR_HEIGHT: f32 = 48.;
const HAIRLINE: f32 = 1.;
const GUTTER: f32 = 10.;
const SIDEBAR_WIDTH: f32 = 250.;
const CONTENT_INSET: f32 = 6.;
const TRAFFIC_LIGHT_SIZE: f32 = 14.;
const TRAFFIC_LIGHTS_WIDTH: f32 = 60.;
const TRAFFIC_LIGHTS_GAP: f32 = 14.;
const TITLE_INSET: f32 = 20.;

pub fn traffic_light_position() -> Point<Pixels> {
    point(
        px(GUTTER + CONTENT_INSET),
        px((TOOLBAR_HEIGHT - TRAFFIC_LIGHT_SIZE) / 2.),
    )
}

#[derive(Clone)]
struct CopyMenu {
    position: Point<Pixels>,
    text: String,
}

pub struct Shell {
    state: Entity<AppState>,
    sidebar: Entity<Sidebar>,
    feed: Entity<Feed>,
    agents: Entity<AgentsView>,
    automations: Entity<AutomationsView>,
    channels: Entity<ChannelsView>,
    search: Entity<SearchView>,
    settings: Option<SlotPanel>,
    copy_menu: Option<CopyMenu>,
    viewer_focus: FocusHandle,
    titlebar: Titlebar,
    stamp: Option<Stamp>,
    _observation: Subscription,
    _events: Subscription,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Titlebar {
    Shown,
    Hidden,
}

impl Shell {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Shell {
        let observation = cx.observe(&state, |_shell, _state, cx| cx.notify());
        let events = cx.subscribe_in(
            &state,
            window,
            |shell, _state, event: &StateEvent, window, cx| match event {
                StateEvent::PictureOpened => {
                    window.focus(&shell.viewer_focus, cx);
                }
                StateEvent::Reveal(_) => {}
                StateEvent::SelectionChanged => {}
                StateEvent::MessagesLoaded => {}
                StateEvent::MessageAppended => {}
                StateEvent::RunsChanged => {}
                StateEvent::FoldToggled => {}
                StateEvent::OlderLoaded => {}
                StateEvent::PicturesLoaded => {}
                StateEvent::SendFailed(_) => {}
                StateEvent::Mention(_) => {}
                StateEvent::TasksLoaded => {}
                StateEvent::ChannelsChanged => {}
                StateEvent::Alert(_) => {}
                StateEvent::ReplyStarted => {}
                StateEvent::ChainsChanged => {}
                StateEvent::FilesFailed(_) => {}
                StateEvent::WindowOpened => {}
            },
        );
        let built = state.clone();
        let sidebar = cx.new(|cx| Sidebar::new(built, cx));
        let built = state.clone();
        let feed = cx.new(|cx| Feed::new(built, window, cx));
        let built = state.clone();
        let agents = cx.new(|cx| AgentsView::new(built, cx));
        let built = state.clone();
        let automations = cx.new(|cx| AutomationsView::new(built, cx));
        let built = state.clone();
        let channels = cx.new(|cx| ChannelsView::new(built, window, cx));
        let opener = cx.weak_entity();
        let handle = window.window_handle();
        App::on_action(cx, move |_: &OpenSearch, cx| {
            let opener = opener.clone();
            cx.defer(move |cx| {
                handle
                    .update(cx, |_root, window, cx| {
                        opener
                            .update(cx, |shell, cx| shell.open_search(window, cx))
                            .ok();
                    })
                    .ok();
            });
        });
        let built = state.clone();
        let search = cx.new(|cx| SearchView::new(built, window, cx));
        Shell {
            state,
            sidebar,
            feed,
            agents,
            automations,
            channels,
            search,
            settings: None,
            copy_menu: None,
            viewer_focus: cx.focus_handle(),
            titlebar: Titlebar::Shown,
            stamp: None,
            _observation: observation,
            _events: events,
        }
    }

    fn sync_titlebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = match self.state.read(cx).viewer() {
            Some(_) => Titlebar::Hidden,
            None => Titlebar::Shown,
        };
        if wanted == self.titlebar {
            return;
        }
        self.titlebar = wanted;
        #[cfg(target_os = "macos")]
        window.set_native_titlebar_visibility(match wanted {
            Titlebar::Shown => true,
            Titlebar::Hidden => false,
        });
        #[cfg(not(target_os = "macos"))]
        let _ = window;
    }

    fn sync_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let wanted = self
            .state
            .read(cx)
            .settings()
            .map(|settings| settings.target);
        let current = match &self.settings {
            Some(SlotPanel::Agent(panel)) => Some(Target::Agent(panel.read(cx).agent())),
            Some(SlotPanel::Me(_)) => Some(Target::Me),
            Some(SlotPanel::Channel(panel)) => Some(Target::Channel(panel.read(cx).channel())),
            None => None,
        };
        if wanted == current {
            return;
        }
        let state = self.state.clone();
        self.settings = match wanted {
            Some(Target::Agent(agent)) => Some(SlotPanel::Agent(
                cx.new(|cx| SettingsPanel::new(state, agent, window, cx)),
            )),
            Some(Target::Me) => Some(SlotPanel::Me(
                cx.new(|cx| ProfilePanel::new(state, window, cx)),
            )),
            Some(Target::Channel(channel)) => Some(SlotPanel::Channel(
                cx.new(|cx| ChannelPanel::new(state, channel, window, cx)),
            )),
            None => None,
        };
    }

    fn settings_card(&self) -> Option<AnyElement> {
        let panel = match self.settings.clone()? {
            SlotPanel::Agent(panel) => panel.into_any_element(),
            SlotPanel::Me(panel) => panel.into_any_element(),
            SlotPanel::Channel(panel) => panel.into_any_element(),
        };
        Some(
            card()
                .id("settings-card")
                .flex_none()
                .w(px(settings_panel::WIDTH))
                .overflow_hidden()
                .child(panel)
                .into_any_element(),
        )
    }

    fn body(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if self.state.read(cx).is_searching() {
            let mut cards = vec![self.search_card(cx)];
            cards.extend(self.side_card(cx));
            return cards;
        }
        let state = self.state.read(cx);
        let view = state.view();
        match view {
            View::Channels => {
                let mut cards = vec![
                    card()
                        .id("content-card")
                        .debug_selector(|| "content-card".to_string())
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(self.channels.clone())
                        .into_any_element(),
                ];
                if let Some(panel) = self.settings_card() {
                    cards.push(panel);
                }
                cards
            }
            View::Automations => {
                let mut cards = vec![
                    card()
                        .id("content-card")
                        .debug_selector(|| "content-card".to_string())
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(self.automations.clone())
                        .into_any_element(),
                ];
                if let Some(panel) = self.settings_card() {
                    cards.push(panel);
                }
                cards
            }
            View::Agents => {
                let mut cards = vec![
                    card()
                        .id("content-card")
                        .debug_selector(|| "content-card".to_string())
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(self.agents.clone())
                        .into_any_element(),
                ];
                if let Some(panel) = self.settings_card() {
                    cards.push(panel);
                }
                cards
            }
            View::Conversation => {
                let mut cards = vec![
                    card()
                        .id("content-card")
                        .debug_selector(|| "content-card".to_string())
                        .flex_1()
                        .min_w(px(0.))
                        .overflow_hidden()
                        .child(self.feed.clone())
                        .into_any_element(),
                ];
                cards.extend(self.side_card(cx));
                cards
            }
        }
    }

    fn side_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(panel) = self.settings_card() {
            return Some(panel);
        }
        if let Some(panel) = self.automations_card(cx) {
            return Some(panel);
        }
        self.inspector_card(cx)
    }

    fn search_card(&self, cx: &mut Context<Self>) -> AnyElement {
        card()
            .id("content-card")
            .debug_selector(|| "content-card".to_string())
            .flex_row()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .child(
                div()
                    .flex_none()
                    .w(px(search::WIDTH))
                    .max_w(relative(0.55))
                    .min_h(px(0.))
                    .border_r_1()
                    .border_color(theme::hairline())
                    .child(self.search.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .min_h(px(0.))
                    .child(search::chat_header(&self.state, cx))
                    .child(div().flex_1().min_h(px(0.)).child(self.feed.clone())),
            )
            .into_any_element()
    }

    fn open_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.open_search(cx));
        self.search.update(cx, |view, cx| view.focus(window, cx));
    }

    fn search_button(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        button("bar-search")
            .accessibility_label("Search messages ⌘K")
            .size(px(28.))
            .rounded(px(7.))
            .hover(|style| style.bg(theme::sunken()))
            .on_click(cx.listener(|shell, _event, window, cx| shell.open_search(window, cx)))
            .child(icon(Glyph::Search, px(15.), theme::text_secondary()))
    }

    fn automations_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if !state.automations_open() {
            return None;
        }
        let selected = state.selected()?;
        let mut channel = SharedString::default();
        for candidate in state.channels() {
            if candidate.id == selected {
                channel = SharedString::from(candidate.name.clone());
            }
        }
        let closer = self.state.clone();
        let on_close: automations_panel::OnClose = std::rc::Rc::new(move |_window, cx| {
            closer.update(cx, |state, cx| state.close_automations(cx));
        });
        let opener = self.state.clone();
        let on_task: crate::automation::OnTask = std::rc::Rc::new(move |task, _window, cx| {
            let task = task.clone();
            opener.update(cx, |state, cx| state.open_task(task, cx));
        });
        let toggler = self.state.clone();
        let on_toggle_skipped: automations_panel::OnToggle =
            std::rc::Rc::new(move |_window, cx| {
                toggler.update(cx, |state, cx| state.toggle_skipped(cx));
            });
        let panel = automations_panel::render(
            automations_panel::PanelInput {
                channel,
                tasks: state.channel_tasks(),
                fires: state.fires(),
                show_skipped: state.show_skipped(),
                now: crate::local::now(),
            },
            automations_panel::PanelActions {
                on_close,
                on_task,
                on_toggle_skipped,
            },
        );
        Some(
            card()
                .id("automations-card")
                .flex_none()
                .w(px(automations_panel::WIDTH))
                .overflow_hidden()
                .child(panel)
                .into_any_element(),
        )
    }

    fn inspector_card(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let inspector = state.inspector()?;
        let mut found = None;
        for message in state.messages() {
            if message.id == inspector.message {
                found = Some(message);
            }
        }
        let message = found?;
        let log = match &message.run {
            Some(run) => state.run_log(&run.id),
            None => None,
        };
        let discloser = self.state.clone();
        let on_disclose: OnDisclose = std::rc::Rc::new(move |disclosure, _window, cx| {
            discloser.update(cx, |state, cx| state.toggle(disclosure, cx));
        });
        let closer = self.state.clone();
        let on_close: OnClose = std::rc::Rc::new(move |_window, cx| {
            closer.update(cx, |state, cx| state.close_inspector(cx));
        });
        let filterer = self.state.clone();
        let on_filter: OnFilter = std::rc::Rc::new(move |filter, _window, cx| {
            filterer.update(cx, |state, cx| state.set_filter(filter, cx));
        });
        let panel = inspector::render(
            InspectorInput {
                inspector,
                message,
                log,
                people: state.people(),
                is_open: &|disclosure, by_default| state.is_open(disclosure, by_default),
            },
            InspectorActions {
                on_disclose,
                on_close,
                on_filter,
            },
        );
        Some(
            card()
                .id("inspector-card")
                .flex_none()
                .w(px(inspector::WIDTH))
                .overflow_hidden()
                .child(panel)
                .into_any_element(),
        )
    }

    fn sidebar_toggle(&self, cx: &mut Context<Self>) -> impl IntoElement {
        button("sidebar-toggle")
            .accessibility_label("Toggle the sidebar")
            .p(px(5.))
            .rounded(px(7.))
            .hover(|style| style.bg(theme::sunken()))
            .on_click(cx.listener(|shell, _event, _window, cx| {
                shell.state.update(cx, |state, cx| state.toggle_sidebar(cx));
            }))
            .child(icon(Glyph::Sidebar, px(16.), theme::text_secondary()))
    }

    pub fn with_stamp(mut self, stamp: Option<Stamp>) -> Shell {
        self.stamp = stamp;
        self
    }

    fn stamp_slot(&self) -> Div {
        let slot = div()
            .flex()
            .flex_1()
            .min_w(px(0.))
            .justify_end()
            .px(px(12.));
        let Some(stamp) = &self.stamp else {
            return slot;
        };
        slot.child(
            div()
                .debug_selector(|| "bar-build".to_string())
                .min_w(px(0.))
                .truncate()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(SharedString::from(stamp.text(local::now()))),
        )
    }

    fn top_bar(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sidebar = self.state.read(cx).sidebar();
        let lights_end = GUTTER + CONTENT_INSET + TRAFFIC_LIGHTS_WIDTH + TRAFFIC_LIGHTS_GAP;
        let searching = self.state.read(cx).is_searching();
        let search_button = self.search_button(cx).into_any_element();
        let (lead, actions) = if searching {
            let focused = self.search.read(cx).is_focused(window, cx);
            let bar = self
                .search
                .update(cx, |view, cx| view.bar(focused, cx).into_any_element());
            (bar, Vec::new())
        } else {
            let state = self.state.read(cx);
            match state.view() {
                View::Conversation => {
                    let mut actions = feed::bar_actions(&self.state, cx);
                    let at = actions.len().saturating_sub(1);
                    actions.insert(at, search_button);
                    (feed::bar_lead(&self.state, cx), actions)
                }
                View::Agents => (
                    heading("Agents", agents::summary(&state.people())),
                    vec![search_button],
                ),
                View::Automations => (
                    heading("Automations", automations_view::summary(state)),
                    vec![search_button],
                ),
                View::Channels => (
                    heading("Channels", channels_view::summary(state)),
                    vec![search_button],
                ),
            }
        };
        let mut actions = actions;
        match self.state.read(cx).view() {
            View::Channels if searching => {}
            View::Channels => actions.push(self.new_group_button(cx).into_any_element()),
            View::Conversation => {}
            View::Agents => {}
            View::Automations => {}
        }
        let mut status = div()
            .id("link-status")
            .debug_selector(|| "link-status".to_string())
            .flex()
            .items_center()
            .gap(px(6.))
            .pl(px(8.))
            .text_size(px(11.5))
            .text_color(theme::text_muted())
            .child(
                div()
                    .size(px(7.))
                    .rounded_full()
                    .bg(link_tone(self.state.read(cx).link())),
            );
        if let Some(label) = link_label(self.state.read(cx)) {
            status = status.child(label);
        }
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(TOOLBAR_HEIGHT + HAIRLINE))
            .pr(px(GUTTER + CONTENT_INSET))
            .border_b_1()
            .border_color(theme::hairline())
            .child({
                let controls = div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(2.))
                    .pl(px(lights_end))
                    .text_color(theme::text_secondary())
                    .child(self.sidebar_toggle(cx));
                match sidebar {
                    SidebarVisibility::Shown => controls.w(px(GUTTER + SIDEBAR_WIDTH + GUTTER)),
                    SidebarVisibility::Hidden => controls.pr(px(TRAFFIC_LIGHTS_GAP)),
                }
            })
            .child(
                div()
                    .id("bar-title")
                    .debug_selector(|| "bar-title".to_string())
                    .flex()
                    .flex_shrink_0()
                    .min_w(px(0.))
                    .pl(px(TITLE_INSET))
                    .child(lead),
            )
            .child(self.stamp_slot())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .children(actions)
                    .child(status),
            )
    }

    fn new_group_button(&self, cx: &mut Context<Self>) -> impl IntoElement {
        control::action("bar-new-group", control::Tone::Solid, control::Size::Medium)
            .rounded_full()
            .on_click(cx.listener(|shell, _event, window, cx| {
                shell
                    .channels
                    .update(cx, |view, cx| view.start_group(window, cx));
            }))
            .child(icon(Glyph::Add, px(12.), theme::card()))
            .child("New group")
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_settings(window, cx);
        self.sync_titlebar(window, cx);
        let body = self.body(cx);
        let mut columns = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .gap(px(GUTTER))
            .p(px(GUTTER));
        match self.state.read(cx).sidebar() {
            SidebarVisibility::Shown => {
                columns = columns.child(
                    div()
                        .w(px(SIDEBAR_WIDTH))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .min_h(px(0.))
                        .child(self.sidebar.clone()),
                );
            }
            SidebarVisibility::Hidden => {}
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme::window())
            .text_color(theme::text_primary())
            .text_size(px(13.5))
            .on_action(cx.listener(|shell, _: &ToggleSidebar, _window, cx| {
                shell.state.update(cx, |state, cx| state.toggle_sidebar(cx));
            }))
            .on_action(cx.listener(|shell, _: &Escape, _window, cx| {
                shell.state.update(cx, |state, cx| state.leave_search(cx));
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|shell, event: &MouseDownEvent, window, cx| {
                    let text = TextSelection::selected_text(window, cx);
                    let text = text.trim();
                    if text.is_empty() {
                        return;
                    }
                    shell.copy_menu = Some(CopyMenu {
                        position: event.position,
                        text: text.to_string(),
                    });
                    cx.notify();
                }),
            )
            .child(self.top_bar(window, cx))
            .child(columns.children(body))
            .children(viewer::viewer(&self.state, &self.viewer_focus, window, cx))
            .children(self.copy_menu(cx))
    }
}

impl Shell {
    fn copy_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let CopyMenu { position, text } = self.copy_menu.clone()?;
        let menu = div()
            .id("copy-menu")
            .debug_selector(|| "copy-menu".to_string())
            .p(px(4.))
            .w(px(140.))
            .rounded(px(8.))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::border())
            .shadow(vec![BoxShadow {
                color: theme::shadow(),
                offset: point(px(0.), px(4.)),
                blur_radius: px(12.),
                spread_radius: px(0.),
                inset: false,
            }])
            .on_mouse_down_out(cx.listener(|shell, _event, _window, cx| {
                shell.copy_menu = None;
                cx.notify();
            }))
            .child(
                control::row_button("copy-menu-copy")
                    .px(px(10.))
                    .py(px(5.))
                    .rounded(px(5.))
                    .text_size(px(12.5))
                    .hover(|style| style.bg(theme::sunken()))
                    .on_click(cx.listener(move |shell, _event, _window, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                        shell.copy_menu = None;
                        cx.notify();
                    }))
                    .child("Copy"),
            );
        Some(deferred(anchored().position(position).snap_to_window().child(menu)).with_priority(2))
    }
}

fn link_tone(link: &Link) -> Hsla {
    match link {
        Link::Connecting => theme::text_muted(),
        Link::Live => theme::status_idle(),
        Link::Reconnecting => theme::status_busy(),
        Link::Failed(_) => theme::accent(),
    }
}

fn link_label(state: &AppState) -> Option<SharedString> {
    match state.link() {
        Link::Live => None,
        Link::Connecting => Some(SharedString::new_static("connecting")),
        Link::Reconnecting => Some(SharedString::new_static("reconnecting")),
        Link::Failed(reason) => Some(SharedString::from(format!("offline: {reason}"))),
    }
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .min_h(px(0.))
        .bg(theme::card())
        .rounded(px(12.))
        .border_1()
        .border_color(theme::border())
        .shadow(vec![
            BoxShadow::new(px(0.), px(8.), theme::shadow())
                .blur_radius(px(24.))
                .spread_radius(px(-10.)),
        ])
}

fn heading(title: &'static str, detail: String) -> AnyElement {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .min_w(px(0.))
        .child(
            div()
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child(detail),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};

    use crate::state::SidebarVisibility;

    use super::{
        CONTENT_INSET, GUTTER, HAIRLINE, Shell, TOOLBAR_HEIGHT, TRAFFIC_LIGHT_SIZE, ToggleSidebar,
        link_label, link_tone, traffic_light_position,
    };
    use crate::agent_settings::Target;
    use crate::state::{AppState, View};
    use crate::testing::loaded;

    #[gpui::test]
    fn the_window_titlebar_hides_while_a_picture_is_open(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        let titlebar = |shell: &Entity<Shell>, cx: &mut VisualTestContext| {
            shell.read_with(cx, |shell, _cx| shell.titlebar)
        };
        assert_eq!(titlebar(&shell, cx), super::Titlebar::Shown);
        let url = tuclaw_core::v3::PublicUrl::parse("https://media.example.test/turtle.png")
            .expect("an https url");
        state.update(cx, |state, cx| {
            state.view_picture(
                crate::pictures::Viewed {
                    source: crate::pictures::Source::Link(url),
                    caption: "A turtle".to_string(),
                },
                cx,
            )
        });
        cx.run_until_parked();
        assert_eq!(titlebar(&shell, cx), super::Titlebar::Hidden);
        state.update(cx, |state, cx| state.close_picture(cx));
        cx.run_until_parked();
        assert_eq!(titlebar(&shell, cx), super::Titlebar::Shown);
    }

    #[gpui::test]
    fn the_bar_shows_the_build_only_when_it_is_given_one(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("bar-build").is_none());
        shell.update(cx, |shell, cx| {
            shell.stamp = Some(crate::stamp::Stamp::new("9724fdb", crate::local::now()));
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("bar-build").is_some());
    }

    fn shell(cx: &mut TestAppContext) -> (Entity<AppState>, &mut VisualTestContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        (state, cx)
    }

    #[gpui::test]
    fn right_clicking_a_selection_offers_copy(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let shell = gpui::AppContext::new(cx, |cx| Shell::new(built, window, cx));
            gpui_kit::base::Root::new(shell, window, cx)
        });
        cx.run_until_parked();
        let raw = state.read_with(cx, |state, _cx| {
            let Some(last) = state.messages().last() else {
                panic!("the first channel has history");
            };
            let tuclaw_core::model::MessageId(raw) = last.id;
            raw
        });
        let selector: &'static str = Box::leak(format!("message-{raw}-md").into_boxed_str());
        let text = cx
            .debug_bounds(selector)
            .expect("the last message text is drawn");
        let start = point(text.left() + px(1.), text.top() + px(8.));
        let end = point(text.right() - px(1.), text.top() + px(8.));
        cx.simulate_mouse_down(start, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(start, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("copy-menu").is_none(),
            "no selection, no menu"
        );
        cx.simulate_mouse_down(start, MouseButton::Left, Modifiers::default());
        cx.simulate_mouse_move(end, Some(MouseButton::Left), Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Left, Modifiers::default());
        cx.run_until_parked();
        cx.simulate_mouse_down(end, MouseButton::Right, Modifiers::default());
        cx.simulate_mouse_up(end, MouseButton::Right, Modifiers::default());
        cx.run_until_parked();
        let copy = cx
            .debug_bounds("copy-menu-copy")
            .expect("a selection offers copy");
        cx.simulate_click(copy.center(), Modifiers::default());
        cx.run_until_parked();
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert!(copied.is_some_and(|text| !text.is_empty()));
        assert!(cx.debug_bounds("copy-menu").is_none());
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn drawing_the_shell_does_not_panic(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.view(), View::Conversation)
        });
    }

    #[gpui::test]
    fn the_sidebar_rows_open_their_views_and_a_channel_brings_the_feed_back(
        cx: &mut TestAppContext,
    ) {
        let (state, cx) = shell(cx);
        assert!(
            cx.debug_bounds("input-feed").is_some(),
            "the conversation view draws its composer"
        );
        click(cx, "sidebar-agents");
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Agents));
        assert!(
            cx.debug_bounds("input-feed").is_none(),
            "the agents view takes the feed's place"
        );
        click(cx, "sidebar-automations");
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Automations));
        click(cx, "sidebar-channels");
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Channels));
        click(cx, "sidebar-row-General");
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.view(), View::Conversation)
        });
        assert!(
            cx.debug_bounds("input-feed").is_some(),
            "the feed comes back with the conversation view"
        );
    }

    #[gpui::test]
    fn there_are_no_segments_and_one_search_field(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        assert!(cx.debug_bounds("segments").is_none());
        assert!(cx.debug_bounds("segment-channel").is_none());
        assert!(cx.debug_bounds("sidebar-search").is_none());
        assert!(cx.debug_bounds("bar-search").is_some());
        assert!(cx.debug_bounds("bar-agents").is_some());
    }

    #[gpui::test]
    fn the_channel_header_lives_in_the_bar(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        let card = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        let settings = cx
            .debug_bounds("feed-channel-settings")
            .expect("the channel settings chip is drawn");
        assert!(settings.bottom() <= card.top());
        click(cx, "feed-channel-settings");
        state.read_with(cx, |state, _cx| assert!(state.settings().is_some()));
        click(cx, "sidebar-agents");
        assert!(cx.debug_bounds("feed-channel-settings").is_none());
    }

    #[gpui::test]
    fn the_breadcrumb_opens_the_channels_page_and_the_channel_settings(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        assert!(cx.debug_bounds("bar-group").is_none());
        state.update(cx, |state, cx| state.create_group("Daily".into(), cx));
        cx.run_until_parked();
        let (daily, general) = state.read_with(cx, |state, _cx| {
            (
                state.groups()[0].id,
                state.selected().expect("a channel is open"),
            )
        });
        state.update(cx, |state, cx| state.file_channel(general, Some(daily), cx));
        cx.run_until_parked();
        click(cx, "bar-channel");
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.settings().map(|settings| settings.target),
                Some(Target::Channel(general))
            )
        });
        click(cx, "bar-channel");
        state.read_with(cx, |state, _cx| assert!(state.settings().is_none()));
        click(cx, "bar-group");
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Channels));
    }

    #[gpui::test]
    fn an_agent_face_in_the_bar_opens_its_card(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let shell = gpui::AppContext::new(cx, |cx| Shell::new(built, window, cx));
            gpui_kit::base::Root::new(shell, window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("agent-card").is_none());
        click(cx, "bar-agent-1-trigger");
        assert!(cx.debug_bounds("agent-card").is_some());
    }

    #[gpui::test]
    fn the_new_group_button_lives_on_the_channels_page(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        assert!(cx.debug_bounds("bar-new-group").is_none());
        click(cx, "sidebar-channels");
        assert!(cx.debug_bounds("new-group").is_none());
        click(cx, "bar-new-group");
        assert!(cx.debug_bounds("new-group").is_some());
    }

    #[gpui::test]
    fn a_live_link_is_only_a_dot(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        assert!(cx.debug_bounds("link-status").is_some());
        let label = state.read_with(cx, |state, _cx| link_label(state));
        assert_eq!(label, None);
    }

    #[gpui::test]
    fn the_title_starts_inside_the_content_card(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        let title = cx.debug_bounds("bar-title").expect("the title is drawn");
        let card = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        assert_eq!(title.left(), card.left());
    }

    #[gpui::test]
    fn the_title_and_the_search_sit_in_the_middle_of_the_toolbar(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        let title = cx.debug_bounds("bar-title").expect("the title is drawn");
        let search = cx.debug_bounds("bar-search").expect("the search is drawn");
        assert!(title.top() > px(0.) && title.bottom() < px(TOOLBAR_HEIGHT));
        assert_eq!(search.center().y, px(TOOLBAR_HEIGHT / 2.));
    }

    #[gpui::test]
    fn the_content_card_starts_under_the_toolbar(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        let card = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        let agents = cx
            .debug_bounds("sidebar-agents")
            .expect("the agents row is drawn");
        assert_eq!(card.top(), px(TOOLBAR_HEIGHT + HAIRLINE + GUTTER));
        assert!(agents.top() >= card.top());
    }

    #[test]
    fn the_traffic_lights_align_with_the_sidebar_and_the_toolbar() {
        let position = traffic_light_position();
        assert_eq!(position.x, px(GUTTER + CONTENT_INSET));
        assert_eq!(
            position.y + px(TRAFFIC_LIGHT_SIZE / 2.),
            px(TOOLBAR_HEIGHT / 2.)
        );
    }

    #[gpui::test]
    fn the_agents_view_card_starts_where_the_conversation_card_does(cx: &mut TestAppContext) {
        let (_state, cx) = shell(cx);
        let conversation = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        click(cx, "sidebar-agents");
        let roster = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        assert_eq!(roster.origin, conversation.origin);
    }

    #[gpui::test]
    fn the_sidebar_toggle_hides_and_shows_the_sidebar(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        let toggle = cx
            .debug_bounds("sidebar-toggle")
            .expect("the toggle is drawn");
        cx.simulate_click(toggle.center(), Modifiers::default());
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.sidebar(), SidebarVisibility::Hidden)
        });
        assert!(cx.debug_bounds("sidebar-agents").is_none());
        let card = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        assert_eq!(card.left(), px(GUTTER));
        let toggle = cx
            .debug_bounds("sidebar-toggle")
            .expect("the toggle is drawn");
        cx.simulate_click(toggle.center(), Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("sidebar-agents").is_some());
        let card = cx
            .debug_bounds("content-card")
            .expect("the content card is drawn");
        let title = cx.debug_bounds("bar-title").expect("the title is drawn");
        assert_eq!(title.left(), card.left());
    }

    #[gpui::test]
    fn with_the_sidebar_hidden_the_title_follows_the_toolbar_controls(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        state.update(cx, |state, cx| state.toggle_sidebar(cx));
        cx.run_until_parked();
        let toggle = cx
            .debug_bounds("sidebar-toggle")
            .expect("the toggle is drawn");
        let title = cx.debug_bounds("bar-title").expect("the title is drawn");
        assert!(toggle.left() >= px(GUTTER + CONTENT_INSET + 60.));
        assert!(title.left() > toggle.right());
    }

    #[gpui::test]
    fn the_toggle_sidebar_action_flips_the_sidebar(cx: &mut TestAppContext) {
        let (state, cx) = shell(cx);
        cx.dispatch_action(ToggleSidebar);
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.sidebar(), SidebarVisibility::Hidden)
        });
        cx.dispatch_action(ToggleSidebar);
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.sidebar(), SidebarVisibility::Shown)
        });
    }

    #[test]
    fn every_link_state_has_its_own_tone() {
        use crate::state::Link;
        use crate::theme;
        assert_eq!(link_tone(&Link::Live), theme::status_idle());
        assert_eq!(link_tone(&Link::Reconnecting), theme::status_busy());
        assert_eq!(link_tone(&Link::Failed("x".into())), theme::accent());
        assert_eq!(link_tone(&Link::Connecting), theme::text_muted());
    }
}
