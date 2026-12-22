mod port;
mod view;

use crate::desktop::tray::TrayExt;

use super::{
    console,
    design::{self, Palette, column, row, text},
    run, service,
};
use catalyst::App as Services;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::{
    component::{
        Disableable, WindowExt,
        button::{Button, ButtonVariants},
        input::{Input, InputEvent, InputState},
    },
    *,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) struct Overview {
    service: Arc<Services>,
    id: String,
    record: Value,
    input: Entity<InputState>,
    _input: Subscription,
    logs: Vec<console::Line>,
    stats: Value,
    props: Value,
    tunnel: Value,
    disk: Option<u64>,
    ip: Option<String>,
    seen: u64,
    properties: u64,
    last_sample: Option<Instant>,
    reading: bool,
    scroll: ScrollHandle,
    working: bool,
    message: Option<(bool, String)>,
    history: Rc<VecDeque<[Option<f64>; 3]>>,
    /// Shows the real address for a moment while addresses are hidden.
    reveal: bool,
    /// Commands sent from this console, newest last, for arrow-key recall like in Minecraft.
    commands: VecDeque<String>,
    /// Which sent command the arrow keys show, counted back from the newest.
    recall: Option<usize>,
}

const COMMAND_HISTORY: usize = 50;

impl Overview {
    pub fn new(
        service: Arc<Services>,
        record: &Value,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Minecraft command"));
        let subscription = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.send(window, cx);
            }
        });
        let mut this = Self {
            service,
            id: text(record, "id").into(),
            record: record.clone(),
            input,
            _input: subscription,
            logs: Vec::new(),
            stats: Value::Null,
            props: Value::Null,
            tunnel: Value::Null,
            disk: None,
            ip: None,
            seen: 0,
            properties: u64::MAX,
            last_sample: None,
            reading: false,
            scroll: ScrollHandle::new(),
            working: false,
            message: None,
            history: Default::default(),
            reveal: false,
            commands: VecDeque::new(),
            recall: None,
        };
        run(
            this.service.clone(),
            "getLocalIp",
            json!([]),
            window,
            cx,
            |this, result, _, _| {
                this.ip = result.ok().and_then(|v| v.as_str().map(str::to_owned));
            },
        );
        this.poll(window, cx);
        this
    }

    pub fn record(&self) -> &Value {
        &self.record
    }
    pub fn set_server(&mut self, record: Value, cx: &mut Context<Self>) {
        if self.record != record {
            let status = text(&record, "status");
            if text(&self.record, "status") != status {
                self.last_sample = None;
                if status != "Online" {
                    self.history = Default::default();
                }
            }
            self.record = record;
            cx.notify();
        }
    }

    pub fn poll(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let rev = self.service.event_revision("consoleOutput");
        if !self.reading && (self.logs.is_empty() && self.last_sample.is_none() || rev != self.seen)
        {
            self.seen = rev;
            self.reading = true;
            service::refresh(
                self.service.clone(),
                "getServerLogs",
                json!([self.id]),
                w,
                cx,
                |this, result, _, _| {
                    this.reading = false;
                    if let Ok(Value::Array(logs)) = result {
                        let logs: Vec<_> = logs.iter().map(console::Line::new).collect();
                        // Output of another server wakes this console too.
                        if this.logs == logs {
                            return false;
                        }
                        // Follow new output only while the reader is at the bottom, so
                        // scrolling up to read or select isn't yanked away.
                        let following = this.logs.is_empty()
                            || this.scroll.offset().y <= -this.scroll.max_offset().y + px(24.);
                        this.logs = logs;
                        if following {
                            this.scroll.scroll_to_bottom();
                        }
                        return true;
                    }
                    false
                },
            );
        }
        let revision = service::activity(cx).properties;
        if self.properties != revision {
            self.properties = revision;
            run(
                self.service.clone(),
                "getServerProperties",
                json!([self.id]),
                w,
                cx,
                |this, result, _, _| {
                    if let Ok(v) = result {
                        this.props = v;
                    }
                },
            );
            run(
                self.service.clone(),
                "getServerDiskUsage",
                json!([self.id]),
                w,
                cx,
                |this, result, _, _| {
                    if let Ok(v) = result {
                        this.disk = v["bytes"].as_u64();
                    }
                },
            );
        }
        let online = text(&self.record, "status") == "Online";
        if self
            .last_sample
            .is_none_or(|last| online && last.elapsed() > Duration::from_secs(3))
        {
            self.last_sample = Some(Instant::now());
            service::refresh(
                self.service.clone(),
                "getServerStats",
                json!([self.id]),
                w,
                cx,
                |this, result, _, _| {
                    if let Ok(v) = result {
                        let online = text(&this.record, "status") == "Online";
                        let changed = online || this.stats != v;
                        if online {
                            let history = Rc::make_mut(&mut this.history);
                            if history.len() == 60 {
                                history.pop_front();
                            }
                            history.push_back(
                                ["playerCount", "memoryUsedMB", "tps"]
                                    .map(|key| v[key].as_f64().filter(|n| n.is_finite())),
                            );
                        }
                        this.stats = v;
                        return changed;
                    }
                    false
                },
            );
            service::refresh(
                self.service.clone(),
                "getNgrokStatus",
                json!([self.id]),
                w,
                cx,
                |this, result, _, _| match result {
                    Ok(v) if this.tunnel != v => {
                        this.tunnel = v;
                        true
                    }
                    _ => false,
                },
            );
        }
    }

    fn mutate(
        &mut self,
        action: &'static str,
        args: Value,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.working {
            return;
        }
        if (action.starts_with("startServer") || action == "restartServer")
            && service::installing(cx)
        {
            // A server that starts now could load half of the change.
            self.message = Some((
                true,
                "Wait for the plugin or mod change to finish, then try again.".into(),
            ));
            cx.notify();
            return;
        }
        self.working = true;
        self.message = None;
        cx.notify();
        run(
            self.service.clone(),
            action,
            args,
            w,
            cx,
            move |this, result, w, cx| {
                this.working = false;
                match result {
                    Ok(data) => {
                        if let Some(warning) = data["tunnelWarning"].as_str() {
                            this.message = Some((true, warning.into()));
                        }
                        if action == "acceptEula" {
                            this.mutate("startServerWithSharing", json!([this.id]), w, cx);
                        }
                        if action == "exportServer" {
                            this.message = Some((false, "Server export saved.".into()));
                        }
                    }
                    Err(error) => match port::taken_port(&error)
                        .filter(|_| action.starts_with("startServer"))
                    {
                        Some(taken) => this.offer_port(taken, w, cx),
                        None => this.message = Some((true, error)),
                    },
                }
                this.last_sample = None;
                this.poll(w, cx);
            },
        );
    }

    pub fn start(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.record["eulaAccepted"] != false {
            self.mutate("startServerWithSharing", json!([self.id]), w, cx);
            return;
        }
        let this = cx.weak_entity();
        w.open_tray(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog.title("Accept the Minecraft EULA").child(
                row()
                    .justify_end()
                    .gap_2()
                    .child(
                        Button::new("read-eula")
                            .ghost()
                            .label("Read EULA")
                            .on_click(|_, _, cx| cx.open_url("https://www.minecraft.net/eula")),
                    )
                    .child(
                        Button::new("accept-eula")
                            .primary()
                            .label("Accept and start")
                            .on_click(move |_, w, cx| {
                                w.close_dialog(cx);
                                let _ = this.update(cx, |this, cx| {
                                    this.mutate("acceptEula", json!([this.id]), w, cx)
                                });
                            }),
                    ),
            )
        });
    }

    fn send(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if text(&self.record, "status") != "Online" || self.working {
            return;
        }
        let value = self.input.read(cx).value();
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        if self.commands.back().map(String::as_str) != Some(value) {
            if self.commands.len() == COMMAND_HISTORY {
                self.commands.pop_front();
            }
            self.commands.push_back(value.to_owned());
        }
        self.recall = None;
        self.mutate("sendCommand", json!([self.id, value]), w, cx);
        self.input
            .update(cx, |input, cx| input.set_value("", w, cx));
    }

    /// Up shows older commands, down newer ones and finally an empty line again.
    fn recall(&mut self, older: bool, w: &mut Window, cx: &mut Context<Self>) {
        if self.commands.is_empty() {
            return;
        }
        let last = self.commands.len() - 1;
        self.recall = match (self.recall, older) {
            (None, true) => Some(0),
            (None, false) => None,
            (Some(back), true) => Some((back + 1).min(last)),
            (Some(0), false) => None,
            (Some(back), false) => Some(back - 1),
        };
        let value = self
            .recall
            .and_then(|back| self.commands.get(last - back))
            .cloned()
            .unwrap_or_default();
        self.input
            .update(cx, |input, cx| input.set_value(value, w, cx));
        cx.notify();
    }

    fn export(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        run(
            self.service.clone(),
            "pickExportPath",
            json!([text(&self.record, "name")]),
            w,
            cx,
            |this, result, w, cx| match result {
                Ok(Value::String(path)) => {
                    this.mutate("exportServer", json!([this.id, path]), w, cx)
                }
                Err(error) => this.message = Some((true, error)),
                _ => {}
            },
        );
    }

    fn port(&self) -> u16 {
        self.props
            .as_array()
            .and_then(|items| items.iter().find(|item| text(item, "key") == "server-port"))
            .and_then(|item| text(item, "value").trim().parse().ok())
            .unwrap_or(25565)
    }
}
