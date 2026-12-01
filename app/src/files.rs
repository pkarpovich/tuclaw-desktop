use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, Div, ImageSource, IntoElement, ObjectFit, SharedString, Window, div, img,
    prelude::*, px,
};
use tuclaw_core::model::{Attached, AttachedKind, FileId, Message, MessageId};

use crate::control::row_button;
use crate::icon::{Glyph, icon, spinner};
use crate::pictures::{MAX_WIDTH, Remote, fit};
use crate::theme;

pub const LIMIT: usize = 20 * 1024 * 1024;
pub const COUNT: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picked {
    pub name: String,
    pub bytes: Vec<u8>,
}

pub type FileShelf = HashMap<FileId, Remote>;

pub type OnOpen = Rc<dyn Fn(Attached, &mut Window, &mut App)>;

pub type OnRemove = Rc<dyn Fn(usize, &mut Window, &mut App)>;

pub fn read(paths: &[PathBuf]) -> (Vec<Picked>, Option<String>) {
    let mut picked = Vec::new();
    let mut refused = None;
    for path in paths {
        let name = file_name(path);
        let Ok(meta) = std::fs::metadata(path) else {
            refused.get_or_insert(format!("Couldn't read {name}"));
            continue;
        };
        if !meta.is_file() {
            refused.get_or_insert(format!("{name} is not a file"));
            continue;
        }
        if meta.len() > LIMIT as u64 {
            refused.get_or_insert(format!("{name} is over 20 MB"));
            continue;
        }
        let Ok(bytes) = std::fs::read(path) else {
            refused.get_or_insert(format!("Couldn't read {name}"));
            continue;
        };
        if bytes.is_empty() {
            refused.get_or_insert(format!("{name} is empty"));
            continue;
        }
        picked.push(Picked { name, bytes });
    }
    (picked, refused)
}

fn file_name(path: &Path) -> String {
    match path.file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => path.to_string_lossy().into_owned(),
    }
}

pub fn wanted(messages: &[Message], shelf: &FileShelf) -> Vec<FileId> {
    let mut ids = Vec::new();
    for message in messages {
        for attached in &message.attachments {
            let AttachedKind::Image {
                width: _,
                height: _,
            } = attached.kind
            else {
                continue;
            };
            if shelf.contains_key(&attached.id) || ids.contains(&attached.id) {
                continue;
            }
            ids.push(attached.id);
        }
    }
    ids
}

pub fn size_label(bytes: u64) -> String {
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let kilobytes = bytes as f64 / 1024.;
    if kilobytes < 1024. {
        return format!("{kilobytes:.1} KB");
    }
    format!("{:.1} MB", kilobytes / 1024.)
}

pub fn shown_name(attached: &Attached) -> String {
    match (&attached.name, attached.kind) {
        (Some(name), _) => name.clone(),
        (
            None,
            AttachedKind::Image {
                width: _,
                height: _,
            },
        ) => "Image".to_string(),
        (None, AttachedKind::File) => "File".to_string(),
    }
}

pub fn block(message: MessageId, attached: &[Attached], shelf: &FileShelf, on_open: OnOpen) -> Div {
    let mut column = div().flex().flex_col().gap(px(6.)).py(px(4.));
    for item in attached {
        let element = match item.kind {
            AttachedKind::Image { width, height } => {
                picture(message, item, width.zip(height), shelf, on_open.clone())
            }
            AttachedKind::File => card(message, item, on_open.clone()),
        };
        column = column.child(element);
    }
    column
}

fn picture(
    message: MessageId,
    attached: &Attached,
    size: Option<(u32, u32)>,
    shelf: &FileShelf,
    on_open: OnOpen,
) -> AnyElement {
    let MessageId(raw) = message;
    let FileId(file) = attached.id;
    let key = format!("message-{raw}-file-{file}");
    match shelf.get(&attached.id) {
        Some(Remote::Ready(shown)) => {
            let (width, height) = fit(shown.width, shown.height);
            let opened = attached.clone();
            row_button(key)
                .accessibility_label(format!("Open {}", shown_name(attached)))
                .w(px(width))
                .h(px(height))
                .rounded(px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(theme::hairline())
                .on_click(move |_event, window, cx| on_open(opened.clone(), window, cx))
                .child(
                    img(ImageSource::Image(shown.image.clone()))
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Cover),
                )
                .into_any_element()
        }
        Some(Remote::Failed) => card(message, attached, on_open),
        Some(Remote::Loading) | None => {
            let (width, height) = match size {
                Some((width, height)) if width > 0 && height > 0 => fit(width, height),
                Some(_) | None => (MAX_WIDTH, 96.),
            };
            let selector = format!("{key}-loading");
            div()
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .justify_center()
                .w(px(width))
                .h(px(height))
                .rounded(px(10.))
                .bg(theme::sunken())
                .child(spinner(px(13.), theme::text_muted()))
                .into_any_element()
        }
    }
}

fn card(message: MessageId, attached: &Attached, on_open: OnOpen) -> AnyElement {
    let MessageId(raw) = message;
    let FileId(file) = attached.id;
    let opened = attached.clone();
    row_button(format!("message-{raw}-file-{file}"))
        .accessibility_label(format!("Open {}", shown_name(attached)))
        .self_start()
        .gap(px(10.))
        .max_w(px(360.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(10.))
        .border_1()
        .border_color(theme::border())
        .on_click(move |_event, window, cx| on_open(opened.clone(), window, cx))
        .child(icon(Glyph::File, px(18.), theme::text_secondary()))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w(px(0.))
                .child(
                    div()
                        .truncate()
                        .text_size(px(13.5))
                        .text_color(theme::text_primary())
                        .child(SharedString::from(shown_name(attached))),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(theme::text_muted())
                        .child(SharedString::from(size_label(attached.size))),
                ),
        )
        .into_any_element()
}

pub fn chips(picked: &[Picked], on_remove: OnRemove) -> Option<Div> {
    if picked.is_empty() {
        return None;
    }
    let mut row = div().flex().flex_wrap().gap(px(6.)).px(px(15.)).pt(px(12.));
    for (index, file) in picked.iter().enumerate() {
        let remove = on_remove.clone();
        let selector = format!("composer-file-{index}");
        row = row.child(
            div()
                .debug_selector(move || selector)
                .flex()
                .items_center()
                .gap(px(6.))
                .max_w(px(260.))
                .pl(px(10.))
                .pr(px(4.))
                .py(px(4.))
                .rounded(px(8.))
                .bg(theme::sunken())
                .child(icon(Glyph::File, px(13.), theme::text_secondary()))
                .child(
                    div()
                        .truncate()
                        .min_w(px(0.))
                        .text_size(px(12.5))
                        .text_color(theme::text_primary())
                        .child(SharedString::from(file.name.clone())),
                )
                .child(
                    div()
                        .flex_none()
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(SharedString::from(size_label(file.bytes.len() as u64))),
                )
                .child(
                    row_button(format!("composer-file-{index}-remove"))
                        .accessibility_label(format!("Remove {}", file.name))
                        .flex_none()
                        .p(px(3.))
                        .rounded(px(6.))
                        .on_click(move |_event, window, cx| remove(index, window, cx))
                        .child(icon(Glyph::Close, px(12.), theme::text_muted())),
                ),
        );
    }
    Some(row)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_in_bytes_kilobytes_and_megabytes() {
        assert_eq!(size_label(512), "512 B");
        assert_eq!(size_label(91_822), "89.7 KB");
        assert_eq!(size_label(5 * 1024 * 1024 + 300_000), "5.3 MB");
    }

    #[test]
    fn reading_keeps_files_and_names_the_first_refused_one() {
        let directory = std::env::temp_dir().join(format!("tuclaw-files-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let notes = directory.join("notes.txt");
        std::fs::write(&notes, b"first line").unwrap();
        let empty = directory.join("empty.txt");
        std::fs::write(&empty, b"").unwrap();
        let missing = directory.join("missing.txt");
        let (picked, refused) = read(&[notes, empty, missing, directory.clone()]);
        assert_eq!(
            picked,
            vec![Picked {
                name: "notes.txt".to_string(),
                bytes: b"first line".to_vec()
            }]
        );
        assert_eq!(refused.as_deref(), Some("empty.txt is empty"));
        std::fs::remove_dir_all(&directory).unwrap();
    }
}
