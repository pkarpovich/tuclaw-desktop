use gpui::{
    Anchor, AnyElement, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, div, px,
};
use gpui_kit::base::{Button, Popover};
use time::OffsetDateTime;
use tuclaw_core::model::ChannelId;
use tuclaw_core::v3;

use crate::control::{Face, Size, Tone, action, avatar, button, row_button};
use crate::icon::{Glyph, icon};
use crate::settings_panel::menu_frame;
use crate::state::AppState;
use crate::{link, local, theme};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Invites {
    pub channel: Option<ChannelId>,
    pub making: bool,
    pub made: Option<v3::NewInvite>,
    pub open: v3::Invites,
    pub error: Option<String>,
    pub load_error: Option<String>,
}

impl Invites {
    pub fn link(&self) -> Option<&str> {
        let made = self.made.as_ref()?;
        for invite in &self.open.invites {
            if invite.id == made.id {
                return Some(&made.url);
            }
        }
        None
    }
}

struct Visitor {
    guest: v3::Guest,
    name: SharedString,
    face: Face,
}

pub fn created(at: OffsetDateTime, now: OffsetDateTime) -> String {
    if (now - at).whole_minutes() < 1 {
        return "Created just now".to_string();
    }
    format!("Created {}", local::when(at, now))
}

pub fn expires(at: OffsetDateTime, now: OffsetDateTime) -> String {
    let left = (at - now).whole_seconds();
    if left <= 0 {
        return "expired".to_string();
    }
    let minutes = left.div_euclid(60) + i64::from(left.rem_euclid(60) > 0);
    if minutes < 60 {
        return format!("expires in {minutes} min");
    }
    let hours = minutes.div_euclid(60) + i64::from(minutes.rem_euclid(60) > 0);
    format!("expires in {hours} h")
}

pub fn presence(guest: &v3::Guest, now: OffsetDateTime) -> String {
    let joined = local::when(guest.joined_at, now);
    if guest.connected {
        return format!("connected · joined {joined}");
    }
    format!(
        "last seen {} · joined {joined}",
        local::when(guest.last_seen_at, now)
    )
}

pub fn opener(
    entity: &Entity<AppState>,
    channel: ChannelId,
    name: &str,
    cx: &gpui::App,
) -> AnyElement {
    let state = entity.read(cx);
    let invites = state.invites().clone();
    let people = state.people();
    let mut visitors = Vec::new();
    for guest in &invites.open.guests {
        let agent = link::agent_id(guest.agent_id);
        let Some(known) = people.agent(agent) else {
            continue;
        };
        visitors.push(Visitor {
            guest: guest.clone(),
            name: SharedString::from(known.name.clone()),
            face: Face {
                initials: SharedString::from(known.initials.clone()),
                color: theme::agent_chip(known.sort_index as usize),
                picture: people.picture(known.picture.as_ref()),
            },
        });
    }
    let name = name.to_string();
    let content = entity.clone();
    let opening = entity.clone();
    let ChannelId(raw) = channel;
    Popover::new(SharedString::from(format!("bar-invite-{raw}")))
        .anchor(Anchor::TopLeft)
        .offset(px(6.))
        .on_open_change(move |open, _window, cx| {
            if *open {
                opening.update(cx, |state, cx| state.open_invites(channel, cx));
            }
        })
        .trigger(
            button("bar-invite-trigger")
                .accessibility_label("Invite an agent")
                .flex_none()
                .ml(px(6.))
                .size(px(28.))
                .rounded(px(7.))
                .hover(|style| style.bg(theme::accent_soft()))
                .child(icon(Glyph::Invite, px(16.), theme::text_label())),
        )
        .content(move |_popover, _window, _cx| panel(invites, visitors, &name, &content))
        .into_any_element()
}

fn panel(
    invites: Invites,
    visitors: Vec<Visitor>,
    channel: &str,
    entity: &Entity<AppState>,
) -> Div {
    let now = local::now();
    let mut head = section().gap(px(10.)).child(
        div()
            .flex()
            .flex_col()
            .gap(px(3.))
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Invite an agent"),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme::text_secondary())
                    .child(format!(
                        "Give the link to a Claude session. It joins #{channel} as an agent and sees only this channel."
                    )),
            ),
    );
    if let Some(link) = invites.link() {
        head = head.child(copied(link, entity));
    }
    if let Some(error) = invites.error.as_ref().or(invites.load_error.as_ref()) {
        head = head.child(
            div()
                .debug_selector(|| "bar-invite-error".to_string())
                .text_size(px(12.))
                .text_color(theme::accent())
                .child(error.clone()),
        );
    }
    let maker = entity.clone();
    let label = if invites.making {
        "Making a link…"
    } else {
        "Copy a new link"
    };
    head = head.child(
        div().flex().child(
            action("bar-invite-new", Tone::Solid, Size::Large)
                .on_click(move |_event, _window, cx| {
                    maker.update(cx, |state, cx| state.create_invite(cx));
                })
                .child(icon(Glyph::Link, px(13.), theme::card()))
                .child(label),
        ),
    );
    let mut frame = menu_frame()
        .debug_selector(|| "bar-invite-panel".to_string())
        .w(px(370.))
        .p(px(0.))
        .gap(px(0.))
        .text_color(theme::text_primary())
        .child(head);
    if !invites.open.invites.is_empty() {
        let mut rows = listed("Unused links");
        for invite in &invites.open.invites {
            rows = rows.child(invite_row(invite, now, entity));
        }
        frame = frame.child(rows);
    }
    if !visitors.is_empty() {
        let mut rows = listed("Guests here");
        for visitor in visitors {
            rows = rows.child(visitor_row(visitor, now, entity));
        }
        frame = frame.child(rows);
    }
    frame
}

fn section() -> Div {
    div().flex().flex_col().px(px(14.)).py(px(13.))
}

fn listed(title: &'static str) -> Div {
    section()
        .gap(px(9.))
        .border_t_1()
        .border_color(theme::hairline())
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_label())
                .child(title),
        )
}

fn copied(link: &str, entity: &Entity<AppState>) -> Button {
    let copier = entity.clone();
    row_button("bar-invite-link")
        .accessibility_label("Copy the link again")
        .w_full()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .rounded(px(8.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::voice_card())
        .on_click(move |_event, _window, cx| {
            copier.update(cx, |state, cx| state.copy_invite(cx));
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .truncate()
                .text_size(px(12.))
                .font_family(crate::runlog::MONO)
                .text_color(theme::ink_soft())
                .child(link.to_string()),
        )
        .child(icon(Glyph::Done, px(12.), theme::automation_ink()))
        .child(
            div()
                .flex_none()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::automation_ink())
                .child("Copied"),
        )
}

fn invite_row(invite: &v3::Invite, now: OffsetDateTime, entity: &Entity<AppState>) -> Div {
    let v3::InviteId(raw) = invite.id;
    let id = invite.id;
    let revoker = entity.clone();
    row(
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(24.))
            .rounded(px(7.))
            .bg(theme::sunken())
            .child(icon(Glyph::Link, px(12.), theme::text_secondary())),
        created(invite.created_at, now),
        expires(invite.expires_at, now),
    )
    .child(
        action(
            format!("bar-invite-{raw}-revoke"),
            Tone::Outline,
            Size::Small,
        )
        .py(px(4.))
        .text_color(theme::accent())
        .on_click(move |_event, _window, cx| {
            revoker.update(cx, |state, cx| state.revoke_invite(id, cx));
        })
        .child("Revoke"),
    )
}

fn visitor_row(visitor: Visitor, now: OffsetDateTime, entity: &Entity<AppState>) -> Div {
    let Visitor { guest, name, face } = visitor;
    let v3::AgentId(raw) = guest.agent_id;
    let agent = guest.agent_id;
    let remover = entity.clone();
    row(
        avatar(face, crate::control::AvatarSize::Row),
        name.to_string(),
        presence(&guest, now),
    )
    .child(
        action(
            format!("bar-guest-{raw}-remove"),
            Tone::Outline,
            Size::Small,
        )
        .py(px(4.))
        .text_color(theme::accent())
        .on_click(move |_event, _window, cx| {
            remover.update(cx, |state, cx| state.remove_guest(agent, cx));
        })
        .child("Remove"),
    )
}

fn row(lead: impl IntoElement, title: String, detail: String) -> Div {
    div().flex().items_center().gap(px(10.)).child(lead).child(
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .child(div().truncate().text_size(px(13.)).child(title))
            .child(
                div()
                    .truncate()
                    .text_size(px(11.5))
                    .text_color(theme::text_label())
                    .child(detail),
            ),
    )
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use time::macros::datetime;
    use tuclaw_core::v3::{AgentId, Guest, MockTransport, Scenario, SurfaceId};

    use super::{created, expires, presence};
    use crate::shell::Shell;
    use crate::state::AppState;
    use crate::testing::{mocked, play};

    #[test]
    fn a_link_says_how_old_it_is_and_how_long_it_lives() {
        let now = datetime!(2026-12-31 20:00 UTC);
        assert_eq!(
            created(datetime!(2026-12-31 19:59:30 UTC), now),
            "Created just now"
        );
        assert!(created(datetime!(2026-12-30 19:00 UTC), now).starts_with("Created yesterday"));
        assert_eq!(
            expires(datetime!(2027-01-02 20:00 UTC), now),
            "expires in 48 h"
        );
        assert_eq!(
            expires(datetime!(2026-12-31 21:00:01 UTC), now),
            "expires in 2 h"
        );
        assert_eq!(
            expires(datetime!(2026-12-31 20:09:10 UTC), now),
            "expires in 10 min"
        );
        assert_eq!(expires(now, now), "expired");
    }

    #[test]
    fn a_guest_is_connected_or_was_seen() {
        let now = datetime!(2026-12-31 20:00 UTC);
        let mut guest = Guest {
            agent_id: AgentId(7),
            joined_at: datetime!(2026-12-31 19:00 UTC),
            last_seen_at: datetime!(2026-12-31 19:30 UTC),
            connected: true,
        };
        assert!(presence(&guest, now).starts_with("connected · joined "));
        guest.connected = false;
        assert!(presence(&guest, now).starts_with("last seen "));
    }

    fn opened(
        cx: &mut TestAppContext,
        scenario: Scenario,
    ) -> (MockTransport, Entity<AppState>, &mut VisualTestContext) {
        let (mock, state) = mocked(cx, scenario);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        click(cx, "bar-invite-trigger");
        (mock, state, cx)
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn clipboard(cx: &mut VisualTestContext) -> Option<String> {
        cx.read_from_clipboard().and_then(|item| item.text())
    }

    #[gpui::test]
    fn a_new_link_is_copied_listed_and_revoked(cx: &mut TestAppContext) {
        let (_mock, state, cx) = opened(cx, Scenario::default());
        assert!(cx.debug_bounds("bar-invite-panel").is_some());
        assert!(cx.debug_bounds("bar-invite-link").is_none());
        click(cx, "bar-invite-new");
        let copied = clipboard(cx).expect("the link is on the clipboard");
        assert!(copied.contains("/join#"));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("other".to_string()));
        click(cx, "bar-invite-link");
        assert_eq!(clipboard(cx), Some(copied));
        click(cx, "bar-invite-1-revoke");
        assert!(cx.debug_bounds("bar-invite-1-revoke").is_none());
        assert!(cx.debug_bounds("bar-invite-link").is_none());
        state.read_with(cx, |state, _cx| assert_eq!(state.invites().error, None));
    }

    #[gpui::test]
    fn a_guest_that_joins_shows_up_and_can_be_removed(cx: &mut TestAppContext) {
        let (mock, state, cx) = opened(cx, Scenario::default());
        click(cx, "bar-invite-new");
        let AgentId(guest) = mock.guest_joins(SurfaceId(1), "hub");
        play(&mock, cx);
        assert!(cx.debug_bounds("bar-invite-link").is_none(), "it is used");
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.invites().open.guests.len(), 1);
            let mut known = false;
            for agent in state.agents() {
                known |= agent.name == "hub";
            }
            assert!(known, "an unknown agent of a surface is fetched");
        });
        let selector = format!("bar-guest-{guest}-remove").leak();
        click(cx, selector);
        play(&mock, cx);
        assert!(cx.debug_bounds(selector).is_none());
    }

    #[gpui::test]
    fn a_refused_link_shows_the_reason(cx: &mut TestAppContext) {
        let scenario = Scenario {
            no_public_address: true,
            ..Scenario::default()
        };
        let (_mock, state, cx) = opened(cx, scenario);
        click(cx, "bar-invite-new");
        assert!(cx.debug_bounds("bar-invite-error").is_some());
        state.read_with(cx, |state, _cx| {
            assert!(!state.invites().making);
            assert!(
                state
                    .invites()
                    .error
                    .as_deref()
                    .is_some_and(|error| error.contains("no public address"))
            );
        });
    }

    #[gpui::test]
    fn a_failed_agent_list_is_read_again_for_a_present_guest(cx: &mut TestAppContext) {
        let (mock, _state, cx) = opened(cx, Scenario::default());
        let AgentId(guest) = mock.guest_joins(SurfaceId(1), "hub");
        mock.fail_next_call();
        play(&mock, cx);
        let selector = format!("bar-guest-{guest}-remove").leak();
        assert!(cx.debug_bounds(selector).is_some());
    }

    #[gpui::test]
    fn a_failed_load_is_forgotten_after_a_good_one(cx: &mut TestAppContext) {
        let (mock, state, cx) = opened(cx, Scenario::default());
        click(cx, "bar-invite-trigger");
        mock.fail_next_call();
        click(cx, "bar-invite-trigger");
        assert!(cx.debug_bounds("bar-invite-error").is_some());
        mock.guest_joins(SurfaceId(1), "hub");
        play(&mock, cx);
        assert!(cx.debug_bounds("bar-invite-error").is_none());
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.invites().open.guests.len(), 1);
        });
    }

    #[gpui::test]
    fn a_guest_is_offered_no_other_channel(cx: &mut TestAppContext) {
        let (mock, state, cx) = opened(cx, Scenario::default());
        let guest = mock.guest_joins(SurfaceId(1), "hub");
        play(&mock, cx);
        state.read_with(cx, |state, _cx| {
            assert!(
                state
                    .joinable_topics(crate::link::agent_id(guest))
                    .is_empty()
            );
        });
    }
}
