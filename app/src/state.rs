use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use futures::StreamExt;
use futures::channel::mpsc::UnboundedSender;
use gpui::{
    AsyncApp, ClipboardItem, Context, EventEmitter, Pixels, Point, Task, WeakEntity, point, px,
};
use time::OffsetDateTime;
use tuclaw_core::model::{
    Agent, AgentId, Attached, AttachedKind, Author, Channel, ChannelId, Choice, FileId, Message,
    MessageId, Picture, RecordingId, Span, Voice, Weight,
};
use tuclaw_core::v3::{
    self, Applied, Backoff, ClientFrame, ClientMessageId, Frame, InputAccepted, Post, Run, RunId,
    RunState, Seq, TextDelta, VoicePost,
};

use crate::agent_settings::{
    self, Archiving, Field, FieldError, Joinable, Saving, Settings, Target, Toast, TopicRow, Undo,
};
use crate::attention::{IDLE_LIMIT, Idle, NoIdle};
use crate::audio::{self, Pcm, PeakCache, Speaker, Waveform};
use crate::files::{self, FileShelf, Picked};
use crate::invite::Invites;
use crate::link::{self, Source};
use crate::notify::Alert;
use crate::people::{self, Gallery, Me, People};
use crate::picture::{self, Upload};
use crate::pictures::{self, Remote, Shelf, Step, Turn, Viewed, Viewer, ZoomStep};
use crate::plain;
use crate::recorder::{NoRecorder, Recorder, Take};
use crate::runlog::{self, Disclosure, RunLog};
use crate::search::{Found, Mode, Phase, Search, Shelf as Filed};

const PAGE: u32 = 50;
const PAGE_RETRY: Duration = Duration::from_secs(3);
const TICK: Duration = Duration::from_millis(200);
const TOAST_LIFETIME: Duration = Duration::from_secs(6);
const ALERT_LIMIT: usize = 180;
const SEARCH_PAUSE: Duration = Duration::from_millis(200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Conversation,
    Agents,
    Automations,
    Channels,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Landing {
    Unread,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ahead {
    Newest,
    More,
    Loading,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarVisibility {
    Shown,
    Hidden,
}

const RECORDING_TICK: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Recording {
    Idle,
    Live { since: Instant, channel: ChannelId },
    Sending,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    Channel,
    Agents,
    Automations,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Live,
    Reconnecting,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateEvent {
    SelectionChanged,
    MessagesLoaded,
    MessageAppended,
    RunsChanged,
    FoldToggled,
    OlderLoaded,
    PicturesLoaded,
    PictureOpened,
    Reveal(MessageId),
    SendFailed(String),
    Mention(Mention),
    TasksLoaded,
    ChannelsChanged,
    Alert(Alert),
    ReplyStarted,
    ChainsChanged,
    FilesFailed(Returned),
    WindowOpened,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Returned {
    pub text: String,
    pub files: Vec<Picked>,
    pub reason: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Tools,
    Thoughts,
    Errors,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Inspector {
    pub message: MessageId,
    pub filter: Filter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum History {
    Unknown,
    More,
    Loading,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Player {
    Stopped,
    Loading,
    Playing { position: Duration, total: Duration },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Filling {
    Idle,
    Running,
}

struct Playback {
    message: MessageId,
    player: Player,
}

struct Pending {
    client_message_id: ClientMessageId,
    local: MessageId,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub body: String,
    pub addressed: Option<AgentId>,
    pub files: Vec<Picked>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Holder {
    pub agent: AgentId,
    pub until: OffsetDateTime,
    pub lead: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub agent: AgentId,
    pub name: String,
    pub ident: String,
}

struct Tapped {
    answer: MessageId,
    option: String,
    client_message_id: ClientMessageId,
    posted: Result<v3::Posted, v3::ApiError>,
}

#[derive(Default)]
struct AutomationsPanel {
    open: bool,
    show_skipped: bool,
    seen: HashMap<ChannelId, OffsetDateTime>,
}

pub struct AppState {
    client: v3::Client,
    source: Source,
    link: Link,
    surfaces: Vec<v3::Surface>,
    groups: Vec<v3::Group>,
    channels_error: Option<String>,
    invites: Invites,
    invite_loads: u64,
    directory: Vec<v3::Agent>,
    agents: Vec<Agent>,
    channels: Vec<Channel>,
    selected: Option<ChannelId>,
    messages: Vec<Message>,
    history: History,
    ahead: Ahead,
    landing: Landing,
    skipped: Option<MessageId>,
    target: Option<MessageId>,
    window: u64,
    visiting: Option<ChannelId>,
    search: Search,
    runs: BTreeMap<RunId, Run>,
    queued: Vec<Run>,
    early: HashMap<RunId, Vec<TextDelta>>,
    pending: Vec<Pending>,
    next_local: i64,
    last_seq: Option<Seq>,
    news_after: Option<Seq>,
    control: Option<UnboundedSender<ClientFrame>>,
    view: View,
    sidebar: SidebarVisibility,
    expanded: HashSet<MessageId>,
    toggled: HashSet<Disclosure>,
    inspector: Option<Inspector>,
    automations: AutomationsPanel,
    settings: Option<Settings>,
    saving: Saving,
    field_error: Option<FieldError>,
    toast: Option<Toast>,
    next_toast: u64,
    fires: Vec<v3::FireMark>,
    chains: BTreeMap<v3::ChainId, v3::Chain>,
    tasks: Vec<v3::Task>,
    selected_task: Option<v3::TaskId>,
    task_runs: HashMap<v3::TaskId, Vec<v3::TaskRun>>,
    run_logs: HashMap<String, RunLog>,
    speaker: Box<dyn Speaker>,
    idle: Box<dyn Idle>,
    arrived: HashSet<MessageId>,
    recorder: Box<dyn Recorder>,
    pictures: Shelf,
    viewer: Option<Viewer>,
    cursors: HashMap<ChannelId, MessageId>,
    divider: Option<MessageId>,
    seen: HashSet<MessageId>,
    following: bool,
    held: Option<ChannelId>,
    replying: Option<Message>,
    window_active: bool,
    recording: Recording,
    playback: Option<Playback>,
    _playback: Option<Task<()>>,
    waveforms: HashMap<RecordingId, Waveform>,
    unreadable: HashSet<RecordingId>,
    peak_cache: Option<PeakCache>,
    files: FileShelf,
    file_cache: Option<PathBuf>,
    uploading: bool,
    filling: Filling,
    _waveforms: Option<Task<()>>,
    me: Me,
    gallery: Gallery,
    requested: HashSet<Picture>,
    _link: Option<Task<()>>,
}

impl EventEmitter<StateEvent> for AppState {}

impl AppState {
    pub fn new(client: v3::Client, source: Source, speaker: Box<dyn Speaker>) -> AppState {
        AppState {
            client,
            source,
            link: Link::Connecting,
            surfaces: Vec::new(),
            groups: Vec::new(),
            channels_error: None,
            invites: Invites::default(),
            invite_loads: 0,
            directory: Vec::new(),
            agents: Vec::new(),
            channels: Vec::new(),
            selected: None,
            messages: Vec::new(),
            history: History::Unknown,
            ahead: Ahead::Newest,
            landing: Landing::Unread,
            skipped: None,
            target: None,
            window: 0,
            visiting: None,
            search: Search::default(),
            runs: BTreeMap::new(),
            queued: Vec::new(),
            early: HashMap::new(),
            pending: Vec::new(),
            next_local: 0,
            last_seq: None,
            news_after: None,
            control: None,
            view: View::Conversation,
            sidebar: SidebarVisibility::Shown,
            expanded: HashSet::new(),
            toggled: HashSet::new(),
            inspector: None,
            settings: None,
            saving: Saving::Idle,
            field_error: None,
            toast: None,
            next_toast: 0,
            fires: Vec::new(),
            chains: BTreeMap::new(),
            tasks: Vec::new(),
            selected_task: None,
            task_runs: HashMap::new(),
            run_logs: HashMap::new(),
            speaker,
            idle: Box::new(NoIdle),
            arrived: HashSet::new(),
            recorder: Box::new(NoRecorder),
            pictures: Shelf::new(),
            viewer: None,
            cursors: HashMap::new(),
            divider: None,
            seen: HashSet::new(),
            following: true,
            held: None,
            replying: None,
            automations: AutomationsPanel::default(),
            window_active: true,
            recording: Recording::Idle,
            playback: None,
            _playback: None,
            waveforms: HashMap::new(),
            unreadable: HashSet::new(),
            peak_cache: None,
            files: FileShelf::new(),
            file_cache: None,
            uploading: false,
            filling: Filling::Idle,
            _waveforms: None,
            me: Me::default(),
            gallery: Gallery::new(),
            requested: HashSet::new(),
            _link: None,
        }
    }

    pub fn with_idle(mut self, idle: Box<dyn Idle>) -> AppState {
        self.idle = idle;
        self
    }

    #[cfg(test)]
    pub fn set_idle(&mut self, idle: Box<dyn Idle>) {
        self.idle = idle;
    }

    pub fn attentive(&self) -> bool {
        self.window_active && self.idle.since_input() < IDLE_LIMIT
    }

    pub fn with_recorder(mut self, recorder: Box<dyn Recorder>) -> AppState {
        self.recorder = recorder;
        self
    }

    pub fn set_recorder(&mut self, recorder: Box<dyn Recorder>) {
        self.recorder = recorder;
    }

    pub fn groups(&self) -> &[v3::Group] {
        &self.groups
    }

    pub fn channels_error(&self) -> Option<&str> {
        self.channels_error.as_deref()
    }

    pub fn open_channels(&mut self, cx: &mut Context<Self>) {
        self.view = View::Channels;
        self.search.mode = Mode::Closed;
        self.channels_error = None;
        cx.notify();
    }

    fn sorted_groups(&self) -> Vec<v3::Group> {
        let mut groups = self.groups.clone();
        groups.sort_by_key(|group| (group.sort_order, group.id));
        groups
    }

    pub fn create_group(&mut self, line: String, cx: &mut Context<Self>) {
        let (emoji, name) = split_emoji(&line);
        if name.is_empty() {
            return;
        }
        let request = self.client.create_group(&v3::NewGroup { name, emoji });
        self.after_group_write(async move { request.await.map(|_group| ()) }, cx);
    }

    pub fn rename_group(&mut self, group: v3::GroupId, line: String, cx: &mut Context<Self>) {
        let (emoji, name) = split_emoji(&line);
        if name.is_empty() {
            return;
        }
        let patch = v3::GroupPatch {
            name: Some(name),
            emoji: match emoji {
                Some(emoji) => v3::Change::Set(emoji),
                None => v3::Change::Clear,
            },
            sort_order: None,
        };
        let request = self.client.update_group(group, &patch);
        self.after_group_write(async move { request.await.map(|_group| ()) }, cx);
    }

    pub fn delete_group(&mut self, group: v3::GroupId, cx: &mut Context<Self>) {
        let request = self.client.delete_group(group);
        self.after_group_write(request, cx);
    }

    pub fn move_group(&mut self, group: v3::GroupId, direction: Direction, cx: &mut Context<Self>) {
        let groups = self.sorted_groups();
        let mut index = None;
        for (position, candidate) in groups.iter().enumerate() {
            if candidate.id == group {
                index = Some(position);
            }
        }
        let Some(index) = index else {
            return;
        };
        let other = match direction {
            Direction::Up => index.checked_sub(1),
            Direction::Down => Some(index + 1).filter(|next| *next < groups.len()),
        };
        let Some(other) = other else {
            return;
        };
        let mut writes = Vec::new();
        for (position, candidate) in groups.iter().enumerate() {
            let target = match position {
                position if position == index => other,
                position if position == other => index,
                position => position,
            } as i64;
            if candidate.sort_order != target {
                writes.push(self.client.update_group(
                    candidate.id,
                    &v3::GroupPatch {
                        name: None,
                        emoji: v3::Change::Keep,
                        sort_order: Some(target),
                    },
                ));
            }
        }
        self.after_group_write(
            async move {
                for write in writes {
                    write.await?;
                }
                Ok(())
            },
            cx,
        );
    }

    fn after_group_write(
        &mut self,
        write: impl std::future::Future<Output = Result<(), v3::ApiError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.channels_error = None;
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let written = write.await;
            let groups = match written {
                Ok(()) => client.groups().await,
                Err(error) => Err(error),
            };
            let surfaces = client.surfaces().await;
            this.update(cx, |state, cx| {
                match groups {
                    Ok(groups) => state.groups = groups,
                    Err(error) => state.channels_error = Some(field_message(&error)),
                }
                if let Ok(surfaces) = surfaces {
                    state.surfaces = surfaces;
                }
                state.rebuild_channels();
                cx.emit(StateEvent::ChannelsChanged);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn rename_channel(&mut self, channel: ChannelId, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        let mut topic = None;
        for surface in &self.surfaces {
            if surface.id == link::surface_id(channel) {
                topic = Some(surface.topic_name.clone());
            }
        }
        let display_name = match topic {
            Some(topic) if name.is_empty() || name == topic => v3::Change::Clear,
            Some(_) => v3::Change::Set(name),
            None => return,
        };
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name,
                archived: None,
                group_id: v3::Change::Keep,
                muted: None,
                pin_agent_id: v3::Change::Keep,
            },
            cx,
        );
    }

    pub fn archive_channel(&mut self, channel: ChannelId, archived: bool, cx: &mut Context<Self>) {
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name: v3::Change::Keep,
                archived: Some(archived),
                group_id: v3::Change::Keep,
                muted: None,
                pin_agent_id: v3::Change::Keep,
            },
            cx,
        );
    }

    pub fn file_channel(
        &mut self,
        channel: ChannelId,
        group: Option<v3::GroupId>,
        cx: &mut Context<Self>,
    ) {
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name: v3::Change::Keep,
                archived: None,
                group_id: match group {
                    Some(group) => v3::Change::Set(group),
                    None => v3::Change::Clear,
                },
                muted: None,
                pin_agent_id: v3::Change::Keep,
            },
            cx,
        );
    }

    pub fn mute_channel(&mut self, channel: ChannelId, muted: bool, cx: &mut Context<Self>) {
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name: v3::Change::Keep,
                archived: None,
                group_id: v3::Change::Keep,
                muted: Some(muted),
                pin_agent_id: v3::Change::Keep,
            },
            cx,
        );
    }

    pub fn hand_to(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let Some(channel) = self.selected else {
            return;
        };
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name: v3::Change::Keep,
                archived: None,
                group_id: v3::Change::Keep,
                muted: None,
                pin_agent_id: v3::Change::Set(link::v3_agent_id(agent)),
            },
            cx,
        );
    }

    pub fn hand_to_lead(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.selected else {
            return;
        };
        self.patch_channel(
            channel,
            v3::SurfacePatch {
                display_name: v3::Change::Keep,
                archived: None,
                group_id: v3::Change::Keep,
                muted: None,
                pin_agent_id: v3::Change::Clear,
            },
            cx,
        );
    }

    pub fn holder(&self) -> Option<Holder> {
        let surface = link::surface_id(self.selected?);
        if let Some(quoted) = self.replying() {
            match quoted.author {
                Author::Agent(_) => return None,
                Author::User => {}
                Author::System => {}
            }
        }
        let mut found = None;
        for candidate in &self.surfaces {
            if candidate.id == surface {
                found = Some(candidate);
            }
        }
        let found = found?;
        let v3::Pin { agent_id, until } = found.pin?;
        if until <= crate::local::now() {
            return None;
        }
        Some(Holder {
            agent: link::agent_id(agent_id),
            until,
            lead: found.lead_agent_id.map(link::agent_id),
        })
    }

    pub fn answerers(&self) -> Vec<Mention> {
        let mut first = Vec::new();
        let mut rest = Vec::new();
        let lead = self.holder().and_then(|holder| holder.lead);
        for mention in self.mention_candidates("") {
            if Some(mention.agent) == lead {
                first.push(mention);
            } else {
                rest.push(mention);
            }
        }
        first.append(&mut rest);
        first
    }

    pub fn has_pin(&self) -> bool {
        for surface in &self.surfaces {
            if surface.pin.is_some() {
                return true;
            }
        }
        false
    }

    pub fn age_pins(&mut self, cx: &mut Context<Self>) {
        let now = crate::local::now();
        for surface in &mut self.surfaces {
            if surface.pin.is_some_and(|pin| pin.until <= now) {
                surface.pin = None;
            }
        }
        cx.notify();
    }

    fn patch_channel(
        &mut self,
        channel: ChannelId,
        patch: v3::SurfacePatch,
        cx: &mut Context<Self>,
    ) {
        self.channels_error = None;
        let request = self
            .client
            .update_surface(link::surface_id(channel), &patch);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(surface) => state.surface_updated(
                    &v3::SurfaceUpdated {
                        seq: v3::Seq(0),
                        surface,
                    },
                    cx,
                ),
                Err(error) => {
                    state.channels_error = Some(field_message(&error));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn place_channel(
        &mut self,
        channel: ChannelId,
        group: Option<v3::GroupId>,
        before: Option<ChannelId>,
        cx: &mut Context<Self>,
    ) {
        let surface = link::surface_id(channel);
        let before = before.map(link::surface_id);
        if before == Some(surface) {
            return;
        }
        let mut siblings = Vec::new();
        for candidate in link::sidebar_order(&self.surfaces, &self.groups) {
            if candidate.group_id == group && candidate.id != surface {
                siblings.push(candidate.id);
            }
        }
        let mut index = siblings.len();
        for (position, id) in siblings.iter().enumerate() {
            if Some(*id) == before {
                index = position;
            }
        }
        siblings.insert(index, surface);
        let mut placements = Vec::new();
        for (position, id) in siblings.into_iter().enumerate() {
            placements.push(v3::Placement {
                id,
                group_id: group,
                sort_order: position as i64,
            });
        }
        let request = self.client.reorder_surfaces(&placements);
        self.after_group_write(async move { request.await.map(|_surfaces| ()) }, cx);
    }

    pub fn surfaces(&self) -> &[v3::Surface] {
        &self.surfaces
    }

    fn rebuild_channels(&mut self) {
        let mut counts = HashMap::new();
        for channel in &self.channels {
            counts.insert(channel.id, (channel.unread, channel.replies));
        }
        let mut channels = Vec::new();
        for surface in link::sidebar_order(&self.surfaces, &self.groups) {
            let mut channel = link::channel(surface, &self.groups);
            if let Some((unread, replies)) = counts.get(&channel.id) {
                channel.unread = (*unread).max(channel.unread);
                channel.replies = (*replies).max(channel.replies);
            }
            channels.push(channel);
        }
        if let Some(visiting) = self.visiting {
            for surface in &self.surfaces {
                if link::channel_id(surface.id) != visiting || surface.archived_at.is_none() {
                    continue;
                }
                let mut channel = link::channel(surface, &self.groups);
                channel.group = Some("Archived".to_string());
                channel.unread = 0;
                channel.replies = 0;
                channel.marked = false;
                channels.push(channel);
            }
        }
        self.channels = channels;
        if let Some(selected) = self.selected {
            let mut visible = false;
            for channel in &self.channels {
                if channel.id == selected {
                    visible = true;
                }
            }
            if !visible {
                self.selected = None;
            }
        }
    }

    fn surface_updated(&mut self, updated: &v3::SurfaceUpdated, cx: &mut Context<Self>) {
        let v3::SurfaceUpdated { seq: _, surface } = updated;
        let mut replaced = false;
        for known in &mut self.surfaces {
            if known.id == surface.id {
                *known = surface.clone();
                replaced = true;
            }
        }
        if !replaced {
            self.surfaces.push(surface.clone());
        }
        if self.has_news_of_agents(surface) {
            self.fetch_agents(cx);
        }
        if self.invites.channel == Some(link::channel_id(surface.id)) {
            self.load_invites(cx);
        }
        for channel in &mut self.channels {
            if channel.id == link::channel_id(surface.id) {
                channel.unread = surface.unread as usize;
                channel.replies = surface.unread_replies as usize;
            }
        }
        self.rebuild_channels();
        cx.emit(StateEvent::ChannelsChanged);
        cx.notify();
    }

    fn has_news_of_agents(&self, surface: &v3::Surface) -> bool {
        let mut present = HashSet::new();
        for agent in &self.directory {
            if agent.archived_at.is_some() {
                continue;
            }
            if agent.guest {
                return true;
            }
            present.insert(agent.id);
        }
        for wiring in &surface.agents {
            if !present.contains(&wiring.agent_id) {
                return true;
            }
        }
        false
    }

    fn misses_a_guest(&self) -> bool {
        for guest in &self.invites.open.guests {
            let mut present = false;
            for agent in &self.directory {
                present |= agent.id == guest.agent_id && agent.archived_at.is_none();
            }
            if !present {
                return true;
            }
        }
        false
    }

    fn fetch_agents(&mut self, cx: &mut Context<Self>) {
        let request = self.client.agents();
        cx.spawn(async move |this, cx| {
            let Ok(agents) = request.await else {
                return;
            };
            this.update(cx, |state, cx| {
                state.directory = agents;
                state.refresh_agents();
                state.fill_pictures(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn invites(&self) -> &Invites {
        &self.invites
    }

    pub fn open_invites(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.invites = Invites {
            channel: Some(channel),
            ..Invites::default()
        };
        self.load_invites(cx);
        cx.notify();
    }

    fn load_invites(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.invites.channel else {
            return;
        };
        self.invite_loads += 1;
        let load = self.invite_loads;
        let request = self.client.invites(link::surface_id(channel));
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                if state.invite_loads != load {
                    return;
                }
                match answer {
                    Ok(open) => {
                        state.invites.open = open;
                        state.invites.load_error = None;
                        if state.misses_a_guest() {
                            state.fetch_agents(cx);
                        }
                    }
                    Err(error) => state.invites.load_error = Some(invite_message(&error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn create_invite(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.invites.channel else {
            return;
        };
        if self.invites.making {
            return;
        }
        self.invites.making = true;
        self.invites.error = None;
        cx.notify();
        let request = self.client.create_invite(link::surface_id(channel));
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                if state.invites.channel != Some(channel) {
                    return;
                }
                state.invites.making = false;
                match answer {
                    Ok(made) => {
                        let invite = v3::Invite {
                            id: made.id,
                            created_at: made.created_at,
                            expires_at: made.expires_at,
                        };
                        state.invites.open.invites.insert(0, invite);
                        state.invites.made = Some(made);
                        state.copy_invite(cx);
                        state.load_invites(cx);
                    }
                    Err(error) => state.invites.error = Some(invite_message(&error)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn copy_invite(&mut self, cx: &mut Context<Self>) {
        if let Some(made) = &self.invites.made {
            cx.write_to_clipboard(ClipboardItem::new_string(made.url.clone()));
        }
    }

    pub fn revoke_invite(&mut self, invite: v3::InviteId, cx: &mut Context<Self>) {
        self.after_invite_write(self.client.revoke_invite(invite), cx);
    }

    pub fn remove_guest(&mut self, agent: v3::AgentId, cx: &mut Context<Self>) {
        let Some(channel) = self.invites.channel else {
            return;
        };
        let request = self.client.remove_guest(link::surface_id(channel), agent);
        self.after_invite_write(request, cx);
    }

    fn after_invite_write(
        &mut self,
        write: impl std::future::Future<Output = Result<(), v3::ApiError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.invites.error = None;
        let channel = self.invites.channel;
        cx.spawn(async move |this, cx| {
            let written = write.await;
            this.update(cx, |state, cx| {
                if state.invites.channel != channel {
                    return;
                }
                if let Err(error) = written
                    && error != v3::ApiError::NotFound
                {
                    state.invites.error = Some(invite_message(&error));
                }
                state.load_invites(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn groups_changed(&mut self, groups: Vec<v3::Group>, cx: &mut Context<Self>) {
        self.groups = groups;
        self.rebuild_channels();
        cx.emit(StateEvent::ChannelsChanged);
        cx.notify();
    }

    pub fn divider(&self) -> Option<MessageId> {
        self.divider
    }

    pub fn is_fresh(&self, message: &Message) -> bool {
        let MessageId(raw) = message.id;
        let unseen = raw > 0 && !self.seen.contains(&message.id);
        let past = self.divider.is_some_and(|cursor| message.id > cursor)
            || self.arrived.contains(&message.id);
        let theirs = match message.weight {
            Weight::Mine => false,
            Weight::Reply => true,
            Weight::Activity => true,
        };
        unseen && past && theirs
    }

    pub fn mark_seen(&mut self, messages: Vec<MessageId>, cx: &mut Context<Self>) {
        if !self.attentive() || messages.is_empty() {
            return;
        }
        let mut changed = false;
        for message in messages {
            changed |= self.seen.insert(message);
        }
        if changed {
            self.read_to_newest(cx);
            cx.notify();
        }
    }

    pub fn read_to_end(&mut self, cx: &mut Context<Self>) {
        if self.is_detached() {
            self.return_to_newest(cx);
            return;
        }
        for message in &self.messages {
            let MessageId(raw) = message.id;
            if raw > 0 {
                self.seen.insert(message.id);
            }
        }
        self.following = true;
        self.read_to_newest(cx);
        cx.notify();
    }

    pub fn is_window_active(&self) -> bool {
        self.window_active
    }

    pub fn following(&self) -> bool {
        self.following
    }

    pub fn set_following(&mut self, following: bool) {
        self.following = following && !self.is_detached();
    }

    fn divider_for(&self, channel: ChannelId) -> Option<MessageId> {
        let mut unread = false;
        for candidate in &self.channels {
            if candidate.id == channel && candidate.unread > 0 {
                unread = true;
            }
        }
        if !unread {
            return None;
        }
        Some(self.cursors.get(&channel).copied().unwrap_or(MessageId(0)))
    }

    fn count_unread(&mut self, message: &v3::Message, cx: &mut Context<Self>) {
        if !counts_as_unread(message) {
            return;
        }
        let channel = link::channel_id(message.surface_id);
        let id = link::message_id(message.id);
        if self
            .cursors
            .get(&channel)
            .is_some_and(|cursor| id <= *cursor)
        {
            return;
        }
        if self.archived(channel).is_some() {
            return;
        }
        let reply = link::weight(message) == Weight::Reply;
        for candidate in &mut self.channels {
            if candidate.id == channel {
                candidate.unread += 1;
                if reply {
                    candidate.replies += 1;
                }
            }
        }
        if self.selected == Some(channel) && self.divider.is_none() {
            self.divider = Some(self.cursors.get(&channel).copied().unwrap_or(MessageId(0)));
        }
        cx.notify();
    }

    fn surface_read(&mut self, read: &v3::SurfaceRead, cx: &mut Context<Self>) {
        let v3::SurfaceRead {
            seq: _,
            surface_id,
            last_read_message_id,
            unread,
            unread_replies,
            marked_unread,
        } = read;
        self.apply_read(
            link::channel_id(*surface_id),
            v3::ReadAnswer {
                last_read_message_id: *last_read_message_id,
                unread: *unread,
                unread_replies: *unread_replies,
                marked_unread: *marked_unread,
            },
        );
        cx.notify();
    }

    fn apply_read(&mut self, channel: ChannelId, answer: v3::ReadAnswer) {
        let v3::ReadAnswer {
            last_read_message_id,
            unread,
            unread_replies,
            marked_unread,
        } = answer;
        self.set_marked(channel, marked_unread);
        let Some(last_read_message_id) = last_read_message_id else {
            return;
        };
        let cursor = link::message_id(last_read_message_id);
        let moved = match self.cursors.get(&channel) {
            Some(known) => cursor >= *known,
            None => true,
        };
        if !moved {
            return;
        }
        self.cursors.insert(channel, cursor);
        for candidate in &mut self.channels {
            if candidate.id == channel {
                candidate.unread = unread as usize;
                candidate.replies = unread_replies as usize;
            }
        }
        if self.selected == Some(channel) {
            for message in &self.messages {
                let MessageId(raw) = message.id;
                if raw > 0 && message.id <= cursor {
                    self.seen.insert(message.id);
                }
            }
        }
    }

    pub fn set_window_active(&mut self, active: bool, cx: &mut Context<Self>) {
        self.window_active = active;
        if active {
            self.read_to_newest(cx);
        }
    }

    pub fn read_to_newest(&mut self, cx: &mut Context<Self>) {
        if !self.window_active {
            return;
        }
        let Some(channel) = self.selected else {
            return;
        };
        if self.held == Some(channel) || self.is_detached() {
            return;
        }
        let mut ordered = Vec::new();
        for message in &self.messages {
            let MessageId(raw) = message.id;
            if raw > 0 {
                ordered.push(message);
            }
        }
        ordered.sort_by_key(|message| message.id);
        let mut newest = None;
        let mut everything = true;
        for message in ordered {
            if self.is_fresh(message) {
                everything = false;
            } else {
                newest = Some(message.id);
                everything = true;
            }
        }
        let behind = newest.filter(|newest| {
            self.cursors
                .get(&channel)
                .is_none_or(|cursor| *cursor < *newest)
        });
        if behind.is_none() && !self.is_marked(channel) {
            return;
        }
        if let Some(newest) = behind {
            self.cursors.insert(channel, newest);
            for message in &self.messages {
                let MessageId(raw) = message.id;
                if raw > 0 && message.id <= newest {
                    self.seen.insert(message.id);
                }
            }
            if everything {
                for candidate in &mut self.channels {
                    if candidate.id == channel {
                        candidate.unread = 0;
                        candidate.replies = 0;
                    }
                }
            }
        }
        self.set_marked(channel, false);
        let request = self
            .client
            .mark_read(link::surface_id(channel), behind.map(link::v3_message_id));
        self.send_read(channel, request, cx);
        cx.notify();
    }

    pub fn mark_unread(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        self.set_marked(channel, true);
        if self.selected == Some(channel) {
            self.held = Some(channel);
        }
        let request = self.client.mark_unread(link::surface_id(channel));
        self.send_read(channel, request, cx);
        cx.notify();
    }

    pub fn mark_channel_read(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.held == Some(channel) {
            self.held = None;
        }
        self.set_marked(channel, false);
        for candidate in &mut self.channels {
            if candidate.id == channel {
                candidate.unread = 0;
                candidate.replies = 0;
            }
        }
        let mut loaded = None;
        if self.selected == Some(channel) && !self.is_detached() {
            for message in &self.messages {
                let MessageId(raw) = message.id;
                if raw > 0 {
                    loaded = Some(link::v3_message_id(message.id));
                }
            }
        }
        let surface = link::surface_id(channel);
        let client = self.client.clone();
        let newest_page = match loaded {
            Some(_) => None,
            None => Some(client.messages(surface, 1)),
        };
        cx.spawn(async move |this, cx| {
            let newest = match (loaded, newest_page) {
                (Some(newest), _) => Some(newest),
                (None, Some(page)) => match page.await {
                    Ok(page) => page.messages.last().map(|message| message.id),
                    Err(_) => None,
                },
                (None, None) => None,
            };
            let Ok(answer) = client.mark_read(surface, newest).await else {
                return;
            };
            this.update(cx, |state, cx| {
                state.apply_read(channel, answer);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn send_read(
        &mut self,
        channel: ChannelId,
        request: impl Future<Output = Result<v3::ReadAnswer, v3::ApiError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            let Ok(answer) = request.await else {
                return;
            };
            this.update(cx, |state, cx| {
                state.apply_read(channel, answer);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn is_marked(&self, channel: ChannelId) -> bool {
        let mut marked = false;
        for candidate in &self.channels {
            if candidate.id == channel {
                marked = candidate.marked;
            }
        }
        marked
    }

    fn set_marked(&mut self, channel: ChannelId, marked: bool) {
        for candidate in &mut self.channels {
            if candidate.id == channel {
                candidate.marked = marked;
            }
        }
        for surface in &mut self.surfaces {
            if link::channel_id(surface.id) == channel {
                surface.marked_unread = marked;
            }
        }
    }

    pub fn viewer(&self) -> Option<&Viewer> {
        self.viewer.as_ref()
    }

    pub fn view_picture(&mut self, viewed: Viewed, cx: &mut Context<Self>) {
        let mut message = None;
        for entry in pictures::gallery(&self.messages) {
            if entry.viewed.source == viewed.source {
                message = Some(entry.message);
                break;
            }
        }
        self.viewer = Some(Viewer::new(viewed, message));
        cx.emit(StateEvent::PictureOpened);
        cx.notify();
    }

    fn loaded_picture(&self, source: &pictures::Source) -> Option<Remote> {
        match source {
            pictures::Source::Link(url) => self.pictures.get(url).cloned(),
            pictures::Source::Attachment(attached) => self.files.get(&attached.id).cloned(),
        }
    }

    pub fn shown_picture(&self) -> Option<Remote> {
        let viewer = self.viewer.as_ref()?;
        if let Some(turned) = &viewer.turned {
            return Some(Remote::Ready(turned.clone()));
        }
        self.loaded_picture(&viewer.viewed.source)
    }

    fn picture_index(&self, gallery: &[pictures::Entry]) -> Option<usize> {
        let viewer = self.viewer.as_ref()?;
        let message = viewer.message?;
        let mut found = None;
        for (index, entry) in gallery.iter().enumerate() {
            if entry.message == message && entry.viewed.source == viewer.viewed.source {
                found = Some(index);
                break;
            }
        }
        found
    }

    pub fn picture_place(&self) -> Option<(usize, usize)> {
        let gallery = pictures::gallery(&self.messages);
        let index = self.picture_index(&gallery)?;
        Some((index + 1, gallery.len()))
    }

    pub fn step_picture(&mut self, step: Step, cx: &mut Context<Self>) {
        let gallery = pictures::gallery(&self.messages);
        let Some(index) = self.picture_index(&gallery) else {
            return;
        };
        let target = match step {
            Step::Previous => index.checked_sub(1),
            Step::Next => Some(index + 1),
        };
        let Some(entry) = target.and_then(|target| gallery.get(target)) else {
            return;
        };
        self.viewer = Some(Viewer::new(entry.viewed.clone(), Some(entry.message)));
        cx.notify();
    }

    pub fn zoom_picture(&mut self, step: ZoomStep, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.zoom = viewer.zoom.step(step);
        viewer.pan = point(px(0.), px(0.));
        cx.notify();
    }

    pub fn rotate_picture(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_ref() else {
            return;
        };
        let source = viewer.viewed.source.clone();
        let turn = viewer.turn.next();
        let base = self.loaded_picture(&source);
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.turn = turn;
        viewer.zoom = pictures::Zoom::FIT;
        viewer.pan = point(px(0.), px(0.));
        cx.notify();
        let Some(Remote::Ready(base)) = base else {
            return;
        };
        match turn {
            Turn::Up => {
                viewer.turned = None;
                return;
            }
            Turn::Right => {}
            Turn::Down => {}
            Turn::Left => {}
        }
        let rotating = cx
            .background_executor()
            .spawn(async move { pictures::rotate(&base, turn) });
        cx.spawn(async move |this, cx| {
            let turned = rotating.await;
            this.update(cx, |state, cx| {
                let Some(viewer) = state.viewer.as_mut() else {
                    return;
                };
                if viewer.viewed.source != source || viewer.turn != turn {
                    return;
                }
                viewer.turned = turned;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn pan_picture(&mut self, by: Point<Pixels>, limit: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.pan = pictures::clamp(viewer.pan + by, limit);
        cx.notify();
    }

    pub fn grab_picture(&mut self, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        viewer.grab = at;
        cx.notify();
    }

    pub fn drag_picture(
        &mut self,
        to: Point<Pixels>,
        limit: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(viewer) = self.viewer.as_mut() else {
            return;
        };
        let Some(from) = viewer.grab else {
            return;
        };
        viewer.grab = Some(to);
        viewer.pan = pictures::clamp(viewer.pan + (to - from), limit);
        cx.notify();
    }

    pub fn show_picture_in_chat(&mut self, cx: &mut Context<Self>) {
        let Some(message) = self.viewer.as_ref().and_then(|viewer| viewer.message) else {
            return;
        };
        self.viewer = None;
        cx.emit(StateEvent::Reveal(message));
        cx.notify();
    }

    pub fn close_picture(&mut self, cx: &mut Context<Self>) {
        if self.viewer.take().is_some() {
            cx.notify();
        }
    }

    pub fn pictures(&self) -> &Shelf {
        &self.pictures
    }

    fn fill_message_pictures(&mut self, cx: &mut Context<Self>) {
        for url in pictures::wanted(&self.messages, &self.pictures) {
            self.pictures.insert(url.clone(), Remote::Loading);
            let request = self.client.public_picture(&url);
            cx.spawn(async move |this, cx| {
                let remote = match request.await {
                    Ok(bytes) => match pictures::decode(bytes) {
                        Some(shown) => Remote::Ready(shown),
                        None => Remote::Failed,
                    },
                    Err(_) => Remote::Failed,
                };
                this.update(cx, |state, cx| {
                    state.pictures.insert(url, remote);
                    cx.emit(StateEvent::PicturesLoaded);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn recording(&self) -> &Recording {
        &self.recording
    }

    pub fn start_recording(&mut self, cx: &mut Context<Self>) {
        match self.recording {
            Recording::Idle => {}
            Recording::Failed(_) => {}
            Recording::Live {
                since: _,
                channel: _,
            } => return,
            Recording::Sending => return,
        }
        let Some(channel) = self.selected else {
            return;
        };
        if let Err(reason) = self.recorder.start() {
            self.recording = Recording::Failed(reason);
            cx.notify();
            return;
        }
        let since = cx.background_executor().now();
        self.recording = Recording::Live { since, channel };
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(RECORDING_TICK).await;
                let Ok(going) = this.update(cx, |state, cx| state.recording_tick(since, cx)) else {
                    return;
                };
                if !going {
                    return;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn recording_tick(&mut self, started: Instant, cx: &mut Context<Self>) -> bool {
        let Recording::Live { since, channel: _ } = self.recording else {
            return false;
        };
        if since != started {
            return false;
        }
        cx.notify();
        true
    }

    pub fn finish_recording(&mut self, cx: &mut Context<Self>) {
        let Recording::Live { since: _, channel } = self.recording else {
            return;
        };
        let Take { kind, bytes } = match self.recorder.finish() {
            Ok(take) => take,
            Err(reason) => {
                self.recording = Recording::Failed(reason);
                cx.notify();
                return;
            }
        };
        self.recording = Recording::Sending;
        let window = self.window;
        let request = self.client.post_voice(
            link::surface_id(channel),
            VoicePost {
                kind,
                bytes,
                addressed_agent_id: None,
                client_message_id: ClientMessageId::random(),
                reply_to_message_id: self
                    .replying
                    .take()
                    .map(|quoted| link::v3_message_id(quoted.id)),
            },
        );
        cx.spawn(async move |this, cx| {
            let posted = request.await;
            this.update(cx, |state, cx| {
                state.recording = match posted {
                    Ok(_) => {
                        state.sent_from(channel, window, cx);
                        Recording::Idle
                    }
                    Err(error) => Recording::Failed(voice_failure(&error)),
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn cancel_recording(&mut self, cx: &mut Context<Self>) {
        match self.recording {
            Recording::Live {
                since: _,
                channel: _,
            } => self.recorder.cancel(),
            Recording::Failed(_) => {}
            Recording::Idle => return,
            Recording::Sending => return,
        }
        self.recording = Recording::Idle;
        cx.notify();
    }

    pub fn with_file_cache(mut self, directory: PathBuf) -> AppState {
        self.file_cache = Some(directory);
        self
    }

    pub fn files(&self) -> &FileShelf {
        &self.files
    }

    pub fn uploading(&self) -> bool {
        self.uploading
    }

    fn send_files(
        &mut self,
        text: String,
        addressed: Option<AgentId>,
        files: Vec<Picked>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let Some(channel) = self.selected else {
            bail!("no channel is selected");
        };
        if self.uploading {
            bail!("a post with files is still being sent");
        }
        if files.len() > files::COUNT {
            bail!("a message takes at most {} files", files::COUNT);
        }
        let reply_to = self.replying.take().map(|quoted| quoted.id);
        let post = Post {
            text: text.clone(),
            addressed_agent_id: addressed.map(link::v3_agent_id),
            client_message_id: ClientMessageId::random(),
            reply_to_message_id: reply_to.map(link::v3_message_id),
        };
        let mut parts = Vec::new();
        for Picked { name, bytes } in &files {
            parts.push(v3::FilePart {
                name: Some(name.clone()),
                mime: None,
                bytes: bytes.clone(),
            });
        }
        let request = self
            .client
            .post_files(link::surface_id(channel), &post, parts);
        self.uploading = true;
        let window = self.window;
        cx.spawn(async move |this, cx| {
            let posted = request.await;
            this.update(cx, |state, cx| {
                state.uploading = false;
                match posted {
                    Ok(_) => state.sent_from(channel, window, cx),
                    Err(error) => cx.emit(StateEvent::FilesFailed(Returned {
                        text,
                        files,
                        reason: failure_reason(&error),
                    })),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
        Ok(())
    }

    fn fill_files(&mut self, cx: &mut Context<Self>) {
        for id in files::wanted(&self.messages, &self.files) {
            self.files.insert(id, Remote::Loading);
            let FileId(raw) = id;
            let request = self.client.attachment(v3::AttachmentId(raw));
            cx.spawn(async move |this, cx| {
                let remote = match request.await {
                    Ok(bytes) => match pictures::decode(bytes) {
                        Some(shown) => Remote::Ready(shown),
                        None => Remote::Failed,
                    },
                    Err(_) => Remote::Failed,
                };
                this.update(cx, |state, cx| {
                    state.files.insert(id, remote);
                    cx.emit(StateEvent::PicturesLoaded);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn open_attachment(&mut self, attached: Attached, cx: &mut Context<Self>) {
        match (attached.kind, self.files.get(&attached.id)) {
            (
                AttachedKind::Image {
                    width: _,
                    height: _,
                },
                Some(Remote::Ready(_)),
            ) => {
                let caption = files::shown_name(&attached);
                self.view_picture(
                    Viewed {
                        source: pictures::Source::Attachment(attached),
                        caption,
                    },
                    cx,
                );
            }
            (
                AttachedKind::Image {
                    width: _,
                    height: _,
                },
                Some(Remote::Loading) | Some(Remote::Failed) | None,
            ) => self.open_file(attached, cx),
            (AttachedKind::File, _) => self.open_file(attached, cx),
        }
    }

    pub fn open_file(&mut self, attached: Attached, cx: &mut Context<Self>) {
        let saved = self.save_file(attached, cx);
        cx.spawn(async move |_this, cx| {
            if let Some(path) = saved.await {
                cx.update(|cx| cx.open_with_system(&path));
            }
        })
        .detach();
    }

    fn save_file(&self, attached: Attached, cx: &mut Context<Self>) -> Task<Option<PathBuf>> {
        let Some(directory) = self.file_cache.clone() else {
            return Task::ready(None);
        };
        let FileId(raw) = attached.id;
        let path = directory
            .join(raw.to_string())
            .join(safe_name(&files::shown_name(&attached)));
        if path.is_file() {
            return Task::ready(Some(path));
        }
        let request = self.client.attachment(v3::AttachmentId(raw));
        cx.spawn(async move |_this, cx| {
            let bytes = request.await.ok()?;
            let target = path.clone();
            cx.background_executor()
                .spawn(async move { write_file(&target, &bytes) })
                .await
                .ok()?;
            Some(path)
        })
    }

    pub fn with_peak_cache(mut self, cache: PeakCache) -> AppState {
        self.peak_cache = Some(cache);
        self
    }

    pub fn waveform(&self, recording: RecordingId) -> Option<Waveform> {
        self.waveforms.get(&recording).copied()
    }

    fn fill_waveforms(&mut self, cx: &mut Context<Self>) {
        match self.filling {
            Filling::Running => return,
            Filling::Idle => {}
        }
        let Some(first) = self.missing_waveform() else {
            return;
        };
        self.filling = Filling::Running;
        let client = self.client.clone();
        let cache = self.peak_cache.clone();
        self._waveforms = Some(cx.spawn(async move |this, cx| {
            let mut next = Some(first);
            while let Some(voice) = next {
                let recording = voice.recording;
                let peaks = waveform_for(&client, cache.clone(), voice, cx).await;
                let Ok(following) =
                    this.update(cx, |state, cx| state.waveform_ready(recording, peaks, cx))
                else {
                    return;
                };
                next = following;
            }
        }));
    }

    fn missing_waveform(&self) -> Option<Voice> {
        for message in &self.messages {
            let Some(voice) = &message.voice else {
                continue;
            };
            if self.waveforms.contains_key(&voice.recording)
                || self.unreadable.contains(&voice.recording)
            {
                continue;
            }
            return Some(voice.clone());
        }
        None
    }

    fn waveform_ready(
        &mut self,
        recording: RecordingId,
        waveform: Option<Waveform>,
        cx: &mut Context<Self>,
    ) -> Option<Voice> {
        match waveform {
            Some(waveform) => {
                self.waveforms.insert(recording, waveform);
            }
            None => {
                self.unreadable.insert(recording);
            }
        }
        cx.notify();
        let next = self.missing_waveform();
        if next.is_none() {
            self.filling = Filling::Idle;
        }
        next
    }

    pub fn start(&mut self, cx: &mut Context<Self>) {
        let client = self.client.clone();
        self._link = Some(cx.spawn(async move |this, cx| run_link(this, client, cx).await));
    }

    pub fn agents(&self) -> &[Agent] {
        &self.agents
    }

    pub fn people(&self) -> People<'_> {
        People {
            agents: &self.agents,
            directory: &self.directory,
            me: &self.me,
            gallery: &self.gallery,
        }
    }

    fn me_loaded(&mut self, me: v3::Me, cx: &mut Context<Self>) {
        let v3::Me {
            name,
            description,
            avatar_url,
        } = me;
        self.me = Me {
            name,
            description,
            picture: link::picture(avatar_url.as_ref()),
        };
        self.fill_pictures(cx);
        cx.notify();
    }

    fn fill_pictures(&mut self, cx: &mut Context<Self>) {
        let mut wanted = Vec::new();
        for agent in &self.agents {
            if let Some(picture) = &agent.picture {
                wanted.push(picture.clone());
            }
        }
        if let Some(picture) = &self.me.picture {
            wanted.push(picture.clone());
        }
        for picture in wanted {
            if !self.requested.insert(picture.clone()) {
                continue;
            }
            let request = self.client.avatar(&link::avatar_url(&picture));
            cx.spawn(async move |this, cx| {
                let image = match request.await {
                    Ok(bytes) => people::decode(bytes),
                    Err(_) => None,
                };
                let Some(image) = image else {
                    return;
                };
                this.update(cx, |state, cx| {
                    state.gallery.insert(picture, image);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    pub fn channels(&self) -> &[Channel] {
        &self.channels
    }

    pub fn selected(&self) -> Option<ChannelId> {
        self.selected
    }

    pub fn messages(&self) -> &[Message] {
        &self.messages
    }

    pub fn view(&self) -> View {
        self.view
    }

    pub fn sidebar(&self) -> SidebarVisibility {
        self.sidebar
    }

    pub fn link(&self) -> &Link {
        &self.link
    }

    pub fn source(&self) -> &Source {
        &self.source
    }

    pub fn live_runs(&self) -> Vec<&Run> {
        let Some(selected) = self.selected else {
            return Vec::new();
        };
        let surface = link::surface_id(selected);
        let mut runs = Vec::new();
        for run in self.runs.values() {
            if run.surface_id == Some(surface) {
                runs.push(run);
            }
        }
        for run in &self.queued {
            if run.surface_id == Some(surface) {
                runs.push(run);
            }
        }
        runs
    }

    pub fn working(&self, channel: ChannelId) -> Vec<String> {
        let surface = link::surface_id(channel);
        let mut names = Vec::new();
        for run in self.runs.values() {
            if run.surface_id != Some(surface) || run.state.is_finished() {
                continue;
            }
            for agent in &self.directory {
                if agent.id == run.agent_id && !names.contains(&agent.name) {
                    names.push(agent.name.clone());
                }
            }
        }
        names
    }

    pub fn wired_agents(&self, channel: ChannelId) -> usize {
        self.wired_directory(channel).len()
    }

    pub fn is_expanded(&self, message: MessageId) -> bool {
        self.expanded.contains(&message)
    }

    pub fn toggle_thinking(&mut self, message: MessageId, cx: &mut Context<Self>) {
        if !self.expanded.remove(&message) {
            self.expanded.insert(message);
        }
        cx.emit(StateEvent::FoldToggled);
        cx.notify();
    }

    pub fn player(&self, message: MessageId) -> Player {
        match &self.playback {
            Some(playback) if playback.message == message => playback.player.clone(),
            Some(_) => Player::Stopped,
            None => Player::Stopped,
        }
    }

    pub fn toggle_voice(&mut self, message: MessageId, cx: &mut Context<Self>) {
        match self.player(message) {
            Player::Loading => return,
            Player::Playing {
                position: _,
                total: _,
            } => {
                self.halt();
                cx.notify();
                return;
            }
            Player::Stopped => {}
            Player::Failed(_) => {}
        }
        let Some(Voice {
            recording,
            mime,
            duration: _,
        }) = self.voice_of(message)
        else {
            return;
        };
        self.halt();
        self.playback = Some(Playback {
            message,
            player: Player::Loading,
        });
        let request = self.client.attachment(link::recording_id(recording));
        self._playback = Some(cx.spawn(async move |this, cx| {
            let pcm = match request.await {
                Ok(bytes) => {
                    cx.background_executor()
                        .spawn(async move { audio::decode(&mime, bytes) })
                        .await
                }
                Err(error) => Err(error.to_string()),
            };
            let Ok(true) = this.update(cx, |state, cx| state.decoded(message, pcm, cx)) else {
                return;
            };
            loop {
                cx.background_executor().timer(TICK).await;
                let Ok(true) = this.update(cx, |state, cx| state.tick(message, cx)) else {
                    return;
                };
            }
        }));
        cx.notify();
    }

    fn voice_of(&self, message: MessageId) -> Option<Voice> {
        for candidate in &self.messages {
            if candidate.id == message {
                return candidate.voice.clone();
            }
        }
        None
    }

    fn halt(&mut self) {
        self.speaker.stop();
        self.playback = None;
        self._playback = None;
    }

    fn decoded(
        &mut self,
        message: MessageId,
        pcm: Result<Pcm, String>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(playback) = &mut self.playback else {
            return false;
        };
        if playback.message != message || playback.player != Player::Loading {
            return false;
        }
        let started = match pcm {
            Ok(pcm) => {
                let total = pcm.duration();
                self.speaker.start(pcm).map(|()| total)
            }
            Err(reason) => Err(reason),
        };
        let playing = match started {
            Ok(total) => {
                playback.player = Player::Playing {
                    position: Duration::ZERO,
                    total,
                };
                true
            }
            Err(reason) => {
                playback.player = Player::Failed(reason);
                false
            }
        };
        cx.notify();
        playing
    }

    fn tick(&mut self, message: MessageId, cx: &mut Context<Self>) -> bool {
        let Some(playback) = &mut self.playback else {
            return false;
        };
        if playback.message != message {
            return false;
        }
        if self.speaker.finished() {
            self.speaker.stop();
            self.playback = None;
            cx.notify();
            return false;
        }
        if let Player::Playing { position, total: _ } = &mut playback.player {
            *position = self.speaker.position();
        }
        cx.notify();
        true
    }

    pub fn is_open(&self, disclosure: Disclosure, by_default: bool) -> bool {
        by_default != self.toggled.contains(&disclosure)
    }

    pub fn chain_under(&self, message: MessageId) -> Option<crate::chain::Chain> {
        let surface = link::surface_id(self.selected?);
        let wanted = Some(link::v3_message_id(message));
        for chain in self.chains.values() {
            if chain.surface_id == surface
                && chain.message_id == wanted
                && chain.state == v3::ChainState::Open
            {
                return Some(link::chain(chain, &self.channels));
            }
        }
        None
    }

    pub fn has_open_chain(&self) -> bool {
        let Some(selected) = self.selected else {
            return false;
        };
        let surface = link::surface_id(selected);
        for chain in self.chains.values() {
            if chain.surface_id == surface && chain.state == v3::ChainState::Open {
                return true;
            }
        }
        false
    }

    fn chain_updated(&mut self, chain: v3::Chain, cx: &mut Context<Self>) {
        if let Some(known) = self.chains.get(&chain.id)
            && known.seq >= chain.seq
        {
            return;
        }
        match chain.state {
            v3::ChainState::Closed => {
                self.chains.remove(&chain.id);
            }
            v3::ChainState::Open => {
                self.chains.insert(chain.id, chain);
            }
            v3::ChainState::Unknown => {
                self.chains.insert(chain.id, chain);
            }
        }
        cx.emit(StateEvent::ChainsChanged);
        cx.notify();
    }

    fn replace_chains(&mut self, surface: v3::SurfaceId, chains: Vec<v3::Chain>) {
        let mut kept = BTreeMap::new();
        for (id, chain) in std::mem::take(&mut self.chains) {
            if chain.surface_id != surface {
                kept.insert(id, chain);
            }
        }
        for chain in chains {
            if chain.surface_id == surface {
                kept.insert(chain.id, chain);
            }
        }
        self.chains = kept;
    }

    pub fn run_log(&self, run: &str) -> Option<&RunLog> {
        self.run_logs.get(run)
    }

    pub fn inspector(&self) -> Option<Inspector> {
        self.inspector
    }

    pub fn automations_open(&self) -> bool {
        self.automations.open
    }

    pub fn show_skipped(&self) -> bool {
        self.automations.show_skipped
    }

    pub fn open_automations(&mut self, cx: &mut Context<Self>) {
        self.inspector = None;
        self.settings = None;
        self.automations.open = true;
        if let Some(channel) = self.selected {
            self.automations.seen.insert(channel, crate::local::now());
        }
        cx.notify();
    }

    pub fn close_automations(&mut self, cx: &mut Context<Self>) {
        self.automations.open = false;
        cx.notify();
    }

    pub fn toggle_skipped(&mut self, cx: &mut Context<Self>) {
        self.automations.show_skipped = !self.automations.show_skipped;
        cx.notify();
    }

    pub fn unseen_failures(&self) -> usize {
        let Some(channel) = self.selected else {
            return 0;
        };
        let seen = self.automations.seen.get(&channel).copied();
        let mut failures = 0;
        for mark in &self.fires {
            let failed = match mark.outcome {
                v3::Outcome::Failed => true,
                v3::Outcome::Ran => false,
                v3::Outcome::Silent => false,
                v3::Outcome::Skipped => false,
                v3::Outcome::Unknown => false,
            };
            let unseen = match (mark.at, seen) {
                (Some(at), Some(seen)) => at > seen,
                (Some(_), None) => true,
                (None, _) => false,
            };
            if failed && unseen {
                failures += 1;
            }
        }
        failures
    }

    pub fn channel_tasks(&self) -> Vec<&v3::Task> {
        let Some(channel) = self.selected else {
            return Vec::new();
        };
        let mut tasks = Vec::new();
        for task in &self.tasks {
            let live = match task.status {
                v3::TaskStatus::Active => true,
                v3::TaskStatus::Paused => true,
                v3::TaskStatus::Completed => false,
                v3::TaskStatus::Cancelled => false,
                v3::TaskStatus::Unknown => false,
            };
            if live && task.surface_id.map(link::channel_id) == Some(channel) {
                tasks.push(task);
            }
        }
        tasks
    }

    pub fn close_inspector(&mut self, cx: &mut Context<Self>) {
        self.inspector = None;
        self.settings = None;
        cx.notify();
    }

    pub fn settings(&self) -> Option<Settings> {
        self.settings
    }

    pub fn saving(&self) -> &Saving {
        &self.saving
    }

    pub fn field_error(&self) -> Option<&FieldError> {
        self.field_error.as_ref()
    }

    pub fn toast(&self) -> Option<&Toast> {
        self.toast.as_ref()
    }

    pub fn directory_agent(&self, agent: AgentId) -> Option<&v3::Agent> {
        let wanted = link::v3_agent_id(agent);
        let mut found = None;
        for candidate in &self.directory {
            if candidate.id == wanted {
                found = Some(candidate);
                break;
            }
        }
        found
    }

    pub fn agent_topics(&self, agent: AgentId) -> Vec<TopicRow> {
        agent_settings::topics_of(&self.surfaces, &self.directory, agent)
    }

    pub fn joinable_topics(&self, agent: AgentId) -> Vec<Joinable> {
        agent_settings::joinable(&self.surfaces, &self.directory, agent)
    }

    pub fn surface_name(&self, surface: v3::SurfaceId) -> Option<String> {
        let mut found = None;
        for candidate in &self.surfaces {
            if candidate.id == surface {
                found = Some(candidate.name.clone());
            }
        }
        found
    }

    pub fn open_settings(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let back = match self.settings.take() {
            Some(Settings { target: _, back }) => back,
            None => self.inspector.take(),
        };
        self.settings = Some(Settings {
            target: Target::Agent(agent),
            back,
        });
        self.saving = Saving::Idle;
        self.field_error = None;
        self.toast = None;
        cx.notify();
    }

    pub fn fires(&self) -> &[v3::FireMark] {
        &self.fires
    }

    pub fn tasks(&self) -> &[v3::Task] {
        &self.tasks
    }

    pub fn task(&self, id: &v3::TaskId) -> Option<&v3::Task> {
        let mut found = None;
        for task in &self.tasks {
            if task.id == *id {
                found = Some(task);
            }
        }
        found
    }

    pub fn task_runs(&self, id: &v3::TaskId) -> Option<&[v3::TaskRun]> {
        self.task_runs.get(id).map(Vec::as_slice)
    }

    fn merge_fires(&mut self, marks: Vec<v3::FireMark>) {
        for mark in marks {
            let mut known = false;
            for stored in &self.fires {
                if stored.task_id == mark.task_id && stored.at == mark.at {
                    known = true;
                }
            }
            if !known {
                self.fires.push(mark);
            }
        }
        self.fires.sort_by_key(|mark| mark.at);
    }

    fn task_fired(&mut self, fired: &v3::TaskFired, cx: &mut Context<Self>) {
        let v3::TaskFired {
            seq: _,
            surface_id,
            mark,
        } = fired;
        for task in &mut self.tasks {
            if task.id == mark.task_id {
                task.last_run_at = mark.at;
                task.last_outcome = Some(mark.outcome);
            }
        }
        self.task_runs.remove(&mark.task_id);
        let shown = match (self.selected, surface_id) {
            (Some(selected), Some(surface)) => link::surface_id(selected) == *surface,
            (Some(_), None) => false,
            (None, _) => false,
        };
        if !shown {
            cx.notify();
            return;
        }
        self.merge_fires(vec![mark.clone()]);
        cx.emit(StateEvent::MessageAppended);
        cx.notify();
    }

    pub fn selected_task(&self) -> Option<&v3::TaskId> {
        self.selected_task.as_ref()
    }

    pub fn open_task(&mut self, id: v3::TaskId, cx: &mut Context<Self>) {
        self.view = View::Automations;
        self.search.mode = Mode::Closed;
        self.selected_task = Some(id.clone());
        self.load_task_runs(id, cx);
        cx.notify();
    }

    fn tasks_loaded(&mut self, tasks: Vec<v3::Task>, cx: &mut Context<Self>) {
        self.tasks = tasks;
        cx.emit(StateEvent::TasksLoaded);
        cx.notify();
    }

    pub fn load_tasks(&mut self, cx: &mut Context<Self>) {
        let request = self.client.tasks(v3::TaskScope::Recent);
        cx.spawn(async move |this, cx| {
            let Ok(tasks) = request.await else {
                return;
            };
            this.update(cx, |state, cx| state.tasks_loaded(tasks, cx))
                .ok();
        })
        .detach();
    }

    pub fn load_task_runs(&mut self, id: v3::TaskId, cx: &mut Context<Self>) {
        let request = self.client.task_runs(&id);
        cx.spawn(async move |this, cx| {
            let Ok(runs) = request.await else {
                return;
            };
            this.update(cx, |state, cx| {
                state.task_runs.insert(id, runs);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn set_task_paused(&mut self, id: v3::TaskId, pause: v3::Pause, cx: &mut Context<Self>) {
        let request = self.client.set_task_paused(&id, pause);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(updated) => {
                    for task in &mut state.tasks {
                        if task.id == updated.id {
                            *task = updated.clone();
                        }
                    }
                    cx.notify();
                }
                Err(_) => state.load_tasks(cx),
            })
            .ok();
        })
        .detach();
    }

    pub fn cancel_task(&mut self, id: v3::TaskId, cx: &mut Context<Self>) {
        let request = self.client.cancel_task(&id);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| {
                if answer.is_ok() {
                    for task in &mut state.tasks {
                        if task.id == id {
                            task.status = v3::TaskStatus::Cancelled;
                        }
                    }
                }
                state.load_tasks(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn open_profile(&mut self, cx: &mut Context<Self>) {
        let back = match self.settings.take() {
            Some(Settings { target: _, back }) => back,
            None => self.inspector.take(),
        };
        self.settings = Some(Settings {
            target: Target::Me,
            back,
        });
        self.saving = Saving::Idle;
        self.field_error = None;
        self.toast = None;
        cx.notify();
    }

    pub fn open_channel_settings(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let back = match self.settings.take() {
            Some(Settings { target: _, back }) => back,
            None => self.inspector.take(),
        };
        self.settings = Some(Settings {
            target: Target::Channel(channel),
            back,
        });
        self.saving = Saving::Idle;
        self.field_error = None;
        self.toast = None;
        self.channels_error = None;
        cx.notify();
    }

    pub fn add_to_channel(
        &mut self,
        agent: AgentId,
        surface: v3::SurfaceId,
        change: v3::WiringChange,
        cx: &mut Context<Self>,
    ) {
        self.wire(agent, surface, change, None, cx);
    }

    pub fn save_my_name(&mut self, name: String, cx: &mut Context<Self>) {
        let name = name.trim().to_string();
        if name == self.me.name {
            return;
        }
        let patch = v3::MePatch {
            name: Some(name),
            description: None,
        };
        self.update_me(patch, Field::Name, cx);
    }

    pub fn save_my_description(&mut self, text: String, cx: &mut Context<Self>) {
        if text == self.me.description {
            return;
        }
        let patch = v3::MePatch {
            name: None,
            description: Some(text),
        };
        self.update_me(patch, Field::Description, cx);
    }

    fn update_me(&mut self, patch: v3::MePatch, field: Field, cx: &mut Context<Self>) {
        self.saving = Saving::Saving;
        if self
            .field_error
            .as_ref()
            .is_some_and(|error| error.field == field)
        {
            self.field_error = None;
        }
        cx.notify();
        let request = self.client.update_me(&patch);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(me) => {
                    state.me_loaded(me, cx);
                    state.saving = Saving::Saved;
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    state.field_error = Some(FieldError {
                        field,
                        message: field_message(&error),
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn upload_my_avatar(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Upload { kind, bytes } = match picture::prepare(bytes) {
            Ok(upload) => upload,
            Err(reason) => {
                self.saving = Saving::Failed(reason);
                cx.notify();
                return;
            }
        };
        let request = self.client.set_avatar(v3::AvatarOwner::Me, kind, bytes);
        self.after_my_avatar_write(async move { request.await.map(|_url| ()) }, cx);
    }

    pub fn clear_my_avatar(&mut self, cx: &mut Context<Self>) {
        let request = self.client.clear_avatar(v3::AvatarOwner::Me);
        self.after_my_avatar_write(request, cx);
    }

    fn after_my_avatar_write(
        &mut self,
        write: impl std::future::Future<Output = Result<(), v3::ApiError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.saving = Saving::Saving;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let written = write.await;
            let me = match written {
                Ok(()) => client.me().await,
                Err(error) => Err(error),
            };
            this.update(cx, |state, cx| match me {
                Ok(me) => {
                    state.me_loaded(me, cx);
                    state.saving = Saving::Saved;
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn back_to_run(&mut self, cx: &mut Context<Self>) {
        let Some(Settings { target: _, back }) = self.settings.take() else {
            return;
        };
        self.inspector = back;
        cx.notify();
    }

    pub fn save_description(&mut self, agent: AgentId, text: String, cx: &mut Context<Self>) {
        let unchanged = match self.directory_agent(agent) {
            Some(known) => known.description == text,
            None => return,
        };
        if unchanged {
            return;
        }
        let patch = v3::AgentPatch {
            description: Some(text),
            model: v3::ModelChange::Keep,
            archived: None,
        };
        self.update_agent(agent, patch, Field::Description, cx);
    }

    pub fn save_model(&mut self, agent: AgentId, spec: String, cx: &mut Context<Self>) {
        let spec = spec.trim().to_string();
        let model = if spec.is_empty() {
            v3::ModelChange::Default
        } else {
            v3::ModelChange::Set(spec.clone())
        };
        let unchanged = match (self.directory_agent(agent), &model) {
            (Some(known), v3::ModelChange::Set(_)) => known.model == spec,
            (Some(_), v3::ModelChange::Default) => false,
            (Some(_), v3::ModelChange::Keep) => true,
            (None, v3::ModelChange::Set(_) | v3::ModelChange::Default | v3::ModelChange::Keep) => {
                return;
            }
        };
        if unchanged {
            return;
        }
        let patch = v3::AgentPatch {
            description: None,
            model,
            archived: None,
        };
        self.update_agent(agent, patch, Field::Model, cx);
    }

    pub fn archive_agent(&mut self, agent: AgentId, archiving: Archiving, cx: &mut Context<Self>) {
        let patch = v3::AgentPatch {
            description: None,
            model: v3::ModelChange::Keep,
            archived: Some(match archiving {
                Archiving::Archive => true,
                Archiving::Unarchive => false,
            }),
        };
        self.update_agent(agent, patch, Field::Archive, cx);
    }

    pub fn led_with_others(&self, agent: AgentId) -> Vec<String> {
        agent_settings::led_with_others(&self.surfaces, agent)
    }

    pub fn alone_in(&self, agent: AgentId) -> Vec<String> {
        agent_settings::alone_in(&self.surfaces, agent)
    }

    fn update_agent(
        &mut self,
        agent: AgentId,
        patch: v3::AgentPatch,
        field: Field,
        cx: &mut Context<Self>,
    ) {
        self.saving = Saving::Saving;
        if self
            .field_error
            .as_ref()
            .is_some_and(|error| error.field == field)
        {
            self.field_error = None;
        }
        cx.notify();
        let request = self.client.update_agent(link::v3_agent_id(agent), &patch);
        let wanted = patch.archived;
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(updated) => {
                    let ignored = agent_settings::archive_ignored(wanted, &updated);
                    state.store_agent(updated);
                    match ignored {
                        Some(message) => {
                            state.saving = Saving::Failed(message.clone());
                            state.field_error = Some(FieldError { field, message });
                        }
                        None => state.saving = Saving::Saved,
                    }
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    state.field_error = Some(FieldError {
                        field,
                        message: field_message(&error),
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn store_agent(&mut self, updated: v3::Agent) {
        for agent in &mut self.directory {
            if agent.id == updated.id {
                *agent = updated.clone();
            }
        }
        self.refresh_agents();
    }

    fn store_surface(&mut self, updated: v3::Surface) {
        for surface in &mut self.surfaces {
            if surface.id == updated.id {
                *surface = updated.clone();
            }
        }
    }

    pub fn toggle_hears(&mut self, agent: AgentId, surface: v3::SurfaceId, cx: &mut Context<Self>) {
        let Some(row) = self.topic_row(agent, surface) else {
            return;
        };
        let change = v3::WiringChange {
            role: row.role,
            listens: !row.listens,
        };
        self.wire(agent, surface, change, None, cx);
    }

    pub fn make_lead(&mut self, agent: AgentId, surface: v3::SurfaceId, cx: &mut Context<Self>) {
        let Some(row) = self.topic_row(agent, surface) else {
            return;
        };
        let demoted = self.lead_of(surface);
        let name = row.name.clone();
        let undo = Undo::Restore {
            surface,
            agent,
            change: v3::WiringChange {
                role: row.role,
                listens: row.listens,
            },
            demoted,
        };
        let who = self.agent_name(agent);
        let toast = (format!("{who} is now Lead in #{name}"), undo);
        let change = v3::WiringChange {
            role: v3::Role::Lead,
            listens: row.listens,
        };
        self.wire(agent, surface, change, Some(toast), cx);
    }

    pub fn join_topic(&mut self, agent: AgentId, option: &Joinable, cx: &mut Context<Self>) {
        let change = v3::WiringChange {
            role: agent_settings::joining_role(option),
            listens: false,
        };
        self.wire(agent, option.surface, change, None, cx);
    }

    pub fn leave_topic(&mut self, agent: AgentId, surface: v3::SurfaceId, cx: &mut Context<Self>) {
        let Some(row) = self.topic_row(agent, surface) else {
            return;
        };
        self.saving = Saving::Saving;
        cx.notify();
        let request = self.client.remove_wiring(surface, link::v3_agent_id(agent));
        let undo = Undo::Rewire {
            surface,
            agent,
            change: v3::WiringChange {
                role: row.role,
                listens: row.listens,
            },
        };
        let text = format!("Removed from #{}", row.name);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(()) => {
                    state.unwire_locally(agent, surface);
                    state.saving = Saving::Saved;
                    state.show_toast(text, undo, cx);
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) {
        let Some(Toast {
            id: _,
            text: _,
            undo,
        }) = self.toast.take()
        else {
            return;
        };
        match undo {
            Undo::Rewire {
                surface,
                agent,
                change,
            } => self.wire(agent, surface, change, None, cx),
            Undo::Restore {
                surface,
                agent,
                change,
                demoted,
            } => self.restore_lead(surface, agent, change, demoted, cx),
        }
        cx.notify();
    }

    fn restore_lead(
        &mut self,
        surface: v3::SurfaceId,
        agent: AgentId,
        change: v3::WiringChange,
        demoted: Option<AgentId>,
        cx: &mut Context<Self>,
    ) {
        let Some(previous) = demoted else {
            self.wire(agent, surface, change, None, cx);
            return;
        };
        let back = v3::WiringChange {
            role: v3::Role::Lead,
            listens: self
                .topic_row(previous, surface)
                .is_some_and(|row| row.listens),
        };
        self.saving = Saving::Saving;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let promoted = client
                .set_wiring(surface, link::v3_agent_id(previous), back)
                .await;
            let answer = match promoted {
                Ok(_) => {
                    client
                        .set_wiring(surface, link::v3_agent_id(agent), change)
                        .await
                }
                Err(error) => Err(error),
            };
            this.update(cx, |state, cx| match answer {
                Ok(updated) => {
                    state.store_surface(updated);
                    state.saving = Saving::Saved;
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn wire(
        &mut self,
        agent: AgentId,
        surface: v3::SurfaceId,
        change: v3::WiringChange,
        toast: Option<(String, Undo)>,
        cx: &mut Context<Self>,
    ) {
        self.saving = Saving::Saving;
        cx.notify();
        let request = self
            .client
            .set_wiring(surface, link::v3_agent_id(agent), change);
        cx.spawn(async move |this, cx| {
            let answer = request.await;
            this.update(cx, |state, cx| match answer {
                Ok(updated) => {
                    state.store_surface(updated);
                    state.saving = Saving::Saved;
                    if let Some((text, undo)) = toast {
                        state.show_toast(text, undo, cx);
                    }
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn mention(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let Some(known) = self.directory_agent(agent) else {
            return;
        };
        let mention = Mention {
            agent,
            name: known.name.clone(),
            ident: known.ident.clone(),
        };
        self.view = View::Conversation;
        cx.emit(StateEvent::Mention(mention));
        cx.notify();
    }

    pub fn view_run(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let Some(live) = self
            .directory_agent(agent)
            .and_then(|known| known.live_run.clone())
        else {
            return;
        };
        self.settings = None;
        let v3::SurfaceId(raw) = live.surface_id;
        self.select(ChannelId(raw), cx);
    }

    pub fn upload_avatar(&mut self, agent: AgentId, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let Upload { kind, bytes } = match picture::prepare(bytes) {
            Ok(upload) => upload,
            Err(reason) => {
                self.saving = Saving::Failed(reason);
                cx.notify();
                return;
            }
        };
        let request = self.client.set_avatar(
            v3::AvatarOwner::Agent(link::v3_agent_id(agent)),
            kind,
            bytes,
        );
        self.after_avatar_write(async move { request.await.map(|_url| ()) }, cx);
    }

    pub fn clear_avatar(&mut self, agent: AgentId, cx: &mut Context<Self>) {
        let request = self
            .client
            .clear_avatar(v3::AvatarOwner::Agent(link::v3_agent_id(agent)));
        self.after_avatar_write(request, cx);
    }

    fn after_avatar_write(
        &mut self,
        write: impl std::future::Future<Output = Result<(), v3::ApiError>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.saving = Saving::Saving;
        cx.notify();
        let client = self.client.clone();
        cx.spawn(async move |this, cx| {
            let written = write.await;
            let agents = match written {
                Ok(()) => client.agents().await,
                Err(error) => Err(error),
            };
            this.update(cx, |state, cx| match agents {
                Ok(agents) => {
                    state.directory = agents;
                    state.refresh_agents();
                    state.fill_pictures(cx);
                    state.saving = Saving::Saved;
                    cx.notify();
                }
                Err(error) => {
                    state.saving = Saving::Failed(error.to_string());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn unwire_locally(&mut self, agent: AgentId, surface: v3::SurfaceId) {
        let wanted = link::v3_agent_id(agent);
        for candidate in &mut self.surfaces {
            if candidate.id != surface {
                continue;
            }
            let mut kept = Vec::new();
            for wiring in std::mem::take(&mut candidate.agents) {
                if wiring.agent_id != wanted {
                    kept.push(wiring);
                }
            }
            candidate.agents = kept;
        }
    }

    fn show_toast(&mut self, text: String, undo: Undo, cx: &mut Context<Self>) {
        self.next_toast += 1;
        let id = self.next_toast;
        self.toast = Some(Toast { id, text, undo });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(TOAST_LIFETIME).await;
            this.update(cx, |state, cx| {
                if state.toast.as_ref().is_some_and(|toast| toast.id == id) {
                    state.toast = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn topic_row(&self, agent: AgentId, surface: v3::SurfaceId) -> Option<TopicRow> {
        let mut found = None;
        for row in self.agent_topics(agent) {
            if row.surface == surface {
                found = Some(row);
            }
        }
        found
    }

    fn lead_of(&self, surface: v3::SurfaceId) -> Option<AgentId> {
        let mut found = None;
        for candidate in &self.surfaces {
            if candidate.id == surface {
                found = candidate.lead_agent_id.map(link::agent_id);
            }
        }
        found
    }

    fn agent_name(&self, agent: AgentId) -> String {
        match self.directory_agent(agent) {
            Some(known) => known.name.clone(),
            None => "the agent".into(),
        }
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        if let Some(inspector) = &mut self.inspector {
            inspector.filter = filter;
        }
        cx.notify();
    }

    pub fn toggle(&mut self, disclosure: Disclosure, cx: &mut Context<Self>) {
        if let Disclosure::Inspect(message) = disclosure {
            self.settings = None;
            self.automations.open = false;
            self.inspector = Some(Inspector {
                message,
                filter: Filter::All,
            });
            self.ensure_log(message, cx);
            cx.notify();
            return;
        }
        if !self.toggled.remove(&disclosure) {
            self.toggled.insert(disclosure.clone());
        }
        if let Disclosure::Log(message) = disclosure {
            self.ensure_log(message, cx);
        }
        cx.emit(StateEvent::FoldToggled);
        cx.notify();
    }

    fn ensure_log(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let mut found = None;
        for candidate in &self.messages {
            if candidate.id == message {
                found = candidate.run.clone();
            }
        }
        let Some(run) = found else {
            return;
        };
        if self.run_logs.contains_key(&run.id) {
            return;
        }
        self.run_logs.insert(run.id.clone(), RunLog::Loading);
        let request = self.client.run(&link::run_id(&run));
        let id = run.id;
        cx.spawn(async move |this, cx| {
            let detail = request.await;
            this.update(cx, |state, cx| {
                let log = match detail {
                    Ok(detail) => RunLog::Loaded(Box::new(detail)),
                    Err(_error) => RunLog::Failed,
                };
                state.run_logs.insert(id, log);
                cx.emit(StateEvent::FoldToggled);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_failed_logs(&mut self, cx: &mut Context<Self>) {
        let mut failed = Vec::new();
        for message in &self.messages {
            if let Some(run) = &message.run
                && runlog::opens_by_default(run)
                && !self.run_logs.contains_key(&run.id)
            {
                failed.push(message.id);
            }
        }
        for message in failed {
            self.ensure_log(message, cx);
        }
    }

    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar = match self.sidebar {
            SidebarVisibility::Shown => SidebarVisibility::Hidden,
            SidebarVisibility::Hidden => SidebarVisibility::Shown,
        };
        cx.notify();
    }

    pub fn select(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        let mut known = false;
        for candidate in &self.channels {
            if candidate.id == channel {
                known = true;
            }
        }
        if !known {
            return;
        }
        self.view = View::Conversation;
        self.search.mode = Mode::Closed;
        if self.selected == Some(channel) && self.is_detached() {
            self.return_to_newest(cx);
        }
        self.target = None;
        if self.held == Some(channel) && self.selected == Some(channel) {
            self.held = None;
            self.read_to_newest(cx);
        }
        if self.selected != Some(channel) {
            self.enter(channel);
            self.visit(self.archived(channel));
            self.load_page(channel, cx);
        }
        cx.emit(StateEvent::SelectionChanged);
        cx.notify();
    }

    fn close_channel(&mut self) {
        self.held = None;
        self.replying = None;
        self.seen.clear();
        self.arrived.clear();
        self.divider = None;
        self.selected = None;
        self.halt();
        self.inspector = None;
        self.pending.clear();
        self.unload();
    }

    fn enter(&mut self, channel: ChannelId) {
        self.close_channel();
        self.divider = self.divider_for(channel);
        self.selected = Some(channel);
        if let Some(settings) = &mut self.settings {
            settings.back = None;
            match settings.target {
                Target::Channel(_) => settings.target = Target::Channel(channel),
                Target::Agent(_) => {}
                Target::Me => {}
            }
        }
        self.forget_finished_runs();
        self.send_focus();
    }

    fn unload(&mut self) {
        self.window += 1;
        self.messages.clear();
        self.fires.clear();
        self.history = History::Unknown;
        self.ahead = Ahead::Newest;
        self.skipped = None;
        self.following = true;
        self.landing = Landing::Unread;
    }

    fn visit(&mut self, archived: Option<ChannelId>) {
        if self.visiting == archived {
            return;
        }
        self.visiting = archived;
        self.rebuild_channels();
    }

    fn archived(&self, channel: ChannelId) -> Option<ChannelId> {
        for surface in &self.surfaces {
            if link::channel_id(surface.id) == channel && surface.archived_at.is_some() {
                return Some(channel);
            }
        }
        None
    }

    pub fn landing(&self) -> Landing {
        self.landing
    }

    pub fn is_detached(&self) -> bool {
        self.ahead != Ahead::Newest
    }

    pub fn ahead(&self) -> Ahead {
        self.ahead
    }

    pub fn target(&self) -> Option<MessageId> {
        self.target
    }

    pub fn return_to_newest(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.selected else {
            return;
        };
        self.target = None;
        self.unload();
        self.load_page(channel, cx);
        cx.emit(StateEvent::WindowOpened);
        cx.notify();
    }

    fn leave_window(&mut self, cx: &mut Context<Self>) {
        if !self.is_detached() {
            return;
        }
        self.return_to_newest(cx);
        self.landing = Landing::End;
    }

    fn sent_from(&mut self, channel: ChannelId, window: u64, cx: &mut Context<Self>) {
        if self.selected == Some(channel) && self.window == window {
            self.leave_window(cx);
        }
    }

    fn open_message(&mut self, found: &Found, cx: &mut Context<Self>) {
        let mut loaded = false;
        if self.selected == Some(found.channel) {
            for message in &self.messages {
                if message.id == found.message {
                    loaded = true;
                }
            }
        }
        self.view = View::Conversation;
        self.target = Some(found.message);
        self.search.unopened = None;
        if loaded {
            cx.emit(StateEvent::Reveal(found.message));
            cx.notify();
            return;
        }
        self.visit(match found.shelf {
            Filed::Archived => Some(found.channel),
            Filed::Listed => None,
        });
        if self.selected == Some(found.channel) {
            self.unload();
        } else {
            self.enter(found.channel);
        }
        self.following = false;
        self.ahead = Ahead::Loading;
        let window = self.window;
        let request = self.client.messages_around(
            link::surface_id(found.channel),
            link::v3_message_id(found.message),
            PAGE,
        );
        cx.spawn(async move |this, cx| {
            let page = request.await;
            this.update(cx, |state, cx| {
                if state.window == window {
                    state.newer_loaded(page, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.emit(StateEvent::WindowOpened);
        cx.notify();
    }

    pub fn load_newer(&mut self, cx: &mut Context<Self>) {
        match self.ahead {
            Ahead::More => {}
            Ahead::Newest => return,
            Ahead::Loading => return,
        }
        let (Some(channel), Some(last)) = (self.selected, self.messages.last()) else {
            return;
        };
        let last = last.id;
        let window = self.window;
        self.ahead = Ahead::Loading;
        let request =
            self.client
                .messages_after(link::surface_id(channel), link::v3_message_id(last), PAGE);
        cx.spawn(async move |this, cx| {
            let page = request.await;
            this.update(cx, |state, cx| {
                if state.window == window {
                    state.newer_loaded(page, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn newer_loaded(
        &mut self,
        page: Result<v3::MessagesPage, v3::ApiError>,
        cx: &mut Context<Self>,
    ) {
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                self.ahead = Ahead::More;
                if self.messages.is_empty() {
                    self.search.unopened = Some(failure_reason(&error));
                    self.return_to_newest(cx);
                }
                return;
            }
        };
        let opened = self.messages.is_empty();
        if opened {
            self.history = if page.has_more {
                History::More
            } else {
                History::Complete
            };
        }
        for message in &page.messages {
            self.messages.push(link::message(message));
        }
        let last = self.messages.last().map(|message| message.id);
        self.ahead = if page.has_newer == Some(true) || self.skipped > last {
            Ahead::More
        } else {
            Ahead::Newest
        };
        self.merge_fires(page.automations);
        if let (Some(chains), Some(channel)) = (page.chains, self.selected) {
            self.replace_chains(link::surface_id(channel), chains);
        }
        self.fill_waveforms(cx);
        self.fill_message_pictures(cx);
        self.fill_files(cx);
        self.open_failed_logs(cx);
        cx.emit(if opened {
            StateEvent::MessagesLoaded
        } else {
            StateEvent::OlderLoaded
        });
        cx.notify();
    }

    pub fn search(&self) -> &Search {
        &self.search
    }

    pub fn is_searching(&self) -> bool {
        self.search.mode != Mode::Closed
    }

    pub fn open_search(&mut self, cx: &mut Context<Self>) {
        if self.is_searching() {
            return;
        }
        self.search.mode = Mode::Open {
            view: self.view,
            channel: self.selected,
            window: self.window,
        };
        cx.notify();
    }

    pub fn leave_search(&mut self, cx: &mut Context<Self>) {
        let Mode::Open {
            view,
            channel,
            window,
        } = self.search.mode
        else {
            return;
        };
        self.search.mode = Mode::Closed;
        self.target = None;
        if self.window != window {
            match channel {
                Some(channel) => self.go_back(channel, cx),
                None => {
                    self.close_channel();
                    self.close_settings_of_channel();
                    self.visit(None);
                }
            }
        }
        self.view = view;
        cx.emit(StateEvent::SelectionChanged);
        cx.notify();
    }

    fn close_settings_of_channel(&mut self) {
        let Some(settings) = &self.settings else {
            return;
        };
        match settings.target {
            Target::Channel(_) => self.settings = None,
            Target::Agent(_) => {}
            Target::Me => {}
        }
    }

    fn go_back(&mut self, channel: ChannelId, cx: &mut Context<Self>) {
        if self.selected != Some(channel) {
            if let Some(archived) = self.archived(channel) {
                self.visit(Some(archived));
            }
            self.select(channel, cx);
        }
        if self.is_detached() {
            self.return_to_newest(cx);
        }
    }

    pub fn stay_in_channel(&mut self, cx: &mut Context<Self>) {
        self.search.mode = Mode::Closed;
        self.view = View::Conversation;
        cx.emit(StateEvent::SelectionChanged);
        cx.notify();
    }

    pub fn set_search(&mut self, query: String, cx: &mut Context<Self>) {
        let query = query.trim().to_string();
        if self.search.query == query {
            return;
        }
        self.search.query = query.clone();
        self.search.asked += 1;
        self.search.chosen = None;
        self.search.unopened = None;
        if query.is_empty() {
            self.search.forget_results();
            self.search.phase = Phase::Idle;
            cx.notify();
            return;
        }
        self.search.phase = Phase::Loading;
        let asked = self.search.asked;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_PAUSE).await;
            this.update(cx, |state, cx| {
                if state.search.asked == asked {
                    state.request_results(None, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    pub fn search_older(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.search.results.last() else {
            return;
        };
        if !self.search.more || self.search.phase == Phase::Loading {
            return;
        }
        let last = last.message;
        self.search.phase = Phase::Loading;
        self.request_results(Some(last), cx);
        cx.notify();
    }

    fn request_results(&mut self, before: Option<MessageId>, cx: &mut Context<Self>) {
        let asked = self.search.asked;
        let request = self
            .client
            .search(&self.search.query, before.map(link::v3_message_id));
        cx.spawn(async move |this, cx| {
            let page = request.await;
            this.update(cx, |state, cx| {
                if state.search.asked != asked {
                    return;
                }
                match page {
                    Ok(page) => state.results_loaded(before, page),
                    Err(error) => {
                        if before.is_none() {
                            state.search.forget_results();
                        }
                        state.search.phase = Phase::Failed(failure_reason(&error));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn results_loaded(&mut self, before: Option<MessageId>, page: v3::SearchPage) {
        if before.is_none() {
            self.search.results.clear();
        }
        for result in page.results {
            self.search
                .results
                .push(link::found(result, &self.surfaces));
        }
        self.search.more = page.has_more;
        self.search.total = page.total as usize;
        self.search.channels = page.surface_count as usize;
        self.search.phase = Phase::Ready;
    }

    pub fn choose_result(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let mut chosen = None;
        for found in &self.search.results {
            if found.message == message {
                chosen = Some(found.clone());
            }
        }
        let Some(found) = chosen else {
            return;
        };
        self.search.chosen = Some(message);
        self.open_message(&found, cx);
    }

    pub fn step_result(&mut self, step: Direction, cx: &mut Context<Self>) {
        let Some(next) = self.search.next(step) else {
            if step == Direction::Down {
                self.search_older(cx);
            }
            return;
        };
        self.choose_result(next, cx);
    }

    pub fn activate_segment(&mut self, segment: Segment, cx: &mut Context<Self>) {
        self.search.mode = Mode::Closed;
        match segment {
            Segment::Agents => self.view = View::Agents,
            Segment::Channel => self.view = View::Conversation,
            Segment::Automations => {
                self.view = View::Automations;
                self.load_tasks(cx);
            }
        }
        cx.notify();
    }

    pub fn send(&mut self, body: String, cx: &mut Context<Self>) -> Result<()> {
        self.send_draft(
            Draft {
                body,
                addressed: None,
                files: Vec::new(),
            },
            cx,
        )
    }

    pub fn send_draft(&mut self, draft: Draft, cx: &mut Context<Self>) -> Result<()> {
        let Draft {
            body,
            addressed,
            files,
        } = draft;
        let text = body.trim().to_string();
        if !files.is_empty() {
            return self.send_files(text, addressed, files, cx);
        }
        if text.is_empty() {
            return Ok(());
        }
        let Some(channel) = self.selected else {
            bail!("no channel is selected");
        };
        self.leave_window(cx);
        let client_message_id = ClientMessageId::random();
        let reply_to = self.replying.take().map(|quoted| quoted.id);
        self.next_local -= 1;
        let local = MessageId(self.next_local);
        self.messages.push(Message {
            id: local,
            author: Author::User,
            body: vec![Span::Text(text.clone())],
            sent_at: OffsetDateTime::now_utc(),
            voice: None,
            attachments: Vec::new(),
            run: None,
            weight: Weight::Mine,
            reply_to,
            suggestions: None,
        });
        self.pending.push(Pending {
            client_message_id: client_message_id.clone(),
            local,
        });
        let post = Post {
            text: text.clone(),
            addressed_agent_id: addressed.map(link::v3_agent_id),
            client_message_id: client_message_id.clone(),
            reply_to_message_id: reply_to.map(link::v3_message_id),
        };
        let request = self.client.post(link::surface_id(channel), &post);
        cx.spawn(async move |this, cx| {
            let posted = request.await;
            this.update(cx, |state, cx| {
                state.posted(client_message_id, posted, body, cx)
            })
            .ok();
        })
        .detach();
        cx.emit(StateEvent::MessageAppended);
        cx.notify();
        Ok(())
    }

    #[cfg(test)]
    pub fn offer(&mut self, answer: MessageId, option: &str) {
        for message in &mut self.messages {
            if message.id == answer {
                message.suggestions = Some(tuclaw_core::model::Suggestions {
                    options: vec![option.to_string()],
                    choice: Choice::Open,
                });
            }
        }
    }

    pub fn choose_reply(&mut self, answer: MessageId, option: String, cx: &mut Context<Self>) {
        if self.selected.is_none() {
            return;
        }
        let mut offered = false;
        for message in &mut self.messages {
            if message.id != answer {
                continue;
            }
            let Some(suggestions) = &mut message.suggestions else {
                continue;
            };
            if suggestions.choice == Choice::Open && suggestions.options.contains(&option) {
                suggestions.choice = Choice::Chosen(option.clone());
                offered = true;
            }
        }
        if !offered {
            return;
        }
        self.leave_window(cx);
        let client_message_id = ClientMessageId::random();
        self.next_local -= 1;
        let local = MessageId(self.next_local);
        self.messages.push(Message {
            id: local,
            author: Author::User,
            body: vec![Span::Text(option.clone())],
            sent_at: crate::local::now(),
            voice: None,
            attachments: Vec::new(),
            run: None,
            weight: Weight::Mine,
            reply_to: Some(answer),
            suggestions: None,
        });
        self.pending.push(Pending {
            client_message_id: client_message_id.clone(),
            local,
        });
        let tap = v3::ReplyPost {
            option: option.clone(),
            client_message_id: client_message_id.clone(),
        };
        let request = self.client.reply(link::v3_message_id(answer), &tap);
        cx.spawn(async move |this, cx| {
            let posted = request.await;
            this.update(cx, |state, cx| {
                state.tapped(
                    Tapped {
                        answer,
                        option,
                        client_message_id,
                        posted,
                    },
                    cx,
                )
            })
            .ok();
        })
        .detach();
        cx.emit(StateEvent::MessageAppended);
        cx.notify();
    }

    fn tapped(&mut self, tapped: Tapped, cx: &mut Context<Self>) {
        let Tapped {
            answer,
            option,
            client_message_id,
            posted,
        } = tapped;
        let choice = match posted {
            Ok(posted) => {
                self.posted(client_message_id, Ok(posted), option, cx);
                return;
            }
            Err(v3::ApiError::Conflict(_)) => Choice::Closed,
            Err(_error) => Choice::Open,
        };
        let mut local = None;
        for (position, pending) in self.pending.iter().enumerate() {
            if pending.client_message_id == client_message_id {
                local = Some((position, pending.local));
            }
        }
        if let Some((position, id)) = local {
            self.pending.remove(position);
            self.messages.retain(|message| message.id != id);
        }
        let mut answered = false;
        for message in &self.messages {
            let MessageId(raw) = message.id;
            if raw > 0 && message.reply_to == Some(answer) {
                answered = true;
            }
        }
        if answered {
            cx.notify();
            return;
        }
        for message in &mut self.messages {
            if message.id != answer {
                continue;
            }
            let Some(suggestions) = &mut message.suggestions else {
                continue;
            };
            if suggestions.choice == Choice::Chosen(option.clone()) {
                suggestions.choice = choice.clone();
            }
        }
        if choice == Choice::Open {
            cx.emit(StateEvent::SendFailed(option));
        }
        cx.notify();
    }

    fn close_replies(&mut self, written: &v3::Message) {
        let closes = match written.author.kind {
            v3::AuthorKind::User => true,
            v3::AuthorKind::Agent => false,
            v3::AuthorKind::System => false,
            v3::AuthorKind::Unknown => false,
        };
        if !closes {
            return;
        }
        let id = link::message_id(written.id);
        let replied = written.reply_to_message_id.map(link::message_id);
        for message in &mut self.messages {
            let MessageId(raw) = message.id;
            if raw <= 0 || message.id >= id {
                continue;
            }
            let Some(suggestions) = &mut message.suggestions else {
                continue;
            };
            let picked = replied == Some(message.id) && suggestions.options.contains(&written.text);
            if picked {
                suggestions.choice = Choice::Chosen(written.text.clone());
                continue;
            }
            if suggestions.choice == Choice::Open {
                suggestions.choice = Choice::Closed;
            }
        }
    }

    pub fn interrupt(&mut self, run: &RunId, cx: &mut Context<Self>) {
        let Some(live) = self.runs.get_mut(run) else {
            return;
        };
        live.mark_stopping();
        let request = self.client.interrupt(run);
        cx.spawn(async move |_this, _cx| {
            request.await.ok();
        })
        .detach();
        cx.emit(StateEvent::RunsChanged);
        cx.notify();
    }

    pub fn wired_ids(&self, channel: ChannelId) -> Vec<AgentId> {
        let mut ids = Vec::new();
        for agent in self.wired_directory(channel) {
            ids.push(link::agent_id(agent.id));
        }
        ids
    }

    fn wired_directory(&self, channel: ChannelId) -> Vec<&v3::Agent> {
        let surface = link::surface_id(channel);
        let mut wired = Vec::new();
        for candidate in &self.surfaces {
            if candidate.id != surface {
                continue;
            }
            for wiring in &candidate.agents {
                for agent in &self.directory {
                    if agent.id == wiring.agent_id && agent.archived_at.is_none() {
                        wired.push(agent);
                    }
                }
            }
        }
        wired
    }

    pub fn mention_candidates(&self, query: &str) -> Vec<Mention> {
        let Some(channel) = self.selected else {
            return Vec::new();
        };
        let query = query.to_lowercase();
        let mut found = Vec::new();
        for agent in self.wired_directory(channel) {
            let v3::Agent {
                id,
                name,
                ident,
                bot_username,
                ..
            } = agent;
            let mut names = vec![ident.to_lowercase(), name.to_lowercase()];
            if let Some(bot) = bot_username {
                names.push(bot.to_lowercase());
            }
            let mut matches = query.is_empty();
            for candidate in &names {
                if candidate.starts_with(&query) {
                    matches = true;
                }
            }
            if matches {
                found.push(Mention {
                    agent: link::agent_id(*id),
                    name: name.clone(),
                    ident: ident.clone(),
                });
            }
        }
        found
    }

    pub fn replying(&self) -> Option<&Message> {
        self.replying.as_ref()
    }

    pub fn start_reply(&mut self, message: MessageId, cx: &mut Context<Self>) {
        let MessageId(raw) = message;
        if raw <= 0 {
            return;
        }
        let mut quoted = None;
        for candidate in &self.messages {
            if candidate.id == message {
                quoted = Some(candidate.clone());
            }
        }
        if quoted.is_none() {
            return;
        }
        self.replying = quoted;
        cx.emit(StateEvent::ReplyStarted);
        cx.notify();
    }

    pub fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        if self.replying.take().is_some() {
            cx.notify();
        }
    }

    fn posted(
        &mut self,
        client_message_id: ClientMessageId,
        posted: Result<v3::Posted, v3::ApiError>,
        body: String,
        cx: &mut Context<Self>,
    ) {
        let mut index = None;
        for (position, pending) in self.pending.iter().enumerate() {
            if pending.client_message_id == client_message_id {
                index = Some(position);
            }
        }
        let Some(index) = index else {
            return;
        };
        let local = self.pending[index].local;
        match posted {
            Ok(posted) => {
                let v3::MessageId(real) = posted.message_id;
                let real = MessageId(real);
                let mut seen = false;
                for message in &self.messages {
                    if message.id == real {
                        seen = true;
                    }
                }
                if seen {
                    self.messages.retain(|message| message.id != local);
                } else {
                    for message in &mut self.messages {
                        if message.id == local {
                            message.id = real;
                        }
                    }
                }
                self.pending.remove(index);
            }
            Err(_error) => {
                self.pending.remove(index);
                self.messages.retain(|message| message.id != local);
                cx.emit(StateEvent::SendFailed(body));
            }
        }
        cx.notify();
    }

    pub fn history(&self) -> History {
        self.history
    }

    fn oldest_loaded(&self) -> Option<v3::MessageId> {
        let mut oldest = None;
        for message in &self.messages {
            let MessageId(raw) = message.id;
            if raw > 0 {
                oldest = Some(oldest.map_or(raw, |current: i64| current.min(raw)));
            }
        }
        oldest.map(v3::MessageId)
    }

    pub fn load_older(&mut self, cx: &mut Context<Self>) {
        match self.history {
            History::More => {}
            History::Unknown => return,
            History::Loading => return,
            History::Complete => return,
        }
        let Some(channel) = self.selected else {
            return;
        };
        let Some(v3::MessageId(oldest)) = self.oldest_loaded() else {
            return;
        };
        self.history = History::Loading;
        let window = self.window;
        let request =
            self.client
                .messages_before(link::surface_id(channel), v3::MessageId(oldest), PAGE);
        cx.spawn(async move |this, cx| {
            let page = request.await;
            this.update(cx, |state, cx| {
                if state.window == window {
                    state.older_loaded(channel, page, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn older_loaded(
        &mut self,
        channel: ChannelId,
        page: Result<v3::MessagesPage, v3::ApiError>,
        cx: &mut Context<Self>,
    ) {
        if self.selected != Some(channel) {
            return;
        }
        let page = match page {
            Ok(page) => page,
            Err(_error) => {
                self.history = History::More;
                return;
            }
        };
        let mut older = Vec::new();
        for message in &page.messages {
            let mapped = link::message(message);
            let mut known = false;
            for candidate in &self.messages {
                if candidate.id == mapped.id {
                    known = true;
                }
            }
            if !known {
                older.push(mapped);
            }
        }
        self.history = if page.has_more {
            History::More
        } else {
            History::Complete
        };
        self.merge_fires(page.automations);
        if older.is_empty() {
            return;
        }
        older.append(&mut self.messages);
        self.messages = older;
        self.fill_waveforms(cx);
        self.fill_message_pictures(cx);
        self.fill_files(cx);
        self.open_failed_logs(cx);
        cx.emit(StateEvent::OlderLoaded);
        cx.notify();
    }

    fn load_page(&self, channel: ChannelId, cx: &mut Context<Self>) {
        let window = self.window;
        let request = self.client.messages(link::surface_id(channel), PAGE);
        cx.spawn(async move |this, cx| {
            let page = request.await;
            this.update(cx, |state, cx| {
                if state.window == window {
                    state.page_loaded(channel, page, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn retry_page(&self, channel: ChannelId, cx: &mut Context<Self>) {
        let window = self.window;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAGE_RETRY).await;
            this.update(cx, |state, cx| {
                if state.window == window {
                    state.load_page(channel, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn page_loaded(
        &mut self,
        channel: ChannelId,
        page: Result<v3::MessagesPage, v3::ApiError>,
        cx: &mut Context<Self>,
    ) {
        if self.selected != Some(channel) || self.is_detached() {
            return;
        }
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                self.link = Link::Failed(error.to_string());
                if self.history == History::Unknown {
                    self.retry_page(channel, cx);
                }
                cx.notify();
                return;
            }
        };
        if self.control.is_some() {
            self.link = Link::Live;
        }
        let mut messages = Vec::new();
        for message in &page.messages {
            messages.push(link::message(message));
        }
        for message in &self.messages {
            let mut fetched = false;
            for candidate in &messages {
                if candidate.id == message.id {
                    fetched = true;
                }
            }
            if !fetched {
                messages.push(message.clone());
            }
        }
        self.messages = messages;
        if let Some(cursor) = self.cursors.get(&channel) {
            for message in &self.messages {
                let MessageId(raw) = message.id;
                if raw > 0 && message.id <= *cursor {
                    self.seen.insert(message.id);
                }
            }
        }
        self.merge_fires(page.automations);
        if let Some(chains) = page.chains {
            self.replace_chains(link::surface_id(channel), chains);
        }
        self.history = if page.has_more {
            History::More
        } else {
            History::Complete
        };
        self.fill_waveforms(cx);
        self.fill_message_pictures(cx);
        self.fill_files(cx);
        self.open_failed_logs(cx);
        cx.emit(StateEvent::MessagesLoaded);
        cx.notify();
    }

    fn directory_loaded(
        &mut self,
        surfaces: Vec<v3::Surface>,
        agents: Vec<v3::Agent>,
        cx: &mut Context<Self>,
    ) {
        for surface in &surfaces {
            if let Some(cursor) = surface.last_read_message_id {
                self.cursors
                    .insert(link::channel_id(surface.id), link::message_id(cursor));
            }
        }
        self.surfaces = surfaces;
        self.rebuild_channels();
        self.directory = agents;
        self.refresh_agents();
        self.fill_pictures(cx);
        self.load_invites(cx);
        let selected = match self.selected {
            Some(selected) => Some(selected),
            None => self.channels.first().map(|channel| channel.id),
        };
        if let Some(selected) = selected {
            if self.selected == Some(selected) {
                self.send_focus();
            } else {
                self.target = None;
                self.enter(selected);
            }
            if !self.is_detached() {
                self.load_page(selected, cx);
            }
        }
        cx.emit(StateEvent::SelectionChanged);
        cx.notify();
    }

    fn connected(
        &mut self,
        head: Seq,
        control: UnboundedSender<ClientFrame>,
        fresh: bool,
        cx: &mut Context<Self>,
    ) {
        if fresh {
            self.last_seq = Some(head);
        }
        self.news_after = Some(head);
        self.control = Some(control);
        self.link = Link::Live;
        self.send_focus();
        cx.notify();
    }

    fn disconnected(&mut self, cx: &mut Context<Self>) -> Option<Seq> {
        self.control = None;
        self.link = Link::Reconnecting;
        cx.notify();
        self.last_seq
    }

    fn failed(&mut self, reason: String, cx: &mut Context<Self>) {
        self.link = Link::Failed(reason);
        cx.notify();
    }

    fn send_focus(&self) {
        let (Some(control), Some(selected)) = (&self.control, self.selected) else {
            return;
        };
        let focus = ClientFrame::Focus {
            surface_ids: vec![link::surface_id(selected)],
        };
        control.unbounded_send(focus).ok();
    }

    fn forget_finished_runs(&mut self) {
        let mut live = BTreeMap::new();
        for (id, run) in std::mem::take(&mut self.runs) {
            if !run.state.is_finished() {
                live.insert(id, run);
            }
        }
        self.runs = live;
    }

    fn refresh_agents(&mut self) {
        let mut agents = Vec::new();
        for agent in &self.directory {
            let mut busy_on = None;
            for run in self.runs.values() {
                if run.agent_id != agent.id || run.state.is_finished() {
                    continue;
                }
                for surface in &self.surfaces {
                    if Some(surface.id) == run.surface_id {
                        busy_on = Some(surface.name.as_str());
                    }
                }
            }
            agents.push(link::agent(agent, busy_on));
        }
        self.agents = agents;
    }

    fn apply(&mut self, frame: Frame, cx: &mut Context<Self>) {
        if let Some(seq) = frame.seq()
            && self.last_seq.is_none_or(|last| seq > last)
        {
            self.last_seq = Some(seq);
        }
        let changed = match &frame {
            Frame::Hello(hello) => {
                self.last_seq = Some(hello.head);
                false
            }
            Frame::Gap(_) => {
                self.runs.clear();
                self.queued.clear();
                self.chains.clear();
                true
            }
            Frame::InputAccepted(accepted) => self.accept(*accepted),
            Frame::InputClaimed(event) => {
                let ended = self.end_claimed(event.body.input_id);
                self.apply_to_run(&frame) || ended
            }
            Frame::RunStarted(event) => {
                let mut claimed = None;
                for (index, queued) in self.queued.iter_mut().enumerate() {
                    if queued.start(event) {
                        claimed = Some(index);
                        break;
                    }
                }
                let mut run = match claimed {
                    Some(index) => self.queued.remove(index),
                    None => match self.runs.remove(&event.run_id) {
                        Some(mut known) => {
                            known.apply(&frame);
                            known
                        }
                        None => Run::from_started(event),
                    },
                };
                for delta in self.early.remove(&event.run_id).unwrap_or_default() {
                    run.apply(&Frame::TextDelta(delta));
                }
                self.runs.insert(event.run_id.clone(), run);
                true
            }
            Frame::RunSnapshot(snapshot) => {
                match self.runs.get_mut(&snapshot.run_id) {
                    Some(run) => {
                        run.apply(&frame);
                    }
                    None => {
                        self.runs
                            .insert(snapshot.run_id.clone(), Run::from_snapshot(snapshot));
                    }
                }
                true
            }
            Frame::TextDelta(delta) => match self.runs.get_mut(&delta.run_id) {
                Some(run) => run.apply(&frame) == Applied::Changed,
                None => {
                    self.early
                        .entry(delta.run_id.clone())
                        .or_default()
                        .push(delta.clone());
                    false
                }
            },
            Frame::MessageCreated(created) => {
                let news = self.news_after.is_some_and(|head| created.seq > head);
                if news {
                    self.alert_for(&created.message, cx);
                }
                self.message_created(&created.message, cx);
                false
            }
            Frame::TaskFired(fired) => {
                self.task_fired(fired, cx);
                false
            }
            Frame::SurfaceRead(read) => {
                self.surface_read(read, cx);
                false
            }
            Frame::SurfaceUpdated(updated) => {
                self.surface_updated(updated, cx);
                false
            }
            Frame::ChainUpdated(updated) => {
                self.chain_updated(updated.chain.clone(), cx);
                false
            }
            Frame::GroupsChanged(changed) => {
                self.groups_changed(changed.groups.clone(), cx);
                false
            }
            Frame::StepText(_) => self.apply_to_run(&frame),
            Frame::ToolStarted(_) => self.apply_to_run(&frame),
            Frame::ToolFinished(_) => self.apply_to_run(&frame),
            Frame::Task(_) => self.apply_to_run(&frame),
            Frame::Status(_) => self.apply_to_run(&frame),
            Frame::RunReset(_) => self.apply_to_run(&frame),
            Frame::RunFinished(_) => {
                let changed = self.apply_to_run(&frame);
                self.close_quiet_run(&frame) || changed
            }
            Frame::Unknown(_) => false,
        };
        if changed {
            self.refresh_agents();
            cx.emit(StateEvent::RunsChanged);
            cx.notify();
        }
    }

    fn accept(&mut self, accepted: InputAccepted) -> bool {
        for run in self.runs.values() {
            if run.input_ids.contains(&accepted.input_id) {
                return false;
            }
        }
        self.queued.push(Run::queued(accepted));
        true
    }

    fn end_claimed(&mut self, input: v3::InputId) -> bool {
        let mut waiting = Vec::new();
        let mut ended = false;
        for run in std::mem::take(&mut self.queued) {
            if run.input_ids.contains(&input) {
                ended = true;
                continue;
            }
            waiting.push(run);
        }
        self.queued = waiting;
        ended
    }

    fn apply_to_run(&mut self, frame: &Frame) -> bool {
        let Some(run_id) = frame.run_id() else {
            return false;
        };
        let Some(run) = self.runs.get_mut(run_id) else {
            return false;
        };
        run.apply(frame) == Applied::Changed
    }

    fn close_quiet_run(&mut self, frame: &Frame) -> bool {
        let Some(run_id) = frame.run_id() else {
            return false;
        };
        let Some(run) = self.runs.get(run_id) else {
            return false;
        };
        if run.state != RunState::Ok {
            return false;
        }
        self.runs.remove(run_id);
        true
    }

    pub fn badge_count(&self) -> usize {
        let mut count = 0;
        for channel in &self.channels {
            if self.archived(channel.id).is_some() {
                continue;
            }
            let number = if channel.muted {
                channel.replies
            } else {
                channel.unread
            };
            count += match (number, channel.marked) {
                (0, true) => 1,
                (number, _) => number,
            };
        }
        count
    }

    fn alert_for(&self, message: &v3::Message, cx: &mut Context<Self>) {
        let Some(agent) = alerting_agent(message) else {
            return;
        };
        let channel = link::channel_id(message.surface_id);
        if self.archived(channel).is_some() {
            return;
        }
        let mut found = None;
        for candidate in &self.channels {
            if candidate.id == channel {
                found = Some((candidate.name.clone(), candidate.muted));
            }
        }
        let Some((name, muted)) = found else {
            return;
        };
        if muted && link::weight(message) != Weight::Reply {
            return;
        }
        let shown = self.selected == Some(channel);
        if shown && self.attentive() && self.following {
            return;
        }
        let title = match agent.and_then(|agent| self.directory_agent(link::agent_id(agent))) {
            Some(author) => format!("#{name} · {}", author.name),
            None => format!("#{name}"),
        };
        cx.emit(StateEvent::Alert(Alert {
            channel,
            message: link::message_id(message.id),
            title,
            body: alert_body(&message.text),
        }));
    }

    fn message_created(&mut self, message: &v3::Message, cx: &mut Context<Self>) {
        if let Some(run_id) = &message.run_id
            && ends_its_run(message.kind)
            && let Some(run) = self.runs.get(run_id)
            && run.state != RunState::Interrupted
        {
            self.runs.remove(run_id);
            self.refresh_agents();
            cx.emit(StateEvent::RunsChanged);
        }
        let shown = self.selected == Some(link::channel_id(message.surface_id));
        if shown && self.held == self.selected {
            self.held = None;
        }
        if !(shown && self.attentive() && self.following) {
            self.count_unread(message, cx);
        }
        if !shown {
            return;
        }
        if counts_as_unread(message) {
            self.arrived.insert(link::message_id(message.id));
        }
        self.close_replies(message);
        if self.is_detached() {
            self.skipped = self.skipped.max(Some(link::message_id(message.id)));
            cx.notify();
            return;
        }
        let mapped = link::message(message);
        let mut pending = None;
        if let Some(id) = &message.client_message_id {
            for (index, candidate) in self.pending.iter().enumerate() {
                if &candidate.client_message_id == id {
                    pending = Some(index);
                }
            }
        }
        if let Some(index) = pending {
            let local = self.pending.remove(index).local;
            self.messages.retain(|candidate| candidate.id != local);
        }
        let mut seen = false;
        for candidate in &mut self.messages {
            if candidate.id == mapped.id {
                *candidate = mapped.clone();
                seen = true;
            }
        }
        if !seen {
            self.messages.push(mapped);
            self.fill_waveforms(cx);
            self.fill_message_pictures(cx);
            self.fill_files(cx);
            self.fill_files(cx);
            self.open_failed_logs(cx);
        }
        cx.emit(StateEvent::MessageAppended);
        cx.notify();
    }
}

fn failure_reason(error: &v3::ApiError) -> String {
    match error {
        v3::ApiError::Invalid(message) => message.clone(),
        v3::ApiError::Refused { code: _, message } => message.clone(),
        v3::ApiError::Unauthorized => error.to_string(),
        v3::ApiError::NotFound => error.to_string(),
        v3::ApiError::Conflict(message) => message.clone(),
        v3::ApiError::Unavailable => error.to_string(),
        v3::ApiError::Transport(_) => error.to_string(),
        v3::ApiError::Decode(_) => error.to_string(),
    }
}

fn safe_name(name: &str) -> String {
    let mut safe = String::new();
    for letter in name.chars() {
        match letter {
            '/' | '\\' | ':' => safe.push('_'),
            letter => safe.push(letter),
        }
    }
    match safe.trim_start_matches('.') {
        "" => "file".to_string(),
        _ => safe,
    }
}

fn write_file(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, bytes)
}

fn counts_as_unread(message: &v3::Message) -> bool {
    match message.author.kind {
        v3::AuthorKind::User => false,
        v3::AuthorKind::Agent => true,
        v3::AuthorKind::System => true,
        v3::AuthorKind::Unknown => true,
    }
}

fn alerting_agent(message: &v3::Message) -> Option<Option<v3::AgentId>> {
    let v3::Author { kind, agent_id } = &message.author;
    let by_agent = match kind {
        v3::AuthorKind::Agent => true,
        v3::AuthorKind::System => true,
        v3::AuthorKind::User => false,
        v3::AuthorKind::Unknown => false,
    };
    if !by_agent {
        return None;
    }
    let alerts = match message.kind {
        v3::MessageKind::Answer => true,
        v3::MessageKind::Post => true,
        v3::MessageKind::Notice => agent_id.is_some_and(|agent| agent.0 != 0),
        v3::MessageKind::A2a => false,
        v3::MessageKind::User => false,
        v3::MessageKind::Unknown => false,
    };
    if !alerts {
        return None;
    }
    Some(*agent_id)
}

fn alert_body(text: &str) -> String {
    let line = plain::plain_text(text);
    if line.chars().count() <= ALERT_LIMIT {
        return line;
    }
    let mut clipped: String = line.chars().take(ALERT_LIMIT).collect();
    clipped.push('…');
    clipped
}

async fn waveform_for(
    client: &v3::Client,
    cache: Option<PeakCache>,
    voice: Voice,
    cx: &mut AsyncApp,
) -> Option<Waveform> {
    let Voice {
        recording,
        mime,
        duration: _,
    } = voice;
    let RecordingId(raw) = recording;
    let executor = cx.background_executor().clone();
    if let Some(cache) = cache.clone()
        && let Some(waveform) = executor.spawn(async move { cache.read(raw) }).await
    {
        return Some(waveform);
    }
    let bytes = client
        .attachment(link::recording_id(recording))
        .await
        .ok()?;
    let waveform = executor
        .spawn(async move { audio::decode(&mime, bytes).map(|pcm| audio::waveform(&pcm)) })
        .await
        .ok()?;
    if let Some(cache) = cache {
        executor
            .spawn(async move { cache.write(raw, &waveform) })
            .await
            .ok();
    }
    Some(waveform)
}

fn ends_its_run(kind: v3::MessageKind) -> bool {
    match kind {
        v3::MessageKind::Answer => true,
        v3::MessageKind::Notice => true,
        v3::MessageKind::Post => false,
        v3::MessageKind::A2a => false,
        v3::MessageKind::User => false,
        v3::MessageKind::Unknown => false,
    }
}

fn voice_failure(error: &v3::ApiError) -> String {
    match error {
        v3::ApiError::Invalid(message) => message.clone(),
        v3::ApiError::Refused { code: _, message } => message.clone(),
        v3::ApiError::NotFound => "the channel is gone; not sent".into(),
        v3::ApiError::Unauthorized => "the daemon rejected the token".into(),
        v3::ApiError::Conflict(_) => "the recording was already sent elsewhere".into(),
        v3::ApiError::Unavailable => "the daemon is unavailable; not sent".into(),
        v3::ApiError::Transport(_) => "the daemon did not answer; not sent".into(),
        v3::ApiError::Decode(_) => "the daemon answered something unexpected".into(),
    }
}

fn split_emoji(line: &str) -> (Option<String>, String) {
    let line = line.trim();
    let Some((first, rest)) = line.split_once(char::is_whitespace) else {
        return (None, line.to_string());
    };
    if first.chars().any(char::is_alphanumeric) {
        return (None, line.to_string());
    }
    (Some(first.to_string()), rest.trim().to_string())
}

fn invite_message(error: &v3::ApiError) -> String {
    match error {
        v3::ApiError::NotFound => "this daemon does not take guests".into(),
        v3::ApiError::Unavailable => "the daemon is unavailable".into(),
        v3::ApiError::Transport(_) => "the daemon did not answer".into(),
        v3::ApiError::Invalid(_)
        | v3::ApiError::Refused {
            code: _,
            message: _,
        }
        | v3::ApiError::Unauthorized
        | v3::ApiError::Conflict(_)
        | v3::ApiError::Decode(_) => field_message(error),
    }
}

fn field_message(error: &v3::ApiError) -> String {
    match error {
        v3::ApiError::Invalid(message) => message.clone(),
        v3::ApiError::Refused { code: _, message } => message.clone(),
        v3::ApiError::NotFound => "the agent is gone".into(),
        v3::ApiError::Unauthorized => "the daemon rejected the token".into(),
        v3::ApiError::Conflict(message) if !message.is_empty() => message.clone(),
        v3::ApiError::Conflict(_) => "the change conflicts with the current state".into(),
        v3::ApiError::Unavailable => "the daemon is unavailable; not saved".into(),
        v3::ApiError::Transport(_) => "the daemon did not answer; not saved".into(),
        v3::ApiError::Decode(_) => "the daemon answered something unexpected".into(),
    }
}

fn jitter() -> f64 {
    f64::from(OffsetDateTime::now_utc().nanosecond() % 1000) / 1000.0
}

async fn fetch_directory(
    this: &WeakEntity<AppState>,
    client: &v3::Client,
    cx: &mut AsyncApp,
) -> bool {
    if let Ok(groups) = client.groups().await {
        this.update(cx, |state, _cx| state.groups = groups).ok();
    }
    let surfaces = client.surfaces().await;
    let agents = client.agents().await;
    let loaded = match (surfaces, agents) {
        (Ok(surfaces), Ok(agents)) => {
            this.update(cx, |state, cx| state.directory_loaded(surfaces, agents, cx))
        }
        (Err(error), Ok(_)) => this.update(cx, |state, cx| state.failed(error.to_string(), cx)),
        (Ok(_), Err(error)) => this.update(cx, |state, cx| state.failed(error.to_string(), cx)),
        (Err(error), Err(_)) => this.update(cx, |state, cx| state.failed(error.to_string(), cx)),
    };
    if let Ok(me) = client.me().await {
        this.update(cx, |state, cx| state.me_loaded(me, cx)).ok();
    }
    if let Ok(tasks) = client.tasks(v3::TaskScope::Recent).await {
        this.update(cx, |state, cx| state.tasks_loaded(tasks, cx))
            .ok();
    }
    loaded.is_ok()
}

fn is_gap(frame: &Frame) -> bool {
    match frame {
        Frame::Gap(_) => true,
        Frame::Hello(_) => false,
        Frame::RunSnapshot(_) => false,
        Frame::RunStarted(_) => false,
        Frame::StepText(_) => false,
        Frame::ToolStarted(_) => false,
        Frame::ToolFinished(_) => false,
        Frame::Task(_) => false,
        Frame::Status(_) => false,
        Frame::RunReset(_) => false,
        Frame::RunFinished(_) => false,
        Frame::MessageCreated(_) => false,
        Frame::TaskFired(_) => false,
        Frame::SurfaceRead(_) => false,
        Frame::SurfaceUpdated(_) => false,
        Frame::GroupsChanged(_) => false,
        Frame::ChainUpdated(_) => false,
        Frame::TextDelta(_) => false,
        Frame::InputAccepted(_) => false,
        Frame::InputClaimed(_) => false,
        Frame::Unknown(_) => false,
    }
}

async fn run_link(this: WeakEntity<AppState>, client: v3::Client, cx: &mut AsyncApp) {
    let mut backoff = Backoff::default();
    let mut since: Option<Seq> = None;
    loop {
        let connection = client.connect(since).await;
        let mut connection = match connection {
            Ok(connection) => connection,
            Err(error) => {
                let Ok(()) = this.update(cx, |state, cx| state.failed(error.to_string(), cx))
                else {
                    return;
                };
                cx.background_executor()
                    .timer(backoff.next_delay(jitter()))
                    .await;
                continue;
            }
        };
        let Some(Frame::Hello(hello)) = connection.frames.next().await else {
            cx.background_executor()
                .timer(backoff.next_delay(jitter()))
                .await;
            continue;
        };
        backoff.reset();
        let fresh = since.is_none();
        let control = connection.control.clone();
        let Ok(()) = this.update(cx, |state, cx| {
            state.connected(hello.head, control, fresh, cx)
        }) else {
            return;
        };
        if fresh && !fetch_directory(&this, &client, cx).await {
            return;
        }
        while let Some(frame) = connection.frames.next().await {
            let gap = is_gap(&frame);
            let Ok(()) = this.update(cx, |state, cx| state.apply(frame, cx)) else {
                return;
            };
            if gap && !fetch_directory(&this, &client, cx).await {
                return;
            }
        }
        let Ok(last) = this.update(cx, |state, cx| state.disconnected(cx)) else {
            return;
        };
        since = last;
        cx.background_executor()
            .timer(backoff.next_delay(jitter()))
            .await;
    }
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;
    use tuclaw_core::model::{AgentId, AgentStatus, ChannelId};
    use tuclaw_core::v3::{self, AgentId as WireAgent, Scenario};

    use std::time::Duration;

    use gpui::Entity;
    use tuclaw_core::model::MessageId;
    use tuclaw_core::v3::MockTransport;

    use super::{
        AppState, Draft, Filter, Inspector, Link, Player, Segment, SidebarVisibility, TICK, View,
    };
    use crate::testing::{
        FakeSpeaker, channel_named, kitchen_chain, loaded, mocked, play, speaking,
    };

    #[gpui::test]
    fn settings_take_the_run_slot_and_give_it_back(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let inspector = Inspector {
            message: MessageId(7),
            filter: Filter::Tools,
        };
        state.update(cx, |state, cx| {
            state.inspector = Some(inspector);
            state.open_settings(AgentId(3), cx);
        });
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.inspector(), None);
            assert_eq!(
                state.settings(),
                Some(crate::agent_settings::Settings {
                    target: crate::agent_settings::Target::Agent(AgentId(3)),
                    back: Some(inspector),
                })
            );
        });
        state.update(cx, |state, cx| state.open_settings(AgentId(1), cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.settings().and_then(|settings| settings.back),
                Some(inspector)
            );
        });
        state.update(cx, |state, cx| state.back_to_run(cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.settings(), None);
            assert_eq!(state.inspector(), Some(inspector));
        });
    }

    #[gpui::test]
    fn make_lead_demotes_the_old_lead_and_undo_restores_both(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let general = v3::SurfaceId(1);
        state.update(cx, |state, cx| state.make_lead(AgentId(3), general, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let roles = roles_in(state, general);
            assert_eq!(roles, vec![(1, v3::Role::Mention), (3, v3::Role::Lead)]);
            let Some(toast) = state.toast() else {
                panic!("make lead offers an undo");
            };
            assert!(toast.text.contains("Lead in #General"));
        });
        state.update(cx, |state, cx| state.undo(cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                roles_in(state, general),
                vec![(1, v3::Role::Lead), (3, v3::Role::Mention)]
            );
            assert_eq!(state.toast(), None);
        });
    }

    #[gpui::test]
    fn leaving_a_topic_can_be_undone(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let general = v3::SurfaceId(1);
        state.update(cx, |state, cx| state.leave_topic(AgentId(3), general, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(roles_in(state, general), vec![(1, v3::Role::Lead)]);
            assert!(state.toast().is_some());
        });
        state.update(cx, |state, cx| state.undo(cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                roles_in(state, general),
                vec![(1, v3::Role::Lead), (3, v3::Role::Mention)]
            );
        });
    }

    #[gpui::test]
    fn a_rejected_model_is_reported_on_its_field(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.update(cx, |state, cx| {
            state.save_model(AgentId(3), "opus medium".into(), cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let Some(error) = state.field_error() else {
                panic!("the model is refused");
            };
            assert_eq!(error.field, crate::agent_settings::Field::Model);
            assert_eq!(
                state
                    .directory_agent(AgentId(3))
                    .map(|agent| agent.model.as_str()),
                Some("sonnet")
            );
        });
        state.update(cx, |state, cx| {
            state.save_model(AgentId(3), "opus[1m]:high".into(), cx);
            state.save_description(AgentId(3), "Pulls releases".into(), cx);
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.field_error(), None);
            assert_eq!(state.saving(), &crate::agent_settings::Saving::Saved);
            let Some(agent) = state.directory_agent(AgentId(3)) else {
                panic!("agent 3 is known");
            };
            assert_eq!(agent.model, "opus[1m]:high");
            assert_eq!(agent.description, "Pulls releases");
        });
    }

    fn roles_in(state: &AppState, surface: v3::SurfaceId) -> Vec<(i64, v3::Role)> {
        let mut roles = Vec::new();
        for candidate in &state.surfaces {
            if candidate.id != surface {
                continue;
            }
            for wiring in &candidate.agents {
                let v3::AgentId(id) = wiring.agent_id;
                roles.push((id, wiring.role));
            }
        }
        roles.sort_by_key(|(id, _role)| *id);
        roles
    }

    #[gpui::test]
    fn the_start_loads_me_and_every_avatar(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let people = state.people();
            assert_eq!(people.me.name, "You");
            assert!(people.picture(people.me.picture.as_ref()).is_some());
            let mut drawn = Vec::new();
            for agent in people.agents {
                drawn.push(people.picture(agent.picture.as_ref()).is_some());
            }
            assert_eq!(drawn, vec![true, false, false, false]);
        });
    }

    #[gpui::test]
    fn the_fresh_start_loads_the_directory_and_the_first_surface(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &Link::Live);
            assert_eq!(state.channels().len(), 3);
            assert_eq!(state.agents().len(), 4);
            assert_eq!(state.selected(), Some(ChannelId(1)));
            assert_eq!(state.messages().len(), 30);
        });
    }

    #[gpui::test]
    fn the_live_snapshot_marks_its_agent_busy(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.read_with(cx, |state, _cx| {
            let mut magnet = None;
            for agent in state.agents() {
                if agent.id == AgentId(3) {
                    magnet = Some(agent.status.clone());
                }
            }
            assert_eq!(magnet, Some(AgentStatus::Busy("in #Magnet Feed".into())));
        });
    }

    #[gpui::test]
    fn a_finished_run_frees_its_agent(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        state.update(cx, |state, cx| {
            state.send("Привет".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..3 {
            mock.step();
        }
        cx.run_until_parked();
        let busy = |state: &super::AppState| {
            let mut busy = false;
            for agent in state.agents() {
                if agent.id == AgentId(1) && agent.status != AgentStatus::Idle {
                    busy = true;
                }
            }
            busy
        };
        state.read_with(cx, |state, _cx| assert!(busy(state)));
        play(&mock, cx);
        state.read_with(cx, |state, _cx| assert!(!busy(state)));
    }

    #[gpui::test]
    fn selecting_an_unknown_channel_changes_nothing(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.update(cx, |state, cx| state.select(ChannelId(99), cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.selected(), Some(ChannelId(1)))
        });
    }

    #[gpui::test]
    fn selecting_returns_from_the_agents_view(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let home = channel_named(&state, cx, "Smart Home");
        state.update(cx, |state, cx| {
            state.activate_segment(Segment::Agents, cx);
            state.select(home, cx);
        });
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.view(), View::Conversation);
        });
    }

    #[gpui::test]
    fn the_segments_switch_the_view(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.update(cx, |state, cx| state.activate_segment(Segment::Agents, cx));
        state.read_with(cx, |state, _cx| assert_eq!(state.view(), View::Agents));
        state.update(cx, |state, cx| state.activate_segment(Segment::Channel, cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.view(), View::Conversation)
        });
    }

    #[gpui::test]
    fn a_blank_body_sends_nothing(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        state.update(cx, |state, cx| {
            state.send("   ".to_string(), cx).expect("ok")
        });
        state.read_with(cx, |state, _cx| assert_eq!(state.messages().len(), 30));
        assert_eq!(mock.pending(), 0);
    }

    fn posted_rows(mock: &MockTransport) -> Vec<v3::Message> {
        let client = v3::Client::mock(mock);
        futures::executor::block_on(client.messages(v3::SurfaceId(1), 200))
            .expect("page")
            .messages
    }

    const SHOT: &[u8] = include_bytes!("../../core/testdata/v3/media/avatar_agent.png");

    fn with_files(state: &AppState) -> &tuclaw_core::model::Message {
        let mut found = None;
        for message in state.messages() {
            if !message.attachments.is_empty() {
                found = Some(message);
            }
        }
        found.expect("a message with files arrived")
    }

    fn picked(name: &str, bytes: &[u8]) -> crate::files::Picked {
        crate::files::Picked {
            name: name.to_string(),
            bytes: bytes.to_vec(),
        }
    }

    fn send_files(
        state: &Entity<AppState>,
        cx: &mut TestAppContext,
        body: &str,
        files: Vec<crate::files::Picked>,
    ) {
        state.update(cx, |state, cx| {
            state
                .send_draft(
                    Draft {
                        body: body.to_string(),
                        addressed: None,
                        files,
                    },
                    cx,
                )
                .expect("sent")
        });
    }

    #[gpui::test]
    fn a_post_with_files_arrives_with_its_image_and_its_file(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        send_files(
            &state,
            cx,
            "",
            vec![picked("shot.png", SHOT), picked("notes.txt", b"first line")],
        );
        state.read_with(cx, |state, _cx| assert!(state.uploading()));
        cx.run_until_parked();
        play(&mock, cx);
        state.read_with(cx, |state, _cx| {
            assert!(!state.uploading());
            let user_post = with_files(state);
            assert_eq!(user_post.author, tuclaw_core::model::Author::User);
            assert_eq!(user_post.attachments.len(), 2);
            let image = &user_post.attachments[0];
            let tuclaw_core::model::AttachedKind::Image { width, height } = image.kind else {
                panic!("the png is an image, got {:?}", image.kind);
            };
            assert!(width.is_some() && height.is_some());
            assert_eq!(
                user_post.attachments[1].kind,
                tuclaw_core::model::AttachedKind::File
            );
            let Some(crate::pictures::Remote::Ready(shown)) = state.files().get(&image.id) else {
                panic!("the image was fetched and decoded");
            };
            assert!(shown.width > 0);
        });
    }

    #[gpui::test]
    fn a_refused_post_with_files_hands_the_draft_back(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let failures = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = failures.clone();
        let _subscription = cx.update(|cx| {
            cx.subscribe(&state, move |_state, event: &super::StateEvent, _cx| {
                if let super::StateEvent::FilesFailed(returned) = event {
                    seen.borrow_mut().push(returned.clone());
                }
            })
        });
        let huge = vec![0u8; crate::files::LIMIT + 1];
        send_files(&state, cx, "look", vec![picked("huge.bin", &huge)]);
        cx.run_until_parked();
        let failures = failures.borrow();
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].text, "look");
        assert_eq!(failures[0].files.len(), 1);
        assert!(
            failures[0].reason.contains("20971520"),
            "{}",
            failures[0].reason
        );
        state.read_with(cx, |state, _cx| assert!(!state.uploading()));
    }

    #[gpui::test]
    fn opening_a_file_saves_it_under_its_name(cx: &mut TestAppContext) {
        let directory = std::env::temp_dir().join(format!("tuclaw-open-{}", std::process::id()));
        let (mock, state) = loaded(cx);
        state.update(cx, |state, _cx| state.file_cache = Some(directory.clone()));
        send_files(&state, cx, "", vec![picked("notes.txt", b"first line")]);
        cx.run_until_parked();
        play(&mock, cx);
        let attached = state.read_with(cx, |state, _cx| with_files(state).attachments[0].clone());
        let tuclaw_core::model::FileId(raw) = attached.id;
        let saved = state.update(cx, |state, cx| state.save_file(attached, cx));
        cx.run_until_parked();
        let saved = cx
            .foreground_executor()
            .block_test(saved)
            .expect("the file is saved");
        assert_eq!(saved, directory.join(raw.to_string()).join("notes.txt"));
        assert_eq!(
            std::fs::read(&saved).expect("the file is on disk"),
            b"first line"
        );
        std::fs::remove_dir_all(&directory).ok();
    }

    fn send_in_general(
        mock: &MockTransport,
        state: &Entity<AppState>,
        cx: &mut TestAppContext,
        text: &str,
    ) -> v3::Message {
        let general = channel_named(state, cx, "General");
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state.send(text.to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        let mut found = None;
        for message in posted_rows(mock) {
            if message.text == text {
                found = Some(message);
            }
        }
        found.expect("the post reached the daemon")
    }

    #[gpui::test]
    fn only_a_picked_mention_addresses_an_agent(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let typed = send_in_general(&mock, &state, cx, "@Jarvis, what is on tonight?");
        assert_eq!(typed.addressed_agent_id, None);
        state.update(cx, |state, cx| {
            state
                .send_draft(
                    Draft {
                        body: "@magnet_feed any releases?".to_string(),
                        addressed: Some(AgentId(3)),
                        files: Vec::new(),
                    },
                    cx,
                )
                .expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        let mut picked = None;
        for message in posted_rows(&mock) {
            if message.text == "@magnet_feed any releases?" {
                picked = Some(message.addressed_agent_id);
            }
        }
        assert_eq!(picked, Some(Some(WireAgent(3))));
    }

    #[gpui::test]
    fn mention_candidates_are_the_wired_agents_matching_the_prefix(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let mut all = Vec::new();
            for mention in state.mention_candidates("") {
                all.push(mention.ident);
            }
            assert_eq!(all, vec!["tuclaw".to_string(), "magnet_feed".to_string()]);
            let mut by_name = Vec::new();
            for mention in state.mention_candidates("JAR") {
                by_name.push(mention.ident);
            }
            assert_eq!(by_name, vec!["tuclaw".to_string()]);
            assert!(state.mention_candidates("scout").is_empty());
        });
    }

    #[gpui::test]
    fn a_reply_carries_the_quoted_message_and_is_used_once(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        let quoted = state.read_with(cx, |state, _cx| {
            state.messages().first().expect("a message").id
        });
        state.update(cx, |state, cx| state.start_reply(quoted, cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.replying().map(|message| message.id), Some(quoted))
        });
        let reply = send_in_general(&mock, &state, cx, "About that one");
        let MessageId(raw) = quoted;
        assert_eq!(reply.reply_to_message_id, Some(v3::MessageId(raw)));
        state.read_with(cx, |state, _cx| assert!(state.replying().is_none()));
        let plain = send_in_general(&mock, &state, cx, "Something else");
        assert_eq!(plain.reply_to_message_id, None);
    }

    #[gpui::test]
    fn a_dropped_socket_reconnects_and_replays(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        state.update(cx, |state, cx| {
            state.send("Привет".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..4 {
            mock.step();
        }
        cx.run_until_parked();
        mock.disconnect_all();
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &Link::Reconnecting)
        });
        mock.play_all();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &Link::Live);
            assert_eq!(state.messages().len(), 32);
        });
    }

    const JOINED_RUN: &str = "17881a8d-b15d-49ab-b5c9-1d72611f4be7";

    fn wire(line: serde_json::Value) -> v3::Frame {
        v3::decode(&line.to_string()).expect("a frame")
    }

    fn wire_accepted(input: i64) -> v3::Frame {
        wire(serde_json::json!({
            "v": 1, "type": "input.accepted", "surface_id": 1,
            "payload": {"input_id": input, "surface_id": 1, "agent_id": 1}
        }))
    }

    fn wire_message(seq: i64, message: serde_json::Value) -> v3::Frame {
        wire(serde_json::json!({
            "v": 1, "seq": seq, "type": "message.created", "surface_id": 1,
            "payload": {"message": message}
        }))
    }

    fn wire_run(seq: i64, type_name: &str, payload: serde_json::Value) -> v3::Frame {
        wire(serde_json::json!({
            "v": 1, "seq": seq, "type": type_name, "surface_id": 1, "run_id": JOINED_RUN,
            "payload": payload
        }))
    }

    struct JoinedTurn {
        accepted_first: v3::Frame,
        asked_first: v3::Frame,
        accepted_second: v3::Frame,
        asked_second: v3::Frame,
        started: v3::Frame,
        claimed: v3::Frame,
        answered: v3::Frame,
        finished: v3::Frame,
    }

    fn joined_turn(mock: &MockTransport) -> JoinedTurn {
        let head = mock.head().0;
        let user = |id: i64, text: &str| {
            serde_json::json!({
                "id": id, "surface_id": 1, "kind": "user",
                "author": {"kind": "user", "agent_id": null},
                "text": text, "run_id": null, "origin": "user",
                "created_at": "2026-10-03T16:00:00Z"
            })
        };
        JoinedTurn {
            accepted_first: wire_accepted(5567),
            asked_first: wire_message(head + 1, user(14899, "Chanterelles?")),
            accepted_second: wire_accepted(5568),
            asked_second: wire_message(head + 2, user(14900, "okay?")),
            started: wire_run(
                head + 3,
                "run.started",
                serde_json::json!({"agent_id": 1, "input_ids": [5567], "origin": "user", "turn_kind": "user"}),
            ),
            claimed: wire_run(
                head + 4,
                "input.claimed",
                serde_json::json!({"input_id": 5568}),
            ),
            answered: wire_message(
                head + 5,
                serde_json::json!({
                    "id": 14901, "surface_id": 1, "kind": "answer",
                    "author": {"kind": "agent", "agent_id": 1},
                    "reply_to_message_id": 14899,
                    "text": "With cream.", "run_id": JOINED_RUN, "origin": "user",
                    "created_at": "2026-10-03T16:00:31Z"
                }),
            ),
            finished: wire_run(
                head + 6,
                "run.finished",
                serde_json::json!({"is_error": false, "terminal_reason": "success"}),
            ),
        }
    }

    fn live(state: &AppState) -> Vec<(Option<v3::RunId>, v3::RunState)> {
        let mut runs = Vec::new();
        for run in state.live_runs() {
            runs.push((run.id.clone(), run.state));
        }
        runs
    }

    fn joined() -> Option<v3::RunId> {
        Some(v3::RunId(JOINED_RUN.into()))
    }

    #[gpui::test]
    fn a_claimed_post_leaves_only_its_run_and_nothing_after_the_answer(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let turn = joined_turn(&mock);
        state.update(cx, |state, cx| {
            state.apply(turn.accepted_first, cx);
            state.apply(turn.asked_first, cx);
            state.apply(turn.accepted_second, cx);
            state.apply(turn.asked_second, cx);
            assert_eq!(
                live(state),
                vec![(None, v3::RunState::Queued), (None, v3::RunState::Queued)]
            );
            state.apply(turn.started, cx);
            state.apply(turn.claimed, cx);
            assert_eq!(live(state), vec![(joined(), v3::RunState::Running)]);
            state.apply(turn.answered, cx);
            state.apply(turn.finished, cx);
            assert_eq!(live(state), Vec::new());
        });
    }

    #[gpui::test]
    fn an_accept_after_its_claim_queues_nothing(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let turn = joined_turn(&mock);
        state.update(cx, |state, cx| {
            state.apply(turn.accepted_first, cx);
            state.apply(turn.asked_first, cx);
            state.apply(turn.asked_second, cx);
            state.apply(turn.started, cx);
            state.apply(turn.claimed, cx);
            state.apply(turn.accepted_second, cx);
            assert_eq!(live(state), vec![(joined(), v3::RunState::Running)]);
            state.apply(turn.answered, cx);
            state.apply(turn.finished, cx);
            assert_eq!(live(state), Vec::new());
        });
    }

    #[gpui::test]
    fn a_claim_replayed_after_a_reconnect_ends_the_queued_post(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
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
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                live(state),
                vec![(None, v3::RunState::Queued), (None, v3::RunState::Queued)]
            )
        });
        mock.disconnect_all();
        cx.run_until_parked();
        mock.play_all();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &Link::Live);
            assert_eq!(live(state), Vec::new());
            assert_eq!(state.messages().len(), 33);
        });
    }

    #[gpui::test]
    fn a_post_whose_run_ended_offline_leaves_no_queued_card(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        state.update(cx, |state, cx| {
            state.send("Chanterelles?".to_string(), cx).expect("queued")
        });
        cx.run_until_parked();
        mock.pump_control();
        for _ in 0..2 {
            mock.step();
        }
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(live(state), vec![(None, v3::RunState::Queued)])
        });
        mock.disconnect_all();
        cx.run_until_parked();
        mock.play_all();
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.link(), &Link::Live);
            assert_eq!(live(state), Vec::new());
        });
    }

    fn newest_message(state: &Entity<AppState>, cx: &mut TestAppContext) -> MessageId {
        state.read_with(cx, |state, _cx| {
            state.messages().last().expect("the page has messages").id
        })
    }

    fn chain_frame(seq: i64, chain: v3::Chain) -> v3::Frame {
        v3::Frame::ChainUpdated(v3::ChainUpdated {
            seq: v3::Seq(seq),
            chain: v3::Chain {
                seq: v3::Seq(seq),
                ..chain
            },
        })
    }

    fn closed(chain: v3::Chain) -> v3::Chain {
        v3::Chain {
            state: v3::ChainState::Closed,
            ..chain
        }
    }

    #[gpui::test]
    fn a_chain_stays_under_its_message_until_it_closes(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let anchor = newest_message(&state, cx);
        mock.update_chain(kitchen_chain(anchor));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let chain = state
                .chain_under(anchor)
                .expect("the line is under its message");
            assert_eq!(chain.key, crate::chain::ChainKey(429));
            assert_eq!(chain.steps.len(), 3);
            assert!(state.has_open_chain());
        });
        mock.update_chain(closed(kitchen_chain(anchor)));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.chain_under(anchor), None);
            assert!(!state.has_open_chain());
        });
    }

    #[gpui::test]
    fn an_older_copy_of_a_chain_changes_nothing(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let anchor = newest_message(&state, cx);
        let head = mock.head().0;
        let mut answered = kitchen_chain(anchor);
        answered.steps[2].state = v3::StepState::Done;
        answered.steps[2].outcome = Some(v3::StepOutcome::Answered);
        state.update(cx, |state, cx| {
            state.apply(chain_frame(head + 5, answered), cx);
            state.apply(chain_frame(head + 3, kitchen_chain(anchor)), cx);
            let chain = state.chain_under(anchor).expect("the newer copy stays");
            assert_eq!(chain.steps[2].state, crate::chain::StepState::Answered);
            state.apply(chain_frame(head + 4, closed(kitchen_chain(anchor))), cx);
            assert!(state.chain_under(anchor).is_some());
            state.apply(chain_frame(head + 6, closed(kitchen_chain(anchor))), cx);
            assert_eq!(state.chain_under(anchor), None);
            state.apply(chain_frame(head + 7, kitchen_chain(anchor)), cx);
            assert!(
                state.chain_under(anchor).is_some(),
                "a closed chain may open again"
            );
        });
    }

    #[gpui::test]
    fn the_newest_page_replaces_the_chains_of_its_channel(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let general = ChannelId(1);
        let home = channel_named(&state, cx, "Smart Home");
        let anchor = newest_message(&state, cx);
        let head = mock.head().0;
        state.update(cx, |state, cx| {
            state.apply(chain_frame(head + 1, kitchen_chain(anchor)), cx)
        });
        state.read_with(cx, |state, _cx| assert!(state.has_open_chain()));
        state.update(cx, |state, cx| state.select(home, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert!(
                !state.has_open_chain(),
                "a chain of another channel is not drawn here"
            )
        });
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.chain_under(anchor),
                None,
                "the page does not hold the chain, so it is gone"
            )
        });
        mock.update_chain(kitchen_chain(anchor));
        state.update(cx, |state, cx| state.select(home, cx));
        state.update(cx, |state, cx| state.select(general, cx));
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert!(state.chain_under(anchor).is_some())
        });
    }

    #[gpui::test]
    fn an_archived_agent_is_not_offered_or_counted(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, _cx| {
            for agent in &mut state.directory {
                if agent.id == WireAgent(3) {
                    agent.archived_at = Some(time::macros::datetime!(2026-12-03 12:00 UTC));
                }
            }
            state.refresh_agents();
        });
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.wired_agents(general), 1);
            let mut offered = Vec::new();
            for mention in state.mention_candidates("") {
                offered.push(mention.ident);
            }
            assert!(!offered.contains(&"magnet_feed".to_string()), "{offered:?}");
            let mut kept = false;
            for agent in state.agents() {
                if agent.id == AgentId(3) {
                    kept = agent.status == AgentStatus::Archived;
                }
            }
            assert!(kept, "kept for the history, marked archived");
        });
    }

    #[gpui::test]
    fn a_gap_refetches_the_directory(cx: &mut TestAppContext) {
        let (mock, state) = mocked(
            cx,
            Scenario {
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
            assert_eq!(state.link(), &Link::Live);
            assert_eq!(state.channels().len(), 3);
            assert_eq!(state.messages().len(), 30);
        });
    }

    #[gpui::test]
    fn the_sidebar_starts_shown_and_toggles(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.sidebar(), SidebarVisibility::Shown)
        });
        state.update(cx, |state, cx| state.toggle_sidebar(cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.sidebar(), SidebarVisibility::Hidden)
        });
    }

    fn on_magnet_feed(
        cx: &mut TestAppContext,
    ) -> (MockTransport, Entity<AppState>, FakeSpeaker, MessageId) {
        let (mock, state, speaker) = speaking(cx, Scenario::default());
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let spoken = state.read_with(cx, |state, _cx| {
            let mut spoken = None;
            for message in state.messages() {
                if message.voice.is_some() {
                    spoken = Some(message.id);
                }
            }
            spoken.expect("the mock world carries a voice message on Magnet Feed")
        });
        (mock, state, speaker, spoken)
    }

    fn player(state: &Entity<AppState>, cx: &mut TestAppContext, message: MessageId) -> Player {
        state.read_with(cx, |state, _cx| state.player(message))
    }

    #[gpui::test]
    fn a_voice_message_plays_its_recording_and_stops_on_a_second_press(cx: &mut TestAppContext) {
        let (_mock, state, speaker, spoken) = on_magnet_feed(cx);
        assert_eq!(player(&state, cx, spoken), Player::Stopped);
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        assert_eq!(player(&state, cx, spoken), Player::Loading);
        cx.run_until_parked();
        let Player::Playing { position, total } = player(&state, cx, spoken) else {
            panic!("the decoded recording plays");
        };
        assert_eq!(position, Duration::ZERO);
        assert!((total.as_secs_f64() - 3.0).abs() < 0.05, "{total:?}");
        assert_eq!(speaker.0.borrow().started.len(), 1);
        speaker.0.borrow_mut().position = Duration::from_secs(1);
        cx.executor().advance_clock(TICK);
        cx.run_until_parked();
        let Player::Playing { position, total: _ } = player(&state, cx, spoken) else {
            panic!("still playing");
        };
        assert_eq!(position, Duration::from_secs(1));
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        assert_eq!(player(&state, cx, spoken), Player::Stopped);
        assert!(!speaker.0.borrow().playing);
    }

    #[gpui::test]
    fn a_finished_recording_returns_to_stopped(cx: &mut TestAppContext) {
        let (_mock, state, speaker, spoken) = on_magnet_feed(cx);
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        cx.run_until_parked();
        speaker.0.borrow_mut().playing = false;
        cx.executor().advance_clock(TICK);
        cx.run_until_parked();
        assert_eq!(player(&state, cx, spoken), Player::Stopped);
    }

    #[gpui::test]
    fn a_failed_fetch_or_a_missing_output_shows_why(cx: &mut TestAppContext) {
        let (mock, state, speaker, spoken) = on_magnet_feed(cx);
        mock.fail_next_call();
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        cx.run_until_parked();
        let Player::Failed(_) = player(&state, cx, spoken) else {
            panic!("an unavailable daemon fails the playback");
        };
        speaker.0.borrow_mut().refuse = Some("no audio output".into());
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        cx.run_until_parked();
        assert_eq!(
            player(&state, cx, spoken),
            Player::Failed("no audio output".into())
        );
        speaker.0.borrow_mut().refuse = None;
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        cx.run_until_parked();
        let Player::Playing {
            position: _,
            total: _,
        } = player(&state, cx, spoken)
        else {
            panic!("a retry after a failure plays");
        };
    }

    #[gpui::test]
    fn switching_channels_stops_the_recording(cx: &mut TestAppContext) {
        let (_mock, state, speaker, spoken) = on_magnet_feed(cx);
        state.update(cx, |state, cx| state.toggle_voice(spoken, cx));
        cx.run_until_parked();
        assert!(speaker.0.borrow().playing);
        let general = channel_named(&state, cx, "General");
        state.update(cx, |state, cx| state.select(general, cx));
        assert!(!speaker.0.borrow().playing);
        assert_eq!(player(&state, cx, spoken), Player::Stopped);
    }

    #[gpui::test]
    fn a_message_without_a_recording_plays_nothing(cx: &mut TestAppContext) {
        let (_mock, state, speaker) = speaking(cx, Scenario::default());
        let silent = state.read_with(cx, |state, _cx| state.messages()[0].id);
        state.update(cx, |state, cx| state.toggle_voice(silent, cx));
        cx.run_until_parked();
        assert_eq!(player(&state, cx, silent), Player::Stopped);
        assert!(speaker.0.borrow().started.is_empty());
    }

    fn voice_recording(
        state: &Entity<AppState>,
        cx: &mut TestAppContext,
    ) -> tuclaw_core::model::RecordingId {
        state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Some(voice) = &message.voice {
                    found = Some(voice.recording);
                }
            }
            found.expect("a voice message is loaded")
        })
    }

    #[gpui::test]
    fn a_loaded_voice_message_gets_its_measured_waveform(cx: &mut TestAppContext) {
        let (_mock, state, _speaker, _spoken) = on_magnet_feed(cx);
        let recording = voice_recording(&state, cx);
        let waveform = state.read_with(cx, |state, _cx| state.waveform(recording));
        let Some(crate::audio::Waveform {
            peaks: crate::audio::Peaks(levels),
            duration,
        }) = waveform
        else {
            panic!("the waveform is computed from the fetched recording");
        };
        assert!(
            (duration.as_secs_f64() - 3.0).abs() < 0.05,
            "the duration is measured from the decoded recording: {duration:?}"
        );
        let mut loudest = 0;
        for level in levels {
            loudest = loudest.max(level);
        }
        assert!(loudest > 25, "the tone is audible in the peaks: {levels:?}");
    }

    #[gpui::test]
    fn a_cached_waveform_is_read_instead_of_fetched(cx: &mut TestAppContext) {
        let directory =
            std::env::temp_dir().join(format!("tuclaw-state-peaks-{}", std::process::id()));
        std::fs::remove_dir_all(&directory).ok();
        let cache = crate::audio::PeakCache::new(directory.clone());
        let (_mock, state, _speaker) =
            crate::testing::speaking_with(cx, Scenario::default(), Some(cache.clone()));
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let recording = voice_recording(&state, cx);
        let tuclaw_core::model::RecordingId(raw) = recording;
        let stored = cache
            .read(raw)
            .expect("the computed waveform is cached on disk");
        let mut levels = [7u8; crate::audio::PEAKS];
        levels[0] = 200;
        let planted = crate::audio::Waveform {
            peaks: crate::audio::Peaks(levels),
            duration: std::time::Duration::from_secs(42),
        };
        cache
            .write(raw, &planted)
            .expect("the cache is overwritten");
        assert_ne!(stored, planted);
        let (_mock, again, _speaker) =
            crate::testing::speaking_with(cx, Scenario::default(), Some(cache));
        let magnet = channel_named(&again, cx, "Magnet Feed");
        again.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let waveform = again.read_with(cx, |state, _cx| state.waveform(recording));
        assert_eq!(waveform, Some(planted));
        std::fs::remove_dir_all(directory).ok();
    }

    fn ids(state: &Entity<AppState>, cx: &mut TestAppContext) -> (usize, i64) {
        state.read_with(cx, |state, _cx| {
            let tuclaw_core::model::MessageId(first) = state.messages()[0].id;
            (state.messages().len(), first)
        })
    }

    #[gpui::test]
    fn older_pages_load_until_the_history_is_complete(cx: &mut TestAppContext) {
        let (_mock, state) = crate::testing::seeded(cx, crate::testing::long_world(120));
        assert_eq!(ids(&state, cx), (50, 71));
        assert_eq!(
            state.read_with(cx, |state, _cx| state.history()),
            super::History::More
        );
        state.update(cx, |state, cx| state.load_older(cx));
        assert_eq!(
            state.read_with(cx, |state, _cx| state.history()),
            super::History::Loading
        );
        cx.run_until_parked();
        assert_eq!(ids(&state, cx), (100, 21));
        state.update(cx, |state, cx| state.load_older(cx));
        cx.run_until_parked();
        assert_eq!(ids(&state, cx), (120, 1));
        assert_eq!(
            state.read_with(cx, |state, _cx| state.history()),
            super::History::Complete
        );
        state.update(cx, |state, cx| state.load_older(cx));
        cx.run_until_parked();
        assert_eq!(ids(&state, cx), (120, 1));
    }

    fn run_world() -> tuclaw_core::v3::Seed {
        let mut world = crate::testing::long_world(0);
        let ok: tuclaw_core::v3::RunDetail =
            serde_json::from_str(include_str!("../../core/testdata/v3/run.json")).expect("run");
        let mut failed = ok.clone();
        failed.run.id = tuclaw_core::v3::RunId("failed-run".into());
        failed.run.status = tuclaw_core::v3::RunStatus::Error;
        let answer = |id: i64, run: &str, status: &str| {
            serde_json::from_value(serde_json::json!({
                "id": id, "surface_id": 1, "kind": "answer",
                "author": {"kind": "agent", "agent_id": 1},
                "text": "Готово.", "run_id": run, "created_at": "2026-10-03T15:26:13Z",
                "run_summary": {"status": status, "step_count": 2, "tool_count": 1, "duration_ms": 13029}
            }))
            .expect("message")
        };
        world.messages = vec![
            answer(1, "6763eb02-7f3e-4c4d-9b1a-2f0c5d8e9a11", "ok"),
            answer(2, "failed-run", "error"),
        ];
        world.runs = vec![ok, failed];
        world
    }

    #[gpui::test]
    fn a_run_log_loads_when_opened_and_a_failed_one_is_open_at_once(cx: &mut TestAppContext) {
        use crate::runlog::{Disclosure, RunLog};
        let (_mock, state) = crate::testing::seeded(cx, run_world());
        let ok = "6763eb02-7f3e-4c4d-9b1a-2f0c5d8e9a11";
        state.read_with(cx, |state, _cx| {
            assert!(state.run_log(ok).is_none(), "nothing loads until opened");
            let Some(RunLog::Loaded(_)) = state.run_log("failed-run") else {
                panic!("a failed run's log loads with the page");
            };
            assert!(state.is_open(Disclosure::Log(MessageId(2)), true));
            assert!(!state.is_open(Disclosure::Log(MessageId(1)), false));
        });
        state.update(cx, |state, cx| {
            state.toggle(Disclosure::Log(MessageId(1)), cx)
        });
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.run_log(ok), Some(&RunLog::Loading));
            assert!(state.is_open(Disclosure::Log(MessageId(1)), false));
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let Some(RunLog::Loaded(detail)) = state.run_log(ok) else {
                panic!("the opened log loads");
            };
            assert_eq!(detail.steps.len(), 2);
        });
        state.update(cx, |state, cx| {
            state.toggle(Disclosure::Log(MessageId(2)), cx)
        });
        state.read_with(cx, |state, _cx| {
            assert!(!state.is_open(Disclosure::Log(MessageId(2)), true));
        });
    }

    #[gpui::test]
    fn a_post_during_a_run_keeps_the_live_run(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let run = state.read_with(cx, |state, _cx| {
            let live = state.live_runs();
            let run = live.first().expect("Magnet Feed has a live run");
            run.id.clone().expect("the live run has an id")
        });
        let tuclaw_core::v3::RunId(raw) = run.clone();
        let created = |id: i64, kind: &str| {
            let frame = serde_json::json!({
                "v": 1, "seq": 900 + id, "type": "message.created", "surface_id": 2, "run_id": raw,
                "at": "2026-10-04T11:15:00Z",
                "payload": {"message": {
                    "id": id, "surface_id": 2, "kind": kind,
                    "author": {"kind": "agent", "agent_id": 3},
                    "text": "Читаю вопросы, это займёт несколько минут.", "run_id": raw,
                    "created_at": "2026-10-04T11:15:00Z"
                }}
            });
            tuclaw_core::v3::decode(&frame.to_string()).expect("a frame")
        };
        state.update(cx, |state, cx| state.apply(created(9298, "post"), cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.live_runs().len(),
                1,
                "a send_message post leaves the run live"
            );
            assert!(
                state
                    .messages()
                    .iter()
                    .any(|message| message.id == MessageId(9298))
            );
        });
        state.update(cx, |state, cx| state.apply(created(9299, "a2a"), cx));
        state.read_with(cx, |state, _cx| assert_eq!(state.live_runs().len(), 1));
        state.update(cx, |state, cx| state.apply(created(9300, "answer"), cx));
        state.read_with(cx, |state, _cx| {
            assert!(
                state.live_runs().is_empty(),
                "the answer replaces the live run"
            );
        });
    }

    #[gpui::test]
    fn a_run_that_finishes_without_an_answer_closes_its_card(cx: &mut TestAppContext) {
        let (_mock, state) = loaded(cx);
        let magnet = channel_named(&state, cx, "Magnet Feed");
        state.update(cx, |state, cx| state.select(magnet, cx));
        cx.run_until_parked();
        let tuclaw_core::v3::RunId(raw) = state.read_with(cx, |state, _cx| {
            let live = state.live_runs();
            live.first()
                .and_then(|run| run.id.clone())
                .expect("Magnet Feed has a live run")
        });
        let frame = serde_json::json!({
            "v": 1, "seq": 1000000, "type": "run.finished", "surface_id": 2, "run_id": raw,
            "at": "2026-10-04T11:25:00Z",
            "payload": {"is_error": false, "terminal_reason": "success"}
        });
        let frame = tuclaw_core::v3::decode(&frame.to_string()).expect("a frame");
        state.update(cx, |state, cx| state.apply(frame, cx));
        state.read_with(cx, |state, _cx| {
            assert!(
                state.live_runs().is_empty(),
                "a silent finish leaves nothing to show"
            );
        });
    }

    #[gpui::test]
    fn the_inspector_opens_on_a_run_filters_and_closes(cx: &mut TestAppContext) {
        use crate::runlog::{Disclosure, RunLog};
        let (_mock, state) = crate::testing::seeded(cx, run_world());
        state.update(cx, |state, cx| {
            state.toggle(Disclosure::Inspect(MessageId(1)), cx)
        });
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.inspector(),
                Some(super::Inspector {
                    message: MessageId(1),
                    filter: super::Filter::All
                })
            );
            let Some(RunLog::Loaded(_)) = state.run_log("6763eb02-7f3e-4c4d-9b1a-2f0c5d8e9a11")
            else {
                panic!("opening the inspector loads the run");
            };
        });
        state.update(cx, |state, cx| state.set_filter(super::Filter::Errors, cx));
        state.read_with(cx, |state, _cx| {
            assert_eq!(
                state.inspector().map(|inspector| inspector.filter),
                Some(super::Filter::Errors)
            );
        });
        state.update(cx, |state, cx| state.close_inspector(cx));
        state.read_with(cx, |state, _cx| assert_eq!(state.inspector(), None));
    }
}
