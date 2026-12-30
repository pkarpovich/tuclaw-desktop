use time::OffsetDateTime;
use time::macros::format_description;

use crate::local;

const PREVIEW: &str = "dev.pkarpovich.tuclaw.preview";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stamp {
    commit: String,
    built: OffsetDateTime,
}

impl Stamp {
    pub fn new(commit: impl Into<String>, built: OffsetDateTime) -> Stamp {
        Stamp {
            commit: commit.into(),
            built,
        }
    }

    pub fn of_preview() -> Option<Stamp> {
        let bundle = bundle()?;
        read(&bundle)
    }

    pub fn text(&self, now: OffsetDateTime) -> String {
        let built = local::local(self.built);
        let clock = format_description!("[hour]:[minute]");
        let dated = format_description!("[month repr:short] [day padding:none], [hour]:[minute]");
        let time = if built.date() == local::local(now).date() {
            built.format(&clock)
        } else {
            built.format(&dated)
        };
        format!("{} · {}", self.commit, time.unwrap_or_default())
    }
}

struct Bundle {
    identifier: String,
    commit: String,
    built: String,
}

fn read(bundle: &Bundle) -> Option<Stamp> {
    let Bundle {
        identifier,
        commit,
        built,
    } = bundle;
    if identifier != PREVIEW {
        return None;
    }
    let seconds = built.parse().ok()?;
    let built = OffsetDateTime::from_unix_timestamp(seconds).ok()?;
    Some(Stamp::new(commit.clone(), built))
}

#[cfg(target_os = "macos")]
fn bundle() -> Option<Bundle> {
    use objc2_foundation::{NSBundle, NSString};

    let main = NSBundle::mainBundle();
    let value = |key: &str| {
        let value = main.objectForInfoDictionaryKey(&NSString::from_str(key))?;
        let value = value.downcast::<NSString>().ok()?;
        Some(value.to_string())
    };
    Some(Bundle {
        identifier: main.bundleIdentifier()?.to_string(),
        commit: value("TuclawCommit")?,
        built: value("TuclawBuilt")?,
    })
}

#[cfg(not(target_os = "macos"))]
fn bundle() -> Option<Bundle> {
    None
}

#[cfg(test)]
mod tests {
    use time::Duration;
    use time::macros::datetime;

    use super::{Bundle, PREVIEW, Stamp, read};

    fn bundle(identifier: &str, built: &str) -> Bundle {
        Bundle {
            identifier: identifier.to_string(),
            commit: "9724fdb".to_string(),
            built: built.to_string(),
        }
    }

    #[test]
    fn only_the_preview_bundle_has_a_stamp() {
        let built = datetime!(2026-12-29 23:03 UTC);
        let seconds = built.unix_timestamp().to_string();
        assert_eq!(
            read(&bundle(PREVIEW, &seconds)),
            Some(Stamp::new("9724fdb", built))
        );
        assert_eq!(read(&bundle("dev.pkarpovich.tuclaw", &seconds)), None);
        assert_eq!(read(&bundle(PREVIEW, "@BUILT@")), None);
    }

    #[test]
    fn the_date_is_named_only_when_the_build_is_not_from_today() {
        let built = datetime!(2026-12-10 12:03 UTC);
        let stamp = Stamp::new("9724fdb", built);
        let clock = format!("{:02}:03", crate::local::local(built).hour());
        assert_eq!(stamp.text(built), format!("9724fdb · {clock}"));
        assert_eq!(
            stamp.text(built + Duration::days(1)),
            format!("9724fdb · Dec 10, {clock}")
        );
    }
}
