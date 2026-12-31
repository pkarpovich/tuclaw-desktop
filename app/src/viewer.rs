use gpui::{
    AnyElement, App, ClipboardItem, Div, Entity, FocusHandle, FontWeight, ImageSource, KeyBinding,
    MouseButton, ObjectFit, Pixels, Point, SharedString, Window, actions, div, img, point,
    prelude::*, px,
};
use gpui_kit::base::Dialog;

use crate::control::{AvatarSize, avatar, button};
use crate::files;
use crate::icon::{Glyph, icon, spinner};
use crate::local;
use crate::message;
use crate::pictures::{self, Remote, Shown, Source, Step, Viewer, ZoomStep};
use crate::state::AppState;
use crate::theme;

const SIDE: f32 = 96.;
const TOP: f32 = 68.;
const BOTTOM: f32 = 100.;
const LINE: f32 = 20.;
const CONTEXT: &str = "PictureViewer";

actions!(
    viewer,
    [
        PreviousPicture,
        NextPicture,
        CopyPicture,
        ZoomIn,
        ZoomOut,
        ZoomToFit,
        RotatePicture
    ]
);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("left", PreviousPicture, Some(CONTEXT)),
        KeyBinding::new("right", NextPicture, Some(CONTEXT)),
        KeyBinding::new("cmd-c", CopyPicture, Some(CONTEXT)),
        KeyBinding::new("cmd-=", ZoomIn, Some(CONTEXT)),
        KeyBinding::new("cmd--", ZoomOut, Some(CONTEXT)),
        KeyBinding::new("cmd-0", ZoomToFit, Some(CONTEXT)),
        KeyBinding::new("cmd-r", RotatePicture, Some(CONTEXT)),
    ]);
}

struct Frame {
    width: f32,
    height: f32,
    scale: f32,
    limit: Point<Pixels>,
}

fn frame(shown: &Shown, room: (f32, f32), viewer: &Viewer) -> Frame {
    let (room_width, room_height) = room;
    let natural_width = shown.width as f32;
    let natural_height = shown.height as f32;
    let fit = (room_width / natural_width)
        .min(room_height / natural_height)
        .clamp(0.01, 1.);
    let scale = fit * viewer.zoom.factor();
    let width = (natural_width * scale).round();
    let height = (natural_height * scale).round();
    Frame {
        width,
        height,
        scale,
        limit: point(
            px(((width - room_width) / 2.).max(0.)),
            px(((height - room_height) / 2.).max(0.)),
        ),
    }
}

fn title(viewer: &Viewer, shown: Option<&Shown>) -> (String, String) {
    let mut details = Vec::new();
    let name = match &viewer.viewed.source {
        Source::Link(url) => pictures::file_name(url),
        Source::Attachment(attached) => files::shown_name(attached),
    };
    let heading = if viewer.viewed.caption.is_empty() {
        name.clone()
    } else {
        viewer.viewed.caption.clone()
    };
    if heading != name {
        details.push(name);
    }
    if let Some(shown) = shown {
        details.push(format!("{} × {}", shown.width, shown.height));
    }
    if let Source::Attachment(attached) = &viewer.viewed.source {
        details.push(files::size_label(attached.size));
    }
    (heading, details.join(" · "))
}

fn tool(
    selector: &'static str,
    label: &'static str,
    glyph: Glyph,
    enabled: bool,
) -> gpui_kit::base::Button {
    let color = if enabled {
        theme::viewer_ink()
    } else {
        theme::viewer_faint()
    };
    let mut tool = button(selector)
        .accessibility_label(label)
        .size(px(36.))
        .rounded(px(8.))
        .child(icon(glyph, px(18.), color));
    if enabled {
        tool = tool.hover(|style| style.bg(theme::viewer_hover()));
    }
    tool
}

fn divider() -> Div {
    div()
        .w(px(1.))
        .h(px(20.))
        .mx(px(4.))
        .bg(theme::viewer_line())
}

pub fn viewer(
    state: &Entity<AppState>,
    focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let viewer = state.read(cx).viewer()?.clone();
    let remote = state.read(cx).shown_picture();
    let place = state.read(cx).picture_place();
    let viewport = window.viewport_size();
    let window_width = f32::from(viewport.width);
    let window_height = f32::from(viewport.height);
    let room = (
        (window_width - SIDE * 2.).max(1.),
        (window_height - TOP - BOTTOM).max(1.),
    );
    let shown = match &remote {
        Some(Remote::Ready(shown)) => Some(shown.clone()),
        Some(Remote::Loading) | Some(Remote::Failed) | None => None,
    };
    let framed = shown.as_ref().map(|shown| frame(shown, room, &viewer));
    let limit = framed
        .as_ref()
        .map(|framed| framed.limit)
        .unwrap_or_default();

    let mut picture = div()
        .absolute()
        .left(px(SIDE))
        .right(px(SIDE))
        .top(px(TOP))
        .bottom(px(BOTTOM))
        .overflow_hidden()
        .flex()
        .items_center()
        .justify_center();
    match (&remote, &shown, &framed) {
        (_, Some(shown), Some(framed)) => {
            let grabber = state.clone();
            let mut image = div()
                .id("viewer-picture")
                .debug_selector(|| "viewer-picture".to_string())
                .flex_none()
                .relative()
                .left(viewer.pan.x)
                .top(viewer.pan.y)
                .w(px(framed.width))
                .h(px(framed.height))
                .on_mouse_down(MouseButton::Left, move |event, _window, cx| {
                    cx.stop_propagation();
                    let at = event.position;
                    grabber.update(cx, |state, cx| state.grab_picture(Some(at), cx));
                })
                .child(
                    img(ImageSource::Image(shown.image.clone()))
                        .size_full()
                        .rounded(px(8.))
                        .object_fit(ObjectFit::Contain),
                );
            if limit != Point::default() {
                image = match viewer.grab {
                    Some(_) => image.cursor_grabbing(),
                    None => image.cursor_grab(),
                };
            }
            picture = picture.child(image);
        }
        (Some(Remote::Failed), _, _) => {
            picture = picture.child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::viewer_muted())
                    .child(SharedString::new_static("The picture did not load")),
            );
        }
        (Some(Remote::Loading) | Some(Remote::Ready(_)) | None, _, _) => {
            picture = picture.child(spinner(px(22.), theme::viewer_muted()));
        }
    }

    let (heading, details) = title(&viewer, shown.as_ref());
    let mut heading_block = div()
        .absolute()
        .top(px(16.))
        .left(px(24.))
        .right(px(80.))
        .h(px(36.))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(2.))
        .child(
            div()
                .debug_selector(|| "viewer-title".to_string())
                .truncate()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::viewer_text())
                .child(SharedString::from(heading)),
        );
    if !details.is_empty() {
        heading_block = heading_block.child(
            div()
                .truncate()
                .text_size(px(12.))
                .text_color(theme::viewer_muted())
                .child(SharedString::from(details)),
        );
    }

    let closer = state.clone();
    let close = button("viewer-close")
        .accessibility_label("Close the picture")
        .occlude()
        .absolute()
        .top(px(16.))
        .right(px(16.))
        .size(px(36.))
        .rounded_full()
        .bg(theme::viewer_hover())
        .on_click(move |_event, _window, cx| {
            closer.update(cx, |state, cx| state.close_picture(cx));
        })
        .child(icon(Glyph::Close, px(18.), theme::viewer_ink()));

    let mut arrows = Vec::new();
    if let Some((position, count)) = place {
        let middle = ((window_height - 44.) / 2.).max(0.);
        let sides = [
            (
                position > 1,
                Step::Previous,
                "viewer-previous",
                "Previous picture",
                Glyph::Back,
            ),
            (
                position < count,
                Step::Next,
                "viewer-next",
                "Next picture",
                Glyph::Closed,
            ),
        ];
        for (shown_arrow, step, selector, label, glyph) in sides {
            if !shown_arrow {
                continue;
            }
            let stepper = state.clone();
            let mut arrow = button(selector)
                .accessibility_label(label)
                .occlude()
                .absolute()
                .top(px(middle))
                .size(px(44.))
                .rounded_full()
                .bg(theme::viewer_hover())
                .child(icon(glyph, px(22.), theme::viewer_ink()));
            arrow = match step {
                Step::Previous => arrow.left(px(20.)),
                Step::Next => arrow.right(px(20.)),
            };
            arrows.push(
                arrow
                    .on_click(move |_event, _window, cx| {
                        stepper.update(cx, |state, cx| state.step_picture(step, cx));
                    })
                    .into_any_element(),
            );
        }
    }

    let mut bar = div()
        .id("viewer-bar")
        .debug_selector(|| "viewer-bar".to_string())
        .occlude()
        .h(px(52.))
        .pl(px(10.))
        .pr(px(8.))
        .flex()
        .items_center()
        .gap(px(4.))
        .rounded(px(14.))
        .bg(theme::viewer_bar())
        .border_1()
        .border_color(theme::viewer_line())
        .shadow(vec![gpui::BoxShadow {
            color: theme::viewer_shadow(),
            offset: point(px(0.), px(12.)),
            blur_radius: px(30.),
            spread_radius: px(0.),
            inset: false,
        }]);
    let message = viewer.message.and_then(|id| {
        let mut found = None;
        for candidate in state.read(cx).messages() {
            if candidate.id == id {
                found = Some(candidate.clone());
                break;
            }
        }
        found
    });
    if let Some(message) = &message {
        let people = state.read(cx).people();
        let writer = message::writer(message.author, &people);
        let mut line = format!(" · {}", local::clock(message.sent_at));
        if let Some((position, count)) = place
            && count > 1
        {
            line.push_str(&format!(" · {position} of {count}"));
        }
        bar = bar
            .child(avatar(message::face(&writer), AvatarSize::Account))
            .child(
                div()
                    .debug_selector(|| "viewer-author".to_string())
                    .pl(px(6.))
                    .pr(px(10.))
                    .flex()
                    .text_size(px(13.))
                    .whitespace_nowrap()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::viewer_text())
                            .child(writer.name.clone()),
                    )
                    .child(
                        div()
                            .text_color(theme::viewer_muted())
                            .child(SharedString::from(line)),
                    ),
            )
            .child(divider());
    }
    let zoom = viewer.zoom;
    let percent = framed
        .as_ref()
        .map(|framed| format!("{}%", (framed.scale * 100.).round()))
        .unwrap_or_default();
    let zoomer_out = state.clone();
    let zoomer_in = state.clone();
    let rotator = state.clone();
    let opener = state.clone();
    let revealer = state.clone();
    let copied = shown.as_ref().map(|shown| shown.image.clone());
    let source = viewer.viewed.source.clone();
    let open_label = match &source {
        Source::Link(_) => "Open in browser",
        Source::Attachment(_) => "Open in default app",
    };
    bar = bar
        .child(
            tool(
                "viewer-zoom-out",
                "Zoom out",
                Glyph::ZoomOut,
                zoom.can(ZoomStep::Out),
            )
            .on_click(move |_event, _window, cx| {
                zoomer_out.update(cx, |state, cx| state.zoom_picture(ZoomStep::Out, cx));
            }),
        )
        .child(
            div()
                .debug_selector(|| "viewer-zoom".to_string())
                .w(px(44.))
                .flex()
                .justify_center()
                .text_size(px(12.5))
                .text_color(theme::viewer_text())
                .child(SharedString::from(percent)),
        )
        .child(
            tool(
                "viewer-zoom-in",
                "Zoom in",
                Glyph::ZoomIn,
                zoom.can(ZoomStep::In),
            )
            .on_click(move |_event, _window, cx| {
                zoomer_in.update(cx, |state, cx| state.zoom_picture(ZoomStep::In, cx));
            }),
        )
        .child(
            tool("viewer-rotate", "Rotate", Glyph::Rotate, true).on_click(
                move |_event, _window, cx| {
                    rotator.update(cx, |state, cx| state.rotate_picture(cx));
                },
            ),
        )
        .child(divider())
        .child(
            tool("viewer-copy", "Copy image", Glyph::Copy, copied.is_some()).on_click(
                move |_event, _window, cx| {
                    if let Some(image) = &copied {
                        cx.write_to_clipboard(ClipboardItem::new_image(image));
                    }
                },
            ),
        )
        .child(
            tool("viewer-open", open_label, Glyph::External, true).on_click(
                move |_event, _window, cx| match &source {
                    Source::Link(url) => cx.open_url(url.as_str()),
                    Source::Attachment(attached) => {
                        let attached = attached.clone();
                        opener.update(cx, |state, cx| state.open_file(attached, cx));
                    }
                },
            ),
        );
    if message.is_some() {
        bar = bar.child(
            tool("viewer-show", "Show in chat", Glyph::Message, true).on_click(
                move |_event, _window, cx| {
                    revealer.update(cx, |state, cx| state.show_picture_in_chat(cx));
                },
            ),
        );
    }

    let dismisser = state.clone();
    let scrim_closer = state.clone();
    let dragger = state.clone();
    let releaser = state.clone();
    let scroller = state.clone();
    let stepper_back = state.clone();
    let stepper_on = state.clone();
    let copier = state.clone();
    let zoomer = state.clone();
    let unzoomer = state.clone();
    let fitter = state.clone();
    let turner = state.clone();
    let root = div()
        .id("picture-viewer")
        .debug_selector(|| "picture-viewer".to_string())
        .key_context(CONTEXT)
        .track_focus(focus)
        .occlude()
        .relative()
        .w(viewport.width)
        .h(viewport.height)
        .on_mouse_move(move |event, _window, cx| {
            if event.pressed_button != Some(MouseButton::Left) {
                return;
            }
            let to = event.position;
            dragger.update(cx, |state, cx| state.drag_picture(to, limit, cx));
        })
        .on_mouse_up(MouseButton::Left, move |_event, _window, cx| {
            releaser.update(cx, |state, cx| state.grab_picture(None, cx));
        })
        .on_scroll(move |event, _window, cx| {
            let by = event.delta.pixel_delta(px(LINE));
            scroller.update(cx, |state, cx| state.pan_picture(by, limit, cx));
        })
        .on_action(move |_: &PreviousPicture, _window, cx| {
            stepper_back.update(cx, |state, cx| state.step_picture(Step::Previous, cx));
        })
        .on_action(move |_: &NextPicture, _window, cx| {
            stepper_on.update(cx, |state, cx| state.step_picture(Step::Next, cx));
        })
        .on_action(move |_: &CopyPicture, _window, cx| {
            let Some(Remote::Ready(shown)) = copier.read(cx).shown_picture() else {
                return;
            };
            cx.write_to_clipboard(ClipboardItem::new_image(&shown.image));
        })
        .on_action(move |_: &ZoomIn, _window, cx| {
            zoomer.update(cx, |state, cx| state.zoom_picture(ZoomStep::In, cx));
        })
        .on_action(move |_: &ZoomOut, _window, cx| {
            unzoomer.update(cx, |state, cx| state.zoom_picture(ZoomStep::Out, cx));
        })
        .on_action(move |_: &ZoomToFit, _window, cx| {
            fitter.update(cx, |state, cx| state.zoom_picture(ZoomStep::Fit, cx));
        })
        .on_action(move |_: &RotatePicture, _window, cx| {
            turner.update(cx, |state, cx| state.rotate_picture(cx));
        })
        .child(div().id("viewer-scrim").absolute().inset_0().on_mouse_down(
            MouseButton::Left,
            move |_event, _window, cx| {
                scrim_closer.update(cx, |state, cx| state.close_picture(cx));
            },
        ))
        .child(picture)
        .child(heading_block)
        .child(close)
        .children(arrows)
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(24.))
                .flex()
                .justify_center()
                .child(bar),
        );
    let dialog = Dialog::new(cx)
        .on_open_change(move |open, _reason, _window, cx| {
            if !open {
                dismisser.update(cx, |state, cx| state.close_picture(cx));
            }
        })
        .backdrop(div().size_full().bg(theme::viewer_scrim()))
        .popup(root);
    Some(dialog.into_any_element())
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{ClipboardEntry, Entity, Modifiers, TestAppContext, VisualTestContext};
    use tuclaw_core::model::{Author, MessageId};
    use tuclaw_core::v3::{AgentId, SurfaceId};

    use crate::files::Picked;
    use crate::shell::Shell;
    use crate::state::{AppState, Draft, StateEvent};
    use crate::testing::{loaded, play};

    const TURTLE: &[u8] = include_bytes!("../../core/testdata/v3/media/avatar_agent.png");

    fn click(cx: &mut VisualTestContext, selector: &'static str) {
        let bounds = cx
            .debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::default());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn a_picture_opens_full_window_and_escape_or_close_dismisses_it(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        mock.serve_public("https://media.example.test/turtle.png", TURTLE.to_vec());
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        mock.agent_posts(
            SurfaceId(1),
            AgentId(1),
            "![A turtle](https://media.example.test/turtle.png)",
        );
        while mock.step() {}
        cx.run_until_parked();
        let raw = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Author::Agent(_) = message.author {
                    let MessageId(raw) = message.id;
                    found = Some(raw);
                }
            }
            found.expect("the post arrived")
        });
        let picture: &'static str = Box::leak(format!("message-{raw}-md-picture").into_boxed_str());
        click(cx, picture);
        assert!(cx.debug_bounds("picture-viewer").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("picture-viewer").is_none());
        state.read_with(cx, |state, _cx| assert!(state.viewer().is_none()));
        click(cx, picture);
        click(cx, "viewer-close");
        assert!(cx.debug_bounds("picture-viewer").is_none());
    }

    fn wide_png() -> Vec<u8> {
        let picture = image::RgbaImage::new(40, 20);
        let mut bytes = Vec::new();
        picture
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encodes");
        bytes
    }

    fn two_pictures(cx: &mut TestAppContext) -> (Entity<AppState>, &mut VisualTestContext) {
        let (mock, state) = loaded(cx);
        cx.update(super::bind_keys);
        mock.serve_public("https://media.example.test/turtle.png", TURTLE.to_vec());
        mock.serve_public("https://media.example.test/wide.png", wide_png());
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        mock.agent_posts(
            SurfaceId(1),
            AgentId(1),
            "![A turtle](https://media.example.test/turtle.png)",
        );
        mock.agent_posts(
            SurfaceId(1),
            AgentId(1),
            "![Wide](https://media.example.test/wide.png)",
        );
        while mock.step() {}
        cx.run_until_parked();
        let first = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Author::Agent(_) = message.author
                    && found.is_none()
                    && crate::pictures::gallery(std::slice::from_ref(message)).len() == 1
                {
                    let MessageId(raw) = message.id;
                    found = Some(raw);
                }
            }
            found.expect("the posts arrived")
        });
        let picture: &'static str = format!("message-{first}-md-picture").leak();
        click(cx, picture);
        (state, cx)
    }

    fn caption(state: &Entity<AppState>, cx: &mut VisualTestContext) -> String {
        state.read_with(cx, |state, _cx| {
            state
                .viewer()
                .expect("the viewer is open")
                .viewed
                .caption
                .clone()
        })
    }

    #[gpui::test]
    fn arrows_and_keys_step_through_the_pictures_of_the_channel(cx: &mut TestAppContext) {
        let (state, cx) = two_pictures(cx);
        assert_eq!(caption(&state, cx), "A turtle");
        assert!(cx.debug_bounds("viewer-previous").is_none());
        state.read_with(cx, |state, _cx| {
            assert_eq!(state.picture_place(), Some((1, 2)));
        });
        click(cx, "viewer-next");
        assert_eq!(caption(&state, cx), "Wide");
        assert!(cx.debug_bounds("viewer-next").is_none());
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        assert_eq!(caption(&state, cx), "A turtle");
        cx.simulate_keystrokes("right");
        cx.run_until_parked();
        assert_eq!(caption(&state, cx), "Wide");
    }

    #[gpui::test]
    fn zoom_and_rotate_change_the_picture_and_reset_on_the_next_one(cx: &mut TestAppContext) {
        let (state, cx) = two_pictures(cx);
        click(cx, "viewer-next");
        let fitted = cx
            .debug_bounds("viewer-picture")
            .expect("the picture is drawn");
        click(cx, "viewer-zoom-in");
        let zoomed = cx
            .debug_bounds("viewer-picture")
            .expect("the picture is drawn");
        assert!(zoomed.size.width > fitted.size.width);
        cx.simulate_keystrokes("cmd-0");
        cx.run_until_parked();
        let back = cx
            .debug_bounds("viewer-picture")
            .expect("the picture is drawn");
        assert_eq!(back.size, fitted.size);
        click(cx, "viewer-rotate");
        let turned = cx
            .debug_bounds("viewer-picture")
            .expect("the picture is drawn");
        assert!(turned.size.height > turned.size.width);
        cx.simulate_keystrokes("cmd-=");
        cx.run_until_parked();
        cx.simulate_keystrokes("left");
        cx.run_until_parked();
        state.read_with(cx, |state, _cx| {
            let viewer = state.viewer().expect("the viewer is open");
            assert_eq!(viewer.turn, crate::pictures::Turn::Up);
            assert_eq!(viewer.zoom, crate::pictures::Zoom::FIT);
            assert!(viewer.turned.is_none());
        });
    }

    #[gpui::test]
    fn the_viewer_names_the_picture_and_its_author(cx: &mut TestAppContext) {
        let (_state, cx) = two_pictures(cx);
        assert!(cx.debug_bounds("viewer-title").is_some());
        assert!(cx.debug_bounds("viewer-author").is_some());
        let shell = cx
            .debug_bounds("picture-viewer")
            .expect("the viewer is open");
        let title = cx.debug_bounds("viewer-title").expect("the title is drawn");
        assert!(title.origin.y < shell.origin.y + gpui::px(60.));
    }

    #[gpui::test]
    fn show_in_chat_closes_the_viewer_and_reveals_the_message(cx: &mut TestAppContext) {
        let (state, cx) = two_pictures(cx);
        let revealed = Rc::new(RefCell::new(None));
        let seen = revealed.clone();
        let _subscription = cx.update(|_window, cx| {
            cx.subscribe(&state, move |_state, event: &StateEvent, _cx| match event {
                StateEvent::Reveal(message) => *seen.borrow_mut() = Some(*message),
                StateEvent::SelectionChanged
                | StateEvent::MessagesLoaded
                | StateEvent::MessageAppended
                | StateEvent::RunsChanged
                | StateEvent::FoldToggled
                | StateEvent::OlderLoaded
                | StateEvent::PicturesLoaded
                | StateEvent::PictureOpened
                | StateEvent::SendFailed(_)
                | StateEvent::Mention(_)
                | StateEvent::TasksLoaded
                | StateEvent::ChannelsChanged
                | StateEvent::Alert(_)
                | StateEvent::ReplyStarted
                | StateEvent::ChainsChanged
                | StateEvent::WindowOpened
                | StateEvent::FilesFailed(_) => {}
            })
        });
        let shown = state.read_with(cx, |state, _cx| {
            state.viewer().and_then(|viewer| viewer.message)
        });
        click(cx, "viewer-show");
        assert!(cx.debug_bounds("picture-viewer").is_none());
        assert_eq!(*revealed.borrow(), shown);
        assert!(shown.is_some());
    }

    #[gpui::test]
    fn a_press_on_the_scrim_closes_the_viewer_and_one_on_the_picture_does_not(
        cx: &mut TestAppContext,
    ) {
        let (_state, cx) = two_pictures(cx);
        click(cx, "viewer-picture");
        assert!(cx.debug_bounds("picture-viewer").is_some());
        let shell = cx
            .debug_bounds("picture-viewer")
            .expect("the viewer is open");
        let corner = gpui::point(
            shell.origin.x + gpui::px(10.),
            shell.origin.y + shell.size.height - gpui::px(10.),
        );
        cx.simulate_click(corner, Modifiers::default());
        cx.run_until_parked();
        assert!(cx.debug_bounds("picture-viewer").is_none());
    }

    #[gpui::test]
    fn copy_puts_the_shown_picture_on_the_clipboard(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        mock.serve_public("https://media.example.test/turtle.png", TURTLE.to_vec());
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        mock.agent_posts(
            SurfaceId(1),
            AgentId(1),
            "![A turtle](https://media.example.test/turtle.png)",
        );
        while mock.step() {}
        cx.run_until_parked();
        let raw = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if let Author::Agent(_) = message.author {
                    let MessageId(raw) = message.id;
                    found = Some(raw);
                }
            }
            found.expect("the post arrived")
        });
        let picture: &'static str = format!("message-{raw}-md-picture").leak();
        click(cx, picture);
        click(cx, "viewer-copy");
        let clipboard = cx
            .read_from_clipboard()
            .expect("the clipboard holds something");
        let mut copied = None;
        for entry in clipboard.entries() {
            match entry {
                ClipboardEntry::Image(image) => copied = Some(image.bytes.clone()),
                ClipboardEntry::String(_) => {}
                ClipboardEntry::ExternalPaths(_) => {}
            }
        }
        assert_eq!(copied.as_deref(), Some(TURTLE));
    }

    #[gpui::test]
    fn an_uploaded_picture_opens_in_the_viewer_and_a_file_does_not(cx: &mut TestAppContext) {
        let (mock, state) = loaded(cx);
        let built = state.clone();
        let (_shell, cx) = cx.add_window_view(move |window, cx| Shell::new(built, window, cx));
        cx.run_until_parked();
        state.update(cx, |state, cx| {
            state
                .send_draft(
                    Draft {
                        body: "look".to_string(),
                        addressed: None,
                        files: vec![
                            Picked {
                                name: "turtle.png".to_string(),
                                bytes: TURTLE.to_vec(),
                            },
                            Picked {
                                name: "notes.txt".to_string(),
                                bytes: b"first line".to_vec(),
                            },
                        ],
                    },
                    cx,
                )
                .expect("the post goes out")
        });
        cx.run_until_parked();
        play(&mock, cx);
        let (message, picture, notes) = state.read_with(cx, |state, _cx| {
            let mut found = None;
            for message in state.messages() {
                if message.attachments.len() == 2 {
                    found = Some((
                        message.id,
                        message.attachments[0].id,
                        message.attachments[1].id,
                    ));
                }
            }
            found.expect("the post arrived with its files")
        });
        let MessageId(message) = message;
        let tuclaw_core::model::FileId(picture) = picture;
        let tuclaw_core::model::FileId(notes) = notes;
        let notes: &'static str = format!("message-{message}-file-{notes}").leak();
        click(cx, notes);
        assert!(cx.debug_bounds("picture-viewer").is_none());
        let picture: &'static str = format!("message-{message}-file-{picture}").leak();
        click(cx, picture);
        assert!(cx.debug_bounds("picture-viewer").is_some());
        assert!(cx.debug_bounds("viewer-open").is_some());
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(cx.debug_bounds("picture-viewer").is_none());
    }
}
