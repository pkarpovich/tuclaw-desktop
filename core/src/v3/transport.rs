use std::fmt;
use std::time::Duration;

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender};
use futures::future::BoxFuture;
use serde_json::Value;

use super::dto::{
    AudioKind, ClientMessageId, ErrorBody, ErrorDetail, FilePart, ImageKind, Seq, SurfaceId,
};
use super::frames::{ClientFrame, Frame};

/// An `https://` URL outside the daemon, the only kind of picture a message may link.
///
/// # Examples
///
/// ```
/// use tuclaw_core::v3::PublicUrl;
///
/// assert!(PublicUrl::parse("https://s3-hub.example/media/a.jpg").is_some());
/// assert!(PublicUrl::parse("http://s3-hub.example/media/a.jpg").is_none());
/// assert!(PublicUrl::parse("file:///etc/passwd").is_none());
/// assert!(PublicUrl::parse("https://").is_none());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PublicUrl(String);

impl PublicUrl {
    /// Accepts an `https://` URL with a host and no whitespace, and nothing else.
    pub fn parse(url: &str) -> Option<PublicUrl> {
        let rest = url.strip_prefix("https://")?;
        let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if host.is_empty() {
            return None;
        }
        for character in url.chars() {
            if character.is_whitespace() || character.is_control() {
                return None;
            }
        }
        Some(PublicUrl(url.to_string()))
    }

    /// Returns the URL as written.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Why a call to the daemon failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApiError {
    /// The token is missing or wrong (`401`).
    Unauthorized,
    /// The surface, run or route does not exist (`404`).
    NotFound,
    /// The daemon rejected the request (`400`), with its explanation.
    Invalid(String),
    /// The request conflicts with the current state (`409`), e.g. interrupting a finished run,
    /// with the daemon's explanation.
    Conflict(String),
    /// The daemon cannot serve the request right now (`503`).
    Unavailable,
    /// The daemon refused with an error code this client does not model, e.g. `too_large`.
    Refused {
        /// The envelope's `code`.
        code: String,
        /// The envelope's `message`, meant for a person.
        message: String,
    },
    /// The request did not complete: connection, timeout, or an unexpected answer.
    Transport(String),
    /// The answer does not match the contract.
    Decode(String),
}

impl ApiError {
    /// Maps a non-2xx status and its body, the contract's error envelope when it is one.
    ///
    /// # Examples
    ///
    /// ```
    /// use tuclaw_core::v3::ApiError;
    ///
    /// let body = br#"{"error": {"code": "conflict", "message": "run is not live"}}"#;
    /// assert_eq!(
    ///     ApiError::from_status(409, body),
    ///     ApiError::Conflict("run is not live".into())
    /// );
    /// assert_eq!(ApiError::from_status(401, b""), ApiError::Unauthorized);
    /// ```
    pub fn from_status(status: u16, body: &[u8]) -> ApiError {
        let Ok(ErrorBody {
            error: ErrorDetail { code, message },
        }) = serde_json::from_slice::<ErrorBody>(body)
        else {
            if status == 401 {
                return ApiError::Unauthorized;
            }
            return ApiError::Transport(format!("HTTP {status}"));
        };
        match code.as_str() {
            "unauthorized" => ApiError::Unauthorized,
            "not_found" => ApiError::NotFound,
            "invalid_request" => ApiError::Invalid(message),
            "conflict" => ApiError::Conflict(message),
            "unavailable" => ApiError::Unavailable,
            _ => ApiError::Refused { code, message },
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApiError::Unauthorized => write!(f, "the daemon rejected the token"),
            ApiError::NotFound => write!(f, "not found"),
            ApiError::Invalid(message) => write!(f, "invalid request: {message}"),
            ApiError::Conflict(message) => write!(f, "conflict: {message}"),
            ApiError::Unavailable => write!(f, "the daemon is unavailable"),
            ApiError::Refused { code: _, message } => write!(f, "{message}"),
            ApiError::Transport(reason) => write!(f, "transport: {reason}"),
            ApiError::Decode(reason) => write!(f, "decode: {reason}"),
        }
    }
}

impl std::error::Error for ApiError {}

/// One open event socket.
///
/// Frames arrive on `frames` in order; `frames` ends when the socket closes for any reason, which
/// is how a caller learns to reconnect. Dropping the connection (or `control`) closes the socket.
#[derive(Debug)]
pub struct Connection {
    /// The decoded server frames.
    pub frames: UnboundedReceiver<Frame>,
    /// The frames to send to the server.
    pub control: UnboundedSender<ClientFrame>,
}

impl Connection {
    /// Tells the server which surfaces the client shows.
    ///
    /// # Errors
    ///
    /// Returns [`ApiError::Transport`] when the socket is already closed.
    pub fn focus(&self, surface_ids: Vec<SurfaceId>) -> Result<(), ApiError> {
        let sent = self
            .control
            .unbounded_send(ClientFrame::Focus { surface_ids });
        let Ok(()) = sent else {
            return Err(ApiError::Transport("the event socket is closed".into()));
        };
        Ok(())
    }
}

/// A write other than `POST`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    /// Creates something.
    Post,
    /// Replaces a resource.
    Put,
    /// Edits a resource in place.
    Patch,
    /// Removes a resource.
    Delete,
}

/// The body of a [`Request`].
#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    /// No body.
    Empty,
    /// A JSON document.
    Json(Value),
    /// Raw image bytes, sent with their MIME type.
    Image {
        /// The image's format.
        kind: ImageKind,
        /// The encoded image.
        bytes: Vec<u8>,
    },
    /// A post with files (v3.19): a `message` part holding the JSON post and one `file` part each.
    Files {
        /// The JSON body of the plain post.
        message: Value,
        /// The files, 1 to 10.
        files: Vec<FilePart>,
    },
    /// A raw voice recording, sent with its MIME type and idempotency key.
    Voice {
        /// The recording's container.
        kind: AudioKind,
        /// The encoded recording.
        bytes: Vec<u8>,
        /// The idempotency key, sent as `X-Client-Message-Id`.
        client_message_id: ClientMessageId,
    },
}

/// A `PUT`, `PATCH` or `DELETE` to `/api/v3{path}`.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    /// The method.
    pub method: Method,
    /// The path under `/api/v3`.
    pub path: String,
    /// What to send.
    pub body: Body,
}

/// The seam between the typed client and the daemon: calls, each an executor-agnostic
/// future that needs no runtime in the caller.
pub trait Transport: Send + Sync {
    /// Sends `GET /api/v3{path}` and returns the JSON body (`Null` for an empty one).
    fn get(&self, path: &str) -> BoxFuture<'static, Result<Value, ApiError>>;

    /// Sends `POST /api/v3{path}` with an optional JSON body and returns the JSON answer.
    fn post(&self, path: &str, body: Option<Value>) -> BoxFuture<'static, Result<Value, ApiError>>;

    /// Sends a `PUT`, `PATCH` or `DELETE` and returns the JSON answer (`Null` for an empty one).
    fn send(&self, request: Request) -> BoxFuture<'static, Result<Value, ApiError>>;

    /// Sends `GET /api/v3{path}` and returns the raw body, for media.
    fn fetch(&self, path: &str) -> BoxFuture<'static, Result<Vec<u8>, ApiError>>;

    /// Fetches a public picture an agent linked, without the daemon's token.
    fn fetch_public(&self, url: &PublicUrl) -> BoxFuture<'static, Result<Vec<u8>, ApiError>>;

    /// Opens the event socket, replaying after `since` when given.
    fn connect(&self, since: Option<Seq>) -> BoxFuture<'static, Result<Connection, ApiError>>;
}

const INITIAL_DELAY: Duration = Duration::from_millis(500);
const MAX_DELAY: Duration = Duration::from_secs(30);

/// The reconnect policy: 500 ms doubling to a 30 s cap, plus jitter.
///
/// # Examples
///
/// ```
/// use std::time::Duration;
/// use tuclaw_core::v3::Backoff;
///
/// let mut backoff = Backoff::default();
/// assert_eq!(backoff.next_delay(0.0), Duration::from_millis(500));
/// assert_eq!(backoff.next_delay(0.5), Duration::from_millis(1500));
/// backoff.reset();
/// assert_eq!(backoff.next_delay(0.0), Duration::from_millis(500));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backoff {
    next: Duration,
}

impl Default for Backoff {
    fn default() -> Self {
        Backoff {
            next: INITIAL_DELAY,
        }
    }
}

impl Backoff {
    /// Returns the delay before the next attempt and doubles the following one.
    ///
    /// `jitter` is a fraction in `[0, 1)` (random in the app, fixed in tests); the delay grows by
    /// that fraction of itself. Values outside the range are clamped.
    pub fn next_delay(&mut self, jitter: f64) -> Duration {
        let delay = self.next;
        self.next = (delay * 2).min(MAX_DELAY);
        delay + delay.mul_f64(jitter.clamp(0.0, 1.0))
    }

    /// Starts over from the initial delay, after a successful connection.
    pub fn reset(&mut self) {
        self.next = INITIAL_DELAY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_envelopes_map_to_their_codes() {
        let cases = [
            (401, "unauthorized", ApiError::Unauthorized),
            (404, "not_found", ApiError::NotFound),
            (400, "invalid_request", ApiError::Invalid("bad".into())),
            (409, "conflict", ApiError::Conflict("bad".into())),
            (503, "unavailable", ApiError::Unavailable),
            (
                418,
                "teapot",
                ApiError::Refused {
                    code: "teapot".into(),
                    message: "bad".into(),
                },
            ),
        ];
        for (status, code, expected) in cases {
            let body = format!(r#"{{"error": {{"code": "{code}", "message": "bad"}}}}"#);
            assert_eq!(
                ApiError::from_status(status, body.as_bytes()),
                expected,
                "{code}"
            );
        }
    }

    #[test]
    fn bodies_that_are_not_envelopes_map_by_status() {
        assert_eq!(ApiError::from_status(401, b"nope"), ApiError::Unauthorized);
        assert_eq!(
            ApiError::from_status(502, b"<html>bad gateway</html>"),
            ApiError::Transport("HTTP 502".into())
        );
    }

    #[test]
    fn backoff_doubles_to_the_cap_and_resets() {
        let mut backoff = Backoff::default();
        let mut delays = Vec::new();
        for _ in 0..9 {
            delays.push(backoff.next_delay(0.0).as_millis());
        }
        assert_eq!(
            delays,
            vec![500, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000]
        );
        backoff.reset();
        assert_eq!(backoff.next_delay(0.0), INITIAL_DELAY);
    }

    #[test]
    fn backoff_jitter_is_a_clamped_fraction_of_the_delay() {
        let mut backoff = Backoff::default();
        assert_eq!(backoff.next_delay(0.25), Duration::from_millis(625));
        assert_eq!(backoff.next_delay(7.0), Duration::from_millis(2000));
        assert_eq!(backoff.next_delay(-1.0), Duration::from_millis(2000));
    }

    #[test]
    fn focus_on_a_closed_connection_is_a_transport_error() {
        let (control, control_rx) = futures::channel::mpsc::unbounded();
        let (_frames_tx, frames) = futures::channel::mpsc::unbounded();
        let connection = Connection { frames, control };
        assert_eq!(connection.focus(vec![SurfaceId(1)]), Ok(()));
        drop(control_rx);
        assert!(matches_transport(connection.focus(vec![SurfaceId(1)])));
    }

    fn matches_transport(result: Result<(), ApiError>) -> bool {
        match result {
            Err(ApiError::Transport(_)) => true,
            Err(ApiError::Unauthorized) => false,
            Err(ApiError::NotFound) => false,
            Err(ApiError::Invalid(_)) => false,
            Err(ApiError::Conflict(_)) => false,
            Err(ApiError::Unavailable) => false,
            Err(ApiError::Refused {
                code: _,
                message: _,
            }) => false,
            Err(ApiError::Decode(_)) => false,
            Ok(()) => false,
        }
    }
}
