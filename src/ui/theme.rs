//! Colours, fonts and the few shapes every view shares.

use std::borrow::Cow;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Theme, button::Button, button::ButtonVariants};
use gpui_kit::*;
use jiff::{Timestamp, tz::TimeZone};

pub const SANS: &str = "Inter";
pub const MONO: &str = "JetBrains Mono";
/// Height of a row in the side lists.
/// Below this width the graph needs the room more than its neighbours do.
pub fn narrow(window: &Window) -> bool {
    window.viewport_size().width < px(1200.)
}

pub const ITEM: Pixels = px(32.);

pub struct Palette {
    pub background: Rgba,
    pub panel: Rgba,
    pub raised: Rgba,
    pub line: Rgba,
    /// Between commits, fainter than `line`.
    pub row_line: Rgba,
    pub selected: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub faint: Rgba,
    pub accent: Rgba,
    pub primary: Rgba,
    pub warning: Rgba,
    pub passed: Rgba,
    pub danger: Rgba,
    pub danger_button: Rgba,
    pub lanes: [Rgba; 5],
    /// Background and text of the labels on commits.
    pub current_label: (Rgba, Rgba),
    pub branch_label: (Rgba, Rgba),
    pub tag_label: (Rgba, Rgba),
}

const fn hex(value: u32) -> Rgba {
    Rgba {
        r: ((value >> 16) & 255) as f32 / 255.,
        g: ((value >> 8) & 255) as f32 / 255.,
        b: (value & 255) as f32 / 255.,
        a: 1.,
    }
}

static DARK: Palette = Palette {
    background: hex(0x0f1214),
    panel: hex(0x14181b),
    raised: hex(0x1d2226),
    line: hex(0x272d32),
    row_line: hex(0x1a1f23),
    selected: hex(0x1b2938),
    text: hex(0xe6e9ec),
    muted: hex(0xa3abb3),
    faint: hex(0x8b949d),
    accent: hex(0x62adff),
    primary: hex(0x2468c4),
    warning: hex(0xf0a860),
    passed: hex(0x5ed0b2),
    danger: hex(0xff9d94),
    danger_button: hex(0xa83a32),
    lanes: [
        hex(0x62adff),
        hex(0xf0a860),
        hex(0xb8a1ff),
        hex(0x5ed0b2),
        hex(0xf08fb0),
    ],
    current_label: (hex(0x62adff), hex(0x08233f)),
    branch_label: (hex(0x20344a), hex(0xa9d1ff)),
    tag_label: (hex(0x3a2c1c), hex(0xf5c48c)),
};

static LIGHT: Palette = Palette {
    background: hex(0xffffff),
    panel: hex(0xf6f7f8),
    raised: hex(0xeceff1),
    line: hex(0xdde1e4),
    row_line: hex(0xeef0f2),
    selected: hex(0xe3eefb),
    text: hex(0x1a1e22),
    muted: hex(0x525b64),
    faint: hex(0x646d76),
    accent: hex(0x1f62ba),
    primary: hex(0x2468c4),
    warning: hex(0x8a5210),
    passed: hex(0x17705a),
    danger: hex(0xad332a),
    danger_button: hex(0xa83a32),
    lanes: [
        hex(0x2468c4),
        hex(0xb0660f),
        hex(0x7450c8),
        hex(0x17806a),
        hex(0xb83a6b),
    ],
    current_label: (hex(0x2468c4), hex(0xffffff)),
    branch_label: (hex(0xdbe9fa), hex(0x1b4f92)),
    tag_label: (hex(0xf8e6cf), hex(0x744309)),
};

pub fn palette(cx: &App) -> &'static Palette {
    if Theme::global(cx).is_dark() {
        &DARK
    } else {
        &LIGHT
    }
}

pub fn load_fonts(cx: &mut App) -> Result<()> {
    let fonts: [&'static [u8]; 5] = [
        include_bytes!("../../assets/fonts/Inter-Regular.otf"),
        include_bytes!("../../assets/fonts/Inter-Medium.otf"),
        include_bytes!("../../assets/fonts/Inter-SemiBold.otf"),
        include_bytes!("../../assets/fonts/JetBrainsMono-Regular.ttf"),
        include_bytes!("../../assets/fonts/JetBrainsMono-Medium.ttf"),
    ];
    let fonts = fonts.into_iter().map(Cow::Borrowed).collect();
    cx.text_system().add_fonts(fonts)
}

/// Follows the system's light or dark setting.
pub fn follow_system(window: &mut Window, cx: &mut App) {
    Theme::sync_system_appearance(Some(window), cx);
    let palette = palette(cx);
    Theme::update(cx, |theme| {
        theme.font_family = SANS.into();
        theme.font_size = px(13.5);
        theme.mono_font_family = MONO.into();
        theme.mono_font_size = px(13.5);
        theme.radius = px(6.);
        theme.radius_lg = px(8.);
        let editor = &mut std::sync::Arc::make_mut(&mut theme.highlight_theme).style;
        editor.editor_background = Some(palette.background.into());
        editor.editor_gutter_background = Some(palette.background.into());
        editor.editor_active_line = Some(palette.raised.into());
        let colors = &mut theme.colors;
        let set = |fields: &mut [&mut Hsla], color: Rgba| {
            for field in fields {
                **field = color.into();
            }
        };
        set(&mut [&mut colors.background], palette.background);
        set(
            &mut [&mut colors.foreground, &mut colors.popover_foreground],
            palette.text,
        );
        set(&mut [&mut colors.muted_foreground], palette.faint);
        set(&mut [&mut colors.border, &mut colors.input], palette.line);
        set(
            &mut [&mut colors.popover, &mut colors.sidebar],
            palette.panel,
        );
        set(
            &mut [
                &mut colors.accent,
                &mut colors.muted,
                &mut colors.secondary,
                &mut colors.button,
                &mut colors.button_secondary,
            ],
            palette.raised,
        );
        set(
            &mut [&mut colors.button_hover, &mut colors.secondary_hover],
            palette.line,
        );
        set(
            &mut [&mut colors.accent_foreground, &mut colors.button_foreground],
            palette.text,
        );
        set(
            &mut [&mut colors.ring, &mut colors.link, &mut colors.caret],
            palette.accent,
        );
        set(
            &mut [&mut colors.primary, &mut colors.button_primary],
            palette.primary,
        );
        set(
            &mut [
                &mut colors.primary_foreground,
                &mut colors.button_primary_foreground,
                &mut colors.button_danger_foreground,
            ],
            hex(0xffffff),
        );
        set(&mut [&mut colors.button_danger], palette.danger_button);
        set(&mut [&mut colors.danger], palette.danger);
        for (hover, base) in [
            (&mut colors.button_primary_hover, palette.primary),
            (&mut colors.button_primary_active, palette.primary),
            (&mut colors.button_danger_hover, palette.danger_button),
            (&mut colors.button_danger_active, palette.danger_button),
        ] {
            let base: Hsla = base.into();
            *hover = Hsla {
                l: base.l + 0.04,
                ..base
            };
        }
    });
}

pub fn icon(name: IconName, color: Rgba) -> Icon {
    Icon::new(name).size(px(15.)).text_color(color)
}

/// A quiet button for the top bar and small corners.
pub fn ghost(id: impl Into<ElementId>, name: IconName, label: &'static str) -> Button {
    Button::new(id).ghost().icon(name).label(label)
}

/// How long ago, in as few letters as possible.
pub fn age(seconds: i64) -> String {
    match seconds {
        ..60 => "now".into(),
        60..3_600 => format!("{}m", seconds / 60),
        3_600..86_400 => format!("{}h", seconds / 3_600),
        86_400..604_800 => format!("{}d", seconds / 86_400),
        604_800..5_184_000 => format!("{}w", seconds / 604_800),
        5_184_000..31_536_000 => format!("{}mo", seconds / 2_592_000),
        _ => format!("{}y", seconds / 31_536_000),
    }
}

pub fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs() as i64)
}

/// A date in the system's time zone, with today and yesterday by name.
pub fn date(time: i64, now: i64, zone: &TimeZone) -> String {
    let read = |time| {
        Some(
            Timestamp::from_second(time)
                .ok()?
                .to_zoned_datetime(zone.clone()),
        )
    };
    let Some((then, now)) = read(time).zip(read(now)) else {
        return String::new();
    };
    let clock = then.strftime("%H:%M");
    if then.date() == now.date() {
        return format!("Today, {clock}");
    }
    if now.yesterday().is_ok_and(|day| day.date() == then.date()) {
        return format!("Yesterday, {clock}");
    }
    format!("{}, {clock}", then.strftime("%-d %b %Y"))
}

#[cfg(test)]
mod tests {
    use super::{TimeZone, age, date};

    #[test]
    fn ages_are_short() {
        let ages = [-5, 59, 60, 7_199, 86_400, 700_000, 6_000_000, 90_000_000];
        assert_eq!(
            ages.map(age),
            ["now", "now", "1m", "1h", "1d", "1w", "2mo", "2y"]
        );
    }

    #[test]
    fn dates_name_today_and_yesterday() {
        let now = 1_700_000_000; // 14 Nov 2023, 22:13 UTC
        let date = |time| date(time, now, &TimeZone::UTC);
        assert_eq!(date(now - 3_600), "Today, 21:13");
        assert_eq!(date(now - 86_400), "Yesterday, 22:13");
        assert_eq!(date(now - 86_400 * 10), "4 Nov 2023, 22:13");
    }
}
