use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, HighlightStyle, IntoElement, Render,
    ScrollHandle, SharedString, StyledText, Subscription, Window, div, prelude::*, px,
};
use gpui_kit::base::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use time::OffsetDateTime;
use time::macros::format_description;
use tuclaw_core::model::{Author, ChannelId, MessageId};

use crate::control::{self, AvatarSize, avatar, button, row_button};
use crate::icon::{Glyph, icon};
use crate::local;
use crate::message::{face, writer};
use crate::people::People;
use crate::state::{AppState, Direction, View};
use crate::theme;

pub const WIDTH: f32 = 388.;
const FIELD_WIDTH: f32 = 340.;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub hit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shelf {
    Listed,
    Archived,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub message: MessageId,
    pub channel: ChannelId,
    pub name: String,
    pub shelf: Shelf,
    pub author: Author,
    pub at: OffsetDateTime,
    pub snippet: Vec<Piece>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    #[default]
    Closed,
    Open {
        view: View,
        channel: Option<ChannelId>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, Default)]
pub struct Search {
    pub mode: Mode,
    pub query: String,
    pub results: Vec<Found>,
    pub total: usize,
    pub channels: usize,
    pub more: bool,
    pub phase: Phase,
    pub chosen: Option<MessageId>,
    pub asked: u64,
}

impl Search {
    fn position(&self) -> Option<usize> {
        for (index, found) in self.results.iter().enumerate() {
            if Some(found.message) == self.chosen {
                return Some(index);
            }
        }
        None
    }

    pub fn next(&self, step: Direction) -> Option<MessageId> {
        let index = match (self.position(), step) {
            (None, Direction::Down) => 0,
            (None, Direction::Up) => return None,
            (Some(at), Direction::Down) => at + 1,
            (Some(at), Direction::Up) => at.checked_sub(1)?,
        };
        self.results.get(index).map(|found| found.message)
    }

    fn summary(&self) -> String {
        match &self.phase {
            Phase::Idle => String::new(),
            Phase::Loading => "Searching…".to_string(),
            Phase::Failed(reason) => reason.clone(),
            Phase::Ready if self.total == 0 => "No messages".to_string(),
            Phase::Ready => {
                let messages = counted(self.total, "message");
                let channels = counted(self.channels, "channel");
                format!("{messages} in {channels}")
            }
        }
    }
}

fn counted(count: usize, noun: &str) -> String {
    if count == 1 {
        return format!("1 {noun}");
    }
    format!("{count} {noun}s")
}

fn day(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let at = local::local(at);
    let now = local::local(now);
    if at.date() == now.date() {
        return local::clock(at);
    }
    let text = if at.year() == now.year() {
        at.format(format_description!("[month repr:short] [day padding:none]"))
    } else {
        at.format(format_description!(
            "[month repr:short] [day padding:none], [year]"
        ))
    };
    text.unwrap_or_default()
}

pub struct SearchView {
    state: Entity<AppState>,
    input: Entity<InputState>,
    scroll: ScrollHandle,
    _observation: Subscription,
    _typing: Subscription,
}

impl SearchView {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> SearchView {
        let input =
            cx.new(|cx| control::field(InputState::new(window, cx)).placeholder("Search messages"));
        let observation = cx.observe(&state, |_view, _state, cx| cx.notify());
        let typing = cx.subscribe_in(&input, window, Self::typed);
        SearchView {
            state,
            input,
            scroll: ScrollHandle::new(),
            _observation: observation,
            _typing: typing,
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn typed(
        &mut self,
        input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Change => {
                let query = input.read(cx).value().to_string();
                self.state
                    .update(cx, |state, cx| state.set_search(query, cx));
            }
            InputEvent::PressEnter {
                secondary: _,
                shift: _,
            } => self.state.update(cx, |state, cx| {
                if state.search().phase != Phase::Ready {
                    return;
                }
                match state.search().chosen {
                    Some(_) => state.stay_in_channel(cx),
                    None => state.step_result(Direction::Down, cx),
                }
            }),
            InputEvent::Focus => {}
            InputEvent::Blur => {}
        }
    }

    fn step(&mut self, step: Direction, cx: &mut Context<Self>) {
        cx.stop_propagation();
        self.state
            .update(cx, |state, cx| state.step_result(step, cx));
        if let Some(index) = self.state.read(cx).search().position() {
            self.scroll.scroll_to_item(index);
        }
    }

    pub fn bar(&self, focused: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let summary = self.state.read(cx).search().summary();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .capture_action(cx.listener(|view, _: &MoveUp, _window, cx| {
                view.step(Direction::Up, cx);
            }))
            .capture_action(cx.listener(|view, _: &MoveDown, _window, cx| {
                view.step(Direction::Down, cx);
            }))
            .capture_action(cx.listener(|view, _: &Escape, _window, cx| {
                cx.stop_propagation();
                view.state.update(cx, |state, cx| state.leave_search(cx));
            }))
            .child(
                div()
                    .debug_selector(|| "search-field".to_string())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .w(px(FIELD_WIDTH))
                    .h(px(32.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .bg(theme::raised())
                    .border_1()
                    .border_color(if focused {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .child(icon(Glyph::Search, px(14.), theme::accent()))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(13.5))
                            .child(Input::new(&self.input)),
                    )
                    .child(
                        button("search-close")
                            .accessibility_label("Close search")
                            .size(px(20.))
                            .rounded(px(5.))
                            .hover(|style| style.bg(theme::sunken()))
                            .on_click(cx.listener(|view, _event, _window, cx| {
                                view.state.update(cx, |state, cx| state.leave_search(cx));
                            }))
                            .child(icon(Glyph::Close, px(13.), theme::text_secondary())),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "search-summary".to_string())
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(summary)),
            )
    }

    pub fn is_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        self.input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn row(&self, found: &Found, people: &People, cx: &Context<Self>) -> AnyElement {
        let MessageId(raw) = found.message;
        let message = found.message;
        let chosen = self.state.read(cx).search().chosen == Some(message);
        let writer = writer(found.author, people);
        let mut head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_none()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(writer.name.clone()),
            )
            .child(
                div()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(12.5))
                    .text_color(theme::text_secondary())
                    .child(SharedString::from(format!("in #{}", found.name))),
            );
        match found.shelf {
            Shelf::Listed => {}
            Shelf::Archived => {
                head = head.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(5.))
                        .bg(theme::sunken())
                        .text_size(px(11.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme::text_secondary())
                        .child("Archived"),
                );
            }
        }
        head = head.child(div().flex_1()).child(
            div()
                .flex_none()
                .text_size(px(12.))
                .text_color(theme::text_muted())
                .child(SharedString::from(day(found.at, local::now()))),
        );
        let mut row = row_button(SharedString::from(format!("search-result-{raw}")))
            .w_full()
            .items_start()
            .gap(px(12.))
            .px(px(14.))
            .py(px(10.))
            .rounded(px(10.))
            .on_click(cx.listener(move |view, _event, _window, cx| {
                view.state
                    .update(cx, |state, cx| state.choose_result(message, cx));
            }))
            .child(avatar(face(&writer), AvatarSize::Header))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(3.))
                    .child(head)
                    .child(
                        div()
                            .text_size(px(13.5))
                            .line_height(px(20.))
                            .line_clamp(2)
                            .text_ellipsis()
                            .child(snippet(&found.snippet)),
                    ),
            );
        row = if chosen {
            row.bg(theme::accent_wash())
        } else {
            row.hover(|style| style.bg(theme::selection()))
        };
        row.into_any_element()
    }
}

fn snippet(pieces: &[Piece]) -> StyledText {
    let mut text = String::new();
    let mut marks = Vec::new();
    for piece in pieces {
        let from = text.len();
        text.push_str(&piece.text.replace('\n', " "));
        if piece.hit {
            marks.push((
                from..text.len(),
                HighlightStyle {
                    background_color: Some(theme::accent_soft()),
                    ..HighlightStyle::default()
                },
            ));
        }
    }
    StyledText::new(text).with_highlights(marks)
}

fn hint(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .px(px(14.))
        .py(px(10.))
        .text_size(px(13.))
        .text_color(theme::text_muted())
        .child(text.into())
}

impl Render for SearchView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = Vec::new();
        {
            let state = self.state.read(cx);
            let people = state.people();
            for found in &state.search().results {
                rows.push(self.row(found, &people, cx));
            }
        }
        let search = self.state.read(cx).search();
        if rows.is_empty() {
            match &search.phase {
                Phase::Idle => rows.push(
                    hint("Search every channel, archived ones too. Any form of a word matches.")
                        .into_any_element(),
                ),
                Phase::Ready => {
                    rows.push(hint("No message has all of these words.").into_any_element());
                }
                Phase::Loading => {}
                Phase::Failed(_) => {}
            }
        } else if search.more {
            rows.push(
                control::action("search-more", control::Tone::Outline, control::Size::Medium)
                    .mx(px(14.))
                    .my(px(8.))
                    .on_click(cx.listener(|view, _event, _window, cx| {
                        view.state.update(cx, |state, cx| state.search_older(cx));
                    }))
                    .child("Show more")
                    .into_any_element(),
            );
        }
        div()
            .id("search-results")
            .debug_selector(|| "search-results".to_string())
            .flex()
            .flex_col()
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(8.))
            .gap(px(2.))
            .children(rows)
    }
}

pub fn chat_header(state: &Entity<AppState>, cx: &gpui::App) -> impl IntoElement + use<> {
    let app = state.read(cx);
    let mut name = SharedString::default();
    for channel in app.channels() {
        if Some(channel.id) == app.selected() {
            name = SharedString::from(channel.name.clone());
        }
    }
    let opener = state.clone();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(46.))
        .px(px(16.))
        .gap(px(6.))
        .border_b_1()
        .border_color(theme::hairline())
        .child(icon(Glyph::Channel, px(14.), theme::text_label()))
        .child(
            div()
                .debug_selector(|| "search-channel".to_string())
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(
            button("search-open-channel")
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::accent())
                .on_click(move |_event, _window, cx| {
                    opener.update(cx, |state, cx| state.stay_in_channel(cx));
                })
                .child("Open channel"),
        )
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use tuclaw_core::model::MessageId;
    use tuclaw_core::v3::{AgentId, MockTransport, SurfaceId};

    use super::Phase;
    use crate::shell::{self, Shell};
    use crate::state::{Ahead, AppState, View};
    use crate::testing::{channel_named, loaded, long_world, play, seeded};

    fn searched<'a>(
        cx: &'a mut TestAppContext,
        state: &Entity<AppState>,
        query: &str,
    ) -> &'a mut VisualTestContext {
        cx.update(shell::bind_keys);
        let shown = state.clone();
        let (_shell, cx) = cx.add_window_view(|window, cx| Shell::new(shown, window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-k");
        cx.simulate_input(query);
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        cx
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("no {selector}"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn ids(state: &Entity<AppState>, cx: &mut VisualTestContext) -> Vec<i64> {
        state.read_with(cx, |state, _cx| {
            let mut ids = Vec::new();
            for message in state.messages() {
                let MessageId(raw) = message.id;
                ids.push(raw);
            }
            ids
        })
    }

    fn long(cx: &mut TestAppContext) -> (MockTransport, Entity<AppState>) {
        seeded(cx, long_world(400))
    }

    #[gpui::test]
    fn an_old_result_opens_the_messages_around_it(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        let cx = searched(cx, &state, "message 137");
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.search().phase, Phase::Ready);
            assert_eq!(state.search().total, 1);
        });
        click(cx, "search-result-137");
        let ids = ids(&state, cx);
        assert!(ids.contains(&137), "{ids:?}");
        assert!(!ids.contains(&400), "{ids:?}");
        assert!(cx.debug_bounds("feed-target").is_some());
        state.read_with(cx, |state, _cx| {
            assert!(state.is_detached());
            assert!(!state.following());
        });
    }

    #[gpui::test]
    fn reading_on_from_an_old_message_reaches_the_newest_without_a_gap(cx: &mut TestAppContext) {
        let (mock, state) = long(cx);
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        mock.agent_posts(SurfaceId(1), AgentId(1), "while you read");
        play(&mock, cx);
        assert!(
            !state.read_with(cx, |state, _cx| state.messages().iter().any(|message| {
                crate::message::source(&message.body) == "while you read"
            })),
            "a live message must not follow a gap"
        );
        for _ in 0..12 {
            state.update(cx, |state, cx| state.load_newer(cx));
            cx.run_until_parked();
        }
        let ids = ids(&state, cx);
        for pair in ids.windows(2) {
            assert!(pair[0] < pair[1], "{ids:?}");
        }
        for wanted in 137..=400 {
            assert!(ids.contains(&wanted), "{wanted} is missing");
        }
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.ahead(), Ahead::Newest);
            let last = state.messages().last().expect("messages");
            assert_eq!(crate::message::source(&last.body), "while you read");
        });
    }

    #[gpui::test]
    fn closing_the_search_returns_to_where_it_started(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        state.update(cx, |state, cx| state.open_channels(cx));
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert!(!state.is_searching());
            assert_eq!(state.view(), View::Channels);
            assert!(!state.is_detached());
            assert_eq!(state.target(), None);
        });
        assert!(ids(&state, cx).contains(&400));
    }

    #[gpui::test]
    fn the_results_are_still_there_after_opening_the_channel(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        click(cx, "search-open-channel");
        assert!(cx.debug_bounds("search-results").is_none());
        assert!(ids(&state, cx).contains(&137));
        cx.simulate_keystrokes("cmd-k");
        cx.run_until_parked();
        assert!(cx.debug_bounds("search-result-137").is_some());
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.search().chosen, Some(MessageId(137)));
        });
    }

    #[gpui::test]
    fn arrows_walk_the_results_and_more_are_loaded_on_demand(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        let cx = searched(cx, &state, "message");
        cx.simulate_keystrokes("down down up");
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.search().chosen, Some(MessageId(400)));
            assert_eq!(state.search().results.len(), 50);
            assert_eq!(state.search().total, 400);
        });
        state.update(cx, |state, cx| state.search_older(cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.search().results.len(), 100);
            assert_eq!(state.search().results[50].message, MessageId(350));
        });
    }

    #[gpui::test]
    fn the_chosen_result_stays_on_the_screen_while_arrows_move_it(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        let cx = searched(cx, &state, "message");
        for _ in 0..30 {
            cx.simulate_keystrokes("down");
        }
        cx.run_until_parked();
        let list = cx.debug_bounds("search-results").expect("results");
        let row = cx.debug_bounds("search-result-371").expect("the row");
        assert!(row.bottom() <= list.bottom(), "{row:?} is below {list:?}");
        assert!(row.top() >= list.top());
    }

    #[gpui::test]
    fn a_post_from_an_old_window_goes_to_the_end_of_the_channel(cx: &mut TestAppContext) {
        let (mock, state) = long(cx);
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        state.update(cx, |state, cx| {
            state.send("a new one".to_string(), cx).expect("sends");
        });
        play(&mock, cx);
        assert!(ids(&state, cx).contains(&400));
        state.read_with(cx, |state, _cx| {
            assert!(!state.is_detached());
            let mut copies = 0;
            for message in state.messages() {
                if crate::message::source(&message.body) == "a new one" {
                    copies += 1;
                }
            }
            assert_eq!(copies, 1);
        });
    }

    #[gpui::test]
    fn an_old_window_does_not_read_the_channel(cx: &mut TestAppContext) {
        let (mock, state) = long(cx);
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        mock.agent_posts(SurfaceId(1), AgentId(1), "unseen");
        play(&mock, cx);
        state.update(cx, |state, cx| state.read_to_newest(cx));
        cx.run_until_parked();
        let channel = channel_named(&state, cx, "General");
        state.read_with(cx, |state, _cx| {
            for candidate in state.channels() {
                if candidate.id == channel {
                    assert_eq!(candidate.unread, 1);
                }
            }
        });
    }

    #[gpui::test]
    fn a_failed_search_says_so_and_the_next_one_works(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        mock.fail_next_call();
        let cx = searched(cx, &state, "nas");
        state.read_with(cx, |state, _cx| {
            assert!(matches!(state.search().phase, Phase::Failed(_)));
        });
        cx.simulate_input(" ");
        state.update(cx, |state, cx| state.set_search("the".to_string(), cx));
        cx.executor().advance_clock(Duration::from_millis(250));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.search().phase, Phase::Ready);
        });
    }

    #[gpui::test]
    fn choosing_a_channel_closes_the_search(cx: &mut TestAppContext) {
        let (_mock, state) = long(cx);
        let channel = channel_named(&state, cx, "General");
        let cx = searched(cx, &state, "message 137");
        click(cx, "search-result-137");
        state.update(cx, |state, cx| state.select(channel, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("search-results").is_none());
        assert!(ids(&state, cx).contains(&400));
    }
}
