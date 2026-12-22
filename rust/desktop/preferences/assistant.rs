mod view;

use std::sync::Arc;

use catalyst::App as Backend;
use gpui_kit::{
    component::{
        Disableable, IconName, WindowExt,
        button::{Button, ButtonVariants},
        dialog::DialogId,
        input::{InputEvent, Textarea, TextareaState},
        text::TextView,
    },
    prelude::FluentBuilder,
    *,
};
use serde_json::{Value, json};

use super::{column, failure, muted, ok, provider::Setup, row, run, text_action};
use crate::desktop::design::{Metrics, Palette, TypeRole, capsule, scroll, text, typography};

const GREETING: &str = "Ask me about this page, crashes, settings, configs, or commands.";
type ActionIndex = (usize, usize);

pub enum AssistantEvent {
    Settings,
    Close,
}

pub struct Assistant {
    pub(super) app: Arc<Backend>,
    pub(super) setup: Setup,
    input: Entity<TextareaState>,
    focus: FocusHandle,
    conversation: ScrollHandle,
    messages: Vec<Message>,
    sending: bool,
    send_error: Option<SharedString>,
    review: Option<ActionIndex>,
    review_tray: Option<DialogId>,
    applying: bool,
    route: String,
    title: String,
    /// What the current page shows, refreshed by the window as the user moves around.
    detail: String,
    server: Option<String>,
}

struct Message {
    user: bool,
    body: SharedString,
    proposals: Vec<Proposal>,
}

struct Proposal {
    data: Value,
    undo: bool,
    state: ActionState,
    /// Why the engine refused or failed the change.
    problem: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActionState {
    Proposed,
    Applying,
    Applied,
    Failed,
    Rejected,
}

impl Proposal {
    fn new(data: Value, target: &str, undo: bool) -> Option<Self> {
        if data["requiresConfirmation"].as_bool() != Some(true)
            || data["serverId"].as_str() != Some(target)
            || text(&data, "id").is_empty()
        {
            return None;
        }
        let fields = match text(&data, "kind") {
            "setServerProperty" => &["key", "value"][..],
            "writeServerFile" => &["relativePath", "content"][..],
            "sendServerCommand" => &["command"][..],
            _ => return None,
        };
        fields
            .iter()
            .all(|key| data[*key].is_string())
            .then_some(Self {
                data,
                undo,
                state: ActionState::Proposed,
                problem: None,
            })
    }

    fn target(&self) -> &str {
        text(&self.data, "serverId")
    }

    fn preview(&self) -> (String, &str, &'static str) {
        match text(&self.data, "kind") {
            "setServerProperty" => (
                format!("Set {} in server.properties", text(&self.data, "key")),
                text(&self.data, "value"),
                "Approve Change",
            ),
            "writeServerFile" => (
                format!(
                    "Replace the contents of {}",
                    text(&self.data, "relativePath")
                ),
                text(&self.data, "content"),
                "Replace File",
            ),
            _ => (
                "Send this command to the server console".into(),
                text(&self.data, "command"),
                "Send Command",
            ),
        }
    }
}

impl EventEmitter<AssistantEvent> for Assistant {}

impl Assistant {
    pub fn new(app: Arc<Backend>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let setup = Setup::new(window, cx);
        for (input, submits) in [
            (&setup.model, false),
            (&setup.url, false),
            (&setup.key, true),
        ] {
            cx.subscribe_in(
                input,
                window,
                move |this, _, event, window, cx| match event {
                    InputEvent::PressEnter { .. } if submits => this.submit_provider(window, cx),
                    InputEvent::Change => {
                        this.setup.save_error = None;
                        this.setup.saved_notice = false;
                        cx.notify();
                    }
                    _ => {}
                },
            )
            .detach();
        }
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Ask a question")
                .auto_grow(2, 5)
                .submit_on_enter(true)
        });
        cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.send_input(window, cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })
        .detach();
        cx.defer_in(window, |this, window, cx| this.load_provider(window, cx));
        Self {
            app,
            setup,
            input,
            focus: cx.focus_handle(),
            conversation: ScrollHandle::new(),
            messages: Vec::new(),
            sending: false,
            send_error: None,
            review: None,
            review_tray: None,
            applying: false,
            route: "/".into(),
            title: "Dashboard".into(),
            detail: String::new(),
            server: None,
        }
    }

    /// Whether the user turned the assistant on in Settings; the toolbar hides it otherwise.
    pub fn enabled(&self) -> bool {
        self.setup.enabled()
    }

    pub fn set_context(
        &mut self,
        route: &str,
        title: &str,
        server_id: Option<&str>,
        cx: &mut Context<Self>,
    ) {
        if self.route == route && self.title == title && self.server.as_deref() == server_id {
            return;
        }
        self.route.clear();
        self.route.push_str(route);
        self.title.clear();
        self.title.push_str(title);
        self.server = server_id.map(str::to_owned);
        self.review = None;
        cx.notify();
    }

    /// Keeps the description of the current page fresh; no repaint needed.
    pub fn set_detail(&mut self, detail: String) {
        if self.detail != detail {
            self.detail = detail;
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_review(window, cx);
        cx.emit(AssistantEvent::Close);
        cx.notify();
    }

    fn dismiss_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review = None;
        if let Some(dialog) = self.review_tray.take() {
            window.close_dialog_by_id(dialog, cx);
        }
        cx.notify();
    }

    fn can_interact(&self) -> bool {
        self.setup.ready() && !self.sending && !self.applying
    }

    fn send_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_interact() {
            return;
        }
        let value = self.input.read(cx).value();
        let body = value.trim();
        if !body.is_empty() {
            self.input
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.send(body, window, cx);
        }
    }

    fn send(&mut self, body: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_interact() {
            return;
        }
        self.sending = true;
        self.send_error = None;
        let server = self.server.clone();
        self.messages.push(Message {
            user: true,
            body: body.to_owned().into(),
            proposals: Vec::new(),
        });
        let mut history = Vec::with_capacity(self.messages.len() + 1);
        history.push(json!({"role": "assistant", "content": GREETING}));
        history.extend(self.messages.iter().map(|message| json!({
            "role": if message.user { "user" } else { "assistant" }, "content": message.body.as_ref(),
        })));
        let mut context = json!({
            "route": self.route,
            "pageTitle": self.title,
            "pageDetail": self.detail,
        });
        if let Some(server) = &server {
            context["serverId"] = json!(server);
        }
        if let Ok(locale) = std::env::var("LANG") {
            context["locale"] = json!(
                locale
                    .split('.')
                    .next()
                    .unwrap_or(&locale)
                    .replace('_', "-")
            );
        }
        self.conversation.scroll_to_bottom();
        run(
            self.app.clone(),
            "sendAiAssistantMessage",
            json!([{"messages": history, "context": context}]),
            window,
            cx,
            move |this, result, window, cx| {
                this.sending = false;
                match result {
                    Ok(mut result) if ok(&result) => {
                        let proposals = match (server, result["actions"].take()) {
                            (Some(server), Value::Array(actions)) => actions
                                .into_iter()
                                .filter_map(|data| Proposal::new(data, &server, false))
                                .collect(),
                            _ => Vec::new(),
                        };
                        this.messages.push(Message {
                            user: false,
                            body: text(&result, "reply").to_owned().into(),
                            proposals,
                        });
                    }
                    result => {
                        this.send_error = Some(match result {
                            Err(message) => format!("Couldn’t get an answer: {message}").into(),
                            Ok(_) => "Couldn’t get an answer. Try again.".into(),
                        });
                        if let Some(message) = this.messages.pop()
                            && this.input.read(cx).text().len() == 0
                        {
                            this.input
                                .update(cx, |input, cx| input.set_value(message.body, window, cx));
                        }
                    }
                }
                this.conversation.scroll_to_bottom();
                cx.notify();
            },
        );
        cx.notify();
    }

    fn proposal(&self, (message, action): ActionIndex) -> &Proposal {
        &self.messages[message].proposals[action]
    }

    fn can_review(&self, proposal: &Proposal) -> bool {
        self.can_interact()
            && proposal.state == ActionState::Proposed
            && self.server.as_deref() == Some(proposal.target())
    }

    fn approve(&mut self, index: ActionIndex, window: &mut Window, cx: &mut Context<Self>) {
        if self.review != Some(index) || !self.can_review(self.proposal(index)) {
            return;
        }
        let (message, action) = index;
        self.dismiss_review(window, cx);
        self.applying = true;
        let proposal = &mut self.messages[message].proposals[action];
        proposal.state = ActionState::Applying;
        run(
            self.app.clone(),
            "applyAiAssistantAction",
            json!([proposal.data]),
            window,
            cx,
            move |this, result, _, cx| {
                this.applying = false;
                let proposal = &mut this.messages[message].proposals[action];
                match result {
                    Ok(mut response) if ok(&response) => {
                        proposal.state = ActionState::Applied;
                        if let Some(undo) =
                            Proposal::new(response["undoAction"].take(), proposal.target(), true)
                        {
                            this.messages[message].proposals.push(undo);
                        }
                    }
                    result => {
                        proposal.state = ActionState::Failed;
                        proposal.problem = result.err();
                    }
                }
                cx.notify();
            },
        );
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_proposed_file_is_shown_in_full_and_sent_back_unchanged() {
        let action = json!({
            "id": "writeServerFile:config/a.yml", "kind": "writeServerFile", "serverId": "one",
            "relativePath": "config/a.yml", "content": "a: 1\nb: 2\n",
            "requiresConfirmation": true, "basedOn": "fingerprint",
        });
        let proposal = Proposal::new(action.clone(), "one", false).expect("a valid proposal");
        assert_eq!(proposal.data, action);
        assert_eq!(proposal.preview().1, "a: 1\nb: 2\n");
        assert!(Proposal::new(action, "two", false).is_none());
    }
}
