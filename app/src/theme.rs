use std::cell::Cell;

use gpui::{App, Hsla, Rgba, Window, WindowAppearance, rgb, rgba};
use gpui_kit::component::{Theme, ThemeMode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Light,
    Dark,
}

impl From<WindowAppearance> for Mode {
    fn from(appearance: WindowAppearance) -> Mode {
        match appearance {
            WindowAppearance::Light | WindowAppearance::VibrantLight => Mode::Light,
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Mode::Dark,
        }
    }
}

thread_local! {
    static MODE: Cell<Mode> = const { Cell::new(Mode::Light) };
}

pub fn mode() -> Mode {
    MODE.get()
}

pub fn set(mode: Mode, cx: &mut App) {
    MODE.set(mode);
    let kit = match mode {
        Mode::Light => ThemeMode::Light,
        Mode::Dark => ThemeMode::Dark,
    };
    Theme::change(kit, None, cx);
    Theme::update(cx, |kit| kit.popover = raised());
}

pub fn follow_system(window: &mut Window, cx: &mut App) {
    set(Mode::from(window.appearance()), cx);
    window
        .observe_window_appearance(|window, cx| set(Mode::from(window.appearance()), cx))
        .detach();
}

fn tone(light: Rgba, dark: Rgba) -> Hsla {
    match mode() {
        Mode::Light => light.into(),
        Mode::Dark => dark.into(),
    }
}

pub fn window() -> Hsla {
    tone(rgb(0xf6f4f1), rgb(0x1b1a18))
}

pub fn card() -> Hsla {
    tone(rgb(0xfffefd), rgb(0x242220))
}

pub fn raised() -> Hsla {
    tone(rgb(0xffffff), rgb(0x2e2c29))
}

pub fn pressed() -> Hsla {
    tone(rgb(0xffffff), rgba(0xffffff24))
}

pub fn sunken() -> Hsla {
    tone(rgba(0x0000000d), rgba(0xffffff0f))
}

pub fn inline_code() -> Hsla {
    tone(rgb(0xf5f5f5), rgba(0xffffff17))
}

pub fn border() -> Hsla {
    tone(rgba(0x0000001a), rgba(0xffffff1f))
}

pub fn hairline() -> Hsla {
    tone(rgba(0x00000014), rgba(0xffffff14))
}

pub fn shadow() -> Hsla {
    tone(rgba(0x1e1c1a38), rgba(0x00000073))
}

pub fn text_primary() -> Hsla {
    tone(rgb(0x1c1b19), rgb(0xece8e2))
}

pub fn text_secondary() -> Hsla {
    tone(rgb(0x6f6a64), rgb(0xb0aaa2))
}

pub fn text_muted() -> Hsla {
    tone(rgb(0xa5a09a), rgb(0x989289))
}

pub fn text_label() -> Hsla {
    tone(rgb(0x8d887f), rgb(0xa39d94))
}

pub fn voice_card() -> Hsla {
    tone(rgb(0xf7f5f2), rgb(0x2b2926))
}

pub fn ink_soft() -> Hsla {
    tone(rgb(0x57534e), rgb(0xcbc5bd))
}

pub fn wave_rest() -> Hsla {
    tone(rgb(0xc4bfb8), rgb(0x69635c))
}

pub fn failure_tint() -> Hsla {
    tone(rgba(0xb45c3c14), rgba(0xe28c6b1f))
}

pub fn field() -> Hsla {
    tone(rgba(0xffffff99), rgba(0xffffff0a))
}

pub fn selection() -> Hsla {
    tone(rgba(0x00000012), rgba(0xffffff17))
}

pub fn badge() -> Hsla {
    rgb(0x26241f).into()
}

pub fn chip_text() -> Hsla {
    rgb(0xffffff).into()
}

pub fn accent() -> Hsla {
    tone(rgb(0xb45c3c), rgb(0xe28c6b))
}

pub fn accent_fill() -> Hsla {
    rgb(0xb45c3c).into()
}

pub fn thumb() -> Hsla {
    rgb(0xffffff).into()
}

pub fn undo() -> Hsla {
    tone(rgb(0xe0a33a), rgb(0x8a5a12))
}

pub fn accent_wash() -> Hsla {
    tone(rgba(0xb45c3c0f), rgba(0xe28c6b14))
}

pub fn accent_soft() -> Hsla {
    tone(rgba(0xb45c3c1f), rgba(0xe28c6b29))
}

pub fn text_selection() -> Hsla {
    tone(rgba(0xb45c3c40), rgba(0xe28c6b52))
}

pub fn scrim() -> Hsla {
    tone(rgba(0xfffefdd9), rgba(0x242220e0))
}

pub fn activity() -> Hsla {
    rgb(0x5c6975).into()
}

pub fn status_idle() -> Hsla {
    tone(rgb(0x4ba36a), rgb(0x5cb87c))
}

pub fn system_chip() -> Hsla {
    tone(rgb(0x4ba36a), rgb(0x3d7f54))
}

pub fn status_busy() -> Hsla {
    tone(rgb(0xe0a33a), rgb(0xe5ae4d))
}

pub fn agent_chip(index: usize) -> Hsla {
    let tones = [
        rgb(0x6b7663).into(),
        rgb(0x76605b).into(),
        rgb(0x5c6975).into(),
        tone(rgb(0x3e4954), rgb(0x566472)),
    ];
    tones[index % tones.len()]
}

pub fn automation_wash() -> Hsla {
    tone(rgba(0x4ba36a1a), rgba(0x5cb87c26))
}

pub fn automation_ink() -> Hsla {
    tone(rgb(0x3d7f54), rgb(0x83cb9b))
}

pub fn viewer_scrim() -> Hsla {
    rgba(0x141311f0).into()
}

pub fn viewer_bar() -> Hsla {
    rgba(0x302e2bf5).into()
}

pub fn viewer_text() -> Hsla {
    rgb(0xffffff).into()
}

pub fn viewer_ink() -> Hsla {
    rgba(0xffffffe0).into()
}

pub fn viewer_muted() -> Hsla {
    rgba(0xffffff8c).into()
}

pub fn viewer_faint() -> Hsla {
    rgba(0xffffff4d).into()
}

pub fn viewer_line() -> Hsla {
    rgba(0xffffff24).into()
}

pub fn viewer_hover() -> Hsla {
    rgba(0xffffff1f).into()
}

pub fn viewer_shadow() -> Hsla {
    rgba(0x00000059).into()
}

#[cfg(test)]
mod tests {
    use gpui::{Empty, TestAppContext, WindowAppearance};
    use gpui_kit::component::ActiveTheme;

    use super::*;

    fn luminance(color: Hsla) -> f32 {
        let color = color.to_rgb();
        let mut total = 0.;
        for (channel, weight) in [(color.r, 0.2126), (color.g, 0.7152), (color.b, 0.0722)] {
            let linear = if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            };
            total += linear * weight;
        }
        total
    }

    fn contrast(one: Hsla, other: Hsla) -> f32 {
        let (one, other) = (luminance(one), luminance(other));
        (one.max(other) + 0.05) / (one.min(other) + 0.05)
    }

    #[test]
    fn every_system_appearance_has_a_mode() {
        for (appearance, mode) in [
            (WindowAppearance::Light, Mode::Light),
            (WindowAppearance::VibrantLight, Mode::Light),
            (WindowAppearance::Dark, Mode::Dark),
            (WindowAppearance::VibrantDark, Mode::Dark),
        ] {
            assert_eq!(Mode::from(appearance), mode);
        }
    }

    #[gpui::test]
    fn a_window_takes_the_mode_of_its_appearance(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let light = card();
        cx.update(|cx| set(Mode::Dark, cx));
        assert_ne!(card(), light);
        assert!(cx.update(|cx| cx.theme().is_dark()));

        cx.add_window(|window, cx| {
            follow_system(window, cx);
            Empty
        });
        assert_eq!(card(), light);
        assert!(!cx.update(|cx| cx.theme().is_dark()));
    }

    #[gpui::test]
    fn dark_text_is_readable_on_every_surface(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        cx.update(|cx| set(Mode::Dark, cx));
        let mut faint = Vec::new();
        for (place, surface) in [
            ("window", window()),
            ("card", card()),
            ("raised", raised()),
            ("voice_card", voice_card()),
        ] {
            for (name, ink) in [
                ("text_primary", text_primary()),
                ("ink_soft", ink_soft()),
                ("text_secondary", text_secondary()),
                ("text_label", text_label()),
                ("text_muted", text_muted()),
                ("accent", accent()),
                ("automation_ink", automation_ink()),
            ] {
                if contrast(ink, surface) < 4.45 {
                    faint.push(format!("{name} on {place}"));
                }
            }
        }
        for (name, ink, fill) in [
            ("a count", chip_text(), accent_fill()),
            ("an activity count", chip_text(), activity()),
            ("the system avatar", chip_text(), system_chip()),
            ("a dark button", card(), text_primary()),
            ("Undo", undo(), text_primary()),
        ] {
            if contrast(ink, fill) < 4.45 {
                faint.push(name.to_string());
            }
        }
        cx.update(|cx| set(Mode::Light, cx));
        assert!(faint.is_empty(), "{faint:?}");
    }
}
