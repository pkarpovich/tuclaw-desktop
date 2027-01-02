pub mod agent_settings;
pub mod agents;
pub mod attention;
pub mod audio;
pub mod automation;
pub mod automations_panel;
pub mod automations_view;
pub mod card;
pub mod chain;
pub mod channel_panel;
pub mod channels_view;
pub mod composer;
pub mod control;
pub mod failure;
pub mod feed;
pub mod files;
pub mod form;
pub mod icon;
pub mod inspector;
pub mod invite;
pub mod link;
pub mod live;
pub mod local;
pub mod menu;
pub mod message;
pub mod notify;
pub mod people;
pub mod picture;
pub mod pictures;
pub mod plain;
pub mod profile_panel;
pub mod rail;
pub mod recorder;
pub mod rich;
pub mod runlog;
pub mod search;
pub mod settings_panel;
pub mod shell;
pub mod sidebar;
pub mod stamp;
pub mod state;
#[cfg(test)]
mod testing;
pub mod theme;
pub mod viewer;

use gpui::{
    App, AppContext, Bounds, Task, TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, px,
    size,
};
use gpui_kit::base::Root;

use failure::Startup;
use link::Config;
use shell::Shell;
use stamp::Stamp;

pub fn run() {
    let startup = failure::start(Config::from_env());
    gpui_platform::application()
        .with_assets(icon::Icons)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            menu::install(cx);
            composer::bind_keys(cx);
            feed::bind_keys(cx);
            viewer::bind_keys(cx);
            shell::bind_keys(cx);
            let bounds = Bounds::centered(None, size(px(1280.), px(820.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: None,
                    appears_transparent: true,
                    traffic_light_position: Some(shell::traffic_light_position()),
                }),
                ..Default::default()
            };
            match startup {
                Startup::Ready(state) => {
                    let state = cx.new(|_| *state);
                    state.update(cx, |state, cx| state.start(cx));
                    notify::attach(&state, notify::system(), cx);
                    let opening = cx.open_window(options, |window, cx| {
                        theme::follow_system(window, cx);
                        let shell = cx.new(|cx| {
                            Shell::new(state, window, cx).with_stamp(Stamp::of_preview())
                        });
                        cx.new(|cx| Root::new(shell, window, cx))
                    });
                    show(opening, cx);
                }
                Startup::Failed(view) => {
                    let opening = cx.open_window(options, |window, cx| {
                        theme::follow_system(window, cx);
                        cx.new(|_| view)
                    });
                    show(opening, cx);
                }
            }
            cx.activate(true);
        });
}

fn show<V: 'static>(opening: Task<anyhow::Result<WindowHandle<V>>>, cx: &mut App) {
    cx.spawn(async move |_| {
        opening.await.expect("failed to open window");
    })
    .detach();
}
