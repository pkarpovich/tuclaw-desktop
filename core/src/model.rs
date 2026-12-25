use std::time::Duration;

use time::OffsetDateTime;

/// Identifies a channel.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::ChannelId;
///
/// let ChannelId(raw) = ChannelId(7);
/// assert_eq!(raw, 7);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ChannelId(pub i64);

/// Identifies a message.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::MessageId;
///
/// let MessageId(raw) = MessageId(42);
/// assert_eq!(raw, 42);
/// assert!(MessageId(41) < MessageId(42));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MessageId(pub i64);

/// Identifies an agent.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::AgentId;
///
/// let AgentId(raw) = AgentId(3);
/// assert_eq!(raw, 3);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AgentId(pub i64);

/// Distinguishes a named channel from a direct conversation with one agent.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::{AgentId, ChannelKind};
///
/// let kind = ChannelKind::Direct(AgentId(1));
/// assert_ne!(kind, ChannelKind::Channel);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelKind {
    /// A named channel that any agent may post in.
    Channel,
    /// A direct conversation with the given agent.
    Direct(AgentId),
}

/// Names who wrote a message.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::{AgentId, Author};
///
/// let author = Author::Agent(AgentId(2));
/// assert_ne!(author, Author::User);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Author {
    /// The person using the app.
    User,
    /// The agent with the given identifier.
    Agent(AgentId),
    /// The daemon itself, e.g. a notice that a run failed.
    System,
}

/// Reports whether an agent is working, and on what.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::AgentStatus;
///
/// let status = AgentStatus::Busy("syncing feeds".to_string());
/// assert_ne!(status, AgentStatus::Idle);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentStatus {
    /// The agent has nothing in flight.
    Idle,
    /// The agent is working on the described task.
    Busy(String),
    /// The agent is archived: it receives nothing until it is unarchived.
    Archived,
}

/// An agent the workspace can talk to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Agent {
    /// The agent's identifier.
    pub id: AgentId,
    /// The display name, as shown in the sidebar and on message rows.
    pub name: String,
    /// The two letters drawn in the agent's chip.
    pub initials: String,
    /// The one-line description of what the agent does.
    pub role: String,
    /// Whether the agent is idle or busy.
    pub status: AgentStatus,
    /// The position of the agent in the rendered order, ascending.
    pub sort_index: i64,
    /// Its avatar, when it has one; otherwise its initials are drawn.
    pub picture: Option<Picture>,
}

/// Where an avatar picture is fetched from; a changed picture has a new address.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::Picture;
///
/// let Picture(url) = Picture("/api/v3/agents/7/avatar?v=ab12".into());
/// assert!(url.ends_with("v=ab12"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Picture(pub String);

/// A conversation in the sidebar, either a channel or a direct message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Channel {
    /// The channel's identifier.
    pub id: ChannelId,
    /// The display name, without a leading `#`.
    pub name: String,
    /// The sidebar section the channel belongs to, or [`None`] when ungrouped.
    pub group: Option<String>,
    /// Whether the channel is a named channel or a direct conversation.
    pub kind: ChannelKind,
    /// How many messages the user has not read.
    pub unread: usize,
    /// How many of them answer the user.
    pub replies: usize,
    /// Whether the user marked it unread to come back to it.
    pub marked: bool,
    /// Whether the user muted it: its activity is silent and only replies count.
    pub muted: bool,
    /// The position of the channel in the rendered order, ascending.
    pub sort_index: i64,
}

/// One message in a conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// The message's identifier.
    pub id: MessageId,
    /// Who wrote the message.
    pub author: Author,
    /// The body, as the sequence of spans it renders to.
    pub body: Vec<Span>,
    /// When the message was sent.
    pub sent_at: OffsetDateTime,
    /// The original recording, when the message was spoken.
    pub voice: Option<Voice>,
    /// The images and files sent with it.
    pub attachments: Vec<Attached>,
    /// The run that produced the message, when it came from one.
    pub run: Option<RunRef>,
    /// How much the message asks of the user when it is new.
    pub weight: Weight,
    /// The user's message this one answers.
    pub reply_to: Option<MessageId>,
    /// The one-tap replies the agent offered with this answer.
    pub suggestions: Option<Suggestions>,
}

/// The one-tap replies an agent offered with its answer.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::{Choice, Suggestions};
///
/// let suggestions = Suggestions {
///     options: vec!["Do it".into(), "Skip".into()],
///     choice: Choice::Open,
/// };
/// assert_eq!(suggestions.choice, Choice::Open);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestions {
    /// One to three options, in the agent's order.
    pub options: Vec<String>,
    /// Where the user's answer stands.
    pub choice: Choice,
}

/// Where the user's answer to suggested replies stands.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::Choice;
///
/// assert_ne!(Choice::Chosen("Skip".into()), Choice::Closed);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Nothing was written after the answer yet; the options can be tapped.
    Open,
    /// The user picked this option.
    Chosen(String),
    /// The user wrote something else.
    Closed,
}

/// How much a new message asks of the user.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::Weight;
///
/// assert_ne!(Weight::Reply, Weight::Activity);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    /// The user wrote it.
    Mine,
    /// An agent answered something the user asked.
    Reply,
    /// Anything else: automation posts, notices, agents talking to each other.
    Activity,
}

/// How a run ended.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::RunOutcome;
///
/// assert_ne!(RunOutcome::Ok, RunOutcome::Error);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// It is still going.
    Running,
    /// It finished with an answer.
    Ok,
    /// It failed.
    Error,
    /// It was stopped.
    Interrupted,
    /// A status this build does not know.
    Unknown,
}

/// The run behind a message, as its summary describes it.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use tuclaw_core::model::{RunOutcome, RunRef};
///
/// let run = RunRef {
///     id: "6763eb02".to_string(),
///     outcome: RunOutcome::Ok,
///     steps: 6,
///     tools: 1,
///     duration: Duration::from_millis(13_029),
/// };
/// assert_eq!(run.tools, 1);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRef {
    /// The run's identifier.
    pub id: String,
    /// How it ended.
    pub outcome: RunOutcome,
    /// How many steps it took.
    pub steps: u32,
    /// How many of those were tool calls.
    pub tools: u32,
    /// How long it ran.
    pub duration: Duration,
}

/// Identifies a recording the daemon keeps.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::RecordingId;
///
/// let RecordingId(raw) = RecordingId(7);
/// assert_eq!(raw, 7);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RecordingId(pub i64);

/// The original recording of a spoken message.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use tuclaw_core::model::{RecordingId, Voice};
///
/// let voice = Voice {
///     recording: RecordingId(1),
///     mime: "audio/ogg".to_string(),
///     duration: Some(Duration::from_millis(3006)),
/// };
/// assert_eq!(voice.duration, Some(Duration::from_millis(3006)));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Voice {
    /// The recording to fetch.
    pub recording: RecordingId,
    /// Its media type, e.g. `audio/ogg` or `audio/mp4`.
    pub mime: String,
    /// Its length, when the daemon knows it.
    pub duration: Option<Duration>,
}

/// Identifies an image or a file the daemon keeps.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::FileId;
///
/// let FileId(raw) = FileId(2114);
/// assert_eq!(raw, 2114);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FileId(pub i64);

/// An image or a file sent with a message; a voice recording is [`Message::voice`].
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::{Attached, AttachedKind, FileId};
///
/// let shot = Attached {
///     id: FileId(2114),
///     kind: AttachedKind::Image { width: Some(2880), height: Some(1800) },
///     name: Some("Screenshot.png".to_string()),
///     mime: "image/png".to_string(),
///     size: 482_113,
/// };
/// assert_eq!(shot.name.as_deref(), Some("Screenshot.png"));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    /// The attachment to fetch.
    pub id: FileId,
    /// Whether it is drawn as a picture or as a file.
    pub kind: AttachedKind,
    /// The file name it was sent with.
    pub name: Option<String>,
    /// Its media type.
    pub mime: String,
    /// Its size in bytes.
    pub size: u64,
}

/// How an attachment is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachedKind {
    /// A picture, with its size in pixels when the daemon read it.
    Image {
        /// The width in pixels.
        width: Option<u32>,
        /// The height in pixels.
        height: Option<u32>,
    },
    /// Any other file.
    File,
}

/// One run of a message body: plain text, an agent mention, or inline code.
///
/// # Examples
///
/// ```
/// use tuclaw_core::model::Span;
///
/// let body = vec![
///     Span::Text("ask ".to_string()),
///     Span::Mention("allspeak".to_string()),
/// ];
/// assert_eq!(body.len(), 2);
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Span {
    /// Plain text, rendered word by word.
    Text(String),
    /// An agent mention, rendered as a chip.
    Mention(String),
    /// Inline code, rendered as a chip.
    Code(String),
}
