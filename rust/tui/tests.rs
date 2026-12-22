use crate::{
    app::{Tui, View},
    server::{ServerView, Tab},
    ui::Modal,
};
use catalyst::App;
use ratatui::{
    Terminal,
    backend::{Backend, TestBackend},
    crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
};
use serde_json::{Value, json};
use tempfile::TempDir;

pub fn tui() -> (TempDir, Tui) {
    let dir = tempfile::tempdir().unwrap();
    let mut tui = Tui::idle(App::new(dir.path()).unwrap());
    tui.test_jobs = Some(Default::default());
    tui.servers = vec![json!({
        "id": "test", "name": "Scratch", "framework": "Paper",
        "version": "1.21.1", "status": "Offline", "ramMB": 2048,
    })];
    tui.server = Some(ServerView::new("test".into()));
    (dir, tui)
}

fn tab(tui: &mut Tui, tab: Tab) {
    tui.view = View::Server;
    tui.server.as_mut().unwrap().tab = tab;
}

fn key(tui: &mut Tui, code: KeyCode) {
    tui.key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn ctrl(tui: &mut Tui, ch: char) {
    tui.key(KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL));
}

pub fn complete(tui: &mut Tui, action: &str, result: Result<Value, &str>) -> Value {
    let (actual, args, callback) = tui.test_jobs.as_mut().unwrap().pop_front().unwrap();
    assert_eq!(actual, action);
    callback(tui, result.map_err(str::to_owned));
    args
}

fn pending(tui: &Tui) -> usize {
    tui.test_jobs.as_ref().unwrap().len()
}

fn screen(tui: &mut Tui, width: u16, height: u16) -> String {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal.draw(|frame| tui.draw(frame)).unwrap();
    terminal
        .backend()
        .buffer()
        .content()
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn new_file(tui: &mut Tui, name: &str) {
    key(tui, KeyCode::Char('n'));
    tui.paste(name);
    key(tui, KeyCode::Enter);
}

fn open_editor(tui: &mut Tui, content: &str) {
    tab(tui, Tab::Files);
    tui.files_enter();
    complete(tui, "listServerFiles", Ok(json!([{"name": "config.txt"}])));
    key(tui, KeyCode::Enter);
    complete(tui, "readServerFile", Ok(json!({"content": content})));
}

#[test]
fn all_views_and_modals_render_at_small_and_large_sizes() {
    let (_dir, mut tui) = tui();
    for (width, height) in [(1, 1), (10, 3), (20, 5), (80, 24), (200, 60)] {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        for view in [View::Home, View::Create, View::Assistant, View::Prefs] {
            tui.view = view;
            terminal.draw(|frame| tui.draw(frame)).unwrap();
        }
        for server_tab in tui.server_tabs() {
            tab(&mut tui, server_tab);
            terminal.draw(|frame| tui.draw(frame)).unwrap();
        }
        for modal in [
            Modal::text("Error", "Example error"),
            Modal::input("Name", "Name of the file", "draft", |_, _| {}),
            Modal::confirm("Quit", "Discard changes?", |_| {}),
            Modal::select("Version", vec!["1.21.1".into()], |_, _| {}),
        ] {
            tui.modal = Some(modal);
            terminal.draw(|frame| tui.draw(frame)).unwrap();
        }
        tui.modal = None;
    }
}

#[test]
fn file_editor_cursor_survives_shrinking_and_growing() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, "first\nsecond\nthird");
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::End);
    let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
    terminal.draw(|frame| tui.draw(frame)).unwrap();
    let cursor = terminal.backend_mut().get_cursor_position().unwrap();
    for (width, height) in [(20, 5), (10, 3), (1, 1), (200, 60), (80, 24)] {
        terminal.backend_mut().resize(width, height);
        terminal.draw(|frame| tui.draw(frame)).unwrap();
    }
    assert_eq!(
        terminal.backend_mut().get_cursor_position().unwrap(),
        cursor
    );
    assert!(tui.typing());
}

#[test]
fn new_file_uses_create_only_and_opens_only_on_success() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Files);
    new_file(&mut tui, "server.properties");
    assert_eq!(
        complete(&mut tui, "createServerFile", Err("File already exists")),
        json!(["test", "server.properties"]),
    );
    assert_eq!(pending(&tui), 0);
    assert!(!tui.typing());
    new_file(&mut tui, "new.txt");
    assert_eq!(
        complete(&mut tui, "createServerFile", Ok(json!({}))),
        json!(["test", "new.txt"]),
    );
    complete(&mut tui, "listServerFiles", Ok(json!([])));
    assert_eq!(
        complete(&mut tui, "readServerFile", Ok(json!({"content": ""}))),
        json!(["test", "new.txt"])
    );
    ctrl(&mut tui, 's');
    assert_eq!(
        complete(&mut tui, "writeServerFile", Ok(json!({}))),
        json!(["test", "new.txt", "", ""]),
    );
}

#[test]
fn whitelist_and_banlist_wait_for_load_and_serialize_writes() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Players);
    tui.players_enter();
    for switch in ['w', 'b'] {
        key(&mut tui, KeyCode::Char(switch));
        key(&mut tui, KeyCode::Char('a'));
        assert!(tui.modal.is_none());
    }
    complete(&mut tui, "getWhitelist", Ok(json!(["Existing"])));
    complete(&mut tui, "getBanlist", Ok(json!(["Existing"])));
    for (switch, read, action) in [
        ('w', "getWhitelist", "saveWhitelist"),
        ('b', "getBanlist", "saveBanlist"),
    ] {
        key(&mut tui, KeyCode::Char(switch));
        key(&mut tui, KeyCode::Char('a'));
        tui.paste("First");
        key(&mut tui, KeyCode::Enter);
        key(&mut tui, KeyCode::Char('a'));
        assert!(tui.modal.is_none());
        assert_eq!(pending(&tui), 1);
        // The server banned or whitelisted someone after the tab was opened.
        complete(&mut tui, read, Ok(json!(["Existing", "InGame"])));
        assert_eq!(
            complete(&mut tui, action, Ok(json!({})))[1],
            json!(["Existing", "InGame", "First"])
        );
        key(&mut tui, KeyCode::Char('a'));
        tui.paste("Second");
        key(&mut tui, KeyCode::Enter);
        complete(&mut tui, read, Ok(json!(["Existing", "InGame", "First"])));
        assert_eq!(
            complete(&mut tui, action, Ok(json!({})))[1],
            json!(["Existing", "InGame", "First", "Second"])
        );
        key(&mut tui, KeyCode::Char('d'));
        key(&mut tui, KeyCode::Enter);
        complete(&mut tui, read, Ok(json!(["InGame", "Existing"])));
        assert_eq!(
            complete(&mut tui, action, Ok(json!({})))[1],
            json!(["InGame"])
        );
    }
}

#[test]
fn properties_require_a_successful_read_and_keep_entries_across_writes() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Properties);
    tui.props_enter();
    key(&mut tui, KeyCode::Char('a'));
    assert!(tui.modal.is_none());
    complete(
        &mut tui,
        "getServerProperties",
        Err("Could not read properties"),
    );
    key(&mut tui, KeyCode::Char('a'));
    assert!(tui.modal.is_none());
    key(&mut tui, KeyCode::Char('r'));
    let existing = json!({"key": "other-setting", "value": "original"});
    complete(&mut tui, "getServerProperties", Ok(json!([existing])));
    key(&mut tui, KeyCode::Char('a'));
    tui.paste("first=value");
    key(&mut tui, KeyCode::Enter);
    key(&mut tui, KeyCode::Char('a'));
    assert!(tui.modal.is_none());
    assert_eq!(pending(&tui), 1);
    // Minecraft wrote its own settings after the tab was opened.
    let secret = json!({"key": "management-server-secret", "value": "generated"});
    complete(
        &mut tui,
        "getServerProperties",
        Ok(json!([existing, secret])),
    );
    let first = json!({"key": "first", "value": "value"});
    assert_eq!(
        complete(&mut tui, "saveServerProperties", Ok(json!({})))[1],
        json!([existing, secret, first])
    );
    key(&mut tui, KeyCode::Char('a'));
    tui.paste("first=changed");
    key(&mut tui, KeyCode::Enter);
    complete(
        &mut tui,
        "getServerProperties",
        Ok(json!([existing, secret, first])),
    );
    assert_eq!(
        complete(&mut tui, "saveServerProperties", Ok(json!({})))[1],
        json!([existing, secret, {"key": "first", "value": "changed"}])
    );
    key(&mut tui, KeyCode::Char('d'));
    key(&mut tui, KeyCode::Enter);
    complete(
        &mut tui,
        "getServerProperties",
        Err("Could not read properties"),
    );
    assert_eq!(pending(&tui), 0);
}

#[test]
fn port_offer_never_saves_after_a_failed_read() {
    let (_dir, mut tui) = tui();
    tui.offer_port("test".into(), 25565);
    key(&mut tui, KeyCode::Enter);
    complete(
        &mut tui,
        "getServerProperties",
        Err("Could not read server.properties"),
    );
    assert_eq!(pending(&tui), 0);
    assert!(tui.status.as_ref().unwrap().1);
}

#[test]
fn stale_modrinth_lookup_does_not_open_a_picker_on_another_server() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Content);
    tui.content_enter();
    complete(&mut tui, "listModrinthInstalls", Ok(json!([])));
    let hit = json!({"projectId":"example", "title":"Example"});
    complete(&mut tui, "searchModrinth", Ok(json!({"hits":[hit]})));
    key(&mut tui, KeyCode::Enter);
    let mut other = tui.servers[0].clone();
    other["id"] = json!("other");
    tui.servers.push(other);
    tui.server = Some(ServerView::new("other".into()));
    tab(&mut tui, Tab::Content);
    complete(&mut tui, "listModrinthVersions", Ok(json!([{"id":"v1"}])));
    assert!(tui.modal.is_none());
    assert_eq!(pending(&tui), 0);
}

#[test]
fn modrinth_picker_submits_the_server_and_version_from_its_lookup() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Content);
    tui.content_enter();
    complete(&mut tui, "listModrinthInstalls", Ok(json!([])));
    complete(
        &mut tui,
        "searchModrinth",
        Ok(json!({"hits": [{"projectId": "example", "title": "Example"}]})),
    );
    key(&mut tui, KeyCode::Enter);
    complete(
        &mut tui,
        "listModrinthVersions",
        Ok(json!([{"id": "pinned"}])),
    );
    assert!(matches!(tui.modal, Some(Modal::Select { .. })));
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Enter);
    let args = complete(&mut tui, "installModrinthProject", Ok(json!({})));
    assert_eq!(args[0], "test");
    assert_eq!(args[1]["versionId"], "pinned");
    assert_eq!(args[1]["loader"], "paper");
    assert_eq!(args[1]["gameVersion"], "1.21.1");
}

#[test]
fn save_failure_and_newer_edits_keep_the_draft_dirty() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, "original");
    tui.paste("first ");
    ctrl(&mut tui, 's');
    assert_eq!(
        complete(
            &mut tui,
            "writeServerFile",
            Err("File too large to edit (> 2 MB)")
        ),
        json!(["test", "config.txt", "first original", "original"]),
    );
    assert!(tui.server.as_ref().unwrap().files.dirty());
    key(&mut tui, KeyCode::Esc);
    assert!(tui.typing());
    ctrl(&mut tui, 'c');
    assert!(matches!(tui.modal, Some(Modal::Confirm { .. })));
    assert!(!tui.quit);
    key(&mut tui, KeyCode::Esc);

    ctrl(&mut tui, 's');
    tui.paste("second ");
    complete(&mut tui, "writeServerFile", Ok(json!({})));
    assert!(tui.server.as_ref().unwrap().files.dirty());
    ctrl(&mut tui, 's');
    assert_eq!(
        complete(&mut tui, "writeServerFile", Ok(json!({}))),
        json!([
            "test",
            "config.txt",
            "first second original",
            "first original"
        ]),
    );
    assert!(!tui.server.as_ref().unwrap().files.dirty());
}

#[test]
fn disk_conflict_can_keep_reload_or_overwrite_a_draft() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, "one\r\ntwo\n");
    tui.paste("draft ");
    ctrl(&mut tui, 's');
    let args = complete(
        &mut tui,
        "writeServerFile",
        Err("The file changed on disk."),
    );
    assert_eq!(args[3], "one\r\ntwo\n");
    key(&mut tui, KeyCode::Enter);
    assert_eq!(pending(&tui), 0);
    assert!(tui.server.as_ref().unwrap().files.dirty());

    ctrl(&mut tui, 's');
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Enter);
    complete(&mut tui, "readServerFile", Err("Cannot read the file"));
    assert!(tui.server.as_ref().unwrap().files.dirty());
    key(&mut tui, KeyCode::Esc);
    ctrl(&mut tui, 's');
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Enter);
    assert_eq!(
        complete(&mut tui, "writeServerFile", Ok(json!({}))),
        json!(["test", "config.txt", "draft one\r\ntwo\n"]),
    );
    tui.paste("unsaved ");
    ctrl(&mut tui, 's');
    complete(
        &mut tui,
        "writeServerFile",
        Err("The file changed on disk."),
    );
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Enter);
    complete(
        &mut tui,
        "readServerFile",
        Ok(json!({"content": "external"})),
    );
    assert!(!tui.server.as_ref().unwrap().files.dirty());
    assert!(screen(&mut tui, 80, 24).contains("external"));
}

#[test]
fn the_editor_scrolls_sideways_and_keeps_untouched_line_breaks() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, &format!("a\r\nb\n{}END", "x".repeat(200)));
    key(&mut tui, KeyCode::Down);
    key(&mut tui, KeyCode::Down);
    assert!(!screen(&mut tui, 80, 24).contains("END"));
    key(&mut tui, KeyCode::End);
    assert!(screen(&mut tui, 80, 24).contains("END"));
    key(&mut tui, KeyCode::Home);
    key(&mut tui, KeyCode::Backspace);
    key(&mut tui, KeyCode::Up);
    key(&mut tui, KeyCode::End);
    key(&mut tui, KeyCode::Enter);
    ctrl(&mut tui, 's');
    assert_eq!(
        complete(&mut tui, "writeServerFile", Ok(json!({})))[2],
        format!("a\r\n\r\nb{}END", "x".repeat(200)),
    );
}

#[test]
fn a_file_that_is_not_text_cannot_be_overwritten() {
    let (_dir, mut tui) = tui();
    let open = |tui: &mut Tui, lossy: bool| {
        key(tui, KeyCode::Enter);
        let file = json!({"content": "level\u{fffd}data", "lossy": lossy});
        complete(tui, "readServerFile", Ok(file));
    };
    tab(&mut tui, Tab::Files);
    tui.files_enter();
    complete(&mut tui, "listServerFiles", Ok(json!([{"name": "x"}])));
    open(&mut tui, false);
    assert!(!screen(&mut tui, 80, 24).contains("read-only"));
    key(&mut tui, KeyCode::Esc);
    open(&mut tui, true);
    tui.paste("typed");
    ctrl(&mut tui, 's');
    assert_eq!(pending(&tui), 0);
    assert!(!tui.server.as_ref().unwrap().files.dirty());
    assert!(screen(&mut tui, 80, 24).contains("read-only"));
    key(&mut tui, KeyCode::Esc);
    assert!(!tui.typing());
}

#[test]
fn a_finished_deletion_leaves_another_open_server_alone() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Overview);
    key(&mut tui, KeyCode::Char('D'));
    key(&mut tui, KeyCode::Enter);
    tui.server = Some(ServerView::new("other".into()));
    let deletion = tui.test_jobs.as_mut().unwrap().pop_front().unwrap();
    open_editor(&mut tui, "draft");
    tui.paste("unsaved ");
    (deletion.2)(&mut tui, Ok(json!({})));
    assert!(tui.view == View::Server);
    assert!(tui.server.as_ref().unwrap().files.dirty());
}

#[test]
fn assistant_proposals_never_carry_over_to_another_server() {
    let (_dir, mut tui) = tui();
    let reply = json!({"reply": "Sure", "actions": [
        {"kind": "sendServerCommand", "serverId": "test", "command": "stop", "label": "Stop it"}
    ]});
    let ask = |tui: &mut Tui| {
        tui.view = View::Assistant;
        tui.paste("help");
        key(tui, KeyCode::Enter);
    };
    tui.assistant_enter(Some("test".into()));
    complete(&mut tui, "getAiAssistantSettings", Ok(json!({})));
    ask(&mut tui);
    complete(&mut tui, "sendAiAssistantMessage", Ok(reply.clone()));
    assert!(screen(&mut tui, 100, 30).contains("Stop it"));
    tui.assistant_enter(Some("other".into()));
    complete(&mut tui, "getAiAssistantSettings", Ok(json!({})));
    assert!(!screen(&mut tui, 100, 30).contains("Stop it"));

    tui.assistant_enter(Some("test".into()));
    complete(&mut tui, "getAiAssistantSettings", Ok(json!({})));
    ask(&mut tui);
    tui.assistant_enter(Some("other".into()));
    complete(&mut tui, "sendAiAssistantMessage", Ok(reply));
    assert!(!screen(&mut tui, 100, 30).contains("Stop it"));
}

#[test]
fn a_late_search_result_does_not_replace_a_newer_page() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Content);
    tui.content_enter();
    complete(&mut tui, "listModrinthInstalls", Ok(json!([])));
    let page = |title: &str| json!({"hits": [{"title": title}], "totalHits": 100});
    complete(&mut tui, "searchModrinth", Ok(page("First")));
    key(&mut tui, KeyCode::Char(']'));
    key(&mut tui, KeyCode::Char(']'));
    let late = tui.test_jobs.as_mut().unwrap().pop_front().unwrap();
    complete(&mut tui, "searchModrinth", Ok(page("Third")));
    (late.2)(&mut tui, Ok(page("Second")));
    assert!(screen(&mut tui, 100, 24).contains("Third"));
}

#[test]
fn declining_to_quit_brings_the_open_dialog_back() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, "draft");
    tui.paste("unsaved ");
    tui.modal = Some(Modal::input("Name", "", "", |t, name| t.notify(name)));
    tui.paste("typed");
    ctrl(&mut tui, 'c');
    ctrl(&mut tui, 'c');
    assert!(matches!(tui.modal, Some(Modal::Confirm { .. })));
    key(&mut tui, KeyCode::Esc);
    assert!(!tui.quit);
    key(&mut tui, KeyCode::Enter);
    assert_eq!(tui.status.as_ref().unwrap().0, "typed");
    assert!(tui.modal.is_none());
}

#[test]
fn deleting_nothing_leaves_a_file_unchanged() {
    let (_dir, mut tui) = tui();
    open_editor(&mut tui, "text");
    key(&mut tui, KeyCode::Backspace);
    key(&mut tui, KeyCode::End);
    key(&mut tui, KeyCode::Delete);
    assert!(!tui.server.as_ref().unwrap().files.dirty());
    key(&mut tui, KeyCode::Backspace);
    assert!(tui.server.as_ref().unwrap().files.dirty());
}

#[test]
fn a_file_that_never_opens_can_be_left() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Files);
    tui.files_enter();
    complete(&mut tui, "listServerFiles", Ok(json!([{"name": "x"}])));
    key(&mut tui, KeyCode::Enter);
    key(&mut tui, KeyCode::Char('d'));
    assert!(tui.modal.is_none());
    key(&mut tui, KeyCode::Esc);
    assert!(tui.view == View::Home);
}

#[test]
fn a_shorter_property_list_keeps_a_row_selected() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Properties);
    tui.props_enter();
    let many: Vec<_> = (0..40)
        .map(|n| json!({"key": format!("extra-{n}"), "value": "text"}))
        .collect();
    complete(&mut tui, "getServerProperties", Ok(json!(many)));
    for _ in 0..10 {
        key(&mut tui, KeyCode::PageDown);
    }
    tui.props_enter();
    complete(&mut tui, "getServerProperties", Ok(json!([])));
    key(&mut tui, KeyCode::Enter);
    assert!(tui.modal.is_some() || pending(&tui) == 1);
}

#[test]
fn a_version_picker_waits_for_the_open_dialog() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Content);
    tui.content_enter();
    complete(&mut tui, "listModrinthInstalls", Ok(json!([])));
    let hit = json!({"projectId": "example", "title": "Example"});
    complete(&mut tui, "searchModrinth", Ok(json!({"hits": [hit]})));
    key(&mut tui, KeyCode::Enter);
    key(&mut tui, KeyCode::Char('?'));
    complete(&mut tui, "listModrinthVersions", Ok(json!([{"id": "v1"}])));
    assert!(matches!(tui.modal, Some(Modal::Text { .. })));
    key(&mut tui, KeyCode::Esc);
    assert!(matches!(tui.modal, Some(Modal::Select { .. })));
}

#[test]
fn preferences_do_not_toggle_before_they_are_loaded() {
    let (_dir, mut tui) = tui();
    tui.view = View::Prefs;
    tui.prefs_enter();
    key(&mut tui, KeyCode::Enter);
    assert_eq!(pending(&tui), 3);
    complete(&mut tui, "isNgrokEnabled", Ok(json!(true)));
    complete(&mut tui, "getNgrokAuthtokenCensored", Ok(Value::Null));
    let settings = |on: bool| json!({"enabled": on, "provider": "openai"});
    complete(&mut tui, "getAiAssistantSettings", Ok(settings(false)));
    key(&mut tui, KeyCode::Enter);
    let args = complete(&mut tui, "setNgrokEnabled", Ok(json!({})));
    assert_eq!(args, json!([false]));
    tui.test_jobs.as_mut().unwrap().clear();

    tui.prefs_enter();
    let late = tui.test_jobs.as_mut().unwrap().pop_back().unwrap();
    tui.test_jobs.as_mut().unwrap().clear();
    for _ in 0..3 {
        key(&mut tui, KeyCode::Down);
    }
    key(&mut tui, KeyCode::Enter);
    complete(&mut tui, "updateAiAssistantSettings", Ok(settings(true)));
    (late.2)(&mut tui, Ok(settings(false)));
    key(&mut tui, KeyCode::Enter);
    let args = complete(&mut tui, "updateAiAssistantSettings", Ok(settings(false)));
    assert_eq!(args[0]["enabled"], false);
}

#[test]
fn the_assistant_chat_scrolls_and_leaves_errors_out_of_its_history() {
    let (_dir, mut tui) = tui();
    tui.view = View::Assistant;
    let ask = |tui: &mut Tui, text: &str, answer: Result<Value, &str>| {
        tui.paste(text);
        key(tui, KeyCode::Enter);
        complete(tui, "sendAiAssistantMessage", answer)
    };
    ask(&mut tui, "first question", Err("No connection"));
    assert!(screen(&mut tui, 80, 24).contains("No connection"));
    let args = ask(
        &mut tui,
        "second",
        Ok(json!({"reply": "line\n".repeat(60)})),
    );
    let sent = args[0]["messages"].to_string();
    assert!(sent.contains("first question") && !sent.contains("No connection"));
    assert!(!screen(&mut tui, 80, 24).contains("first question"));
    for _ in 0..20 {
        key(&mut tui, KeyCode::PageUp);
    }
    assert!(screen(&mut tui, 80, 24).contains("first question"));
    for _ in 0..7 {
        key(&mut tui, KeyCode::PageDown);
    }
    assert!(!screen(&mut tui, 80, 24).contains("first question"));
}

#[test]
fn a_late_answer_does_not_replace_a_newer_one() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Files);
    tui.files_enter();
    tui.files_enter();
    let late = tui.test_jobs.as_mut().unwrap().pop_front().unwrap();
    complete(
        &mut tui,
        "listServerFiles",
        Ok(json!([{"name": "new.txt"}])),
    );
    (late.2)(&mut tui, Ok(json!([{"name": "old.txt"}])));
    let shown = screen(&mut tui, 100, 24);
    assert!(shown.contains("new.txt") && !shown.contains("old.txt"));
}

#[test]
fn polling_waits_for_the_previous_answer() {
    let (_dir, mut tui) = tui();
    for (polled, jobs) in [
        (Tab::Overview, 2),
        (Tab::Console, 1),
        (Tab::Files, 1),
        (Tab::Backups, 1),
    ] {
        tab(&mut tui, polled);
        for _ in 0..2 {
            tui.server.as_mut().unwrap().poll_now();
            tui.server_tick();
        }
        assert_eq!(pending(&tui), jobs, "{polled:?}");
        tui.test_jobs.as_mut().unwrap().clear();
    }
}

#[test]
fn a_proposed_file_is_shown_before_it_is_approved() {
    let (_dir, mut tui) = tui();
    tui.assistant_enter(Some("test".into()));
    complete(&mut tui, "getAiAssistantSettings", Ok(json!({})));
    tui.view = View::Assistant;
    tui.paste("help");
    key(&mut tui, KeyCode::Enter);
    let content = format!("first: 1\n{}last: 2", "middle: 0\n".repeat(60));
    let action = json!({
        "kind": "writeServerFile", "serverId": "test", "relativePath": "plugins/a/config.yml",
        "content": content, "label": "Tidy up", "basedOn": "fingerprint",
    });
    complete(
        &mut tui,
        "sendAiAssistantMessage",
        Ok(json!({"reply": "Sure", "actions": [action]})),
    );
    ctrl(&mut tui, 'a');
    let shown = screen(&mut tui, 100, 30);
    for expected in ["plugins/a/config.yml", "62 lines", "first: 1", "y yes"] {
        assert!(shown.contains(expected), "{expected}");
    }
    assert!(!shown.contains("last: 2"));
    for _ in 0..5 {
        key(&mut tui, KeyCode::PageDown);
    }
    assert!(screen(&mut tui, 100, 30).contains("last: 2"));
    key(&mut tui, KeyCode::Char('y'));
    let error = "The file changed since the assistant read it.";
    assert_eq!(
        complete(&mut tui, "applyAiAssistantAction", Err(error))[0],
        action
    );
    assert!(screen(&mut tui, 100, 30).contains(error));
}

#[test]
fn an_unreadable_folder_shows_no_entries_of_the_previous_one() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Files);
    tui.files_enter();
    complete(
        &mut tui,
        "listServerFiles",
        Ok(json!([{"name": "old-entry", "path": "old-entry", "isDirectory": true}])),
    );
    assert!(screen(&mut tui, 100, 24).contains("old-entry"));
    key(&mut tui, KeyCode::Char('r'));
    complete(&mut tui, "listServerFiles", Err("Folder not found."));
    let shown = screen(&mut tui, 100, 24);
    assert!(!shown.contains("old-entry"));
    assert!(shown.contains("Folder not found."));
}

#[test]
fn a_rejected_player_name_comes_back_for_correction() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Players);
    tui.players_enter();
    complete(&mut tui, "getWhitelist", Ok(json!(["Existing"])));
    complete(&mut tui, "getBanlist", Ok(json!([])));
    key(&mut tui, KeyCode::Char('a'));
    tui.paste("Tpyo");
    key(&mut tui, KeyCode::Enter);
    complete(&mut tui, "getWhitelist", Ok(json!(["Existing"])));
    let error = "Minecraft does not know a player named Tpyo. Check the spelling.";
    complete(&mut tui, "saveWhitelist", Err(error));
    assert!(screen(&mut tui, 100, 24).contains(error));
    key(&mut tui, KeyCode::Esc);
    let shown = screen(&mut tui, 100, 24);
    assert!(shown.contains("Whitelist player") && shown.contains("Tpyo"));
    key(&mut tui, KeyCode::Esc);
    assert!(screen(&mut tui, 100, 24).contains("Existing"));
}

#[test]
fn restore_confirmation_shows_its_keys() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Backups);
    tui.backups_enter();
    complete(
        &mut tui,
        "getBackups",
        Ok(json!([{"name": "Nightly", "filename": "a.zip"}])),
    );
    key(&mut tui, KeyCode::Char('r'));
    assert!(screen(&mut tui, 80, 24).contains("y yes"));
}

#[test]
fn backup_interval_rejects_values_that_would_stop_the_schedule() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Backups);
    for (typed, saved) in [("NaN", false), ("inf", false), ("0", false), ("12", true)] {
        key(&mut tui, KeyCode::Char('a'));
        key(&mut tui, KeyCode::Down);
        key(&mut tui, KeyCode::Enter);
        key(&mut tui, KeyCode::Backspace);
        tui.paste(typed);
        key(&mut tui, KeyCode::Enter);
        assert_eq!(pending(&tui), usize::from(saved), "{typed}");
    }
    let args = complete(&mut tui, "updateServerSettings", Ok(json!({})));
    assert_eq!(args[1]["backupConfig"]["intervalHours"], 12.0);
}

#[test]
fn paste_inserts_lines_only_in_the_file_editor() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Console);
    tui.paste("say hello\r\nsay there\n");
    assert_eq!(
        tui.server.as_ref().unwrap().console.input.text,
        "say hello say there "
    );
    assert_eq!(pending(&tui), 0);
    tui.view = View::Assistant;
    tui.paste("hello\nthere");
    assert_eq!(pending(&tui), 0);
    assert!(screen(&mut tui, 80, 24).contains("hello there"));
    tui.modal = Some(Modal::input("Value", "", "", |t, value| t.notify(value)));
    tui.paste("one\ntwo");
    assert!(matches!(tui.modal, Some(Modal::Input { .. })));
    key(&mut tui, KeyCode::Enter);
    assert_eq!(tui.status.take().unwrap().0, "one two");
    tui.modal = Some(Modal::confirm("Confirm", "", |t| t.quit = true));
    tui.paste("y\n");
    assert!(!tui.quit);
    tui.modal = None;
    open_editor(&mut tui, "");
    tui.paste("first\r\nsecond\n");
    ctrl(&mut tui, 's');
    assert_eq!(
        complete(&mut tui, "writeServerFile", Ok(json!({})))[2],
        "first\nsecond\n",
    );
}

#[test]
fn ngrok_default_and_explicit_enabled_follow_global_setting() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Settings);
    for _ in 0..4 {
        key(&mut tui, KeyCode::Down);
    }
    for (setting, expected) in [
        (Value::Null, true),
        (json!(true), true),
        (json!(false), false),
    ] {
        if setting.is_null() {
            tui.servers[0].as_object_mut().unwrap().remove("useNgrok");
        } else {
            tui.servers[0]["useNgrok"] = setting;
        }
        let screen = screen(&mut tui, 100, 24);
        assert!(screen.contains(if expected {
            "on (follows global settings)"
        } else {
            "Share with ngrok    off"
        }));
        key(&mut tui, KeyCode::Enter);
        assert_eq!(
            complete(&mut tui, "updateServerSettings", Ok(json!({})))[1]["useNgrok"],
            !expected,
        );
        let servers = json!(tui.servers);
        complete(&mut tui, "getServers", Ok(servers));
    }
}

#[test]
fn export_tells_users_to_stop_a_running_server() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Overview);
    tui.servers[0]["status"] = json!("Online");
    key(&mut tui, KeyCode::Char('E'));
    assert_eq!(
        tui.status.take().unwrap().0,
        "Stop the server before exporting it."
    );
    assert_eq!(pending(&tui), 0);
    tui.servers[0]["status"] = json!("Offline");
    key(&mut tui, KeyCode::Char('E'));
    key(&mut tui, KeyCode::Enter);
    complete(&mut tui, "exportServer", Err("Server is running"));
    assert_eq!(
        tui.status.take().unwrap().0,
        "Stop the server before exporting it."
    );
}

#[test]
fn analytics_plots_each_series() {
    let (_dir, mut tui) = tui();
    tab(&mut tui, Tab::Analytics);
    tui.analytics_enter();
    complete(
        &mut tui,
        "getAnalyticsData",
        Ok(json!({"data": {
            "tps": [{"tps": 20}],
            "memory": [{"usedMB": 512}],
            "timeline": [{"players": 4}],
        }})),
    );
    let mut terminal = Terminal::new(TestBackend::new(100, 24)).unwrap();
    terminal.draw(|frame| tui.draw(frame)).unwrap();
    let buffer = terminal.backend().buffer();
    let rows: Vec<String> = buffer
        .content()
        .chunks(100)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    for title in ["TPS", "Memory (MB)", "Players online"] {
        let row = rows.iter().position(|row| row.contains(title)).unwrap();
        assert!(rows[row + 1].contains('█'), "No plotted cells for {title}");
    }
}
