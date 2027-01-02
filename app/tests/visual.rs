use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyWindowHandle, AppContext, Entity, HeadlessAppContext, Size, px};
use image::{Rgba, RgbaImage};
use time::macros::datetime;
use tuclaw_core::model::{ChannelId, MessageId};
use tuclaw_core::v3::{AgentId, Chain, Client, MockTransport, Pace, Scenario, SurfaceId};
use tuclaw_desktop::audio::RodioSpeaker;
use tuclaw_desktop::chain::ChainKey;
use tuclaw_desktop::files::Picked;
use tuclaw_desktop::icon::Icons;
use tuclaw_desktop::link::Source;
use tuclaw_desktop::local;
use tuclaw_desktop::runlog::Disclosure;
use tuclaw_desktop::shell::Shell;
use tuclaw_desktop::state::{AppState, Draft};
use tuclaw_desktop::theme;

const WIDTH: f32 = 1280.;
const HEIGHT: f32 = 820.;
const CHANNEL_TOLERANCE: u8 = 24;
const PIXEL_BUDGET: f64 = 0.002;

struct Stage {
    state: Entity<AppState>,
    mock: MockTransport,
    cx: HeadlessAppContext,
}

impl Stage {
    fn new() -> Stage {
        let platform = gpui_platform::current_platform(true);
        let mut cx = HeadlessAppContext::with_platform(
            platform.text_system(),
            Arc::new(Icons),
            gpui_platform::current_headless_renderer,
        );
        cx.update(gpui_kit::init);
        cx.update(|cx| theme::set(theme::Mode::Light, cx));
        let mock = MockTransport::new(Scenario::default(), Pace::Stepped);
        let client = Client::mock(&mock);
        let state = cx.update(|cx| {
            cx.new(|_| AppState::new(client, Source::Mock, Box::new(RodioSpeaker::default())))
        });
        cx.update(|cx| state.update(cx, |state, cx| state.start(cx)));
        cx.run_until_parked();
        mock.pump_control();
        cx.run_until_parked();
        Stage { state, mock, cx }
    }

    fn channel(&mut self, name: &str) -> ChannelId {
        let mut found = None;
        self.cx.update(|cx| {
            for channel in self.state.read(cx).channels() {
                if channel.name == name {
                    found = Some(channel.id);
                }
            }
        });
        found.unwrap_or_else(|| panic!("no channel named {name}"))
    }

    fn select(&mut self, name: &str) {
        let channel = self.channel(name);
        let state = self.state.clone();
        self.cx
            .update(|cx| state.update(cx, |state, cx| state.select(channel, cx)));
        self.settle();
    }

    fn update(&mut self, f: impl FnOnce(&mut AppState, &mut gpui::Context<AppState>)) {
        let state = self.state.clone();
        self.cx.update(|cx| state.update(cx, f));
        self.settle();
    }

    fn deliver(&mut self) {
        while self.mock.step() {}
        self.settle();
    }

    fn settle(&mut self) {
        self.cx.run_until_parked();
    }

    fn open(&mut self) -> AnyWindowHandle {
        let state = self.state.clone();
        let window = self
            .cx
            .open_window(
                Size {
                    width: px(WIDTH),
                    height: px(HEIGHT),
                },
                move |window, cx| cx.new(|cx| Shell::new(state, window, cx)),
            )
            .expect("the window opens");
        self.settle();
        window.into()
    }

    fn click(&mut self, window: AnyWindowHandle, x: f32, y: f32) -> Result<(), String> {
        let position = gpui::point(px(x), px(y));
        let down = gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        };
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position,
            modifiers: gpui::Modifiers::default(),
            click_count: 1,
        };
        self.cx
            .update_window(window, |_, window, cx| {
                window.dispatch_event(gpui::InputEvent::to_platform_input(down), cx);
                window.dispatch_event(gpui::InputEvent::to_platform_input(up), cx);
            })
            .map_err(|error| error.to_string())?;
        self.settle();
        Ok(())
    }

    fn scroll(&mut self, window: AnyWindowHandle, x: f32, y: f32, up: f32) -> Result<(), String> {
        let event = gpui::ScrollEvent {
            position: gpui::point(px(x), px(y)),
            delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(up))),
            ..Default::default()
        };
        self.cx
            .update_window(window, |_, window, cx| {
                window.dispatch_event(gpui::InputEvent::to_platform_input(event), cx);
            })
            .map_err(|error| error.to_string())?;
        self.settle();
        Ok(())
    }

    fn type_text(&mut self, window: AnyWindowHandle, text: &str) -> Result<(), String> {
        for letter in text.chars() {
            let key = gpui::Keystroke {
                key: letter.to_string(),
                key_char: Some(letter.to_string()),
                ..Default::default()
            };
            self.cx
                .update_window(window, |_, window, cx| {
                    window.dispatch_keystroke(key, cx);
                })
                .map_err(|error| error.to_string())?;
        }
        self.settle();
        Ok(())
    }

    fn wait(&mut self, duration: Duration) {
        self.cx.advance_clock(duration);
        self.settle();
    }

    fn shot(&mut self, window: AnyWindowHandle) -> RgbaImage {
        self.cx
            .update_window(window, |_, window, _cx| window.refresh())
            .expect("the window is open");
        self.settle();
        self.cx
            .capture_screenshot(window)
            .expect("the frame renders")
    }

    fn counts(&mut self, name: &str) -> (usize, usize, bool) {
        let channel = self.channel(name);
        let mut counts = None;
        self.cx.update(|cx| {
            for candidate in self.state.read(cx).channels() {
                if candidate.id == channel {
                    counts = Some((candidate.unread, candidate.replies, candidate.marked));
                }
            }
        });
        counts.expect("the channel exists")
    }
}

type Scene = fn() -> Result<Vec<(&'static str, RgbaImage)>, String>;

fn away_from_general() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.update(|state, cx| state.set_window_active(false, cx));
    stage.mock.agent_posts(
        SurfaceId(1),
        AgentId(1),
        "The air will be clean tonight, PM2.5 stays under 15.",
    );
    stage.mock.automation_posts(
        SurfaceId(1),
        AgentId(2),
        "Weekly digest: two new releases are out.",
    );
    stage
        .mock
        .agent_posts(SurfaceId(3), AgentId(2), "The living room lights are off.");
    stage.deliver();
    stage.update(|state, cx| state.set_window_active(true, cx));
    let unread = stage.shot(window);
    let (general, replies, _marked) = stage.counts("General");
    if (general, replies) != (2, 1) {
        return Err(format!(
            "General before reading: {general} unread, {replies} replies, expected 2 and 1"
        ));
    }
    stage.wait(Duration::from_secs(3));
    let read = stage.shot(window);
    let (general, replies, _marked) = stage.counts("General");
    if (general, replies) != (0, 0) {
        return Err(format!(
            "General after three seconds on screen: {general} unread, {replies} replies, expected none"
        ));
    }
    Ok(vec![("general-unread", unread), ("general-read", read)])
}

fn scrolled_up() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.update(|state, _cx| state.set_following(false));
    stage
        .mock
        .agent_posts(SurfaceId(1), AgentId(1), "Done, the file is on the NAS.");
    stage.deliver();
    let shot = stage.shot(window);
    let (general, replies, _marked) = stage.counts("General");
    if (general, replies) != (1, 1) {
        return Err(format!(
            "General scrolled up: {general} unread, {replies} replies, expected 1 and 1"
        ));
    }
    Ok(vec![("general-pill", shot)])
}

fn automations() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("Magnet Feed");
    let window = stage.open();
    stage.update(|state, cx| state.open_automations(cx));
    Ok(vec![("magnet-automations", stage.shot(window))])
}

fn quoted_reply() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.mock.agent_posts(
        SurfaceId(1),
        AgentId(1),
        "Steven answered on Friday:\n\n> Also, everything urgent for this week is done. If you want something else in work, mark those tickets with the urgent flag.\n\nNothing to repeat; one note about the flags is enough.",
    );
    stage.deliver();
    Ok(vec![("general-quote", stage.shot(window))])
}

fn open_chain() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    let mut anchor = None;
    stage.cx.update(|cx| {
        anchor = stage
            .state
            .read(cx)
            .messages()
            .last()
            .map(|message| message.id);
    });
    let Some(MessageId(anchor)) = anchor else {
        return Err("General has no messages".into());
    };
    let step = |id: i64,
                parent: Option<i64>,
                agent: i64,
                surface: i64,
                state: &str,
                outcome: Option<&str>,
                asked: &str,
                ended: Option<&str>| {
        serde_json::json!({
            "id": id, "parent_id": parent, "kind": if parent.is_some() { "agent" } else { "user" },
            "agent_id": agent, "customer_agent_id": parent.map(|_| 1), "surface_id": surface,
            "question_message_id": null, "state": state, "outcome": outcome,
            "created_at": asked, "finished_at": ended
        })
    };
    let chain: Chain = serde_json::from_value(serde_json::json!({
        "id": 900, "surface_id": 1, "message_id": anchor, "kind": "user", "state": "open",
        "seq": 1, "created_at": "2026-10-03T15:57:00Z", "finished_at": null,
        "steps": [
            step(900, None, 1, 1, "waiting", None, "2026-10-03T15:57:00Z", None),
            step(901, Some(900), 2, 3, "done", Some("answered"), "2026-10-03T15:57:10Z", Some("2026-10-03T15:57:50Z")),
            step(902, Some(900), 3, 3, "done", Some("silent"), "2026-10-03T15:57:20Z", Some("2026-10-03T15:57:32Z")),
            step(903, Some(900), 4, 3, "open", None, "2026-10-03T15:59:10Z", None),
        ]
    }))
    .map_err(|error| error.to_string())?;
    stage.mock.update_chain(chain);
    stage.settle();
    stage.update(|state, cx| state.toggle(Disclosure::Chain(ChainKey(900)), cx));
    let mut drawn = false;
    stage.cx.update(|cx| {
        drawn = stage
            .state
            .read(cx)
            .chain_under(MessageId(anchor))
            .is_some();
    });
    if !drawn {
        return Err("the chain is not under its message".into());
    }
    Ok(vec![("general-chain", stage.shot(window))])
}

fn files() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    let shot = Picked {
        name: "Screenshot 2026-12-01.png".to_string(),
        bytes: include_bytes!("../../core/testdata/v3/media/avatar_agent.png").to_vec(),
    };
    let invoice = Picked {
        name: "invoice.pdf".to_string(),
        bytes: b"%PDF-1.7 invoice".repeat(5_800),
    };
    let mut sent = Ok(());
    stage.update(|state, cx| {
        sent = state.send_draft(
            Draft {
                body: "what is on the screenshot and in the invoice?".to_string(),
                addressed: None,
                files: vec![shot, invoice],
            },
            cx,
        );
    });
    sent.map_err(|error| error.to_string())?;
    stage.mock.pump_control();
    let mut arrived = false;
    while !arrived && stage.mock.step() {
        stage.settle();
        stage.cx.update(|cx| {
            for message in stage.state.read(cx).messages() {
                if message.attachments.len() == 2 {
                    arrived = true;
                }
            }
        });
    }
    if !arrived {
        return Err("the post with files did not arrive".into());
    }
    stage.wait(Duration::from_millis(200));
    Ok(vec![("general-files", stage.shot(window))])
}

fn dragging_files() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    let entered = gpui::FileDropEvent::Entered {
        position: gpui::point(gpui::px(700.), gpui::px(400.)),
        paths: gpui::ExternalPaths(
            vec![
                std::path::PathBuf::from("/Users/me/Desktop/Screenshot 2026-12-01.png"),
                std::path::PathBuf::from("/Users/me/Downloads/report.csv"),
            ]
            .into(),
        ),
    };
    stage
        .cx
        .update_window(window, |_, window, cx| {
            window.dispatch_event(gpui::InputEvent::to_platform_input(entered), cx);
        })
        .map_err(|error| error.to_string())?;
    stage.settle();
    Ok(vec![("general-dragging", stage.shot(window))])
}

fn channel_settings() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    let general = stage.channel("General");
    stage.update(|state, cx| state.open_channel_settings(general, cx));
    let panel = stage.shot(window);
    stage.click(window, 1204., 337.)?;
    stage.click(window, 1081., 437.)?;
    let adding = stage.shot(window);
    stage.click(window, 1211., 478.)?;
    let mut wired = false;
    stage.cx.update(|cx| {
        for surface in stage.state.read(cx).surfaces() {
            if surface.id == SurfaceId(1) {
                for wiring in &surface.agents {
                    if wiring.agent_id == AgentId(2) {
                        wired = true;
                    }
                }
            }
        }
    });
    if !wired {
        return Err("Add did not wire Home to General".to_string());
    }
    Ok(vec![
        ("general-channel-settings", panel),
        ("general-adding-agent", adding),
    ])
}

fn many_unread() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("Smart Home");
    let window = stage.open();
    stage.update(|state, cx| state.set_window_active(false, cx));
    for step in 1..=12 {
        stage.mock.agent_posts(
            SurfaceId(1),
            AgentId(1),
            &format!(
                "Step {step} of the migration is done: the service restarted, its health check passed and the logs are clean."
            ),
        );
    }
    stage.deliver();
    let (before, _replies, _marked) = stage.counts("General");
    if before != 12 {
        return Err(format!(
            "General before opening: {before} unread, expected 12"
        ));
    }
    stage.update(|state, cx| state.set_window_active(true, cx));
    stage.select("General");
    stage.wait(Duration::from_secs(3));
    let (after, _replies, _marked) = stage.counts("General");
    if after == 0 || after >= 12 {
        return Err(format!(
            "General three seconds after opening: {after} unread, expected the top ones read and the rest still unread"
        ));
    }
    Ok(vec![("general-many-unread", stage.shot(window))])
}

fn marked_unread() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    let home = stage.channel("Smart Home");
    stage.update(|state, cx| state.mark_unread(home, cx));
    let shot = stage.shot(window);
    let (_unread, _replies, marked) = stage.counts("Smart Home");
    if !marked {
        return Err("Smart Home is not marked unread".to_string());
    }
    Ok(vec![("sidebar-marked", shot)])
}

fn sidebar_activity() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.mock.automation_posts(
        SurfaceId(3),
        AgentId(2),
        "Nightly check: all lights are off.",
    );
    stage
        .mock
        .automation_posts(SurfaceId(3), AgentId(2), "Nightly check: doors are locked.");
    stage.deliver();
    let shot = stage.shot(window);
    let (unread, replies, _marked) = stage.counts("Smart Home");
    if (unread, replies) != (2, 0) {
        return Err(format!(
            "Smart Home after two automation posts: {unread} unread, {replies} replies, expected 2 and 0"
        ));
    }
    Ok(vec![("sidebar-activity", shot)])
}

fn suggested_replies() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.mock.agent_suggests(
        SurfaceId(1),
        AgentId(1),
        "Verity is on at 21:50 in Sala 5. Shall I book two seats?",
        &["Book two", "Just one", "Skip"],
    );
    stage.deliver();
    let open = stage.shot(window);
    let mut answer = None;
    stage.cx.update(|cx| {
        for message in stage.state.read(cx).messages() {
            if message.suggestions.is_some() {
                answer = Some(message.id);
            }
        }
    });
    let Some(answer) = answer else {
        return Err("the answer has no suggested replies".to_string());
    };
    stage.update(|state, cx| state.choose_reply(answer, "Just one".to_string(), cx));
    stage.mock.pump_control();
    stage.deliver();
    Ok(vec![
        ("general-replies-open", open),
        ("general-replies-chosen", stage.shot(window)),
    ])
}

fn reply_and_mention() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.mock.agent_posts(
        SurfaceId(1),
        AgentId(1),
        "I asked @magnet_feed for the weekly list; it will answer here.",
    );
    stage.deliver();
    let mut quoted = None;
    stage.cx.update(|cx| {
        let messages = stage.state.read(cx).messages();
        quoted = messages
            .get(messages.len().saturating_sub(3))
            .map(|message| message.id);
    });
    let Some(quoted) = quoted else {
        return Err("General has no messages".to_string());
    };
    stage.update(|state, cx| state.start_reply(quoted, cx));
    let replying = stage.shot(window);
    stage.update(|state, cx| {
        state
            .send("And the morning summary?".to_string(), cx)
            .map_err(|error| error.to_string())
            .ok();
    });
    stage.mock.pump_control();
    stage.deliver();
    Ok(vec![
        ("general-replying", replying),
        ("general-reply-quote", stage.shot(window)),
    ])
}

fn selected_text() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage
        .cx
        .update_window(window, |_, window, _cx| window.activate_window())
        .map_err(|error| error.to_string())?;
    stage.settle();
    stage
        .cx
        .update_window(window, |_, window, cx| {
            for key in [
                "h", "e", "l", "l", "o", "space", "t", "h", "e", "r", "e", "cmd-a",
            ] {
                let keystroke = gpui::Keystroke::parse(key).expect("the keystroke parses");
                window.dispatch_keystroke(keystroke, cx);
            }
        })
        .map_err(|error| error.to_string())?;
    stage.settle();
    let shot = stage.shot(window);
    let mut tinted = 0usize;
    let top = shot.height().saturating_sub(240);
    for (_, y, pixel) in shot.enumerate_pixels() {
        let Rgba([r, _, b, _]) = *pixel;
        if y >= top && r >= 220 && r.saturating_sub(b) >= 20 {
            tinted += 1;
        }
    }
    if tinted < 2000 {
        return Err(format!(
            "the selected text in the composer has {tinted} accent-tinted pixels"
        ));
    }
    Ok(vec![("general-selected-text", shot)])
}

fn reading_older() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage.scroll(window, 800., 400., 900.)?;
    let before = stage.shot(window);
    stage
        .mock
        .agent_posts(SurfaceId(1), AgentId(1), "Done, the file is on the NAS.");
    stage.deliver();
    let after = stage.shot(window);
    let mut moved = 0usize;
    for y in 200..1300 {
        for x in 600..2500 {
            if before.get_pixel(x, y) != after.get_pixel(x, y) {
                moved += 1;
            }
        }
    }
    if moved > 0 {
        return Err(format!(
            "the feed moved under a reader scrolled up: {moved} pixels changed"
        ));
    }
    Ok(vec![("general-reading-older", after)])
}

fn pinned_agent() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let window = stage.open();
    stage
        .mock
        .pin(SurfaceId(1), AgentId(3), datetime!(2026-10-03 16:24 UTC));
    stage.deliver();
    let row = stage.shot(window);
    stage.click(window, 378., 692.)?;
    Ok(vec![
        ("general-pinned-agent", row),
        ("general-pinned-agent-menu", stage.shot(window)),
    ])
}

fn search() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    let quiet = stage.channel("Magnet Feed");
    let ChannelId(quiet) = quiet;
    let general = SurfaceId(1);
    let media = SurfaceId(quiet as _);
    stage.mock.agent_posts(
        media,
        AgentId(2),
        "Chanterelle recipe for tonight: creamy pasta.\n\n1. Fry 300 g of mushrooms for 6 minutes.\n2. Add 200 ml of cream and thyme.\n3. Stir in the pasta after 4 minutes.",
    );
    stage.deliver();
    for index in 1..=80 {
        stage
            .mock
            .agent_posts(media, AgentId(2), &format!("Release {index} is out."));
    }
    stage.mock.agent_posts(
        general,
        AgentId(1),
        "Shopping list for Saturday: the recipes need 400 g of chanterelles, cream and thyme, so be at the market before 11:00.",
    );
    stage.deliver();
    stage.select("General");
    let window = stage.open();
    stage.click(window, 1199., 24.)?;
    stage.type_text(window, "recipe chanterelles")?;
    stage.wait(Duration::from_millis(250));
    let results = stage.shot(window);
    stage.click(window, 460., 170.)?;
    stage.shot(window);
    stage.wait(Duration::from_millis(50));
    let opened = stage.shot(window);
    let mut detached = false;
    let state = stage.state.clone();
    stage
        .cx
        .update(|cx| detached = state.read(cx).is_detached());
    if !detached {
        return Err("the second result did not open at an old message".to_string());
    }
    Ok(vec![("search-results", results), ("search-opened", opened)])
}

fn inviting_an_agent() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("General");
    let general = stage.channel("General");
    let window = stage.open();
    stage.update(|state, cx| state.open_invites(general, cx));
    stage.update(|state, cx| state.create_invite(cx));
    stage.update(|state, cx| state.create_invite(cx));
    stage.mock.guest_joins(SurfaceId(1), "hub");
    stage.deliver();
    stage.click(window, 460., 24.)?;
    stage.update(|state, cx| state.create_invite(cx));
    Ok(vec![("general-inviting", stage.shot(window))])
}

fn turning_dark() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.select("Magnet Feed");
    let window = stage.open();
    stage.type_text(window, "hello there")?;
    stage
        .cx
        .update_window(window, |_, window, cx| {
            window.activate_window();
            window.dispatch_keystroke(
                gpui::Keystroke::parse("cmd-a").expect("the keystroke parses"),
                cx,
            );
        })
        .map_err(|error| error.to_string())?;
    stage.settle();
    let light = stage.shot(window);
    stage.cx.update(|cx| theme::set(theme::Mode::Dark, cx));
    stage.settle();
    let dark = stage.shot(window);
    let mut bright = 0usize;
    for pixel in dark.pixels() {
        let Rgba([r, g, b, _]) = *pixel;
        if r > 200 && g > 200 && b > 200 {
            bright += 1;
        }
    }
    let share = bright as f64 / f64::from(dark.width() * dark.height());
    if share > 0.05 {
        return Err(format!("{share:.3} of the dark window is still bright"));
    }
    stage.cx.update(|cx| theme::set(theme::Mode::Light, cx));
    stage.settle();
    if stage.shot(window) != light {
        return Err("the window does not come back to its light colours".to_string());
    }
    stage.cx.update(|cx| theme::set(theme::Mode::Dark, cx));
    stage.update(|state, cx| state.open_automations(cx));
    let automations = stage.shot(window);
    Ok(vec![
        ("dark-magnet", dark),
        ("dark-magnet-automations", automations),
    ])
}

fn dark_settings() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.cx.update(|cx| theme::set(theme::Mode::Dark, cx));
    stage.select("General");
    let window = stage.open();
    let general = stage.channel("General");
    stage.update(|state, cx| state.open_channel_settings(general, cx));
    Ok(vec![("dark-channel-settings", stage.shot(window))])
}

fn dark_table() -> Result<Vec<(&'static str, RgbaImage)>, String> {
    let mut stage = Stage::new();
    stage.cx.update(|cx| theme::set(theme::Mode::Dark, cx));
    stage.select("General");
    let window = stage.open();
    stage.mock.agent_posts(
        SurfaceId(1),
        AgentId(1),
        "Run `mise run preview` on the Mac.\n\n| Service | State |\n|---|---|\n| Plex | running |\n| Backup | done |\n\n```sh\ndocker compose up -d\n```",
    );
    stage.deliver();
    Ok(vec![("dark-table", stage.shot(window))])
}

const SCENES: [(&str, Scene); 21] = [
    ("turning dark", turning_dark),
    ("dark table", dark_table),
    ("dark settings", dark_settings),
    ("inviting an agent", inviting_an_agent),
    ("search", search),
    ("away from General", away_from_general),
    ("scrolled up", scrolled_up),
    ("automations", automations),
    ("marked unread", marked_unread),
    ("quoted reply", quoted_reply),
    ("sidebar activity", sidebar_activity),
    ("suggested replies", suggested_replies),
    ("reply and mention", reply_and_mention),
    ("open chain", open_chain),
    ("files", files),
    ("dragging files", dragging_files),
    ("many unread", many_unread),
    ("channel settings", channel_settings),
    ("selected text", selected_text),
    ("reading older", reading_older),
    ("pinned agent", pinned_agent),
];

fn baselines() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("visual")
}

fn output() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("target")
        .join("visual")
}

fn compare(name: &str, actual: &RgbaImage, update: bool) -> Result<(), String> {
    let baseline = baselines().join(format!("{name}.png"));
    if update {
        actual
            .save(&baseline)
            .map_err(|error| format!("{name}: cannot write the baseline: {error}"))?;
        return Ok(());
    }
    let expected = image::open(&baseline)
        .map_err(|error| {
            format!(
                "{name}: no baseline at {} ({error}); run with UPDATE_BASELINE=1",
                baseline.display()
            )
        })?
        .to_rgba8();
    if expected.dimensions() != actual.dimensions() {
        save_failure(name, actual, None);
        return Err(format!(
            "{name}: {:?} instead of {:?}",
            actual.dimensions(),
            expected.dimensions()
        ));
    }
    let mut diff = RgbaImage::new(actual.width(), actual.height());
    let mut differing = 0usize;
    for (x, y, pixel) in actual.enumerate_pixels() {
        let other = expected.get_pixel(x, y);
        let mut far = false;
        for channel in 0..4 {
            if pixel[channel].abs_diff(other[channel]) > CHANNEL_TOLERANCE {
                far = true;
            }
        }
        if far {
            differing += 1;
            diff.put_pixel(x, y, Rgba([220, 40, 40, 255]));
        } else {
            let Rgba([r, g, b, _]) = *pixel;
            let grey = ((u16::from(r) + u16::from(g) + u16::from(b)) / 3) as u8;
            diff.put_pixel(x, y, Rgba([grey, grey, grey, 60]));
        }
    }
    let total = f64::from(actual.width()) * f64::from(actual.height());
    let share = differing as f64 / total;
    if share > PIXEL_BUDGET {
        save_failure(name, actual, Some(&diff));
        return Err(format!(
            "{name}: {differing} pixels ({:.2}%) differ from the baseline; see {}",
            share * 100.,
            output().display()
        ));
    }
    Ok(())
}

fn save_failure(name: &str, actual: &RgbaImage, diff: Option<&RgbaImage>) {
    let directory = output();
    std::fs::create_dir_all(&directory).ok();
    actual.save(directory.join(format!("{name}.png"))).ok();
    if let Some(diff) = diff {
        diff.save(directory.join(format!("{name}.diff.png"))).ok();
    }
}

fn main() {
    unsafe { std::env::set_var("TZ", "UTC") };
    local::fix_now(datetime!(2026-10-03 16:00 UTC));
    let update = std::env::var("UPDATE_BASELINE").is_ok_and(|value| value == "1");
    let filter = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    std::fs::create_dir_all(baselines()).expect("the baseline directory exists");
    let mut failures = Vec::new();
    let mut ran = 0;
    for (title, scene) in SCENES {
        if filter
            .as_deref()
            .is_some_and(|filter| !title.contains(filter))
        {
            continue;
        }
        ran += 1;
        match scene() {
            Ok(shots) => {
                for (name, shot) in shots {
                    if let Err(failure) = compare(name, &shot, update) {
                        failures.push(failure);
                    }
                }
            }
            Err(failure) => failures.push(format!("{title}: {failure}")),
        }
    }
    if failures.is_empty() {
        println!("visual: {ran} scenes passed");
        return;
    }
    for failure in &failures {
        eprintln!("visual: {failure}");
    }
    std::process::exit(1);
}
