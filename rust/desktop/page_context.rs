//! A short plain description of what is on screen, so the assistant can answer
//! about the page the user is looking at. It names places and states only: no field
//! values from settings, so keys and tokens never reach the model.

use super::*;

impl Desktop {
    pub(super) fn page_detail(&self, cx: &App) -> String {
        let servers = || {
            let records = &self.registry.read(cx).records;
            if records.is_empty() {
                return "no servers yet".to_owned();
            }
            records
                .iter()
                .take(12)
                .map(|record| {
                    format!(
                        "{} ({}, {}, players {})",
                        text(record, "name"),
                        text(record, "framework"),
                        text(record, "status"),
                        text(record, "players")
                    )
                })
                .collect::<Vec<_>>()
                .join("; ")
        };
        match self.page {
            Page::Dashboard => format!("Home with a summary and a card per server: {}", servers()),
            Page::Servers => format!("the server list: {}", servers()),
            Page::Analytics => "player analytics across servers".into(),
            Page::Settings => self.preferences.read(cx).describe(),
            Page::Server => {
                let Some(server) = &self.server else {
                    return String::new();
                };
                let record = server.overview.read(cx).record();
                let label = TABS
                    .iter()
                    .find(|(tab, _)| *tab == server.tab)
                    .map_or("Overview", |(_, label)| *label);
                let shown = match server.tab {
                    Tab::Overview => format!(
                        "status {}, players {}, the live console",
                        text(record, "status"),
                        text(record, "players")
                    ),
                    Tab::Content => server
                        .catalog
                        .as_ref()
                        .map_or_else(String::new, |catalog| catalog.read(cx).describe()),
                    Tab::Files => server.files.read(cx).describe(),
                    Tab::Properties => "server.properties settings and the whitelist".into(),
                    Tab::Analytics => "this server's player analytics".into(),
                    Tab::Settings => "this server's settings".into(),
                };
                format!(
                    "server \"{}\" ({} {}), {label} tab: {shown}",
                    text(record, "name"),
                    text(record, "framework"),
                    text(record, "version")
                )
            }
        }
    }
}
