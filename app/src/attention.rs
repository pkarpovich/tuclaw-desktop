use std::time::Duration;

pub const IDLE_LIMIT: Duration = Duration::from_secs(60);

pub trait Idle {
    fn since_input(&self) -> Duration;
}

#[derive(Default)]
pub struct NoIdle;

impl Idle for NoIdle {
    fn since_input(&self) -> Duration {
        Duration::ZERO
    }
}

#[cfg(target_os = "macos")]
#[derive(Default)]
pub struct SystemIdle;

#[cfg(target_os = "macos")]
impl Idle for SystemIdle {
    fn since_input(&self) -> Duration {
        use objc2_core_graphics::{CGEventSource, CGEventSourceStateID, CGEventType};
        const ANY_INPUT: CGEventType = CGEventType(u32::MAX);
        let seconds = CGEventSource::seconds_since_last_event_type(
            CGEventSourceStateID::CombinedSessionState,
            ANY_INPUT,
        );
        Duration::try_from_secs_f64(seconds).unwrap_or(Duration::ZERO)
    }
}
