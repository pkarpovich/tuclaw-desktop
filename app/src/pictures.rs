use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use gpui::{Image, ImageFormat, Pixels, Point, point, px};
use tuclaw_core::model::{Attached, AttachedKind, Message, MessageId};
use tuclaw_core::v3::PublicUrl;

use crate::files;
use crate::message::source;
use crate::rich::{Segment, split_pictures, split_thinking};

pub const MAX_WIDTH: f32 = 480.;
pub const MAX_HEIGHT: f32 = 400.;
const ZOOMS: [f32; 7] = [1., 1.5, 2., 3., 4., 6., 8.];

const KNOWN: [(image::ImageFormat, ImageFormat); 4] = [
    (image::ImageFormat::Png, ImageFormat::Png),
    (image::ImageFormat::Jpeg, ImageFormat::Jpeg),
    (image::ImageFormat::Gif, ImageFormat::Gif),
    (image::ImageFormat::WebP, ImageFormat::Webp),
];

#[derive(Clone)]
pub struct Shown {
    pub image: Arc<Image>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone)]
pub enum Remote {
    Loading,
    Ready(Shown),
    Failed,
}

pub type Shelf = HashMap<PublicUrl, Remote>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Link(PublicUrl),
    Attachment(Attached),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Viewed {
    pub source: Source,
    pub caption: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub message: MessageId,
    pub viewed: Viewed,
}

pub fn gallery(messages: &[Message]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for message in messages {
        let answer = split_thinking(&source(&message.body)).answer;
        for segment in split_pictures(&answer) {
            let Segment::Picture(picture) = segment else {
                continue;
            };
            let Some(url) = PublicUrl::parse(&picture.url) else {
                continue;
            };
            entries.push(Entry {
                message: message.id,
                viewed: Viewed {
                    source: Source::Link(url),
                    caption: picture.alt,
                },
            });
        }
        for attached in &message.attachments {
            match attached.kind {
                AttachedKind::Image {
                    width: _,
                    height: _,
                } => entries.push(Entry {
                    message: message.id,
                    viewed: Viewed {
                        caption: files::shown_name(attached),
                        source: Source::Attachment(attached.clone()),
                    },
                }),
                AttachedKind::File => {}
            }
        }
    }
    entries
}

pub fn file_name(url: &PublicUrl) -> String {
    let path = url.as_str().trim_start_matches("https://");
    let mut path = path;
    for mark in ['?', '#'] {
        if let Some((before, _after)) = path.split_once(mark) {
            path = before;
        }
    }
    let path = path.trim_end_matches('/');
    match path.rsplit_once('/') {
        Some((_before, name)) if !name.is_empty() => name.to_string(),
        Some((before, _name)) => before.to_string(),
        None => path.to_string(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Up,
    Right,
    Down,
    Left,
}

impl Turn {
    pub fn next(self) -> Turn {
        match self {
            Turn::Up => Turn::Right,
            Turn::Right => Turn::Down,
            Turn::Down => Turn::Left,
            Turn::Left => Turn::Up,
        }
    }

    pub fn sideways(self) -> bool {
        match self {
            Turn::Up => false,
            Turn::Right => true,
            Turn::Down => false,
            Turn::Left => true,
        }
    }
}

pub fn rotate(shown: &Shown, turn: Turn) -> Option<Shown> {
    let picture = image::load_from_memory(&shown.image.bytes).ok()?;
    let picture = match turn {
        Turn::Up => picture,
        Turn::Right => picture.rotate90(),
        Turn::Down => picture.rotate180(),
        Turn::Left => picture.rotate270(),
    };
    let mut bytes = Vec::new();
    picture
        .write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
        .ok()?;
    decode(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Zoom(usize);

pub enum ZoomStep {
    In,
    Out,
    Fit,
}

impl Zoom {
    pub const FIT: Zoom = Zoom(0);

    pub fn factor(self) -> f32 {
        ZOOMS[self.0]
    }

    pub fn step(self, step: ZoomStep) -> Zoom {
        match step {
            ZoomStep::In => Zoom((self.0 + 1).min(ZOOMS.len() - 1)),
            ZoomStep::Out => Zoom(self.0.saturating_sub(1)),
            ZoomStep::Fit => Zoom::FIT,
        }
    }

    pub fn can(self, step: ZoomStep) -> bool {
        self.step(step) != self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Previous,
    Next,
}

#[derive(Clone)]
pub struct Viewer {
    pub viewed: Viewed,
    pub message: Option<MessageId>,
    pub zoom: Zoom,
    pub turn: Turn,
    pub turned: Option<Shown>,
    pub pan: Point<Pixels>,
    pub grab: Option<Point<Pixels>>,
}

impl Viewer {
    pub fn new(viewed: Viewed, message: Option<MessageId>) -> Viewer {
        Viewer {
            viewed,
            message,
            zoom: Zoom::FIT,
            turn: Turn::Up,
            turned: None,
            pan: point(px(0.), px(0.)),
            grab: None,
        }
    }
}

pub fn clamp(pan: Point<Pixels>, limit: Point<Pixels>) -> Point<Pixels> {
    point(
        pan.x.clamp(-limit.x, limit.x),
        pan.y.clamp(-limit.y, limit.y),
    )
}

pub fn wanted(messages: &[Message], shelf: &Shelf) -> Vec<PublicUrl> {
    let mut urls = Vec::new();
    for message in messages {
        let answer = split_thinking(&source(&message.body)).answer;
        for segment in split_pictures(&answer) {
            let Segment::Picture(picture) = segment else {
                continue;
            };
            let Some(url) = PublicUrl::parse(&picture.url) else {
                continue;
            };
            if shelf.contains_key(&url) || urls.contains(&url) {
                continue;
            }
            urls.push(url);
        }
    }
    urls
}

pub fn decode(bytes: Vec<u8>) -> Option<Shown> {
    let reader = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let found = reader.format()?;
    let mut format = None;
    for (theirs, ours) in KNOWN {
        if found == theirs {
            format = Some(ours);
            break;
        }
    }
    let format = format?;
    let (width, height) = reader.into_dimensions().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some(Shown {
        image: Arc::new(Image::from_bytes(format, bytes)),
        width,
        height,
    })
}

pub fn fit(width: u32, height: u32) -> (f32, f32) {
    let width = width as f32;
    let height = height as f32;
    let scale = (MAX_WIDTH / width).min(MAX_HEIGHT / height).min(1.);
    ((width * scale).round(), (height * scale).round())
}

#[cfg(test)]
mod tests {
    use super::{MAX_HEIGHT, MAX_WIDTH, Turn, Zoom, ZoomStep, decode, file_name, fit, rotate};
    use tuclaw_core::v3::PublicUrl;

    const PNG: &[u8] = include_bytes!("../../core/testdata/v3/media/avatar_agent.png");

    #[test]
    fn a_png_decodes_with_its_size() {
        let shown = decode(PNG.to_vec()).expect("a png decodes");
        assert_eq!((shown.width, shown.height), (128, 128));
        assert!(decode(b"<html>not a picture</html>".to_vec()).is_none());
    }

    #[test]
    fn a_link_is_named_by_its_last_path_segment() {
        let url = |text: &str| PublicUrl::parse(text).expect("an https url");
        assert_eq!(
            file_name(&url("https://media.example.test/maps/seat-map.png?v=2")),
            "seat-map.png"
        );
        assert_eq!(
            file_name(&url("https://media.example.test/")),
            "media.example.test"
        );
    }

    #[test]
    fn a_quarter_turn_swaps_the_sides_and_four_come_back() {
        let wide = image::RgbaImage::new(4, 2);
        let mut bytes = Vec::new();
        wide.write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .expect("encodes");
        let shown = decode(bytes).expect("decodes");
        let turned = rotate(&shown, Turn::Right).expect("turns");
        assert_eq!((turned.width, turned.height), (2, 4));
        assert!(Turn::Right.sideways());
        assert_eq!(Turn::Up.next().next().next().next(), Turn::Up);
    }

    #[test]
    fn a_zoomed_picture_moves_no_further_than_its_overhang() {
        let limit = gpui::point(gpui::px(100.), gpui::px(0.));
        let moved = super::clamp(gpui::point(gpui::px(-250.), gpui::px(40.)), limit);
        assert_eq!(moved, gpui::point(gpui::px(-100.), gpui::px(0.)));
    }

    #[test]
    fn zoom_steps_stop_at_fit_and_at_the_largest() {
        assert!(!Zoom::FIT.can(ZoomStep::Out));
        let mut zoom = Zoom::FIT;
        while zoom.can(ZoomStep::In) {
            zoom = zoom.step(ZoomStep::In);
        }
        assert_eq!(zoom.factor(), 8.);
        assert_eq!(zoom.step(ZoomStep::Fit), Zoom::FIT);
        assert_eq!(Zoom::FIT.step(ZoomStep::In).factor(), 1.5);
    }

    #[test]
    fn a_picture_fits_the_column_without_growing() {
        assert_eq!(fit(1600, 900), (MAX_WIDTH, 270.));
        assert_eq!(fit(500, 1000), (200., MAX_HEIGHT));
        assert_eq!(fit(120, 80), (120., 80.));
    }
}
