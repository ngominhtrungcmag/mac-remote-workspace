//! An independently owned connection per RDP tab, movable between GPUI windows.
//! GPUI's macOS window grouping follows the OS tabbing preference, so it cannot
//! guarantee that a connection opens in the RDP window from the host inventory.
mod clipboard;
mod options;
use options::Options;
mod accounts;
mod drop_files;
mod gateway;
mod info;
mod preferences;
pub(crate) use preferences::open_settings;
mod quick;
mod screens;
mod tab_actions;
mod toolbar;
mod zoom;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};
use zeroize::Zeroize;

use gpui::{
    App, Bounds, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Global, Keystroke,
    Modifiers, MouseButton, ObjectFit, Pixels, Point, RenderImage, ScrollHandle, Size, Stateful,
    Subscription, Task, Window, WindowBounds, WindowHandle, WindowOptions, canvas, div, img,
    prelude::*, px, rgb, size,
};

use super::{
    components::{button, focus_ring, heading, text_tooltip},
    home::Input,
    rdp_session::{Credentials, Event, Input as RemoteInput, PRINT_OPTION, Session},
    terminal_ui::Tabs,
    theme::{self, t},
};

pub(super) fn open(host: String, port: u16, cx: &mut App) -> Result<(), &'static str> {
    // The handle doesn't own the window. After native close, updating it simply fails.
    if let Some(handle) = cx.try_global::<RdpWindow>().map(|entry| entry.0)
        && handle
            .update(cx, |tabs, window, cx| {
                tabs.open_tab(host.clone(), port, window, cx);
                window.activate_window();
            })
            .is_ok()
    {
        return Ok(());
    }

    let handle = new_window(cx, |tabs, window, cx| tabs.open_tab(host, port, window, cx))?;
    cx.set_global(RdpWindow(handle));
    Ok(())
}

fn new_window(
    cx: &mut App,
    initialize: impl FnOnce(&mut RdpTabs, &mut Window, &mut Context<RdpTabs>),
) -> Result<WindowHandle<RdpTabs>, &'static str> {
    let bounds = Bounds::centered(None, size(px(1120.), px(740.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(680.), px(520.))),
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx: &mut Context<RdpTabs>| {
                let mut tabs = RdpTabs {
                    quick: quick::Quick::new(cx),
                    sessions: Tabs::default(),
                    previews: Rc::default(),
                    preview_focus: cx.focus_handle().tab_stop(true),
                    scroll: ScrollHandle::new(),
                    detach_error: None,
                    confirming: false,
                };
                let root = cx.weak_entity();
                window.on_window_should_close(cx, move |window, cx| {
                    root.update(cx, |this, cx| {
                        if this
                            .sessions
                            .iter()
                            .any(|(_, d)| d.read(cx).preferences.writing())
                        {
                            return false;
                        }
                        if this
                            .sessions
                            .iter()
                            .any(|(_, pc)| pc.read(cx).stage == Stage::Live)
                        {
                            this.request_close(CloseTarget::Window, window, cx);
                            return false;
                        }
                        for (_, desktop) in this.sessions.iter() {
                            desktop.update(cx, |desktop, cx| desktop.shutdown(window, cx));
                        }
                        true
                    })
                    .unwrap_or(true)
                });
                initialize(&mut tabs, window, cx);
                tabs
            })
        },
    )
    .map_err(|_| t("Could not open the RDP window.", "Không thể mở cửa sổ RDP."))
}

struct RdpWindow(WindowHandle<RdpTabs>);
impl Global for RdpWindow {}

#[derive(Clone, Copy)]
enum CloseTab {
    Close,
    Disconnect,
}
#[derive(Clone, Copy)]
enum CloseTarget {
    Window,
    Tab(u64, CloseTab),
}
impl EventEmitter<CloseTab> for Desktop {}
struct ShowSessions;
impl EventEmitter<ShowSessions> for Desktop {}
struct TogglePreviews;
impl EventEmitter<TogglePreviews> for Desktop {}

struct RdpTabs {
    confirming: bool,
    quick: quick::Quick,
    sessions: Tabs<Entity<Desktop>>,
    previews: Rc<Cell<bool>>,
    preview_focus: FocusHandle,
    scroll: ScrollHandle,
    detach_error: Option<&'static str>,
}

#[derive(Default)]
struct ConnectionGeneration(u64);

impl ConnectionGeneration {
    fn advance(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(1);
        self.0
    }

    fn is_current(&self, generation: u64) -> bool {
        self.0 == generation
    }
}

#[derive(Debug, PartialEq, Eq)]
enum TabShortcut {
    New,
    Reopen,
    Cycle(bool),
    Compact,
    Close,
    Select(usize),
    Previews,
    Pin,
    Detach,
}

fn tab_shortcut(key: &Keystroke) -> Option<TabShortcut> {
    let mods = key.modifiers;
    if !mods.platform || mods.alt || mods.control || mods.function {
        return None;
    }
    match (mods.shift, key.key.as_str()) {
        (false, "t") => Some(TabShortcut::New),
        (true, "t") => Some(TabShortcut::Reopen),
        // GPUI folds Shift into punctuation on macOS.
        (true, "[") | (_, "{") => Some(TabShortcut::Cycle(true)),
        (true, "]") | (_, "}") => Some(TabShortcut::Cycle(false)),
        (true, "h") => Some(TabShortcut::Compact),
        (false, "w") => Some(TabShortcut::Close),
        (true, "p") => Some(TabShortcut::Previews),
        (true, "i") => Some(TabShortcut::Pin),
        (true, "d") => Some(TabShortcut::Detach),
        (false, key) if key.len() == 1 => key
            .parse()
            .ok()
            .filter(|n| (1..=9).contains(n))
            .map(TabShortcut::Select),
        _ => None,
    }
}

impl RdpTabs {
    fn open_tab(&mut self, host: String, port: u16, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.open = false;
        self.quick.compact = false;
        self.quick.forget(&host, port);
        let endpoint = super::rdp_launch::endpoint(&host, port).ok();
        // Keep one local route editor per endpoint, including while its save or
        // initial load is pending. A duplicate tab would hold stale settings.
        let existing = self.sessions.iter().find_map(|(id, view)| {
            let view = view.read(cx);
            (endpoint.as_ref() == Some(&view.endpoint)).then_some(id)
        });
        if let Some(id) = existing {
            self.select(id, window, cx);
            if let Some(pc) = self.sessions.get(id)
                && pc.read(cx).ready_to_reconnect()
            {
                pc.update(cx, |pc, cx| pc.load_preferences(window, cx));
            }
            return;
        }
        let previews = self.previews.clone();
        let desktop = cx.new(|cx| Desktop::new(host, port, previews, window, cx));
        self.leave_current(window, cx);
        self.attach(desktop.clone(), false, window, cx);
        desktop.update(cx, |desktop, cx| desktop.load_preferences(window, cx));
    }

    fn attach(
        &mut self,
        desktop: Entity<Desktop>,
        pinned: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = self.sessions.push(desktop.clone(), true);
        if pinned {
            self.sessions.toggle_pin(id);
        }
        let close = cx.subscribe_in(
            &desktop,
            window,
            move |this, _, action: &CloseTab, window, cx| {
                this.request_close(CloseTarget::Tab(id, *action), window, cx);
            },
        );
        let sessions =
            cx.subscribe_in(&desktop, window, |this, _, _: &ShowSessions, window, cx| {
                this.show_quick(window, cx);
            });
        let previews = cx.subscribe_in(
            &desktop,
            window,
            |this, _, _: &TogglePreviews, window, cx| {
                this.quick.compact = false;
                this.toggle_previews(window, cx);
            },
        );
        desktop.update(cx, |desktop, cx| {
            desktop.close_subscription = Some([close, sessions, previews]);
            desktop.bind_window(window, cx);
        });
        self.enter_current(window, cx);
    }

    fn leave_current(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(desktop) = self.sessions.current() {
            desktop.update(cx, |desktop, cx| desktop.deactivate(window, cx));
        }
    }

    fn scroll_to_current(&self) {
        if let Some(id) = self.sessions.selected()
            && let Some(index) = self.sessions.iter().position(|(tab, _)| tab == id)
        {
            self.scroll.scroll_to_item(index);
        }
    }

    fn enter_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.detach_error = None;
        self.scroll_to_current();
        if let Some(desktop) = self.sessions.current() {
            desktop.update(cx, |desktop, cx| {
                desktop.selected = true;
                desktop.focus_tab(window, cx);
                window.set_window_title(&format!("{} — Remote Workspace", desktop.endpoint));
            });
        }
        cx.notify();
    }

    fn select(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.quick.open = false;
        if self.sessions.get(id).is_none() {
            return;
        }
        if self.sessions.selected() != Some(id) {
            self.leave_current(window, cx);
            self.sessions.select(id);
        }
        // Clicking the current tab also returns focus from the tab strip to its desktop.
        self.enter_current(window, cx);
    }

    fn close(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseTarget::Tab(id, CloseTab::Close), window, cx);
    }

    fn close_snapshot(&self, target: CloseTarget, cx: &App) -> Vec<(u64, u64, bool)> {
        self.sessions
            .iter()
            .filter(|(id, _)| match target {
                CloseTarget::Window => true,
                CloseTarget::Tab(wanted, _) => *id == wanted,
            })
            .map(|(id, entity)| {
                let pc = entity.read(cx);
                (id, pc.generation.0, pc.stage == Stage::Live)
            })
            .collect()
    }

    fn request_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirming {
            return;
        }
        let snapshot = self.close_snapshot(target, cx);
        if !snapshot.iter().any(|(_, _, live)| *live) {
            self.finish_close(target, window, cx);
            return;
        }
        let detail = match target {
            CloseTarget::Tab(id, _) => self.sessions.get(id).map(|pc| pc.read(cx).endpoint.clone()),
            CloseTarget::Window => Some(
                t(
                    "All tabs in this window will close.",
                    "Tất cả thẻ trong cửa sổ này sẽ đóng.",
                )
                .to_owned(),
            ),
        };
        self.confirming = true;
        if let Some(pc) = self.sessions.current() {
            pc.update(cx, |pc, cx| pc.release(window, cx));
        }
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            t(
                "Disconnect from the remote desktop?",
                "Ngắt kết nối máy tính từ xa?",
            ),
            detail.as_deref(),
            &[
                gpui::PromptButton::cancel(t("Cancel", "Hủy")),
                gpui::PromptButton::ok(t("Disconnect", "Ngắt kết nối")),
            ],
            cx,
        );
        cx.spawn_in(window, async move |view, cx| {
            let confirmed = answer.await == Ok(1);
            let _ = view.update_in(cx, |this, window, cx| {
                this.confirming = false;
                if confirmed && this.close_snapshot(target, cx) == snapshot {
                    this.finish_close(target, window, cx);
                }
            });
        })
        .detach();
    }

    fn finish_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<Self>) {
        let CloseTarget::Tab(id, action) = target else {
            if self
                .sessions
                .iter()
                .any(|(_, pc)| pc.read(cx).preferences.writing())
            {
                return;
            }
            for (_, desktop) in self.sessions.iter() {
                desktop.update(cx, |desktop, cx| desktop.shutdown(window, cx));
            }
            window.remove_window();
            return;
        };
        if matches!(action, CloseTab::Disconnect) {
            if let Some(pc) = self.sessions.get(id)
                && pc.read(cx).stage == Stage::Live
            {
                pc.update(cx, |pc, cx| {
                    pc.stop(t("You disconnected.", "Bạn đã ngắt kết nối."), window, cx)
                });
            }
            return;
        }
        if self
            .sessions
            .get(id)
            .is_some_and(|desktop| desktop.read(cx).preferences.writing())
        {
            return;
        }
        let selected = self.sessions.selected() == Some(id);
        let Some(desktop) = self.sessions.close(id) else {
            return;
        };
        let pc = desktop.read(cx);
        if pc.preferences.can_connect() && pc.gateway.route().is_none() {
            self.quick.remember(pc.host.clone(), pc.port);
        }
        desktop.update(cx, |desktop, cx| desktop.shutdown(window, cx));
        if self.sessions.selected().is_none() {
            window.remove_window();
        } else if self.quick.open {
            window.focus(&self.quick.input.read(cx).focus);
            cx.notify();
        } else if selected {
            self.enter_current(window, cx);
        } else {
            if self
                .sessions
                .current()
                .is_some_and(|desktop| !desktop.read(cx).focus.contains_focused(window, cx))
            {
                window.focus(&self.preview_focus);
            }
            cx.notify();
        }
    }

    fn toggle_previews(&self, window: &mut Window, cx: &mut Context<Self>) {
        let visible = !self.previews.get();
        self.previews.set(visible);
        if let Some(desktop) = self.sessions.current() {
            desktop.update(cx, |desktop, cx| desktop.release(window, cx));
        }
        for (_, desktop) in self.sessions.iter() {
            desktop.update(cx, |desktop, _| desktop.refresh_preview(window));
        }
        if !visible
            && let Some(desktop) = self.sessions.current()
            && desktop.read(cx).floating_toolbar_active(window)
        {
            desktop.read(cx).focus_tab(window, cx);
        } else {
            window.focus(&self.preview_focus);
        }
        cx.notify();
    }
}

impl Render for RdpTabs {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let previews = self.previews.get();
        let floating = !self.quick.open
            && self
                .sessions
                .current()
                .is_some_and(|d| d.read(cx).floating_toolbar_active(window));
        let live = self
            .sessions
            .current()
            .is_some_and(|d| d.read(cx).stage == Stage::Live);
        let compact = self.quick.compact && live;
        let show_tab_strip = !compact
            && (!floating || previews)
            && (self.sessions.iter().count() > 1 || live || previews || self.quick.open);
        let owner = cx.entity_id();
        let strip = div()
            .id("rdp-tab-strip")
            .flex()
            .flex_1()
            .min_w_0()
            .gap_1()
            .overflow_x_scroll()
            .track_scroll(&self.scroll)
            .children(self.sessions.iter().map(|(id, desktop)| {
                let desktop = desktop.read(cx);
                let selected = self.sessions.selected() == Some(id);
                let pinned = self.sessions.is_pinned(id);
                let drag = tab_actions::TabDrag::new(owner, id, pinned, desktop.endpoint.clone());
                let (status, color) = desktop.stage.indicator();
                let endpoint = desktop.endpoint.clone();
                let ring = focus_ring();
                let close_ring = ring.clone();
                div()
                    .id(("rdp-tab-slot", id))
                    .drag_over::<tab_actions::TabDrag>(move |style, source, _, _| {
                        if source.accepted_by(owner, id, pinned) {
                            style
                                .border_color(rgb(theme::accent()))
                                .bg(rgb(theme::selected()))
                        } else {
                            style
                        }
                    })
                    .on_drop(
                        cx.listener(move |this, source: &tab_actions::TabDrag, window, cx| {
                            this.drop_tab(source, id, window, cx)
                        }),
                    )
                    .w(px(176.))
                    .flex_shrink_0()
                    .flex()
                    .items_start()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if selected {
                        theme::accent()
                    } else {
                        theme::border()
                    }))
                    .bg(rgb(if selected {
                        theme::selected()
                    } else {
                        theme::surface()
                    }))
                    .child(
                        div()
                            .id(("rdp-tab-select", id))
                            .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                            .tab_index(0)
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .gap_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .focus(move |style| style.shadow(ring.clone()))
                            .tooltip(move |_, cx| {
                                text_tooltip(
                                    format!(
                                        "{endpoint} · {status} · {}",
                                        t("Drag to reorder", "Kéo để sắp xếp")
                                    ),
                                    cx,
                                )
                            })
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.select(id, window, cx)),
                            )
                            .child(div().truncate().child(desktop.endpoint.clone()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(11.))
                                    .text_color(rgb(theme::muted()))
                                    .child(div().size(px(6.)).rounded_full().bg(rgb(color)))
                                    .when(pinned, |row| row.child(t("Pinned ·", "Đã ghim ·")))
                                    .child(div().min_w_0().truncate().child(status)),
                            )
                            .when(previews, |tab| tab.child(desktop.preview())),
                    )
                    .child(
                        div()
                            .id(("rdp-tab-close", id))
                            .tab_index(0)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(24.))
                            .m_1()
                            .rounded_md()
                            .hover(|style| style.bg(rgb(theme::border())))
                            .focus(move |style| style.shadow(close_ring.clone()))
                            .tooltip(|_, cx| text_tooltip(t("Close tab", "Đóng tab"), cx))
                            .on_click(
                                cx.listener(move |this, _, window, cx| this.close(id, window, cx)),
                            )
                            .child("×"),
                    )
            }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_size(px(13.))
            .on_action(|_: &super::NextControl, window, _| window.focus_next())
            .on_action(|_: &super::PreviousControl, window, _| window.focus_prev())
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if this.quick.open
                    && !this.quick.input.read(cx).has_marked_text()
                    && event.keystroke.modifiers == Modifiers::default()
                    && (event.keystroke.key == "escape"
                        || (event.keystroke.key == "enter"
                            && this.quick.input.read(cx).focus.is_focused(window)))
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    if !event.is_held {
                        if event.keystroke.key == "escape" {
                            this.dismiss_quick(window, cx);
                        } else {
                            this.submit_quick(window, cx);
                        }
                    }
                    return;
                }
                if !this.quick.open
                    && let Some(action) = zoom::shortcut(&event.keystroke)
                    && let Some(desktop) = this.sessions.current()
                    && desktop.read(cx).zoom_ready(window)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    desktop.update(cx, |this, cx| {
                        this.release_keys(window, cx);
                        this.apply_zoom(action, window, cx);
                    });
                    return;
                }
                if let Some(shortcut) = tab_shortcut(&event.keystroke) {
                    cx.stop_propagation();
                    window.prevent_default();
                    if event.is_held {
                        return;
                    }
                    // Capture bypasses Desktop::key, even for actions that keep focus.
                    if let Some(desktop) = this.sessions.current() {
                        desktop.update(cx, |desktop, cx| desktop.release_keys(window, cx));
                    }
                    match shortcut {
                        TabShortcut::New => this.show_quick(window, cx),
                        TabShortcut::Pin => this.pin_current(window, cx),
                        TabShortcut::Detach => this.detach_current(window, cx),
                        TabShortcut::Reopen => this.reopen(window, cx),
                        TabShortcut::Cycle(back) => {
                            if let Some(id) = this.sessions.cycle(back) {
                                this.select(id, window, cx);
                            }
                        }
                        TabShortcut::Compact => {
                            if !this.quick.open
                                && let Some(desktop) = this.sessions.current()
                                && desktop.read(cx).floating_toolbar_active(window)
                            {
                                desktop.update(cx, |this, cx| {
                                    if this.toolbar.has_focus(window, cx) {
                                        this.dismiss_toolbar(window, cx);
                                    } else {
                                        this.focus_toolbar(window, cx);
                                    }
                                });
                            } else {
                                this.toggle_compact(window, cx);
                            }
                        }
                        TabShortcut::Close => {
                            if this.quick.open {
                                this.dismiss_quick(window, cx);
                                return;
                            }
                            if let Some(id) = this.sessions.selected() {
                                this.close(id, window, cx);
                            }
                        }
                        TabShortcut::Select(number) => {
                            if let Some(id) = this.sessions.nth(number) {
                                this.select(id, window, cx);
                            }
                        }
                        TabShortcut::Previews => {
                            this.quick.compact = false;
                            this.toggle_previews(window, cx);
                        }
                    }
                }
            }))
            // The fullscreen toolbar offers session switching. Preview mode still
            // draws the strip so snapshots remain available on demand.
            .when(show_tab_strip, |root| {
                root.child(
                    div()
                        .flex()
                        .flex_shrink_0()
                        .items_start()
                        .gap_2()
                        .px_2()
                        .py_1()
                        .bg(rgb(theme::tab_surface()))
                        .border_b_1()
                        .border_color(rgb(theme::border()))
                        .child(strip)
                        .when(!self.quick.open, |row| row.children(self.tab_actions(cx)))
                        .when(
                            !self.quick.open
                                && !floating
                                && self
                                    .sessions
                                    .current()
                                    .is_some_and(|view| view.read(cx).stage == Stage::Live),
                            |row| {
                                row.child(
                                    button("rdp-hide-tabs", t("Hide tabs", "Ẩn tab"), false)
                                        .tooltip(|_, cx| {
                                            text_tooltip(t("Hide tabs · ⌘⇧H", "Ẩn tab · ⌘⇧H"), cx)
                                        })
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.toggle_compact(window, cx)
                                        })),
                                )
                            },
                        )
                        .child(
                            button("rdp-new-tab", "＋", self.quick.open)
                                .tooltip(|_, cx| {
                                    text_tooltip(t("New connection · ⌘T", "Kết nối mới · ⌘T"), cx)
                                })
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.show_quick(window, cx)),
                                ),
                        )
                        .child(
                            button("rdp-previews", t("Previews", "Xem trước"), previews)
                                .track_focus(&self.preview_focus)
                                .tooltip(move |_, cx| {
                                    let label = if previews {
                                        t("Hide live previews", "Ẩn bản xem trước trực tiếp")
                                    } else {
                                        t("Show live previews", "Hiện bản xem trước trực tiếp")
                                    };
                                    text_tooltip(format!("{label} · ⌘⇧P"), cx)
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.toggle_previews(window, cx)
                                })),
                        ),
                )
            })
            .when_some(self.detach_error, |root, message| {
                root.child(
                    div()
                        .px_2()
                        .text_color(rgb(theme::status_danger()))
                        .child(message),
                )
            })
            .when(self.quick.open, |root| root.child(self.quick_row(cx)))
            .when(compact && !floating, |root| {
                root.child(
                    button(
                        "rdp-restore-bar",
                        t("Show tabs · ⌘⇧H", "Hiện tab · ⌘⇧H"),
                        false,
                    )
                    .py_0()
                    .min_h(px(20.))
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_compact(window, cx))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .when(!self.quick.open, |body| {
                        body.children(self.sessions.current().cloned())
                    })
                    .when(self.quick.open, |body| body.child(self.quick_choices(cx))),
            )
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Stage {
    PreferencesLoading,
    PreferencesBlocked,
    Connecting,
    GatewaySetup,
    GatewayConnecting,
    GatewayVerify,
    GatewayLogin,
    GatewaySigningIn,
    Verify,
    Login,
    SigningIn,
    Live,
    Stopped(&'static str),
}

impl Stage {
    fn indicator(self) -> (&'static str, u32) {
        match self {
            Self::PreferencesLoading => (
                t("Loading PC settings…", "Đang tải cài đặt của PC…"),
                theme::accent(),
            ),
            Self::PreferencesBlocked => (
                t("PC settings unavailable", "Không thể đọc cài đặt của PC"),
                theme::status_danger(),
            ),
            Self::Connecting => (t("Connecting…", "Đang kết nối…"), theme::accent()),
            Self::Verify => (t("Verify server", "Xác minh máy chủ"), theme::accent()),
            Self::Login => (t("Sign in", "Đăng nhập"), theme::accent()),
            Self::SigningIn => (t("Signing in…", "Đang đăng nhập…"), theme::accent()),
            Self::Live => (t("Connected", "Đã kết nối"), theme::status_success()),
            stage @ (Self::GatewaySetup
            | Self::GatewayConnecting
            | Self::GatewayLogin
            | Self::GatewayVerify
            | Self::GatewaySigningIn) => {
                (stage.gateway_status().unwrap_or_default(), theme::accent())
            }
            Self::Stopped(_) => (t("Disconnected", "Đã ngắt kết nối"), theme::status_danger()),
        }
    }
}

const RESOLUTIONS: [(&str, (u16, u16)); 4] = [
    ("rdp-1280", (1280, 800)),
    ("rdp-1600", (1600, 900)),
    ("rdp-1920", (1920, 1080)),
    ("rdp-2560", (2560, 1440)),
];

type Resolution = (u16, u16);
const RESIZE_DELAY: Duration = Duration::from_millis(250);
const PREVIEW_INTERVAL: Duration = Duration::from_millis(125);

#[derive(Default)]
struct FitResolution {
    supported: bool,
    enabled: bool,
    retina: bool,
    measured: Rc<Cell<Option<Resolution>>>,
    requested: Option<Resolution>,
    task: Option<Task<()>>,
}

impl FitResolution {
    fn cancel_pending(&mut self) {
        self.measured.set(None);
        self.task = None;
    }

    fn target(&self, settled: Resolution, frame: Size<gpui::DevicePixels>) -> Option<Resolution> {
        let (width, height) = settled;
        if self.measured.get() != Some(settled) {
            return None;
        }
        // After a resize request, frames may still have the previous size.
        let unchanged = match self.requested {
            Some(requested) => requested == (width, height),
            None => frame.width.0 == i32::from(width) && frame.height.0 == i32::from(height),
        };
        (!unchanged).then_some((width, height))
    }
}

fn surface_resolution(area: Size<Pixels>, retina_scale: Option<f32>) -> Option<Resolution> {
    let width = f64::from(f32::from(area.width));
    let height = f64::from(f32::from(area.height));
    if !width.is_finite() || !height.is_finite() || width <= 0. || height <= 0. {
        return None;
    }
    let (width, height) = if let Some(scale) = retina_scale {
        // Use one multiplier for both dimensions. Some extreme aspect ratios cannot fit
        // the transport's minimum and maximum dimensions at the same time.
        let min_scale = (640. / width).max(480. / height);
        let max_scale = (2560. / width).min(1600. / height);
        if !scale.is_finite() || scale <= 0. || min_scale > max_scale {
            return None;
        }
        let scale = f64::from(scale).clamp(min_scale, max_scale);
        (width * scale, height * scale)
    } else {
        (width, height)
    };
    Some((
        (width.clamp(640., 2560.) as u16) & !1,
        height.clamp(480., 1600.) as u16,
    ))
}

fn frame_label(width: Pixels, frame: Option<gpui::Size<gpui::DevicePixels>>) -> Option<String> {
    let size = frame?;
    (width >= px(840.)).then(|| format!("{} × {}", size.width.0, size.height.0))
}

// GPUI takes BGRA. Copy whole pixels from the live buffer without transcoding,
// retaining aspect ratio and never allocating more than 128 × 72 pixels.
fn thumbnail(frame: &RenderImage) -> Option<RenderImage> {
    let source = frame.as_bytes(0)?;
    let size = frame.size(0);
    let (width, height) = (size.width.0 as u32, size.height.0 as u32);
    if !(1..=2560).contains(&width) || !(1..=1600).contains(&height) {
        return None;
    }
    let (mut out_w, mut out_h) = (width, height);
    if width > 128 || height > 72 {
        if width * 72 >= height * 128 {
            out_w = 128;
            out_h = (height * out_w / width).max(1);
        } else {
            out_h = 72;
            out_w = (width * out_h / height).max(1);
        }
    }
    let mut pixels = Vec::with_capacity((out_w * out_h * 4) as usize);
    for y in 0..out_h {
        let sy = (2 * y + 1) * height / (2 * out_h);
        for x in 0..out_w {
            let sx = (2 * x + 1) * width / (2 * out_w);
            let offset = ((sy * width + sx) * 4) as usize;
            pixels.extend_from_slice(&source[offset..offset + 4]);
        }
    }
    let image = image::RgbaImage::from_raw(out_w, out_h, pixels)?;
    Some(RenderImage::new([image::Frame::new(image)]))
}

struct Desktop {
    screens: screens::Screens,
    drops: drop_files::Drops,
    options: Options,
    options_focus: FocusHandle,
    preferences: preferences::Editor,
    host: String,
    port: u16,
    endpoint: String,
    selected: bool,
    focus: FocusHandle,
    toolbar: toolbar::FullscreenToolbar,
    session: Option<Session>,
    reader: Option<Task<()>>,
    owner: Rc<Cell<gpui::AnyWindowHandle>>,
    close_subscription: Option<[Subscription; 3]>,
    generation: ConnectionGeneration,
    focus_subscriptions: Option<[Subscription; 4]>,
    stage: Stage,
    info: info::ConnectionInfo,
    gateway: gateway::Gateway,
    fingerprint: Option<String>,
    username: Entity<Input>,
    domain: Entity<Input>,
    password: Entity<Input>,
    accounts: accounts::LoginAccounts,
    resolution: (u16, u16),
    fit: FitResolution,
    invalid: bool,
    frame: Option<Arc<RenderImage>>,
    previews: Rc<Cell<bool>>,
    preview_frame: Option<Arc<RenderImage>>,
    preview_task: Option<Task<()>>,
    bounds: Rc<Cell<Option<zoom::Surface>>>,
    zoom: zoom::Zoom,
    held: Vec<u16>,
    keyboard_menu: bool,
    view_only: bool,
    buttons: u16,
    pointer: (u16, u16),
    wheel: [f32; 2],
}

// RDP encodes signed 120-unit wheel steps in the low nine bits. AppKit's
// positive horizontal delta moves content right, i.e. scrolls the viewport left.
fn wheel_steps(remainder: &mut f32, delta: f32, axis: u16) -> (u16, u32) {
    let total = *remainder + delta;
    *remainder = total.fract();
    let ticks = (total as i32).clamp(-4, 4);
    (
        axis | if ticks > 0 { 0x78 } else { 0x188 },
        ticks.unsigned_abs(),
    )
}

fn allowed_input(view_only: bool, input: &RemoteInput) -> bool {
    !view_only
        || matches!(
            input,
            RemoteInput::Approve(_) | RemoteInput::Gateway(_) | RemoteInput::ReleasePrint
        )
}

fn key_belongs_to_session(scan: Option<u16>, held: &[u16], down: bool, repeat: bool) -> bool {
    (down && !repeat) || scan.is_some_and(|code| held.contains(&code))
}

fn command_press(down: bool, repeat: bool) -> bool {
    // Command shortcuts are complete taps. No outstanding scan belongs to a
    // subsequent repeat or key-up, which may arrive in another desktop.
    down && !repeat
}

fn windows_account<'a>(name: &'a str, domain: &'a str) -> Option<(&'a str, &'a str)> {
    let domain = domain.trim();
    let (user, domain) = match name.trim().split_once('\\') {
        Some((prefix, user))
            if !prefix.trim().is_empty()
                && (domain.is_empty() || prefix.trim().eq_ignore_ascii_case(domain)) =>
        {
            (user.trim(), prefix.trim())
        }
        Some(_) => return None,
        None => (name.trim(), domain),
    };
    if user.is_empty()
        || user.contains('\\')
        || domain.contains('\\')
        || (!domain.is_empty() && user.contains('@'))
        || [user, domain]
            .iter()
            .any(|v| v.len() > 128 || v.chars().any(char::is_control))
    {
        return None;
    }
    Some((user, domain))
}

fn check_certificate(previous: Option<&str>, presented: &str) -> bool {
    presented.len() == 95
        && presented
            .split(':')
            .all(|part| part.len() == 2 && part.bytes().all(|b| b.is_ascii_hexdigit()))
        && previous.is_none_or(|old| old.eq_ignore_ascii_case(presented))
}

impl Desktop {
    fn bind_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.owner.set(window.window_handle());
        let blur = cx.on_blur(&self.focus, window, |this, window, cx| {
            this.close_screen(cx);
            this.suspend_clipboard(window, cx);
            this.release(window, cx);
            cx.notify();
        });
        let focus_changed = cx.on_focus(&self.focus, window, |_, _, cx| cx.notify());
        let activation = cx.observe_window_activation(window, |this, window, cx| {
            if this.selected && !window.is_window_active() {
                this.conceal_password(cx);
                this.close_screen(cx);
                this.suspend_clipboard(window, cx);
                this.release(window, cx);
                this.blur_toolbar(window, cx);
            }
        });
        let toolbar_blur = cx.on_focus_out(&self.toolbar.focus, window, |this, _, window, cx| {
            this.schedule_toolbar_hide(window, cx);
        });
        self.focus_subscriptions = Some([blur, focus_changed, activation, toolbar_blur]);
    }

    fn new(
        host: String,
        port: u16,
        previews: Rc<Cell<bool>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let endpoint = super::rdp_launch::endpoint(&host, port).unwrap_or_else(|_| host.clone());
        let focus = cx.focus_handle();
        let toolbar = toolbar::FullscreenToolbar::new(cx);
        cx.on_release(|this, cx| this.clear_connection(cx, None))
            .detach();
        Self {
            host,
            port,
            endpoint,
            screens: Default::default(),
            options: Options::default(),
            options_focus: cx.focus_handle().tab_stop(true),
            drops: Default::default(),
            preferences: preferences::Editor::default(),
            accounts: accounts::LoginAccounts::default(),
            gateway: gateway::Gateway::new(cx),
            selected: false,
            focus,
            toolbar,
            session: None,
            reader: None,
            generation: ConnectionGeneration::default(),
            owner: Rc::new(Cell::new(window.window_handle())),
            close_subscription: None,
            focus_subscriptions: None,
            stage: Stage::PreferencesLoading,
            info: info::ConnectionInfo::new(cx),
            fingerprint: None,
            frame: None,
            previews,
            preview_frame: None,
            preview_task: None,
            bounds: Rc::default(),
            zoom: zoom::Zoom::default(),
            held: Vec::new(),
            keyboard_menu: false,
            view_only: false,
            buttons: 0,
            pointer: (0, 0),
            wheel: [0.; 2],
            resolution: RESOLUTIONS[0].1,
            fit: FitResolution::default(),
            username: cx
                .new(|cx| Input::new(t("Username", "Tên đăng nhập"), String::new(), 128, cx)),
            domain: cx.new(|cx| {
                Input::new(
                    t("Domain (optional)", "Miền (không bắt buộc)"),
                    String::new(),
                    128,
                    cx,
                )
            }),
            password: cx.new(|cx| {
                Input::new_secret(t("Password", "Mật khẩu"), String::new(), 1024, cx)
                    .with_password_toggle()
            }),
            invalid: false,
        }
    }

    fn focus_tab(&self, window: &mut Window, cx: &App) {
        if !self.selected {
            return;
        }
        let target = if self.stage == Stage::Login {
            if self.username.read(cx).value.is_empty() {
                &self.username.read(cx).focus
            } else {
                &self.password.read(cx).focus
            }
        } else {
            &self.focus
        };
        window.focus(target);
    }

    fn deactivate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.conceal_password(cx);
        self.options.deactivate();
        self.close_screen(cx);
        self.drops.cancel();
        self.selected = false;
        self.suspend_clipboard(window, cx);
        self.info.hide();
        self.release(window, cx);
        if self.options.microphone() {
            self.stop(
                t(
                    "Switched tabs. Microphone session ended.",
                    "Đã đổi thẻ và kết thúc phiên chia sẻ mic.",
                ),
                window,
                cx,
            );
        }
        self.toolbar.reset_reveal();
        self.fit.cancel_pending();
        self.bounds.set(None);
        if let Some(frame) = &self.frame {
            let _ = window.drop_image(frame.clone());
        }
    }

    fn refresh_preview(&mut self, window: &mut Window) {
        self.preview_task = None;
        if let Some(old) = self.preview_frame.take() {
            let _ = window.drop_image(old);
        }
        if self.previews.get() {
            self.preview_frame = self.frame.as_deref().and_then(thumbnail).map(Arc::new);
        }
    }

    fn schedule_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.preview_task.is_some() {
            return;
        }
        let generation = self.generation.0;
        self.preview_task = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(PREVIEW_INTERVAL).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.owner.get() == window.window_handle()
                    && this.generation.is_current(generation)
                    && this.stage == Stage::Live
                    && this.previews.get()
                {
                    this.refresh_preview(window);
                    cx.notify();
                }
            });
        }));
    }

    fn preview(&self) -> gpui::Div {
        let panel = div()
            .h(px(74.))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .rounded_md();
        if let Some(preview) = &self.preview_frame {
            panel.bg(rgb(0x090b10)).child(
                img(preview.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain),
            )
        } else {
            panel
                .bg(rgb(theme::bg()))
                .text_size(px(11.))
                .text_color(rgb(theme::muted()))
                .child(if self.stage == Stage::Live {
                    t("Waiting for picture", "Đang chờ hình ảnh")
                } else {
                    t("No live picture", "Chưa có hình ảnh trực tiếp")
                })
        }
    }

    fn ready_to_reconnect(&self) -> bool {
        matches!(self.stage, Stage::Stopped(_))
            && self.options.pending.is_none()
            && self.preferences.can_connect()
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.start_connection(false, window, cx);
    }

    fn start_connection(&mut self, mic_consent: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.options.begin_connection(mic_consent);
        let share = self
            .options
            .folder
            .clone()
            .map(crate::rdp_session::Share::Folder);
        self.start_with_share(share, window, cx);
    }

    fn start_with_share(
        &mut self,
        share: Option<crate::rdp_session::Share>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.preferences.can_connect() {
            return;
        }
        self.drops.begin(&share);
        self.info.clear();
        self.accounts.reset();
        self.options.pending = None;
        self.gateway.clear_credentials(cx);
        self.gateway.clear_draft(cx);
        let gateway = self.gateway.route();
        self.stage = if gateway.is_some() {
            Stage::GatewayConnecting
        } else {
            Stage::Connecting
        };
        self.fit = FitResolution::default();
        self.invalid = false;
        self.focus_tab(window, cx);
        let generation = self.generation.advance();
        let session = Session::start(
            self.host.clone(),
            self.port,
            self.options.flags,
            gateway,
            share,
            cx,
        );
        let events = session.events.clone();
        self.session = Some(session);
        // Resolve the window after each await. A move never cancels or duplicates recv().
        let owner = self.owner.clone();
        self.reader = Some(cx.spawn(async move |view, cx| {
            loop {
                let event = events.recv().await.unwrap_or(Event::Disconnected);
                if !matches!(
                    owner
                        .get()
                        .update(cx, |_, window, cx| view.update(cx, |this, cx| {
                            if !this.generation.is_current(generation) || this.session.is_none() {
                                return false;
                            }
                            this.event(event, window, cx);
                            this.session.is_some()
                        })),
                    Ok(Ok(true))
                ) {
                    break;
                }
                smol::future::yield_now().await;
            }
        }));
        cx.notify();
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::GatewayTrust { hash, known } => {
                self.gateway_certificate(hash, known, window, cx);
            }
            Event::Trust {
                mode,
                hash,
                known,
                resolution,
            } if self.stage.accepts_target_certificate()
                && check_certificate(self.fingerprint.as_deref(), &hash) =>
            {
                if self.preferences.take_display_defaults() {
                    let (resolution, mode) = self.preferences.initial_display(resolution, mode);
                    if let Some(size) = resolution {
                        self.resolution = size;
                    }
                    (self.fit.enabled, self.fit.retina) = mode;
                } else {
                    (self.fit.enabled, self.fit.retina) = mode;
                }
                self.fingerprint = Some(hash);
                if self.options.can_retry() && self.options.attempt > 0 {
                    if known && let Some(account) = self.options.account.clone() {
                        self.info.signing_in(&account.username, &account.domain);
                        self.stage = Stage::SigningIn;
                        self.send(RemoteInput::Approve(account), window, cx);
                        cx.notify();
                        return;
                    }
                    self.options.clear_retry();
                }
                self.accounts.verified(known);
                if known {
                    self.stage = Stage::Login;
                    self.check_saved_account(cx);
                    if self.focus.contains_focused(window, cx) {
                        self.focus_tab(window, cx);
                    }
                } else {
                    self.stage = Stage::Verify;
                }
            }
            Event::Connected if self.stage == Stage::SigningIn => {
                self.options.attempt = 0;
                self.stage = Stage::Live;
                self.remember_mode();
                self.info.connected();
                self.save_connected_account(cx);
                if self.focus.contains_focused(window, cx) {
                    self.focus_tab(window, cx);
                }
            }
            Event::ResizeSupported if self.stage == Stage::Live => self.fit.supported = true,
            Event::Frame(frame) if self.stage == Stage::Live => {
                self.info.receive_frame();
                self.update_screen(&frame, window, cx);
                if let Some(old) = self.frame.replace(frame) {
                    let _ = window.drop_image(old);
                }
                if self.previews.get() {
                    self.schedule_preview(window, cx);
                }
                if !self.selected {
                    // Keep the latest frame for instant switching; repaint only on preview ticks.
                    return;
                }
            }
            Event::DualSupported if self.stage == Stage::Live => self.options.dual = true,
            Event::Print(job)
                if self.stage == Stage::Live
                    && self.options.flags & PRINT_OPTION != 0
                    && self.options.print_job.is_none() =>
            {
                self.info.observed_print_event();
                self.options.print_job = Some(job);
            }
            event @ (Event::Clipboard(_)
            | Event::ClipboardImage(_)
            | Event::ClipboardChanged(_))
                if self.stage == Stage::Live =>
            {
                if self.options.flags & 1 != 0 && matches!(&event, Event::ClipboardChanged(_)) {
                    self.info.observed_clipboard_change();
                }
                self.clipboard_event(event, window, cx)
            }
            Event::Error(message) => return self.handle_failure(message, window, cx),
            Event::Disconnected => {
                return self.stop(
                    t("The remote connection closed.", "Kết nối từ xa đã đóng."),
                    window,
                    cx,
                );
            }
            Event::Trust { .. } => {
                return self.stop(
                    t(
                        "Invalid or changed certificate fingerprint. Connection blocked.",
                        "Dấu vân tay chứng chỉ không hợp lệ hoặc đã thay đổi. Đã chặn kết nối.",
                    ),
                    window,
                    cx,
                );
            }
            _ => {
                return self.stop(
                    t(
                        "Unexpected RDP handshake.",
                        "Trình tự kết nối RDP không hợp lệ.",
                    ),
                    window,
                    cx,
                );
            }
        }
        cx.notify();
    }

    fn conceal_password(&self, cx: &mut App) {
        self.password.update(cx, |field, cx| {
            field.conceal();
            cx.notify();
        });
    }

    fn take_password(&self, cx: &mut App) -> String {
        self.password.update(cx, |field, cx| {
            let value = std::mem::take(&mut field.value);
            field.prefill(String::new());
            cx.notify();
            value
        })
    }

    fn resolution_picker(&self, cx: &mut Context<Self>) -> gpui::Div {
        let mut choices = div().flex().gap_1().w_full().child(
            button(
                "login-fit",
                t("Fit to window", "Vừa cửa sổ"),
                self.fit.enabled,
            )
            .flex_1()
            .px_1()
            .py_1()
            .text_size(px(12.))
            .whitespace_nowrap()
            .on_click(cx.listener(|this, _, _, cx| {
                if this.selected && this.stage == Stage::Login {
                    this.fit.enabled = true;
                    cx.notify();
                }
            })),
        );
        for (id, (width, height)) in RESOLUTIONS {
            let selected = !self.fit.enabled && self.resolution == (width, height);
            choices = choices.child(
                button(id, format!("{width} × {height}"), selected)
                    .text_size(px(12.))
                    .whitespace_nowrap()
                    .flex_1()
                    .px_1()
                    .py_1()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.selected && this.stage == Stage::Login {
                            this.resolution = (width, height);
                            this.fit.enabled = false;
                            cx.notify();
                        }
                    })),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .text_size(px(13.))
            .child(t(
                "Remote desktop resolution",
                "Độ phân giải màn hình từ xa",
            ))
            .child(choices)
    }

    fn login(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected || self.stage != Stage::Login || self.accounts.busy() {
            return;
        }
        let (username, domain, password) = {
            if [&self.username, &self.password, &self.domain]
                .iter()
                .any(|field| field.read(cx).has_marked_text())
            {
                return;
            }
            let account =
                windows_account(&self.username.read(cx).value, &self.domain.read(cx).value);
            match account {
                Some((username, domain)) if !self.password.read(cx).value.is_empty() => (
                    username.to_owned(),
                    domain.to_owned(),
                    self.take_password(cx),
                ),
                _ => {
                    self.invalid = true;
                    window.focus(if account.is_none() {
                        &self.username.read(cx).focus
                    } else {
                        &self.password.read(cx).focus
                    });
                    cx.notify();
                    return;
                }
            }
        };
        self.capture_account(&username, &domain, &password);
        self.submit_login(username, domain, password, window, cx);
    }

    fn submit_login(
        &mut self,
        username: String,
        domain: String,
        password: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.info.signing_in(&username, &domain);
        self.options.dismiss_popover();
        self.stage = Stage::SigningIn;
        window.focus(&self.focus);
        let login = Credentials {
            domain,
            username,
            password,
            width: self.resolution.0,
            height: self.resolution.1,
        };
        if self.options.can_retry() && self.gateway.route().is_none() {
            self.options.account = Some(login.clone());
        }
        self.send(RemoteInput::Approve(login), window, cx);
        cx.notify();
    }

    fn stop(&mut self, message: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let should_focus = self.selected && self.focus.contains_focused(window, cx);
        self.clear_connection(cx, Some(window));
        self.stage = Stage::Stopped(message);
        if should_focus {
            self.focus_tab(window, cx);
        }
        cx.notify();
    }

    fn shutdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.selected = false;
        self.close_subscription = None;
        self.focus_subscriptions = None;
        self.release(window, cx);
        self.clear_connection(cx, Some(window));
    }

    fn clear_connection(&mut self, cx: &mut App, mut window: Option<&mut Window>) {
        self.screens.reset(cx);
        self.drops = Default::default();
        self.info.clear();
        self.options.reset();
        self.accounts.reset();
        self.generation.advance();
        self.reader = None;
        self.session = None;
        self.preview_task = None;
        self.fit = FitResolution::default();
        self.take_password(cx).zeroize();
        self.gateway.clear_credentials(cx);
        self.gateway.clear_draft(cx);
        self.held.clear();
        self.keyboard_menu = false;
        self.toolbar.reset_reveal();
        self.buttons = 0;
        self.wheel = [0.; 2];
        self.bounds.set(None);
        self.zoom = zoom::Zoom::default();
        for image in [self.frame.take(), self.preview_frame.take()]
            .into_iter()
            .flatten()
        {
            cx.drop_image(image, window.as_deref_mut());
        }
    }

    fn send(&mut self, input: RemoteInput, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !allowed_input(self.view_only, &input) {
            return false;
        }
        let Some(session) = &self.session else {
            return false;
        };
        if session.send(input) {
            return true;
        }
        self.stop(
            t(
                "Input stalled. Disconnected to prevent stuck keys.",
                "Đã ngắt kết nối để tránh kẹt phím do nghẽn dữ liệu.",
            ),
            window,
            cx,
        );
        false
    }

    fn scan(&mut self, scan: u16, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.stage != Stage::Live {
            return;
        }
        let held = self.held.iter().position(|&key| key == scan);
        if down {
            if held.is_none() {
                self.held.push(scan);
            }
        } else if let Some(index) = held {
            self.held.remove(index);
        } else {
            return;
        }
        let flags = (scan & 0x100) | if down { 0 } else { 0x8000 };
        self.send(
            RemoteInput::Key {
                flags,
                code: scan & 0xff,
            },
            window,
            cx,
        );
    }

    fn modifiers(&mut self, mods: Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        // macOS may swallow key-up events while Command is down.
        if mods.platform {
            self.release_keys(window, cx);
            return;
        }
        for (code, down) in [(0x1d, mods.control), (0x2a, mods.shift), (0x38, mods.alt)] {
            if down != self.held.contains(&code) {
                self.scan(code, down, window, cx);
            }
        }
    }

    fn input_ready(&self, window: &Window) -> bool {
        self.selected
            && self.owner.get() == window.window_handle()
            && !self.view_only
            && self.stage == Stage::Live
            && self.frame.is_some()
            && window.is_window_active()
    }

    fn chord(&mut self, codes: &[u16], window: &mut Window, cx: &mut Context<Self>) {
        if !self.input_ready(window) || !self.focus.is_focused(window) {
            return;
        }
        self.release_keys(window, cx);
        for &code in codes {
            self.scan(code, true, window, cx);
        }
        self.release_keys(window, cx);
    }

    fn key(
        &mut self,
        key: &Keystroke,
        down: bool,
        repeat: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.input_ready(window)
            || !self.focus.is_focused(window)
            || self.keyboard_menu
            || self.options.popover
        {
            return;
        }
        if key.modifiers.platform {
            if let Some(codes) = command_chord(&key.key, key.modifiers) {
                cx.stop_propagation();
                window.prevent_default();
                if command_press(down, repeat) {
                    self.chord(codes, window, cx);
                }
            } else if command_press(down, repeat) {
                self.release_keys(window, cx);
            }
            return;
        }
        cx.stop_propagation();
        window.prevent_default();
        let scan = scan_code(&key.key);
        // A held key from another tab must not synthesize modifiers here on repeat or release.
        if !key_belongs_to_session(scan, &self.held, down, repeat) {
            return;
        }
        // Only a new press can introduce modifiers. Releases and repeats can
        // carry stale flags, especially after changing focus.
        if down && !repeat {
            self.modifiers(key.modifiers, window, cx);
        }
        if let Some(scan) = scan {
            self.scan(scan, down, window, cx);
        } else if down
            && !key.modifiers.control
            && !key.modifiers.alt
            && let Some(text) = key
                .key_char
                .as_deref()
                .filter(|s| s.chars().count() == 1 && !s.chars().any(char::is_control))
        {
            for unit in text.encode_utf16() {
                for flags in [0, 0x8000] {
                    if !self.send(RemoteInput::Unicode { flags, unit }, window, cx) {
                        return;
                    }
                }
            }
        }
    }

    fn release_keys(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        while self.stage == Stage::Live
            && let Some(&code) = self.held.last()
        {
            self.scan(code, false, window, cx);
        }
    }

    fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zoom.end_drag();
        if self.keyboard_menu {
            self.keyboard_menu = false;
            cx.notify();
        }
        self.release_keys(window, cx);
        self.release_pointer(window, cx);
    }

    fn release_pointer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for flag in [0x1000, 0x2000, 0x4000] {
            self.mouse_up(flag, window, cx);
        }
        self.wheel = [0.; 2];
    }

    fn mouse_up(&mut self, flag: u16, window: &mut Window, cx: &mut Context<Self>) {
        if self.buttons & flag != 0 {
            self.buttons &= !flag;
            let (x, y) = self.pointer;
            self.send(RemoteInput::Mouse { flags: flag, x, y }, window, cx);
        }
    }

    fn position(&self, point: Point<Pixels>, window: &Window) -> Option<(u16, u16)> {
        if !self.input_ready(window)
            || self.keyboard_menu
            || self.options.popover
            || self.zoom.panning
            || (self.floating_toolbar_active(window) && self.toolbar.blocks_pointer(point))
        {
            return None;
        }
        let size = self.frame.as_ref()?.size(0);
        let surface = self.bounds.get()?;
        // Ignore input until the new frame size is painted after a remote resize.
        if surface.frame != self.screens.visible_size(size) {
            return None;
        }
        surface.position(point)
    }

    fn follows_surface(&self) -> bool {
        self.selected
            && self.stage == Stage::Live
            && self.fit.supported
            && self.fit.enabled
            && !self.view_only
    }

    fn debounce_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fit.task = None;
        if !self.measures_surface(window) {
            return;
        }
        let Some(settled) = self.fit.measured.get() else {
            return;
        };
        self.fit.task = Some(cx.spawn_in(window, async move |view, cx| {
            cx.background_executor().timer(RESIZE_DELAY).await;
            let _ = view.update_in(cx, |this, window, cx| {
                if this.owner.get() != window.window_handle() {
                    return;
                }
                this.fit.task = None;
                if this.measures_surface(window)
                    && let Some(frame) = &this.frame
                    && let Some((width, height)) = this.fit.target(settled, frame.size(0))
                    && this.send(RemoteInput::Resize { width, height }, window, cx)
                {
                    this.fit.requested = Some((width, height));
                }
            });
        }));
    }

    fn measures_surface(&self, window: &Window) -> bool {
        self.follows_surface() && (!self.info.is_visible() || self.floating_toolbar_active(window))
    }

    fn surface(
        &self,
        frame: Arc<RenderImage>,
        measure_surface: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let split = self.screens.is_open();
        let bounds = self.bounds.clone();
        let view = cx.weak_entity();
        let generation = self.generation.0;
        let pan_view = view.clone();
        let zoom = self.zoom.clone();
        let panning = self.zoom.panning;
        let frame_size = self.screens.visible_size(frame.size(0));
        // Opening the local inspector changes the viewport, not the requested Windows display.
        let measure = measure_surface.then(|| self.fit.measured.clone());
        let retina = self.fit.retina;
        let resize_view = view.clone();
        let mut surface = div()
            .size_full()
            .overflow_hidden()
            .when(panning, |surface| {
                surface.cursor(gpui::CursorStyle::OpenHand)
            })
            .bg(rgb(0x090b10))
            .child(
                canvas(
                    move |area, window, cx| {
                        if let Some(measure) = measure {
                            // GPUI redraws on backing-scale changes, including display moves.
                            let retina_scale = retina.then(|| window.scale_factor());
                            let resolution = surface_resolution(area.size, retina_scale);
                            if measure.replace(resolution) != resolution {
                                window.defer(cx, move |window, cx| {
                                    let _ = resize_view.update(cx, |this, cx| {
                                        if Rc::ptr_eq(&measure, &this.fit.measured)
                                            && this.fit.measured.get() == resolution
                                        {
                                            this.debounce_resize(window, cx);
                                        }
                                    });
                                });
                            }
                        }
                        zoom.picture(area, frame_size)
                    },
                    move |area, rect, window, cx| {
                        if area.size.width <= px(0.) || area.size.height <= px(0.) {
                            bounds.set(None);
                            return;
                        }
                        bounds.set(Some(zoom::Surface::new(
                            area,
                            area.intersect(&window.content_mask().bounds),
                            frame_size,
                            rect,
                            window.scale_factor(),
                        )));
                        if panning {
                            zoom::capture_pan_motion(pan_view, window);
                        }
                        let mut texture = rect;
                        if split {
                            texture.size.width = rect.size.width * 2.;
                        }
                        if window
                            .with_content_mask(Some(gpui::ContentMask { bounds: rect }), |window| {
                                window.paint_image(texture, Default::default(), frame, 0, false)
                            })
                            .is_err()
                        {
                            bounds.set(None);
                            window.defer(cx, move |window, cx| {
                                let _ = view.update(cx, |this, cx| {
                                    if this.selected
                                        && this.owner.get() == window.window_handle()
                                        && this.stage == Stage::Live
                                        && this.generation.is_current(generation)
                                    {
                                        this.stop(
                                            t(
                                                "Cannot display the remote desktop.",
                                                "Không thể hiển thị màn hình từ xa.",
                                            ),
                                            window,
                                            cx,
                                        );
                                    }
                                });
                            });
                        }
                    },
                )
                .size_full(),
            )
            .on_mouse_move(
                cx.listener(|this, event: &gpui::MouseMoveEvent, window, cx| {
                    if !cx.has_active_drag()
                        && this.focus.is_focused(window)
                        && let Some((x, y)) = this.position(event.position, window)
                        && this.pointer != (x, y)
                    {
                        this.pointer = (x, y);
                        this.send(
                            RemoteInput::Mouse {
                                flags: 0x0800,
                                x,
                                y,
                            },
                            window,
                            cx,
                        );
                    }
                }),
            )
            .on_scroll_wheel(
                cx.listener(|this, event: &gpui::ScrollWheelEvent, window, cx| {
                    if !this.local_scroll(event, window, cx)
                        && this.focus.is_focused(window)
                        && let Some((x, y)) = this.position(event.position, window)
                    {
                        let delta = event.delta.pixel_delta(px(32.));
                        for (flags, count) in [
                            wheel_steps(&mut this.wheel[0], delta.y / px(32.), 0x200),
                            wheel_steps(&mut this.wheel[1], -delta.x / px(32.), 0x400),
                        ] {
                            for _ in 0..count {
                                if !this.send(RemoteInput::Mouse { flags, x, y }, window, cx) {
                                    return;
                                }
                            }
                        }
                    }
                }),
            );
        for (button, flag) in [
            (MouseButton::Left, 0x1000),
            (MouseButton::Right, 0x2000),
            (MouseButton::Middle, 0x4000),
        ] {
            let up = move |this: &mut Self,
                           event: &gpui::MouseUpEvent,
                           window: &mut Window,
                           cx: &mut Context<Self>| {
                if this.owner.get() != window.window_handle() {
                    return;
                }
                if event.button == MouseButton::Left {
                    this.zoom.end_drag();
                }
                if this.buttons & flag != 0
                    && let Some(position) = this.position(event.position, window)
                {
                    this.pointer = position;
                }
                this.mouse_up(flag, window, cx);
            };
            surface = surface
                .on_mouse_down(
                    button,
                    cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                        if event.first_mouse && this.floating_toolbar_active(window) {
                            return;
                        }
                        if !this.pan_down(event, window, cx)
                            && let Some((x, y)) = this.position(event.position, window)
                        {
                            window.focus(&this.focus);
                            this.modifiers(event.modifiers, window, cx);
                            this.pointer = (x, y);
                            if this.send(
                                RemoteInput::Mouse {
                                    flags: flag | 0x8000,
                                    x,
                                    y,
                                },
                                window,
                                cx,
                            ) {
                                this.buttons |= flag;
                            }
                        }
                    }),
                )
                .on_mouse_up(button, cx.listener(up))
                .on_mouse_up_out(button, cx.listener(up));
        }
        surface
    }
}

// Only scan codes cross the session boundary, including for clipboard commands.
fn command_chord(key: &str, mods: Modifiers) -> Option<&'static [u16]> {
    if !mods.platform || mods.control || mods.alt || mods.function {
        return None;
    }
    Some(match (mods.shift, key) {
        (false, "c") => &[0x1d, 0x2e],
        (false, "x") => &[0x1d, 0x2d],
        (false, "v") => &[0x1d, 0x2f],
        (false, "a") => &[0x1d, 0x1e],
        (false, "z") => &[0x1d, 0x2c],
        (true, "z") => &[0x1d, 0x2a, 0x2c],
        (false, "f") => &[0x1d, 0x21],
        (false, "s") => &[0x1d, 0x1f],
        (false, "b") => &[0x1d, 0x30],
        (false, "i") => &[0x1d, 0x17],
        (false, "u") => &[0x1d, 0x16],
        (false, "o") => &[0x1d, 0x18],
        (false, "n") => &[0x1d, 0x31],
        (false, "p") => &[0x1d, 0x19],
        (false, "r") => &[0x1d, 0x13],
        (false, "l") => &[0x1d, 0x26],
        (true, "s") => &[0x1d, 0x2a, 0x1f],
        (true, "v") => &[0x1d, 0x2a, 0x2f],
        // Line boundaries (Home/End) and document boundaries (Ctrl+Home/End).
        (false, "left") => &[0x147],
        (false, "right") => &[0x14f],
        (false, "up") => &[0x1d, 0x147],
        (false, "down") => &[0x1d, 0x14f],
        (true, "left") => &[0x2a, 0x147],
        (true, "right") => &[0x2a, 0x14f],
        (true, "up") => &[0x1d, 0x2a, 0x147],
        (true, "down") => &[0x1d, 0x2a, 0x14f],
        (false, "[") => &[0x38, 0x14b],
        (false, "]") => &[0x38, 0x14d],
        _ => return None,
    })
}

const WINDOWS_KEYS: &[(&str, &str, &str, &[u16])] = &[
    ("Win", "Windows key", "Phím Windows", &[0x15b]),
    (
        "Win + D",
        "Show desktop",
        "Hiện màn hình nền",
        &[0x15b, 0x20],
    ),
    (
        "Win + E",
        "File Explorer",
        "Trình quản lý tệp",
        &[0x15b, 0x12],
    ),
    ("Win + R", "Run", "Mở hộp thoại Run", &[0x15b, 0x13]),
    ("Win + L", "Lock Windows", "Khóa Windows", &[0x15b, 0x26]),
    (
        "Win + Shift + S",
        "Screen snip",
        "Chụp vùng màn hình",
        &[0x15b, 0x2a, 0x1f],
    ),
    (
        "Ctrl + Shift + Esc",
        "Task Manager",
        "Trình quản lý tác vụ",
        &[0x1d, 0x2a, 0x01],
    ),
    (
        "Win + Tab",
        "Task View",
        "Chế độ xem tác vụ",
        &[0x15b, 0x0f],
    ),
    ("Alt + Tab", "Switch apps", "Chuyển ứng dụng", &[0x38, 0x0f]),
    (
        "Alt + F4",
        "Close active window",
        "Đóng cửa sổ đang dùng",
        &[0x38, 0x3e],
    ),
    (
        "Win + ←",
        "Snap left",
        "Ghim cửa sổ bên trái",
        &[0x15b, 0x14b],
    ),
    (
        "Win + →",
        "Snap right",
        "Ghim cửa sổ bên phải",
        &[0x15b, 0x14d],
    ),
    (
        "Win + ↑",
        "Maximize window",
        "Phóng to cửa sổ",
        &[0x15b, 0x148],
    ),
    (
        "Win + ↓",
        "Restore or minimize window",
        "Khôi phục hoặc thu nhỏ cửa sổ",
        &[0x15b, 0x150],
    ),
    (
        "Ctrl + Alt + Del",
        "Security options",
        "Tùy chọn bảo mật",
        &[0x1d, 0x38, 0x153],
    ),
];

const FUNCTION_KEYS: [(&str, [u16; 1]); 12] = [
    ("F1", [0x3b]),
    ("F2", [0x3c]),
    ("F3", [0x3d]),
    ("F4", [0x3e]),
    ("F5", [0x3f]),
    ("F6", [0x40]),
    ("F7", [0x41]),
    ("F8", [0x42]),
    ("F9", [0x43]),
    ("F10", [0x44]),
    ("F11", [0x57]),
    ("F12", [0x58]),
];

fn keyboard_menu_click(event: &ClickEvent) -> bool {
    // Ignore synthesized key-up clicks and a click that only activates the macOS window.
    matches!(event, ClickEvent::Mouse(click) if !click.down.first_mouse) && event.standard_click()
}

impl Desktop {
    fn keyboard_menu_key(
        label: &'static str,
        codes: &'static [u16],
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .id(label)
            .flex()
            .items_center()
            .cursor_pointer()
            .rounded_md()
            .hover(|s| s.bg(rgb(theme::selected())))
            .on_click(cx.listener(move |this, event, window, cx| {
                cx.stop_propagation();
                if keyboard_menu_click(event)
                    && this.keyboard_menu
                    && this.input_ready(window)
                    && this.focus.is_focused(window)
                {
                    this.keyboard_menu = false;
                    this.chord(codes, window, cx);
                    this.schedule_toolbar_hide(window, cx);
                    cx.notify();
                }
            }))
    }

    fn keyboard_overlay(&self, floating: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let section = |label| {
            div()
                .px_2()
                .py_1()
                .text_color(rgb(theme::muted()))
                .child(label)
        };
        let mut function_keys = div().flex().flex_wrap().gap_1().px_2();
        for (label, codes) in &FUNCTION_KEYS {
            function_keys = function_keys.child(
                Self::keyboard_menu_key(label, codes, cx)
                    .w(px(32.))
                    .h(px(32.))
                    .justify_center()
                    .bg(rgb(theme::surface()))
                    .child(*label),
            );
        }
        let mut keys = div()
            .flex()
            .flex_col()
            .flex_shrink_0()
            .p_1()
            .child(section(t("Function keys", "Phím chức năng")))
            .child(function_keys)
            .child(
                section(t("Windows shortcuts", "Phím tắt Windows"))
                    .mt_2()
                    .border_t_1()
                    .border_color(rgb(theme::border())),
            );
        for &(label, en, vi, codes) in WINDOWS_KEYS {
            keys = keys.child(
                Self::keyboard_menu_key(label, codes, cx)
                    .justify_between()
                    .gap_2()
                    .px_2()
                    .py_2()
                    .child(div().min_w_0().child(t(en, vi)))
                    .child(
                        div()
                            .flex_shrink_0()
                            .whitespace_nowrap()
                            .text_color(rgb(theme::muted()))
                            .child(label),
                    ),
            );
        }
        div()
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            .flex()
            .flex_col()
            .items_end()
            .when(floating, |overlay| {
                overlay
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgba(0x00000055))
            })
            .px_4()
            .py_1()
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                    if this.selected {
                        this.release(window, cx);
                        window.focus(&this.focus);
                        this.schedule_toolbar_hide(window, cx);
                    }
                }),
            )
            .child(
                div()
                    .id("rdp-keyboard-menu")
                    .flex()
                    .flex_col()
                    .w(px(460.))
                    .max_w_full()
                    .max_h_full()
                    .when(floating, |menu| menu.max_h(gpui::relative(0.8)))
                    .min_h_0()
                    .overflow_y_scroll()
                    .rounded_md()
                    .shadow_md()
                    .bg(rgb(theme::surface_elevated()))
                    .border_1()
                    .border_color(rgb(theme::border()))
                    .text_size(px(13.))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| {
                        window.prevent_default();
                        cx.stop_propagation();
                    })
                    .child(keys),
            )
    }
}

fn map_point(
    bounds: Bounds<Pixels>,
    point: Point<Pixels>,
    width: i32,
    height: i32,
) -> Option<(u16, u16)> {
    let x = (point.x - bounds.origin.x) / bounds.size.width;
    let y = (point.y - bounds.origin.y) / bounds.size.height;
    if !(0.0..1.0).contains(&x)
        || !(0.0..1.0).contains(&y)
        || !(1..=65536).contains(&width)
        || !(1..=65536).contains(&height)
    {
        return None;
    }
    Some(((x * width as f32) as u16, (y * height as f32) as u16))
}

// Set 1 scan codes. Bit 8 denotes an E0 prefix and becomes KBDFLAGS_EXTENDED.
fn scan_code(key: &str) -> Option<u16> {
    for (start, row) in [
        (2, "1234567890-="),
        (16, "qwertyuiop[]"),
        (30, "asdfghjkl;'`"),
        (43, "\\zxcvbnm,./"),
    ] {
        if key.len() == 1
            && let Some(offset) = row.find(key)
        {
            return Some(start + offset as u16);
        }
    }
    Some(match key {
        "escape" => 1,
        "backspace" => 14,
        "tab" => 15,
        "enter" | "return" => 28,
        "space" | " " => 57,
        "home" => 0x147,
        "up" => 0x148,
        "pageup" => 0x149,
        "left" => 0x14b,
        "right" => 0x14d,
        "end" => 0x14f,
        "down" => 0x150,
        "pagedown" => 0x151,
        "insert" => 0x152,
        "delete" => 0x153,
        "f11" => 87,
        "f12" => 88,
        _ => {
            58 + key
                .strip_prefix('f')?
                .parse::<u16>()
                .ok()
                .filter(|n| (1..=10).contains(n))?
        }
    })
}

impl Desktop {
    fn keyboard_button(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        button(
            "rdp-keyboard",
            t("Keyboard ▾", "Bàn phím ▾"),
            self.keyboard_menu,
        )
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .on_click(cx.listener(|this, _, window, cx| {
            if !this.selected {
                return;
            }
            let open = !this.keyboard_menu;
            this.options.dismiss_popover();
            window.focus(&this.focus);
            this.release(window, cx);
            this.keyboard_menu = open && this.input_ready(window);
            this.schedule_toolbar_hide(window, cx);
            cx.notify();
        }))
    }

    fn toolbar_space(&self, width: Pixels) -> Pixels {
        let mut available = width;
        if self.options.microphone() {
            available -= px(180.);
        }
        if self.options.print_job.is_some() {
            available -= px(160.);
        }
        available
    }

    fn toolbar_row(
        &self,
        window: &Window,
        fullscreen: bool,
        floating: bool,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> Div {
        let live = self.stage == Stage::Live;
        let stopped = matches!(self.stage, Stage::Stopped(_));
        let space = self.toolbar_space(width);
        let bar = div()
            .flex()
            .flex_wrap()
            .whitespace_nowrap()
            .flex_shrink_0()
            .min_h(px(40.))
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .bg(rgb(theme::surface()))
            .border_b_1()
            .border_color(rgb(theme::border()))
            .child(
                div()
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .bg(rgb(theme::selected()))
                    .text_size(px(11.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(theme::accent()))
                    .child("RDP"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(self.endpoint.clone()),
            )
            .when(self.options.microphone(), |bar| {
                bar.child(
                    div()
                        .text_color(rgb(theme::status_danger()))
                        .child(t("Mic sharing requested", "Đã yêu cầu chia sẻ mic")),
                )
            })
            .when(self.options.print_job.is_some(), |bar| {
                bar.child(t("PDF · Session options", "PDF · Tùy chọn phiên"))
            })
            .when(live && self.view_only, |bar| {
                bar.child(t("View only", "Chỉ xem"))
            })
            .when(floating && space >= px(1080.), |bar| {
                self.fullscreen_controls(bar, cx)
            })
            .when(self.capabilities_available(), |bar| {
                bar.child(self.connection_info_button(cx))
            })
            .when(
                live && self.frame.is_some() && !floating && space >= px(1050.),
                |bar| bar.child(self.zoom_controls(cx)),
            )
            .when(
                live && self.frame.is_some() && !self.view_only && space >= px(780.),
                |bar| bar.child(self.keyboard_button(cx)),
            )
            .when(!live && space >= px(740.), |bar| {
                bar.children(self.gateway_button(cx))
            })
            .when(live || fullscreen, |bar| {
                bar.child(
                    button(
                        "rdp-fullscreen",
                        if fullscreen {
                            t("Exit full screen", "Thoát toàn màn hình")
                        } else {
                            t("Full screen", "Toàn màn hình")
                        },
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.selected {
                            return;
                        }
                        if this.stage == Stage::Live {
                            this.release(window, cx);
                        }
                        window.toggle_fullscreen();
                        if this.stage == Stage::Live {
                            window.focus(&this.focus);
                        }
                    })),
                )
            })
            .when(
                (live || self.stage == Stage::Login) && !self.view_only,
                |bar| {
                    bar.child(
                        button("rdp-share-files", t("Share files…", "Chia sẻ tệp…"), false)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.choose_files(window, cx)),
                            ),
                    )
                },
            )
            .when(
                live || self.stage.can_configure_gateway() || self.options.microphone(),
                |bar| {
                    bar.child(
                        button(
                            "rdp-options",
                            t("Session options ▾", "Tùy chọn phiên ▾"),
                            self.options.popover,
                        )
                        .track_focus(&self.options_focus)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.release(window, cx);
                            if this.options.popover {
                                this.options.dismiss_popover();
                            } else {
                                this.options.popover = true;
                            }
                            window.focus(&this.options_focus);
                            cx.notify();
                        })),
                    )
                },
            )
            .child(
                button(
                    "rdp-close",
                    if live {
                        t("Disconnect", "Ngắt kết nối")
                    } else if stopped {
                        t("Close", "Đóng")
                    } else {
                        t("Cancel", "Hủy")
                    },
                    false,
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    if !this.selected {
                        return;
                    }
                    if this.stage == Stage::Live {
                        cx.emit(CloseTab::Disconnect);
                    } else {
                        cx.emit(CloseTab::Close);
                    }
                })),
            );
        if !self.options.popover {
            return bar;
        }
        let menu = self.session_menu(window, floating, width, cx);
        bar.relative().child(
            div().absolute().right_4().top_full().child(
                gpui::deferred(
                    gpui::anchored()
                        .anchor(gpui::Corner::TopRight)
                        .offset(gpui::point(px(0.), px(4.)))
                        .snap_to_window_with_margin(px(8.))
                        .child(menu),
                )
                .with_priority(3),
            ),
        )
    }

    fn session_menu(
        &self,
        window: &Window,
        floating: bool,
        width: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let live = self.stage == Stage::Live;
        let received = frame_label(width, self.frame.as_ref().map(|frame| frame.size(0)));
        let space = self.toolbar_space(width);
        let bar = div()
            .flex()
            .flex_col()
            .gap_1()
            .when(space < px(740.), |bar| {
                bar.children(self.gateway_button(cx))
            })
            .when(live, |bar| {
                bar.child(
                    button(
                        "rdp-saved-preferences",
                        t("PC settings…", "Cài đặt PC…"),
                        false,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        if !this.selected || this.stage != Stage::Live {
                            return;
                        }
                        this.options.dismiss_popover();
                        this.release(window, cx);
                        if let Err(error) = open_settings(this.host.clone(), this.port, cx) {
                            // GPUI presents the dialog independently; no response is needed.
                            drop(window.prompt(
                                gpui::PromptLevel::Warning,
                                error,
                                None,
                                &[t("OK", "Đóng")],
                                cx,
                            ));
                        }
                        cx.notify();
                    })),
                )
            })
            .when(floating && space < px(1080.), |bar| {
                self.fullscreen_controls(bar, cx)
            })
            .when_some(received, |bar, size| {
                bar.child(div().text_sm().text_color(rgb(theme::muted())).child(size))
            })
            .when(live && self.frame.is_some(), |bar| {
                bar.child(
                    button("rdp-view-only", t("View only", "Chỉ xem"), self.view_only)
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !this.selected {
                                return;
                            }
                            this.release(window, cx);
                            this.close_screen(cx);
                            this.suspend_clipboard(window, cx);
                            this.view_only = !this.view_only;
                            this.options.dismiss_popover();
                            this.fit.cancel_pending();
                            window.focus(&this.focus);
                            cx.notify();
                        })),
                )
            })
            .when(live && self.fit.supported, |bar| {
                let label = t("Fit resolution", "Khớp độ phân giải");
                let control = button("rdp-fit-resolution", label, self.fit.enabled)
                    .whitespace_nowrap()
                    .gap_1()
                    .child(
                        div()
                            .w(px(12.))
                            .child(if self.fit.enabled { "✓" } else { "" }),
                    );
                let control = if self.view_only {
                    control
                        .tab_stop(false)
                        .cursor_default()
                        .opacity(0.55)
                        .tooltip(|_, cx| {
                            text_tooltip(
                                t(
                                    "Fit resolution is paused in View only.",
                                    "Tạm dừng chỉnh độ phân giải ở chế độ Chỉ xem.",
                                ),
                                cx,
                            )
                        })
                } else {
                    control
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.selected
                                && this.stage == Stage::Live
                                && this.fit.supported
                                && !this.view_only
                            {
                                this.close_screen(cx);
                                this.screens.reset(cx);
                                this.fit.enabled = !this.fit.enabled;
                                this.fit.cancel_pending();
                                this.remember_mode();
                                cx.notify();
                            }
                        }))
                };
                bar.child(control)
            })
            .when(live && self.fit.supported && self.fit.enabled, |bar| {
                let control = button("rdp-retina", t("Retina", "Retina"), self.fit.retina)
                    .whitespace_nowrap();
                let description = if self.view_only {
                    t(
                        "Retina is paused in View only.",
                        "Tạm dừng Retina ở chế độ Chỉ xem.",
                    )
                } else {
                    t(
                        "Fit the remote desktop in display pixels for sharper text.",
                        "Khớp màn hình từ xa theo điểm ảnh vật lý để chữ sắc nét hơn.",
                    )
                };
                let control = control.tooltip(move |_, cx| text_tooltip(description, cx));
                let control = if self.view_only {
                    control.tab_stop(false).cursor_default().opacity(0.55)
                } else {
                    control
                        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.follows_surface() {
                                this.fit.retina = !this.fit.retina;
                                this.fit.cancel_pending();
                                this.remember_mode();
                                cx.notify();
                            }
                        }))
                };
                bar.child(control)
            })
            .when(
                live && self.frame.is_some() && !self.view_only && space < px(780.),
                |bar| bar.child(self.keyboard_button(cx)),
            );
        let content = self.drop_options(bar, live, window, cx).when(
            live && self.frame.is_some() && (floating || space < px(1050.)),
            |bar| bar.child(self.zoom_controls(cx)),
        );
        div()
            .id("session-popover")
            .occlude()
            .w(px(332.))
            .max_h(window.viewport_size().height - px(140.))
            .overflow_y_scroll()
            .bg(rgb(theme::surface()))
            .border_1()
            .border_color(rgb(theme::border()))
            .rounded_lg()
            .shadow_md()
            .p_2()
            .whitespace_normal()
            .child(content)
    }
}

impl Render for Desktop {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, _) = self.stage.indicator();
        let live = self.stage == Stage::Live;
        let floating = self.floating_toolbar_active(window);
        self.sync_toolbar_mode(floating, window, cx);
        let width = window.viewport_size().width;
        let bar_width = if floating {
            toolbar::floating_width(width)
        } else {
            width
        };
        let row = (!floating
            || self.toolbar.visible()
            || self.options.popover
            || self.options.microphone()
            || self.options.print_job.is_some())
        .then(|| self.toolbar_row(window, window.is_fullscreen(), floating, bar_width, cx));
        let (inline_bar, overlay) = if floating {
            (
                None,
                Some(self.floating_toolbar(row, bar_width, window, cx)),
            )
        } else {
            (row, None)
        };
        let panel = self.connection_info(window, cx);
        let mut body = div()
            .on_drop(cx.listener(Self::drop_files))
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .items_center()
            .justify_center();
        if let Some(frame) = self.frame.clone() {
            body = body.child(self.surface(frame, self.measures_surface(window), cx));
            if self.keyboard_menu && !floating {
                body = body.child(self.keyboard_overlay(false, cx));
            }
        } else {
            let card = div()
                .id("rdp-login-panel")
                .max_h_full()
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_4()
                .w(px(440.))
                .p_6()
                .rounded_xl()
                .bg(rgb(theme::surface()))
                .border_1()
                .border_color(rgb(theme::border()))
                .child(
                    div()
                        .id("rdp-login-endpoint")
                        .truncate()
                        .text_size(px(11.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .tooltip({
                            let endpoint = self.endpoint.clone();
                            move |_, cx| text_tooltip(endpoint.clone(), cx)
                        })
                        .text_color(rgb(theme::muted()))
                        .child(format!("RDP · {}", self.endpoint)),
                );
            let header = |title: &'static str, subtitle: Option<&str>| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading(title))
                    .when_some(subtitle, |el, sub| {
                        el.child(
                            div()
                                .text_size(px(13.))
                                .text_color(rgb(theme::muted()))
                                .child(sub.to_owned()),
                        )
                    })
            };
            let card = match self.stage {
                Stage::PreferencesBlocked => self.blocked_preferences_card(card, cx),
                Stage::Verify => {
                    let hash = self.fingerprint.as_deref().unwrap_or_default();
                    let (first, second) = hash.split_at_checked(48).unwrap_or((hash, ""));
                    card.child(header(
                        t("Verify the server certificate", "Xác minh chứng chỉ máy chủ"),
                        Some(t(
                            "Compare this SHA-256 fingerprint with your administrator’s copy. Signing in saves the fingerprint and blocks future changes.",
                            "Đối chiếu dấu vân tay SHA-256 với quản trị viên. Khi đăng nhập, ứng dụng sẽ lưu dấu vân tay và chặn kết nối nếu chứng chỉ thay đổi.",
                        )),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .p_3()
                            .bg(rgb(theme::bg()))
                            .border_1()
                            .border_color(rgb(theme::border()))
                            .rounded_lg()
                            .font_family("Menlo")
                            .text_size(px(13.))
                            .child(first.to_owned())
                            .when(!second.is_empty(), |block| block.child(second.to_owned())),
                    )
                    .child(
                        div().flex().justify_end().child(
                            button(
                                "rdp-verify",
                                t("Fingerprint matches · Continue", "Dấu vân tay khớp · Tiếp tục"),
                                true,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.selected && this.stage == Stage::Verify {
                                    this.stage = Stage::Login;
                                    window.focus(&this.username.read(cx).focus);
                                    cx.notify();
                                }
                            })),
                        ),
                    )
                }
                Stage::Login => card
                    .child(header(
                        t("Sign in to Windows", "Đăng nhập Windows"),
                        Some(t(
                            "Enter your Windows account or DOMAIN\\username.",
                            "Nhập tài khoản Windows hoặc MIỀN\\tên đăng nhập.",
                        )),
                    ))
                    .when(!self.accounts.busy(), |card| card.child(self.account_fields()))
                    .child(self.account_controls(cx))
                    .when(!self.accounts.busy(), |card| {
                        card
                            .child(self.resolution_picker(cx))
                            .when(self.invalid, |el| {
                                el.child(
                                    div()
                                        .p_2p5()
                                        .rounded_md()
                                        .bg(rgb(theme::bg()))
                                        .border_1()
                                        .border_color(rgb(theme::status_danger()))
                                        .text_size(px(12.))
                                        .text_color(rgb(theme::status_danger()))
                                        .child(t(
                                            "Check your username and password. Specify the domain only once.",
                                            "Kiểm tra tài khoản và mật khẩu. Chỉ nhập miền ở một nơi.",
                                        )),
                                )
                            })
                            .child(
                                div().flex().justify_end().child(
                                    button("rdp-connect", t("Connect", "Kết nối"), true)
                                        .on_click(cx.listener(|this, _, window, cx| this.login(window, cx))),
                                ),
                            )
                    }),
                Stage::Stopped(reason) if self.options.pending.is_some() => card
                    .child(header(reason, None))
                    .child(
                        div().flex().justify_end().child(
                            button(
                                "rdp-cancel-retry",
                                t("Cancel retry", "Hủy kết nối lại"),
                                false,
                            )
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.stop(t("Retry cancelled.", "Đã hủy thử lại."), window, cx)
                            })),
                        ),
                    ),
                Stage::Stopped(reason) => card
                    .child(header(status, Some(reason)))
                    .child(
                        div().flex().justify_end().child(
                            button("rdp-retry", t("Reconnect", "Kết nối lại"), true).on_click(cx.listener(
                                |this, _, window, cx| {
                                    if this.ready_to_reconnect() {
                                        this.load_preferences(window, cx);
                                    }
                                },
                            )),
                        ),
                    ),
                Stage::Live => card.child(header(
                    t("Waiting for the desktop…", "Đang chờ màn hình từ xa…"),
                    Some(t(
                        "Preparing the remote display surface.",
                        "Đang chuẩn bị bề mặt hiển thị từ xa.",
                    )),
                )),
                Stage::GatewaySetup
                | Stage::GatewayConnecting
                | Stage::GatewayVerify
                | Stage::GatewayLogin
                | Stage::GatewaySigningIn => self.gateway_card(card, cx),
                _ => card
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().size(px(8.)).rounded_full().bg(rgb(theme::accent())))
                            .child(heading(status)),
                    )
                    .child(
                        div()
                            .pt_2()
                            .border_t_1()
                            .border_color(rgb(theme::border()))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                button("rdp-connecting-cancel", t("Cancel", "Hủy"), false)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if this.selected {
                                            cx.emit(CloseTab::Close);
                                        }
                                    })),
                            ),
                    ),
            };
            body = body.child(
                div()
                    .id("rdp-status-content")
                    .size_full()
                    .overflow_y_scroll()
                    .child(
                        div()
                            .min_h_full()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(card),
                    ),
            );
        }
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::bg()))
            .text_color(rgb(theme::text()))
            .text_size(px(14.))
            .track_focus(&self.focus)
            // Keep Surface focus during pan; allow toolbar traversal in passive View only.
            .when(
                live && (!self.view_only || self.zoom.panning) && self.focus.is_focused(window),
                |root| root.key_context("TerminalInput"),
            )
            .on_action(cx.listener(|this, _: &super::LeaveTerminal, window, cx| {
                if this.owner.get() != window.window_handle()
                    || !this.selected
                    || this.stage != Stage::Live
                {
                    return;
                }
                if !this.floating_toolbar_active(window) {
                    this.release(window, cx);
                    window.focus(&this.options_focus);
                } else if this.keyboard_menu {
                    this.release(window, cx);
                    this.schedule_toolbar_hide(window, cx);
                } else {
                    this.focus_toolbar(window, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                if !this.selected || this.owner.get() != window.window_handle() {
                    return;
                }
                let key = &event.keystroke;
                if this.options.popover && key.key == "escape" && !key.modifiers.modified() {
                    this.options.dismiss_popover();
                    window.focus(&this.options_focus);
                    cx.stop_propagation();
                    window.prevent_default();
                    cx.notify();
                } else if this.options.popover {
                    // Leave other keys to the open popover; do not forward them remotely.
                } else if this.info.is_visible()
                    && key.key == "escape"
                    && !key.modifiers.modified()
                    && !this.focus.is_focused(window)
                    && !this.gateway.composing(window, cx)
                    && ![&this.username, &this.domain, &this.password]
                        .iter()
                        .any(|field| field.read(cx).has_marked_text())
                {
                    this.close_connection_info(window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                } else if this.pan_key(key, window, cx) {
                    cx.stop_propagation();
                    window.prevent_default();
                } else if this.stage != Stage::Live
                    && key.key == "escape"
                    && !key.modifiers.modified()
                {
                    if this.gateway.composing(window, cx)
                        || [&this.username, &this.domain, &this.password]
                            .into_iter()
                            .any(|field| {
                                let input = field.read(cx);
                                input.focus.is_focused(window) && input.has_marked_text()
                            })
                    {
                        return;
                    }
                    if !event.is_held {
                        cx.emit(CloseTab::Close);
                    }
                    window.prevent_default();
                    cx.stop_propagation();
                } else if this.keyboard_menu && !key.modifiers.platform {
                    cx.stop_propagation();
                    window.prevent_default();
                    if key.key == "escape" && !event.is_held {
                        this.release(window, cx);
                        window.focus(&this.focus);
                        this.schedule_toolbar_hide(window, cx);
                    }
                } else if key.key == "escape"
                    && !key.modifiers.modified()
                    && this.floating_toolbar_active(window)
                    && this.toolbar.has_focus(window, cx)
                {
                    cx.stop_propagation();
                    window.prevent_default();
                    if !event.is_held {
                        this.dismiss_toolbar(window, cx);
                    }
                } else if key.key == "enter"
                    && !event.is_held
                    && !key.modifiers.modified()
                    && this.ready_to_reconnect()
                    && this.focus.is_focused(window)
                {
                    this.load_preferences(window, cx);
                    cx.stop_propagation();
                    window.prevent_default();
                } else if key.key == "enter" && !event.is_held && this.gateway_enter(window, cx) {
                    cx.stop_propagation();
                    window.prevent_default();
                } else if key.key == "enter"
                    && this.stage == Stage::Login
                    && [&this.username, &this.domain, &this.password]
                        .iter()
                        .any(|field| field.read(cx).focus.is_focused(window))
                {
                    this.login(window, cx);
                } else {
                    this.key(key, true, event.is_held, window, cx);
                }
            }))
            .on_key_up(cx.listener(|this, event: &gpui::KeyUpEvent, window, cx| {
                this.key(&event.keystroke, false, false, window, cx)
            }))
            .on_modifiers_changed(cx.listener(
                |this, event: &gpui::ModifiersChangedEvent, window, cx| {
                    if this.input_ready(window)
                        && this.focus.is_focused(window)
                        && !this.keyboard_menu
                        && !this.options.popover
                    {
                        this.modifiers(event.modifiers, window, cx);
                    }
                },
            ))
            .children(inline_bar)
            .children(panel)
            .children(self.drop_notice())
            .when(live, |root| {
                root.when(self.options.clipboard.auto, |root| {
                    root.child(
                        div()
                            .px_4()
                            .py_1()
                            .text_size(px(12.))
                            .bg(rgb(theme::surface()))
                            .text_color(rgb(theme::prod()))
                            .child(t("Automatic text sharing ↔", "Tự động chia sẻ văn bản ↔")),
                    )
                })
            })
            .when(live, |root| {
                root.when_some(self.account_notice(), |root, notice| {
                    root.child(notice.px_4().py_1().bg(rgb(theme::surface())))
                })
            })
            .child(body)
            .children(overlay)
            .when(self.options.popover, |root| {
                root.child(
                    div()
                        .id("dismiss-session-options")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .on_any_mouse_down(cx.listener(|this, _, window, cx| {
                            this.options.dismiss_popover();
                            window.focus(&this.options_focus);
                            cx.stop_propagation();
                            cx.notify();
                        })),
                )
            })
            .when(floating && self.keyboard_menu, |root| {
                root.child(self.keyboard_overlay(true, cx))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_a_background_rdp_tab_preserves_selection_and_stale_ids_are_ignored() {
        let mut tabs = Tabs::default();
        let a = tabs.push("same endpoint", true);
        let b = tabs.push("same endpoint", true);
        let c = tabs.push("third endpoint", false);
        assert_eq!(tabs.close(a), Some("same endpoint"));
        assert_eq!(tabs.selected(), Some(b));
        assert!(!tabs.select(a));
        assert_eq!(tabs.close(a), None);
        assert_eq!(tabs.close(b), Some("same endpoint"));
        assert_eq!(tabs.selected(), Some(c));
        assert_eq!(tabs.close(c), Some("third endpoint"));
        assert_eq!(tabs.selected(), None);
    }

    #[test]
    fn cancelling_and_retrying_retire_the_old_connection_generation() {
        let mut generation = ConnectionGeneration::default();
        let first = generation.advance();
        assert!(generation.is_current(first));
        generation.advance();
        assert!(!generation.is_current(first));
        let retry = generation.advance();
        assert!(!generation.is_current(first));
        assert!(generation.is_current(retry));
    }

    #[test]
    fn live_thumbnail_is_bounded_and_preserves_bgra_pixels() {
        for (source, expected) in [
            ((1920, 1080), (128, 72)),
            ((600, 1200), (36, 72)),
            ((2560, 1), (128, 1)),
            ((20, 10), (20, 10)),
        ] {
            let pixel = [1, 33, 155, 255];
            let image = image::RgbaImage::from_pixel(source.0, source.1, image::Rgba(pixel));
            let frame = RenderImage::new([image::Frame::new(image)]);
            let preview = thumbnail(&frame).unwrap();
            let size = preview.size(0);
            assert_eq!((size.width.0, size.height.0), expected);
            assert_eq!(
                preview.as_bytes(0).unwrap().len(),
                (expected.0 * expected.1 * 4) as usize
            );
            assert!(
                preview
                    .as_bytes(0)
                    .unwrap()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|bytes| *bytes == pixel)
            );
        }
        let empty = image::RgbaImage::new(0, 0);
        assert!(thumbnail(&RenderImage::new([image::Frame::new(empty)])).is_none());
    }

    #[test]
    fn shortcuts_do_not_take_plain_remote_keys_or_command_paste() {
        let key = |key| Keystroke::parse(key).unwrap();
        assert_eq!(tab_shortcut(&key("cmd-w")), Some(TabShortcut::Close));
        assert_eq!(tab_shortcut(&key("cmd-shift-i")), Some(TabShortcut::Pin));
        assert_eq!(tab_shortcut(&key("cmd-shift-d")), Some(TabShortcut::Detach));
        assert_eq!(tab_shortcut(&key("cmd-2")), Some(TabShortcut::Select(2)));
        assert_eq!(
            tab_shortcut(&key("cmd-shift-p")),
            Some(TabShortcut::Previews)
        );
        for untouched in [
            "w",
            "d",
            "i",
            "cmd-d",
            "ctrl-shift-i",
            "2",
            "p",
            "ctrl-w",
            "cmd-0",
            "cmd-v",
            "cmd-p",
            "cmd-shift-2",
        ] {
            assert_eq!(tab_shortcut(&key(untouched)), None, "{untouched}");
        }
    }

    #[test]
    fn repeats_and_key_ups_do_not_cross_a_tab_switch() {
        let scan = scan_code("a");
        let held_in_old_tab = [scan.unwrap()];
        assert!(key_belongs_to_session(scan, &held_in_old_tab, true, true));
        assert!(key_belongs_to_session(scan, &held_in_old_tab, false, false));
        assert!(!key_belongs_to_session(scan, &[], true, true));
        assert!(!key_belongs_to_session(scan, &[], false, false));
        assert!(key_belongs_to_session(scan, &[], true, false));
        assert!(key_belongs_to_session(None, &[], true, false));
        assert!(!key_belongs_to_session(None, &[], true, true));
    }

    #[test]
    fn wheel_steps_accumulate_independently_and_bound_fast_gestures() {
        let mut vertical = 0.;
        let mut horizontal = 0.;
        assert_eq!(wheel_steps(&mut vertical, 0.75, 0x200).1, 0);
        assert_eq!(wheel_steps(&mut horizontal, -1.5, 0x400), (0x588, 1));
        assert_eq!(wheel_steps(&mut vertical, 0.25, 0x200), (0x278, 1));
        assert_eq!(wheel_steps(&mut horizontal, 1.5, 0x400), (0x478, 1));
        assert_eq!(wheel_steps(&mut vertical, -18., 0x200), (0x388, 4));
    }

    #[test]
    fn view_only_blocks_every_remote_input_kind() {
        for input in [
            RemoteInput::Mouse {
                flags: 0x0800,
                x: 10,
                y: 10,
            },
            RemoteInput::Key { flags: 0, code: 30 },
            RemoteInput::Unicode { flags: 0, unit: 65 },
            RemoteInput::Fetch,
            RemoteInput::FetchImage,
            RemoteInput::WatchClipboard(1),
            RemoteInput::Publish(zeroize::Zeroizing::new("text".into())),
            RemoteInput::PublishImage(zeroize::Zeroizing::new(vec![0; 44])),
            RemoteInput::Resize {
                width: 1120,
                height: 700,
            },
        ] {
            assert!(!allowed_input(true, &input));
            assert!(allowed_input(false, &input));
        }
    }

    #[test]
    fn fit_resolution_uses_bounded_logical_pixels_and_even_widths() {
        let measure = |width, height| surface_resolution(size(px(width), px(height)), None);
        assert_eq!(measure(1121.8, 693.9), Some((1120, 693)));
        assert_eq!(measure(319., 241.), Some((640, 480)));
        assert_eq!(measure(3840., 2160.), Some((2560, 1600)));
        assert_eq!(measure(0., 720.), None);
        assert_eq!(measure(1120., f32::NAN), None);
    }

    #[test]
    fn retina_fit_uses_backing_scale_and_caps_dimensions_proportionally() {
        let measure =
            |width, height, scale| surface_resolution(size(px(width), px(height)), Some(scale));
        assert_eq!(measure(1120., 700., 1.), Some((1120, 700)));
        assert_eq!(measure(1120., 700., 1.5), Some((1680, 1050)));
        assert_eq!(measure(1120., 700., 2.), Some((2240, 1400)));
        assert_eq!(measure(1920., 1080., 2.), Some((2560, 1440)));
        assert_eq!(measure(1200., 1000., 2.), Some((1920, 1600)));
        assert_eq!(measure(321., 243., 2.), Some((642, 486)));
        assert_eq!(measure(300., 300., 2.), Some((640, 640)));
        assert_eq!(measure(1920., 200., 2.), None);
        assert_eq!(measure(1120., 700., f32::NAN), None);
        assert_eq!(measure(1120., 700., 0.), None);
    }

    #[test]
    fn fit_resolution_ignores_stale_measurements_and_duplicate_requests() {
        let mut fit = FitResolution::default();
        assert!(!fit.supported && !fit.enabled && !fit.retina);
        let first = (1000, 707);
        let latest = (1120, 693);
        let frame = |(width, height)| size(gpui::DevicePixels(width), gpui::DevicePixels(height));
        fit.measured.set(Some(latest));
        assert_eq!(fit.target(first, frame((1280, 800))), None);
        assert_eq!(fit.target(latest, frame((1120, 693))), None);
        assert_eq!(fit.target(latest, frame((1280, 800))), Some(latest));
        fit.requested = Some(latest);
        assert_eq!(fit.target(latest, frame((1280, 800))), None);

        // Reversing a resize must work even before the first request changes the frame.
        fit.measured.set(Some(first));
        assert_eq!(fit.target(first, frame((1000, 707))), Some(first));
        fit.cancel_pending();
        assert_eq!(fit.target(first, frame((1000, 707))), None);
    }

    #[test]
    fn retina_fit_retargets_when_the_backing_scale_changes_at_the_same_logical_size() {
        let fit = FitResolution::default();
        let area = size(px(1120.), px(700.));
        let original = surface_resolution(area, Some(1.)).unwrap();
        let updated = surface_resolution(area, Some(2.)).unwrap();
        let frame = size(gpui::DevicePixels(1120), gpui::DevicePixels(700));
        fit.measured.set(Some(updated));

        assert_eq!(fit.target(original, frame), None);
        assert_eq!(fit.target(updated, frame), Some((2240, 1400)));
    }

    #[test]
    fn windows_account_formats_do_not_mix_domains() {
        assert_eq!(windows_account("LAB\\mai", ""), Some(("mai", "LAB")));
        assert_eq!(windows_account(".\\local", ""), Some(("local", ".")));
        assert_eq!(windows_account(" mai ", " LAB "), Some(("mai", "LAB")));
        assert_eq!(
            windows_account("mai@example.test", ""),
            Some(("mai@example.test", ""))
        );
        for (user, domain) in [
            ("A\\u", "B"),
            ("u@a", "B"),
            ("\\u", ""),
            ("D\\", ""),
            ("A\\B\\u", ""),
            ("", "lab"),
        ] {
            assert_eq!(windows_account(user, domain), None);
        }
    }

    #[test]
    fn login_presets_start_with_the_default_desktop_size() {
        assert_eq!(
            RESOLUTIONS.map(|(_, size)| size),
            [(1280, 800), (1600, 900), (1920, 1080), (2560, 1440)]
        );
    }

    #[test]
    fn toolbar_reports_only_received_dimensions_when_space_permits() {
        let received = Some(size(gpui::DevicePixels(1366), gpui::DevicePixels(768)));
        assert_eq!(frame_label(px(1120.), None), None);
        assert_eq!(frame_label(px(680.), received), None);
        assert_eq!(
            frame_label(px(840.), received).as_deref(),
            Some("1366 × 768")
        );
    }

    #[test]
    fn retry_cannot_replace_the_original_certificate() {
        let original = ["aB"; 32].join(":");
        assert!(check_certificate(None, &original));
        assert!(check_certificate(
            Some(&original),
            &original.to_ascii_uppercase()
        ));
        assert!(!check_certificate(Some(&original), &["ac"; 32].join(":")));
        for bad in [
            String::new(),
            ["AA"; 31].join(":"),
            ["GG"; 32].join(":"),
            ["AA"; 32].join("-"),
        ] {
            assert!(!check_certificate(None, &bad));
        }
    }

    #[test]
    fn scaled_desktop_excludes_letterbox_and_far_edges() {
        let point = |x, y| gpui::point(px(x), px(y));
        let bounds = Bounds::new(point(20., 40.), size(px(800.), px(450.)));
        let map = |x, y| map_point(bounds, point(x, y), 1920, 1080);
        assert_eq!(map(20., 40.), Some((0, 0)));
        assert_eq!(map(420., 265.), Some((960, 540)));
        assert_eq!(map(819.9, 489.9), Some((1919, 1079)));
        assert_eq!(map(19., 40.), None);
        assert_eq!(map(20., 39.), None);
        assert_eq!(map(820., 40.), None);
        assert_eq!(map(20., 490.), None);
    }

    #[test]
    fn retina_pointer_uses_logical_image_bounds_and_received_resolution() {
        let point = |x, y| gpui::point(px(x), px(y));
        let area = Bounds::new(point(0., 40.), size(px(1200.), px(680.)));
        let remote = size(gpui::DevicePixels(2240), gpui::DevicePixels(1360));
        let drawn = ObjectFit::Contain.get_bounds(area, remote);
        let map = |x, y| map_point(drawn, point(x, y), remote.width.0, remote.height.0);
        assert_eq!(map(39.9, 40.), None);
        assert_eq!(map(40., 40.), Some((0, 0)));
        assert_eq!(map(600., 380.), Some((1120, 680)));
        assert_eq!(map(1159.9, 719.9), Some((2239, 1359)));
        assert_eq!(map(1160., 720.), None);
    }

    #[test]
    fn only_requested_command_shortcuts_become_remote_control_chords() {
        let cmd = Modifiers {
            platform: true,
            ..Default::default()
        };
        let shifted = Modifiers { shift: true, ..cmd };
        for key in [
            "c", "x", "v", "a", "z", "f", "s", "b", "i", "u", "o", "n", "p", "r", "l",
        ] {
            let expected = [0x1d, scan_code(key).unwrap()];
            assert_eq!(command_chord(key, cmd), Some(expected.as_slice()));
            for mods in [
                Modifiers::default(),
                Modifiers {
                    control: true,
                    ..cmd
                },
                Modifiers { alt: true, ..cmd },
                Modifiers {
                    function: true,
                    ..cmd
                },
            ] {
                assert_eq!(command_chord(key, mods), None);
            }
            if matches!(key, "z" | "s" | "v") {
                assert_eq!(
                    command_chord(key, shifted).unwrap(),
                    &[0x1d, 0x2a, scan_code(key).unwrap()]
                );
            } else {
                assert_eq!(command_chord(key, shifted), None);
            }
        }
        for key in ["w", "q", "tab", "space", "k", "1", ",", "d", "e"] {
            assert_eq!(command_chord(key, cmd), None);
            assert_eq!(command_chord(key, shifted), None);
        }
    }

    #[test]
    fn command_navigation_keeps_extended_codes_and_selection_order() {
        for (binding, expected) in [
            ("cmd-left", &[0x147][..]),
            ("cmd-right", &[0x14f]),
            ("cmd-up", &[0x1d, 0x147]),
            ("cmd-down", &[0x1d, 0x14f]),
            ("cmd-shift-left", &[0x2a, 0x147]),
            ("cmd-shift-right", &[0x2a, 0x14f]),
            ("cmd-shift-up", &[0x1d, 0x2a, 0x147]),
            ("cmd-shift-down", &[0x1d, 0x2a, 0x14f]),
            ("cmd-[", &[0x38, 0x14b]),
            ("cmd-]", &[0x38, 0x14d]),
        ] {
            let key = Keystroke::parse(binding).unwrap();
            assert_eq!(tab_shortcut(&key), None, "{binding}");
            assert!(zoom::shortcut(&key).is_none());
            assert_eq!(
                command_chord(&key.key, key.modifiers),
                Some(expected),
                "{binding}"
            );
        }
    }

    #[test]
    fn local_commands_never_generate_remote_chords() {
        for binding in [
            "cmd-{",
            "cmd-}",
            "cmd-shift-[",
            "cmd-shift-]",
            "cmd-shift-p",
            "cmd-shift-i",
            "cmd-shift-d",
            "cmd-shift-h",
            "cmd-t",
            "cmd-shift-t",
            "cmd-1",
            "cmd-w",
            "cmd-=",
            "cmd-0",
        ] {
            let key = Keystroke::parse(binding).unwrap();
            assert!(
                tab_shortcut(&key).is_some() || zoom::shortcut(&key).is_some(),
                "{binding}"
            );
            assert_eq!(command_chord(&key.key, key.modifiers), None, "{binding}");
        }
        for binding in ["cmd-alt-left", "cmd-ctrl-up", "shift-right", "ctrl-down"] {
            let key = Keystroke::parse(binding).unwrap();
            assert_eq!(command_chord(&key.key, key.modifiers), None, "{binding}");
        }
    }

    #[test]
    fn command_taps_ignore_late_events_after_focus_changes() {
        assert!(command_press(true, false));
        assert!(!command_press(true, true));
        assert!(!command_press(false, false));
    }

    #[test]
    fn menu_chords_use_set_one_codes_in_press_order() {
        let codes = |label| WINDOWS_KEYS.iter().find(|item| item.0 == label).unwrap().3;
        for (label, modifiers, key) in [
            ("Win + D", &[0x15b][..], "d"),
            ("Win + E", &[0x15b][..], "e"),
            ("Win + R", &[0x15b][..], "r"),
            ("Win + L", &[0x15b][..], "l"),
            ("Win + Shift + S", &[0x15b, 0x2a][..], "s"),
            ("Ctrl + Shift + Esc", &[0x1d, 0x2a][..], "escape"),
            ("Win + Tab", &[0x15b][..], "tab"),
            ("Alt + Tab", &[0x38][..], "tab"),
            ("Alt + F4", &[0x38][..], "f4"),
            ("Win + ←", &[0x15b][..], "left"),
            ("Win + →", &[0x15b][..], "right"),
            ("Win + ↑", &[0x15b][..], "up"),
            ("Win + ↓", &[0x15b][..], "down"),
            ("Ctrl + Alt + Del", &[0x1d, 0x38][..], "delete"),
        ] {
            let (last, prefix) = codes(label).split_last().unwrap();
            assert_eq!(prefix, modifiers, "{label}");
            assert_eq!(Some(*last), scan_code(key), "{label}");
        }
        assert_eq!(codes("Win"), &[0x15b]);
    }

    #[test]
    fn menu_exposes_all_twelve_function_keys() {
        for (index, &(label, [code])) in FUNCTION_KEYS.iter().enumerate() {
            assert_eq!(label, format!("F{}", index + 1));
            assert_eq!(
                Some(code),
                scan_code(&label.to_ascii_lowercase()),
                "{label}"
            );
        }
    }

    #[test]
    fn menu_shortcuts_require_an_explicit_left_click() {
        use gpui::{KeyboardClickEvent, MouseClickEvent, MouseDownEvent, MouseUpEvent};

        let click = |down, up, first_mouse| {
            ClickEvent::Mouse(MouseClickEvent {
                down: MouseDownEvent {
                    button: down,
                    first_mouse,
                    ..Default::default()
                },
                up: MouseUpEvent {
                    button: up,
                    ..Default::default()
                },
            })
        };
        assert!(keyboard_menu_click(&click(
            MouseButton::Left,
            MouseButton::Left,
            false
        )));
        assert!(!keyboard_menu_click(&click(
            MouseButton::Left,
            MouseButton::Left,
            true
        )));
        assert!(!keyboard_menu_click(&click(
            MouseButton::Left,
            MouseButton::Right,
            false
        )));
        assert!(!keyboard_menu_click(&click(
            MouseButton::Right,
            MouseButton::Right,
            false
        )));
        assert!(!keyboard_menu_click(&ClickEvent::Keyboard(
            KeyboardClickEvent::default()
        )));
    }

    #[test]
    fn shortcuts_use_set_one_and_extended_keys() {
        for (key, expected) in [
            ("c", 46),
            ("v", 47),
            ("a", 30),
            ("tab", 15),
            ("delete", 0x153),
            ("left", 0x14b),
            ("f10", 68),
            ("f12", 88),
        ] {
            assert_eq!(scan_code(key), Some(expected));
        }
        assert_eq!(scan_code("f13"), None);
        assert_eq!(scan_code("λ"), None);
    }
}
