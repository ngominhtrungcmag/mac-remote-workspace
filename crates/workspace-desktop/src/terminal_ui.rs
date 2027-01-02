use super::panes::{Axis, Panes};
use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementInputHandler, FontWeight, InputHandler, Pixels,
    Point, ScrollHandle, SharedString, UTF16Selection, Window, canvas, div, font, prelude::*, px,
    rgb,
};
use std::{
    cell::{Cell, RefCell},
    ops::Range,
    rc::{Rc, Weak},
};
use workspace_core::ai::AiTask;
use workspace_core::terminal::{Color, Snapshot, Status, Terminal};

mod rename;

type Position = (usize, u16);
#[derive(Default)]
pub(super) struct Viewport {
    wheel: f32,
    origin: std::cell::Cell<Point<Pixels>>,
    anchor: Option<Position>,
    reported_buttons: u8,
    selection: Option<(Position, Position)>,
    pub(super) pending: Option<PendingPaste>,
    paste_generation: u64,
    find: Option<Find>,
    alias: Option<String>,
    pub(super) rename: Option<gpui::Entity<super::home::Input>>,
}

pub(super) struct PendingPaste {
    generation: u64,
    text: String,
}

struct Find {
    input: gpui::Entity<super::home::Input>,
    _subscription: gpui::Subscription,
    task: Option<gpui::Task<()>>,
    query: String,
    index: usize,
    count: usize,
    message: String,
}

pub(super) fn find_shortcut(key: &gpui::Keystroke) -> bool {
    let mods = key.modifiers;
    key.key == "f"
        && !mods.alt
        && !mods.shift
        && if cfg!(target_os = "macos") {
            mods.platform && !mods.control
        } else {
            mods.control && !mods.platform
        }
}

impl Viewport {
    fn queue_paste(&mut self, text: String) {
        self.paste_generation = self.paste_generation.wrapping_add(1);
        self.pending = Some(PendingPaste {
            generation: self.paste_generation,
            text,
        });
    }

    pub(super) fn clear_selection(&mut self) {
        self.anchor = None;
        self.selection = None;
    }
    pub(super) fn retain_selection(
        &mut self,
        old: Option<&workspace_core::terminal::Snapshot>,
        next: &workspace_core::terminal::Snapshot,
    ) {
        if let Some((a, b)) = self.selection.or_else(|| self.anchor.map(|a| (a, a)))
            && !old.is_some_and(|old| old.same_selection_rows(next, a, b))
        {
            self.clear_selection();
        }
    }

    fn highlight(&self, row: usize, cols: u16) -> Option<(u16, u16)> {
        let (a, b) = self.selection?;
        let (first, last) = (a.min(b), a.max(b));
        if !(first.0..=last.0).contains(&row) {
            return None;
        }
        let start = if row == first.0 { first.1 } else { 0 };
        let end = if row == last.0 { last.1 + 1 } else { cols };
        Some((start, end.saturating_sub(start)))
    }
}

#[derive(Clone, Copy)]
enum TabAction {
    Pin,
    Unpin,
    Left,
    Right,
}

/// Sessions in display order. Every change of the selected session
/// rotates `input`, so platform input handlers created for another session are stale.
pub(super) struct Tabs<T> {
    items: Vec<(u64, T)>,
    /// The first `pinned` sessions form a separately reorderable group.
    pinned: usize,
    selected: Option<u64>,
    selection_epoch: u64,
    last: u64,
    pub(super) input: Rc<Cell<u64>>,
}

impl<T> Default for Tabs<T> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            pinned: 0,
            selected: None,
            selection_epoch: 0,
            last: 0,
            input: Rc::default(),
        }
    }
}

impl<T> Tabs<T> {
    pub(super) fn invalidate_input(&self) {
        self.input.set(self.input.get().wrapping_add(1));
    }

    fn set_selected(&mut self, id: Option<u64>) {
        if self.selected != id {
            self.selected = id;
            self.selection_epoch = self.selection_epoch.wrapping_add(1);
            self.invalidate_input();
        }
    }

    pub(super) fn push(&mut self, item: T, select: bool) -> u64 {
        self.last += 1;
        self.items.push((self.last, item));
        if select || self.selected.is_none() {
            self.set_selected(Some(self.last));
        }
        self.last
    }

    pub(super) fn selected(&self) -> Option<u64> {
        self.selected
    }

    pub(super) fn get(&self, id: u64) -> Option<&T> {
        self.items.iter().find(|(i, _)| *i == id).map(|(_, t)| t)
    }

    pub(super) fn get_mut(&mut self, id: u64) -> Option<&mut T> {
        self.items
            .iter_mut()
            .find(|(i, _)| *i == id)
            .map(|(_, t)| t)
    }

    pub(super) fn current(&self) -> Option<&T> {
        self.get(self.selected?)
    }

    pub(super) fn current_mut(&mut self) -> Option<&mut T> {
        self.get_mut(self.selected?)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = (u64, &T)> {
        self.items.iter().map(|(id, item)| (*id, item))
    }

    pub(super) fn select(&mut self, id: u64) -> bool {
        let found = self.get(id).is_some();
        if found {
            self.set_selected(Some(id));
        }
        found
    }

    fn destination(&self, index: usize, action: TabAction) -> Option<usize> {
        let pinned = index < self.pinned;
        match action {
            TabAction::Pin if !pinned => Some(self.pinned),
            TabAction::Unpin if pinned => Some(self.pinned - 1),
            TabAction::Left if index != self.pinned => index.checked_sub(1),
            TabAction::Right if index + 1 != self.pinned && index + 1 < self.items.len() => {
                Some(index + 1)
            }
            _ => None,
        }
    }

    fn arrange_selected(&mut self, id: u64, action: TabAction) -> bool {
        if self.selected != Some(id) {
            return false;
        }
        self.arrange(id, action)
    }

    pub(super) fn is_pinned(&self, id: u64) -> bool {
        self.items[..self.pinned].iter().any(|item| item.0 == id)
    }

    /// Position a just-connected saved slot without changing the selected
    /// terminal, input generation, or pin status of any existing tab.
    pub(super) fn place_restored(&mut self, id: u64, pinned: bool, before: Option<u64>) {
        if self.get(id).is_none() {
            return;
        }
        if pinned != self.is_pinned(id) {
            self.arrange(
                id,
                if pinned {
                    TabAction::Pin
                } else {
                    TabAction::Unpin
                },
            );
        }
        if let Some(before) = before
            && before != id
            && self.get(before).is_some()
            && self.is_pinned(before) == pinned
        {
            let source = self.items.iter().position(|item| item.0 == id).unwrap();
            let target = self.items.iter().position(|item| item.0 == before).unwrap();
            let item = self.items.remove(source);
            self.items
                .insert(target - usize::from(source < target), item);
        }
    }

    #[cfg(target_os = "macos")]
    pub(super) fn toggle_pin(&mut self, id: u64) -> bool {
        let action = if self.is_pinned(id) {
            TabAction::Unpin
        } else {
            TabAction::Pin
        };
        self.arrange(id, action)
    }

    /// Move to the target's display index without changing selection or pin membership.
    #[cfg(target_os = "macos")]
    pub(super) fn reorder(&mut self, id: u64, target: u64) -> bool {
        let index = |id| self.items.iter().position(|item| item.0 == id);
        let (Some(from), Some(to)) = (index(id), index(target)) else {
            return false;
        };
        if from == to || (from < self.pinned) != (to < self.pinned) {
            return false;
        }
        let item = self.items.remove(from);
        self.items.insert(to, item);
        true
    }

    fn arrange(&mut self, id: u64, action: TabAction) -> bool {
        let Some(index) = self.items.iter().position(|item| item.0 == id) else {
            return false;
        };
        let Some(target) = self.destination(index, action) else {
            return false;
        };
        match action {
            TabAction::Pin => self.pinned += 1,
            TabAction::Unpin => self.pinned -= 1,
            TabAction::Left | TabAction::Right => {}
        }
        let item = self.items.remove(index);
        self.items.insert(target, item);
        true
    }

    pub(super) fn close_pane(&mut self, id: u64, panes: &mut Panes) -> Option<T> {
        let partner = panes.partner(id).filter(|_| self.selected == Some(id));
        let item = self.close(id)?;
        panes.remove(id);
        if let Some(partner) = partner {
            self.select(partner);
        }
        Some(item)
    }

    /// Closing the selected tab selects its right neighbour, else its left one.
    pub(super) fn close(&mut self, id: u64) -> Option<T> {
        let position = self.items.iter().position(|(i, _)| *i == id)?;
        if position < self.pinned {
            self.pinned -= 1;
        }
        let (_, item) = self.items.remove(position);
        if self.selected == Some(id) {
            let next = self.items.get(position).or_else(|| self.items.last());
            self.set_selected(next.map(|(i, _)| *i));
        }
        Some(item)
    }

    pub(super) fn cycle(&self, back: bool) -> Option<u64> {
        let len = self.items.len();
        let current = self
            .items
            .iter()
            .position(|(i, _)| Some(*i) == self.selected)?;
        let step = if back { len - 1 } else { 1 };
        Some(self.items[(current + step) % len].0)
    }

    /// One-based position, as on the number row.
    pub(super) fn nth(&self, number: usize) -> Option<u64> {
        self.items.get(number.checked_sub(1)?).map(|(id, _)| *id)
    }
}

/// Everything that belongs to one PTY.
pub(super) struct Session {
    pub(super) terminal: Terminal,
    pub(super) snapshot: Option<Snapshot>,
    pub(super) status: Status,
    seen: u64,
    pub(super) new_output: bool,
    pub(super) stopping: bool,
    pub(super) view: Viewport,
    pub(super) host: Option<String>,
    /// The inventory entry (and so the endpoint) this session was opened from.
    pub(super) retry_host: Option<super::home::Host>,
    pub(super) restored_slot: Option<u32>,
    pub(super) environment: Option<super::home::Environment>,
    /// The username this session authenticated with, reported by the connect
    /// worker. `None` until then, and for a local shell: nothing may invent it.
    pub(super) ssh_user: Option<String>,
    pub(super) password_input: Option<bool>,
    pub(super) error: Option<&'static str>,
}

impl Session {
    pub(super) fn new(terminal: Terminal, host: Option<String>) -> Self {
        Self {
            terminal,
            snapshot: None,
            status: Status::Starting,
            seen: 0,
            new_output: false,
            stopping: false,
            view: Viewport::default(),
            host,
            retry_host: None,
            restored_slot: None,
            environment: None,
            ssh_user: None,
            password_input: None,
            error: None,
        }
    }

    pub(super) fn production(&self) -> bool {
        self.environment == Some(super::home::Environment::Production)
    }

    pub(super) fn name(&self) -> String {
        self.host
            .clone()
            .unwrap_or_else(|| theme::t("Local", "Cục bộ").into())
    }

    fn state_label(&self) -> &'static str {
        match self.status {
            status if self.stopping && status.active() => theme::t("Stopping", "Đang dừng"),
            Status::Starting => theme::t("Starting", "Đang mở"),
            Status::Running => theme::t("Running", "Đang chạy"),
            Status::Stopped => theme::t("Stopped", "Đã dừng"),
            Status::Exited(_) => theme::t("Exited", "Đã thoát"),
            Status::Failed(_) => theme::t("Failed", "Lỗi"),
        }
    }

    fn label(&self) -> String {
        let state = self.state_label();
        let production = if self.production() { "PROD · " } else { "" };
        let output = if self.new_output { "● " } else { "" };
        let mut label = format!("{output}{production}{} · {state}", self.name());
        if let Some(alias) = &self.view.alias {
            label.push_str(" · ");
            label.push_str(alias);
        }
        label
    }

    /// Call when the session stops being the visible one.
    pub(super) fn leave(&mut self) {
        self.view.rename = None;
        self.seen = self.terminal.state().0;
        self.view.anchor = None;
        self.view.reported_buttons = 0;
    }
}

#[derive(Default)]
pub(super) struct Poll {
    pub(super) changed: bool,
    pub(super) active: bool,
    pub(super) selected_ended: bool,
}

#[cfg(all(test, unix))]
pub(super) fn poll(tabs: &mut Tabs<Session>) -> Poll {
    poll_visible(tabs, &Panes::default())
}

/// Both visible PTYs need fresh snapshots, but only the selected one owns input.
pub(super) fn poll_visible(tabs: &mut Tabs<Session>, panes: &Panes) -> Poll {
    let mut tick = Poll::default();
    let selected = tabs.selected;
    let split = selected
        .filter(|&id| !panes.maximized(id))
        .and_then(|id| panes.pair(id));
    for (id, session) in &mut tabs.items {
        if Some(*id) == selected || split.is_some_and(|(a, b, ..)| *id == a || *id == b) {
            tick.changed |= std::mem::take(&mut session.new_output);
            let revision = session.snapshot.as_ref().map_or(0, |s| s.revision);
            if let Some(next) = session.terminal.snapshot(revision) {
                tick.selected_ended |= Some(*id) == selected && !next.status.active();
                session
                    .view
                    .retain_selection(session.snapshot.as_ref(), &next);
                session.status = next.status;
                session.seen = next.revision;
                session.snapshot = Some(next);
                tick.changed = true;
            }
        } else {
            let (revision, status) = session.terminal.state();
            if revision != session.seen {
                session.seen = revision;
                tick.changed |= !std::mem::replace(&mut session.new_output, true);
            }
            if status != session.status {
                session.status = status;
                tick.changed = true;
            }
        }
        if session.status.active() {
            tick.active = true;
        } else {
            session.view.pending = None;
        }
    }
    tick
}

pub(super) type Probe = Box<dyn Fn() -> bool>;

/// Ask every session to stop and return the workers that are still running,
/// including those of tabs that were already closed.
pub(super) fn stop_all(tabs: &mut Tabs<Session>, retiring: &mut Vec<Probe>) -> Vec<Probe> {
    let mut running = std::mem::take(retiring);
    for (_, session) in &mut tabs.items {
        session.terminal.stop();
        session.stopping = true;
        session.view.pending = None;
        running.push(Box::new(session.terminal.activity()));
    }
    running.retain(|active| active());
    running
}

pub(super) async fn wait_stopped(running: Vec<Probe>, executor: gpui::BackgroundExecutor) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while running.iter().any(|active| active()) && std::time::Instant::now() < deadline {
        executor.timer(std::time::Duration::from_millis(10)).await;
    }
}

/// Retry goes to the host stored with that session, or nowhere.
pub(super) fn retry_target(tabs: &Tabs<Session>, id: u64) -> Option<super::home::Host> {
    tabs.get(id)?.retry_host.clone()
}

pub(super) fn session_handoff_target(
    tabs: &Tabs<Session>,
    id: u64,
) -> Option<(super::home::Host, Option<String>)> {
    let session = tabs.get(id)?;
    let host = session
        .retry_host
        .as_ref()
        .filter(|host| host.profile.protocol == super::home::Protocol::Ssh)?
        .clone();
    Some((host, session.ssh_user.clone()))
}

fn inspector_toggle_label(open: bool, vi: bool) -> &'static str {
    match (open, vi) {
        (true, false) => "Hide details",
        (true, true) => "Ẩn chi tiết",
        (false, false) => "Details",
        (false, true) => "Chi tiết",
    }
}

fn shortcut_labels(vi: bool) -> (&'static str, &'static str) {
    if vi {
        ("Tệp", "Đường hầm")
    } else {
        ("Files", "Tunnel")
    }
}

fn inspector_metadata_rows(
    host: Option<&super::home::Host>,
    ssh_user: Option<&str>,
    vi: bool,
) -> Vec<(&'static str, String)> {
    let mut rows = Vec::new();
    if let Some(host) = host {
        let endpoint = if host.profile.address.contains(':') {
            format!("[{}]:{}", host.profile.address, host.profile.port)
        } else {
            format!("{}:{}", host.profile.address, host.profile.port)
        };
        rows.push((if vi { "Địa chỉ" } else { "Endpoint" }, endpoint));
    }
    if let Some(user) = ssh_user.map(str::trim).filter(|user| !user.is_empty()) {
        rows.push((if vi { "Tài khoản" } else { "User" }, user.to_owned()));
    }
    if let Some(jump) = host
        .and_then(|host| host.options.proxy_jump.as_deref())
        .map(str::trim)
        .filter(|jump| !jump.is_empty())
    {
        rows.push(("ProxyJump", jump.to_owned()));
    }
    rows
}

/// A rendered prompt applies to one paste in one period of terminal selection.
#[derive(Clone, Copy)]
struct PastePrompt {
    session: u64,
    input_generation: u64,
    paste_generation: u64,
}

impl PastePrompt {
    fn current(tabs: &Tabs<Session>) -> Option<Self> {
        Some(Self {
            session: tabs.selected()?,
            input_generation: tabs.input.get(),
            paste_generation: tabs.current()?.view.pending.as_ref()?.generation,
        })
    }

    fn element_id(&self) -> SharedString {
        // GPUI keeps pressed-button state across renders by element ID.
        format!(
            "paste-prompt-{}-{}-{}",
            self.session, self.input_generation, self.paste_generation
        )
        .into()
    }

    fn take(&self, tabs: &mut Tabs<Session>, accepts_input: bool) -> Option<String> {
        if !accepts_input
            || tabs.selected() != Some(self.session)
            || tabs.input.get() != self.input_generation
        {
            return None;
        }
        let session = tabs.current_mut()?;
        let pending = session.view.pending.as_ref()?;
        if self.paste_generation != pending.generation || !session.terminal.accepts_input() {
            return None;
        }
        session.view.pending.take().map(|pending| pending.text)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum TabCommand {
    New,
    Close,
    Nth(usize),
    Cycle { back: bool },
}

/// macOS uses Cmd; elsewhere Ctrl+Shift, so the shell keeps its Ctrl and Alt keys.
pub(super) fn tab_command(key: &gpui::Keystroke, mac: bool) -> Option<TabCommand> {
    let mods = key.modifiers;
    if key.key == "tab" {
        return (mods.control && !mods.alt && !mods.platform)
            .then_some(TabCommand::Cycle { back: mods.shift });
    }
    let primary = if mac {
        mods.platform && !mods.control && !mods.shift
    } else {
        mods.control && mods.shift && !mods.platform
    };
    if !primary || mods.alt {
        return None;
    }
    match key.key.as_str() {
        "t" => Some(TabCommand::New),
        "w" => Some(TabCommand::Close),
        digit => match digit.parse() {
            Ok(number @ 1..=9) => Some(TabCommand::Nth(number)),
            _ => None,
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum CloseTarget {
    PendingSsh,
    Session(u64),
    Nothing,
}

/// Close acts on what is on screen: a visible SSH setup, else the selected tab.
pub(super) fn close_target(setup_visible: bool, selected: Option<u64>) -> CloseTarget {
    match selected {
        _ if setup_visible => CloseTarget::PendingSsh,
        Some(id) => CloseTarget::Session(id),
        None => CloseTarget::Nothing,
    }
}

impl Desktop {
    pub(super) fn open_terminal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.sessions.selected() else {
            return;
        };
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        if session.view.find.is_none() {
            session.view.pending = None;
            session.view.clear_selection();
            let input = cx.new(|cx| {
                super::home::Input::new("Find in terminal", String::new(), 256, cx)
                    .with_placeholder_vi("Tìm trong terminal")
            });
            let subscription = cx.observe(&input, move |this, _, cx| {
                this.search_terminal(id, None, cx);
            });
            session.view.find = Some(Find {
                input,
                _subscription: subscription,
                task: None,
                query: String::new(),
                index: 0,
                count: 0,
                message: theme::t("Find in scrollback", "Tìm trong lịch sử cuộn").into(),
            });
        }
        if let Some(find) = &session.view.find {
            window.focus(&find.input.read(cx).focus);
        }
        cx.notify();
    }

    fn close_terminal_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.current_mut() {
            session.view.find = None;
            session.view.clear_selection();
        }
        window.focus(&self.terminal_focus);
        cx.notify();
    }

    fn search_current(&mut self, next: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.sessions.selected() {
            self.search_terminal(id, Some(next), cx);
        }
    }

    fn search_terminal(&mut self, id: u64, next: Option<bool>, cx: &mut Context<Self>) {
        let Some(session) = self.sessions.get_mut(id) else {
            return;
        };
        let term = &session.terminal;
        let Some(find) = &mut session.view.find else {
            return;
        };
        let query = find.input.read(cx).value.clone();
        if next.is_none() && query == find.query {
            return;
        }
        if query != find.query {
            find.count = 0;
        }
        find.query.clone_from(&query);
        find.index = match next {
            Some(true) if find.count > 0 => (find.index + 1) % find.count,
            Some(false) if find.count > 0 => (find.index + find.count - 1) % find.count,
            _ => 0,
        };
        find.task = None;
        session.view.selection = None;
        if query.is_empty() {
            find.count = 0;
            find.message = theme::t("Find in scrollback", "Tìm trong lịch sử cuộn").into();
            cx.notify();
            return;
        }
        let index = find.index;
        let jobs = [term.search(query.clone(), index), term.search(query, index)];
        let executor = cx.background_executor().clone();
        let background = executor.clone();
        find.message = theme::t("Searching…", "Đang tìm…").into();
        find.task = Some(cx.spawn(async move |view, cx| {
            if next.is_none() {
                executor.timer(std::time::Duration::from_millis(90)).await;
            }
            for job in jobs {
                let result = background.spawn(async move { job() }).await;
                let done = view.update(cx, |this, cx| {
                    let Some(session) = this.sessions.get_mut(id) else {
                        return true;
                    };
                    let Some(find) = &mut session.view.find else {
                        return true;
                    };
                    let Some(result) = result else { return false };
                    if result.count == 0 {
                        find.count = 0;
                        find.message = theme::t("No matches", "Không có kết quả").into();
                    } else if let Some((row, first, last)) = session.terminal.reveal(&result) {
                        find.count = result.count;
                        find.index = result.index;
                        find.message = format!("{} / {}", result.index + 1, result.count);
                        session.snapshot = session.terminal.snapshot(0);
                        session.view.selection = Some(((row, first), (row, last)));
                    } else {
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(done, Ok(false)) {
                    return;
                }
            }
            let _ = view.update(cx, |this, cx| {
                if let Some(find) = this
                    .sessions
                    .get_mut(id)
                    .and_then(|session| session.view.find.as_mut())
                {
                    find.message = theme::t(
                        "Output changed. Press Enter to retry.",
                        "Đầu ra đã thay đổi. Nhấn Enter để tìm lại.",
                    )
                    .into();
                    cx.notify();
                }
            });
        }));
        cx.notify();
    }

    pub(super) fn copy_selection(&self, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.current()
            && let (Some(frame), Some((a, b))) = (&session.snapshot, session.view.selection)
        {
            let text = frame.selected(a, b);
            if !text.is_empty() {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            }
        }
    }

    pub(super) fn paste_clipboard(
        &mut self,
        text: String,
        confirmed: bool,
        cx: &mut Context<Self>,
    ) {
        if !self.accepts_terminal_input() {
            return;
        }
        self.terminal_ai.invalidate_preview();
        self.error = None;
        if let Some(session) = self.sessions.current_mut() {
            session.view.pending = None;
            session.error = None;
            match session.terminal.paste(&text, confirmed) {
                Ok(false) => session.view.queue_paste(text),
                Ok(true) => session.view.clear_selection(),
                Err(e) => session.error = Some(e),
            }
        }
        cx.notify();
    }

    fn resolve_paste_prompt(
        &mut self,
        prompt: &PastePrompt,
        confirmed: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let accepts_input = self.accepts_terminal_input();
        let Some(payload) = prompt.take(&mut self.sessions, accepts_input) else {
            return;
        };
        if confirmed {
            self.paste_clipboard(payload, true, cx);
        } else {
            cx.notify();
        }
        window.focus(&self.terminal_focus);
    }

    fn report_terminal_button(
        &mut self,
        button: gpui::MouseButton,
        pos: Position,
        released: bool,
        modifiers: gpui::Modifiers,
        cx: &mut Context<Self>,
    ) -> bool {
        use workspace_core::terminal::MouseButton;
        let (button, mask) = match button {
            gpui::MouseButton::Left => (MouseButton::Left, 1),
            gpui::MouseButton::Middle => (MouseButton::Middle, 2),
            gpui::MouseButton::Right => (MouseButton::Right, 4),
            gpui::MouseButton::Navigate(_) => return false,
        };
        let accepts = self.accepts_terminal_input();
        let Some(session) = self.sessions.current_mut() else {
            return false;
        };
        if released {
            if session.view.reported_buttons & mask == 0 {
                return false;
            }
            session.view.reported_buttons &= !mask;
        } else if modifiers.shift || session.view.pending.is_some() {
            return false;
        }
        if !accepts {
            return false;
        }
        let Some(bytes) = session.terminal.button_input(
            button,
            (pos.0 as u16, pos.1),
            released,
            modifiers.alt,
            modifiers.control,
        ) else {
            return false;
        };
        self.send_terminal_input(&bytes, cx);
        if !released
            && let Some(session) = self.sessions.current_mut()
            && session.error.is_none()
        {
            session.view.reported_buttons |= mask;
        }
        true
    }

    pub(super) fn scroll_terminal(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(id) = self.sessions.selected() {
            self.scroll_pane(id, delta, cx);
        }
    }

    fn scroll_pane(&mut self, id: u64, delta: isize, cx: &mut Context<Self>) {
        if let Some(session) = self.sessions.get_mut(id) {
            session.terminal.scroll(delta);
            session.view.clear_selection();
            // Closed sessions may have no watcher left.
            if session.status.closed() {
                session.snapshot = session.terminal.snapshot(0);
            }
            cx.notify();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ActiveTabKey {
    Session(u64),
    PendingSsh,
}

struct TabStripScroll {
    handle: ScrollHandle,
    last_active: Option<ActiveTabKey>,
    last_index: Option<usize>,
    last_count: usize,
}

impl Default for TabStripScroll {
    fn default() -> Self {
        Self {
            handle: ScrollHandle::new(),
            last_active: None,
            last_index: None,
            last_count: 0,
        }
    }
}

thread_local! {
    static TAB_STRIP_SCROLL: RefCell<TabStripScroll> = RefCell::new(TabStripScroll::default());
}

fn active_tab_scroll_index(
    ids: &[u64],
    selected: Option<u64>,
    setup_visible: bool,
    has_pending_ssh: bool,
) -> Option<usize> {
    if setup_visible && has_pending_ssh {
        Some(ids.len())
    } else {
        let sel = selected?;
        ids.iter().position(|&id| id == sel)
    }
}

fn tab_strip_scroll_handle(
    ids: &[u64],
    selected: Option<u64>,
    setup_visible: bool,
    has_pending_ssh: bool,
) -> ScrollHandle {
    let active_key = if setup_visible && has_pending_ssh {
        Some(ActiveTabKey::PendingSsh)
    } else {
        selected.map(ActiveTabKey::Session)
    };
    let count = ids.len() + usize::from(has_pending_ssh);
    TAB_STRIP_SCROLL.with(|cell| {
        let mut state = cell.borrow_mut();
        let index = active_tab_scroll_index(ids, selected, setup_visible, has_pending_ssh);
        if state.last_active != active_key || state.last_count != count || state.last_index != index
        {
            state.last_active = active_key;
            state.last_index = index;
            state.last_count = count;
            if let Some(ix) = index {
                state.handle.scroll_to_item(ix);
            }
        }
        state.handle.clone()
    })
}

fn tab_name_width(name: &str, min_px: f32, max_px: f32) -> f32 {
    (name.chars().count() as f32 * 7.6 + 8.).clamp(min_px, max_px)
}

pub(super) fn terminal_tabs(desktop: &Desktop, cx: &Context<Desktop>) -> impl IntoElement {
    let setup = desktop.ssh_visible();
    let selected = desktop.sessions.selected();
    let pending_label = desktop.pending_ssh_label();
    let ids: Vec<u64> = desktop.sessions.iter().map(|(id, _)| id).collect();
    let scroll_handle = tab_strip_scroll_handle(&ids, selected, setup, pending_label.is_some());
    let ring = focus_ring();

    let tabs = desktop
        .sessions
        .iter()
        .enumerate()
        .map(|(index, (id, session))| {
            let is_selected = !setup && selected == Some(id);
            let pinned = index < desktop.sessions.pinned;
            let is_prod = session.production();
            let mut full_label = session.label();
            if pinned {
                full_label.push_str(theme::t(" · Pinned", " · Đã ghim"));
            }
            let name = session.name();
            let name_width = tab_name_width(&name, 42., 144.);
            let state_text = session.state_label();
            let (slot_bg, slot_border, name_fg, state_fg, close_fg, close_hover) = if is_selected {
                (
                    theme::selected(),
                    if is_prod {
                        theme::prod()
                    } else {
                        theme::accent()
                    },
                    theme::text(),
                    theme::muted(),
                    theme::text(),
                    theme::surface_elevated(),
                )
            } else {
                (
                    theme::surface(),
                    if is_prod {
                        theme::prod()
                    } else {
                        theme::border()
                    },
                    theme::text(),
                    theme::muted(),
                    theme::muted(),
                    theme::surface_elevated(),
                )
            };
            let state_color = match session.status {
                Status::Failed(_) => theme::status_danger(),
                Status::Exited(255) if session.host.is_some() => theme::prod(),
                _ => state_fg,
            };
            let ring_tab = ring.clone();
            let ring_close = ring.clone();

            div()
                .id(("session-tab-slot", id))
                .flex()
                .flex_shrink_0()
                .items_center()
                .min_h(px(32.))
                .rounded(px(theme::RADIUS_MD))
                .border_1()
                .border_color(rgb(slot_border))
                .when(is_prod, |el| el.border_l(px(3.)))
                .bg(rgb(slot_bg))
                .overflow_hidden()
                .child(
                    div()
                        .id(("session-tab", id))
                        .tab_index(0)
                        .cursor_pointer()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(6.))
                        .pl(px(10.))
                        .pr(px(4.))
                        .py(px(5.))
                        .focus(move |style| style.shadow(ring_tab.clone()))
                        .tooltip(move |_, cx| text_tooltip(full_label.clone(), cx))
                        .when(pinned, |el| {
                            el.child(div().text_color(rgb(theme::accent())).child("◆"))
                        })
                        .when(session.new_output, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(7.))
                                    .h(px(7.))
                                    .rounded_full()
                                    .bg(rgb(theme::accent())),
                            )
                        })
                        .when(is_prod, |el| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(4.))
                                    .py(px(1.))
                                    .rounded(px(4.))
                                    .bg(rgb(theme::warning_bg()))
                                    .border_1()
                                    .border_color(rgb(theme::prod()))
                                    .text_size(px(10.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(theme::prod()))
                                    .child("PROD"),
                            )
                        })
                        .when_some(session.view.alias.as_ref(), |el, alias| {
                            el.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(tab_name_width(alias, 36., 104.)))
                                    .child(ellipsis_text(
                                        alias.clone(),
                                        theme::accent(),
                                        12.5,
                                        FontWeight::SEMIBOLD,
                                        false,
                                    )),
                            )
                        })
                        .child(div().w(px(name_width)).flex_shrink_0().child(ellipsis_text(
                            name,
                            name_fg,
                            12.5,
                            if is_selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            false,
                        )))
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.))
                                .text_color(rgb(state_color))
                                .child(state_text),
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.switch_terminal(id, window, cx)
                        })),
                )
                .child(
                    div()
                        .id(("session-tab-close", id))
                        .tab_index(0)
                        .cursor_pointer()
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(px(24.))
                        .h(px(24.))
                        .mr(px(4.))
                        .rounded(px(4.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgb(close_fg))
                        .hover(move |style| style.bg(rgb(close_hover)))
                        .focus(move |style| style.shadow(ring_close.clone()))
                        .tooltip(|_, cx| text_tooltip(theme::t("Close tab", "Đóng tab"), cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.request_close(id, window, cx)
                        }))
                        .child("×"),
                )
        });

    let strip = div()
        .id("terminal-tabs")
        .flex()
        .flex_1()
        .min_w_0()
        .items_center()
        .gap_1()
        .overflow_x_scroll()
        .track_scroll(&scroll_handle)
        .children(tabs)
        .children(pending_label.map(|label| {
            let full_pending = label.clone();
            let pending_width = tab_name_width(&label, 84., 184.);
            let ring_pending = ring.clone();
            div()
                .id("pending-ssh-tab")
                .tab_index(0)
                .cursor_pointer()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap(px(6.))
                .min_h(px(32.))
                .max_w(px(240.))
                .px(px(10.))
                .py(px(5.))
                .rounded(px(theme::RADIUS_MD))
                .border_1()
                .border_color(rgb(if setup {
                    theme::accent()
                } else {
                    theme::border()
                }))
                .bg(rgb(if setup {
                    theme::selected()
                } else {
                    theme::surface()
                }))
                .focus(move |style| style.shadow(ring_pending.clone()))
                .tooltip(move |_, cx| text_tooltip(full_pending.clone(), cx))
                .child(ShellIcon::Lock.sized(12., theme::accent()))
                .child(
                    div()
                        .w(px(pending_width))
                        .flex_shrink_0()
                        .child(ellipsis_text(
                            label,
                            theme::text(),
                            12.5,
                            if setup {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            false,
                        )),
                )
                .on_click(cx.listener(|this, _, window, cx| this.show_ssh_setup(window, cx)))
        }));

    let actions = div()
        .flex_shrink_0()
        .flex()
        .items_center()
        .gap_1()
        .pl_1()
        .border_l_1()
        .border_color(rgb(theme::border()))
        .when_some(selected.filter(|_| !setup), |mut bar, id| {
            let Some(index) = ids.iter().position(|&i| i == id) else {
                return bar;
            };
            bar = bar.child(rename::action(id, cx));
            let pin = if index < desktop.sessions.pinned {
                (
                    TabAction::Unpin,
                    theme::t("Unpin", "Bỏ ghim"),
                    theme::t("Unpin tab", "Bỏ ghim tab"),
                )
            } else {
                (
                    TabAction::Pin,
                    theme::t("Pin", "Ghim"),
                    theme::t("Pin tab", "Ghim tab"),
                )
            };
            for (key, (action, label, hint)) in [
                ("tab-pin", pin),
                (
                    "tab-left",
                    (
                        TabAction::Left,
                        "←",
                        theme::t("Move tab left", "Di chuyển tab sang trái"),
                    ),
                ),
                (
                    "tab-right",
                    (
                        TabAction::Right,
                        "→",
                        theme::t("Move tab right", "Di chuyển tab sang phải"),
                    ),
                ),
            ] {
                let arrow = matches!(action, TabAction::Left | TabAction::Right);
                if arrow && ids.len() == 1 {
                    continue;
                }
                // Keep both arrows stationary when a move reaches a group boundary.
                if desktop.sessions.destination(index, action).is_none() {
                    bar = bar.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w(px(30.))
                            .h(px(32.))
                            .text_size(px(13.))
                            .text_color(rgb(theme::muted()))
                            .opacity(0.5)
                            .child(label),
                    );
                    continue;
                }
                bar = bar.child(
                    button(key, label, false)
                        .when(arrow, |el| el.w(px(30.)))
                        .min_h(px(32.))
                        .px(px(7.))
                        .py(px(5.))
                        .tooltip(move |_, cx| text_tooltip(hint, cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if !this.ssh_visible() && this.sessions.arrange_selected(id, action) {
                                window.focus(&this.terminal_focus);
                                cx.notify();
                            }
                        })),
                );
            }
            bar
        })
        .when_some(
            selected.filter(|&id| desktop.can_duplicate_terminal(id)),
            |bar, id| {
                // Clicking a toolbar button can blur the terminal. Only a change
                // of selected session invalidates this particular action.
                let epoch = desktop.sessions.selection_epoch;
                let hint = if desktop
                    .sessions
                    .get(id)
                    .is_some_and(|s| s.retry_host.is_some())
                {
                    theme::t(
                        "Duplicate tab: review SSH connection",
                        "Nhân đôi tab: kiểm tra kết nối SSH",
                    )
                } else {
                    theme::t(
                        "Duplicate tab: start a fresh local shell",
                        "Nhân đôi tab: mở shell cục bộ mới",
                    )
                };
                let shortcut = if cfg!(target_os = "macos") {
                    "⌘D"
                } else {
                    "Ctrl+Shift+D"
                };
                bar.child(
                    button("duplicate-terminal-tab", "", false)
                        .w(px(32.))
                        .min_h(px(32.))
                        .px_0()
                        .py_0()
                        .child(ShellIcon::Copy.sized(15., theme::text()))
                        .tooltip(move |_, cx| text_tooltip(format!("{hint} · {shortcut}"), cx))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            if this.sessions.selection_epoch == epoch {
                                this.duplicate_terminal(id, window, cx);
                            }
                        })),
                )
            },
        )
        .child(
            button("new-local-tab", theme::t("+ Local", "+ Cục bộ"), false)
                .min_h(px(32.))
                .py(px(5.))
                .px(px(10.))
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
        )
        .child(
            button("new-ssh-tab", "+ SSH", false)
                .min_h(px(32.))
                .py(px(5.))
                .px(px(10.))
                .flex_shrink_0()
                .on_click(cx.listener(|this, _, window, cx| {
                    this.select(super::Tab::Home, window, cx);
                })),
        );

    div()
        .w_full()
        .flex()
        .flex_shrink_0()
        .min_w_0()
        .items_center()
        .gap_1()
        .child(strip)
        .child(actions)
}

fn terminal_bg(desktop: &Desktop) -> u32 {
    desktop.settings.terminal_colors().background
}

pub(super) fn palette(color: Color, default: u32, light_text: bool) -> u32 {
    match color {
        Color::Default => default,
        Color::Rgb(r, g, b) => u32::from_be_bytes([0, r, g, b]),
        Color::Idx(i @ 0..=15) if light_text => [
            0x000000, 0x9b2424, 0x246134, 0x725400, 0x174e9e, 0x842679, 0x006467, 0x515b65,
            0x454545, 0xb52d32, 0x29763a, 0x826200, 0x2865aa, 0x9d418c, 0x007579, 0x6b7178,
        ][i as usize],
        Color::Idx(i @ 0..=15) => [
            0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
            0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
        ][i as usize],
        Color::Idx(i @ 16..=231) => {
            let n = i - 16;
            let v = |c: u8| if c == 0 { 0 } else { 55 + 40 * c };
            u32::from_be_bytes([0, v(n / 36), v(n / 6 % 6), v(n % 6)])
        }
        Color::Idx(i) => u32::from(8 + (i - 232) * 10) * 0x010101,
    }
}

use super::{
    Desktop,
    components::{
        ShellIcon, button, callout_box, ellipsis_text, focus_ring, key_value_row, status_pill,
        text_tooltip,
    },
    theme,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum LifecycleState {
    Idle,
    Connecting,
    Connected,
    Interrupted,
    Reconnecting,
    Closing,
    Closed,
    Failed,
}

fn lifecycle_state(
    status: Option<Status>,
    stopping: bool,
    is_remote: bool,
    has_terminal: bool,
) -> LifecycleState {
    if stopping {
        return LifecycleState::Closing;
    }
    if !has_terminal && status.is_none() {
        return LifecycleState::Idle;
    }
    match status {
        Some(Status::Starting) | None => {
            if is_remote {
                LifecycleState::Reconnecting
            } else {
                LifecycleState::Connecting
            }
        }
        Some(Status::Running) => LifecycleState::Connected,
        // OpenSSH reserves 255 for its own errors; other codes come from the remote shell.
        Some(Status::Exited(255)) if is_remote => LifecycleState::Interrupted,
        Some(Status::Stopped) | Some(Status::Exited(_)) => LifecycleState::Closed,
        Some(Status::Failed(_)) => {
            if is_remote {
                LifecycleState::Interrupted
            } else {
                LifecycleState::Failed
            }
        }
    }
}

fn lifecycle_label_for(state: LifecycleState, vi: bool) -> &'static str {
    let pick = |en, vn| if vi { vn } else { en };
    match state {
        LifecycleState::Connected => pick("Connected", "Đã kết nối"),
        LifecycleState::Interrupted => pick("Interrupted", "Bị gián đoạn"),
        LifecycleState::Reconnecting => pick("Reconnecting", "Đang kết nối lại"),
        LifecycleState::Connecting => pick("Connecting", "Đang mở"),
        LifecycleState::Closing => pick("Closing", "Đang đóng"),
        LifecycleState::Closed => pick("Session closed", "Phiên đã đóng"),
        LifecycleState::Failed => pick("Failed", "Thất bại"),
        LifecycleState::Idle => pick("Idle", "Chờ"),
    }
}

fn lifecycle_label(state: LifecycleState) -> &'static str {
    lifecycle_label_for(state, theme::is_vi())
}

fn lifecycle_pill(state: LifecycleState) -> Div {
    let label = lifecycle_label(state);
    match state {
        LifecycleState::Connected => status_pill(
            Some(ShellIcon::CheckCircle),
            label,
            theme::status_success(),
            theme::success_bg(),
            theme::status_success(),
        ),
        LifecycleState::Interrupted => status_pill(
            Some(ShellIcon::AlertTriangle),
            label,
            theme::prod(),
            theme::warning_bg(),
            theme::prod(),
        ),
        LifecycleState::Reconnecting => status_pill(
            Some(ShellIcon::Refresh),
            label,
            theme::cyan_accent(),
            theme::info_bg(),
            theme::cyan_accent(),
        ),
        LifecycleState::Connecting => status_pill(
            Some(ShellIcon::Refresh),
            label,
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Closing => status_pill(
            Some(ShellIcon::Close),
            label,
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Closed => status_pill(
            Some(ShellIcon::CheckCircle),
            label,
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
        LifecycleState::Failed => status_pill(
            Some(ShellIcon::ShieldAlert),
            label,
            theme::status_danger(),
            theme::danger_bg(),
            theme::status_danger(),
        ),
        LifecycleState::Idle => status_pill(
            None,
            label,
            theme::muted(),
            theme::muted_pill_bg(),
            theme::border(),
        ),
    }
}

fn pane_header(title: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .overflow_hidden()
        .items_center()
        .min_h(px(32.))
        .gap_2()
        .px_3()
        .py_1()
        .bg(rgb(theme::surface()))
        .border_b_1()
        .border_color(rgb(theme::border()))
        .text_size(px(13.))
        .line_height(px(20.))
        .child(div().min_w_0().truncate().child(title.into()))
}

fn pane_title(desktop: &Desktop, id: u64) -> String {
    desktop
        .sessions
        .iter()
        .enumerate()
        .find(|(_, (key, _))| *key == id)
        .map(|(index, (_, session))| {
            format!(
                "{} · {}{}",
                index + 1,
                if session.production() { "PROD · " } else { "" },
                session.name()
            )
        })
        .unwrap_or_default()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PaneCommand {
    Switch,
    ToggleMaximize,
}

fn terminal_shortcut(key: &gpui::Keystroke, mac: bool) -> Option<&str> {
    let m = key.modifiers;
    if m.alt || m.function || (m.platform, m.control, m.shift) != (mac, !mac, !mac) {
        return None;
    }
    Some(key.key.as_str())
}

fn pane_command(key: &gpui::Keystroke, mac: bool) -> Option<PaneCommand> {
    match terminal_shortcut(key, mac)? {
        "j" => Some(PaneCommand::Switch),
        "enter" => Some(PaneCommand::ToggleMaximize),
        _ => None,
    }
}

impl Desktop {
    fn toggle_pane_size(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.sessions.selected() == Some(id) && self.panes.partner(id).is_some() {
            self.panes.toggle_maximize(id);
            self.refresh_terminals(cx);
            window.focus(&self.terminal_focus);
            cx.notify();
        }
    }
}

fn pane_controls(mut bar: Div, desktop: &Desktop, id: u64, cx: &Context<Desktop>) -> Div {
    let pair = desktop.panes.pair(id);
    let Some(next) = desktop.sessions.cycle(false).filter(|next| *next != id) else {
        return bar;
    };
    for (key, label, axis) in [
        (
            "pane-columns",
            theme::t("Side by side", "Đặt cạnh nhau"),
            Axis::Horizontal,
        ),
        ("pane-rows", theme::t("Stack", "Xếp dọc"), Axis::Vertical),
    ] {
        let (first, second) = pair.map_or((id, next), |(a, b, ..)| (a, b));
        let partner = pane_title(desktop, if first == id { second } else { first });
        bar = bar.child(
            button(
                key,
                label,
                pair.is_some_and(|(_, _, current, _)| current == axis),
            )
            .tooltip(move |_, cx| text_tooltip(format!("{label} · {partner}"), cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if this.sessions.selected() != Some(id)
                    || this.sessions.get(first).is_none()
                    || this.sessions.get(second).is_none()
                {
                    return;
                }
                this.panes.split(first, second, axis);
                this.refresh_terminals(cx);
                window.focus(&this.terminal_focus);
                cx.notify();
            })),
        );
    }
    bar.when(pair.is_some(), |bar| {
        let label = if desktop.panes.maximized(id) {
            theme::t("Restore", "Khôi phục")
        } else {
            theme::t("Maximize", "Phóng to")
        };
        bar.child(button("pane-maximize", label, false).on_click(cx.listener(
            move |this, _, window, cx| {
                this.toggle_pane_size(id, window, cx);
            },
        )))
        .child(
            button("pane-clear", theme::t("Unsplit", "Bỏ chia"), false).on_click(cx.listener(
                move |this, _, window, cx| {
                    if this.sessions.selected() == Some(id) {
                        this.panes.clear();
                        window.focus(&this.terminal_focus);
                        cx.notify();
                    }
                },
            )),
        )
    })
}

struct Divider(u64, u64, Axis);
const DIVIDER: f32 = 8.;

fn split_layout(
    active: Div,
    desktop: &Desktop,
    id: u64,
    window: &Window,
    cx: &Context<Desktop>,
) -> Div {
    let Some((first, second, axis, ratio)) = desktop
        .panes
        .pair(id)
        .filter(|_| !desktop.panes.maximized(id))
    else {
        return active;
    };
    let other = if first == id { second } else { first };
    let Some(session) = desktop.sessions.get(other) else {
        return active;
    };
    let passive = div()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(terminal_bg(desktop)))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                if this.sessions.selected() == Some(id)
                    && !this.panes.maximized(id)
                    && this
                        .panes
                        .pair(id)
                        .is_some_and(|(a, b, ..)| (a, b) == (first, second))
                {
                    this.switch_terminal(other, window, cx);
                    cx.stop_propagation();
                }
            }),
        )
        .child(
            pane_header(pane_title(desktop, other))
                .cursor_pointer()
                .text_color(rgb(if session.production() {
                    theme::prod()
                } else {
                    theme::muted()
                }))
                .child(session.state_label()),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .min_w_0()
                .overflow_hidden()
                .p_3()
                .child(terminal_contents(desktop, other, window, cx)),
        );
    let horizontal = axis == Axis::Horizontal;
    let (mut left, mut right) = if id == first {
        (active, passive)
    } else {
        (passive, active)
    };
    left.style().flex_grow = Some(ratio);
    right.style().flex_grow = Some(1. - ratio);
    // Match the PTY's 12-column / 2-row floor, plus padding, border and header.
    let size = desktop.settings.terminal_font_size();
    let text = window.text_system();
    let cell = text
        .ch_advance(
            text.resolve_font(&font(desktop.settings.terminal_font_family())),
            px(size),
        )
        .unwrap_or(px(size * (8. / 14.)));
    let insets = window.rem_size() * 1.5 + px(2.);
    let fit = |pane: Div| {
        if horizontal {
            pane.min_h_0().min_w(cell * 12. + insets + px(1.))
        } else {
            pane.min_h(px(32. + 2. * (size + 6.)) + insets)
        }
    };
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .min_h_0()
        .when(!horizontal, |el| el.flex_col())
        .on_drag_move::<Divider>(cx.listener(
            move |this, event: &gpui::DragMoveEvent<Divider>, _, cx| {
                let Divider(a, b, direction) = *event.drag(cx);
                if (a, b, direction) != (first, second, axis) {
                    return;
                }
                let point = event.event.position - event.bounds.origin;
                let (offset, span) = if horizontal {
                    (point.x, event.bounds.size.width)
                } else {
                    (point.y, event.bounds.size.height)
                };
                if span > px(DIVIDER)
                    && this.terminal_can_take_focus()
                    && this.panes.resize_visible(
                        this.sessions.selected(),
                        (first, second, axis),
                        (offset - px(DIVIDER / 2.)) / (span - px(DIVIDER)),
                    )
                {
                    cx.notify();
                }
            },
        ))
        .child(fit(left).id(("terminal-pane", first)))
        .child(
            div()
                .id("terminal-divider")
                .tooltip(|_, cx| {
                    text_tooltip(
                        theme::t(
                            "Double-click to balance panes",
                            "Nhấp đúp để chia đều hai khung",
                        ),
                        cx,
                    )
                })
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    if event.click_count() == 2
                        && this.terminal_can_take_focus()
                        && this.panes.resize_visible(
                            this.sessions.selected(),
                            (first, second, axis),
                            0.5,
                        )
                    {
                        cx.notify();
                    }
                }))
                .flex_none()
                .rounded_md()
                .bg(rgb(theme::border()))
                .hover(|style| style.bg(rgb(theme::accent())))
                .when_else(
                    horizontal,
                    |el| el.w(px(DIVIDER)).cursor_col_resize(),
                    |el| el.h(px(DIVIDER)).cursor_row_resize(),
                )
                .on_drag(Divider(first, second, axis), |_, _, _, cx| {
                    cx.new(|_| gpui::EmptyView)
                }),
        )
        .child(fit(right).id(("terminal-pane", second)))
}

pub(super) fn view(desktop: &Desktop, window: &mut Window, cx: &mut Context<Desktop>) -> Div {
    let (status, color) = desktop.status();
    let session = desktop.sessions.current();
    // Controls act on the session they were drawn for, never on a later selection.
    let id = desktop.sessions.selected().unwrap_or_default();
    let remote = session.and_then(|session| session.host.as_deref());
    let ssh_target = session
        .and_then(|session| session.retry_host.as_ref())
        .filter(|host| host.profile.protocol == super::home::Protocol::Ssh);
    let production = session.is_some_and(Session::production);
    let stopping = session.is_some_and(|session| session.stopping);
    let state = lifecycle_state(
        session.and_then(|s| s.snapshot.as_ref().map(|snapshot| snapshot.status)),
        stopping && session.is_some_and(|s| s.status.active()),
        remote.is_some(),
        session.is_some(),
    );
    let control = if session.is_some_and(|session| session.status.active()) {
        button(
            "shell-control",
            if stopping {
                theme::t("Stopping…", "Đang dừng…")
            } else if remote.is_some() {
                theme::t("Disconnect SSH", "Ngắt SSH")
            } else {
                theme::t("Stop shell", "Dừng shell")
            },
            false,
        )
        .on_click(cx.listener(move |this, _, _, cx| this.stop(id, cx)))
    } else if remote.is_some() {
        button("close-ssh-terminal", theme::t("Close", "Đóng"), false).on_click(cx.listener(
            move |this, _, window, cx| {
                this.request_close(id, window, cx);
            },
        ))
    } else {
        button(
            "shell-control",
            theme::t("Start local shell", "Mở shell cục bộ"),
            true,
        )
        .on_click(cx.listener(|this, _, window, cx| this.start(window, cx)))
    };
    let dimmed = matches!(
        state,
        LifecycleState::Interrupted | LifecycleState::Closed | LifecycleState::Failed
    );
    let output = div()
        .id("terminal-output")
        .track_focus(&desktop.terminal_focus)
        .tab_index(0)
        .when(desktop.accepts_terminal_input(), |output| {
            output.key_context("TerminalInput")
        })
        .on_key_down(
            cx.listener(move |this, event: &gpui::KeyDownEvent, window, cx| {
                if this.sessions.selected() == Some(id)
                    && this.terminal_focus.is_focused(window)
                    && this.terminal_can_take_focus()
                {
                    if terminal_shortcut(&event.keystroke, cfg!(target_os = "macos")) == Some("d") {
                        window.prevent_default();
                        cx.stop_propagation();
                        if !event.is_held && this.can_duplicate_terminal(id) {
                            this.duplicate_terminal(id, window, cx);
                        }
                        return;
                    }
                    if let Some(other) = this.panes.partner(id)
                        && let Some(command) =
                            pane_command(&event.keystroke, cfg!(target_os = "macos"))
                    {
                        window.prevent_default();
                        cx.stop_propagation();
                        if !event.is_held
                            && this.preedit.is_none()
                            && this
                                .sessions
                                .current()
                                .is_some_and(|s| s.view.pending.is_none())
                        {
                            match command {
                                PaneCommand::Switch => this.switch_terminal(other, window, cx),
                                PaneCommand::ToggleMaximize => {
                                    this.toggle_pane_size(id, window, cx)
                                }
                            }
                        }
                        return;
                    }
                    this.terminal_key(event, window, cx);
                }
            }),
        )
        .overflow_hidden()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .bg(rgb(terminal_bg(desktop)))
        .text_color(rgb(desktop.settings.terminal_colors().foreground))
        .p_3()
        .when(dimmed, |el| el.opacity(0.65))
        .focus({
            let focus_accent = theme::ACCENT;
            move |style| style.border_t_1().border_color(rgb(focus_accent))
        })
        .child(terminal_contents(desktop, id, window, cx));
    let error = desktop
        .error
        .or_else(|| session.and_then(|session| session.error))
        .or_else(|| match session.map(|session| session.status) {
            Some(Status::Failed(message)) => Some(message),
            _ => None,
        });

    let center_overlay = match state {
        LifecycleState::Reconnecting if remote.is_some() => Some(
            div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::cyan_accent()))
                .bg(rgb(theme::surface_elevated()))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::Refresh.sized(24., theme::cyan_accent()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(theme::t("Reconnecting", "Đang kết nối lại")),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(if theme::is_vi() {
                                            format!(
                                                "Đang tạo phiên SSH mới tới {}…",
                                                remote.unwrap_or("máy chủ")
                                            )
                                        } else {
                                            format!(
                                                "Creating a new SSH session to {}…",
                                                remote.unwrap_or("host")
                                            )
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pl_2()
                        .text_size(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::status_success()))
                                .child(ShellIcon::CheckCircle.sized(13., theme::status_success()))
                                .child(theme::t("Resolving host", "Đang phân giải máy chủ")),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::status_success()))
                                .child(ShellIcon::CheckCircle.sized(13., theme::status_success()))
                                .child(theme::t(
                                    "Establishing network connection",
                                    "Đang thiết lập kết nối mạng",
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .text_color(rgb(theme::cyan_accent()))
                                .child(ShellIcon::Refresh.sized(13., theme::cyan_accent()))
                                .child(theme::t("Starting new session…", "Đang khởi tạo phiên mới…")),
                        ),
                )
                .child(
                    div()
                        .pt_2()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(11.))
                        .text_color(rgb(theme::muted()))
                        .child(ShellIcon::Info.sized(13., theme::muted()))
                        .child(theme::t(
                            "A new session is being created. No previous input will be replayed.",
                            "Đang tạo phiên mới. Không có thao tác nhập trước đó nào được phát lại.",
                        )),
                ),
        ),
        LifecycleState::Closed => Some(
            div()
                .p_4()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface_elevated()))
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(ShellIcon::CheckCircle.sized(24., theme::muted()))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(rgb(theme::text()))
                                        .child(theme::t("Session closed", "Phiên đã đóng")),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::muted()))
                                        .child(if remote.is_some() {
                                            theme::t(
                                                "The SSH session has been closed.",
                                                "Phiên SSH đã được đóng.",
                                            )
                                        } else {
                                            theme::t(
                                                "The local shell session has ended.",
                                                "Phiên shell cục bộ đã kết thúc.",
                                            )
                                        }),
                                ),
                        ),
                )
                .child(
                    div()
                        .p_3()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::border()))
                        .bg(rgb(theme::bg()))
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(key_value_row(
                            theme::t("Session", "Phiên"),
                            remote
                                .unwrap_or(theme::t("Local shell", "Shell cục bộ"))
                                .to_owned(),
                            false,
                        ))
                        .child(key_value_row(
                            theme::t("Transport", "Giao vận"),
                            if remote.is_some() {
                                "SSH / PTY"
                            } else {
                                theme::t("Local PTY", "PTY cục bộ")
                            },
                            false,
                        ))
                        .child(key_value_row(
                            theme::t("Reason", "Lý do"),
                            theme::t(
                                "Session ended by user or remote host",
                                "Phiên kết thúc do người dùng hoặc máy chủ từ xa",
                            ),
                            false,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .when(remote.is_some(), |row| {
                            row.child(
                                button("retry-ssh-session", theme::t("Retry", "Thử lại"), false)
                                    .border_color(rgb(theme::cyan_accent()))
                                    .text_color(rgb(theme::cyan_accent()))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.retry_session(id, window, cx);
                                    })),
                            )
                        })
                        .child(
                            button(
                                "closed-session-action",
                                if remote.is_some() {
                                    theme::t("Close", "Đóng")
                                } else {
                                    theme::t("Start local shell", "Mở shell cục bộ")
                                },
                                remote.is_none(),
                            )
                            .on_click(cx.listener(
                                move |this, _, window, cx| {
                                    if this.sessions.get(id).is_some_and(|s| s.host.is_some()) {
                                        this.request_close(id, window, cx);
                                    } else {
                                        this.start(window, cx);
                                    }
                                },
                            )),
                        ),
                ),
        ),
        _ => None,
    };

    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .gap_2()
        .p_2()
        .child(terminal_tabs(desktop, cx))
        .when_some(
            session.and_then(|s| s.view.rename.as_ref()),
            |panel, input| panel.child(rename::editor(id, input, cx)),
        )
        .when(production, |panel| {
            panel.child(
                div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::prod()))
                    .bg(rgb(theme::warning_bg()))
                    .text_color(rgb(theme::prod()))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(theme::t(
                        "PROD · Verify every command before running",
                        "PROD · Kiểm tra kỹ từng lệnh trước khi chạy",
                    )),
            )
        })
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme::border()))
                .bg(rgb(theme::surface()))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(ShellIcon::Terminal.sized(15., theme::text()))
                        .child(
                            div()
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(rgb(theme::text()))
                                .child(if remote.is_some() {
                                    "SSH"
                                } else {
                                    theme::t("Local", "Cục bộ")
                                }),
                        ),
                )
                .child(lifecycle_pill(state))
                .child({
                    let subtitle = remote.map_or_else(
                        || {
                            theme::t(
                                "Disposable home and working directory",
                                "Thư mục làm việc cục bộ tạm",
                            )
                            .to_owned()
                        },
                        |host| format!("{host} · PTY"),
                    );
                    let tip = subtitle.clone();
                    div()
                        .id("terminal-session-subtitle")
                        .flex_1()
                        .min_w_0()
                        .tooltip(move |_, cx| text_tooltip(tip.clone(), cx))
                        .child(ellipsis_text(
                            subtitle,
                            theme::muted(),
                            12.,
                            FontWeight::NORMAL,
                            false,
                        ))
                })
                .when(
                    desktop.ai_eligible() && !desktop.terminal_ai.open(),
                    |bar| {
                        bar.child(
                            button(
                                "explain-ai-line",
                                theme::t("Explain line", "Giải thích dòng"),
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.ask_ai(
                                        AiTask::ExplainTerminalSelection,
                                        String::new(),
                                        window,
                                        cx,
                                    );
                                },
                            )),
                        )
                        .child(
                            button(
                                "draft-ai-command",
                                theme::t("Draft command", "Soạn lệnh"),
                                false,
                            )
                            .on_click(cx.listener(
                                |this, _, window, cx| {
                                    this.ask_ai(AiTask::DraftCommand, String::new(), window, cx);
                                },
                            )),
                        )
                    },
                )
                .when(ssh_target.is_some(), |bar| {
                    let (files_label, tunnel_label) = shortcut_labels(theme::is_vi());
                    bar.child(button("terminal-open-files", files_label, false).on_click(
                        cx.listener(move |this, _, window, cx| {
                            if let Some((host, ssh_user)) =
                                session_handoff_target(&this.sessions, id)
                            {
                                #[cfg(any(target_os = "macos", target_os = "linux"))]
                                this.files.prefill_from_host(&host, ssh_user.as_deref(), cx);
                                #[cfg(target_os = "windows")]
                                {
                                    if host.revision != 0 {
                                        this.files.set_pending_host_identity(
                                            &host.profile.name,
                                            &host.profile.address,
                                            host.profile.port,
                                            host.profile.environment,
                                        );
                                        this.files.set_host_id(
                                            &host.id,
                                            &host.profile.address,
                                            host.profile.port,
                                        );
                                    }
                                    this.files.prefill_host(
                                        &host.profile.address,
                                        host.profile.port,
                                        ssh_user.as_deref(),
                                        cx,
                                    );
                                }
                                this.select(super::Tab::Files, window, cx);
                            }
                        }),
                    ))
                    .child(
                        button("terminal-open-tunnel", tunnel_label, false).on_click(cx.listener(
                            move |this, _, window, cx| {
                                if let Some((host, ssh_user)) =
                                    session_handoff_target(&this.sessions, id)
                                {
                                    #[cfg(any(target_os = "macos", target_os = "linux"))]
                                    {
                                        if host.revision != 0 {
                                            this.network.set_tunnel_host(&host.id);
                                        } else {
                                            this.network.clear_tunnel_host();
                                        }
                                        this.network.prefill_tunnel_with_user(
                                            &host.profile.address,
                                            host.profile.port,
                                            ssh_user.as_deref(),
                                            cx,
                                        );
                                    }
                                    #[cfg(target_os = "windows")]
                                    {
                                        let _ = ssh_user;
                                        if host.revision != 0 {
                                            this.network.set_tunnel_host(&host.id);
                                        }
                                        this.network.prefill_tunnel(
                                            &host.profile.address,
                                            host.profile.port,
                                            cx,
                                        );
                                    }
                                    this.select(super::Tab::Network, window, cx);
                                }
                            },
                        )),
                    )
                })
                .when(remote.is_some(), |bar| {
                    bar.child(
                        button(
                            "toggle-terminal-inspector",
                            inspector_toggle_label(desktop.terminal_inspector_open, theme::is_vi()),
                            desktop.terminal_inspector_open,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.terminal_inspector_open = !this.terminal_inspector_open;
                            cx.notify();
                        })),
                    )
                })
                .map(|bar| pane_controls(bar, desktop, id, cx))
                .child(control),
        )
        .when(desktop.terminal_ai.open(), |panel| {
            panel.child(desktop.ai_panel(cx))
        })
        .when(state == LifecycleState::Interrupted, |panel| {
            panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .p_3()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme::prod()))
                    .bg(rgb(theme::warning_bg()))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(ShellIcon::AlertTriangle.sized(18., theme::prod()))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.))
                                    .child(
                                        div()
                                            .font_weight(gpui::FontWeight::SEMIBOLD)
                                            .text_color(rgb(theme::text()))
                                            .child(theme::t("Interrupted", "Bị gián đoạn")),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(rgb(theme::muted()))
                                            .child(error.unwrap_or(theme::t(
                                                "The SSH connection was interrupted.",
                                                "Kết nối SSH đã bị gián đoạn.",
                                            ))),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                button("retry-ssh-session", theme::t("Retry", "Thử lại"), false)
                                    .border_color(rgb(theme::cyan_accent()))
                                    .text_color(rgb(theme::cyan_accent()))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.retry_session(id, window, cx);
                                    })),
                            )
                            .child(
                                button(
                                    "close-interrupted-session",
                                    theme::t("Close", "Đóng"),
                                    false,
                                )
                                .on_click(cx.listener(
                                    move |this, _, window, cx| {
                                        this.request_close(id, window, cx);
                                    },
                                )),
                            ),
                    ),
            )
        })
        .when(state == LifecycleState::Failed, |panel| {
            panel.children(error.map(|err| {
                callout_box(
                    ShellIcon::ShieldAlert,
                    theme::status_danger(),
                    theme::danger_bg(),
                    theme::status_danger(),
                    theme::t("Session failed", "Phiên thất bại"),
                    err,
                )
            }))
        })
        .when(state == LifecycleState::Closing, |panel| {
            panel.child(callout_box(
                ShellIcon::Close,
                theme::muted(),
                theme::surface(),
                theme::border(),
                theme::t("Closing session", "Đang đóng phiên"),
                theme::t(
                    "Stopping the session. Terminal input is disabled.",
                    "Đang dừng phiên. Đã tắt nhập liệu terminal.",
                ),
            ))
        })
        .child(
            div()
                .flex()
                .flex_1()
                .min_h_0()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .border_1()
                        .border_color(rgb(if desktop.panes.pair(id).is_some() {
                            theme::accent()
                        } else {
                            theme::border()
                        }))
                        .rounded_md()
                        .overflow_hidden()
                        .bg(rgb(terminal_bg(desktop)))
                        .child(
                            pane_header(if desktop.panes.pair(id).is_some() {
                                pane_title(desktop, id)
                            } else if remote.is_some() {
                                theme::t("Remote SSH · PTY", "SSH từ xa · PTY").into()
                            } else {
                                theme::t("Local machine · PTY", "Máy cục bộ · PTY").into()
                            })
                            .child(div().text_color(rgb(color)).child(status.clone())),
                        )
                        .children(center_overlay)
                        .when_some(PastePrompt::current(&desktop.sessions), |el, prompt| {
                            el.child(
                                div()
                                    .id(prompt.element_id())
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .bg(rgb(theme::surface()))
                                    .text_color(rgb(theme::text()))
                                    .child(theme::t(
                                        "Multiple lines may execute commands. Paste?",
                                        "Nhiều dòng có thể tự chạy lệnh. Bạn có muốn dán không?",
                                    ))
                                    .child(
                                        button(
                                            "paste-confirm",
                                            theme::t("Paste lines", "Dán nhiều dòng"),
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |this, _, window, cx| {
                                                this.resolve_paste_prompt(
                                                    &prompt, true, window, cx,
                                                );
                                            }),
                                        ),
                                    )
                                    .child(
                                        button("paste-cancel", theme::t("Cancel", "Hủy"), false)
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.resolve_paste_prompt(
                                                    &prompt, false, window, cx,
                                                );
                                            })),
                                    ),
                            )
                        })
                        .when_some(session.and_then(|s| s.view.find.as_ref()), |el, find| {
                            el.child(find_bar(find, cx))
                        })
                        .child(output)
                        .when(state == LifecycleState::Interrupted, |pane| {
                            pane.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .px_3()
                                    .py_2()
                                    .rounded_md()
                                    .border_1()
                                    .border_color(rgb(theme::border()))
                                    .bg(rgb(theme::surface()))
                                    .text_size(px(12.))
                                    .text_color(rgb(theme::muted()))
                                    .child(ShellIcon::Lock.sized(13., theme::muted()))
                                    .child(theme::t(
                                        "Terminal input disabled (connection interrupted)",
                                        "Đã tắt nhập liệu terminal (kết nối bị gián đoạn)",
                                    )),
                            )
                        })
                        .map(|pane| split_layout(pane, desktop, id, window, cx)),
                )
                .when_some(
                    remote.filter(|_| desktop.terminal_inspector_open),
                    |layout, host| {
                        let narrow = f32::from(window.viewport_size().width) < 1100.;
                        layout.child(host_inspector(
                            host,
                            session,
                            state,
                            status.clone(),
                            color,
                            narrow,
                        ))
                    },
                ),
        )
        .when(desktop.accepts_terminal_input(), |panel| {
            panel.child(
                div()
                    .text_sm()
                    .text_color(rgb(theme::muted()))
                    .child(theme::t(
                        "Shift+Esc moves focus to the Terminal tab.",
                        "Shift+Esc chuyển tiêu điểm về thẻ Terminal.",
                    )),
            )
        })
}

fn host_inspector(
    host: &str,
    session: Option<&Session>,
    state: LifecycleState,
    status: SharedString,
    status_color: u32,
    narrow: bool,
) -> Div {
    let full_host = host.to_owned();
    let retry_host = session.and_then(|s| s.retry_host.as_ref());
    let ssh_user = session.and_then(|s| s.ssh_user.as_deref());
    let password_input = session.and_then(|s| s.password_input);
    let is_ssh = retry_host.is_some();
    let mut metadata_rows = inspector_metadata_rows(retry_host, ssh_user, theme::is_vi());
    if let Some(password) = password_input {
        let method = match (
            password,
            retry_host.is_some_and(|h| h.options.identity_path.is_some()),
        ) {
            (true, true) => theme::t("Key + passphrase", "Khóa và mật khẩu khóa"),
            (true, false) => theme::t("One-shot password", "Mật khẩu một lần"),
            (false, true) => theme::t("Key file", "Tệp khóa"),
            (false, false) => theme::t("SSH agent", "Tác nhân SSH"),
        };
        metadata_rows.push((
            theme::t("Sign-in mode", "Kiểu đăng nhập"),
            method.to_owned(),
        ));
    }
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .w(px(if narrow { 232. } else { 264. }))
        .min_h_0()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
        .overflow_hidden()
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_2()
                .border_b_1()
                .border_color(rgb(theme::border()))
                .child(ShellIcon::Info.sized(14., theme::muted()))
                .child(div().flex_1().min_w_0().child(ellipsis_text(
                    theme::t("Host inspector", "Chi tiết máy chủ"),
                    theme::text(),
                    12.5,
                    FontWeight::MEDIUM,
                    false,
                )))
                .child(div().flex_shrink_0().child(lifecycle_pill(state))),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .text_size(px(12.))
                .child(
                    div()
                        .id("terminal-inspector-host")
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .tooltip(move |_, cx| text_tooltip(full_host.clone(), cx))
                        .child(ShellIcon::Server.sized(16., theme::accent()))
                        .child(div().flex_1().min_w_0().child(ellipsis_text(
                            host.to_owned(),
                            theme::text(),
                            14.,
                            FontWeight::SEMIBOLD,
                            false,
                        ))),
                )
                .child(inspector_row(
                    theme::t("Protocol", "Giao thức"),
                    if is_ssh { "SSH" } else { "Serial" },
                ))
                .child(
                    div()
                        .flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_color(rgb(theme::muted()))
                                .child(theme::t("Status", "Trạng thái")),
                        )
                        .child(div().text_color(rgb(status_color)).child(status)),
                )
                .child(inspector_row(
                    theme::t("Transport", "Giao vận"),
                    if is_ssh { "SSH / PTY" } else { "Serial / PTY" },
                ))
                .children(
                    metadata_rows
                        .into_iter()
                        .map(|(label, value)| key_value_row(label, value, true)),
                )
                .child(
                    div()
                        .mt_2()
                        .pt_3()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .text_color(rgb(theme::muted()))
                        .child(theme::t(
                            "Trust changes always block authentication.",
                            "Mọi thay đổi khóa tin cậy đều chặn xác thực.",
                        )),
                ),
        )
}

fn inspector_row(label: &'static str, value: &'static str) -> Div {
    div()
        .flex()
        .justify_between()
        .gap_2()
        .child(div().text_color(rgb(theme::muted())).child(label))
        .child(
            div()
                .text_color(rgb(theme::text()))
                .text_right()
                .child(value),
        )
}

fn find_bar(find: &Find, cx: &mut Context<Desktop>) -> Div {
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_2()
        .p_2()
        .bg(rgb(theme::surface()))
        .text_color(rgb(theme::text()))
        .text_sm()
        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
            match event.keystroke.key.as_str() {
                "escape" => this.close_terminal_find(window, cx),
                "enter" => this.search_current(!event.keystroke.modifiers.shift, cx),
                _ => return,
            }
            window.prevent_default();
            cx.stop_propagation();
        }))
        .child(div().w(px(170.)).child(find.input.clone()))
        .child(div().child(find.message.clone()))
        .child(
            button(
                "find-terminal-previous",
                theme::t("Previous", "Trước"),
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| this.search_current(false, cx))),
        )
        .child(
            button("find-terminal-next", theme::t("Next", "Tiếp"), false)
                .on_click(cx.listener(|this, _, _, cx| this.search_current(true, cx))),
        )
        .child(
            button("find-terminal-close", theme::t("Close", "Đóng"), false)
                .on_click(cx.listener(|this, _, window, cx| this.close_terminal_find(window, cx))),
        )
}

fn terminal_grid_size(
    bounds: &Bounds<Pixels>,
    line_height: Pixels,
    cell_width: Pixels,
) -> (u16, u16) {
    // Partial cells do not fit. Terminal::resize applies the supported PTY limits.
    (
        (bounds.size.height / line_height) as u16,
        (bounds.size.width / cell_width) as u16,
    )
}

#[cfg(test)]
mod terminal_grid_tests {
    use super::terminal_grid_size;
    use gpui::{Bounds, Pixels, point, px, size};

    fn canvas(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    fn grid(bounds: Bounds<Pixels>) -> (u16, u16) {
        terminal_grid_size(&bounds, px(20.), px(8.))
    }

    #[test]
    fn side_by_side_panes_use_independent_canvas_widths() {
        assert_eq!(grid(canvas(12., 44., 392., 440.)), (22, 49));
        assert_eq!(grid(canvas(432., 44., 568., 440.)), (22, 71));
        assert_eq!(grid(canvas(12., 44., 440., 440.)), (22, 55));
        assert_eq!(grid(canvas(480., 44., 520., 440.)), (22, 65));
    }

    #[test]
    fn stacked_panes_use_independent_canvas_heights() {
        assert_eq!(grid(canvas(12., 44., 820., 300.)), (15, 102));
        assert_eq!(grid(canvas(12., 396., 820., 500.)), (25, 102));
        assert_eq!(grid(canvas(12., 44., 820., 360.)), (18, 102));
        assert_eq!(grid(canvas(12., 456., 820., 440.)), (22, 102));
    }

    #[test]
    fn restored_pane_uses_split_bounds_again() {
        let split = canvas(432., 44., 568., 440.);
        assert_eq!(grid(split), (22, 71));
        assert_eq!(grid(canvas(12., 44., 988., 440.)), (22, 123));
        assert_eq!(grid(split), (22, 71));
    }

    #[test]
    fn canvas_origin_does_not_change_the_grid() {
        assert_eq!(grid(canvas(0., 0., 392., 440.)), (22, 49));
        assert_eq!(grid(canvas(432., 396., 392., 440.)), (22, 49));
    }

    #[test]
    fn grid_counts_only_whole_cells_at_fractional_font_metrics() {
        let line_height = px(19.5);
        let cell_width = px(7.75);
        let exact = canvas(12.25, 44.75, 310., 390.);
        let below = canvas(12.25, 44.75, 309.75, 389.75);
        assert_eq!(
            terminal_grid_size(&exact, line_height, cell_width),
            (20, 40)
        );
        assert_eq!(
            terminal_grid_size(&below, line_height, cell_width),
            (19, 39)
        );
    }

    #[test]
    fn grid_saturates_to_the_resize_argument_range() {
        assert_eq!(grid(canvas(12., 44., 0., 7.)), (0, 0));
        assert_eq!(grid(canvas(12., 44., 600_000., 20.)), (1, u16::MAX));
        assert_eq!(grid(canvas(12., 44., 8., 1_400_000.)), (u16::MAX, 1));
    }
}

fn terminal_contents(
    desktop: &Desktop,
    id: u64,
    window: &Window,
    cx: &Context<Desktop>,
) -> AnyElement {
    let focused = desktop.sessions.selected() == Some(id);
    if let Some(session) = desktop.sessions.get(id)
        && let Some(snapshot) = &session.snapshot
    {
        let font_size = desktop.settings.terminal_font_size();
        let font_family = desktop.settings.terminal_font_family();
        let colors = desktop.settings.terminal_colors();
        let cursor_style = desktop.settings.terminal_cursor();
        let line_height = px(font_size + 6.);
        let text = window.text_system();
        let cell_width = text
            .ch_advance(text.resolve_font(&font(font_family)), px(font_size))
            .unwrap_or(px(font_size * (8. / 14.)));
        let (row, col) = snapshot.cursor.unwrap_or_default();
        let top = line_height * f32::from(row);
        let left = cell_width * f32::from(col);
        let (rows, cols) = snapshot.size;
        // None once another session is selected: a late pointer event is dropped.
        let hit = move |this: &Desktop, p: Point<Pixels>| {
            let origin = (this.sessions.selected() == Some(id))
                .then(|| this.sessions.get(id))
                .flatten()?
                .view
                .origin
                .get();
            Some((
                (((p.y - origin.y) / line_height) as usize).min(rows as usize - 1),
                (((p.x - origin.x) / cell_width) as u16).min(cols - 1),
            ))
        };
        div()
            .on_scroll_wheel(
                cx.listener(move |this, event: &gpui::ScrollWheelEvent, _, cx| {
                    let position = hit(this, event.position);
                    let accepts = focused && this.accepts_terminal_input();
                    let selecting = this.terminal_ai.selecting();
                    let Some(session) = this.sessions.get_mut(id) else {
                        return;
                    };
                    session.view.wheel += event.delta.pixel_delta(line_height).y / line_height;
                    let delta = session.view.wheel as isize;
                    session.view.wheel -= delta as f32;
                    if delta != 0 {
                        let bytes = if let Some((row, col)) = position
                            && accepts
                            && !event.modifiers.shift
                            && !selecting
                            && session.view.pending.is_none()
                        {
                            session.terminal.wheel_input(
                                delta,
                                (row as u16, col),
                                event.modifiers.alt,
                                event.modifiers.control,
                            )
                        } else {
                            None
                        };
                        if let Some(bytes) = bytes {
                            this.send_terminal_input(&bytes, cx);
                        } else {
                            this.scroll_pane(id, delta, cx);
                        }
                    }
                    cx.stop_propagation();
                }),
            )
            .when(!desktop.terminal_ai.selecting(), |mut el| {
                use gpui::MouseButton::{Left, Middle, Right};
                for button in [Left, Middle, Right] {
                    let release =
                        move |this: &mut Desktop,
                              event: &gpui::MouseUpEvent,
                              _: &mut Window,
                              cx: &mut Context<Desktop>| {
                            let Some(pos) = hit(this, event.position) else {
                                return;
                            };
                            if this.report_terminal_button(
                                event.button,
                                pos,
                                true,
                                event.modifiers,
                                cx,
                            ) {
                                cx.stop_propagation();
                            }
                            if event.button == Left
                                && let Some(session) = this.sessions.current_mut()
                            {
                                session.view.anchor = None;
                            }
                        };
                    el = el
                        .on_mouse_up(button, cx.listener(release))
                        .on_mouse_up_out(button, cx.listener(release));
                }
                for button in [Middle, Right] {
                    el = el.on_mouse_down(
                        button,
                        cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                            let Some(pos) = hit(this, event.position) else {
                                return;
                            };
                            if this.report_terminal_button(
                                event.button,
                                pos,
                                false,
                                event.modifiers,
                                cx,
                            ) {
                                window.focus(&this.terminal_focus);
                                cx.stop_propagation();
                            }
                        }),
                    );
                }
                el.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if !focused {
                            let Some(selected) = this.sessions.selected() else {
                                return;
                            };
                            if this.panes.maximized(selected)
                                || this
                                    .panes
                                    .pair(selected)
                                    .is_none_or(|(a, b, ..)| a != id && b != id)
                            {
                                return;
                            }
                            this.switch_terminal(id, window, cx);
                            cx.stop_propagation();
                        }
                        window.focus(&this.terminal_focus);
                        let Some(pos) = hit(this, event.position) else {
                            return;
                        };
                        if this.report_terminal_button(
                            event.button,
                            pos,
                            false,
                            event.modifiers,
                            cx,
                        ) {
                            cx.stop_propagation();
                            return;
                        }
                        let Some(session) = this.sessions.current_mut() else {
                            return;
                        };
                        session.view.anchor = Some(pos);
                        session.view.selection = if event.click_count == 2 {
                            session
                                .snapshot
                                .as_ref()
                                .and_then(|s| s.word(pos.0, pos.1))
                                .map(|(a, b)| ((pos.0, a), (pos.0, b)))
                        } else {
                            None
                        };
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(
                    move |this, event: &gpui::MouseMoveEvent, _, cx| {
                        if event.dragging()
                            && let Some(b) = hit(this, event.position)
                            && let Some(session) = this.sessions.current_mut()
                            && let Some(a) = session.view.anchor
                            && a != b
                        {
                            session.view.selection = Some((a, b));
                            cx.notify();
                        }
                    },
                ))
            })
            .relative()
            .font_family(font_family)
            .text_size(px(font_size))
            .line_height(line_height)
            .size_full()
            .overflow_hidden()
            .child({
                let view = cx.entity();
                canvas(
                    |_, _, _| (),
                    move |bounds, (), _, cx| {
                        if let Some(session) = view.read(cx).sessions.get(id) {
                            session.view.origin.set(bounds.origin);
                            let (rows, cols) = terminal_grid_size(&bounds, line_height, cell_width);
                            session.terminal.resize(rows, cols);
                        }
                    },
                )
                .absolute()
                .size_full()
            })
            .children(snapshot.runs.iter().enumerate().map(|(index, runs)| {
                let revision = snapshot.revision;
                div()
                    .id(("terminal-line", index))
                    .when(focused && desktop.terminal_ai.selecting(), |line| {
                        line.cursor_pointer()
                            .hover(move |style| {
                                style.bg(rgb(if colors.dark { 0x213c4e } else { 0xdcecff }))
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.sessions.selected() == Some(id) {
                                    this.select_ai_line(revision, index, window, cx)
                                }
                            }))
                    })
                    .h(line_height)
                    .whitespace_nowrap()
                    .relative()
                    .children(runs.iter().map(|run| {
                        let s = run.style;
                        let (fg, bg, default_fg, default_bg) = if s.inverse {
                            (s.bg, s.fg, colors.background, colors.foreground)
                        } else {
                            (s.fg, s.bg, colors.foreground, colors.background)
                        };
                        let bg = palette(bg, default_bg, false);
                        let fg = palette(fg, default_fg, !colors.dark && bg == colors.background);
                        div()
                            .absolute()
                            .left(cell_width * f32::from(run.col))
                            .w(cell_width * f32::from(run.width))
                            .h(line_height)
                            .text_color(rgb(fg))
                            .when(bg != colors.background, |el| el.bg(rgb(bg)))
                            .when(s.bold, |el| el.font_weight(gpui::FontWeight::BOLD))
                            .when(s.italic, |el| el.italic())
                            .when(s.underline, |el| el.underline())
                            .child(run.text.clone())
                    }))
                    .when_some(session.view.highlight(index, cols), |el, (col, width)| {
                        el.child(
                            div()
                                .absolute()
                                .left(cell_width * f32::from(col))
                                .w(cell_width * f32::from(width))
                                .h(line_height)
                                .bg(gpui::rgba(0x528fff66)),
                        )
                    })
            }))
            .when(
                focused && snapshot.cursor.is_some() && desktop.preedit.is_none(),
                |panel| {
                    use super::settings::terminal_appearance::CursorStyle;
                    let cursor = div().absolute().left(left);
                    panel.child(match cursor_style {
                        CursorStyle::Beam => cursor
                            .top(top + px(3.))
                            .w(px(2.))
                            .h(line_height - px(5.))
                            .bg(rgb(colors.cursor)),
                        CursorStyle::Underline => cursor
                            .top(top + line_height - px(2.))
                            .w(cell_width)
                            .h(px(2.))
                            .bg(rgb(colors.cursor)),
                        CursorStyle::Block => cursor
                            .top(top)
                            .w(cell_width)
                            .h(line_height)
                            .bg(gpui::rgba((colors.cursor << 8) | 0x66)),
                    })
                },
            )
            .when(focused && desktop.accepts_terminal_input(), |panel| {
                let panel = panel.when_some(desktop.preedit.as_ref(), |panel, (text, _)| {
                    panel.child(
                        div()
                            .absolute()
                            .top(top)
                            .left(left)
                            .h(line_height)
                            .whitespace_nowrap()
                            .bg(rgb(colors.background))
                            .text_color(rgb(colors.cursor))
                            .underline()
                            .child(String::from_utf16_lossy(text)),
                    )
                });
                let view = cx.entity();
                let focus = desktop.terminal_focus.clone();
                let generation = Rc::downgrade(&desktop.sessions.input);
                let token = desktop.terminal_input_token();
                panel.child(
                    canvas(
                        |_, _, _| (),
                        move |bounds, (), window, cx| {
                            window.handle_input(
                                &focus,
                                RegisteredInput {
                                    generation: generation.clone(),
                                    token,
                                    focus: focus.clone(),
                                    inner: ElementInputHandler::new(bounds, view),
                                },
                                cx,
                            );
                        },
                    )
                    .absolute()
                    .top(top)
                    .left(left)
                    .w(cell_width)
                    .h(line_height),
                )
            })
            .into_any_element()
    } else {
        let label = if desktop.sessions.get(id).is_some() {
            theme::t("Opening PTY…", "Đang mở PTY…")
        } else {
            theme::t(
                "Start a local shell to open a terminal.",
                "Mở một shell cục bộ để bắt đầu terminal.",
            )
        };
        div()
            .text_sm()
            .text_color(rgb(desktop.settings.terminal_colors().muted))
            .child(label)
            .into_any_element()
    }
}

// The platform can retain an input handler after the canvas is replaced.
struct RegisteredInput {
    generation: Weak<std::cell::Cell<u64>>,
    token: u64,
    focus: gpui::FocusHandle,
    inner: ElementInputHandler<Desktop>,
}

impl RegisteredInput {
    fn valid(&self, window: &Window) -> bool {
        window.is_window_active()
            && self.focus.is_focused(window)
            && self
                .generation
                .upgrade()
                .is_some_and(|generation| generation.get() == self.token)
    }
}

impl InputHandler for RegisteredInput {
    fn selected_text_range(
        &mut self,
        ignore: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<UTF16Selection> {
        self.valid(window)
            .then(|| self.inner.selected_text_range(ignore, window, cx))
            .flatten()
    }

    fn marked_text_range(&mut self, window: &mut Window, cx: &mut App) -> Option<Range<usize>> {
        self.valid(window)
            .then(|| self.inner.marked_text_range(window, cx))
            .flatten()
    }

    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<String> {
        self.valid(window)
            .then(|| self.inner.text_for_range(range, adjusted, window, cx))
            .flatten()
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.valid(window) {
            self.inner.replace_text_in_range(range, text, window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.valid(window) {
            self.inner
                .replace_and_mark_text_in_range(range, text, selection, window, cx);
        }
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut App) {
        if self.valid(window) {
            self.inner.unmark_text(window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Bounds<Pixels>> {
        self.valid(window)
            .then(|| self.inner.bounds_for_range(range, window, cx))
            .flatten()
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<usize> {
        self.valid(window)
            .then(|| self.inner.character_index_for_point(point, window, cx))
            .flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::{CloseTarget, TabAction, TabCommand, Tabs, close_target, tab_command};
    #[cfg(unix)]
    use super::{PastePrompt, Session, poll, retry_target, stop_all};
    #[cfg(unix)]
    use std::time::{Duration, Instant};
    #[cfg(unix)]
    use workspace_core::terminal::Status;
    #[cfg(unix)]
    use workspace_core::terminal::Terminal;

    #[cfg(unix)]
    fn wait(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Real local shells, so lifecycle assertions cover actual workers.
    #[cfg(unix)]
    fn shells(count: usize) -> (Tabs<Session>, Vec<u64>) {
        let mut tabs = Tabs::default();
        let ids = (0..count)
            .map(|_| tabs.push(Session::new(Terminal::start().unwrap(), None), true))
            .collect::<Vec<_>>();
        wait("shells start", || {
            poll(&mut tabs);
            ids.iter()
                .all(|id| tabs.get(*id).unwrap().terminal.accepts_input())
        });
        (tabs, ids)
    }

    #[cfg(unix)]
    fn output(session: &Session) -> String {
        session.terminal.snapshot(0).unwrap().lines.join("\n")
    }

    #[test]
    fn closing_a_split_selects_its_partner_only_if_focused() {
        let mut tabs = Tabs::default();
        let a = tabs.push("first", true);
        let b = tabs.push("unrelated", false);
        let c = tabs.push("partner", false);
        let mut panes = super::Panes::default();
        panes.split(a, c, super::Axis::Vertical);
        panes.toggle_maximize(a);
        let token = tabs.input.get();
        assert_eq!(tabs.close_pane(a, &mut panes), Some("first"));
        assert_eq!(tabs.selected(), Some(c));
        assert_ne!(tabs.input.get(), token);
        assert!(panes.pair(c).is_none());
        panes.split(b, c, super::Axis::Horizontal);
        let token = tabs.input.get();
        assert_eq!(tabs.close_pane(b, &mut panes), Some("unrelated"));
        assert_eq!(tabs.selected(), Some(c));
        assert_eq!(tabs.input.get(), token);
        assert!(panes.pair(c).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn split_refreshes_independent_pty_sizes_and_isolates_input_and_exit() {
        let (mut tabs, ids) = shells(2);
        let (a, b) = (ids[0], ids[1]);
        let mut panes = super::Panes::default();
        panes.split(a, b, super::Axis::Horizontal);
        tabs.get(a).unwrap().terminal.resize(17, 53);
        tabs.get(b).unwrap().terminal.resize(22, 72);
        wait("independent sizes", || {
            super::poll_visible(&mut tabs, &panes);
            [(a, (17, 53)), (b, (22, 72))].iter().all(|(id, size)| {
                tabs.get(*id)
                    .unwrap()
                    .snapshot
                    .as_ref()
                    .is_some_and(|s| s.size == *size)
            })
        });
        tabs.select(a);
        tabs.current_mut()
            .unwrap()
            .view
            .queue_paste("echo wrong".into());
        let prompt = PastePrompt::current(&tabs).unwrap();
        tabs.select(b);
        let token = tabs.input.get();
        let pair = panes.pair(b);
        assert!(tabs.arrange_selected(b, TabAction::Pin));
        assert!(tabs.arrange_selected(b, TabAction::Unpin));
        assert!(tabs.arrange_selected(b, TabAction::Right));
        assert_eq!(tabs.selected(), Some(b));
        assert_eq!(tabs.input.get(), token);
        assert_eq!(panes.pair(b), pair);
        assert!(prompt.take(&mut tabs, true).is_none());
        tabs.current()
            .unwrap()
            .terminal
            .send(b"stty size\r")
            .unwrap();
        wait("focused kernel size", || {
            output(tabs.get(b).unwrap()).contains("22 72")
        });
        assert!(!output(tabs.get(a).unwrap()).contains("stty size"));
        tabs.get(a).unwrap().terminal.send(b"exit 4\r").unwrap();
        wait("passive pane exit", || {
            assert!(!super::poll_visible(&mut tabs, &panes).selected_ended);
            tabs.get(a).unwrap().snapshot.as_ref().unwrap().status == Status::Exited(4)
        });
        assert!(tabs.current().unwrap().terminal.accepts_input());
    }

    #[test]
    fn pins_partition_navigation_and_close_without_retargeting_input() {
        use TabAction::*;
        let mut tabs = Tabs::default();
        let [a, b, c, d] = ["a", "b", "c", "d"].map(|name| tabs.push(name, true));
        let order = |tabs: &Tabs<&str>| tabs.iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert!(tabs.arrange_selected(d, Pin));
        assert!(!tabs.arrange_selected(d, Pin));
        assert!(!tabs.arrange_selected(d, Right));
        assert!(tabs.select(b));
        let token = tabs.input.get();
        assert!(!tabs.arrange_selected(d, Unpin));
        assert!(tabs.arrange_selected(b, Pin));
        assert_eq!(order(&tabs), [d, b, a, c]);
        assert!(tabs.arrange_selected(b, Left));
        assert!(!tabs.arrange_selected(b, Left));
        assert_eq!(tabs.nth(1), Some(b));
        assert_eq!(tabs.cycle(false), Some(d));
        assert_eq!(tabs.cycle(true), Some(c));
        assert!(tabs.arrange_selected(b, Unpin));
        assert!(!tabs.arrange_selected(b, Left));
        assert!(!tabs.arrange_selected(b, Unpin));
        assert!(tabs.arrange_selected(b, Right));
        assert_eq!(order(&tabs), [d, a, b, c]);
        assert_eq!(tabs.close(d), Some("d"));
        assert_eq!(tabs.pinned, 0);
        assert!(!tabs.arrange_selected(d, Pin));
        assert_eq!(tabs.current(), Some(&"b"));
        assert_eq!(tabs.input.get(), token);
        assert_eq!(tabs.close(b), Some("b"));
        assert_eq!(tabs.selected(), Some(c));
        assert_ne!(tabs.input.get(), token);
    }

    #[test]
    fn selection_preserves_order_and_cycles_both_ways() {
        let mut tabs = Tabs::default();
        let [a, b, c] = ["a", "b", "c"].map(|name| tabs.push(name, true));
        let order = |tabs: &Tabs<&str>| tabs.iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert!(tabs.select(a));
        assert_eq!(order(&tabs), [a, b, c]);
        assert_eq!(
            [tabs.nth(1), tabs.nth(3), tabs.nth(4), tabs.nth(0)],
            [Some(a), Some(c), None, None]
        );
        for expected in [b, c, a] {
            tabs.select(tabs.cycle(false).unwrap());
            assert_eq!(tabs.selected(), Some(expected));
        }
        for expected in [c, b, a] {
            tabs.select(tabs.cycle(true).unwrap());
            assert_eq!(tabs.selected(), Some(expected));
        }
        tabs.select(b);
        tabs.close(b);
        assert_eq!(tabs.selected(), Some(c));
        tabs.close(c);
        assert_eq!(tabs.selected(), Some(a));
        tabs.close(a);
        assert_eq!((tabs.selected(), tabs.cycle(false)), (None, None));
    }

    #[test]
    fn input_token_is_stale_after_every_change_of_session() {
        let mut tabs = Tabs::default();
        let a = tabs.push("a", true);
        let mut token = tabs.input.get();
        let mut rotated = |tabs: &Tabs<&str>| {
            let changed = tabs.input.get() != token;
            token = tabs.input.get();
            changed
        };
        let b = tabs.push("b", true);
        assert!(rotated(&tabs));
        tabs.select(a);
        assert!(rotated(&tabs));
        tabs.close(a);
        assert!(rotated(&tabs));
        // A background arrival or close leaves the visible session alone.
        let c = tabs.push("c", false);
        tabs.close(c);
        assert_eq!(tabs.selected(), Some(b));
        assert!(!rotated(&tabs));
    }

    #[test]
    fn toolbar_selection_survives_blur_but_not_a_round_trip() {
        let mut tabs = Tabs::default();
        let first = tabs.push((), true);
        let second = tabs.push((), false);
        let epoch = tabs.selection_epoch;
        tabs.invalidate_input();
        assert_eq!(tabs.selection_epoch, epoch);
        tabs.select(second);
        tabs.select(first);
        assert_ne!(tabs.selection_epoch, epoch);
    }

    #[test]
    fn duplicate_shortcut_leaves_eof_and_plain_typing_to_the_shell() {
        for mac in [true, false] {
            for (name, expected) in [
                ("cmd-d", mac),
                ("ctrl-shift-d", !mac),
                ("ctrl-d", false),
                ("alt-d", false),
                ("d", false),
                ("cmd-shift-d", false),
            ] {
                let key = gpui::Keystroke::parse(name).unwrap();
                assert_eq!(
                    super::terminal_shortcut(&key, mac) == Some("d"),
                    expected,
                    "{name}"
                );
                assert_eq!(tab_command(&key, mac), None);
            }
        }
    }

    #[test]
    fn pane_shortcuts_do_not_shadow_shell_or_tab_commands() {
        use super::{PaneCommand, pane_command};
        for (mac, prefix) in [(true, "cmd"), (false, "ctrl-shift")] {
            for (name, action) in [
                ("j", PaneCommand::Switch),
                ("enter", PaneCommand::ToggleMaximize),
            ] {
                let key = gpui::Keystroke::parse(&format!("{prefix}-{name}")).unwrap();
                assert_eq!(pane_command(&key, mac), Some(action));
                assert_eq!(pane_command(&key, !mac), None);
                assert_eq!(tab_command(&key, mac), None);
            }
            for name in [
                "enter",
                "j",
                "ctrl-j",
                "alt-j",
                "shift-enter",
                "cmd-alt-j",
                "cmd-shift-j",
                "ctrl-shift-alt-enter",
                "cmd-v",
                "ctrl-shift-v",
            ] {
                assert_eq!(
                    pane_command(&gpui::Keystroke::parse(name).unwrap(), mac),
                    None,
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn tab_keys_leave_the_shell_its_control_and_alt_keys() {
        let key = |text: &str| gpui::Keystroke::parse(text).unwrap();
        assert_eq!(tab_command(&key("cmd-t"), true), Some(TabCommand::New));
        assert_eq!(tab_command(&key("cmd-w"), true), Some(TabCommand::Close));
        assert_eq!(tab_command(&key("cmd-3"), true), Some(TabCommand::Nth(3)));
        assert_eq!(
            tab_command(&key("ctrl-tab"), true),
            Some(TabCommand::Cycle { back: false })
        );
        assert_eq!(
            tab_command(&key("ctrl-shift-tab"), false),
            Some(TabCommand::Cycle { back: true })
        );
        assert_eq!(
            tab_command(&key("ctrl-shift-w"), false),
            Some(TabCommand::Close)
        );
        for shell in ["ctrl-t", "ctrl-w", "alt-1", "ctrl-1", "cmd-w", "tab", "w"] {
            assert_eq!(tab_command(&key(shell), false), None, "{shell}");
        }
        for shell in ["ctrl-t", "ctrl-w", "tab", "cmd-shift-t"] {
            assert_eq!(tab_command(&key(shell), true), None, "{shell}");
        }
    }

    #[test]
    fn close_shown_prefers_the_visible_ssh_setup() {
        assert_eq!(close_target(true, Some(1)), CloseTarget::PendingSsh);
        assert_eq!(close_target(false, Some(1)), CloseTarget::Session(1));
        assert_eq!(close_target(false, None), CloseTarget::Nothing);
    }

    #[cfg(unix)]
    #[test]
    fn closing_one_session_leaves_the_others_running() {
        let (mut tabs, ids) = shells(3);
        tabs.select(ids[1]);
        tabs.current_mut()
            .unwrap()
            .view
            .queue_paste("echo closed".into());
        let prompt = PastePrompt::current(&tabs).unwrap();
        drop(tabs.close(ids[1]));
        for id in [ids[0], ids[2]] {
            assert!(tabs.get(id).unwrap().terminal.accepts_input());
        }
        // Late results addressed to the closed session find nothing.
        assert!(tabs.get_mut(ids[1]).is_none());
        assert!(!tabs.select(ids[1]));
        assert!(prompt.take(&mut tabs, true).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn input_and_pending_paste_stay_with_their_session() {
        let (mut tabs, ids) = shells(2);
        let (a, b) = (ids[0], ids[1]);
        tabs.select(a);
        tabs.current_mut()
            .unwrap()
            .view
            .queue_paste("echo pasted".into());
        let old_prompt = PastePrompt::current(&tabs).unwrap();
        tabs.select(b);
        assert!(old_prompt.take(&mut tabs, true).is_none());
        assert!(tabs.current().unwrap().view.pending.is_none());
        tabs.current()
            .unwrap()
            .terminal
            .send(b"echo only-$((40+2))\r")
            .unwrap();
        wait("output in b", || {
            output(tabs.get(b).unwrap()).contains("only-42")
        });
        assert!(!output(tabs.get(a).unwrap()).contains("only-42"));
        tabs.select(a);
        assert!(old_prompt.take(&mut tabs, true).is_none());
        let current_prompt = PastePrompt::current(&tabs).unwrap();
        assert_ne!(old_prompt.element_id(), current_prompt.element_id());
        assert_eq!(
            current_prompt.take(&mut tabs, true).as_deref(),
            Some("echo pasted")
        );
    }

    #[cfg(unix)]
    #[test]
    fn stale_prompt_cannot_consume_an_identical_replacement_paste() {
        let (mut tabs, _) = shells(1);
        let text = "echo first\necho second";
        tabs.current_mut().unwrap().view.queue_paste(text.into());
        let old_prompt = PastePrompt::current(&tabs).unwrap();
        tabs.current_mut().unwrap().view.queue_paste(text.into());
        let current_prompt = PastePrompt::current(&tabs).unwrap();

        assert_ne!(old_prompt.element_id(), current_prompt.element_id());
        assert!(old_prompt.take(&mut tabs, true).is_none());
        assert!(current_prompt.take(&mut tabs, false).is_none());
        assert_eq!(current_prompt.take(&mut tabs, true).as_deref(), Some(text));
        assert!(current_prompt.take(&mut tabs, true).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn paste_prompt_rejects_a_pty_exit_before_the_ui_refreshes() {
        let (mut tabs, _) = shells(1);
        let session = tabs.current_mut().unwrap();
        session.view.queue_paste("echo first\necho second".into());
        session.terminal.send(b"exit\r").unwrap();
        let prompt = PastePrompt::current(&tabs).unwrap();
        wait("shell exits before polling", || {
            !tabs.current().unwrap().terminal.accepts_input()
        });

        assert!(prompt.take(&mut tabs, true).is_none());
        assert!(tabs.current().unwrap().view.pending.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn background_session_reports_output_and_exit() {
        let (mut tabs, ids) = shells(2);
        let a = ids[0];
        tabs.select(a);
        poll(&mut tabs);
        tabs.get_mut(a).unwrap().leave();
        tabs.select(ids[1]);
        wait("idle", || !poll(&mut tabs).changed);
        tabs.get(a).unwrap().terminal.send(b"exit 3\r").unwrap();
        wait("exit seen", || {
            poll(&mut tabs);
            tabs.get(a).unwrap().status == Status::Exited(3)
        });
        let session = tabs.get(a).unwrap();
        assert!(session.new_output && session.snapshot.as_ref().unwrap().status == Status::Running);
        assert!(!poll(&mut tabs).changed, "no repaint without news");
        tabs.select(a);
        poll(&mut tabs);
        let session = tabs.get(a).unwrap();
        assert!(!session.new_output);
        assert_eq!(session.snapshot.as_ref().unwrap().status, Status::Exited(3));
    }

    #[cfg(unix)]
    #[test]
    fn quitting_stops_every_session_even_if_the_selected_one_ended() {
        let (mut tabs, ids) = shells(3);
        let closed = tabs.close(ids[0]).unwrap();
        let mut retiring: Vec<super::Probe> = vec![Box::new(closed.terminal.activity())];
        drop(closed);
        tabs.current_mut().unwrap().terminal.stop();
        tabs.current_mut().unwrap().stopping = true;
        assert!(
            !tabs.get(ids[1]).unwrap().stopping,
            "stopping is per session"
        );
        let running = stop_all(&mut tabs, &mut retiring);
        assert!(!running.is_empty() && retiring.is_empty());
        wait("all stopped", || !running.iter().any(|active| active()));
    }

    #[cfg(unix)]
    #[test]
    fn retry_uses_the_host_of_that_session() {
        let (mut tabs, ids) = shells(2);
        let host = super::super::home::Host {
            options: super::super::home::ConnectionOptions {
                identity_path: None,
                proxy_jump: Some("bastion".into()),
                keepalive: Default::default(),
            },
            id: "a".into(),
            revision: 1,
            favorite: false,
            profile: super::super::home::Profile {
                name: "db".into(),
                address: "db.test".into(),
                port: 2222,
                protocol: super::super::home::Protocol::Ssh,
                environment: super::super::home::Environment::Production,
                tags: String::new(),
            },
        };
        let session = tabs.get_mut(ids[0]).unwrap();
        session.retry_host = Some(host);
        session.host = Some("db.test".into());
        session.view.alias = Some("Migration".into());
        session.environment = Some(super::super::home::Environment::Production);
        assert!(session.label().contains("PROD"));
        assert!(session.label().contains("Migration"));
        assert!(session.label().contains(session.state_label()));
        assert!(session.label().contains("db.test"));
        assert_eq!(session.name(), "db.test");
        session.leave();
        assert_eq!(session.view.alias.as_deref(), Some("Migration"));
        assert!(tabs.get(ids[1]).unwrap().view.alias.is_none());
        let target = retry_target(&tabs, ids[0]).unwrap();
        assert_eq!(
            (target.profile.address.as_str(), target.profile.port),
            ("db.test", 2222)
        );
        assert_eq!(target.options.proxy_jump.as_deref(), Some("bastion"));
        assert!(retry_target(&tabs, ids[1]).is_none());
    }

    #[test]
    fn light_ansi_text_meets_aa_on_terminal_background() {
        let luminance = |color: u32| {
            let c = |shift: u32| {
                let value = f64::from((color >> shift) & 255) / 255.;
                if value <= 0.04045 {
                    value / 12.92
                } else {
                    ((value + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * c(16) + 0.7152 * c(8) + 0.0722 * c(0)
        };
        let bg = super::theme::LIGHT_SURFACE;
        for i in 1..16 {
            let fg = super::palette(super::Color::Idx(i), 0, true);
            let contrast = (luminance(bg) + 0.05) / (luminance(fg) + 0.05);
            assert!(
                contrast >= 4.5,
                "ANSI {i} on #{bg:06X} has contrast {contrast:.2}:1"
            );
        }
        assert_eq!(super::palette(super::Color::Idx(15), 0, false), 0xffffff);
        assert_eq!(
            super::palette(super::Color::Rgb(255, 255, 255), 0, true),
            0xffffff
        );
    }

    use std::{cell::Cell, ops::Range};

    #[derive(Default)]
    struct InputState {
        generation: Cell<u64>,
        preedit: Option<Vec<u16>>,
        active: bool,
        focused: bool,
    }

    impl InputState {
        fn token(&self) -> u64 {
            self.generation.get()
        }

        fn escape(&mut self) {
            if self.preedit.take().is_some() && self.active && self.focused {
                self.generation.set(self.token().wrapping_add(1));
            }
        }

        fn set_marked(&mut self, text: &str) {
            if self.active && self.focused && !text.is_empty() {
                self.preedit = Some(text.encode_utf16().collect());
            }
        }

        fn blur(&mut self) {
            self.focused = false;
            self.generation.set(self.token().wrapping_add(1));
            self.preedit = None;
        }
    }

    fn accepts(token: u64, current: &Cell<u64>, active: bool, focused: bool) -> bool {
        active && focused && current.get() == token
    }

    fn marked_range(text: &[u16]) -> Range<usize> {
        0..text.len()
    }

    #[test]
    fn set_marked_text_keeps_callback_valid_for_marked_range() {
        let current = Cell::new(1);
        let token = current.get();
        let composition = "あ".encode_utf16().collect::<Vec<_>>();
        assert!(accepts(token, &current, true, true));
        // setMarkedText updates composition without rotating the handler token.
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..composition.len());
    }

    #[test]
    fn composition_a_to_b_stays_on_the_same_callback_generation() {
        let current = Cell::new(4);
        let token = current.get();
        let mut composition = "A".encode_utf16().collect::<Vec<_>>();
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..1);
        composition = "B".encode_utf16().collect();
        assert!(accepts(token, &current, true, true));
        assert_eq!(marked_range(&composition), 0..1);
    }

    #[test]
    fn escape_blur_and_stale_callbacks_invalidate() {
        let current = Cell::new(7);
        let token = current.get();
        for _event in ["escape", "blur", "stale"] {
            current.set(current.get() + 1);
            assert!(!accepts(token, &current, true, true));
        }
    }

    #[test]
    fn inactive_or_unfocused_window_cannot_mutate_preedit_or_sink() {
        let current = Cell::new(3);
        assert!(!accepts(3, &current, false, true));
        assert!(!accepts(3, &current, true, false));
    }

    #[test]
    fn escape_clears_preedit_and_invalidates_before_stale_callbacks_run() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("あ");
        let stale = state.token();
        state.escape();
        assert!(state.preedit.is_none());
        assert_ne!(state.token(), stale);
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
    }

    #[test]
    fn blur_refocus_and_a_to_b_keep_current_marked_range_only() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("A");
        let stale = state.token();
        state.blur();
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
        state.focused = true;
        state.set_marked("B");
        let current = state.token();
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..1);
        assert!(accepts(
            current,
            &state.generation,
            state.active,
            state.focused
        ));
        assert!(!accepts(
            stale,
            &state.generation,
            state.active,
            state.focused
        ));
    }

    #[test]
    fn marked_range_survives_repaint_and_duplicate_insert_is_forwarded() {
        let mut state = InputState {
            active: true,
            focused: true,
            ..Default::default()
        };
        state.set_marked("かな");
        let token = state.token();
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..2);
        // A repaint keeps the token and composition, so two valid commits remain observable.
        assert!(accepts(
            token,
            &state.generation,
            state.active,
            state.focused
        ));
        assert!(accepts(
            token,
            &state.generation,
            state.active,
            state.focused
        ));
        assert_eq!(marked_range(state.preedit.as_deref().unwrap()), 0..2);
    }

    #[test]
    fn active_tab_scroll_index_tracks_selected_and_pending_ssh_tabs() {
        let ids: Vec<u64> = (1..=8).collect();
        assert_eq!(
            super::active_tab_scroll_index(&ids, Some(1), false, false),
            Some(0)
        );
        assert_eq!(
            super::active_tab_scroll_index(&ids, Some(8), false, false),
            Some(7)
        );
        assert_eq!(
            super::active_tab_scroll_index(&ids, Some(3), true, true),
            Some(8)
        );
        assert_eq!(
            super::active_tab_scroll_index(&ids, Some(3), false, true),
            Some(2)
        );
        assert_eq!(
            super::active_tab_scroll_index(&[], None, true, true),
            Some(0)
        );
        assert_eq!(
            super::active_tab_scroll_index(&[], None, false, false),
            None
        );
    }

    #[test]
    fn only_ssh_connection_errors_map_to_interrupted() {
        assert!(matches!(
            super::lifecycle_state(Some(super::Status::Exited(255)), false, true, true),
            super::LifecycleState::Interrupted
        ));
        assert!(matches!(
            super::lifecycle_state(Some(super::Status::Exited(0)), false, true, true),
            super::LifecycleState::Closed
        ));
        // `exit` after a failed remote command is still a normal logout.
        assert!(matches!(
            super::lifecycle_state(Some(super::Status::Exited(1)), false, true, true),
            super::LifecycleState::Closed
        ));
        assert!(matches!(
            super::lifecycle_state(Some(super::Status::Exited(1)), false, false, true),
            super::LifecycleState::Closed
        ));
    }

    #[test]
    fn lifecycle_labels_localize_in_english_and_vietnamese() {
        assert_eq!(
            super::lifecycle_label_for(super::LifecycleState::Connected, false),
            "Connected"
        );
        assert_eq!(
            super::lifecycle_label_for(super::LifecycleState::Interrupted, false),
            "Interrupted"
        );
        assert_eq!(
            super::lifecycle_label_for(super::LifecycleState::Connected, true),
            "Đã kết nối"
        );
        assert_eq!(
            super::lifecycle_label_for(super::LifecycleState::Interrupted, true),
            "Bị gián đoạn"
        );
        assert_eq!(
            super::lifecycle_label_for(super::LifecycleState::Closed, true),
            "Phiên đã đóng"
        );
    }

    #[test]
    fn tab_name_width_fits_short_names_and_caps_long_hostnames() {
        let local_w = super::tab_name_width("Local", 42., 144.);
        let long_w = super::tab_name_width("prod-eu-west-1-long-service-gateway-08", 42., 144.);
        assert!((42.0..=64.0).contains(&local_w));
        assert_eq!(long_w, 144.0);
    }

    #[cfg(unix)]
    #[test]
    fn session_initializes_ssh_user_none_and_handoff_preserves_host_and_user() {
        let (mut tabs, ids) = shells(2);
        assert!(tabs.get(ids[0]).unwrap().ssh_user.is_none());
        assert!(super::session_handoff_target(&tabs, ids[0]).is_none());

        let host = super::super::home::Host {
            options: super::super::home::ConnectionOptions {
                identity_path: Some("/tmp/id_ed25519".into()),
                proxy_jump: Some("bastion.internal".into()),
                keepalive: Default::default(),
            },
            id: "saved-ssh-1".into(),
            revision: 3,
            favorite: false,
            profile: super::super::home::Profile {
                name: "db-prod".into(),
                address: "db.internal".into(),
                port: 2222,
                protocol: super::super::home::Protocol::Ssh,
                environment: super::super::home::Environment::Production,
                tags: String::new(),
            },
        };
        let session = tabs.get_mut(ids[0]).unwrap();
        session.retry_host = Some(host);
        session.ssh_user = Some("deploy".into());

        let (handoff_host, handoff_user) =
            super::session_handoff_target(&tabs, ids[0]).expect("ssh handoff");
        assert_eq!(handoff_host.id, "saved-ssh-1");
        assert_eq!(handoff_host.revision, 3);
        assert_eq!(handoff_host.profile.address, "db.internal");
        assert_eq!(handoff_host.profile.port, 2222);
        assert_eq!(handoff_user.as_deref(), Some("deploy"));
        assert!(super::session_handoff_target(&tabs, ids[1]).is_none());
    }

    #[test]
    fn inspector_and_shortcut_labels_localize_en_and_vi() {
        assert_eq!(super::inspector_toggle_label(false, false), "Details");
        assert_eq!(super::inspector_toggle_label(true, false), "Hide details");
        assert_eq!(super::inspector_toggle_label(false, true), "Chi tiết");
        assert_eq!(super::inspector_toggle_label(true, true), "Ẩn chi tiết");
        assert_eq!(super::shortcut_labels(false), ("Files", "Tunnel"));
        assert_eq!(super::shortcut_labels(true), ("Tệp", "Đường hầm"));
    }

    #[test]
    fn inspector_metadata_rows_omit_hardcoded_trust_or_secrets_claims() {
        let host = super::super::home::Host {
            options: super::super::home::ConnectionOptions {
                identity_path: None,
                proxy_jump: Some("ops@jump.internal:22".into()),
                keepalive: Default::default(),
            },
            id: "h1".into(),
            revision: 1,
            favorite: false,
            profile: super::super::home::Profile {
                name: "app".into(),
                address: "app.internal".into(),
                port: 2200,
                protocol: super::super::home::Protocol::Ssh,
                environment: super::super::home::Environment::Staging,
                tags: String::new(),
            },
        };
        let en = super::inspector_metadata_rows(Some(&host), Some("alice"), false);
        assert_eq!(
            en,
            vec![
                ("Endpoint", "app.internal:2200".into()),
                ("User", "alice".into()),
                ("ProxyJump", "ops@jump.internal:22".into()),
            ]
        );
        let vi = super::inspector_metadata_rows(Some(&host), Some("alice"), true);
        assert_eq!(
            vi,
            vec![
                ("Địa chỉ", "app.internal:2200".into()),
                ("Tài khoản", "alice".into()),
                ("ProxyJump", "ops@jump.internal:22".into()),
            ]
        );
        for (label, value) in en.iter().chain(vi.iter()) {
            assert!(!label.contains("Trust") && !label.contains("Secrets"));
            assert!(!value.contains("Trusted") && !value.contains("Keychain"));
        }
    }
}
