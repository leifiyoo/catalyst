use std::time::Duration;

use gpui_kit::{
    component::{ActiveTheme, Theme, ThemeMode, button::Button},
    prelude::FluentBuilder as _,
    *,
};
use serde_json::Value;

/// FamilyKit metrics in logical points, mapped directly to GPUI logical pixels.
pub struct Metrics;
impl Metrics {
    pub const PAGE_INSET: f32 = 24.;
    /// Every page and the toolbar share this column, so left edges line up everywhere.
    pub const FRAME: f32 = 960.;
    pub const CONTROL_HEIGHT: f32 = 40.;
    pub const ROW_PITCH: f32 = 62.;
    pub const SETTINGS_ROW_PITCH: f32 = 53.;
    pub const ICON_SIZE: f32 = 44.;
    pub const GRID_GUTTER: f32 = 16.;
    pub const HEADER_GAP: f32 = 22.;
    pub const TITLE_GAP: f32 = 12.;
    pub const FOCUS_CONTROL_INSET: f32 = 40.;
    pub const FIELD_RADIUS: f32 = 16.;
    pub const NAV_HEIGHT: f32 = 44.;
    pub const TRAY_RADIUS: f32 = 36.;
    pub const TRAY_OUTER_INSET: f32 = 16.;
    pub const TRAY_TEXT_INSET: f32 = 32.;
    pub const TRAY_ACTION_INSET: f32 = 24.;
    pub const AVATAR_SIZE: f32 = 36.;
    pub const TAB_TRAVEL: f32 = 28.;
}

#[derive(Clone, Copy)]
pub enum TypeRole {
    Balance,
    Title,
    PageTitle,
    Stat,
    Headline,
    Button,
    Label,
    Body,
    RowTitle,
    Subhead,
    Footnote,
}

impl TypeRole {
    pub fn style<E: Styled>(self, element: E) -> E {
        let (size, weight) = match self {
            Self::Balance => (56., FontWeight::BOLD),
            Self::Title => (26., FontWeight::SEMIBOLD),
            Self::PageTitle => (24., FontWeight::SEMIBOLD),
            Self::Stat => (22., FontWeight::SEMIBOLD),
            Self::Headline => (19., FontWeight::SEMIBOLD),
            Self::Button => (15., FontWeight::SEMIBOLD),
            Self::Label => (17., FontWeight::MEDIUM),
            Self::Body => (17., FontWeight::NORMAL),
            Self::RowTitle => (16., FontWeight::MEDIUM),
            Self::Subhead => (14., FontWeight::NORMAL),
            Self::Footnote => (13., FontWeight::NORMAL),
        };
        element
            .text_size(px(size))
            .font_weight(weight)
            .line_height(relative(if size >= 40. { 1.09 } else { 1.25 }))
    }
}

pub fn typography(role: TypeRole) -> Div {
    role.style(div())
}

/// The exact Family primary geometry; the variant determines ink, accent, or destructive tone.
pub fn capsule(id: impl Into<ElementId>) -> Button {
    TypeRole::Button.style(
        Button::new(id)
            .h(px(Metrics::CONTROL_HEIGHT))
            .rounded_full()
            .px_4(),
    )
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: Hsla,
    pub panel: Hsla,
    pub inset: Hsla,
    pub hover: Hsla,
    pub selected: Hsla,
    pub border: Hsla,
    pub text: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub positive: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub tray: Hsla,
    pub control: Hsla,
    pub secondary: Hsla,
    pub tertiary: Hsla,
    pub track: Hsla,
    pub scrim: Hsla,
}

#[derive(Clone)]
pub(super) struct Appearance {
    pub increased_contrast: bool,
}
impl Global for Appearance {}

impl Palette {
    pub fn of(cx: &App) -> Self {
        Self::new(
            cx.theme().is_dark(),
            cx.try_global::<Appearance>()
                .is_some_and(|appearance| appearance.increased_contrast),
        )
    }
    fn new(dark: bool, contrast: bool) -> Self {
        let color = |light: u32, night: u32| Hsla::from(rgb(if dark { night } else { light }));
        let raised = color(0xf6f6f8, 0x222226);
        Self {
            background: color(0xfdfdfd, 0x18181b),
            panel: raised,
            inset: raised,
            // Hover and selection are neutral and clearly lighter than a panel, so they
            // read on cards, menus and the page alike.
            hover: color(0xe9e9ee, 0x35353c),
            selected: color(0xe0e0e6, 0x3d3d45),
            border: if contrast {
                color(0xd9d9d9, 0x55555b)
            } else {
                color(0xf2f2f2, 0x2e2e33)
            },
            text: color(0x0c0c0c, 0xffffff),
            muted: if contrast {
                color(0x666666, 0xa3a3a3)
            } else {
                color(0x8e8e8e, 0x8e8e95)
            },
            // Rosé, taken from the app icon.
            accent: color(0xd9527a, 0xe8678e),
            on_accent: rgb(if contrast { 0x0c0c0c } else { 0xffffff }).into(),
            positive: color(0x00c946, 0x04c54c),
            warning: color(0xf2b33d, 0xf5c664),
            danger: color(0xf41c3c, 0xff3b50),
            tray: color(0xfdfdfd, 0x232327),
            control: color(0xf6f6f9, 0x3a3a40),
            secondary: color(0xebedf0, 0x313136),
            tertiary: if contrast {
                color(0x6e6e6e, 0x9a9a9a)
            } else {
                color(0xa6a6a6, 0x707077)
            },
            track: color(0xd7d7d7, 0x3c3c42),
            scrim: color(0, 0).opacity(if dark { 0.6 } else { 0.3 }),
        }
    }
}

pub fn set_theme(mode: &str, window: Option<&mut Window>, cx: &mut App) {
    match mode {
        "dark" => Theme::change(ThemeMode::Dark, window, cx),
        "light" => Theme::change(ThemeMode::Light, window, cx),
        _ => Theme::sync_system_appearance(window, cx),
    }
    let p = Palette::of(cx);
    Theme::update(cx, |theme| {
        theme.radius = px(Metrics::FIELD_RADIUS);
        theme.radius_lg = px(Metrics::TRAY_RADIUS);
        theme.font_family = "SN Pro".into();
        theme.font_size = px(16.);
        theme.shadow = false;
        theme.motion.duration_fast = Duration::from_millis(220);
        theme.motion.duration_normal = Duration::from_millis(250);
        theme.motion.duration_slow = Duration::from_millis(350);
        theme.motion.distance_short = rems(1.75);
        let c = &mut theme.colors;
        c.background = p.background;
        c.foreground = p.text;
        c.border = p.border;
        c.secondary = p.secondary;
        c.secondary_foreground = p.text;
        c.muted = p.panel;
        c.muted_foreground = p.muted;
        c.accent = p.hover;
        c.accent_foreground = p.text;
        c.primary = p.accent;
        c.primary_foreground = p.on_accent;
        c.button_primary = p.accent;
        c.button_primary_foreground = p.on_accent;
        c.button_primary_hover = p.accent.opacity(0.90);
        c.button_primary_active = p.accent.opacity(0.78);
        c.button = p.secondary;
        c.button_foreground = p.text;
        c.button_hover = p.control;
        c.button_active = p.selected;
        c.button_secondary = p.secondary;
        c.button_secondary_foreground = p.text;
        c.button_secondary_hover = p.control;
        c.button_secondary_active = p.selected;
        c.button_danger = p.danger;
        c.button_danger_foreground = white();
        c.button_danger_hover = p.danger.opacity(0.90);
        c.button_danger_active = p.danger.opacity(0.78);
        c.danger = p.danger;
        c.danger_foreground = white();
        c.popover = p.tray;
        c.popover_foreground = p.text;
        c.overlay = p.scrim;
        c.input = p.inset;
        c.caret = p.accent;
        c.ring = p.accent;
        c.selection = p.accent.opacity(0.32);
        c.scrollbar_thumb = p.track;
        c.scrollbar_thumb_hover = p.muted;
    });
}

pub fn row() -> Div {
    div().flex().items_center()
}
pub fn column() -> Div {
    div().flex().flex_col()
}

pub fn section(title: impl Into<SharedString>, cx: &App) -> Div {
    typography(TypeRole::Label)
        .text_color(Palette::of(cx).text)
        .child(title.into())
}
pub fn error(message: impl Into<SharedString>, cx: &App) -> Div {
    typography(TypeRole::Subhead)
        .text_color(Palette::of(cx).danger)
        .child(message.into())
}
pub fn scroll(id: impl Into<ElementId>) -> Stateful<Div> {
    column().id(id).flex_1().min_h_0().overflow_y_scroll()
}
/// Wraps a scroll area so its content fades out at the top and bottom edge instead of
/// being cut off. The wrapper takes the flexible space the scroll area used to take.
pub fn faded(area: Stateful<Div>, handle: &ScrollHandle, cx: &App) -> Div {
    column()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(area.track_scroll(handle))
        .child(super::smooth::edge_fades(
            handle.clone(),
            Palette::of(cx).background,
            22.,
        ))
}

/// A scroll handle that lives as long as the element keyed by `key` keeps rendering,
/// for scroll areas whose view doesn't otherwise need to hold one.
pub fn scroll_handle(
    key: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) -> ScrollHandle {
    let key: SharedString = key.into();
    window
        .use_keyed_state(SharedString::from(format!("{key}-scroll")), cx, |_, _| {
            ScrollHandle::new()
        })
        .read(cx)
        .clone()
}

pub fn field(label: impl Into<SharedString>, input: impl IntoElement, cx: &App) -> Div {
    column()
        .gap_1()
        .child(
            typography(TypeRole::Subhead)
                .text_color(Palette::of(cx).muted)
                .child(label.into()),
        )
        .child(input)
}
pub fn text<'v>(value: &'v Value, key: &str) -> &'v str {
    value[key].as_str().unwrap_or_default()
}
pub fn size(bytes: u64) -> String {
    let mut value = bytes as f64;
    for unit in ["B", "KB", "MB", "GB", "TB"] {
        if unit == "TB" || value < 1024. {
            return if unit == "B" {
                format!("{bytes} B")
            } else {
                format!("{value:.1} {unit}")
            };
        }
        value /= 1024.;
    }
    unreachable!()
}
pub fn status(label: &str, cx: &App) -> Div {
    let p = Palette::of(cx);
    let (label, color) = match label {
        "Online" => ("Online", p.positive),
        "Starting" | "Stopping" | "Restarting" => (label, p.warning),
        _ => ("Offline", p.muted),
    };
    TypeRole::Subhead
        .style(row())
        .gap_2()
        .text_color(p.text)
        .child(div().size(px(7.)).rounded_full().bg(color))
        .child(label.to_owned())
}

/// Server status as a tinted pill: calmer than a loose dot and label next to a title.
pub fn status_pill(label: &str, cx: &App) -> Div {
    let p = Palette::of(cx);
    let (label, color) = match label {
        "Online" => ("Online", p.positive),
        "Starting" | "Stopping" | "Restarting" => (label, p.warning),
        _ => ("Offline", p.muted),
    };
    TypeRole::Footnote
        .style(row())
        .font_weight(FontWeight::SEMIBOLD)
        .gap(px(6.))
        .h(px(22.))
        .px(px(9.))
        .rounded_full()
        .bg(p.control)
        .text_color(p.text)
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(label.to_owned())
}

/// A titled group of rows on one panel, divided by hairlines: the layout every settings
/// page uses so related controls read as one block.
pub fn group(title: impl Into<SharedString>, rows: Vec<AnyElement>, cx: &App) -> Div {
    let p = Palette::of(cx);
    let count = rows.len();
    column()
        .gap(px(8.))
        .child(
            typography(TypeRole::Footnote)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.muted)
                .pl(px(4.))
                .child(title.into()),
        )
        .child(
            column()
                .rounded(px(16.))
                .bg(p.panel)
                .overflow_hidden()
                .children(rows.into_iter().enumerate().map(move |(index, row)| {
                    div()
                        .when(index > 0 && index < count, |el| {
                            el.border_t_1().border_color(p.border)
                        })
                        .child(row)
                })),
        )
}

/// One row inside a [`group`]: a label with an optional hint on the left, a control on
/// the right, vertically centred.
pub fn list_row(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    let p = Palette::of(cx);
    row()
        .justify_between()
        .gap_4()
        .min_h(px(60.))
        .px(px(18.))
        .py(px(10.))
        .child(
            column()
                .gap(px(2.))
                .flex_1()
                .min_w(px(120.))
                .child(typography(TypeRole::RowTitle).child(label.into()))
                .children(hint.map(|hint| {
                    typography(TypeRole::Footnote)
                        .text_color(p.muted)
                        .truncate()
                        .child(hint)
                })),
        )
        .child(row().flex_shrink_0().justify_end().gap_2().child(control))
        .into_any_element()
}

/// A destructive action that is easy to hit and clearly lights up under the pointer.
pub fn danger_capsule(id: impl Into<ElementId>, cx: &App) -> Button {
    use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariants};
    let p = Palette::of(cx);
    capsule(id).custom(
        ButtonCustomVariant::new(cx)
            .color(p.danger.opacity(0.14))
            .hover(p.danger.opacity(0.30))
            .active(p.danger.opacity(0.42))
            .foreground(p.danger),
    )
}

/// A quiet pill button for secondary actions inside rows.
pub fn soft_capsule(id: impl Into<ElementId>, cx: &App) -> Button {
    use gpui_kit::component::button::{ButtonCustomVariant, ButtonVariants};
    let p = Palette::of(cx);
    capsule(id).custom(
        ButtonCustomVariant::new(cx)
            .color(p.control)
            .hover(p.secondary)
            .active(p.track)
            .foreground(p.text),
    )
}

/// Whether server addresses are masked on screen, for streaming or screen sharing.
#[derive(Clone, Copy, Default)]
pub struct Privacy(pub bool);

impl Global for Privacy {}

pub fn addresses_hidden(cx: &App) -> bool {
    cx.try_global::<Privacy>().is_some_and(|privacy| privacy.0)
}

/// "192.168.1.20:25565" → "•••.•••.•.••:25565": the port stays readable.
pub fn mask_address(address: &str) -> String {
    let (host, port) = address.rsplit_once(':').unwrap_or((address, ""));
    let masked: String = host
        .chars()
        .map(|c| if c == '.' { '.' } else { '•' })
        .collect();
    if port.is_empty() {
        masked
    } else {
        format!("{masked}:{port}")
    }
}

/// A player's face from their Minecraft skin. Bedrock players (Floodgate names) and
/// names that aren't valid Java accounts get one of the default skins, picked by name
/// so the same player always looks the same.
pub fn player_head(name: &str, size: f32) -> Img {
    let java = (3..=16).contains(&name.len())
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
    let account = if java {
        name.to_owned()
    } else {
        let sum = name
            .bytes()
            .fold(0u32, |sum, byte| sum.wrapping_add(u32::from(byte)));
        ["MHF_Steve", "MHF_Alex"][(sum % 2) as usize].to_owned()
    };
    let radius = px(size * 0.2);
    img(super::catalog::remote_image(format!(
        "https://mc-heads.net/avatar/{account}/64"
    )))
    .size(px(size))
    .flex_shrink_0()
    .rounded(radius)
    // Offline or unknown: a quiet square instead of an empty gap.
    .with_fallback(move || {
        div()
            .size(px(size))
            .rounded(radius)
            .bg(hsla(0., 0., 0.5, 0.18))
            .into_any_element()
    })
}

/// A server's icon: its own picture when one is set, otherwise a little pixel block
/// picked at random per server and kept, so each server keeps its look.
pub fn server_icon(record: &Value, size: f32, _cx: &App) -> AnyElement {
    let radius = px(size * 0.28);
    if let Some(path) = record["iconPath"].as_str().filter(|path| !path.is_empty()) {
        return img(std::path::PathBuf::from(path))
            .size(px(size))
            .flex_shrink_0()
            .rounded(radius)
            .into_any_element();
    }
    // Without a picture of its own, a server shows a random block, fixed by its id.
    let id = text(record, "id");
    let key = if id.is_empty() {
        text(record, "name")
    } else {
        id
    };
    super::block_icon::block(key, size).into_any_element()
}
