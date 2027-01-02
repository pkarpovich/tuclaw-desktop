use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, DragMoveEvent, Entity, ExternalPaths, FollowMode,
    FontWeight, IntoElement, KeyBinding, ListAlignment, ListOffset, ListScrollEvent, ListState,
    Pixels, Render, SharedString, Subscription, Task, Window, actions, canvas, div, list,
    prelude::*, px,
};
use time::{Date, OffsetDateTime};
use tuclaw_core::grouping::day_title;
use tuclaw_core::model::{
    Agent, AgentId, Author, Channel, ChannelId, ChannelKind, Message, MessageId, Weight,
};
use tuclaw_core::v3;

use crate::agent_settings::{Settings, Target};
use crate::automation::{FireRow, OnTask, Quiet, failed_card, quiet_divider, trigger_tag};
use crate::card;
use crate::chain::{self, Fold as ChainFold};
use crate::composer::Composer;
use crate::control::{AvatarSize, Face, avatar, button, row_button};
use crate::files::{self, OnOpen};
use crate::icon::{Glyph, icon};
use crate::invite;
use crate::link;
use crate::live::{LiveLook, OnStop, RunView, owner, run_card, run_view};
use crate::local;
use crate::message::{
    Actions, Fold, Look, OnChoose, OnPicture, OnPlay, OnToggle, Quote, Stripe, message_row,
};
use crate::people::People;
use crate::plain;
use crate::rail::{self, Kind, Mark, Shown as DayShown};
use crate::runlog::{self, Disclosure, OnDisclose};
use crate::settings_panel::face_of;
use crate::state::{Ahead, AppState, History, Landing, StateEvent};

const PREFETCH: usize = 3;
const CONTEXT: Pixels = px(120.);
const LAYOUT_PAUSE: std::time::Duration = std::time::Duration::from_millis(30);
const QUIET_GAP: time::Duration = time::Duration::hours(1);
const WATCH_TICK: std::time::Duration = std::time::Duration::from_millis(500);
const CHAIN_TICK: std::time::Duration = std::time::Duration::from_secs(5);
const QUOTE_LIMIT: usize = 80;
const QUESTIONS_HEIGHT: f32 = 300.;
const INDEX_GRACE: std::time::Duration = std::time::Duration::from_millis(300);
use crate::theme;

actions!(feed, [PreviousQuestion, NextQuestion]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("alt-cmd-up", PreviousQuestion, None),
        KeyBinding::new("alt-cmd-down", NextQuestion, None),
    ]);
}

pub struct Feed {
    state: Entity<AppState>,
    list: ListState,
    items: Rc<Vec<Item>>,
    composer: Entity<Composer>,
    placeholder: SharedString,
    focus: Focus,
    _observation: Subscription,
    _events: Subscription,
    _activation: Subscription,
    _watch: Task<()>,
    ended: Ended,
    _tick: Task<()>,
    dropping: Option<Vec<String>>,
    painted: Painted,
    shown: Option<ChannelId>,
    opening: Opening,
    _settle: Option<Task<()>>,
    hover_day: Option<Date>,
    over_column: bool,
    over_panel: bool,
    over_card: bool,
    index: Index,
    _collapse: Option<Task<()>>,
    day_all: Option<Date>,
}

enum Index {
    Collapsed,
    Expanded,
}

struct DayIndex {
    days: Vec<rail::Day>,
    in_view: Option<(Date, Date)>,
}

struct Track {
    entries: Vec<Mark>,
    times: Vec<OffsetDateTime>,
}

type Painted = Rc<RefCell<HashMap<MessageId, Bounds<Pixels>>>>;
type Ended = Rc<RefCell<HashSet<MessageId>>>;

enum Focus {
    Requested,
    Taken,
}

#[derive(PartialEq)]
enum Item {
    Separator(SharedString),
    Message(Box<Message>, Option<FireRow>),
    Unread(Fresh),
    Failed(FireRow),
    Quiet(Quiet),
    Run(RunView),
}

enum Opening {
    Awaiting,
    Opened,
}

struct Changes {
    splices: Vec<(Range<usize>, usize)>,
    remeasured: Vec<usize>,
}

enum Header {
    Channel {
        name: SharedString,
        group: Option<SharedString>,
        faces: Vec<(AgentId, Face)>,
    },
    Direct {
        face: Face,
        name: SharedString,
        role: SharedString,
    },
}

impl Feed {
    pub fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Feed {
        let observation = cx.observe_in(&state, window, |feed, _state, window, cx| {
            feed.refresh_placeholder(window, cx);
            cx.notify();
        });
        let events = cx.subscribe_in(
            &state,
            window,
            |feed, _state, event: &StateEvent, window, cx| match event {
                StateEvent::SelectionChanged => {
                    if feed.state.read(cx).selected() == feed.shown {
                        feed.resync(cx);
                    } else {
                        feed.open(cx);
                    }
                    feed.refresh_placeholder(window, cx);
                    if !feed.state.read(cx).is_searching() {
                        feed.focus = Focus::Requested;
                    }
                    cx.notify();
                }
                StateEvent::MessagesLoaded => {
                    match feed.opening {
                        Opening::Awaiting => {
                            feed.rebuild(cx);
                            feed.opening = Opening::Opened;
                            feed.land(cx);
                        }
                        Opening::Opened => feed.resync(cx),
                    }
                    feed.read_to_newest(cx);
                    feed.fill_window(cx);
                }
                StateEvent::MessageAppended => {
                    let before = feed.items.clone();
                    feed.resync(cx);
                    let follow =
                        feed.state.read(cx).following() || own_post_arrived(&before, &feed.items);
                    if follow {
                        feed.list.scroll_to_end();
                        feed.read_to_newest(cx);
                    }
                }
                StateEvent::RunsChanged => feed.resync(cx),
                StateEvent::FoldToggled => {
                    feed.list.remeasure();
                    cx.notify();
                }
                StateEvent::OlderLoaded => {
                    feed.resync(cx);
                    feed.fill_window(cx);
                }
                StateEvent::SendFailed(text) => {
                    let text = text.clone();
                    feed.composer
                        .update(cx, |composer, cx| composer.restore(text, window, cx));
                }
                StateEvent::Mention(mention) => {
                    let mention = mention.clone();
                    feed.composer
                        .update(cx, |composer, cx| composer.mention(mention, window, cx));
                }
                StateEvent::TasksLoaded => feed.resync(cx),
                StateEvent::ChannelsChanged => {}
                StateEvent::Alert(_) => {}
                StateEvent::ReplyStarted => {
                    let focus = feed.composer.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
                StateEvent::PictureOpened => {}
                StateEvent::Reveal(message) => {
                    if feed.state.read(cx).target() == Some(*message) {
                        feed.land(cx);
                    } else {
                        feed.reveal(*message);
                    }
                }
                StateEvent::WindowOpened => {
                    feed.open(cx);
                    feed.refresh_placeholder(window, cx);
                }
                StateEvent::PicturesLoaded => {
                    feed.list.remeasure();
                    cx.notify();
                }
                StateEvent::ChainsChanged => {
                    feed.list.remeasure();
                    cx.notify();
                }
                StateEvent::FilesFailed(returned) => {
                    let returned = returned.clone();
                    feed.composer.update(cx, |composer, cx| {
                        composer.restore_files(returned, window, cx)
                    });
                }
            },
        );
        let watcher = state.clone();
        let activation = cx.observe_window_activation(window, move |feed, window, cx| {
            let active = window.is_window_active();
            watcher.update(cx, |state, cx| state.set_window_active(active, cx));
            feed.ended.borrow_mut().clear();
        });
        let items = items(state.read(cx), local::now());
        let list = ListState::new(items.len(), ListAlignment::Bottom, px(320.));
        list.set_follow_mode(FollowMode::Tail);
        let pager = state.downgrade();
        let scrolled = cx.weak_entity();
        list.set_scroll_handler(move |event: &ListScrollEvent, _window, cx| {
            let following = event.is_following_tail;
            scrolled
                .update(cx, |feed, cx| feed.scrolled(following, cx))
                .ok();
            if near_bottom(event) {
                pager.update(cx, |state, cx| state.load_newer(cx)).ok();
            }
            if !near_top(event) {
                return;
            }
            pager
                .update(cx, |state, cx| match state.history() {
                    History::More => state.load_older(cx),
                    History::Unknown => {}
                    History::Loading => {}
                    History::Complete => {}
                })
                .ok();
        });
        let shown = state.read(cx).selected();
        let placeholder = placeholder(state.read(cx));
        let named = placeholder.clone();
        let sender = state.clone();
        let composer = cx.new(|cx| {
            Composer::new(
                named,
                Box::new(move |draft, cx| {
                    sender.update(cx, |state, cx| state.send_draft(draft, cx))
                }),
                window,
                cx,
            )
            .with_state(state.clone(), cx)
        });
        state.update(cx, |state, cx| state.read_to_newest(cx));
        let watch = cx.spawn(async move |feed, cx| {
            loop {
                cx.background_executor().timer(WATCH_TICK).await;
                let Ok(()) = feed.update(cx, |feed, cx| feed.watch(cx)) else {
                    return;
                };
            }
        });
        let tick = cx.spawn(async move |feed, cx| {
            loop {
                cx.background_executor().timer(CHAIN_TICK).await;
                let Ok(()) = feed.update(cx, |feed, cx| {
                    if feed.state.read(cx).has_open_chain() {
                        cx.notify();
                    }
                    if feed.state.read(cx).has_pin() {
                        feed.state.update(cx, |state, cx| state.age_pins(cx));
                    }
                }) else {
                    return;
                };
            }
        });
        Feed {
            state,
            list,
            items: Rc::new(items),
            composer,
            placeholder,
            focus: Focus::Requested,
            _observation: observation,
            _events: events,
            _activation: activation,
            _watch: watch,
            ended: Rc::new(RefCell::new(HashSet::new())),
            _tick: tick,
            dropping: None,
            painted: Rc::new(RefCell::new(HashMap::new())),
            shown,
            opening: Opening::Opened,
            _settle: None,
            hover_day: None,
            over_column: false,
            over_panel: false,
            over_card: false,
            index: Index::Collapsed,
            _collapse: None,
            day_all: None,
        }
    }

    fn fill_window(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).is_detached() {
            return;
        }
        let start = local::now() - rail::SPAN;
        let state = self.state.read(cx);
        let mut oldest = None;
        for message in state.messages() {
            oldest = Some(oldest.map_or(message.sent_at, |current: OffsetDateTime| {
                current.min(message.sent_at)
            }));
        }
        let Some(oldest) = oldest else {
            return;
        };
        if oldest < start {
            return;
        }
        match state.history() {
            History::More => self.state.update(cx, |state, cx| state.load_older(cx)),
            History::Unknown => {}
            History::Loading => {}
            History::Complete => {}
        }
    }

    fn jump_to(&mut self, item: usize, cx: &mut Context<Self>) {
        self.list.scroll_to(ListOffset {
            item_ix: item,
            offset_in_item: px(0.),
        });
        self.state
            .update(cx, |state, _cx| state.set_following(false));
        cx.notify();
    }

    fn previous_question(
        &mut self,
        _action: &PreviousQuestion,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let top = self.list.logical_scroll_top().item_ix;
        let mut found = None;
        for (index, item) in self.items.iter().enumerate() {
            if index >= top {
                break;
            }
            if is_mine(item) {
                found = Some(index);
            }
        }
        if let Some(index) = found {
            self.jump_to(index, cx);
        }
    }

    fn next_question(
        &mut self,
        _action: &NextQuestion,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let top = self.list.logical_scroll_top().item_ix;
        for (index, item) in self.items.iter().enumerate() {
            if index > top && is_mine(item) {
                self.jump_to(index, cx);
                return;
            }
        }
    }

    fn days_in_view(&self, times: &[OffsetDateTime]) -> Option<(Date, Date)> {
        let top = self.list.logical_scroll_top().item_ix;
        let viewport = self.list.viewport_bounds();
        let mut bottom = top;
        for index in top..self.items.len() {
            let Some(bounds) = self.list.bounds_for_item(index) else {
                break;
            };
            if bounds.top() >= viewport.bottom() {
                break;
            }
            bottom = index;
        }
        let top_at = times.get(top)?;
        let bottom_at = times.get(bottom)?;
        Some((
            local::local(*top_at).date(),
            local::local(*bottom_at).date(),
        ))
    }

    fn expanded(&self) -> bool {
        match self.index {
            Index::Collapsed => false,
            Index::Expanded => true,
        }
    }

    fn pointer_over_index(&self) -> bool {
        self.over_column || self.over_panel || self.over_card
    }

    fn index_hovered(&mut self, cx: &mut Context<Self>) {
        if self.pointer_over_index() {
            self._collapse = None;
            self.index = Index::Expanded;
            cx.notify();
            return;
        }
        self._collapse = Some(cx.spawn(async move |feed, cx| {
            cx.background_executor().timer(INDEX_GRACE).await;
            feed.update(cx, |feed, cx| {
                if feed.pointer_over_index() {
                    return;
                }
                feed.index = Index::Collapsed;
                cx.notify();
            })
            .ok();
        }));
    }

    fn day_card(
        &self,
        day: &rail::Day,
        index: usize,
        count: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let date = day.date;
        let listed = if self.day_all == Some(date) {
            rail::Listed::All
        } else {
            rail::Listed::First
        };
        let (questions, more) = rail::shown_questions(day, listed);
        let mut rows = div()
            .id("feed-day-questions")
            .max_h(px(QUESTIONS_HEIGHT))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(1.));
        if day.questions.is_empty() {
            rows = rows.child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_muted())
                    .child(SharedString::new_static("No questions from you")),
            );
        }
        for question in questions {
            let item = question.item;
            rows = rows.child(
                row_button(SharedString::from(format!("feed-day-question-{item}")))
                    .w_full()
                    .gap(px(8.))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .hover(|style| style.bg(theme::sunken()))
                    .on_click(cx.listener(move |feed, _event, _window, cx| {
                        feed.jump_to(item, cx);
                    }))
                    .child(
                        div()
                            .flex_none()
                            .w(px(58.))
                            .text_size(px(11.5))
                            .text_color(theme::text_label())
                            .child(SharedString::from(local::clock(question.at))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .truncate()
                            .text_size(px(12.5))
                            .text_color(theme::text_primary())
                            .child(question.text.clone()),
                    ),
            );
        }
        if more > 0 {
            rows = rows.child(
                row_button("feed-day-more")
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(6.))
                    .hover(|style| style.bg(theme::sunken()))
                    .text_size(px(11.5))
                    .text_color(theme::accent())
                    .on_click(cx.listener(move |feed, _event, _window, cx| {
                        feed.day_all = Some(date);
                        cx.notify();
                    }))
                    .child(SharedString::from(format!("+{more} more"))),
            );
        }
        let card = div()
            .w(px(340.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(12.))
            .rounded(px(10.))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::border())
            .shadow_md()
            .child(rail::card_header(day))
            .child(rows);
        let card = div()
            .id("feed-day-card")
            .debug_selector(|| "feed-day-card".to_string())
            .absolute()
            .right(px(rail::PANEL))
            .pr(px(14.))
            .on_hover(cx.listener(|feed, hovered: &bool, _window, cx| {
                feed.over_card = *hovered;
                feed.index_hovered(cx);
            }))
            .on_scroll(|_event, _window, cx| cx.stop_propagation())
            .child(card);
        let row = index as f32 / count as f32;
        if index * 2 < count {
            card.top(gpui::relative(row)).into_any_element()
        } else {
            let below = (count - index - 1) as f32 / count as f32;
            card.bottom(gpui::relative(below)).into_any_element()
        }
    }

    fn days(&self, cx: &Context<Self>) -> Option<DayIndex> {
        let now = local::now();
        let today = local::local(now).date();
        let track = track(self.state.read(cx), &self.items, now);
        let days = rail::days(&track.entries, today);
        let mut empty = true;
        for day in &days {
            if day.messages + day.automations > 0 {
                empty = false;
            }
        }
        if empty {
            return None;
        }
        let in_view = self.days_in_view(&track.times);
        Some(DayIndex { days, in_view })
    }

    fn rail(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let DayIndex { days, in_view } = self.days(cx)?;
        let most = rail::busiest(&days);
        let mut column = div()
            .id("feed-days")
            .debug_selector(|| "feed-days".to_string())
            .flex()
            .flex_col()
            .w(px(rail::COMPACT))
            .mr(px(8.))
            .py(px(12.))
            .on_hover(cx.listener(|feed, hovered: &bool, _window, cx| {
                feed.over_column = *hovered;
                feed.index_hovered(cx);
            }));
        for day in &days {
            column = column.child(rail::dot(day, most, shown_in(day.date, in_view)));
        }
        Some(column)
    }

    fn day_panel(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        if !self.expanded() {
            return Vec::new();
        }
        let Some(DayIndex { days, in_view }) = self.days(cx) else {
            return Vec::new();
        };
        let today = local::today();
        let most_hour = rail::busiest_hour(&days);
        let count = days.len();
        let mut panel = div()
            .id("feed-day-panel")
            .debug_selector(|| "feed-day-panel".to_string())
            .absolute()
            .right(px(6.))
            .top(px(4.))
            .bottom(px(4.))
            .w(px(rail::PANEL))
            .flex()
            .flex_col()
            .px(px(6.))
            .py(px(8.))
            .rounded(px(12.))
            .bg(theme::raised())
            .border_1()
            .border_color(theme::border())
            .shadow_md()
            .on_hover(cx.listener(|feed, hovered: &bool, _window, cx| {
                feed.over_panel = *hovered;
                feed.index_hovered(cx);
            }));
        let mut card = None;
        for (index, day) in days.iter().enumerate() {
            let date = day.date;
            let hovered = self.hover_day == Some(date);
            let mut face = button(SharedString::from(format!("feed-day-{index}")))
                .size_full()
                .rounded(px(8.))
                .child(rail::row_face(
                    day,
                    today,
                    shown_in(date, in_view),
                    most_hour,
                ));
            if hovered {
                face = face.bg(theme::sunken());
            }
            if let Some(first) = day.first {
                face = face.on_click(cx.listener(move |feed, _event, _window, cx| {
                    feed.jump_to(first, cx);
                }));
            }
            panel = panel.child(
                div()
                    .id(SharedString::from(format!("feed-day-row-{index}")))
                    .debug_selector(move || format!("feed-day-row-{index}"))
                    .flex_1()
                    .min_h(px(0.))
                    .on_hover(cx.listener(move |feed, hovered: &bool, _window, cx| {
                        if *hovered && feed.hover_day != Some(date) {
                            feed.hover_day = Some(date);
                            feed.day_all = None;
                            cx.notify();
                        }
                    }))
                    .child(face),
            );
            if hovered && day.messages + day.automations > 0 {
                card = Some(self.day_card(day, index, count, cx));
            }
        }
        let mut layers = vec![panel.into_any_element()];
        if let Some(card) = card {
            layers.push(card);
        }
        layers
    }

    fn position(&self, target: MessageId) -> Option<usize> {
        for (index, item) in self.items.iter().enumerate() {
            if let Item::Message(message, _trigger) = item
                && message.id == target
            {
                return Some(index);
            }
        }
        None
    }

    fn land(&mut self, cx: &mut Context<Self>) {
        let target = self.state.read(cx).target();
        let found = target.and_then(|target| Some((target, self.position(target)?)));
        match found {
            Some((target, index)) => {
                self.jump_to(index, cx);
                self._settle = Some(cx.spawn(async move |feed, cx| {
                    cx.background_executor().timer(LAYOUT_PAUSE).await;
                    feed.update(cx, |feed, cx| {
                        feed.show_context(target);
                        cx.notify();
                    })
                    .ok();
                }));
            }
            None => match self.state.read(cx).landing() {
                Landing::Unread => self.open_at_unread(cx),
                Landing::End => self.list.scroll_to_end(),
            },
        }
    }

    fn show_context(&mut self, target: MessageId) {
        let bounds = self
            .position(target)
            .and_then(|index| self.list.bounds_for_item(index));
        let Some(bounds) = bounds else {
            return;
        };
        let above = bounds.top() - self.list.viewport_bounds().top();
        if above < CONTEXT {
            self.list.scroll_by(above - CONTEXT);
        }
    }

    fn reveal(&mut self, target: MessageId) {
        if let Some(index) = self.position(target) {
            self.list.scroll_to_reveal_item(index);
        }
    }

    fn scrolled(&mut self, following: bool, cx: &mut Context<Self>) {
        let was = self.state.read(cx).following();
        self.state
            .update(cx, |state, _cx| state.set_following(following));
        if following && !was {
            self.read_to_newest(cx);
        }
        cx.notify();
    }

    fn open_at_unread(&mut self, cx: &mut Context<Self>) {
        let mut divider = None;
        for (index, item) in self.items.iter().enumerate() {
            if let Item::Unread(_) = item {
                divider = Some(index);
                break;
            }
        }
        let Some(divider) = divider else {
            self.list.scroll_to_end();
            return;
        };
        self.list.scroll_to(ListOffset {
            item_ix: divider,
            offset_in_item: px(0.),
        });
        self.state
            .update(cx, |state, _cx| state.set_following(false));
    }

    fn end_in_view(&self) -> bool {
        let Some(last) = self.items.len().checked_sub(1) else {
            return false;
        };
        let Some(bounds) = self.list.bounds_for_item(last) else {
            return false;
        };
        bounds.bottom() <= self.list.viewport_bounds().bottom() + px(1.)
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        if self.state.read(cx).is_detached() {
            if self.end_in_view() {
                self.state.update(cx, |state, cx| state.load_newer(cx));
            }
        } else if !self.state.read(cx).following() && self.end_in_view() {
            self.list.set_follow_mode(FollowMode::Tail);
            self.scrolled(true, cx);
        }
        let ended = std::mem::take(&mut *self.ended.borrow_mut());
        if !self.state.read(cx).attentive() {
            return;
        }
        let viewport = self.list.viewport_bounds();
        let mut seen = Vec::new();
        {
            let state = self.state.read(cx);
            for item in self.items.iter() {
                let Item::Message(message, _trigger) = item else {
                    continue;
                };
                if !state.is_fresh(message) {
                    continue;
                }
                let on_screen = self
                    .painted
                    .borrow()
                    .get(&message.id)
                    .is_some_and(|bounds| end_on_screen(*bounds, viewport));
                if on_screen || ended.contains(&message.id) {
                    seen.push(message.id);
                }
            }
        }
        self.state.update(cx, |state, cx| state.mark_seen(seen, cx));
    }

    fn pill(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let state = self.state.read(cx);
        if state.following() {
            return None;
        }
        if state.is_detached() {
            return Some(self.pill_button("Jump to newest".to_string(), theme::text_primary()));
        }
        let mut reply: Option<&Message> = None;
        let mut posts = 0;
        for item in self.items.iter() {
            let Item::Message(message, _trigger) = item else {
                continue;
            };
            if !state.is_fresh(message) {
                continue;
            }
            match message.weight {
                Weight::Reply => reply = Some(message),
                Weight::Activity => posts += 1,
                Weight::Mine => {}
            }
        }
        let (text, tone) = match reply {
            Some(message) => {
                let name = match message.author {
                    tuclaw_core::model::Author::Agent(agent) => state
                        .people()
                        .agent(agent)
                        .map(|agent| agent.name.clone())
                        .unwrap_or_else(|| "An agent".to_string()),
                    tuclaw_core::model::Author::User => "You".to_string(),
                    tuclaw_core::model::Author::System => "tuclaw".to_string(),
                };
                (
                    format!("{name} replied · {}", local::clock(message.sent_at)),
                    theme::text_primary(),
                )
            }
            None if posts == 1 => ("1 new post".to_string(), theme::text_muted()),
            None if posts > 1 => (format!("{posts} new posts"), theme::text_muted()),
            None => return None,
        };
        Some(self.pill_button(text, tone))
    }

    fn pill_button(&self, text: String, tone: gpui::Hsla) -> impl IntoElement + use<> {
        let list = self.list.clone();
        let reader = self.state.clone();
        div()
            .absolute()
            .bottom(px(12.))
            .left(px(0.))
            .right(px(0.))
            .flex()
            .justify_center()
            .child(
                crate::control::button("feed-new-pill")
                    .gap(px(6.))
                    .px(px(12.))
                    .h(px(28.))
                    .rounded_full()
                    .bg(tone)
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::window())
                    .on_click(move |_event, _window, cx| {
                        list.scroll_to_end();
                        reader.update(cx, |state, cx| state.read_to_end(cx));
                    })
                    .child(SharedString::from(text))
                    .child(icon(Glyph::Down, px(12.), theme::window())),
            )
    }

    fn refresh_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let placeholder = placeholder(self.state.read(cx));
        if self.placeholder == placeholder {
            return;
        }
        self.placeholder = placeholder.clone();
        self.composer.update(cx, |composer, cx| {
            composer.set_placeholder(placeholder, window, cx)
        });
    }

    fn read_to_newest(&mut self, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| state.read_to_newest(cx));
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        self.shown = self.state.read(cx).selected();
        self.opening = Opening::Awaiting;
        self._settle = None;
        self.list
            .set_follow_mode(if self.state.read(cx).is_detached() {
                FollowMode::Normal
            } else {
                FollowMode::Tail
            });
        self.rebuild(cx);
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let items = items(self.state.read(cx), local::now());
        self.list.reset(items.len());
        self.items = Rc::new(items);
        cx.notify();
    }

    fn resync(&mut self, cx: &mut Context<Self>) {
        let items = items(self.state.read(cx), local::now());
        let Changes {
            splices,
            remeasured,
        } = changes(&self.items, &items);
        self.items = Rc::new(items);
        for (range, count) in splices.into_iter().rev() {
            self.list.splice(range, count);
        }
        for index in remeasured {
            self.list.remeasure_items(index..index + 1);
        }
        cx.notify();
    }

    fn body(&self, cx: &Context<Self>) -> AnyElement {
        if self.items.is_empty() {
            return empty_state().into_any_element();
        }
        let items = self.items.clone();
        let state = self.state.clone();
        self.painted.borrow_mut().clear();
        let painted = self.painted.clone();
        let ended = self.ended.clone();
        let viewport = self.list.clone();
        let folder = self.state.clone();
        let on_toggle: OnToggle = Rc::new(move |message, _window, cx| {
            folder.update(cx, |state, cx| state.toggle_thinking(message, cx));
        });
        let player = self.state.clone();
        let on_play: OnPlay = Rc::new(move |message, _window, cx| {
            player.update(cx, |state, cx| state.toggle_voice(message, cx));
        });
        let discloser = self.state.clone();
        let on_disclose: OnDisclose = Rc::new(move |disclosure, _window, cx| {
            discloser.update(cx, |state, cx| state.toggle(disclosure, cx));
        });
        let viewer = self.state.clone();
        let on_picture: OnPicture = Rc::new(move |viewed, _window, cx| {
            viewer.update(cx, |state, cx| state.view_picture(viewed, cx));
        });
        let chooser = self.state.clone();
        let on_choose: OnChoose = Rc::new(move |message, option, _window, cx| {
            chooser.update(cx, |state, cx| state.choose_reply(message, option, cx));
        });
        let replier = self.state.clone();
        let on_reply: OnToggle = Rc::new(move |message, _window, cx| {
            replier.update(cx, |state, cx| state.start_reply(message, cx));
        });
        let jumper = cx.entity().downgrade();
        let on_jump: OnToggle = Rc::new(move |message, _window, cx| {
            jumper.update(cx, |feed, _cx| feed.reveal(message)).ok();
        });
        let actions = Actions {
            on_toggle,
            on_play,
            on_disclose,
            on_picture,
            on_choose,
            on_reply,
            on_jump,
            card: card::actions(&self.state),
        };
        let file_opener = self.state.clone();
        let on_open: OnOpen = Rc::new(move |attached, _window, cx| {
            file_opener.update(cx, |state, cx| state.open_attachment(attached, cx));
        });
        let stopper = self.state.clone();
        let on_stop: OnStop = Rc::new(move |run, _window, cx| {
            stopper.update(cx, |state, cx| state.interrupt(run, cx));
        });
        let opener = self.state.clone();
        let on_task: OnTask = Rc::new(move |task, _window, cx| {
            let task = task.clone();
            opener.update(cx, |state, cx| state.open_task(task, cx));
        });
        list(self.list.clone(), move |index, _window, cx| {
            let Some(item) = items.get(index) else {
                return div().into_any_element();
            };
            match item {
                Item::Separator(title) => day_separator(title.clone()).into_any_element(),
                Item::Unread(fresh) => unread_divider(*fresh).into_any_element(),
                Item::Failed(row) => failed_card(row, on_task.clone()).into_any_element(),
                Item::Quiet(quiet) => quiet_divider(quiet).into_any_element(),
                Item::Message(message, trigger) => {
                    let state = state.read(cx);
                    let fold = if state.is_expanded(message.id) {
                        Fold::Expanded
                    } else {
                        Fold::Collapsed
                    };
                    let waveform = match &message.voice {
                        Some(voice) => state.waveform(voice.recording),
                        None => None,
                    };
                    let run = match &message.run {
                        Some(run) => {
                            let answer =
                                crate::rich::split_thinking(&crate::message::source(&message.body))
                                    .answer;
                            runlog::pane(
                                runlog::PaneInput {
                                    message: message.id,
                                    run,
                                    answer: &answer,
                                    log: state.run_log(&run.id),
                                },
                                &|disclosure, by_default| state.is_open(disclosure, by_default),
                            )
                        }
                        None => None,
                    };
                    let chain = state.chain_under(message.id).map(|chain| {
                        let fold = if state.is_open(Disclosure::Chain(chain.key), false) {
                            ChainFold::Open
                        } else {
                            ChainFold::Closed
                        };
                        chain::render(
                            &chain,
                            fold,
                            &state.people(),
                            local::now(),
                            actions.on_disclose.clone(),
                        )
                        .into_any_element()
                    });
                    let files = if message.attachments.is_empty() {
                        None
                    } else {
                        Some(
                            files::block(
                                message.id,
                                &message.attachments,
                                state.files(),
                                on_open.clone(),
                            )
                            .into_any_element(),
                        )
                    };
                    let look = Look {
                        files,
                        chain,
                        stripe: stripe_of(state, message),
                        quote: quote_of(state, message),
                        fold,
                        player: state.player(message.id),
                        waveform,
                        run,
                        trigger: trigger
                            .as_ref()
                            .map(|row| trigger_tag(row, on_task.clone()).into_any_element()),
                    };
                    let id = message.id;
                    let painted = painted.clone();
                    let ended = ended.clone();
                    let viewport = viewport.clone();
                    let mut row = div().relative();
                    if state.target() == Some(id) {
                        row = row
                            .debug_selector(|| "feed-target".to_string())
                            .bg(theme::accent_wash());
                    }
                    row.child(message_row(
                        message,
                        &state.people(),
                        look,
                        &actions,
                        state.pictures(),
                    ))
                    .child(
                        canvas(
                            |_bounds, _window, _cx| {},
                            move |bounds, _state, _window, _cx| {
                                painted.borrow_mut().insert(id, bounds);
                                if end_on_screen(bounds, viewport.viewport_bounds()) {
                                    ended.borrow_mut().insert(id);
                                }
                            },
                        )
                        .absolute()
                        .top_0()
                        .left_0()
                        .size_full(),
                    )
                    .into_any_element()
                }
                Item::Run(run) => {
                    let state = state.read(cx);
                    let rows =
                        runlog::views(owner(run), run.steps.clone(), &|disclosure, by_default| {
                            state.is_open(disclosure, by_default)
                        });
                    let look = LiveLook {
                        rows,
                        on_stop: on_stop.clone(),
                        on_disclose: actions.on_disclose.clone(),
                    };
                    run_card(run, &state.people(), look).into_any_element()
                }
            }
        })
        .flex_1()
        .min_h(px(0.))
        .into_any_element()
    }
}

impl Render for Feed {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !cx.has_active_drag() {
            self.dropping = None;
        }
        match self.focus {
            Focus::Requested if self.state.read(cx).is_searching() => self.focus = Focus::Taken,
            Focus::Requested => {
                let focus = self.composer.read(cx).focus_handle(cx);
                focus.focus(window, cx);
                self.focus = Focus::Taken;
            }
            Focus::Taken => {}
        }
        div()
            .flex()
            .flex_col()
            .size_full()
            .min_h(px(0.))
            .on_drag_move(
                cx.listener(|feed, event: &DragMoveEvent<ExternalPaths>, _window, cx| {
                    let names = files::drop_names(event.drag(cx).paths());
                    if feed.dropping.as_ref() != Some(&names) {
                        feed.dropping = Some(names);
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(|feed, paths: &ExternalPaths, _window, cx| {
                feed.dropping = None;
                let paths = paths.paths().to_vec();
                feed.composer
                    .update(cx, |composer, cx| composer.add_paths(paths, cx));
            }))
            .on_action(cx.listener(Self::previous_question))
            .on_action(cx.listener(Self::next_question))
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .min_h(px(0.))
                            .child(self.body(cx)),
                    )
                    .children(self.rail(cx))
                    .children(self.pill(cx))
                    .children(self.day_panel(cx))
                    .children(self.dropping.as_deref().map(files::drop_overlay)),
            )
            .child(self.composer.clone())
    }
}

fn is_mine(item: &Item) -> bool {
    let Item::Message(message, _trigger) = item else {
        return false;
    };
    match message.author {
        Author::User => true,
        Author::Agent(_) => false,
        Author::System => false,
    }
}

fn shown_in(date: Date, in_view: Option<(Date, Date)>) -> DayShown {
    if let Some((from, to)) = in_view
        && date >= from
        && date <= to
    {
        return DayShown::InView;
    }
    DayShown::Away
}

fn track(state: &AppState, items: &[Item], now: OffsetDateTime) -> Track {
    let mut known = Vec::with_capacity(items.len());
    for item in items {
        let at = match item {
            Item::Message(message, _trigger) => Some(message.sent_at),
            Item::Failed(row) => Some(row.at),
            Item::Run(_) => Some(now),
            Item::Separator(_) => None,
            Item::Unread(_) => None,
            Item::Quiet(_) => None,
        };
        known.push(at);
    }
    let mut times = vec![now; items.len()];
    let mut next = now;
    for index in (0..items.len()).rev() {
        if let Some(at) = known[index] {
            next = at;
        }
        times[index] = next;
    }
    let mut entries = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let at = times[index];
        match item {
            Item::Separator(_) => {}
            Item::Unread(_) => {}
            Item::Run(_) => {}
            Item::Failed(_) => entries.push(Mark {
                item: index,
                at,
                kind: Kind::Automation,
                text: SharedString::default(),
                fresh: false,
            }),
            Item::Quiet(_) => entries.push(Mark {
                item: index,
                at,
                kind: Kind::Automation,
                text: SharedString::default(),
                fresh: false,
            }),
            Item::Message(message, trigger) => {
                if trigger.is_some() {
                    entries.push(Mark {
                        item: index,
                        at,
                        kind: Kind::Automation,
                        text: SharedString::default(),
                        fresh: false,
                    });
                }
                let (kind, text) = match message.author {
                    Author::User => (
                        Kind::Mine,
                        SharedString::from(plain::plain_text(&crate::message::source(
                            &message.body,
                        ))),
                    ),
                    Author::Agent(_) => (Kind::Agent, SharedString::default()),
                    Author::System => (Kind::Agent, SharedString::default()),
                };
                entries.push(Mark {
                    item: index,
                    at,
                    kind,
                    text,
                    fresh: state.is_fresh(message),
                });
            }
        }
    }
    Track { entries, times }
}

fn items(state: &AppState, now: OffsetDateTime) -> Vec<Item> {
    let today = local::local(now).date();
    let mut triggers: HashMap<MessageId, FireRow> = HashMap::new();
    let mut entries = Vec::new();
    let until = match state.ahead() {
        Ahead::Newest => None,
        Ahead::More => Some(newest_loaded(state)),
        Ahead::Loading => Some(newest_loaded(state)),
    };
    for mark in state.fires() {
        let Some(at) = mark.at else {
            continue;
        };
        if until.is_some_and(|until| Some(at) > until) {
            continue;
        }
        let row = FireRow::new(mark, at, state.tasks());
        let answer = match mark.outcome {
            v3::Outcome::Ran => mark.message_id.map(|v3::MessageId(id)| MessageId(id)),
            v3::Outcome::Silent => None,
            v3::Outcome::Skipped => None,
            v3::Outcome::Failed => None,
            v3::Outcome::Unknown => None,
        };
        if let Some(answer) = answer.filter(|answer| has_message(state, *answer)) {
            triggers.insert(answer, row);
            continue;
        }
        let entry = match mark.outcome {
            v3::Outcome::Failed => Entry::Item(at, Box::new(Item::Failed(row))),
            v3::Outcome::Ran => Entry::Check(at, mark.outcome),
            v3::Outcome::Silent => Entry::Check(at, mark.outcome),
            v3::Outcome::Skipped => Entry::Check(at, mark.outcome),
            v3::Outcome::Unknown => Entry::Check(at, mark.outcome),
        };
        entries.push(entry);
    }
    for message in state.messages() {
        let trigger = triggers.remove(&message.id);
        entries.push(Entry::Item(
            message.sent_at,
            Box::new(Item::Message(Box::new(message.clone()), trigger)),
        ));
    }
    let mut live = Vec::new();
    for run in state.live_runs() {
        if until.is_some() {
            break;
        }
        match (run.state.is_finished(), run.started_at) {
            (true, Some(started)) => {
                entries.push(Entry::Item(started, Box::new(Item::Run(run_view(run)))));
            }
            (true, None) => live.push(run),
            (false, _) => live.push(run),
        }
    }
    entries.sort_by_key(Entry::at);
    let timeline = fold_quiet(entries, now);
    let mut items: Vec<Item> = Vec::new();
    let mut day = None;
    let mut divider = state.divider();
    let fresh = fresh_since(state);
    for (at, item) in timeline {
        if let (Some(cursor), Item::Message(message, _trigger)) = (divider, &item)
            && message.id > cursor
            && message.id > MessageId(0)
        {
            divider = None;
            items.push(Item::Unread(fresh));
        }
        let date = local::local(at).date();
        if day != Some(date) {
            day = Some(date);
            items.push(Item::Separator(SharedString::from(day_title(date, today))));
        }
        items.push(item);
    }
    for run in live {
        items.push(Item::Run(run_view(run)));
    }
    items
}

enum Entry {
    Item(OffsetDateTime, Box<Item>),
    Check(OffsetDateTime, v3::Outcome),
}

impl Entry {
    fn at(&self) -> OffsetDateTime {
        match self {
            Entry::Item(at, _item) => *at,
            Entry::Check(at, _outcome) => *at,
        }
    }
}

fn fold_quiet(entries: Vec<Entry>, now: OffsetDateTime) -> Vec<(OffsetDateTime, Item)> {
    let mut timeline = Vec::new();
    let mut since: Option<OffsetDateTime> = None;
    let mut pending: Option<Quiet> = None;
    for entry in entries {
        match entry {
            Entry::Check(at, outcome) => match &mut pending {
                Some(quiet) => quiet.add(at, outcome),
                None => pending = Some(Quiet::new(at, outcome)),
            },
            Entry::Item(at, item) => {
                if let Some(quiet) = pending.take()
                    && at - since.unwrap_or(quiet.first) >= QUIET_GAP
                {
                    timeline.push((quiet.first, Item::Quiet(quiet)));
                }
                since = Some(at);
                timeline.push((at, *item));
            }
        }
    }
    if let Some(quiet) = pending
        && now - since.unwrap_or(quiet.first) >= QUIET_GAP
    {
        timeline.push((quiet.first, Item::Quiet(quiet)));
    }
    timeline
}

fn end_on_screen(bounds: Bounds<Pixels>, viewport: Bounds<Pixels>) -> bool {
    bounds.bottom() > viewport.top() && bounds.bottom() <= viewport.bottom()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Fresh {
    replies: usize,
    posts: usize,
}

fn fresh_since(state: &AppState) -> Fresh {
    let mut fresh = Fresh::default();
    if state.is_detached() {
        return fresh;
    }
    let Some(cursor) = state.divider() else {
        return fresh;
    };
    for message in state.messages() {
        if message.id <= cursor {
            continue;
        }
        match message.weight {
            Weight::Reply => fresh.replies += 1,
            Weight::Activity => fresh.posts += 1,
            Weight::Mine => {}
        }
    }
    fresh
}

fn fresh_text(fresh: Fresh) -> String {
    let mut parts = Vec::new();
    match fresh.replies {
        0 => {}
        1 => parts.push("1 reply".to_string()),
        replies => parts.push(format!("{replies} replies")),
    }
    match fresh.posts {
        0 => {}
        1 => parts.push("1 post".to_string()),
        posts => parts.push(format!("{posts} posts")),
    }
    if parts.is_empty() {
        return "New".to_string();
    }
    format!("New · {}", parts.join(", "))
}

fn quote_of(state: &AppState, message: &Message) -> Option<Quote> {
    let target = message.reply_to?;
    let mut previous = None;
    let mut quoted = None;
    for candidate in state.messages() {
        if candidate.id == message.id {
            break;
        }
        previous = Some(candidate.id);
        if candidate.id == target {
            quoted = Some(candidate);
        }
    }
    if previous == Some(target) {
        return None;
    }
    let Some(quoted) = quoted else {
        return Some(Quote {
            target,
            author: SharedString::from("An earlier message"),
            text: String::new(),
        });
    };
    let writer = crate::message::writer(quoted.author, &state.people());
    Some(Quote {
        target,
        author: writer.name,
        text: clip_quote(&plain::plain_text(&crate::message::source(&quoted.body))),
    })
}

fn clip_quote(text: &str) -> String {
    if text.chars().count() <= QUOTE_LIMIT {
        return text.to_string();
    }
    let mut clipped: String = text.chars().take(QUOTE_LIMIT).collect();
    clipped.push('…');
    clipped
}

fn stripe_of(state: &AppState, message: &Message) -> Stripe {
    if !state.is_fresh(message) {
        return Stripe::None;
    }
    match message.weight {
        Weight::Reply => Stripe::Reply,
        Weight::Activity => Stripe::Activity,
        Weight::Mine => Stripe::None,
    }
}

fn has_message(state: &AppState, id: MessageId) -> bool {
    let mut found = false;
    for message in state.messages() {
        if message.id == id {
            found = true;
            break;
        }
    }
    found
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Key {
    Separator(SharedString),
    Unread,
    Message(tuclaw_core::model::MessageId),
    Failed(tuclaw_core::v3::TaskId, i64),
    Quiet(i64),
    Run(Option<tuclaw_core::v3::RunId>),
}

fn key(item: &Item) -> Key {
    match item {
        Item::Separator(title) => Key::Separator(title.clone()),
        Item::Unread(_) => Key::Unread,
        Item::Message(message, _trigger) => Key::Message(message.id),
        Item::Failed(row) => Key::Failed(row.task.clone(), row.at.unix_timestamp()),
        Item::Quiet(quiet) => Key::Quiet(quiet.first.unix_timestamp()),
        Item::Run(run) => Key::Run(run.id.clone()),
    }
}

fn newest_loaded(state: &AppState) -> Option<OffsetDateTime> {
    state.messages().last().map(|message| message.sent_at)
}

fn near_bottom(event: &ListScrollEvent) -> bool {
    event.is_scrolled && event.visible_range.end + PREFETCH >= event.count
}

fn near_top(event: &ListScrollEvent) -> bool {
    event.is_scrolled && event.visible_range.start <= PREFETCH
}

fn newest_message(items: &[Item]) -> Option<&Message> {
    for item in items.iter().rev() {
        if let Item::Message(message, _trigger) = item {
            return Some(message);
        }
    }
    None
}

fn own_post_arrived(old: &[Item], new: &[Item]) -> bool {
    let Some(newest) = newest_message(new) else {
        return false;
    };
    if newest.weight != Weight::Mine {
        return false;
    }
    match newest_message(old) {
        Some(before) => before.id != newest.id,
        None => true,
    }
}

fn changes(old: &[Item], new: &[Item]) -> Changes {
    let mut old_keys = HashSet::new();
    for item in old {
        old_keys.insert(key(item));
    }
    let mut new_keys = HashSet::new();
    for item in new {
        new_keys.insert(key(item));
    }
    let mut splices = Vec::new();
    let mut remeasured = Vec::new();
    let mut at_old = 0;
    let mut at_new = 0;
    while at_old < old.len() || at_new < new.len() {
        if at_old < old.len() && at_new < new.len() && key(&old[at_old]) == key(&new[at_new]) {
            if old[at_old] != new[at_new] {
                remeasured.push(at_new);
            }
            at_old += 1;
            at_new += 1;
            continue;
        }
        let from_old = at_old;
        let from_new = at_new;
        loop {
            let old_left = at_old < old.len();
            let new_left = at_new < new.len();
            if old_left && new_left && key(&old[at_old]) == key(&new[at_new]) {
                break;
            }
            if old_left && !new_keys.contains(&key(&old[at_old])) {
                at_old += 1;
            } else if new_left && !old_keys.contains(&key(&new[at_new])) {
                at_new += 1;
            } else if old_left {
                at_old += 1;
            } else if new_left {
                at_new += 1;
            } else {
                break;
            }
        }
        splices.push((from_old..at_old, at_new - from_new));
    }
    Changes {
        splices,
        remeasured,
    }
}

fn header(state: &AppState) -> Header {
    let Some(selected) = state.selected() else {
        return Header::Channel {
            name: SharedString::new_static(""),
            group: None,
            faces: Vec::new(),
        };
    };
    let mut found = None;
    for channel in state.channels() {
        if channel.id == selected {
            found = Some(channel);
            break;
        }
    }
    let Some(Channel {
        id: _,
        name,
        group,
        kind,
        unread: _,
        replies: _,
        marked: _,
        muted: _,
        sort_index: _,
    }) = found
    else {
        return Header::Channel {
            name: SharedString::new_static(""),
            group: None,
            faces: Vec::new(),
        };
    };
    match kind {
        ChannelKind::Channel => {
            let people = state.people();
            let mut faces = Vec::new();
            for agent in state.wired_ids(selected) {
                faces.push((agent, face_of(&people, agent)));
            }
            Header::Channel {
                name: SharedString::from(name.clone()),
                group: group.clone().map(SharedString::from),
                faces,
            }
        }
        ChannelKind::Direct(agent) => direct_header(&state.people(), *agent, name),
    }
}

fn direct_header(people: &People, agent: AgentId, channel: &str) -> Header {
    let mut found = None;
    for candidate in people.agents {
        if candidate.id == agent {
            found = Some(candidate);
            break;
        }
    }
    let Some(Agent {
        id: _,
        name,
        initials,
        role,
        status: _,
        sort_index,
        picture,
    }) = found
    else {
        return Header::Channel {
            name: SharedString::from(channel.to_string()),
            group: None,
            faces: Vec::new(),
        };
    };
    Header::Direct {
        face: Face {
            initials: SharedString::from(initials.clone()),
            color: theme::agent_chip(*sort_index as usize),
            picture: people.picture(picture.as_ref()),
        },
        name: SharedString::from(name.clone()),
        role: SharedString::from(role.clone()),
    }
}

fn placeholder(state: &AppState) -> SharedString {
    if let Some(holder) = state.holder()
        && let Some(agent) = state.people().agent(holder.agent)
    {
        return SharedString::from(format!("Message {}", agent.name));
    }
    match header(state) {
        Header::Channel {
            name,
            group: _,
            faces: _,
        } => SharedString::from(format!("Message #{name}")),
        Header::Direct {
            face: _,
            name,
            role: _,
        } => SharedString::from(format!("Message {name}")),
    }
}

pub fn agent_count(agents: usize) -> String {
    match agents {
        1 => "1 agent".to_string(),
        count => format!("{count} agents"),
    }
}

type OnPulse = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pulse {
    automations: usize,
    last: Option<OffsetDateTime>,
    failed: usize,
    open: bool,
}

fn pulse(state: &AppState) -> Option<Pulse> {
    let tasks = state.channel_tasks();
    if tasks.is_empty() {
        return None;
    }
    let mut last = None;
    for mark in state.fires() {
        if let Some(at) = mark.at
            && last.is_none_or(|known| at > known)
        {
            last = Some(at);
        }
    }
    Some(Pulse {
        automations: tasks.len(),
        last,
        failed: state.unseen_failures(),
        open: state.automations_open(),
    })
}

fn pulse_text(pulse: &Pulse) -> String {
    let count = if pulse.automations == 1 {
        "1 automation".to_string()
    } else {
        format!("{} automations", pulse.automations)
    };
    match pulse.last {
        Some(at) => format!("{count} · checked {}", local::clock(at)),
        None => count,
    }
}

fn pulse_element(pulse: Pulse, on_pulse: OnPulse) -> impl IntoElement {
    let (wash, ink) = if pulse.failed > 0 {
        (theme::accent_soft(), theme::accent())
    } else {
        (theme::automation_wash(), theme::automation_ink())
    };
    let label = if pulse.failed > 0 {
        format!("{} · {} failed", pulse.automations, pulse.failed)
    } else {
        pulse.automations.to_string()
    };
    let element = button("feed-automations")
        .accessibility_label(SharedString::from(pulse_text(&pulse)))
        .gap(px(5.))
        .h(px(26.))
        .px(px(9.))
        .rounded_full()
        .bg(wash)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ink)
        .on_click(move |_event, window, cx| on_pulse(window, cx))
        .child(icon(Glyph::Automation, px(13.), ink))
        .child(SharedString::from(label));
    if pulse.open {
        element.border_1().border_color(ink)
    } else {
        element
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Open,
    Closed,
}

pub fn bar_lead(entity: &Entity<AppState>, cx: &gpui::App) -> AnyElement {
    let state = entity.read(cx);
    match header(state) {
        Header::Channel { name, group, faces } => {
            let mut lead = div().flex().items_center().gap(px(2.)).min_w(px(0.));
            if let Some(group) = group {
                let opener = entity.clone();
                lead = lead
                    .child(
                        crumb("bar-group")
                            .text_size(px(13.5))
                            .text_color(theme::text_label())
                            .on_click(move |_event, _window, cx| {
                                opener.update(cx, |state, cx| state.open_channels(cx));
                            })
                            .child(group),
                    )
                    .child(div().px(px(2.)).text_color(theme::text_muted()).child("/"));
            }
            let (_shown, on_settings) = settings_toggle(entity, cx);
            lead.child(
                crumb("bar-channel")
                    .gap(px(8.))
                    .on_click(move |_event, window, cx| on_settings(window, cx))
                    .child(icon(Glyph::Channel, px(16.), theme::text_label()))
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    ),
            )
            .child(face_stack(faces, &state.people(), &card::actions(entity)))
            .children(invite_opener(entity, cx))
            .into_any_element()
        }
        Header::Direct { face, name, role } => div()
            .flex()
            .items_center()
            .gap(px(10.))
            .min_w(px(0.))
            .child(avatar(face, AvatarSize::Header))
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(name),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(theme::text_muted())
                    .child(role),
            )
            .into_any_element(),
    }
}

fn invite_opener(entity: &Entity<AppState>, cx: &gpui::App) -> Option<AnyElement> {
    let state = entity.read(cx);
    let selected = state.selected()?;
    for surface in state.surfaces() {
        if link::channel_id(surface.id) == selected && surface.archived_at.is_none() {
            return Some(invite::opener(entity, selected, &surface.name, cx));
        }
    }
    None
}

fn crumb(selector: &'static str) -> gpui_kit::base::Button {
    button(selector)
        .flex()
        .items_center()
        .h(px(28.))
        .px(px(6.))
        .rounded(px(7.))
        .hover(|style| style.bg(theme::sunken()))
}

fn face_stack(
    faces: Vec<(AgentId, Face)>,
    people: &People,
    actions: &card::CardActions,
) -> impl IntoElement {
    let count = faces.len();
    let mut stack = div()
        .id("bar-agents")
        .debug_selector(|| "bar-agents".to_string())
        .flex()
        .items_center()
        .pl(px(14.));
    for (agent, face) in faces.into_iter().take(STACK) {
        let AgentId(raw) = agent;
        let ring = div()
            .id(SharedString::from(format!("bar-agent-{raw}-face")))
            .relative()
            .flex_none()
            .rounded(px(8.))
            .border_2()
            .border_color(theme::window())
            .hover(|style| style.top(px(-2.)).border_color(theme::accent()))
            .child(avatar(face, AvatarSize::Stack));
        stack = stack.child(div().flex_none().ml(px(-6.)).child(card::with_card(
            format!("bar-agent-{raw}"),
            agent,
            ring,
            people,
            actions,
        )));
    }
    if count > STACK {
        stack = stack.child(
            div()
                .pl(px(6.))
                .text_size(px(12.))
                .text_color(theme::text_label())
                .child(format!("+{}", count - STACK)),
        );
    }
    stack
}

const STACK: usize = 4;

fn settings_toggle(state: &Entity<AppState>, cx: &gpui::App) -> (Shown, OnPulse) {
    let shown = match (state.read(cx).settings(), state.read(cx).selected()) {
        (
            Some(Settings {
                target: Target::Channel(open),
                back: _,
            }),
            Some(selected),
        ) if open == selected => Shown::Open,
        (Some(_), _) => Shown::Closed,
        (None, _) => Shown::Closed,
    };
    let toggler = state.clone();
    let on_settings: OnPulse = Rc::new(move |_window, cx| {
        toggler.update(cx, |state, cx| match shown {
            Shown::Open => state.close_inspector(cx),
            Shown::Closed => {
                if let Some(channel) = state.selected() {
                    state.open_channel_settings(channel, cx);
                }
            }
        });
    });
    (shown, on_settings)
}

pub fn bar_actions(state: &Entity<AppState>, cx: &gpui::App) -> Vec<AnyElement> {
    let opener = state.clone();
    let on_pulse: OnPulse = Rc::new(move |_window, cx| {
        opener.update(cx, |state, cx| {
            if state.automations_open() {
                state.close_automations(cx);
            } else {
                state.open_automations(cx);
            }
        });
    });
    let (shown, on_settings) = settings_toggle(state, cx);
    let mut actions = Vec::new();
    if let Some(pulse) = pulse(state.read(cx)) {
        actions.push(pulse_element(pulse, on_pulse).into_any_element());
    }
    actions.push(settings_chip(shown, on_settings).into_any_element());
    actions
}

fn settings_chip(shown: Shown, on_settings: OnPulse) -> impl IntoElement {
    let chip = button("feed-channel-settings")
        .accessibility_label("Channel settings")
        .size(px(28.))
        .rounded(px(7.))
        .on_click(move |_event, window, cx| on_settings(window, cx));
    match shown {
        Shown::Open => {
            chip.bg(theme::accent_wash())
                .child(icon(Glyph::More, px(16.), theme::accent()))
        }
        Shown::Closed => chip.hover(|style| style.bg(theme::sunken())).child(icon(
            Glyph::More,
            px(16.),
            theme::text_secondary(),
        )),
    }
}

fn day_separator(title: SharedString) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .px(px(20.))
        .pt(px(18.))
        .pb(px(10.))
        .child(rule())
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_label())
                .child(title),
        )
        .child(rule())
}

fn unread_divider(fresh: Fresh) -> impl IntoElement {
    div()
        .id("feed-unread")
        .debug_selector(|| "feed-unread".to_string())
        .w_full()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(20.))
        .pt(px(10.))
        .pb(px(6.))
        .child(div().flex_1().h(px(1.)).bg(theme::accent().opacity(0.6)))
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::accent())
                .child(SharedString::from(fresh_text(fresh))),
        )
        .child(div().flex_1().h(px(1.)).bg(theme::accent().opacity(0.6)))
}

fn rule() -> Div {
    div().flex_1().h(px(1.)).bg(theme::hairline())
}

fn empty_state() -> impl IntoElement {
    div()
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_secondary())
                .child("Nothing here yet"),
        )
        .child(
            div()
                .text_size(px(12.5))
                .text_color(theme::text_muted())
                .child("Say something to start this conversation."),
        )
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, SharedString, TestAppContext, VisualTestContext};
    use tuclaw_core::model::{AgentId, Author, ChannelId, MessageId, Span};
    use tuclaw_core::v3::MockTransport;

    use tuclaw_core::v3::RunState;

    use super::{Feed, Header, Item, header};
    use crate::live::RunView;
    use crate::runlog::{Row, StepStatus};
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::state::{AppState, Recording, StateEvent};
    use crate::testing::{FakeIdle, FakeRecorder, channel_named, kitchen_chain, loaded, play};

    fn feed(
        cx: &mut TestAppContext,
    ) -> (
        MockTransport,
        Entity<AppState>,
        Entity<Feed>,
        &mut VisualTestContext,
    ) {
        let (mock, state) = loaded(cx);
        let built = state.clone();
        let (feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        (mock, state, feed, cx)
    }

    const TURTLE: &[u8] = include_bytes!("../../core/testdata/v3/media/avatar_agent.png");

    #[gpui::test]
    fn choosing_a_channel_puts_the_caret_in_the_composer(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        cx.run_until_parked();
        cx.update(|window, cx| window.blur(cx));
        let composer_focused = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                let focus = feed.read(cx).composer.read(cx).focus_handle(cx);
                focus.is_focused(window)
            })
        };
        assert!(!composer_focused(cx));
        state.update(cx, |state, cx| state.select(ChannelId(2), cx));
        cx.run_until_parked();
        assert!(composer_focused(cx), "the caret follows the chosen channel");
    }

    fn posted_by_jarvis(
        mock: &MockTransport,
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
        text: &str,
    ) -> i64 {
        mock.agent_posts(
            tuclaw_core::v3::SurfaceId(1),
            tuclaw_core::v3::AgentId(1),
            text,
        );
        while mock.step() {}
        cx.run_until_parked();
        last_agent_message(state, cx)
    }

    #[gpui::test]
    fn a_linked_picture_loads_and_is_drawn_in_the_message(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        mock.serve_public("https://media.example.test/turtle.png", TURTLE.to_vec());
        let raw = posted_by_jarvis(
            &mock,
            &state,
            cx,
            "Here it is:\n\n![A turtle](https://media.example.test/turtle.png)",
        );
        let selector: &'static str =
            Box::leak(format!("message-{raw}-md-1-picture").into_boxed_str());
        assert!(cx.debug_bounds(selector).is_some());
    }

    #[gpui::test]
    fn a_picture_that_is_not_https_is_never_fetched(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        mock.serve_public("http://media.example.test/turtle.png", TURTLE.to_vec());
        let raw = posted_by_jarvis(
            &mock,
            &state,
            cx,
            "![A turtle](http://media.example.test/turtle.png)",
        );
        state.read_with(cx, |state, _cx| assert!(state.pictures().is_empty()));
        let picture: &'static str = Box::leak(format!("message-{raw}-md-picture").into_boxed_str());
        assert!(cx.debug_bounds(picture).is_none());
    }

    fn unread_of(state: &Entity<AppState>, cx: &mut VisualTestContext, name: &str) -> usize {
        state.read_with(cx, |state, _cx| {
            let mut unread = None;
            for channel in state.channels() {
                if channel.name == name {
                    unread = Some(channel.unread);
                }
            }
            unread.expect("the channel exists")
        })
    }

    #[gpui::test]
    fn a_message_elsewhere_counts_until_its_channel_is_opened(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        mock.agent_posts(
            tuclaw_core::v3::SurfaceId(3),
            tuclaw_core::v3::AgentId(2),
            "The lights are on.",
        );
        while mock.step() {}
        cx.run_until_parked();
        assert_eq!(unread_of(&state, cx, "Smart Home"), 1);
        assert!(cx.debug_bounds("feed-unread").is_none());
        let home = channel_named(&state, cx, "Smart Home");
        state.update(cx, |state, cx| state.select(home, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-unread").is_some());
        assert_eq!(
            unread_of(&state, cx, "Smart Home"),
            1,
            "opening is not reading: the message has not been seen yet"
        );
        see_everything_fresh(&state, cx);
        assert_eq!(unread_of(&state, cx, "Smart Home"), 0);
        let client = tuclaw_core::v3::Client::mock(&mock);
        let surfaces = futures::executor::block_on(client.surfaces()).expect("surfaces");
        let mut served = None;
        for surface in surfaces {
            if surface.name == "Smart Home" {
                served = Some(surface.unread);
            }
        }
        assert_eq!(served, Some(0));
    }

    fn marked_of(state: &Entity<AppState>, cx: &mut VisualTestContext, name: &str) -> bool {
        state.read_with(cx, |state, _cx| {
            let mut marked = None;
            for channel in state.channels() {
                if channel.name == name {
                    marked = Some(channel.marked);
                }
            }
            marked.expect("the channel exists")
        })
    }

    fn served_marked(mock: &MockTransport, name: &str) -> bool {
        let client = tuclaw_core::v3::Client::mock(mock);
        let surfaces = futures::executor::block_on(client.surfaces()).expect("surfaces");
        let mut marked = None;
        for surface in surfaces {
            if surface.name == name {
                marked = Some(surface.marked_unread);
            }
        }
        marked.expect("the surface exists")
    }

    #[gpui::test]
    fn a_channel_marked_unread_stays_marked_until_it_is_opened(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let home = channel_named(&state, cx, "Smart Home");
        state.update(cx, |state, cx| state.mark_unread(home, cx));
        cx.run_until_parked();
        assert!(marked_of(&state, cx, "Smart Home"));
        assert!(served_marked(&mock, "Smart Home"));
        state.update(cx, |state, cx| state.select(home, cx));
        cx.run_until_parked();
        assert!(!marked_of(&state, cx, "Smart Home"));
        assert!(!served_marked(&mock, "Smart Home"));
    }

    #[gpui::test]
    fn the_open_channel_marked_unread_stays_marked_until_it_is_opened_again(
        cx: &mut TestAppContext,
    ) {
        let (mock, state, _feed, cx) = feed(cx);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.mark_unread(general, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.set_window_active(false, cx);
            state.set_window_active(true, cx);
            state.read_to_newest(cx);
        });
        cx.run_until_parked();
        assert!(marked_of(&state, cx, "General"));
        assert!(served_marked(&mock, "General"));
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        assert!(!marked_of(&state, cx, "General"));
        assert!(!served_marked(&mock, "General"));
    }

    #[gpui::test]
    fn a_new_answer_releases_the_open_channel_marked_unread(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.mark_unread(general, cx));
        cx.run_until_parked();
        posted_by_jarvis(&mock, &state, cx, "Something new.");
        state.update(cx, |state, cx| state.read_to_newest(cx));
        cx.run_until_parked();
        assert!(!marked_of(&state, cx, "General"));
        assert!(!served_marked(&mock, "General"));
    }

    #[gpui::test]
    fn an_inactive_window_keeps_new_messages_unread_until_it_is_back(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        assert!(cx.debug_bounds("feed-unread").is_none());
        state.update(cx, |state, cx| state.set_window_active(false, cx));
        posted_by_jarvis(&mock, &state, cx, "While you were away.");
        assert_eq!(unread_of(&state, cx, "General"), 1);
        state.update(cx, |state, cx| state.set_window_active(true, cx));
        cx.run_until_parked();
        assert_eq!(unread_of(&state, cx, "General"), 1, "unread until seen");
        assert!(
            cx.debug_bounds("feed-unread").is_some(),
            "the open channel marks where the new messages start"
        );
        see_everything_fresh(&state, cx);
        assert_eq!(unread_of(&state, cx, "General"), 0);
    }

    #[gpui::test]
    fn an_unseen_reply_is_still_unread_after_a_restart(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        state.update(cx, |state, cx| state.set_window_active(false, cx));
        posted_by_jarvis(&mock, &state, cx, "Waiting for you.");
        state.update(cx, |state, cx| state.set_window_active(true, cx));
        cx.run_until_parked();
        let client = tuclaw_core::v3::Client::mock(&mock);
        let surfaces = futures::executor::block_on(client.surfaces()).expect("surfaces");
        let general = surfaces
            .iter()
            .find(|surface| surface.name == "General")
            .expect("General exists");
        assert_eq!(
            (general.unread, general.unread_replies),
            (1, 1),
            "the daemon still counts it, so a restart shows it again"
        );
    }

    fn see_everything_fresh(state: &Entity<AppState>, cx: &mut VisualTestContext) {
        state.update(cx, |state, cx| {
            let mut fresh = Vec::new();
            for message in state.messages() {
                if state.is_fresh(message) {
                    fresh.push(message.id);
                }
            }
            state.mark_seen(fresh, cx);
        });
        cx.run_until_parked();
    }

    #[gpui::test]
    fn talk_records_and_a_second_press_posts_the_voice(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let recorder = FakeRecorder::default();
        let tape = recorder.0.clone();
        state.update(cx, |state, _cx| state.set_recorder(Box::new(recorder)));
        click(cx, "composer-talk".to_string());
        assert!(tape.borrow().recording);
        assert!(cx.debug_bounds("composer-cancel-recording").is_some());
        click(cx, "composer-talk".to_string());
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.recording(), &Recording::Idle);
        });
        let mut steps = 0;
        while mock.step() && steps < 4 {
            steps += 1;
        }
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let Some(last) = state.messages().last() else {
                panic!("the voice message arrived");
            };
            assert_eq!(last.author, Author::User);
            assert!(last.voice.is_some());
        });
    }

    #[gpui::test]
    fn a_recording_keeps_going_past_ten_minutes(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        let recorder = FakeRecorder::default();
        let tape = recorder.0.clone();
        state.update(cx, |state, _cx| state.set_recorder(Box::new(recorder)));
        click(cx, "composer-talk".to_string());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(30 * 60));
        cx.run_until_parked();
        assert!(tape.borrow().recording);
        state.read_with(cx, |state, _cx| {
            let Recording::Live {
                since: _,
                channel: _,
            } = state.recording()
            else {
                panic!("the recording is still live after 30 minutes");
            };
        });
    }

    #[gpui::test]
    fn a_cancelled_recording_posts_nothing(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        let recorder = FakeRecorder::default();
        let tape = recorder.0.clone();
        state.update(cx, |state, _cx| state.set_recorder(Box::new(recorder)));
        let before = state.read_with(cx, |state, _cx| state.messages().len());
        click(cx, "composer-talk".to_string());
        click(cx, "composer-cancel-recording".to_string());
        assert_eq!(tape.borrow().cancelled, 1);
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.recording(), &Recording::Idle);
            assert_eq!(state.messages().len(), before);
        });
    }

    #[gpui::test]
    fn a_recording_the_daemon_refuses_shows_its_reason(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        let recorder = FakeRecorder::default();
        recorder.0.borrow_mut().take = Some(vec![0; 21 * 1024 * 1024]);
        state.update(cx, |state, _cx| state.set_recorder(Box::new(recorder)));
        click(cx, "composer-talk".to_string());
        click(cx, "composer-talk".to_string());
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.recording(),
                &Recording::Failed("the recording must be at most 20971520 bytes".into())
            );
        });
        assert!(cx.debug_bounds("composer-voice-error").is_some());
    }

    #[gpui::test]
    fn a_microphone_that_refuses_shows_why(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        let recorder = FakeRecorder::default();
        recorder.0.borrow_mut().refuse = Some("the microphone is not available".into());
        state.update(cx, |state, _cx| state.set_recorder(Box::new(recorder)));
        click(cx, "composer-talk".to_string());
        assert!(cx.debug_bounds("composer-voice-error").is_some());
        click(cx, "composer-dismiss-voice-error".to_string());
        assert!(cx.debug_bounds("composer-voice-error").is_none());
    }

    fn last_agent_message(state: &Entity<AppState>, cx: &mut VisualTestContext) -> i64 {
        state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Author::Agent(_) = message.author {
                    let tuclaw_core::model::MessageId(raw) = message.id;
                    found = Some(raw);
                }
            }
            found.expect("the surface has an agent message")
        })
    }

    fn suggested(
        mock: &MockTransport,
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
    ) -> i64 {
        mock.agent_suggests(
            tuclaw_core::v3::SurfaceId(1),
            tuclaw_core::v3::AgentId(1),
            "Book the 21:50 show?",
            &["Do it", "Skip"],
        );
        while mock.step() {}
        cx.run_until_parked();
        last_agent_message(state, cx)
    }

    fn choice_of(
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
        raw: i64,
    ) -> Option<tuclaw_core::model::Choice> {
        state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if message.id == tuclaw_core::model::MessageId(raw) {
                    found = message.suggestions.as_ref().map(|s| s.choice.clone());
                }
            }
            found
        })
    }

    #[gpui::test]
    fn a_tapped_reply_is_posted_as_a_reply_and_marked_chosen(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let raw = suggested(&mock, &state, cx);
        let second: &'static str = Box::leak(format!("message-{raw}-reply-1").into_boxed_str());
        assert!(cx.debug_bounds(second).is_some());
        click(cx, format!("message-{raw}-reply-0"));
        assert_eq!(
            choice_of(&state, cx, raw),
            Some(tuclaw_core::model::Choice::Chosen("Do it".into()))
        );
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let mut replies = Vec::new();
            for message in state.messages() {
                if message.reply_to == Some(tuclaw_core::model::MessageId(raw)) {
                    replies.push(message.id);
                }
            }
            assert_eq!(replies.len(), 1);
            let tuclaw_core::model::MessageId(id) = replies[0];
            assert!(id > 0, "the local copy was replaced by the posted message");
        });
        assert_eq!(
            choice_of(&state, cx, raw),
            Some(tuclaw_core::model::Choice::Chosen("Do it".into()))
        );
    }

    #[gpui::test]
    fn a_tap_that_loses_the_race_shows_the_winning_option(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let raw = suggested(&mock, &state, cx);
        let other = tuclaw_core::v3::Client::mock(&mock);
        futures::executor::block_on(other.reply(
            tuclaw_core::v3::MessageId(raw),
            &tuclaw_core::v3::ReplyPost {
                option: "Skip".into(),
                client_message_id: tuclaw_core::v3::ClientMessageId(
                    "c0ffee00-0000-4000-8000-0000000000aa".into(),
                ),
            },
        ))
        .expect("the other client taps first");
        click(cx, format!("message-{raw}-reply-0"));
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        assert_eq!(
            choice_of(&state, cx, raw),
            Some(tuclaw_core::model::Choice::Chosen("Skip".into()))
        );
        state.read_with(cx, |state, _cx| {
            for message in state.messages() {
                let tuclaw_core::model::MessageId(id) = message.id;
                assert!(id > 0, "the refused local copy is gone");
            }
        });
    }

    #[gpui::test]
    fn typed_text_closes_open_replies(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let raw = suggested(&mock, &state, cx);
        state.update(cx, |state, cx| {
            state.send("Let me think".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        assert_eq!(
            choice_of(&state, cx, raw),
            Some(tuclaw_core::model::Choice::Closed)
        );
    }

    fn click(cx: &mut VisualTestContext, selector: String) {
        let bounds = cx
            .debug_bounds(Box::leak(selector.clone().into_boxed_str()))
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), gpui::Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn the_avatar_card_mentions_the_agent_in_the_composer(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        cx.run_until_parked();
        let raw = last_agent_message(&state, cx);
        click(cx, format!("card-{raw}-trigger"));
        assert!(cx.debug_bounds("agent-card").is_some());
        click(cx, "card-mention".to_string());
        assert_eq!(typed(&feed, cx), "@tuclaw ");
        assert!(cx.debug_bounds("agent-card").is_none());
    }

    #[gpui::test]
    fn the_avatar_card_opens_the_agent_settings(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        cx.run_until_parked();
        let raw = last_agent_message(&state, cx);
        click(cx, format!("card-{raw}-trigger"));
        click(cx, "card-settings".to_string());
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.settings().and_then(|settings| settings.agent()),
                Some(tuclaw_core::model::AgentId(1))
            );
        });
    }

    fn pin(mock: &MockTransport, minutes: i64, cx: &mut VisualTestContext) {
        mock.pin(
            tuclaw_core::v3::SurfaceId(1),
            tuclaw_core::v3::AgentId(3),
            time::OffsetDateTime::now_utc() + time::Duration::minutes(minutes),
        );
        while mock.step() {}
        cx.run_until_parked();
    }

    fn pinned_agent(mock: &MockTransport) -> Option<tuclaw_core::v3::AgentId> {
        let client = tuclaw_core::v3::Client::mock(mock);
        let surfaces = futures::executor::block_on(client.surfaces()).expect("surfaces");
        surfaces[0].pin.map(|pin| pin.agent_id)
    }

    fn placeholder_of(feed: &Entity<Feed>, cx: &mut VisualTestContext) -> String {
        feed.read_with(cx, |feed, _cx| feed.placeholder.to_string())
    }

    #[gpui::test]
    fn a_pinned_agent_is_named_above_the_text_and_back_returns_the_lead(cx: &mut TestAppContext) {
        let (mock, _state, feed, cx) = feed(cx);
        assert!(cx.debug_bounds("composer-holder-row").is_none());
        assert_eq!(placeholder_of(&feed, cx), "Message #General");
        pin(&mock, 24, cx);
        assert!(cx.debug_bounds("composer-holder-row").is_some());
        assert_eq!(placeholder_of(&feed, cx), "Message Magnet Feed");
        click(cx, "composer-holder-clear".to_string());
        while mock.step() {}
        cx.run_until_parked();
        assert_eq!(pinned_agent(&mock), None);
        assert!(cx.debug_bounds("composer-holder-row").is_none());
        assert_eq!(placeholder_of(&feed, cx), "Message #General");
    }

    #[gpui::test]
    fn the_holder_menu_hands_the_next_message_to_the_lead(cx: &mut TestAppContext) {
        let (mock, _state, _feed, cx) = feed(cx);
        pin(&mock, 24, cx);
        click(cx, "composer-holder".to_string());
        let choice = cx
            .debug_bounds("composer-holder-tuclaw")
            .expect("the lead is offered");
        let row = cx
            .debug_bounds("composer-holder-row")
            .expect("the row is drawn");
        assert!(choice.bottom() <= row.top(), "the menu opens upwards");
        click(cx, "composer-holder-magnet_feed".to_string());
        assert_eq!(
            pinned_agent(&mock),
            Some(tuclaw_core::v3::AgentId(3)),
            "choosing the agent that already answers keeps it"
        );
        click(cx, "composer-holder".to_string());
        click(cx, "composer-holder-tuclaw".to_string());
        assert_eq!(pinned_agent(&mock), None);
        assert!(cx.debug_bounds("composer-holder-tuclaw").is_none());
    }

    #[gpui::test]
    fn the_holder_row_hides_when_the_message_goes_elsewhere(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        pin(&mock, 24, cx);
        let quoted = last_agent_message(&state, cx);
        state.update(cx, |state, cx| {
            state.start_reply(tuclaw_core::model::MessageId(quoted), cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-holder-row").is_none());
        assert_eq!(placeholder_of(&feed, cx), "Message #General");
        state.update(cx, |state, cx| state.cancel_reply(cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-holder-row").is_some());
        state.update(cx, |state, cx| {
            state.mention(tuclaw_core::model::AgentId(1), cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-holder-row").is_none());
    }

    #[gpui::test]
    fn an_expired_pin_shows_nothing(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        pin(&mock, 24, cx);
        assert!(cx.debug_bounds("composer-holder-row").is_some());
        mock.pin(
            tuclaw_core::v3::SurfaceId(1),
            tuclaw_core::v3::AgentId(3),
            time::macros::datetime!(2026-10-03 16:20 UTC),
        );
        while mock.step() {}
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| assert!(state.has_pin()));
        assert!(cx.debug_bounds("composer-holder-row").is_none());
        assert_eq!(placeholder_of(&feed, cx), "Message #General");
        cx.executor().advance_clock(super::CHAIN_TICK);
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| assert!(!state.has_pin()));
    }

    fn typed(feed: &Entity<Feed>, cx: &mut VisualTestContext) -> String {
        feed.read_with(cx, |feed, cx| feed.composer.read(cx).text(cx).to_string())
    }

    fn check(minute: i64) -> super::Entry {
        super::Entry::Check(
            time::macros::datetime!(2026-10-05 00:00 UTC) + time::Duration::minutes(minute),
            tuclaw_core::v3::Outcome::Skipped,
        )
    }

    fn boundary(minute: i64) -> super::Entry {
        super::Entry::Item(
            time::macros::datetime!(2026-10-05 00:00 UTC) + time::Duration::minutes(minute),
            Box::new(Item::Unread(super::Fresh::default())),
        )
    }

    fn quiet_checks(timeline: &[(time::OffsetDateTime, Item)]) -> Vec<usize> {
        let mut checks = Vec::new();
        for (_at, item) in timeline {
            if let Item::Quiet(quiet) = item {
                checks.push(quiet.checks);
            }
        }
        checks
    }

    #[test]
    fn checks_in_an_hour_long_pause_fold_into_one_quiet_line() {
        let now = time::macros::datetime!(2026-10-05 12:00 UTC);
        let long = super::fold_quiet(
            vec![boundary(0), check(10), check(25), check(70), boundary(180)],
            now,
        );
        assert_eq!(quiet_checks(&long), vec![3]);
        assert_eq!(long.len(), 3);
        let short = super::fold_quiet(vec![boundary(0), check(10), check(20), boundary(40)], now);
        assert!(quiet_checks(&short).is_empty());
        assert_eq!(short.len(), 2);
    }

    #[test]
    fn a_boundary_splits_the_quiet_stretch_and_the_tail_runs_to_now() {
        let now = time::macros::datetime!(2026-10-05 08:00 UTC);
        let timeline = super::fold_quiet(
            vec![
                boundary(0),
                check(30),
                check(90),
                boundary(120),
                check(150),
                check(300),
            ],
            now,
        );
        assert_eq!(quiet_checks(&timeline), vec![2, 2]);
        let recent = time::macros::datetime!(2026-10-05 05:20 UTC);
        let fresh = super::fold_quiet(vec![boundary(300), check(310)], recent);
        assert!(quiet_checks(&fresh).is_empty());
    }

    #[gpui::test]
    fn the_header_counts_the_automations_and_opens_their_panel(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) =
            cx.add_window_view(move |window, cx| crate::shell::Shell::new(built, window, cx));
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-automations").is_some());
        mock.fire_task(
            &tuclaw_core::v3::TaskId("task-download-done".into()),
            tuclaw_core::v3::Outcome::Failed,
        );
        while mock.step() {}
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| assert_eq!(state.unseen_failures(), 1));
        click(cx, "feed-automations".to_string());
        state.read_with(cx, |state, _cx| {
            assert!(state.automations_open());
            assert_eq!(state.unseen_failures(), 0);
        });
        click(cx, "feed-automations".to_string());
        state.read_with(cx, |state, _cx| assert!(!state.automations_open()));
    }

    #[test]
    fn the_pulse_names_its_count_and_last_check() {
        let at = time::macros::datetime!(2026-10-05 13:15 UTC);
        let pulse = super::Pulse {
            automations: 1,
            last: Some(at),
            failed: 0,
            open: false,
        };
        assert_eq!(
            super::pulse_text(&pulse),
            format!("1 automation · checked {}", crate::local::clock(at))
        );
        let idle = super::Pulse {
            automations: 5,
            last: None,
            ..pulse
        };
        assert_eq!(super::pulse_text(&idle), "5 automations");
    }

    #[gpui::test]
    fn dragging_across_a_message_selects_and_copies_its_text(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let built = state.clone();
        let (_root, cx) = cx.add_window_view(move |window, cx| {
            let feed = gpui::AppContext::new(cx, |cx| Feed::new(built, window, cx));
            gpui_kit::base::Root::new(feed, window, cx)
        });
        let raw = posted_by_jarvis(&mock, &state, cx, "Copy this sentence please.");
        let selector: &'static str = Box::leak(format!("message-{raw}-md").into_boxed_str());
        let bounds = cx
            .debug_bounds(selector)
            .expect("the message text is drawn");
        let start = gpui::point(bounds.left() + gpui::px(1.), bounds.center().y);
        let end = gpui::point(bounds.right() - gpui::px(1.), bounds.center().y);
        cx.simulate_mouse_down(start, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.simulate_mouse_move(
            end,
            Some(gpui::MouseButton::Left),
            gpui::Modifiers::default(),
        );
        cx.simulate_mouse_up(end, gpui::MouseButton::Left, gpui::Modifiers::default());
        cx.run_until_parked();
        cx.simulate_keystrokes("cmd-c");
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(copied.as_deref(), Some("Copy this sentence please."));
    }

    #[gpui::test]
    fn a_reply_that_came_while_away_is_striped_until_it_has_been_seen(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        cx.deactivate_window();
        state.read_with(cx, |state, _cx| assert!(!state.is_window_active()));
        let raw = posted_by_jarvis(&mock, &state, cx, "Back with the forecast.");
        let stripe: &'static str = Box::leak(format!("message-{raw}-stripe").into_boxed_str());
        assert!(cx.debug_bounds(stripe).is_some());
        state.read_with(cx, |state, _cx| {
            let channel = state
                .channels()
                .iter()
                .find(|channel| channel.name == "General")
                .expect("General exists");
            assert_eq!((channel.unread, channel.replies), (1, 1));
        });
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds(stripe).is_some(),
            "an inactive window sees nothing"
        );
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds(stripe).is_some(),
            "seen only after a moment on screen"
        );
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        assert!(cx.debug_bounds(stripe).is_none());
        assert!(
            cx.debug_bounds("feed-unread").is_some(),
            "New stays until another channel"
        );
    }

    fn served_unread(mock: &MockTransport) -> u32 {
        let client = tuclaw_core::v3::Client::mock(mock);
        let surfaces = futures::executor::block_on(client.surfaces()).expect("surfaces");
        let general = surfaces
            .iter()
            .find(|surface| surface.name == "General")
            .expect("General exists");
        general.unread
    }

    fn alerts(
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
    ) -> (Rc<RefCell<usize>>, gpui::Subscription) {
        let count = Rc::new(RefCell::new(0));
        let seen = count.clone();
        let subscription = cx.update(|_window, cx| {
            cx.subscribe(state, move |_state, event: &StateEvent, _cx| {
                if let StateEvent::Alert(_) = event {
                    *seen.borrow_mut() += 1;
                }
            })
        });
        (count, subscription)
    }

    #[gpui::test]
    fn a_reply_arriving_while_you_look_is_read_as_soon_as_its_end_is_on_screen(
        cx: &mut TestAppContext,
    ) {
        let (mock, state, _feed, cx) = feed(cx);
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        let (alerts, _subscription) = alerts(&state, cx);
        posted_by_jarvis(&mock, &state, cx, "Here is the forecast.");
        assert_eq!(served_unread(&mock), 1, "not read on arrival");
        assert_eq!(*alerts.borrow(), 0, "you are looking at it");
        cx.executor().advance_clock(super::WATCH_TICK);
        cx.run_until_parked();
        assert_eq!(served_unread(&mock), 0, "read at the next glance");
    }

    #[gpui::test]
    fn a_reply_whose_end_passed_the_screen_between_two_glances_is_read(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        state.update(cx, |state, _cx| state.set_following(false));
        let raw = posted_by_jarvis(&mock, &state, cx, "Scrolled past fast.");
        feed.update(cx, |feed, _cx| {
            feed.painted.borrow_mut().clear();
            feed.ended
                .borrow_mut()
                .insert(tuclaw_core::model::MessageId(raw));
        });
        cx.executor().advance_clock(super::WATCH_TICK);
        cx.run_until_parked();
        assert_eq!(served_unread(&mock), 0, "a fast scroll reads too");
    }

    #[gpui::test]
    fn the_new_pill_reads_the_whole_channel(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        let idle = FakeIdle::default();
        idle.0.set(std::time::Duration::from_secs(120));
        state.update(cx, |state, _cx| {
            state.set_idle(Box::new(idle.clone()));
            state.set_following(false);
        });
        posted_by_jarvis(&mock, &state, cx, "First.");
        posted_by_jarvis(&mock, &state, cx, "Second.");
        cx.executor().advance_clock(super::WATCH_TICK);
        cx.run_until_parked();
        assert_eq!(served_unread(&mock), 2, "nobody saw them");
        click(cx, "feed-new-pill".to_string());
        assert_eq!(served_unread(&mock), 0, "the jump to the end read both");
        assert_eq!(unread_of(&state, cx, "General"), 0);
    }

    #[gpui::test]
    fn an_idle_mac_reads_nothing_and_alerts(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        cx.update(|window, _cx| window.activate_window());
        cx.run_until_parked();
        let idle = FakeIdle::default();
        idle.0.set(std::time::Duration::from_secs(120));
        state.update(cx, |state, _cx| state.set_idle(Box::new(idle.clone())));
        let (alerts, _subscription) = alerts(&state, cx);
        posted_by_jarvis(&mock, &state, cx, "Done while you were away.");
        assert_eq!(*alerts.borrow(), 1, "nobody is looking, so it alerts");
        assert_eq!(unread_of(&state, cx, "General"), 1);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(served_unread(&mock), 1, "an idle Mac reads nothing");
        idle.0.set(std::time::Duration::ZERO);
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(3));
        cx.run_until_parked();
        assert_eq!(served_unread(&mock), 0, "back at the Mac, it is read");
        assert_eq!(unread_of(&state, cx, "General"), 0);
    }

    #[gpui::test]
    fn seeing_the_newest_reply_reads_an_unseen_older_one_too(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        state.update(cx, |state, cx| state.set_window_active(false, cx));
        let first = posted_by_jarvis(&mock, &state, cx, "First, above the view.");
        let last = posted_by_jarvis(&mock, &state, cx, "Second, the newest.");
        state.update(cx, |state, cx| state.set_window_active(true, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.mark_seen(vec![tuclaw_core::model::MessageId(last)], cx)
        });
        cx.run_until_parked();
        let stripe: &'static str = Box::leak(format!("message-{first}-stripe").into_boxed_str());
        assert!(cx.debug_bounds(stripe).is_none(), "the older one is read");
        assert_eq!(served_unread(&mock), 0, "the cursor covers it");
        assert_eq!(unread_of(&state, cx, "General"), 0);
    }

    #[gpui::test]
    fn a_reply_below_the_view_raises_a_pill_that_scrolls_to_it(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        state.update(cx, |state, _cx| state.set_following(false));
        posted_by_jarvis(&mock, &state, cx, "Done, the file is in place.");
        state.read_with(cx, |state, _cx| {
            let general = state
                .channels()
                .iter()
                .find(|channel| channel.name == "General")
                .expect("General exists");
            assert_eq!(general.replies, 1, "not read while scrolled up");
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-new-pill").is_some());
        click(cx, "feed-new-pill".to_string());
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| assert!(state.following()));
        assert!(cx.debug_bounds("feed-new-pill").is_none());
    }

    #[test]
    fn a_message_counts_as_seen_when_its_end_is_on_screen() {
        let view = gpui::Bounds::new(
            gpui::point(gpui::px(0.), gpui::px(100.)),
            gpui::size(gpui::px(800.), gpui::px(500.)),
        );
        let at = |top: f32, height: f32| {
            gpui::Bounds::new(
                gpui::point(gpui::px(0.), gpui::px(top)),
                gpui::size(gpui::px(800.), gpui::px(height)),
            )
        };
        assert!(super::end_on_screen(at(150., 80.), view));
        assert!(
            !super::end_on_screen(at(560., 80.), view),
            "its end is cut by the bottom edge"
        );
        assert!(!super::end_on_screen(at(600., 80.), view), "below the view");
        assert!(
            !super::end_on_screen(at(50., 900.), view),
            "a tall message whose end is still below"
        );
        assert!(
            super::end_on_screen(at(-300., 900.), view),
            "a tall message scrolled to its end"
        );
        assert!(
            super::end_on_screen(at(40., 120.), view),
            "its top scrolled out, its end in view"
        );
    }

    #[test]
    fn the_new_divider_counts_replies_and_posts() {
        let fresh = |replies, posts| super::Fresh { replies, posts };
        assert_eq!(super::fresh_text(fresh(0, 0)), "New");
        assert_eq!(super::fresh_text(fresh(1, 0)), "New · 1 reply");
        assert_eq!(super::fresh_text(fresh(3, 2)), "New · 3 replies, 2 posts");
        assert_eq!(super::fresh_text(fresh(0, 1)), "New · 1 post");
    }

    #[gpui::test]
    fn the_copy_button_on_a_quote_copies_only_the_quote(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let raw = posted_by_jarvis(
            &mock,
            &state,
            cx,
            "Steven answered:\n\n> Everything urgent is done.\n> Flag the rest.\n\nThat is all.",
        );
        let copy: &'static str =
            Box::leak(format!("message-{raw}-md-1-quote-copy").into_boxed_str());
        click(cx, copy.to_string());
        let copied = cx.read_from_clipboard().and_then(|item| item.text());
        assert_eq!(
            copied.as_deref(),
            Some("Everything urgent is done.\nFlag the rest.")
        );
    }

    #[test]
    fn the_agent_count_agrees_in_number() {
        assert_eq!(super::agent_count(0), "0 agents");
        assert_eq!(super::agent_count(1), "1 agent");
        assert_eq!(super::agent_count(4), "4 agents");
    }

    #[gpui::test]
    fn the_first_surface_is_drawn_with_its_history(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        state.read_with(cx, |state, _cx| assert_eq!(state.messages().len(), 30));
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.item_count(), feed.items.len());
            let mut marks = 0;
            let mut triggered = 0;
            for item in feed.items.iter() {
                match item {
                    Item::Failed(row) => {
                        assert_ne!(row.label, "An automation");
                        marks += 1;
                    }
                    Item::Quiet(_) => marks += 1,
                    Item::Message(_, Some(_)) => triggered += 1,
                    Item::Message(_, None) => {}
                    Item::Separator(_) => {}
                    Item::Unread(_) => {}
                    Item::Run(_) => {}
                }
            }
            assert_eq!(triggered, 1);
            assert_eq!(feed.items.len(), 31 + marks);
        });
    }

    #[gpui::test]
    fn the_header_shows_the_wired_agents_and_the_group(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        let Header::Channel { name, group, faces } =
            state.read_with(cx, |state, _cx| header(state))
        else {
            panic!("a surface draws a channel header");
        };
        assert_eq!(name.as_ref(), "General");
        assert_eq!(group, None);
        assert_eq!(faces.len(), 2);
        state.update(cx, |state, cx| state.create_group("Daily".into(), cx));
        cx.run_until_parked();
        let daily = state.read_with(cx, |state, _cx| state.groups()[0].id);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.file_channel(general, Some(daily), cx));
        cx.run_until_parked();
        let Header::Channel {
            name: _,
            group,
            faces: _,
        } = state.read_with(cx, |state, _cx| header(state))
        else {
            panic!("a surface draws a channel header");
        };
        assert_eq!(group.as_ref().map(|group| group.as_ref()), Some("Daily"));
    }

    #[gpui::test]
    fn selecting_another_surface_resets_the_list(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        let home = channel_named(&state, cx, "Smart Home");
        state.update(cx, |state, cx| state.select(home, cx));
        cx.run_until_parked();
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.items.len(), 13);
            assert_eq!(feed.list.item_count(), feed.items.len());
        });
    }

    #[gpui::test]
    fn a_sent_message_is_answered_over_the_socket(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state
                .send("Лисички появились, что приготовить?".to_string(), cx)
                .expect("the post is queued")
        });
        cx.run_until_parked();
        play(&mock, cx);
        state.read_with(cx, |state, _cx| {
            let messages = state.messages();
            assert_eq!(messages.len(), 32);
            let question = &messages[30];
            assert_eq!(question.author, Author::User);
            assert!(question.id.0 > 0, "the optimistic row took the daemon's id");
            assert_eq!(
                question.body,
                vec![Span::Text(
                    "Лисички появились, что приготовить?".to_string()
                )]
            );
            let answer = &messages[31];
            assert_eq!(answer.author, Author::Agent(AgentId(1)));
        });
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.item_count(), feed.items.len());
        });
    }

    #[gpui::test]
    fn a_failed_post_hands_the_text_back(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        mock.fail_next_call();
        state.update(cx, |state, cx| {
            state
                .send("не дойдёт".to_string(), cx)
                .expect("the post is queued")
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| assert_eq!(state.messages().len(), 30));
        assert_eq!(typed(&feed, cx), "не дойдёт");
    }

    fn runs(feed: &Entity<Feed>, cx: &mut VisualTestContext) -> Vec<RunView> {
        feed.read_with(cx, |feed, _cx| {
            let mut runs = Vec::new();
            for item in feed.items.iter() {
                match item {
                    Item::Run(run) => runs.push(run.clone()),
                    Item::Separator(_) => {}
                    Item::Unread(_) => {}
                    Item::Message(_, _) => {}
                    Item::Failed(_) => {}
                    Item::Quiet(_) => {}
                }
            }
            runs
        })
    }

    fn position(feed: &Entity<Feed>, cx: &mut VisualTestContext, wanted: &Wanted) -> usize {
        feed.read_with(cx, |feed, _cx| {
            for (index, item) in feed.items.iter().enumerate() {
                let found = match (item, wanted) {
                    (Item::Run(run), Wanted::Run(id)) => run.id.as_ref() == Some(id),
                    (Item::Message(message, _), Wanted::Text(text)) => {
                        crate::message::source(&message.body) == *text
                    }
                    (Item::Run(_), Wanted::Text(_)) => false,
                    (Item::Message(_, _), Wanted::Run(_)) => false,
                    (Item::Separator(_), _) => false,
                    (Item::Unread(_), _) => false,
                    (Item::Failed(_), _) => false,
                    (Item::Quiet(_), _) => false,
                };
                if found {
                    return index;
                }
            }
            panic!("the feed has no {wanted:?}")
        })
    }

    #[derive(Debug)]
    enum Wanted {
        Run(tuclaw_core::v3::RunId),
        Text(String),
    }

    #[gpui::test]
    fn the_reply_action_quotes_a_message_and_the_reply_links_back(cx: &mut TestAppContext) {
        let (mock, state, _feed, cx) = feed(cx);
        let quoted = state.read_with(cx, |state, _cx| {
            let messages = state.messages();
            let tuclaw_core::model::MessageId(raw) = messages[messages.len() - 3].id;
            raw
        });
        click(cx, format!("message-{quoted}-reply"));
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.replying().map(|message| message.id),
                Some(tuclaw_core::model::MessageId(quoted))
            )
        });
        assert!(cx.debug_bounds("composer-reply").is_some());
        state.update(cx, |state, cx| {
            state
                .send("About the first one".to_string(), cx)
                .expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        assert!(cx.debug_bounds("composer-reply").is_none());
        let reply = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if message.reply_to == Some(tuclaw_core::model::MessageId(quoted)) {
                    let tuclaw_core::model::MessageId(raw) = message.id;
                    found = Some(raw);
                }
            }
            found.expect("the reply is in the feed")
        });
        let link: &'static str = Box::leak(format!("message-{reply}-quote-link").into_boxed_str());
        assert!(
            cx.debug_bounds(link).is_some(),
            "the reply shows what it quotes"
        );
    }

    #[gpui::test]
    fn a_stopped_run_stays_where_it_started(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state
                .send("Find the release notes".to_string(), cx)
                .expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..4 {
            mock.step();
        }
        cx.run_until_parked();
        let started = runs(&feed, cx);
        let Some(run) = started[0].id.clone() else {
            panic!("the run started");
        };
        state.update(cx, |state, cx| state.interrupt(&run, cx));
        cx.run_until_parked();
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state
                .send("Never mind, what is the weather?".to_string(), cx)
                .expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        while mock.step() {}
        cx.run_until_parked();
        let stopped = runs(&feed, cx);
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].state, RunState::Interrupted);
        let first = position(&feed, cx, &Wanted::Text("Find the release notes".into()));
        let block = position(&feed, cx, &Wanted::Run(run));
        let second = position(
            &feed,
            cx,
            &Wanted::Text("Never mind, what is the weather?".into()),
        );
        assert!(
            first < block,
            "the stopped run follows the message before it"
        );
        assert!(block < second, "and stays above what came after it");
    }

    #[gpui::test]
    fn an_open_chain_is_a_line_under_its_message_that_opens_into_its_steps(
        cx: &mut TestAppContext,
    ) {
        let (mock, state, _feed, cx) = feed(cx);
        let anchor = state.read_with(cx, |state, _cx| {
            state.messages().last().expect("the page has messages").id
        });
        mock.update_chain(kitchen_chain(anchor));
        cx.run_until_parked();
        let line = cx
            .debug_bounds("chain-429")
            .expect("the chain line is drawn");
        let MessageId(raw) = anchor;
        let message: &'static str = format!("message-{raw}").leak();
        let row = cx.debug_bounds(message).expect("its message is drawn");
        assert!(
            row.contains(&line.center()),
            "the line sits in its message's row"
        );
        assert!(cx.debug_bounds("chain-429-step-430").is_none());
        cx.simulate_click(line.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        for step in [
            "chain-429-step-429",
            "chain-429-step-430",
            "chain-429-step-432",
        ] {
            assert!(cx.debug_bounds(step).is_some(), "{step} is listed");
        }
        let root = cx
            .debug_bounds("chain-429-step-429")
            .expect("the first step");
        let nested = cx
            .debug_bounds("chain-429-step-430")
            .expect("a step under it");
        assert!(
            nested.left() > root.left(),
            "steps under the first are indented"
        );
        let mut done = kitchen_chain(anchor);
        done.state = tuclaw_core::v3::ChainState::Closed;
        mock.update_chain(done);
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("chain-429").is_none(),
            "a closed chain leaves nothing"
        );
    }

    #[gpui::test]
    fn a_dropped_file_goes_out_alone_and_shows_under_its_message(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        let directory = std::env::temp_dir().join(format!("tuclaw-drop-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let notes = directory.join("notes.txt");
        std::fs::write(&notes, b"first line").unwrap();
        feed.update(cx, |feed, cx| {
            feed.composer
                .update(cx, |composer, cx| composer.add_paths(vec![notes], cx))
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("composer-file-0").is_some(),
            "the file is a chip"
        );
        let send = cx
            .debug_bounds("composer-send-feed")
            .expect("the send button");
        cx.simulate_click(send.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        play(&mock, cx);
        assert!(
            cx.debug_bounds("composer-file-0").is_none(),
            "the chips are cleared"
        );
        let (message, file) = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Some(attached) = message.attachments.first() {
                    found = Some((message.id, attached.id));
                }
            }
            found.expect("the post arrived with its file")
        });
        let MessageId(message) = message;
        let tuclaw_core::model::FileId(file) = file;
        let card: &'static str = format!("message-{message}-file-{file}").leak();
        assert!(cx.debug_bounds(card).is_some(), "the file card is drawn");
        std::fs::remove_dir_all(&directory).ok();
    }

    #[gpui::test]
    fn files_dragged_over_the_window_show_the_drop_target_until_dropped(cx: &mut TestAppContext) {
        let (_mock, _state, _feed, cx) = feed(cx);
        let directory = std::env::temp_dir().join(format!("tuclaw-drag-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let notes = directory.join("notes.txt");
        std::fs::write(&notes, b"first line").unwrap();
        let position = gpui::point(gpui::px(300.), gpui::px(300.));
        let entered = || gpui::FileDropEvent::Entered {
            position,
            paths: gpui::ExternalPaths(vec![notes.clone()].into()),
        };
        assert!(cx.debug_bounds("feed-drop").is_none());
        cx.simulate_event(entered());
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("feed-drop").is_some(),
            "dragging shows the drop target"
        );
        cx.simulate_event(gpui::FileDropEvent::Exited);
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("feed-drop").is_none(),
            "leaving the window hides it"
        );
        cx.simulate_event(entered());
        cx.run_until_parked();
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-drop").is_none(), "dropping hides it");
        assert!(
            cx.debug_bounds("composer-file-0").is_some(),
            "and attaches the file"
        );
        std::fs::remove_dir_all(&directory).ok();
    }

    #[gpui::test]
    fn a_refused_post_puts_the_files_back_with_the_reason(cx: &mut TestAppContext) {
        let (_mock, state, _feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state
                .send_draft(
                    crate::state::Draft {
                        body: "look".to_string(),
                        addressed: None,
                        files: vec![crate::files::Picked {
                            name: "huge.bin".to_string(),
                            bytes: vec![0; crate::files::LIMIT + 1],
                        }],
                    },
                    cx,
                )
                .expect("sent")
        });
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("composer-file-0").is_some(),
            "the file is back"
        );
        assert!(
            cx.debug_bounds("composer-files-error").is_some(),
            "the reason is shown"
        );
    }

    #[gpui::test]
    fn a_streaming_run_is_drawn_and_then_replaced_by_its_answer(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state.send("Лисички?".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        mock.step();
        cx.run_until_parked();
        let queued = runs(&feed, cx);
        assert_eq!(queued.len(), 1);
        assert_eq!(queued[0].state, RunState::Queued);
        assert_eq!(queued[0].id, None);
        for _ in 0..3 {
            mock.step();
        }
        cx.run_until_parked();
        let streaming = runs(&feed, cx);
        assert_eq!(streaming.len(), 1);
        assert_eq!(streaming[0].state, RunState::Running);
        assert_eq!(streaming[0].segment, "Посмотрю, ");
        let Some(tuclaw_core::v3::RunId(id)) = streaming[0].id.clone() else {
            panic!("a started run carries its id");
        };
        let selector: &'static str = format!("run-{id}").leak();
        assert!(cx.debug_bounds(selector).is_some(), "the run card is drawn");
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.item_count(), feed.items.len())
        });
        play(&mock, cx);
        assert!(runs(&feed, cx).is_empty());
        state.read_with(cx, |state, _cx| {
            let last = state.messages().last().expect("the answer arrived");
            assert_eq!(last.author, Author::Agent(AgentId(1)));
        });
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.item_count(), feed.items.len())
        });
    }

    #[gpui::test]
    fn a_post_joined_into_the_running_turn_leaves_one_run_card(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state.send("Chanterelles?".to_string(), cx).expect("queued")
        });
        mock.join_next_post();
        state.update(cx, |state, cx| {
            state.send("okay?".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..4 {
            mock.step();
        }
        cx.run_until_parked();
        assert_eq!(runs(&feed, cx).len(), 2);
        let mut queued = 2;
        while queued > 0 && mock.step() {
            cx.run_until_parked();
            queued = 0;
            for run in runs(&feed, cx) {
                if run.state == RunState::Queued {
                    queued += 1;
                }
            }
        }
        let working = runs(&feed, cx);
        assert_eq!(working.len(), 1);
        assert_eq!(working[0].state, RunState::Running);
        assert!(cx.debug_bounds("run-queued").is_none());
        play(&mock, cx);
        assert!(runs(&feed, cx).is_empty());
        assert!(cx.debug_bounds("run-queued").is_none());
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.item_count(), feed.items.len())
        });
    }

    #[gpui::test]
    fn the_live_run_of_a_surface_shows_its_steps(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let live = runs(&feed, cx);
        assert_eq!(live.len(), 1);
        assert_eq!(live[0].author, Author::Agent(AgentId(3)));
        let steps = &live[0].steps;
        assert_eq!(steps.len(), 3);
        assert_eq!(
            steps[0],
            Row::Thought {
                seq: 0,
                text: "Проверяю новые релизы.".to_string()
            }
        );
        let Row::Tool(call) = &steps[1] else {
            panic!("the second step is the tool, got {:?}", steps[1]);
        };
        assert_eq!(call.name, "WebFetch");
        assert_eq!(call.arg, "example.org/releases");
        assert_eq!(call.status, StepStatus::Ok);
        assert_eq!(
            steps[2],
            Row::Status {
                seq: 2,
                text: "compacting · context 91%".to_string()
            }
        );
        assert_eq!(live[0].segment, "Нашёл три новых релиза, ");
    }

    #[gpui::test]
    fn stop_interrupts_the_run_and_keeps_its_text(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = feed(cx);
        state.update(cx, |state, cx| {
            state.send("Лисички?".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..4 {
            mock.step();
        }
        cx.run_until_parked();
        let streaming = runs(&feed, cx);
        let Some(tuclaw_core::v3::RunId(id)) = streaming[0].id.clone() else {
            panic!("a started run carries its id");
        };
        let selector: &'static str = format!("run-stop-{id}").leak();
        let stop = cx
            .debug_bounds(selector)
            .expect("a working run offers Stop");
        cx.simulate_click(stop.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        assert_eq!(runs(&feed, cx)[0].state, RunState::Stopping);
        assert!(
            cx.debug_bounds(selector).is_none(),
            "Stop leaves once it is pressed"
        );
        let before = state.read_with(cx, |state, _cx| state.messages().len());
        play(&mock, cx);
        let stopped = runs(&feed, cx);
        assert_eq!(stopped.len(), 1);
        assert_eq!(stopped[0].state, RunState::Interrupted);
        assert_eq!(stopped[0].segment, "Посмотрю, ");
        state.read_with(cx, |state, _cx| assert_eq!(state.messages().len(), before));
    }

    fn folded_world() -> tuclaw_core::v3::Seed {
        let surfaces = serde_json::from_str(include_str!("../../core/testdata/v3/surfaces.json"))
            .expect("surfaces");
        let agents = serde_json::from_str(include_str!("../../core/testdata/v3/agents.json"))
            .expect("agents");
        let message = serde_json::json!({
            "id": 7, "surface_id": 1, "kind": "answer", "author": {"kind": "agent", "agent_id": 1},
            "text": "<details><summary>Thinking</summary>\n\n- checked the notes\n\n</details>\n\n## Готово\n\n- **лисички** со сливками\n- [рецепт](https://example.org)",
            "created_at": "2026-10-03T15:26:13Z"
        });
        tuclaw_core::v3::Seed {
            surfaces,
            agents,
            messages: vec![serde_json::from_value(message).expect("message")],
            runs: Vec::new(),
            media: Vec::new(),
            me: None,
            tasks: Vec::new(),
        }
    }

    #[gpui::test]
    fn a_thinking_fold_starts_collapsed_and_toggles(cx: &mut TestAppContext) {
        let (_mock, state) = crate::testing::seeded(cx, folded_world());
        let built = state.clone();
        let (_feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("message-7").is_some(),
            "the answer is drawn"
        );
        let toggle = cx.debug_bounds("thinking-7").expect("the fold is drawn");
        let collapsed = cx.debug_bounds("message-7").expect("drawn").size.height;
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert!(state.is_expanded(tuclaw_core::model::MessageId(7)))
        });
        let expanded = cx.debug_bounds("message-7").expect("drawn").size.height;
        assert!(expanded > collapsed, "{expanded:?} > {collapsed:?}");
        let toggle = cx
            .debug_bounds("thinking-7")
            .expect("the fold is still drawn");
        cx.simulate_click(toggle.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert!(!state.is_expanded(tuclaw_core::model::MessageId(7)))
        });
    }

    fn spoken_world() -> tuclaw_core::v3::Seed {
        let mut world = folded_world();
        let message = serde_json::json!({
            "id": 8, "surface_id": 1, "kind": "user", "author": {"kind": "user"},
            "text": "[Voice message]\nПоставь кроваво-красный везде.",
            "created_at": "2026-10-03T15:27:00Z",
            "attachments": [{"id": 5, "kind": "voice", "mime": "audio/mp4", "size_bytes": 1, "duration_ms": 2000}]
        });
        world
            .messages
            .push(serde_json::from_value(message).expect("message"));
        world.media.push(tuclaw_core::v3::SeedMedia {
            id: tuclaw_core::v3::AttachmentId(5),
            path: std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../core/testdata/v3/media/tone.m4a"),
        });
        world
    }

    #[gpui::test]
    fn the_play_button_plays_the_original_recording(cx: &mut TestAppContext) {
        let (_mock, state) = crate::testing::seeded(cx, spoken_world());
        let built = state.clone();
        let (_feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        cx.run_until_parked();
        let button = cx
            .debug_bounds("voice-8")
            .expect("the play button is drawn");
        cx.simulate_click(button.center(), gpui::Modifiers::default());
        cx.run_until_parked();
        let player = state.read_with(cx, |state, _cx| {
            state.player(tuclaw_core::model::MessageId(8))
        });
        let crate::state::Player::Playing { position: _, total } = player else {
            panic!("the click plays the recording, got {player:?}");
        };
        assert!((total.as_secs_f64() - 2.0).abs() < 0.1, "{total:?}");
        assert!(
            cx.debug_bounds("voice-7").is_none(),
            "a message without a recording has no player"
        );
    }

    fn separators(titles: &[&str]) -> Vec<Item> {
        let mut items = Vec::new();
        for title in titles {
            items.push(Item::Separator(SharedString::from(title.to_string())));
        }
        items
    }

    fn spliced(old: &[Item], new: &[Item]) -> Vec<(std::ops::Range<usize>, usize)> {
        let super::Changes {
            splices,
            remeasured,
        } = super::changes(old, new);
        assert!(remeasured.is_empty());
        splices
    }

    #[test]
    fn an_appended_item_is_one_splice_at_the_end() {
        let old = separators(&["a", "b"]);
        let new = separators(&["a", "b", "c"]);
        assert_eq!(spliced(&old, &new), vec![(2..2, 1)]);
    }

    #[test]
    fn prepended_history_is_one_splice_at_the_start() {
        let old = separators(&["c", "d"]);
        let new = separators(&["a", "b", "c", "d"]);
        assert_eq!(spliced(&old, &new), vec![(0..0, 2)]);
    }

    #[test]
    fn a_removed_item_is_spliced_out_where_it_was() {
        let old = separators(&["a", "b", "c"]);
        let new = separators(&["a", "c"]);
        assert_eq!(spliced(&old, &new), vec![(1..2, 0)]);
    }

    #[test]
    fn changes_apart_stay_apart_and_leave_the_middle_alone() {
        let old = separators(&["a", "b", "c"]);
        let new = separators(&["x", "a", "b", "c", "y"]);
        assert_eq!(spliced(&old, &new), vec![(0..0, 1), (3..3, 1)]);
    }

    #[test]
    fn a_reordered_item_is_removed_and_inserted() {
        let old = separators(&["a", "b"]);
        let new = separators(&["b", "a"]);
        assert_eq!(spliced(&old, &new), vec![(0..1, 0), (2..2, 1)]);
    }

    #[test]
    fn an_item_that_changed_in_place_is_remeasured_not_spliced() {
        let mut old = separators(&["a"]);
        old.push(Item::Unread(super::Fresh {
            replies: 1,
            posts: 0,
        }));
        let mut new = separators(&["a"]);
        new.push(Item::Unread(super::Fresh {
            replies: 2,
            posts: 0,
        }));
        let super::Changes {
            splices,
            remeasured,
        } = super::changes(&old, &new);
        assert!(splices.is_empty());
        assert_eq!(remeasured, vec![1]);
    }

    fn reading_message_75(
        cx: &mut TestAppContext,
        scenario: tuclaw_core::v3::Scenario,
    ) -> (
        MockTransport,
        Entity<AppState>,
        Entity<Feed>,
        &mut VisualTestContext,
    ) {
        let mut seed = crate::testing::long_world(120);
        let mut tasks: Vec<tuclaw_core::v3::Task> =
            serde_json::from_str(include_str!("../../core/testdata/v3/tasks.json")).expect("tasks");
        for task in &mut tasks {
            task.surface_id = Some(tuclaw_core::v3::SurfaceId(1));
        }
        seed.tasks = tasks;
        let (mock, state) = crate::testing::seeded_in(cx, seed, scenario);
        let built = state.clone();
        let (feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        cx.run_until_parked();
        feed.update(cx, |feed, _cx| {
            let mut index = None;
            for (position, item) in feed.items.iter().enumerate() {
                if super::key(item) == super::Key::Message(MessageId(75)) {
                    index = Some(position);
                }
            }
            feed.list.scroll_to(gpui::ListOffset {
                item_ix: index.expect("message 75 is on the first page"),
                offset_in_item: gpui::px(4.),
            });
        });
        state.update(cx, |state, _cx| state.set_following(false));
        cx.run_until_parked();
        assert_still_reading_message_75(&feed, &state, cx);
        (mock, state, feed, cx)
    }

    fn assert_still_reading_message_75(
        feed: &Entity<Feed>,
        state: &Entity<AppState>,
        cx: &mut VisualTestContext,
    ) {
        feed.read_with(cx, |feed, _cx| {
            let gpui::ListOffset {
                item_ix,
                offset_in_item,
            } = feed.list.logical_scroll_top();
            assert_eq!(
                feed.items.get(item_ix).map(super::key),
                Some(super::Key::Message(MessageId(75))),
                "the feed moved away from the message being read"
            );
            assert_eq!(offset_in_item, gpui::px(4.));
        });
        state.read_with(cx, |state, _cx| assert!(!state.following()));
    }

    #[gpui::test]
    fn an_automation_firing_leaves_a_scrolled_up_reader_in_place(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = reading_message_75(cx, tuclaw_core::v3::Scenario::default());
        let mut task = None;
        state.read_with(cx, |state, _cx| {
            task = state.tasks().first().map(|task| task.id.clone());
        });
        let task = task.expect("General has a task");
        for outcome in [
            tuclaw_core::v3::Outcome::Skipped,
            tuclaw_core::v3::Outcome::Failed,
        ] {
            mock.fire_task(&task, outcome);
            while mock.step() {}
            cx.run_until_parked();
            assert_still_reading_message_75(&feed, &state, cx);
        }
    }

    #[gpui::test]
    fn a_new_post_leaves_a_scrolled_up_reader_in_place(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = reading_message_75(cx, tuclaw_core::v3::Scenario::default());
        posted_by_jarvis(&mock, &state, cx, "Done, the file is in place.");
        assert_still_reading_message_75(&feed, &state, cx);
        let posted = MessageId(last_agent_message(&state, cx));
        feed.read_with(cx, |feed, _cx| {
            let Some(Item::Message(message, _trigger)) = feed.items.last() else {
                panic!("the post is the last item");
            };
            assert_eq!(message.id, posted);
        });
    }

    #[gpui::test]
    fn your_own_post_brings_a_scrolled_up_reader_to_the_end(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = reading_message_75(cx, tuclaw_core::v3::Scenario::default());
        state.update(cx, |state, cx| {
            state
                .send("Back to the newest.".to_string(), cx)
                .expect("the post goes out")
        });
        cx.run_until_parked();
        feed.read_with(cx, |feed, _cx| {
            assert_eq!(feed.list.logical_scroll_top().item_ix, feed.items.len());
        });
    }

    #[gpui::test]
    fn a_gap_refetch_leaves_a_scrolled_up_reader_in_place(cx: &mut TestAppContext) {
        let (mock, state, feed, cx) = reading_message_75(
            cx,
            tuclaw_core::v3::Scenario {
                gap_once: true,
                unavailable_once: false,
                no_public_address: false,
            },
        );
        mock.disconnect_all();
        cx.run_until_parked();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &crate::state::Link::Live)
        });
        assert_still_reading_message_75(&feed, &state, cx);
    }

    #[gpui::test]
    fn choosing_another_channel_opens_it_at_its_end(cx: &mut TestAppContext) {
        let (_mock, state, feed, cx) = feed(cx);
        cx.run_until_parked();
        feed.update(cx, |feed, _cx| {
            feed.list.scroll_to(gpui::ListOffset {
                item_ix: 0,
                offset_in_item: gpui::px(0.),
            })
        });
        state.update(cx, |state, _cx| state.set_following(false));
        let home = channel_named(&state, cx, "Smart Home");
        state.update(cx, |state, cx| state.select(home, cx));
        cx.run_until_parked();
        feed.read_with(cx, |feed, _cx| {
            assert!(!feed.items.is_empty());
            assert_eq!(feed.list.item_count(), feed.items.len());
            assert_eq!(feed.list.logical_scroll_top().item_ix, feed.items.len());
        });
    }

    #[gpui::test]
    fn the_day_index_stays_open_while_the_pointer_crosses_to_the_day_card(cx: &mut TestAppContext) {
        let mut seed = crate::testing::long_world(0);
        let midnight = crate::local::local(crate::local::now()).replace_time(time::Time::MIDNIGHT);
        for id in 1..=12 {
            let created = (midnight + time::Duration::minutes(60 - id * 5))
                .format(&time::format_description::well_known::Rfc3339)
                .expect("formats");
            let message = serde_json::json!({
                "id": 13 - id, "surface_id": 1, "kind": "user", "author": {"kind": "user"},
                "text": format!("question {id}"), "created_at": created
            });
            seed.messages
                .push(serde_json::from_value(message).expect("message"));
        }
        let (_mock, state) = crate::testing::seeded(cx, seed);
        let built = state.clone();
        let (_feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        cx.run_until_parked();
        let none = gpui::Modifiers::default();
        let column = cx
            .debug_bounds("feed-days")
            .expect("the day column is drawn");
        cx.simulate_mouse_move(column.center(), None, none);
        cx.run_until_parked();
        let panel = cx
            .debug_bounds("feed-day-panel")
            .expect("hovering the column opens the panel");
        let today = cx.debug_bounds("feed-day-row-13").expect("today has a row");
        cx.simulate_mouse_move(today.center(), None, none);
        cx.run_until_parked();
        let card = cx
            .debug_bounds("feed-day-card")
            .expect("hovering a day opens its card");
        let gap = gpui::point(panel.left() - gpui::px(4.), today.center().y);
        cx.simulate_mouse_move(gap, None, none);
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-day-panel").is_some());
        assert!(cx.debug_bounds("feed-day-card").is_some());
        cx.simulate_mouse_move(card.center(), None, none);
        cx.run_until_parked();
        let away = gpui::point(card.left() - gpui::px(40.), card.center().y);
        cx.simulate_mouse_move(away, None, none);
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-day-panel").is_some());
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(400));
        cx.run_until_parked();
        assert!(cx.debug_bounds("feed-day-panel").is_none());
        assert!(cx.debug_bounds("feed-day-card").is_none());
    }

    #[test]
    fn only_a_scroll_near_the_top_asks_for_older_messages() {
        let event = |start: usize, is_scrolled: bool| gpui::ListScrollEvent {
            visible_range: start..start + 10,
            count: 10,
            is_scrolled,
            is_following_tail: false,
        };
        assert!(super::near_top(&event(0, true)));
        assert!(super::near_top(&event(super::PREFETCH, true)));
        assert!(!super::near_top(&event(super::PREFETCH + 1, true)));
        assert!(!super::near_top(&event(0, false)));
    }

    #[gpui::test]
    fn loading_older_messages_keeps_the_visible_message_in_place(cx: &mut TestAppContext) {
        let (_mock, state) = crate::testing::seeded(cx, crate::testing::long_world(120));
        let built = state.clone();
        let (feed, cx) = cx.add_window_view(move |window, cx| Feed::new(built, window, cx));
        cx.run_until_parked();
        let anchored = tuclaw_core::model::MessageId(75);
        feed.update(cx, |feed, _cx| {
            let mut index = None;
            for (position, item) in feed.items.iter().enumerate() {
                if super::key(item) == super::Key::Message(anchored) {
                    index = Some(position);
                }
            }
            feed.list.scroll_to(gpui::ListOffset {
                item_ix: index.expect("message 75 is on the first page"),
                offset_in_item: gpui::px(4.),
            });
        });
        state.update(cx, |state, cx| state.load_older(cx));
        cx.run_until_parked();
        feed.read_with(cx, |feed, _cx| {
            let gpui::ListOffset {
                item_ix,
                offset_in_item,
            } = feed.list.logical_scroll_top();
            assert_eq!(
                feed.items.get(item_ix).map(super::key),
                Some(super::Key::Message(anchored))
            );
            assert_eq!(offset_in_item, gpui::px(4.));
            assert!(feed.items.len() > 100);
        });
    }
}
