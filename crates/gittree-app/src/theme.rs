//! Colors of the interface. The names follow DESIGN.md; views never contain
//! raw colors.

use std::time::Duration;

use gpui::{App, BoxShadow, Global, Hsla, Pixels, SharedString, px, rgba};
use gpui_component::{ActiveTheme, Theme, ThemeMode};

use crate::preferences::{Appearance, Preferences};

fn color(value: u32) -> Hsla {
    rgba(value).into()
}

/// Declares the palette: name, light value, dark value.
macro_rules! palette {
    ($($name:ident: $light:literal, $dark:literal;)*) => {
        #[derive(Debug, Clone, Copy)]
        pub struct Palette {
            pub dark: bool,
            tone: &'static str,
            $(pub $name: Hsla,)*
        }

        impl Palette {
            fn base(dark: bool) -> Self {
                Self { dark, tone: "", $($name: color(if dark { $dark } else { $light }),)* }
            }
        }
    };
}

palette! {
    canvas_solid: 0xf3f6_fbff, 0x0f0f_11ff;
    surface_shell: 0xf7f9_fcff, 0x1515_17ff;
    surface_primary: 0xffff_ffff, 0x1818_1aff;
    surface_secondary: 0xf2f5_f9ff, 0x1b1b_1eff;
    surface_tertiary: 0xe9ee_f5ff, 0x1e1e_21ff;
    surface_hover: 0xedf2_f8ff, 0x2222_26ff;
    surface_active: 0xe3ea_f5ff, 0x2828_2cff;
    surface_input: 0xf6f8_fbff, 0x1414_16ff;
    surface_overlay: 0xeef2_f8ff, 0x0a0a_0cff;
    modal_backdrop: 0x1016_2066, 0x0306_0c94;
    surface_selected: 0xe3ed_f7ff, 0x1a2f_38ff;
    text_primary: 0x1018_28ff, 0xf1f2_f5ff;
    text_secondary: 0x4754_67ff, 0x9aa0_a6ff;
    text_tertiary: 0x7a86_99ff, 0x6e76_80ff;
    text_link: 0x173b_72ff, 0x8ab4_f8ff;
    text_inverse: 0xffff_ffff, 0x1111_13ff;
    primary: 0x102a_4cff, 0xe4e6_ebff;
    primary_hover: 0x173b_68ff, 0xffff_ffff;
    primary_active: 0x0a1f_3aff, 0xc1c4_c9ff;
    primary_soft: 0xe6ed_f7ff, 0x2627_2bff;
    primary_muted: 0xcbd8_e9ff, 0x3c3e_44ff;
    success: 0x2673_4dff, 0x3fb9_50ff;
    success_soft: 0xe7f3_ecff, 0x0b26_16ff;
    success_text: 0x205f_41ff, 0x56cb_6bff;
    warning: 0x9a67_00ff, 0xd299_22ff;
    warning_soft: 0xfff2_cfff, 0x3327_10ff;
    warning_text: 0x7a52_00ff, 0xebb3_4dff;
    error: 0xb423_18ff, 0xf851_49ff;
    error_soft: 0xfdec_eaff, 0x3b15_18ff;
    error_text: 0x9120_18ff, 0xff86_7fff;
    info: 0x245d_92ff, 0x388b_fdff;
    info_soft: 0xe7f1_fbff, 0x1222_38ff;
    signal: 0x176b_7aff, 0x388b_fdff;
    signal_soft: 0xe0f4_f6ff, 0x1222_38ff;
    signal_text: 0x105c_68ff, 0x6da3_ffff;
    focus_ring: 0x176b_7aff, 0x388b_fdff;
    graph_line: 0xc7d2_e1ff, 0x3a3f_47ff;
    graph_node: 0x7383_9aff, 0x8b94_9eff;
    graph_active: 0x102a_4cff, 0xe4e6_ebff;
    graph_highlight: 0x245d_92ff, 0x58a6_ffff;
    graph_head: 0x102a_4cff, 0x58a6_ffff;
    graph_lane_1: 0x2f6f_b2ff, 0x58a6_ffff;
    graph_lane_2: 0xd149_5bff, 0xf851_49ff;
    graph_lane_3: 0x4f9d_69ff, 0x3fb9_50ff;
    graph_lane_4: 0xc586_23ff, 0xd299_22ff;
    graph_lane_5: 0x7557_a8ff, 0xa371_f7ff;
    graph_lane_6: 0x218b_8bff, 0x34d4_feff;
    graph_lane_7: 0xb85c_9eff, 0xf778_baff;
    graph_lane_8: 0x6f7f_32ff, 0xd299_22ff;
    border_subtle: 0xe3e8_efff, 0x3036_3dff;
    border_default: 0xd5dc_e6ff, 0x484f_58ff;
    border_strong: 0xb8c3_d2ff, 0x6e76_81ff;
    border_focus: 0x245d_92ff, 0x58a6_ffff;
    diff_add_bg: 0xe8f5_edff, 0x0b26_16ff;
    diff_add_line: 0xedf8_f1ff, 0x0d2e_1aff;
    diff_add_text: 0x205f_41ff, 0x7ee7_87ff;
    diff_del_bg: 0xfdec_eaff, 0x3b15_18ff;
    diff_del_line: 0xfff1_efff, 0x2e13_15ff;
    diff_del_text: 0x9120_18ff, 0xff86_7fff;
    diff_hunk: 0xe7f1_fbff, 0x1624_35ff;
    diff_context: 0xf6f8_fbff, 0x0d0f_12ff;
    conflict_current_line: 0xe0f4_f6ff, 0x1222_38ff;
    conflict_current_text: 0x105c_68ff, 0x6da3_ffff;
    conflict_incoming_line: 0xedf8_f1ff, 0x0d2e_1aff;
    conflict_incoming_text: 0x205f_41ff, 0x7ee7_87ff;
    conflict_base_line: 0xf2f5_f9ff, 0x1b1b_1eff;
    conflict_marker_line: 0xeef2_f8ff, 0x2020_24ff;
    conflict_separator: 0xcbd8_e9ff, 0x3c3e_44ff;
    conflict_active_soft: 0xdcea_f7ff, 0x1a2f_38ff;
    conflict_active_dim: 0xf0f4_f9ff, 0x2023_2aff;
    conflict_active_ring: 0x176b_7aff, 0x388b_fdff;
    conflict_selection: 0xb9d4_eeff, 0x2b4a_6bff;
    pr_github_open_soft: 0xdafb_e1ff, 0x0b2a_17ff;
    pr_github_open_text: 0x1a7f_37ff, 0x3fb9_50ff;
    pr_github_draft_soft: 0xeaee_f2ff, 0x2126_2dff;
    pr_github_draft_text: 0x5963_6eff, 0x8b94_9eff;
    pr_github_closed_soft: 0xffeb_e9ff, 0x3b11_14ff;
    pr_github_closed_text: 0xcf22_2eff, 0xf851_49ff;
    pr_github_merged_soft: 0xeae6_ffff, 0x261b_42ff;
    pr_github_merged_text: 0x8250_dfff, 0xa371_f7ff;
    pr_azure_open_soft: 0xdeec_f9ff, 0x0f2b_45ff;
    pr_azure_open_text: 0x0078_d4ff, 0x58a6_ffff;
    pr_azure_draft_soft: 0xf3f2_f1ff, 0x1c1b_1aff;
    pr_azure_draft_text: 0x605e_5cff, 0xa19f_9dff;
    pr_azure_closed_soft: 0xfde7_e9ff, 0x3b12_16ff;
    pr_azure_closed_text: 0xd134_38ff, 0xf170_7bff;
    pr_azure_merged_soft: 0xdff6_ddff, 0x0f2a_14ff;
    pr_azure_merged_text: 0x107c_10ff, 0x6ccb_5fff;
    pr_gitlab_open_soft: 0xcbe2_f9ff, 0x0e2a_43ff;
    pr_gitlab_open_text: 0x1f75_cbff, 0x5ca7_efff;
    pr_gitlab_draft_soft: 0xecec_efff, 0x1d1d_21ff;
    pr_gitlab_draft_text: 0x6666_72ff, 0xa0a0_abff;
    pr_gitlab_closed_soft: 0xfdd4_cdff, 0x3915_10ff;
    pr_gitlab_closed_text: 0xdd2b_0eff, 0xfc6d_26ff;
    pr_gitlab_merged_soft: 0xe6d9_f7ff, 0x2a1b_40ff;
    pr_gitlab_merged_text: 0x6b4f_bbff, 0xc4a3_f5ff;
}

/// Colors a tone changes: canvas_solid, surface_shell, surface_primary, surface_secondary, surface_tertiary, surface_hover, surface_active, surface_input, surface_overlay, modal_backdrop, surface_selected, border_subtle, border_default, border_strong.
type Surfaces = [u32; 14];

const LIGHT_TONES: [(&str, Surfaces); 5] = [
    (
        "frost",
        [
            0xf3f6_fbff,
            0xf7f9_fcff,
            0xffff_ffff,
            0xf2f5_f9ff,
            0xe9ee_f5ff,
            0xedf2_f8ff,
            0xe3ea_f5ff,
            0xf6f8_fbff,
            0xeef2_f8ff,
            0x1016_2066,
            0xe3ed_f7ff,
            0xe3e8_efff,
            0xd5dc_e6ff,
            0xb8c3_d2ff,
        ],
    ),
    (
        "pure",
        [
            0xf4f4_f5ff,
            0xf8f8_f9ff,
            0xffff_ffff,
            0xf4f4_f5ff,
            0xeaea_ecff,
            0xefef_f1ff,
            0xe5e5_e8ff,
            0xf7f7_f8ff,
            0xf0f0_f2ff,
            0x1016_2066,
            0xe9e9_eeff,
            0xe7e7_e9ff,
            0xd9d9_dcff,
            0xbcbc_c2ff,
        ],
    ),
    (
        "sand",
        [
            0xf8f4_ecff,
            0xfbf8_f2ff,
            0xfffd_f9ff,
            0xf6f1_e8ff,
            0xede6_d9ff,
            0xf2ec_dfff,
            0xe9e1_d1ff,
            0xfaf6_efff,
            0xf4ef_e5ff,
            0x1016_2066,
            0xf0e8_d8ff,
            0xeae3_d5ff,
            0xdcd2_bfff,
            0xc2b4_9aff,
        ],
    ),
    (
        "sage",
        [
            0xf2f6_f0ff,
            0xf6f9_f4ff,
            0xfcfe_f9ff,
            0xf1f5_edff,
            0xe6ec_e1ff,
            0xebf1_e5ff,
            0xe0e8_d8ff,
            0xf5f8_f1ff,
            0xedf2_e8ff,
            0x1016_2066,
            0xe2ec_daff,
            0xe0e7_d8ff,
            0xd0da_c4ff,
            0xb2c0_a4ff,
        ],
    ),
    (
        "lilac",
        [
            0xf4f1_faff,
            0xf8f6_fcff,
            0xfdfc_ffff,
            0xf3f0_f8ff,
            0xe9e4_f1ff,
            0xeee9_f6ff,
            0xe3dc_f0ff,
            0xf7f4_fbff,
            0xf0ec_f7ff,
            0x1016_2066,
            0xe7e0_f4ff,
            0xe5e0_eeff,
            0xd6cf_e4ff,
            0xb9b0_cdff,
        ],
    ),
];

const DARK_TONES: [(&str, Surfaces); 5] = [
    (
        "onyx",
        [
            0x0f0f_11ff,
            0x1515_17ff,
            0x1818_1aff,
            0x1b1b_1eff,
            0x1e1e_21ff,
            0x2222_26ff,
            0x2828_2cff,
            0x1414_16ff,
            0x0a0a_0cff,
            0x0306_0c94,
            0x1a2f_38ff,
            0x3036_3dff,
            0x484f_58ff,
            0x6e76_81ff,
        ],
    ),
    (
        "charcoal",
        [
            0x1919_1bff,
            0x1a1a_1cff,
            0x1e1e_21ff,
            0x2323_27ff,
            0x2a2a_2eff,
            0x2727_2bff,
            0x2f2f_34ff,
            0x1c1c_1fff,
            0x1515_17ff,
            0x0306_0c94,
            0x1e30_38ff,
            0x2f35_3bff,
            0x3e46_4fff,
            0x5861_6eff,
        ],
    ),
    (
        "graphite",
        [
            0x0f14_1aff,
            0x1117_1fff,
            0x161d_26ff,
            0x1d26_30ff,
            0x2531_3eff,
            0x202b_38ff,
            0x2a37_47ff,
            0x131a_22ff,
            0x0e12_18ff,
            0x0306_0c94,
            0x1a2f_42ff,
            0x2a36_44ff,
            0x3947_59ff,
            0x5262_78ff,
        ],
    ),
    (
        "umber",
        [
            0x1411_10ff,
            0x1613_12ff,
            0x1b18_16ff,
            0x231f_1cff,
            0x2b25_21ff,
            0x2520_1dff,
            0x2f29_25ff,
            0x1310_0fff,
            0x0f0c_0bff,
            0x0306_0c94,
            0x2a20_18ff,
            0x2e27_22ff,
            0x3e35_2fff,
            0x594d_42ff,
        ],
    ),
    (
        "pine",
        [
            0x0c11_0eff,
            0x0e13_10ff,
            0x1318_15ff,
            0x1922_1dff,
            0x1f2a_24ff,
            0x1c25_20ff,
            0x2430_29ff,
            0x0f14_11ff,
            0x0b0f_0dff,
            0x0306_0c94,
            0x1a2f_23ff,
            0x2331_27ff,
            0x3245_37ff,
            0x4863_50ff,
        ],
    ),
];

fn apply_surfaces(palette: &mut Palette, colors: &Surfaces) {
    let [
        canvas_solid,
        surface_shell,
        surface_primary,
        surface_secondary,
        surface_tertiary,
        surface_hover,
        surface_active,
        surface_input,
        surface_overlay,
        modal_backdrop,
        surface_selected,
        border_subtle,
        border_default,
        border_strong,
    ] = colors.map(color);
    palette.canvas_solid = canvas_solid;
    palette.surface_shell = surface_shell;
    palette.surface_primary = surface_primary;
    palette.surface_secondary = surface_secondary;
    palette.surface_tertiary = surface_tertiary;
    palette.surface_hover = surface_hover;
    palette.surface_active = surface_active;
    palette.surface_input = surface_input;
    palette.surface_overlay = surface_overlay;
    palette.modal_backdrop = modal_backdrop;
    palette.surface_selected = surface_selected;
    palette.border_subtle = border_subtle;
    palette.border_default = border_default;
    palette.border_strong = border_strong;
}

/// Color of the shadows in the tones of the light theme, and the hundredths of
/// it near a surface, in its halo, under a menu and under a window.
const LIGHT_SHADOWS: [(&str, u32, [u32; 4]); 5] = [
    ("frost", 0x102a_4c00, [6, 4, 8, 12]),
    ("pure", 0x1818_1b00, [6, 4, 8, 12]),
    ("sand", 0x5c44_2300, [7, 5, 9, 13]),
    ("sage", 0x2642_2a00, [6, 4, 8, 12]),
    ("lilac", 0x3a2a_5c00, [6, 4, 8, 12]),
];

/// How far a surface is from what is under it.
#[derive(Clone, Copy, PartialEq)]
pub enum Height {
    /// Cards and the chosen button of a row.
    Low,
    /// Menus and messages.
    Middle,
    /// Windows over the others.
    High,
}

impl Global for Palette {}

impl Palette {
    pub fn new(appearance: Appearance, tone: &str) -> Self {
        let dark = appearance == Appearance::Dark;
        let mut palette = Self::base(dark);
        let tones = if dark { &DARK_TONES } else { &LIGHT_TONES };
        let (name, surfaces) = tones
            .iter()
            .find(|(name, _)| *name == tone)
            .unwrap_or(&tones[0]);
        apply_surfaces(&mut palette, surfaces);
        palette.tone = name;
        palette
    }

    pub fn shadow(&self, height: Height) -> Vec<BoxShadow> {
        let (_, tint, [near, halo, middle, high]) = LIGHT_SHADOWS
            .into_iter()
            .find(|(name, ..)| *name == self.tone)
            .unwrap_or(LIGHT_SHADOWS[0]);
        // How far down, blur of CSS, hundredths of strength.
        let layers = match (self.dark, height) {
            (false, Height::Low) => vec![(1., 2., near), (4., 12., halo)],
            (false, Height::Middle) => vec![(12., 32., middle)],
            (false, Height::High) => vec![(24., 64., high)],
            (true, Height::Low) => vec![(2., 8., 35), (1., 2., 25)],
            (true, Height::Middle) => vec![(16., 36., 45), (8., 16., 30)],
            (true, Height::High) => vec![(28., 72., 55), (16., 48., 40)],
        };
        let tint = if self.dark { 0 } else { tint };
        layers
            .into_iter()
            .map(|(down, blur, strength)| {
                let color = color(tint | (strength * 255 / 100));
                // Half of it, because GPUI wants the deviation of the blur.
                BoxShadow::new(px(0.), px(down), color).blur_radius(px(blur / 2.))
            })
            .collect()
    }

    /// Color of a lane of the commit graph.
    pub fn lane(&self, lane: usize) -> Hsla {
        [
            self.graph_lane_1,
            self.graph_lane_2,
            self.graph_lane_3,
            self.graph_lane_4,
            self.graph_lane_5,
            self.graph_lane_6,
            self.graph_lane_7,
            self.graph_lane_8,
        ][lane % 8]
    }
}

/// Names of the tones of a theme, with three sample colors.
pub fn tones(appearance: Appearance) -> impl Iterator<Item = (&'static str, [Hsla; 3])> {
    let tones = if appearance == Appearance::Dark {
        &DARK_TONES
    } else {
        &LIGHT_TONES
    };
    tones.iter().map(move |(name, _)| {
        let palette = Palette::new(appearance, name);
        (
            *name,
            match palette.dark {
                true => [
                    palette.surface_tertiary,
                    palette.surface_primary,
                    palette.surface_overlay,
                ],
                false => [
                    palette.canvas_solid,
                    palette.surface_primary,
                    palette.surface_tertiary,
                ],
            },
        )
    })
}

pub trait ActivePalette {
    fn palette(&self) -> &Palette;
}

impl ActivePalette for App {
    fn palette(&self) -> &Palette {
        self.global::<Palette>()
    }
}

/// The 256 colors of terminals: 16 with a name, a cube and some grays.
pub fn ansi(index: u8) -> Hsla {
    const NAMED: [u32; 16] = [
        0x2e34_36ff,
        0xcc00_00ff,
        0x4e9a_06ff,
        0xc4a0_00ff,
        0x3465_a4ff,
        0x7550_7bff,
        0x0698_9aff,
        0xd3d7_cfff,
        0x5557_53ff,
        0xef29_29ff,
        0x8ae2_34ff,
        0xfce9_4fff,
        0x729f_cfff,
        0xad7f_a8ff,
        0x34e2_e2ff,
        0xeeee_ecff,
    ];
    let value = u32::from(index);
    let rgb = |r: u32, g: u32, b: u32| color(r << 24 | g << 16 | b << 8 | 0xff);
    match value {
        0..16 => color(NAMED[value as usize]),
        16..232 => {
            let level = |step: u32| if step == 0 { 0 } else { 55 + 40 * step };
            let cube = value - 16;
            rgb(level(cube / 36), level(cube / 6 % 6), level(cube % 6))
        }
        _ => {
            let gray = 8 + 10 * (value - 232);
            rgb(gray, gray, gray)
        }
    }
}

/// GPUI has no letter spacing: each kind of text has the font with its own.
/// See `assets/fonts/make.py`.
pub const FONT: &str = "DM Sans Text";
/// Buttons, fields and lists of choices, where 1.x did not tighten the letters.
pub const FONT_BUTTON: &str = "DM Sans Button";
/// Small capitals over a title or a group. Only semibold.
pub const FONT_CAPTION: &str = "DM Sans Caption";
/// Titles from 13 points up, semibold and bold.
pub const FONT_TITLE: &str = "DM Sans Title";
/// The title of the welcome screen, bold.
pub const FONT_DISPLAY: &str = "DM Sans Display";

pub const RADIUS_SMALL: Pixels = px(8.);
pub const RADIUS: Pixels = px(12.);
pub const RADIUS_PANEL: Pixels = px(18.);
/// Of the screens that cover the window.
pub const RADIUS_COVER: Pixels = px(24.);

/// Family for code, hashes, branches and paths.
pub fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

/// Makes the colors of the preferences the active ones, also for the
/// component library.
pub fn apply(cx: &mut App) {
    let preferences = Preferences::get(cx);
    let appearance = preferences.appearance;
    let p = Palette::new(appearance, preferences.tone(appearance));
    cx.set_global(p);
    let mode = if p.dark {
        ThemeMode::Dark
    } else {
        ThemeMode::Light
    };
    Theme::change(mode, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        theme.font_size = px(13.);
        theme.mono_font_size = px(12.);
        theme.radius = RADIUS_SMALL;
        theme.radius_lg = RADIUS_PANEL;
        theme.window_radius = RADIUS;
        theme.shadow = false;
        // Of the dialogs: they open with a short way from above.
        theme.motion.duration_normal = Duration::from_millis(220);
        theme.motion.distance_short = gpui::rems(1.2);
        let c = &mut theme.colors;
        c.background = p.surface_primary;
        c.foreground = p.text_primary;
        c.border = p.border_subtle;
        c.input = p.border_default;
        c.ring = p.border_focus;
        c.caret = p.text_primary;
        c.selection = p.conflict_selection;
        c.muted = p.surface_secondary;
        c.muted_foreground = p.text_tertiary;
        c.accent = p.surface_hover;
        c.accent_foreground = p.text_primary;
        c.popover = p.surface_primary;
        c.popover_foreground = p.text_primary;
        c.overlay = p.modal_backdrop;
        c.link = p.text_link;
        c.link_hover = p.text_link;
        c.link_active = p.text_link;
        c.primary = p.primary;
        c.primary_hover = p.primary_hover;
        c.primary_active = p.primary_active;
        c.primary_foreground = p.text_inverse;
        c.button_primary = p.primary;
        c.button_primary_hover = p.primary_hover;
        c.button_primary_active = p.primary_active;
        c.button_primary_foreground = p.text_inverse;
        c.secondary = p.surface_secondary;
        c.secondary_hover = p.surface_hover;
        c.secondary_active = p.surface_active;
        c.secondary_foreground = p.text_secondary;
        c.button = p.surface_primary;
        c.button_hover = p.surface_hover;
        c.button_active = p.surface_active;
        c.button_foreground = p.text_secondary;
        c.button_secondary = p.surface_secondary;
        c.button_secondary_hover = p.surface_hover;
        c.button_secondary_active = p.surface_active;
        c.button_secondary_foreground = p.text_secondary;
        c.danger = p.error;
        c.danger_hover = p.error;
        c.danger_active = p.error;
        c.danger_foreground = p.surface_primary;
        c.button_danger = p.error;
        c.button_danger_hover = p.error_text;
        c.button_danger_active = p.error_text;
        c.button_danger_foreground = p.text_inverse;
        c.success = p.success;
        c.success_foreground = p.surface_primary;
        c.warning = p.warning;
        c.warning_foreground = p.surface_primary;
        c.info = p.info;
        c.info_foreground = p.surface_primary;
        c.list = p.surface_primary;
        c.list_hover = p.surface_hover;
        c.list_active = p.primary_soft;
        c.list_active_border = p.border_default;
        c.list_highlight_foreground = p.signal_text;
        c.scrollbar = gpui::transparent_black();
        c.scrollbar_thumb = p.border_default;
        c.scrollbar_thumb_hover = p.border_strong;
        c.switch = p.border_strong;
        c.switch_thumb = p.surface_primary;
        c.skeleton = p.surface_tertiary;
        c.progress_bar = p.signal;
        c.title_bar = p.surface_primary;
        c.title_bar_border = p.border_subtle;
        c.window_border = p.border_default;
        c.drag_border = p.border_focus;
        c.drop_target = p.surface_selected;
    });
    Theme::sync_base(cx);
    cx.refresh_windows();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unknown_tone_is_the_default_one() {
        let palette = Palette::new(Appearance::Light, "neon");
        assert_eq!(
            palette.surface_shell,
            Palette::new(Appearance::Light, "frost").surface_shell
        );
        let sand = Palette::new(Appearance::Light, "sand");
        assert_ne!(sand.surface_shell, palette.surface_shell);
        assert_eq!(sand.text_primary, palette.text_primary);
        assert_eq!(tones(Appearance::Dark).count(), 5);
    }

    #[test]
    fn text_is_readable_on_every_surface() {
        let luminance = |color: Hsla| {
            let rgb = gpui::Rgba::from(color);
            let channel = |value: f32| match value <= 0.040_45 {
                true => value / 12.92,
                false => ((value + 0.055) / 1.055).powf(2.4),
            };
            0.2126 * channel(rgb.r) + 0.7152 * channel(rgb.g) + 0.0722 * channel(rgb.b)
        };
        let contrast = |a: Hsla, b: Hsla| {
            let (a, b) = (luminance(a), luminance(b));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for appearance in [Appearance::Light, Appearance::Dark] {
            for (tone, _) in tones(appearance) {
                let p = Palette::new(appearance, tone);
                for (text, surface) in [
                    (p.text_primary, p.surface_primary),
                    (p.text_primary, p.surface_active),
                    (p.text_secondary, p.surface_primary),
                    (p.text_secondary, p.surface_secondary),
                    (p.text_inverse, p.primary),
                    (p.success_text, p.success_soft),
                    (p.warning_text, p.warning_soft),
                    (p.error_text, p.error_soft),
                    (p.signal_text, p.signal_soft),
                    (p.diff_add_text, p.diff_add_line),
                    (p.diff_del_text, p.diff_del_line),
                ] {
                    let ratio = contrast(text, surface);
                    assert!(ratio >= 4.5, "{appearance:?} {tone}: {ratio}");
                }
            }
        }
    }
}
