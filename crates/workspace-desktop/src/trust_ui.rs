#![cfg(test)]

use std::{cell::RefCell, fmt::Write, rc::Rc};

use gpui::{
    App, Div, Entity, FocusHandle, Stateful, Subscription, Window, div, prelude::*, px, rgb,
};

use crate::{
    components::{button, heading},
    theme,
    trust_fixture::{Decision, DecisionOutcome, Endpoint, State, TrustSnapshot, TrustToken},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Generation(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Enter,
    Space,
}

impl Key {
    fn from_name(name: &str) -> Option<Self> {
        match name {
            "enter" => Some(Self::Enter),
            "space" => Some(Self::Space),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Input {
    last: u64,
    current: Option<Generation>,
    pressed: Option<(Generation, &'static str, Key)>,
}

impl Input {
    fn open(&mut self) -> Generation {
        self.last = self
            .last
            .checked_add(1)
            .expect("trust panel generation exhausted");
        let generation = Generation(self.last);
        self.current = Some(generation);
        self.pressed = None;
        generation
    }

    fn blur(&mut self, generation: Generation) {
        if self.current == Some(generation) {
            self.pressed = None;
        }
    }

    fn consume(&mut self, generation: Generation) -> bool {
        if self.current != Some(generation) {
            return false;
        }
        self.blur(generation);
        self.current = None;
        true
    }

    fn down(&mut self, generation: Generation, id: &'static str, key: Key, fresh: bool) {
        if self.current == Some(generation) {
            self.pressed = (fresh && self.pressed.is_none()).then_some((generation, id, key));
        }
    }

    fn up(&mut self, generation: Generation, id: &'static str, key: Key, focused: bool) -> bool {
        self.current == Some(generation)
            && self.pressed.take() == Some((generation, id, key))
            && focused
    }
}

#[derive(Default)]
pub(super) struct Panel {
    input: Rc<RefCell<Input>>,
    focus_out: Vec<Subscription>,
}

impl Panel {
    // W03 calls this on each mount/replacement, never on redraw.
    pub(super) fn open(
        &mut self,
        default_focus: &FocusHandle,
        approve_focus: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) -> Generation {
        let generation = self.input.borrow_mut().open();
        // A replacement can reuse the previous challenge's focused Approve handle.
        window.focus(default_focus);
        self.focus_out = [default_focus, approve_focus]
            .into_iter()
            .map(|focus| {
                let input = self.input.clone();
                window.on_focus_out(focus, cx, move |_, _, _| {
                    input.borrow_mut().blur(generation)
                })
            })
            .collect();
        generation
    }

    pub(super) fn blur(&self, generation: Generation) {
        self.input.borrow_mut().blur(generation);
    }

    pub(super) fn dismiss(&self, generation: Generation) -> bool {
        self.input.borrow_mut().consume(generation)
    }

    pub(super) fn cancel(
        &self,
        generation: Generation,
        state: &Entity<State<'static>>,
        token: TrustToken,
        cx: &mut App,
    ) -> DecisionOutcome {
        decide(&self.input, generation, state, token, Decision::Cancel, cx)
    }
}

fn detail(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_wrap()
        .gap_2()
        .child(
            div()
                .w(px(144.))
                .text_color(rgb(theme::muted()))
                .child(label),
        )
        .child(
            div()
                .flex_grow()
                .flex_basis(px(390.))
                .text_size(px(13.))
                .min_w_0()
                .font_family(crate::MONO)
                .child(value),
        )
}

pub(super) fn view(
    route: &Panel,
    generation: Generation,
    state: &Entity<State<'static>>,
    default_focus: &FocusHandle,
    approve_focus: &FocusHandle,
    close_blocked: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> Option<Stateful<Div>> {
    if route.input.borrow().current != Some(generation) {
        return None;
    }
    let snapshot = state.read(cx).snapshot()?;
    let panel = div()
        .id(("trust-panel", generation.0))
        .flex()
        .flex_col()
        .gap_3()
        .p_4()
        .rounded_md()
        .border_1()
        .border_color(rgb(theme::border()))
        .bg(rgb(theme::surface()))
        .text_color(rgb(theme::text()))
        .text_sm()
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme::muted()))
                .child("Offline fixture"),
        );

    Some(match snapshot {
        TrustSnapshot::Awaiting {
            token,
            endpoint,
            sha256,
        } => panel
            .child(heading("Verify remote PC identity").text_size(px(20.)))
            .child("Verify the certificate fingerprint before approving this connection.")
            .child(detail("Host and port", endpoint_label(endpoint)))
            .child(detail("SHA-256", fingerprint(sha256)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .border_t_1()
                    .border_color(rgb(theme::border()))
                    .pt_3()
                    .gap_3()
                    .children(
                        [
                            (Decision::Reject, "trust-reject", "Reject", default_focus),
                            (
                                Decision::ApproveOnce,
                                "trust-approve",
                                "Approve once",
                                approve_focus,
                            ),
                        ]
                        .into_iter()
                        .map(|(decision, id, label, focus)| {
                            let state = state.clone();
                            let input = route.input.clone();
                            guarded_button(
                                &route.input,
                                generation,
                                focus,
                                id,
                                label,
                                decision == Decision::Reject,
                                move |_, cx| {
                                    decide(&input, generation, &state, token, decision, cx);
                                },
                            )
                        }),
                    ),
            ),
        TrustSnapshot::Blocked {
            endpoint,
            old_sha256,
            new_sha256,
        } => {
            let input = route.input.clone();
            panel
                .child(heading("Certificate changed").text_size(px(20.)))
                .child(detail("Host and port", endpoint_label(endpoint)))
                .child(detail("Previous SHA-256", fingerprint(old_sha256)))
                .child(detail("Presented SHA-256", fingerprint(new_sha256)))
                .child(
                    div()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(theme::status_danger()))
                        .bg(rgb(theme::danger_bg()))
                        .p_3()
                        .child(
                            heading("Connection blocked").text_color(rgb(theme::status_danger())),
                        )
                        .child("The certificate differs from the trusted certificate."),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .border_t_1()
                        .border_color(rgb(theme::border()))
                        .pt_3()
                        .child(guarded_button(
                            &route.input,
                            generation,
                            default_focus,
                            "trust-close",
                            "Close",
                            true,
                            move |window, cx| {
                                if input.borrow_mut().consume(generation) {
                                    close_blocked(window, cx);
                                }
                            },
                        )),
                )
        }
    })
}

fn decide(
    input: &RefCell<Input>,
    generation: Generation,
    state: &Entity<State<'static>>,
    token: TrustToken,
    decision: Decision,
    cx: &mut App,
) -> DecisionOutcome {
    if !matches!(state.read(cx).snapshot(), Some(TrustSnapshot::Awaiting { token: current, .. }) if current == token)
        || !input.borrow_mut().consume(generation)
    {
        return DecisionOutcome::IgnoredStale;
    }
    state.update(cx, |state, cx| {
        let outcome = state.decide(token, decision);
        if outcome == DecisionOutcome::Applied {
            cx.notify();
        }
        outcome
    })
}

fn guarded_button(
    input: &Rc<RefCell<Input>>,
    generation: Generation,
    focus: &FocusHandle,
    id: &'static str,
    label: &'static str,
    selected: bool,
    activate: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let activate = Rc::new(activate);
    button(id, label, selected)
        .track_focus(focus)
        .on_key_down({
            let input = input.clone();
            let focus = focus.clone();
            move |event, window, cx| {
                if let Some(key) = Key::from_name(&event.keystroke.key) {
                    let fresh = window.is_window_active()
                        && focus.is_focused(window)
                        && !event.is_held
                        && !event.keystroke.modifiers.modified();
                    input.borrow_mut().down(generation, id, key, fresh);
                    window.prevent_default();
                    cx.stop_propagation();
                }
            }
        })
        .capture_key_up({
            let input = input.clone();
            let focus = focus.clone();
            let activate = activate.clone();
            move |event, window, cx| {
                if let Some(key) = Key::from_name(&event.keystroke.key) {
                    let focused = window.is_window_active()
                        && focus.is_focused(window)
                        && !event.keystroke.modifiers.modified();
                    let paired = input.borrow_mut().up(generation, id, key, focused);
                    window.prevent_default();
                    cx.stop_propagation();
                    if paired {
                        activate(window, cx);
                    }
                }
            }
        })
        .on_click(move |event, window, cx| {
            if !event.is_keyboard() {
                activate(window, cx);
            }
            cx.stop_propagation();
        })
}

fn endpoint_label(endpoint: Endpoint<'_>) -> String {
    let host = endpoint.host();
    let port = endpoint.port();
    if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

fn fingerprint(bytes: [u8; 32]) -> String {
    let mut text = String::new();
    for (index, byte) in bytes.into_iter().enumerate() {
        if index > 0 {
            text.push(':');
            if index % 8 == 0 {
                text.push(' ');
            }
        }
        write!(text, "{byte:02X}").expect("writing to String");
    }
    text
}

#[test]
fn formats_full_fingerprint_and_ipv6_endpoint() {
    assert_eq!(
        fingerprint(std::array::from_fn(|index| index as u8)),
        "00:01:02:03:04:05:06:07: 08:09:0A:0B:0C:0D:0E:0F: 10:11:12:13:14:15:16:17: 18:19:1A:1B:1C:1D:1E:1F"
    );
    assert_eq!(
        endpoint_label(Endpoint::new("::1", 3389).unwrap()),
        "[::1]:3389"
    );
}

#[test]
fn keyboard_requires_fresh_matching_pair_at_the_same_button() {
    let mut input = Input::default();
    let a = input.open();
    input.down(a, "approve", Key::Enter, true);
    let b = input.open();
    assert!(!input.up(b, "approve", Key::Enter, true));
    input.down(b, "approve", Key::Enter, false);
    assert!(!input.up(b, "approve", Key::Enter, true));
    input.down(b, "approve", Key::Enter, true);
    assert!(!input.up(b, "approve", Key::Space, true));
    input.down(b, "approve", Key::Space, true);
    assert!(!input.up(b, "reject", Key::Space, true));
    input.down(b, "approve", Key::Space, true);
    input.blur(b);
    assert!(!input.up(b, "approve", Key::Space, true));
    input.down(b, "approve", Key::Space, true);
    assert!(input.up(b, "approve", Key::Space, true));
    assert!(!input.up(b, "approve", Key::Space, true));
}

#[test]
fn stale_mouse_close_or_escape_cannot_consume_the_replacement() {
    let mut input = Input::default();
    let a = input.open();
    let b = input.open();
    assert!(!input.consume(a));
    assert!(input.consume(b));
    assert!(!input.consume(b));
}

#[test]
fn overlapping_activation_keys_do_not_approve_on_release() {
    for (first, second) in [(Key::Enter, Key::Space), (Key::Space, Key::Enter)] {
        let mut input = Input::default();
        let generation = input.open();
        input.down(generation, "approve", first, true);
        input.down(generation, "approve", second, true);
        assert!(!input.up(generation, "approve", second, true));
        assert!(!input.up(generation, "approve", first, true));
        input.down(generation, "reject", first, true);
        assert!(input.up(generation, "reject", first, true));
    }
}

#[test]
fn replacement_ignores_late_events_and_cancel_disarms_approval() {
    let mut input = Input::default();
    let old = input.open();
    let current = input.open();
    input.down(current, "approve", Key::Space, true);
    input.blur(old);
    input.down(old, "reject", Key::Enter, true);
    assert!(!input.up(old, "approve", Key::Space, true));
    assert!(!input.consume(old));
    assert!(input.up(current, "approve", Key::Space, true));

    input.down(current, "approve", Key::Enter, true);
    assert!(input.consume(current));
    assert_eq!(input.pressed, None);
    assert!(!input.up(current, "approve", Key::Enter, true));
}
