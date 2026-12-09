use gpui::{Div, FontWeight, SharedString, div, prelude::*, px};
use time::macros::format_description;
use time::{Date, Duration, OffsetDateTime};

use crate::local;
use crate::theme;

pub const SPAN: Duration = Duration::days(14);
pub const COMPACT: f32 = 16.;
pub const PANEL: f32 = 240.;
const HOURS: usize = 24;
const SPARK: f32 = 14.;
const QUESTION_LIMIT: usize = 70;
const QUESTIONS_SHOWN: usize = 10;

#[derive(Clone, Copy)]
pub enum Kind {
    Mine,
    Agent,
    Automation,
}

pub struct Mark {
    pub item: usize,
    pub at: OffsetDateTime,
    pub kind: Kind,
    pub text: SharedString,
    pub fresh: bool,
}

pub struct Question {
    pub item: usize,
    pub at: OffsetDateTime,
    pub text: SharedString,
}

pub struct Day {
    pub date: Date,
    pub first: Option<usize>,
    pub messages: usize,
    pub mine: usize,
    pub automations: usize,
    pub questions: Vec<Question>,
    pub fresh: bool,
    pub hours: [usize; HOURS],
}

pub enum Shown {
    InView,
    Away,
}

pub fn days(entries: &[Mark], today: Date) -> Vec<Day> {
    let mut days = Vec::new();
    for back in (0..SPAN.whole_days()).rev() {
        days.push(Day {
            date: today - Duration::days(back),
            first: None,
            messages: 0,
            mine: 0,
            automations: 0,
            questions: Vec::new(),
            fresh: false,
            hours: [0; HOURS],
        });
    }
    let Some(oldest) = days.first().map(|day| day.date) else {
        return days;
    };
    for entry in entries {
        let date = local::local(entry.at).date();
        if date < oldest || date > today {
            continue;
        }
        let index = (date - oldest).whole_days() as usize;
        let Some(day) = days.get_mut(index) else {
            continue;
        };
        if day.first.is_none_or(|first| entry.item < first) {
            day.first = Some(entry.item);
        }
        if entry.fresh {
            day.fresh = true;
        }
        let hour = local::local(entry.at).hour() as usize;
        match entry.kind {
            Kind::Mine => {
                day.messages += 1;
                day.mine += 1;
                day.hours[hour] += 1;
                day.questions.push(Question {
                    item: entry.item,
                    at: entry.at,
                    text: SharedString::from(clip(&entry.text, QUESTION_LIMIT)),
                });
            }
            Kind::Agent => {
                day.messages += 1;
                day.hours[hour] += 1;
            }
            Kind::Automation => day.automations += 1,
        }
    }
    days
}

pub fn busiest(days: &[Day]) -> usize {
    let mut most = 1;
    for day in days {
        most = most.max(day.messages);
    }
    most
}

pub fn busiest_hour(days: &[Day]) -> usize {
    let mut most = 1;
    for day in days {
        for count in day.hours {
            most = most.max(count);
        }
    }
    most
}

pub fn label(date: Date, today: Date) -> SharedString {
    if date == today {
        return SharedString::new_static("Today");
    }
    let description = format_description!("[weekday repr:short] [day padding:none]");
    SharedString::from(date.format(&description).unwrap_or_default())
}

pub fn dot(day: &Day, most: usize, shown: Shown) -> Div {
    let row = div()
        .flex_1()
        .min_h(px(0.))
        .flex()
        .items_center()
        .justify_end();
    if day.messages == 0 {
        return row;
    }
    let size = 3. + 5. * day.messages as f32 / most as f32;
    let color = match (day.fresh, shown) {
        (true, Shown::InView) => theme::accent(),
        (true, Shown::Away) => theme::accent(),
        (false, Shown::InView) => theme::text_primary(),
        (false, Shown::Away) => theme::text_muted(),
    };
    row.child(div().size(px(size)).rounded_full().bg(color))
}

pub fn row_face(day: &Day, today: Date, shown: Shown, most_hour: usize) -> Div {
    let ink = match shown {
        Shown::InView => theme::text_primary(),
        Shown::Away => theme::text_label(),
    };
    let ink = if day.messages == 0 {
        theme::text_muted()
    } else {
        ink
    };
    let weight = if day.date == today {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::NORMAL
    };
    let mut spark = div().flex_1().h(px(SPARK)).flex().items_end().gap(px(1.));
    for count in day.hours {
        let height = if count == 0 {
            1.
        } else {
            2. + (SPARK - 2.) * count as f32 / most_hour as f32
        };
        spark = spark.child(div().w(px(2.)).h(px(height)).bg(theme::text_muted()));
    }
    let marker = if day.fresh {
        div().size(px(5.)).rounded_full().bg(theme::accent())
    } else {
        div().w(px(5.))
    };
    let mut face = div()
        .relative()
        .size_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .rounded(px(8.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .w(px(64.))
                .flex_none()
                .text_size(px(12.))
                .font_weight(weight)
                .text_color(ink)
                .child(marker)
                .child(label(day.date, today)),
        )
        .child(spark)
        .child(
            div()
                .w(px(26.))
                .flex_none()
                .flex()
                .justify_end()
                .text_size(px(11.5))
                .text_color(theme::text_label())
                .child(SharedString::from(day.messages.to_string())),
        );
    match shown {
        Shown::InView => {
            face = face.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(6.))
                    .bottom(px(6.))
                    .w(px(2.))
                    .rounded(px(1.))
                    .bg(theme::text_primary()),
            );
        }
        Shown::Away => {}
    }
    face
}

pub fn card_header(day: &Day) -> Div {
    let description = format_description!("[weekday], [month repr:long] [day padding:none]");
    let title = day.date.format(&description).unwrap_or_default();
    let mut counts = format!("{} messages · {} yours", day.messages, day.mine);
    if day.automations > 0 {
        counts.push_str(&format!(" · {} automations", day.automations));
    }
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text_primary())
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .text_size(px(11.5))
                .text_color(theme::text_label())
                .child(SharedString::from(counts)),
        )
}

pub enum Listed {
    First,
    All,
}

pub fn shown_questions(day: &Day, listed: Listed) -> (&[Question], usize) {
    let shown = match listed {
        Listed::First => day.questions.len().min(QUESTIONS_SHOWN),
        Listed::All => day.questions.len(),
    };
    (&day.questions[..shown], day.questions.len() - shown)
}

pub fn clip(text: &str, limit: usize) -> String {
    let mut clipped = String::new();
    let mut count = 0;
    for word in text.split_whitespace() {
        if !clipped.is_empty() {
            if count >= limit {
                clipped.push('…');
                return clipped;
            }
            clipped.push(' ');
            count += 1;
        }
        for letter in word.chars() {
            if count >= limit {
                clipped.push('…');
                return clipped;
            }
            clipped.push(letter);
            count += 1;
        }
    }
    clipped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(item: usize, days_back: i64, kind: Kind) -> Mark {
        Mark {
            item,
            at: time::macros::datetime!(2026-12-09 12:00 UTC) - Duration::days(days_back),
            kind,
            text: SharedString::new_static("What can I cook?"),
            fresh: days_back == 0,
        }
    }

    #[test]
    fn fourteen_days_end_today_and_count_each_kind() {
        let today = time::macros::date!(2026 - 12 - 09);
        let entries = [
            entry(0, 20, Kind::Mine),
            entry(3, 1, Kind::Mine),
            entry(4, 1, Kind::Agent),
            entry(5, 1, Kind::Automation),
            entry(9, 0, Kind::Agent),
        ];
        let days = days(&entries, today);
        assert_eq!(days.len(), 14);
        assert_eq!(days[13].date, today);
        let yesterday = &days[12];
        assert_eq!(yesterday.messages, 2);
        assert_eq!(yesterday.mine, 1);
        assert_eq!(yesterday.automations, 1);
        assert_eq!(yesterday.first, Some(3));
        assert_eq!(yesterday.questions[0].item, 3);
        assert_eq!(days[13].first, Some(9));
        assert_eq!(days[0].messages, 0);
        assert!(days[13].fresh);
        assert!(!yesterday.fresh);
        let mut hours = 0;
        for count in yesterday.hours {
            hours += count;
        }
        assert_eq!(hours, 2);
    }

    #[test]
    fn today_is_named_and_other_days_by_weekday() {
        let today = time::macros::date!(2026 - 12 - 09);
        assert_eq!(label(today, today), "Today");
        assert_eq!(label(time::macros::date!(2026 - 12 - 08), today), "Tue 8");
    }

    #[test]
    fn a_long_text_is_clipped_on_one_line() {
        assert_eq!(clip("one\ntwo   three", 20), "one two three");
        assert_eq!(clip("abc def", 3), "abc…");
    }
}
