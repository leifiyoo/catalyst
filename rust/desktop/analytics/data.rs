use std::{cmp::Reverse, collections::BTreeMap, rc::Rc};

use chrono::{DateTime, Local, Utc};
use gpui_kit::SharedString;
use serde_json::Value;

use crate::desktop::design::text;

const MAX_SAMPLES: usize = 72;

pub(super) const SERVER_EVENTS: [(&str, &str); 6] = [
    ("Chat Messages", "totalChatMessages"),
    ("Commands Used", "totalCommandsExecuted"),
    ("Blocks Placed", "totalBlocksPlaced"),
    ("Blocks Broken", "totalBlocksBroken"),
    ("Deaths", "totalDeaths"),
    ("Kills", "totalKills"),
];
pub(super) const PLAYER_EVENTS: [(&str, &str); 6] = [
    ("Chat Messages", "chatMessages"),
    ("Commands Used", "commandsExecuted"),
    ("Blocks Placed", "blocksPlaced"),
    ("Blocks Broken", "blocksBroken"),
    ("Deaths", "deaths"),
    ("Kills", "kills"),
];
pub(super) const TRACKING_FIELDS: [(&str, &str); 9] = [
    ("track-player-joins", "Joins and Leaves"),
    ("track-player-versions", "Minecraft Versions"),
    ("track-player-clients", "Client Brands"),
    ("track-geolocation", "Geolocation"),
    ("track-os", "Operating Systems"),
    ("track-tps", "Tick Rate"),
    ("track-ram", "Memory"),
    ("track-playtime", "Playtime"),
    ("track-fps", "FPS"),
];

#[derive(Clone, Copy)]
pub(super) struct Sample {
    pub at: DateTime<Utc>,
    pub value: f64,
}

pub(super) type Series = Rc<[Sample]>;

pub(super) struct Player {
    pub id: SharedString,
    pub name: SharedString,
    pub search_name: String,
    pub data: Value,
    pub last_join: Option<DateTime<Utc>>,
}

impl Player {
    pub fn online(&self) -> bool {
        self.data["online"].as_bool() == Some(true)
    }
}

pub(super) struct Snapshot {
    pub overview: Value,
    pub tracking: Value,
    pub last_sample: Option<DateTime<Utc>>,
    started: Option<DateTime<Utc>>,
    pub players: Vec<Player>,
    pub by_playtime: Vec<usize>,
    pub by_last_join: Vec<usize>,
    pub player_history: Series,
    pub tps: Series,
    pub mspt: Series,
    pub memory: Series,
    pub memory_limit: Series,
    pub memory_percent: Series,
    pub hourly: Option<[u64; 24]>,
    pub clients: Vec<(String, u64)>,
    pub versions: Vec<(String, u64)>,
    pub systems: Vec<(String, u64)>,
}

impl Snapshot {
    pub fn new(mut data: Value, last_sample: Option<DateTime<Utc>>) -> Self {
        let overview = data["overview"].take();
        let players: Vec<_> = match data["players"].take() {
            Value::Array(values) => values
                .into_iter()
                .map(|data| {
                    let name = data["name"]
                        .as_str()
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or("Unknown player");
                    Player {
                        id: text(&data, "uuid").to_owned().into(),
                        name: name.to_owned().into(),
                        search_name: name.to_ascii_lowercase(),
                        last_join: parse_time(text(&data, "lastJoin")),
                        data,
                    }
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut by_playtime: Vec<_> = (0..players.len()).collect();
        by_playtime.sort_unstable_by(|&a, &b| {
            playtime(&players[b].data)
                .total_cmp(&playtime(&players[a].data))
                .then_with(|| players[a].search_name.cmp(&players[b].search_name))
                .then_with(|| str::cmp(&players[a].id, &players[b].id))
        });
        let mut by_last_join = by_playtime.clone();
        by_last_join.sort_by_key(|&index| Reverse(players[index].last_join));
        let hourly = overview["hourlyJoins"]
            .as_object()
            .filter(|hours| !hours.is_empty())
            .map(|hours| {
                let mut buckets = [0; 24];
                for (hour, count) in hours {
                    if let Some(bucket) =
                        hour.parse::<usize>().ok().and_then(|i| buckets.get_mut(i))
                    {
                        *bucket = count.as_u64().unwrap_or_default();
                    }
                }
                buckets
            });
        Self {
            started: parse_time(text(&overview, "serverStartTime")),
            overview,
            tracking: data["trackingConfig"].take(),
            last_sample,
            by_playtime,
            by_last_join,
            player_history: series(&data["timeline"], |row| row["players"].as_f64()),
            tps: series(&data["tps"], |row| row["tps"].as_f64()),
            mspt: series(&data["mspt"], |row| row["mspt"].as_f64()),
            memory: series(&data["memory"], |row| row["usedMB"].as_f64()),
            memory_limit: series(&data["memory"], |row| row["maxMB"].as_f64()),
            memory_percent: series(&data["memory"], |row| memory_load(row, "usedMB", "maxMB")),
            hourly,
            clients: distribution(
                &data["clients"],
                "client",
                &players,
                "clientBrand",
                normalize_brand,
            ),
            versions: distribution(
                &data["versions"],
                "version",
                &players,
                "clientVersion",
                str::trim,
            ),
            systems: distribution(&data["operatingSystems"], "os", &players, "os", str::trim),
            players,
        }
    }

    pub fn uptime(&self, live: bool) -> String {
        let end = if live {
            Some(Utc::now())
        } else {
            self.last_sample
        };
        match (self.started, end) {
            (Some(start), Some(end)) => {
                duration(end.signed_duration_since(start).num_seconds() as f64)
            }
            _ => "Unavailable".into(),
        }
    }
}

fn distribution(
    series: &Value,
    key: &str,
    players: &[Player],
    fallback: &str,
    normalize: fn(&str) -> &str,
) -> Vec<(String, u64)> {
    let mut totals = BTreeMap::<&str, u64>::new();
    if let Some(series) = series.as_array() {
        for row in series {
            let name = normalize(text(row, key));
            if !name.is_empty()
                && let Some(count) = row["count"].as_u64()
            {
                let total = totals.entry(name).or_default();
                *total = total.saturating_add(count);
            }
        }
    }
    if totals.is_empty() {
        for player in players {
            let name = normalize(text(&player.data, fallback));
            if !name.is_empty() {
                *totals.entry(name).or_default() += 1;
            }
        }
    }
    let mut rows: Vec<_> = totals.into_iter().collect();
    rows.sort_by_key(|(_, count)| Reverse(*count));
    rows.into_iter()
        .map(|(name, count)| (name.to_owned(), count))
        .collect()
}

pub(super) fn normalize_brand(value: &str) -> &str {
    let value = value.trim();
    let lower = value.to_ascii_lowercase();
    for (part, name) in [
        ("lunar", "Lunar Client"),
        ("badlion", "Badlion Client"),
        ("blc", "Badlion Client"),
        ("fabric", "Fabric"),
        ("neoforge", "NeoForge"),
        ("forge", "Forge"),
        ("fml", "Forge"),
        ("quilt", "Quilt"),
        ("labymod", "LabyMod"),
        ("feather", "Feather"),
    ] {
        if lower.contains(part) {
            return name;
        }
    }
    if matches!(lower.as_str(), "vanilla" | "minecraft" | "brand") {
        "Vanilla"
    } else {
        value
    }
}

fn series(value: &Value, metric: impl Fn(&Value) -> Option<f64>) -> Series {
    let Some(rows) = value.as_array() else {
        return Rc::from([]);
    };
    let mut points: Vec<_> = rows
        .iter()
        .rev()
        .filter_map(|row| {
            let value = metric(row).filter(|value| *value >= 0. && value.is_finite())?;
            let at = parse_time(text(row, "timestamp"))?;
            Some(Sample { at, value })
        })
        .take(MAX_SAMPLES)
        .collect();
    points.sort_unstable_by_key(|point| point.at);
    points.into()
}

pub(super) fn parse_time(value: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|date| date.to_utc())
}

pub(super) fn timestamp(value: Option<DateTime<Utc>>) -> String {
    value.map_or_else(
        || "Unavailable".into(),
        |date| {
            date.with_timezone(&Local)
                .format("%b %d, %Y %H:%M")
                .to_string()
        },
    )
}

pub(super) fn count(value: &Value, key: &str) -> String {
    value[key]
        .as_u64()
        .map_or_else(|| "Unavailable".into(), |count| count.to_string())
}

pub(super) fn decimal(value: &Value, key: &str, unit: &str) -> String {
    value[key].as_f64().map_or_else(
        || "—".into(),
        |number| {
            if unit.is_empty() {
                format!("{number:.1}")
            } else {
                format!("{number:.1}\u{a0}{unit}")
            }
        },
    )
}

fn playtime(value: &Value) -> f64 {
    value["totalPlayTimeSeconds"].as_f64().unwrap_or(0.0)
}

pub(super) fn duration_counter(value: &Value, key: &str) -> String {
    value[key]
        .as_f64()
        .map_or_else(|| "Unavailable".into(), duration)
}

fn duration(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    let hours = seconds / 3600;
    let minutes = (seconds / 60) % 60;
    if hours >= 24 {
        format!("{}d {}h", hours / 24, hours % 24)
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else if minutes > 0 {
        format!("{minutes}m")
    } else {
        format!("{seconds}s")
    }
}

fn memory_load(value: &Value, used_key: &str, max_key: &str) -> Option<f64> {
    let used = value[used_key].as_f64()?;
    let max = value[max_key].as_f64().filter(|max| *max > 0.0)?;
    Some((100.0 * (used / max)).clamp(0.0, 100.0))
}

pub(super) fn memory_percent(overview: &Value) -> String {
    memory_load(overview, "memoryUsedMB", "memoryMaxMB")
        .map_or_else(|| "Unavailable".into(), |percent| format!("{percent:.0}%"))
}

pub(super) fn memory_summary(overview: &Value) -> String {
    match (
        overview["memoryUsedMB"].as_f64(),
        overview["memoryMaxMB"].as_f64(),
    ) {
        (Some(used), Some(max)) => format!("{used:.0} / {max:.0}\u{a0}MB"),
        (Some(used), None) => format!("{used:.0}\u{a0}MB in use"),
        _ => String::new(),
    }
}
