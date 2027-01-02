use gpui::{
    Anchor, AnyElement, Context, Div, Entity, FontWeight, Hsla, IntoElement, Render, SharedString,
    Subscription, Window, div, phi, prelude::*, px,
};
use gpui_kit::base::Popover;
use gpui_kit::base::input::{Input, InputEvent, InputState};
use tuclaw_core::model::{AgentId, ChannelId};
use tuclaw_core::v3::{self, Role, WiringChange};

use crate::agent_settings::{Saving, Toast};
use crate::control::{self, AvatarSize, Size, Tone, action, avatar, button, row_button};
use crate::form::{field_frame, label, saving_label};
use crate::icon::{Glyph, icon};
use crate::link;
use crate::people::People;
use crate::settings_panel::{cell_label, face_of, menu_frame, settings_button, toast_bar};
use crate::state::AppState;
use crate::theme;

pub struct ChannelPanel {
    state: Entity<AppState>,
    channel: ChannelId,
    name: Entity<InputState>,
    find: Entity<InputState>,
    pick: Option<Pick>,
    step: ArchiveStep,
    _subscriptions: Vec<Subscription>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Pick {
    agent: AgentId,
    role: Role,
    listens: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArchiveStep {
    Idle,
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Member {
    pub agent: AgentId,
    pub name: String,
    pub ident: String,
    pub listens: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Members {
    pub lead: Option<Member>,
    pub mentions: Vec<Member>,
}

pub fn members(surface: &v3::Surface, directory: &[v3::Agent]) -> Members {
    let mut members = Members::default();
    for wiring in &surface.agents {
        let mut known = None;
        for agent in directory {
            if agent.id == wiring.agent_id {
                known = Some(agent);
            }
        }
        let Some(agent) = known else {
            continue;
        };
        let member = Member {
            agent: link::agent_id(agent.id),
            name: agent.name.clone(),
            ident: agent.ident.clone(),
            listens: wiring.listens,
        };
        match wiring.role {
            Role::Lead => members.lead = Some(member),
            Role::Mention => members.mentions.push(member),
            Role::Unknown => members.mentions.push(member),
        }
    }
    members
}

pub fn candidates<'a>(
    surface: &v3::Surface,
    directory: &'a [v3::Agent],
    query: &str,
) -> Vec<&'a v3::Agent> {
    let query = query.trim().to_lowercase();
    let mut found = Vec::new();
    for agent in directory {
        if agent.archived_at.is_some() || agent.guest {
            continue;
        }
        let mut wired = false;
        for wiring in &surface.agents {
            if wiring.agent_id == agent.id {
                wired = true;
            }
        }
        if wired {
            continue;
        }
        let matches = query.is_empty()
            || agent.name.to_lowercase().contains(&query)
            || agent.ident.to_lowercase().contains(&query);
        if matches {
            found.push(agent);
        }
    }
    found
}

impl ChannelPanel {
    pub fn new(
        state: Entity<AppState>,
        channel: ChannelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ChannelPanel {
        let current = match surface_of(state.read(cx), channel) {
            Some(surface) => surface.name.clone(),
            None => String::new(),
        };
        let name = cx.new(|cx| {
            control::field(InputState::new(window, cx), cx)
                .default_value(current)
                .placeholder("Channel name")
        });
        let find = cx
            .new(|cx| control::field(InputState::new(window, cx), cx).placeholder("Find an agent"));
        let subscriptions = vec![
            cx.subscribe_in(&name, window, Self::on_name),
            cx.observe(&state, |_panel, _state, cx| cx.notify()),
            cx.observe(&find, |_panel, _input, cx| cx.notify()),
        ];
        ChannelPanel {
            state,
            channel,
            name,
            find,
            pick: None,
            step: ArchiveStep::Idle,
            _subscriptions: subscriptions,
        }
    }

    pub fn channel(&self) -> ChannelId {
        self.channel
    }

    fn on_name(
        &mut self,
        _input: &Entity<InputState>,
        event: &InputEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            InputEvent::Blur => self.save_name(cx),
            InputEvent::PressEnter {
                secondary: _,
                shift: _,
            } => self.save_name(cx),
            InputEvent::Change => {}
            InputEvent::Focus => {}
        }
    }

    fn save_name(&mut self, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        let channel = self.channel;
        let unchanged = match surface_of(self.state.read(cx), channel) {
            Some(surface) => surface.name == name,
            None => true,
        };
        if unchanged {
            return;
        }
        self.state
            .update(cx, |state, cx| state.rename_channel(channel, name, cx));
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        let Some(Pick {
            agent,
            role,
            listens,
        }) = self.pick.take()
        else {
            return;
        };
        let surface = link::surface_id(self.channel);
        self.state.update(cx, |state, cx| {
            state.add_to_channel(agent, surface, WiringChange { role, listens }, cx)
        });
        cx.notify();
    }

    fn header(&self, name: &str, saving: &Saving, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .px(px(16.))
            .py(px(12.))
            .border_b_1()
            .border_color(theme::hairline())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w(px(0.))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Channel settings"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme::text_muted())
                            .child(SharedString::from(format!("#{name}"))),
                    ),
            )
            .child(div().flex_1())
            .child(saving_label(saving))
            .child(
                button("channel-settings-close")
                    .accessibility_label("Close the channel settings")
                    .p(px(4.))
                    .rounded(px(6.))
                    .hover(|style| style.bg(theme::sunken()))
                    .on_click(cx.listener(|panel, _event, _window, cx| {
                        panel
                            .state
                            .update(cx, |state, cx| state.close_inspector(cx));
                    }))
                    .child(icon(Glyph::Close, px(14.), theme::text_secondary())),
            )
    }

    fn name_field(&self, topic: &str) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("Name"))
            .child(
                field_frame(false)
                    .id("channel-settings-name")
                    .debug_selector(|| "channel-settings-name".to_string())
                    .text_size(px(13.))
                    .child(Input::new(&self.name)),
            )
            .child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .child(SharedString::from(name_hint(topic))),
            )
    }

    fn group_field(&self, current: Option<v3::GroupId>, groups: &[v3::Group]) -> Div {
        let channel = self.channel;
        let state = self.state.clone();
        let mut title = "No group".to_string();
        let mut choices = vec![(None, "No group".to_string())];
        for group in groups {
            if Some(group.id) == current {
                title = link::group_title(group);
            }
            choices.push((Some(group.id), link::group_title(group)));
        }
        let menu = Popover::new("channel-settings-group")
            .anchor(Anchor::TopLeft)
            .offset(px(4.))
            .trigger(
                row_button("channel-settings-group-trigger")
                    .w_full()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(7.))
                    .rounded(px(8.))
                    .bg(theme::field())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(13.))
                    .child(div().flex_1().child(SharedString::from(title)))
                    .child(icon(Glyph::Open, px(13.), theme::text_secondary())),
            )
            .content(move |_popover, _window, cx| {
                let popover = cx.entity();
                let mut menu = menu_frame().w(px(250.));
                for (index, (group, title)) in choices.iter().enumerate() {
                    let state = state.clone();
                    let popover = popover.clone();
                    let group = *group;
                    menu = menu.child(
                        row_button(format!("channel-settings-group-{index}"))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .text_size(px(12.5))
                            .hover(|style| style.bg(theme::sunken()))
                            .on_click(move |_event, window, cx| {
                                state
                                    .update(cx, |state, cx| state.file_channel(channel, group, cx));
                                popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                            })
                            .child(SharedString::from(title.clone())),
                    );
                }
                menu
            });
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(label("Group"))
            .child(menu)
    }

    fn agents(
        &self,
        members: Members,
        offer: Vec<v3::Agent>,
        people: &People,
        channel: &str,
        panel: Entity<ChannelPanel>,
    ) -> Div {
        let Members { lead, mentions } = members;
        let count = mentions.len() + usize::from(lead.is_some());
        let lead_name = lead.as_ref().map(|lead| lead.name.clone());
        let mut section = div().flex().flex_col().gap(px(8.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(13.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Agents"),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(count.to_string()),
                )
                .child(div().flex_1())
                .child(self.add_agent(offer, people, lead_name.clone(), panel)),
        );
        if count == 0 {
            return section.child(
                div()
                    .debug_selector(|| "channel-settings-empty".to_string())
                    .px(px(12.))
                    .py(px(14.))
                    .rounded(px(9.))
                    .bg(theme::sunken())
                    .text_size(px(12.5))
                    .text_color(theme::text_secondary())
                    .child(
                        "No agents here yet. Add one, or create a new agent in the Telegram chat.",
                    ),
            );
        }
        if let Some(lead) = lead {
            section = section
                .child(role_label(
                    "Lead",
                    "answers everything · one per channel",
                    theme::accent(),
                ))
                .child(lead_card(lead, people));
        }
        if !mentions.is_empty() {
            section = section.child(role_label(
                "On mention",
                "answers when named",
                theme::text_secondary(),
            ));
            for member in mentions {
                section =
                    section.child(self.mention_row(member, people, lead_name.clone(), channel));
            }
            section = section.child(
                div()
                    .text_size(px(11.))
                    .text_color(theme::text_muted())
                    .child("Hears: reads the whole conversation silently, even when another agent replies."),
            );
        }
        section
    }

    fn add_agent(
        &self,
        offer: Vec<v3::Agent>,
        people: &People,
        lead: Option<String>,
        panel: Entity<ChannelPanel>,
    ) -> AnyElement {
        let pick = self.pick;
        let find = self.find.clone();
        let mut faces = Vec::new();
        for agent in &offer {
            faces.push(face_of(people, link::agent_id(agent.id)));
        }
        Popover::new("channel-settings-add")
            .anchor(Anchor::TopRight)
            .offset(px(6.))
            .trigger(
                action("channel-settings-add-trigger", Tone::Solid, Size::Medium)
                    .rounded_full()
                    .child(icon(Glyph::Add, px(11.), theme::card()))
                    .child("Add agent"),
            )
            .content(move |_popover, _window, cx| {
                let popover = cx.entity();
                let mut list = div().flex().flex_col().gap(px(2.)).p(px(6.));
                if offer.is_empty() {
                    list = list.child(
                        div()
                            .px(px(10.))
                            .py(px(8.))
                            .text_size(px(12.5))
                            .text_color(theme::text_muted())
                            .child("Every agent is already here."),
                    );
                }
                for (agent, face) in offer.iter().zip(faces.iter()) {
                    let id = link::agent_id(agent.id);
                    let v3::AgentId(raw) = agent.id;
                    let chosen = pick.filter(|pick| pick.agent == id);
                    let picker = panel.clone();
                    let mut row = row_button(format!("channel-settings-candidate-{raw}"))
                        .w_full()
                        .items_center()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(8.))
                        .hover(|style| style.bg(theme::sunken()))
                        .on_click(move |_event, _window, cx| {
                            picker.update(cx, |panel, cx| {
                                panel.pick = Some(Pick {
                                    agent: id,
                                    role: Role::Mention,
                                    listens: false,
                                });
                                cx.notify();
                            });
                        })
                        .child(avatar(face.clone(), AvatarSize::Row))
                        .child(agent_lines(&agent.name, &agent.description));
                    if chosen.is_some() {
                        row = row.bg(theme::sunken());
                    }
                    list = list.child(row);
                    if let Some(chosen) = chosen {
                        list = list.child(pick_controls(
                            chosen,
                            panel.clone(),
                            popover.clone(),
                            lead.clone(),
                        ));
                    }
                }
                menu_frame()
                    .w(px(320.))
                    .p(px(0.))
                    .child(
                        div()
                            .p(px(8.))
                            .border_b_1()
                            .border_color(theme::hairline())
                            .child(
                                field_frame(false)
                                    .id("channel-settings-find")
                                    .debug_selector(|| "channel-settings-find".to_string())
                                    .py(px(5.))
                                    .text_size(px(12.5))
                                    .child(Input::new(&find)),
                            ),
                    )
                    .child(
                        div()
                            .id("channel-settings-candidates")
                            .max_h(px(320.))
                            .overflow_y_scroll()
                            .child(list),
                    )
                    .child(
                        div()
                            .px(px(12.))
                            .py(px(8.))
                            .border_t_1()
                            .border_color(theme::hairline())
                            .text_size(px(11.))
                            .text_color(theme::text_muted())
                            .child("A new agent is created in the Telegram chat."),
                    )
            })
            .into_any_element()
    }

    fn mention_row(
        &self,
        member: Member,
        people: &People,
        lead: Option<String>,
        channel: &str,
    ) -> Div {
        let Member {
            agent,
            name,
            ident,
            listens,
        } = member;
        let AgentId(raw) = agent;
        let surface = link::surface_id(self.channel);
        let toggler = self.state.clone();
        let state = self.state.clone();
        let channel = channel.to_string();
        let promotion = match lead {
            Some(lead) => format!("{lead} becomes On mention"),
            None => "answers everything here".to_string(),
        };
        member_frame()
            .debug_selector(move || format!("channel-settings-member-{raw}"))
            .child(avatar(face_of(people, agent), AvatarSize::Row))
            .child(agent_lines(&name, &format!("@{ident}")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.5))
                    .text_color(theme::text_secondary())
                    .child("Hears")
                    .child(
                        control::switch(format!("channel-settings-hears-{raw}"), listens)
                            .accessibility_label(format!("{name} hears the whole conversation"))
                            .on_change(move |_checked, _event, _window, cx| {
                                toggler
                                    .update(cx, |state, cx| state.toggle_hears(agent, surface, cx));
                            }),
                    ),
            )
            .child(
                Popover::new(SharedString::from(format!("channel-settings-menu-{raw}")))
                    .anchor(Anchor::TopRight)
                    .offset(px(4.))
                    .trigger(
                        button(format!("channel-settings-more-{raw}"))
                            .accessibility_label(format!("More for {name}"))
                            .p(px(4.))
                            .rounded(px(6.))
                            .hover(|style| style.bg(theme::sunken()))
                            .child(icon(Glyph::More, px(14.), theme::text_secondary())),
                    )
                    .content(move |_popover, _window, cx| {
                        let popover = cx.entity();
                        let leader = state.clone();
                        let opener = state.clone();
                        let leaver = state.clone();
                        let first = popover.clone();
                        let second = popover.clone();
                        menu_frame()
                            .w(px(236.))
                            .child(
                                menu_item(format!("channel-settings-make-lead-{raw}"))
                                    .on_click(move |_event, window, cx| {
                                        leader.update(cx, |state, cx| {
                                            state.make_lead(agent, surface, cx)
                                        });
                                        first.update(cx, |popover, cx| popover.dismiss(window, cx));
                                    })
                                    .child(menu_title("Make lead"))
                                    .child(menu_hint(promotion.clone())),
                            )
                            .child(
                                menu_item(format!("channel-settings-agent-{raw}"))
                                    .on_click(move |_event, window, cx| {
                                        second
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                        opener
                                            .update(cx, |state, cx| state.open_settings(agent, cx));
                                    })
                                    .child(menu_title("Agent settings"))
                                    .child(menu_hint("Description, model, avatar".to_string())),
                            )
                            .child(div().h(px(1.)).mx(px(6.)).my(px(3.)).bg(theme::hairline()))
                            .child(
                                menu_item(format!("channel-settings-remove-{raw}"))
                                    .on_click(move |_event, window, cx| {
                                        leaver.update(cx, |state, cx| {
                                            state.leave_topic(agent, surface, cx)
                                        });
                                        popover
                                            .update(cx, |popover, cx| popover.dismiss(window, cx));
                                    })
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme::accent())
                                            .child(SharedString::from(format!(
                                                "Remove from #{channel}"
                                            ))),
                                    ),
                            )
                    }),
            )
    }

    fn mute_block(&self, muted: bool) -> Div {
        let channel = self.channel;
        let state = self.state.clone();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(14.))
            .border_t_1()
            .border_color(theme::hairline())
            .child(cell_label("Notifications"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(13.))
                    .text_color(theme::text_primary())
                    .child("Mute channel")
                    .child(
                        control::switch("channel-settings-mute", muted)
                            .accessibility_label("Mute channel")
                            .on_change(move |_checked, _event, _window, cx| {
                                state.update(cx, |state, cx| {
                                    state.mute_channel(channel, !muted, cx)
                                });
                            }),
                    ),
            )
            .child(note(
                "Only replies to you count and alert. Other messages stay unread without a sound, a banner or the Dock."
                    .to_string(),
            ))
    }

    fn archive_block(
        &self,
        name: &str,
        archived: bool,
        error: Option<String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let channel = self.channel;
        let mut block = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .pt(px(14.))
            .border_t_1()
            .border_color(theme::hairline())
            .child(cell_label("Archive"));
        if archived {
            block = block
                .child(note(
                    "Archived: it is hidden from the sidebar. Restore it here or from Channels."
                        .to_string(),
                ))
                .child(
                    settings_button("channel-settings-restore", "Restore").on_click(cx.listener(
                        move |panel, _event, _window, cx| {
                            panel
                                .state
                                .update(cx, |state, cx| state.archive_channel(channel, false, cx));
                        },
                    )),
                );
        } else {
            match self.step {
                ArchiveStep::Idle => {
                    block = block.child(
                        settings_button("channel-settings-archive", "Archive channel").on_click(
                            cx.listener(|panel, _event, _window, cx| {
                                panel.step = ArchiveStep::Confirm;
                                cx.notify();
                            }),
                        ),
                    );
                }
                ArchiveStep::Confirm => {
                    block = block.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .p(px(12.))
                            .rounded(px(10.))
                            .border_1()
                            .border_color(theme::accent_soft())
                            .bg(theme::accent_wash())
                            .child(note(format!(
                                "Archive #{name}? It leaves the sidebar, and you can restore it from Channels."
                            )))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        action("channel-settings-archive-confirm", Tone::Primary, Size::Large)
                                            .child("Archive")
                                            .on_click(cx.listener(move |panel, _event, _window, cx| {
                                                panel.step = ArchiveStep::Idle;
                                                panel.state.update(cx, |state, cx| {
                                                    state.archive_channel(channel, true, cx)
                                                });
                                            })),
                                    )
                                    .child(
                                        settings_button("channel-settings-archive-cancel", "Cancel")
                                            .on_click(cx.listener(|panel, _event, _window, cx| {
                                                panel.step = ArchiveStep::Idle;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    );
                }
            }
        }
        if let Some(error) = error {
            block = block.child(
                div()
                    .debug_selector(|| "channel-settings-error".to_string())
                    .text_size(px(12.))
                    .text_color(theme::accent())
                    .child(SharedString::from(error)),
            );
        }
        block
    }
}

impl Render for ChannelPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let state = self.state.read(cx);
        let Some(surface) = surface_of(state, self.channel).cloned() else {
            return div().size_full().into_any_element();
        };
        let people = state.people();
        let members = members(&surface, people.directory);
        let query = self.find.read(cx).value().to_string();
        let mut offer = Vec::new();
        for agent in candidates(&surface, people.directory, &query) {
            offer.push(agent.clone());
        }
        let groups = state.groups().to_vec();
        let saving = state.saving().clone();
        let toast: Option<Toast> = state.toast().cloned();
        let error = state.channels_error().map(str::to_string);
        let name = self.name_field(&surface.topic_name);
        let group = self.group_field(surface.group_id, &groups);
        let agents = self.agents(members, offer, &people, &surface.name, entity);
        let header = self.header(&surface.name, &saving, cx);
        let mute = self.mute_block(surface.muted);
        let archive = self.archive_block(&surface.name, surface.archived_at.is_some(), error, cx);
        let mut panel = div()
            .id("channel-settings")
            .debug_selector(|| "channel-settings".to_string())
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .child(header)
            .child(
                div()
                    .id("channel-settings-body")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_scroll()
                    .gap(px(18.))
                    .px(px(16.))
                    .py(px(16.))
                    .child(name)
                    .child(group)
                    .child(agents)
                    .child(mute)
                    .child(archive),
            );
        if let Some(toast) = toast {
            panel = panel.child(toast_bar(&toast, self.state.clone()));
        }
        panel.into_any_element()
    }
}

fn name_hint(topic: &str) -> String {
    if topic.is_empty() {
        return "Only tuclaw shows it.".to_string();
    }
    format!("Only tuclaw shows it. The Telegram topic keeps \"{topic}\".")
}

fn surface_of(state: &AppState, channel: ChannelId) -> Option<&v3::Surface> {
    let wanted = link::surface_id(channel);
    let mut found = None;
    for surface in state.surfaces() {
        if surface.id == wanted {
            found = Some(surface);
        }
    }
    found
}

fn pick_controls(
    pick: Pick,
    panel: Entity<ChannelPanel>,
    popover: Entity<gpui_kit::base::PopoverState>,
    lead: Option<String>,
) -> Div {
    let Pick {
        agent: _,
        role,
        listens,
    } = pick;
    let mut roles = control::segments("channel-settings-role")
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(7.))
        .bg(theme::sunken());
    for (choice, title, selector) in [
        (Role::Mention, "On mention", "channel-settings-role-mention"),
        (Role::Lead, "Lead", "channel-settings-role-lead"),
    ] {
        let panel = panel.clone();
        roles = roles.child(
            control::segment(selector, choice == role)
                .px(px(9.))
                .py(px(3.))
                .rounded(px(5.))
                .text_size(px(11.5))
                .line_height(phi())
                .on_change(move |_pressed, _event, _window, cx| {
                    panel.update(cx, |panel, cx| {
                        if let Some(pick) = &mut panel.pick {
                            pick.role = choice;
                        }
                        cx.notify();
                    });
                })
                .child(title),
        );
    }
    let toggler = panel.clone();
    let hint = match (role, lead) {
        (Role::Lead, Some(lead)) => {
            format!("Lead replaces {lead} as the one who answers everything.")
        }
        (Role::Lead, None) => "Lead answers everything in this channel.".to_string(),
        (Role::Mention, _) => "Answers when named. Hears also reads the rest silently.".to_string(),
        (Role::Unknown, _) => String::new(),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .mx(px(8.))
        .mb(px(6.))
        .px(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(roles)
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(6.))
                        .text_size(px(11.5))
                        .text_color(theme::text_secondary())
                        .child("Hears")
                        .child(
                            control::switch("channel-settings-pick-hears", listens)
                                .accessibility_label("Hears the whole conversation")
                                .on_change(move |_checked, _event, _window, cx| {
                                    toggler.update(cx, |panel, cx| {
                                        if let Some(pick) = &mut panel.pick {
                                            pick.listens = !pick.listens;
                                        }
                                        cx.notify();
                                    });
                                }),
                        ),
                )
                .child(
                    action("channel-settings-add-confirm", Tone::Primary, Size::Medium)
                        .child("Add")
                        .on_click(move |_event, window, cx| {
                            panel.update(cx, |panel, cx| panel.add(cx));
                            popover.update(cx, |popover, cx| popover.dismiss(window, cx));
                        }),
                ),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_muted())
                .child(SharedString::from(hint)),
        )
}

fn lead_card(lead: Member, people: &People) -> Div {
    let Member {
        agent,
        name,
        ident: _,
        listens: _,
    } = lead;
    let AgentId(raw) = agent;
    member_frame()
        .debug_selector(move || format!("channel-settings-lead-{raw}"))
        .border_color(theme::accent_soft())
        .bg(theme::accent_wash())
        .child(avatar(face_of(people, agent), AvatarSize::Row))
        .child(agent_lines(
            &name,
            "Hears everything · make another agent the lead to remove",
        ))
        .child(icon(Glyph::Lock, px(13.), theme::text_muted()))
}

fn member_frame() -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .pl(px(10.))
        .pr(px(6.))
        .py(px(7.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::border())
        .bg(theme::raised())
}

fn agent_lines(name: &str, hint: &str) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w(px(0.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .truncate()
                .child(SharedString::from(name.to_string())),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(SharedString::from(hint.to_string())),
        )
}

fn role_label(title: &'static str, hint: &'static str, tone: Hsla) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .pt(px(2.))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone)
                .child(title),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(theme::text_muted())
                .child(hint),
        )
}

fn menu_item(selector: String) -> gpui_kit::base::Button {
    row_button(selector)
        .flex_col()
        .items_start()
        .px(px(10.))
        .py(px(6.))
        .rounded(px(6.))
        .hover(|style| style.bg(theme::sunken()))
}

fn menu_title(text: &'static str) -> Div {
    div()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .child(text)
}

fn menu_hint(text: String) -> Div {
    div()
        .text_size(px(11.))
        .text_color(theme::text_muted())
        .child(SharedString::from(text))
}

fn note(text: String) -> Div {
    div()
        .text_size(px(12.5))
        .text_color(theme::text_secondary())
        .child(SharedString::from(text))
}

#[cfg(test)]
mod tests {
    use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
    use tuclaw_core::model::ChannelId;
    use tuclaw_core::v3::{self, AgentId, Role, SurfaceId};

    use super::{candidates, members};
    use crate::agent_settings::Target;
    use crate::shell::Shell;
    use crate::state::AppState;
    use crate::testing::loaded;

    fn opened(cx: &mut TestAppContext) -> (Entity<AppState>, &mut VisualTestContext) {
        let (_mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        cx.simulate_resize(gpui::size(gpui::px(1280.), gpui::px(1600.)));
        click(cx, "feed-channel-settings");
        (state, cx)
    }

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    fn general(state: &Entity<AppState>, cx: &mut VisualTestContext) -> v3::Surface {
        state.read_with(cx, |state, _cx| {
            let mut found = None;
            for surface in state.surfaces() {
                if surface.id == SurfaceId(1) {
                    found = Some(surface.clone());
                }
            }
            found.expect("General is a surface")
        })
    }

    #[gpui::test]
    fn the_mute_switch_mutes_and_unmutes_the_channel(cx: &mut TestAppContext) {
        let (state, cx) = opened(cx);
        assert!(!general(&state, cx).muted);
        click(cx, "channel-settings-mute");
        assert!(general(&state, cx).muted);
        click(cx, "channel-settings-mute");
        assert!(!general(&state, cx).muted);
    }

    fn wiring(surface: &v3::Surface, agent: i64) -> Option<v3::Wiring> {
        let mut found = None;
        for wiring in &surface.agents {
            if wiring.agent_id == AgentId(agent) {
                found = Some(wiring.clone());
            }
        }
        found
    }

    #[gpui::test]
    fn the_header_button_opens_and_closes_the_settings_of_the_channel(cx: &mut TestAppContext) {
        let (state, cx) = opened(cx);
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.settings().map(|settings| settings.target),
                Some(Target::Channel(ChannelId(1)))
            );
        });
        for selector in [
            "channel-settings",
            "channel-settings-name",
            "channel-settings-group-trigger",
            "channel-settings-lead-1",
            "channel-settings-member-3",
            "channel-settings-archive",
        ] {
            assert!(cx.debug_bounds(selector).is_some(), "{selector} is drawn");
        }
        click(cx, "feed-channel-settings");
        state.read_with(cx, |state, _cx| assert_eq!(state.settings(), None));
        assert!(cx.debug_bounds("channel-settings").is_none());
    }

    #[gpui::test]
    fn an_added_lead_takes_over_and_the_old_lead_answers_on_mention(cx: &mut TestAppContext) {
        let (state, cx) = opened(cx);
        click(cx, "channel-settings-add-trigger");
        click(cx, "channel-settings-candidate-2");
        click(cx, "channel-settings-role-lead");
        click(cx, "channel-settings-pick-hears");
        click(cx, "channel-settings-add-confirm");
        let surface = general(&state, cx);
        assert_eq!(surface.lead_agent_id, Some(AgentId(2)));
        let added = wiring(&surface, 2).expect("Home is wired");
        assert_eq!(added.role, Role::Lead);
        assert!(added.listens);
        assert_eq!(wiring(&surface, 1).map(|old| old.role), Some(Role::Mention));
        assert!(cx.debug_bounds("channel-settings-lead-2").is_some());
    }

    #[gpui::test]
    fn hears_toggles_and_a_removed_agent_comes_back_with_undo(cx: &mut TestAppContext) {
        let (state, cx) = opened(cx);
        click(cx, "channel-settings-hears-3");
        assert_eq!(
            wiring(&general(&state, cx), 3).map(|it| it.listens),
            Some(true)
        );
        click(cx, "channel-settings-more-3");
        click(cx, "channel-settings-remove-3");
        assert_eq!(wiring(&general(&state, cx), 3), None);
        assert!(cx.debug_bounds("channel-settings-member-3").is_none());
        click(cx, "settings-undo");
        let back = wiring(&general(&state, cx), 3).expect("undo wires it back");
        assert_eq!(back.role, Role::Mention);
        assert!(back.listens);
    }

    #[gpui::test]
    fn the_name_saves_on_enter_and_the_channel_archives_after_a_confirmation(
        cx: &mut TestAppContext,
    ) {
        let (state, cx) = opened(cx);
        click(cx, "channel-settings-name");
        cx.simulate_keystrokes("cmd-a");
        cx.simulate_input("Daily");
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert_eq!(general(&state, cx).name, "Daily");
        click(cx, "channel-settings-archive");
        assert!(general(&state, cx).archived_at.is_none());
        click(cx, "channel-settings-archive-confirm");
        assert!(general(&state, cx).archived_at.is_some());
        click(cx, "channel-settings-restore");
        assert!(general(&state, cx).archived_at.is_none());
    }

    #[gpui::test]
    fn the_panel_follows_the_selected_channel(cx: &mut TestAppContext) {
        let (state, cx) = opened(cx);
        state.update(cx, |state, cx| state.select(ChannelId(2), cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.settings().map(|settings| settings.target),
                Some(Target::Channel(ChannelId(2)))
            );
        });
        assert!(cx.debug_bounds("channel-settings-lead-3").is_some());
    }

    fn world() -> (Vec<v3::Surface>, Vec<v3::Agent>) {
        let surfaces = serde_json::from_str(include_str!("../../core/testdata/v3/surfaces.json"))
            .expect("surfaces");
        let agents = serde_json::from_str(include_str!("../../core/testdata/v3/agents.json"))
            .expect("agents");
        (surfaces, agents)
    }

    #[test]
    fn members_split_the_lead_from_the_agents_on_mention() {
        let (surfaces, agents) = world();
        let mut checked = 0;
        for surface in &surfaces {
            let found = members(surface, &agents);
            assert_eq!(
                found.lead.as_ref().map(|lead| lead.agent),
                surface.lead_agent_id.map(crate::link::agent_id)
            );
            let mut wired = 0;
            for wiring in &surface.agents {
                for agent in &agents {
                    if agent.id == wiring.agent_id {
                        wired += 1;
                    }
                }
            }
            assert_eq!(
                found.mentions.len() + usize::from(found.lead.is_some()),
                wired
            );
            checked += 1;
        }
        assert!(checked > 0);
    }

    #[test]
    fn candidates_skip_wired_and_archived_agents_and_filter_by_name() {
        let (surfaces, agents) = world();
        let torrents = &surfaces[1];
        let mut offered = Vec::new();
        for agent in candidates(torrents, &agents, "") {
            offered.push(agent.name.clone());
        }
        assert_eq!(
            offered,
            ["Jarvis"],
            "Magnet Feed is wired, Old Bot is archived"
        );
        assert_eq!(candidates(torrents, &agents, "JAR").len(), 1);
        assert!(candidates(torrents, &agents, "magnet").is_empty());
        assert!(candidates(&surfaces[0], &agents, "").is_empty());
    }
}
