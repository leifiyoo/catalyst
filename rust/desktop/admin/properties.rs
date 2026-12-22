mod access;
mod configuration;
mod fields;

use std::{borrow::Cow, collections::HashMap, sync::Arc};

use catalyst::App;
use gpui_kit::component::{
    Disableable, IconName,
    button::{Button, ButtonVariants},
    input::{InputEvent, InputState},
};
use gpui_kit::{prelude::FluentBuilder as _, *};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Feedback, muted, naked_input, search_input};
use crate::desktop::{
    design::{
        Metrics, Palette, TypeRole, capsule, column, error, faded, group, list_row, row, scroll,
        text, typography,
    },
    run,
    segmented::segmented,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    World,
    Players,
    Network,
    Gameplay,
    Advanced,
}

impl Category {
    const ALL: [Self; 5] = [
        Self::World,
        Self::Players,
        Self::Network,
        Self::Gameplay,
        Self::Advanced,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::World => "World",
            Self::Players => "Players",
            Self::Network => "Network",
            Self::Gameplay => "Gameplay",
            Self::Advanced => "Advanced",
        }
    }

    fn of(key: &str) -> Self {
        let includes = |parts: &[&str]| parts.iter().any(|part| key.contains(part));
        if [
            "level-",
            "generator-",
            "generate-",
            "seed",
            "difficulty",
            "gamemode",
            "hardcore",
            "allow-nether",
        ]
        .iter()
        .any(|prefix| key.starts_with(prefix))
        {
            Self::World
        } else if key == "white-list"
            || includes(&[
                "player",
                "whitelist",
                "spawn-protection",
                "pvp",
                "operator",
                "op-permission",
            ])
        {
            Self::Players
        } else if includes(&[
            "server-ip",
            "server-port",
            "online-mode",
            "view-distance",
            "simulation-distance",
            "network",
            "status",
            "prevent-proxy",
        ]) {
            Self::Network
        } else if includes(&[
            "spawn-",
            "animal",
            "monster",
            "npc",
            "command-block",
            "flight",
            "force-gamemode",
            "function-permission",
        ]) {
            Self::Gameplay
        } else {
            Self::Advanced
        }
    }
}

#[derive(Deserialize, Serialize)]
struct Line {
    key: String,
    value: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comment: Option<String>,
}

struct Property {
    line: Line,
    saved: Option<String>,
    input: Option<Entity<InputState>>,
}

impl Property {
    fn value<'a>(&'a self, cx: &'a gpui_kit::App) -> Cow<'a, str> {
        if let Some(state) = &self.input {
            let rope = state.read(cx).text();
            rope.as_str()
                .map_or_else(|| Cow::Owned(rope.to_string()), Cow::Borrowed)
        } else {
            Cow::Borrowed(&self.line.value)
        }
    }

    fn edited(&self, cx: &gpui_kit::App) -> bool {
        self.line.comment.is_none() && self.saved.as_deref() != Some(self.value(cx).as_ref())
    }
}

#[derive(Clone, Copy)]
struct Kind;

impl Kind {
    fn choices(key: &str) -> &'static [&'static str] {
        match key {
            "difficulty" => &["peaceful", "easy", "normal", "hard"],
            "gamemode" => &["survival", "creative", "adventure", "spectator"],
            _ => &[],
        }
    }

    fn integer(key: &str) -> bool {
        matches!(
            key,
            "max-players"
                | "server-port"
                | "query.port"
                | "rcon.port"
                | "view-distance"
                | "simulation-distance"
                | "spawn-protection"
                | "op-permission-level"
                | "function-permission-level"
                | "max-world-size"
                | "max-tick-time"
                | "network-compression-threshold"
                | "player-idle-timeout"
                | "entity-broadcast-range-percentage"
                | "rate-limit"
                | "max-chained-neighbor-updates"
                | "pause-when-empty-seconds"
                | "text-filtering-version"
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Properties,
    Whitelist,
    Banlist,
}

impl Page {
    // The banlist stays readable by the engine but isn't offered: in-game /ban covers it.
    const ALL: [Self; 2] = [Self::Properties, Self::Whitelist];
    fn title(self) -> &'static str {
        match self {
            Self::Properties => "Server Properties",
            Self::Whitelist => "Whitelist",
            Self::Banlist => "Banlist",
        }
    }
    fn index(self) -> usize {
        usize::from(self == Self::Banlist)
    }
    fn load(self) -> &'static str {
        if self == Self::Whitelist {
            "getWhitelist"
        } else {
            "getBanlist"
        }
    }
    fn save(self) -> &'static str {
        if self == Self::Whitelist {
            "saveWhitelist"
        } else {
            "saveBanlist"
        }
    }
    fn empty(self) -> &'static str {
        if self == Self::Whitelist {
            "Whitelist is empty"
        } else {
            "Nobody is banned"
        }
    }
}

struct Players {
    input: Entity<InputState>,
    saved: Option<Vec<String>>,
    names: Vec<String>,
    busy: bool,
    writing: bool,
    attempted: bool,
    feedback: Feedback,
    entry_error: Option<&'static str>,
}

impl Players {
    fn dirty(&self) -> bool {
        self.saved
            .as_ref()
            .is_some_and(|saved| *saved != self.names)
    }
}

pub struct Properties {
    app: Arc<App>,
    id: String,
    online: bool,
    page: Page,
    search: Entity<InputState>,
    rows: Option<Vec<Property>>,
    lists: [Players; 2],
    loading: bool,
    saving: bool,
    refresh_pending: bool,
    load_failed: bool,
    conflicts: bool,
    generation: u64,
    clear_player_inputs: bool,
    feedback: Feedback,
}

impl Properties {
    pub fn new(app: Arc<App>, server: &Value, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search…"));
        cx.observe(&search, |_, _, cx| cx.notify()).detach();
        let lists = [Page::Whitelist, Page::Banlist].map(|page| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder("Player name"));
            cx.subscribe_in(
                &input,
                window,
                move |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.add_player(page, window, cx),
                    InputEvent::Change => {
                        this.lists[page.index()].entry_error = None;
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
            Players {
                input,
                saved: None,
                names: Vec::new(),
                busy: false,
                writing: false,
                attempted: false,
                feedback: Feedback::None,
                entry_error: None,
            }
        });
        Self {
            app,
            id: text(server, "id").into(),
            online: text(server, "status") == "Online",
            page: Page::Properties,
            search,
            rows: None,
            lists,
            loading: false,
            saving: false,
            refresh_pending: true,
            load_failed: false,
            conflicts: false,
            generation: 0,
            clear_player_inputs: false,
            feedback: Feedback::None,
        }
    }

    pub fn set_server(&mut self, server: &Value, cx: &mut Context<Self>) {
        if self.id != text(server, "id") {
            self.id = text(server, "id").into();
            self.invalidate(cx);
        }
        let online = text(server, "status") == "Online";
        if self.online != online {
            self.online = online;
            // Minecraft creates or extends server.properties while it starts.
            if online {
                self.refresh_pending = true;
            }
            cx.notify();
        }
    }

    pub fn dirty(&self, cx: &gpui_kit::App) -> bool {
        self.properties_dirty(cx)
            || self.lists.iter().any(|list| {
                list.dirty()
                    || (!self.clear_player_inputs && !list.input.read(cx).value().trim().is_empty())
            })
    }

    pub fn mutating(&self) -> bool {
        self.saving || self.lists.iter().any(|list| list.writing)
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh_pending = true;
        cx.notify();
    }

    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.rows = None;
        self.loading = false;
        self.saving = false;
        self.load_failed = false;
        self.conflicts = false;
        self.feedback = Feedback::None;
        self.clear_player_inputs = true;
        for list in &mut self.lists {
            list.saved = None;
            list.names.clear();
            list.busy = false;
            list.writing = false;
            list.attempted = false;
            list.feedback = Feedback::None;
            list.entry_error = None;
        }
        self.refresh(cx);
    }
}

impl Render for Properties {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.clear_player_inputs {
            for list in &self.lists {
                list.input
                    .update(cx, |input, cx| input.set_value("", window, cx));
            }
            self.clear_player_inputs = false;
        }
        if self.refresh_pending {
            self.load_properties(window, cx);
        }
        if self.page != Page::Properties && !self.lists[self.page.index()].attempted {
            self.load_players(self.page, window, cx);
        }
        column()
            .size_full()
            .min_h_0()
            .gap(px(Metrics::HEADER_GAP))
            .child({
                let target = cx.weak_entity();
                segmented(
                    "properties-pages",
                    &["Properties", "Whitelist"],
                    Page::ALL
                        .iter()
                        .position(|page| *page == self.page)
                        .unwrap_or(0),
                    110.,
                    move |index, _, cx| {
                        let _ = target.update(cx, |this, cx| {
                            this.page = Page::ALL[index];
                            cx.notify();
                        });
                    },
                    window,
                    cx,
                )
            })
            .child(faded(
                scroll(format!("properties-content-{}", self.page.title()))
                    .pt(px(6.))
                    .child(div().w_full().child(match self.page {
                        Page::Properties => self.property_panel(cx),
                        page => self.player_panel(page, cx),
                    })),
                &crate::desktop::design::scroll_handle(
                    format!("properties-{}", self.page.title()),
                    window,
                    cx,
                ),
                cx,
            ))
    }
}

fn decode<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, String> {
    serde_json::from_value(value).map_err(|error| error.to_string())
}

// Identity includes the key's occurrence because Java properties can contain duplicates.
type Draft = (String, usize, Option<String>, String);

/// Whether the file still matches what the rows were loaded from or last saved as.
fn unchanged(rows: &[Property], lines: &[Line]) -> bool {
    rows.len() == lines.len()
        && rows.iter().zip(lines).all(|(row, line)| {
            row.line.key == line.key
                && row.line.comment == line.comment
                && (line.comment.is_some() || row.saved.as_ref() == Some(&line.value))
        })
}

/// Applies the edits made since `saved` to the list on disk, so players the game or
/// someone else added or removed meanwhile keep their state.
fn merge_players(disk: Vec<String>, saved: &[String], names: &[String]) -> Vec<String> {
    let has = |list: &[String], name: &str| list.iter().any(|n| n.eq_ignore_ascii_case(name));
    let added: Vec<_> = names
        .iter()
        .filter(|name| !has(saved, name) && !has(&disk, name))
        .cloned()
        .collect();
    disk.into_iter()
        .filter(|name| has(names, name) || !has(saved, name))
        .chain(added)
        .collect()
}

/// Returns the merged lines and whether the file newly disagrees with a draft.
fn merge(lines: Vec<Line>, drafts: Vec<Draft>) -> (Vec<(Line, Option<String>)>, bool) {
    let mut indices = HashMap::<_, Vec<usize>>::new();
    let mut merged: Vec<_> = lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let baseline = line.comment.is_none().then(|| {
                indices.entry(line.key.clone()).or_default().push(index);
                line.value.clone()
            });
            (line, baseline)
        })
        .collect();
    let mut conflicts = false;
    for (key, occurrence, previous, value) in drafts {
        if let Some(&index) = indices
            .get(&key)
            .and_then(|values| values.get(occurrence - 1))
        {
            let (line, baseline) = &mut merged[index];
            conflicts |= *baseline != previous && line.value != value;
            line.value = value;
        } else {
            // Keep removed occurrences visibly dirty, in their original relative order.
            conflicts |= previous.is_some();
            merged.push((
                Line {
                    key,
                    value,
                    comment: None,
                },
                None,
            ));
        }
    }
    (merged, conflicts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn refresh_preserves_comments_and_merges_the_edited_duplicate_only() {
        let lines = decode(json!([
            {"key": "", "value": "", "comment": "# Header"},
            {"key": "motd", "value": "Updated first"},
            {"key": "motd", "value": "Updated second"},
            {"key": "max-players", "value": "32"}
        ]))
        .unwrap();
        let (merged, conflicts) = merge(
            lines,
            vec![("motd".into(), 2, Some("Old second".into()), "Draft".into())],
        );
        assert!(conflicts);
        assert_eq!(merged[0].0.comment.as_deref(), Some("# Header"));
        assert_eq!(merged[1].0.value, "Updated first");
        assert_eq!(merged[2].0.value, "Draft");
        assert_eq!(merged[2].1.as_deref(), Some("Updated second"));
        assert_eq!(merged[3].0.value, "32");
    }

    #[::core::prelude::v1::test]
    fn a_property_removed_on_disk_conflicts_once_and_can_then_be_saved() {
        let draft = |previous: Option<&str>| {
            vec![(
                "motd".to_owned(),
                1,
                previous.map(str::to_owned),
                "Draft".to_owned(),
            )]
        };
        let (merged, conflicts) = merge(Vec::new(), draft(Some("Old")));
        assert!(conflicts);
        assert_eq!(merged[0].1, None);
        let (merged, conflicts) = merge(Vec::new(), draft(None));
        assert!(!conflicts);
        assert_eq!(merged[0].0.value, "Draft");
    }

    #[::core::prelude::v1::test]
    fn only_a_changed_file_rebuilds_the_rows() {
        let lines = |motd: &str| {
            decode::<Vec<Line>>(json!([
                {"key": "", "value": "", "comment": "# Header"},
                {"key": "motd", "value": motd}
            ]))
            .unwrap()
        };
        let rows: Vec<_> = lines("Saved")
            .into_iter()
            .map(|line| Property {
                saved: line.comment.is_none().then(|| line.value.clone()),
                line,
                input: None,
            })
            .collect();
        assert!(unchanged(&rows, &lines("Saved")));
        assert!(!unchanged(&rows, &lines("Edited elsewhere")));
        assert!(!unchanged(&rows, &lines("Saved")[..1]));
    }

    #[::core::prelude::v1::test]
    fn saving_players_keeps_what_changed_on_disk_meanwhile() {
        let list = |names: &[&str]| names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
        // Loaded Alex, Steve and Kim. Here Steve was removed and Robin added; in the game
        // Kim was removed and Noor added.
        assert_eq!(
            merge_players(
                list(&["alex", "Steve", "Noor"]),
                &list(&["Alex", "Steve", "Kim"]),
                &list(&["Alex", "Kim", "Robin"]),
            ),
            list(&["alex", "Noor", "Robin"])
        );
    }
}
