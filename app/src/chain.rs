use gpui::{Div, FontWeight, SharedString, div, prelude::*, px};
use time::{Duration, OffsetDateTime};
use tuclaw_core::model::AgentId;

use crate::control::{AvatarSize, Face, avatar, row_button};
use crate::icon::{Glyph, icon};
use crate::people::People;
use crate::runlog::{Disclosure, OnDisclose};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChainKey(pub i64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    pub key: ChainKey,
    pub began: OffsetDateTime,
    pub asked_in: Option<String>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    pub id: i64,
    pub parent: Option<i64>,
    pub agent: AgentId,
    pub state: StepState,
    pub asked: OffsetDateTime,
    pub ended: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepState {
    Working,
    Waiting,
    Answered,
    Silent,
    Done,
    Failed,
    Cancelled,
    Unknown,
}

impl StepState {
    fn ended(self) -> bool {
        match self {
            StepState::Working => false,
            StepState::Waiting => false,
            StepState::Unknown => false,
            StepState::Answered => true,
            StepState::Silent => true,
            StepState::Done => true,
            StepState::Failed => true,
            StepState::Cancelled => true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub working: bool,
}

pub fn headline(chain: &Chain, people: &People, now: OffsetDateTime) -> String {
    let Some(root) = root(chain) else {
        return format!("Agents at work · {}", span(now - chain.began));
    };
    let asked = children(chain, root.id);
    let mut answered = 0;
    for step in &asked {
        match step.state {
            StepState::Answered => answered += 1,
            StepState::Silent => answered += 1,
            StepState::Done => answered += 1,
            StepState::Working => {}
            StepState::Waiting => {}
            StepState::Failed => {}
            StepState::Cancelled => {}
            StepState::Unknown => {}
        }
    }
    let agents = match asked.len() {
        1 => "1 agent".to_string(),
        count => format!("{count} agents"),
    };
    let place = match &chain.asked_in {
        Some(channel) => format!(" in #{channel}"),
        None => String::new(),
    };
    format!(
        "{} asked {agents}{place} · {answered} answered · {}",
        name(root.agent, people),
        span(now - chain.began)
    )
}

pub fn status(chain: &Chain, step: &Step, people: &People, now: OffsetDateTime) -> Status {
    let took = |ended: Option<OffsetDateTime>| match ended {
        Some(ended) => format!(" · {}", span(ended - step.asked)),
        None => String::new(),
    };
    let text = match step.state {
        StepState::Working => {
            return Status {
                text: format!("working · {}", span(now - step.asked)),
                working: true,
            };
        }
        StepState::Waiting => waits(chain, step, people),
        StepState::Answered => format!("answered{}", took(step.ended)),
        StepState::Silent => format!("nothing to add{}", took(step.ended)),
        StepState::Done => format!("done{}", took(step.ended)),
        StepState::Failed => format!("failed{}", took(step.ended)),
        StepState::Cancelled => "cancelled".to_string(),
        StepState::Unknown => String::new(),
    };
    Status {
        text,
        working: false,
    }
}

fn waits(chain: &Chain, step: &Step, people: &People) -> String {
    let under = children(chain, step.id);
    let mut pending = Vec::new();
    for child in &under {
        if !child.state.ended() {
            pending.push(*child);
        }
    }
    match pending.as_slice() {
        [] => "waiting".to_string(),
        [only] => format!("waits for {}", name(only.agent, people)),
        more => format!("waits for {} of {}", more.len(), under.len()),
    }
}

pub fn span(duration: Duration) -> String {
    let seconds = duration.whole_seconds().max(0);
    if seconds < 60 {
        return format!("{seconds} s");
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes} min");
    }
    match minutes % 60 {
        0 => format!("{} h", minutes / 60),
        rest => format!("{} h {rest} min", minutes / 60),
    }
}

fn root(chain: &Chain) -> Option<&Step> {
    let mut found = None;
    for step in &chain.steps {
        if step.parent.is_none() {
            found = Some(step);
            break;
        }
    }
    found
}

fn children(chain: &Chain, parent: i64) -> Vec<&Step> {
    let mut under = Vec::new();
    for step in &chain.steps {
        if step.parent == Some(parent) {
            under.push(step);
        }
    }
    under
}

fn name(agent: AgentId, people: &People) -> String {
    match people.agent(agent) {
        Some(known) => known.name.clone(),
        None => "An agent".to_string(),
    }
}

pub enum Fold {
    Closed,
    Open,
}

pub fn render(
    chain: &Chain,
    fold: Fold,
    people: &People,
    now: OffsetDateTime,
    on_disclose: OnDisclose,
) -> Div {
    let ChainKey(raw) = chain.key;
    let key = chain.key;
    let glyph = match fold {
        Fold::Closed => Glyph::Closed,
        Fold::Open => Glyph::Open,
    };
    let line = row_button(format!("chain-{raw}"))
        .self_start()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(theme::text_muted())
        .on_click(move |_event, window, cx| on_disclose(Disclosure::Chain(key), window, cx))
        .child(icon(glyph, px(12.), theme::text_muted()))
        .child(SharedString::from(headline(chain, people, now)));
    let Fold::Open = fold else {
        return div().flex().flex_col().pt(px(2.)).child(line);
    };
    let mut card = div()
        .self_start()
        .flex()
        .flex_col()
        .gap(px(8.))
        .max_w(px(520.))
        .w_full()
        .mt(px(2.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::border())
        .child(line);
    if let Some(root) = root(chain) {
        card = card.child(branch(chain, root, people, now));
    }
    card
}

fn branch(chain: &Chain, step: &Step, people: &People, now: OffsetDateTime) -> Div {
    let mut column = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(step_row(chain, step, people, now));
    let under = children(chain, step.id);
    if under.is_empty() {
        return column;
    }
    let mut nested = div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .ml(px(11.))
        .pl(px(14.))
        .border_l_1()
        .border_color(theme::border());
    for child in under {
        nested = nested.child(branch(chain, child, people, now));
    }
    column = column.child(nested);
    column
}

fn step_row(chain: &Chain, step: &Step, people: &People, now: OffsetDateTime) -> Div {
    let ChainKey(raw) = chain.key;
    let selector = format!("chain-{raw}-step-{}", step.id);
    let known = people.agent(step.agent);
    let face = match known {
        Some(known) => Face {
            initials: SharedString::from(known.initials.clone()),
            color: theme::agent_chip(known.sort_index as usize),
            picture: people.picture(known.picture.as_ref()),
        },
        None => Face {
            initials: SharedString::new_static("?"),
            color: theme::status_idle(),
            picture: None,
        },
    };
    let ended = step.state.ended();
    let Status { text, working } = status(chain, step, people, now);
    let mut state = div()
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(if working {
            theme::text_primary()
        } else {
            theme::text_muted()
        });
    if working {
        state = state.child(div().size(px(7.)).rounded_full().bg(theme::status_busy()));
    }
    div()
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap(px(8.))
        .child(avatar(face, AvatarSize::Row))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(13.5))
                .font_weight(if ended {
                    FontWeight::NORMAL
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(if ended {
                    theme::text_muted()
                } else {
                    theme::text_primary()
                })
                .child(SharedString::from(name(step.agent, people))),
        )
        .child(state.child(SharedString::from(text)))
}

#[cfg(test)]
mod tests {
    use time::macros::datetime;
    use tuclaw_core::model::{Agent, AgentId, AgentStatus};

    use super::*;
    use crate::people::{Gallery, Me};

    fn agent(id: i64, name: &str) -> Agent {
        Agent {
            id: AgentId(id),
            name: name.to_string(),
            initials: name[..1].to_uppercase(),
            role: String::new(),
            status: AgentStatus::Idle,
            sort_index: id,
            picture: None,
        }
    }

    fn step(id: i64, parent: Option<i64>, agent: i64, state: StepState, minute: u8) -> Step {
        let asked = datetime!(2026-11-30 12:15:00 UTC) + Duration::seconds(i64::from(minute) * 10);
        let ended = if state.ended() {
            Some(asked + Duration::seconds(40))
        } else {
            None
        };
        Step {
            id,
            parent,
            agent: AgentId(agent),
            state,
            asked,
            ended,
        }
    }

    fn kitchen() -> Chain {
        Chain {
            key: ChainKey(429),
            began: datetime!(2026-11-30 12:15:00 UTC),
            asked_in: Some("kitchen".to_string()),
            steps: vec![
                step(429, None, 1, StepState::Waiting, 0),
                step(430, Some(429), 2, StepState::Answered, 1),
                step(431, Some(429), 3, StepState::Silent, 2),
                step(432, Some(429), 4, StepState::Working, 3),
            ],
        }
    }

    fn with_people<T>(check: impl FnOnce(&People) -> T) -> T {
        let agents = vec![
            agent(1, "Jarvis"),
            agent(2, "media_review"),
            agent(3, "magnet_feed"),
            agent(4, "allspeak"),
        ];
        let me = Me::default();
        let gallery = Gallery::default();
        let people = People {
            agents: &agents,
            directory: &[],
            me: &me,
            gallery: &gallery,
        };
        check(&people)
    }

    #[test]
    fn the_headline_counts_the_asked_agents_and_the_answers() {
        let now = datetime!(2026-11-30 12:18:10 UTC);
        let text = with_people(|people| headline(&kitchen(), people, now));
        assert_eq!(
            text,
            "Jarvis asked 3 agents in #kitchen · 2 answered · 3 min"
        );
    }

    #[test]
    fn each_step_says_where_it_is() {
        let chain = kitchen();
        let now = datetime!(2026-11-30 12:16:20 UTC);
        let texts = with_people(|people| {
            let mut texts = Vec::new();
            for step in &chain.steps {
                texts.push(status(&chain, step, people, now));
            }
            texts
        });
        let plain = |text: &str| Status {
            text: text.to_string(),
            working: false,
        };
        assert_eq!(
            texts,
            vec![
                plain("waits for allspeak"),
                plain("answered · 40 s"),
                plain("nothing to add · 40 s"),
                Status {
                    text: "working · 50 s".to_string(),
                    working: true
                },
            ]
        );
    }

    #[test]
    fn a_wide_wait_counts_what_is_left() {
        let mut chain = kitchen();
        chain
            .steps
            .push(step(433, Some(429), 2, StepState::Working, 4));
        let now = datetime!(2026-11-30 12:16:20 UTC);
        let text = with_people(|people| status(&chain, &chain.steps[0], people, now).text);
        assert_eq!(text, "waits for 2 of 4");
    }

    #[test]
    fn spans_read_in_seconds_minutes_and_hours() {
        assert_eq!(span(Duration::seconds(40)), "40 s");
        assert_eq!(span(Duration::seconds(185)), "3 min");
        assert_eq!(span(Duration::minutes(60)), "1 h");
        assert_eq!(span(Duration::minutes(84)), "1 h 24 min");
        assert_eq!(span(Duration::seconds(-3)), "0 s");
    }
}
