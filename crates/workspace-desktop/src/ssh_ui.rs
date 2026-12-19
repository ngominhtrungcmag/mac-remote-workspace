use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gpui::{Context, Div, Entity, FocusHandle, Task, Window, div, prelude::*, px, rgb};
use workspace_core::{
    ssh::{self, Endpoint, HostKey, HostTrust},
    terminal::Terminal,
};

use super::{
    Desktop, Tab,
    components::{button, heading},
    home::{Host, Input, ssh_trust_directory},
    theme::{BORDER, MUTED, PROD, SURFACE},
};

enum Phase {
    Ready,
    Checking,
    Review(HostKey),
    Changed { expected: String, observed: String },
    Saving,
}

enum Checked {
    Review(HostKey),
    Changed { expected: String, observed: String },
    Started(Terminal),
}

pub(super) struct Connection {
    label: String,
    address: String,
    endpoint: Endpoint,
    username: Entity<Input>,
    cancel_focus: FocusHandle,
    phase: Phase,
    message: Option<(&'static str, bool)>,
    cancelled: Option<Arc<AtomicBool>>,
    task: Option<Task<()>>,
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(cancelled) = &self.cancelled {
            cancelled.store(true, Ordering::Release);
        }
    }
}

impl Desktop {
    pub(super) fn open_ssh(&mut self, host: &Host, window: &mut Window, cx: &mut Context<Self>) {
        self.select(Tab::Terminal, window, cx);
        if self.ssh.is_some() || self.terminal.as_ref().is_some_and(Terminal::is_active) {
            return;
        }
        let profile = &host.profile;
        let endpoint = match Endpoint::new(&profile.address, profile.port) {
            Ok(endpoint) => endpoint,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        let address = if profile.address.contains(':') {
            format!("[{}]:{}", profile.address, profile.port)
        } else {
            format!("{}:{}", profile.address, profile.port)
        };
        let username = cx.new(|cx| Input::new("Username", String::new(), 128, cx));
        window.focus(&username.read(cx).focus);
        self.clear_terminal();
        self.ssh = Some(Connection {
            label: profile.name.clone(),
            address,
            endpoint,
            username,
            cancel_focus: cx.focus_handle().tab_stop(true),
            phase: Phase::Ready,
            message: None,
            cancelled: None,
            task: None,
        });
        cx.notify();
    }

    fn check_ssh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        if !matches!(setup.phase, Phase::Ready | Phase::Changed { .. }) {
            return;
        }
        let user = setup.username.read(cx).value.clone();
        setup.message = None;
        if let Err(error) = ssh::validate_user(&user) {
            setup.message = Some((error, true));
            cx.notify();
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        setup.cancelled = Some(cancelled.clone());
        let request = cancelled.clone();
        setup.phase = Phase::Checking;
        let endpoint = setup.endpoint.clone();
        let task = cx.background_executor().spawn(async move {
            let store = ssh_trust_directory()?;
            match ssh::probe(&store, &endpoint)? {
                HostTrust::Trusted => {
                    ssh::connect(&store, &endpoint, &user, cancelled).map(Checked::Started)
                }
                HostTrust::Unknown(key) => Ok(Checked::Review(key)),
                HostTrust::Changed { expected, observed } => {
                    Ok(Checked::Changed { expected, observed })
                }
            }
        });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                let Some(setup) = &mut this.ssh else {
                    return;
                };
                if !setup
                    .cancelled
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &request))
                {
                    return;
                }
                setup.cancelled = None;
                match result {
                    Ok(Checked::Started(terminal)) => {
                        let label = setup.label.clone();
                        this.ssh = None;
                        this.attach_terminal(terminal, Some(label), window, cx);
                    }
                    Ok(Checked::Review(key)) => {
                        setup.phase = Phase::Review(key);
                        if this.tab == Tab::Terminal {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    Ok(Checked::Changed { expected, observed }) => {
                        setup.phase = Phase::Changed { expected, observed };
                        if this.tab == Tab::Terminal {
                            window.focus(&setup.cancel_focus);
                        }
                    }
                    Err(error) => {
                        setup.phase = Phase::Ready;
                        setup.message = Some((error, true));
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn trust_ssh_key(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(setup) = self.ssh.as_mut() else {
            return;
        };
        let Phase::Review(key) = &setup.phase else {
            return;
        };
        let key = key.clone();
        setup.phase = Phase::Saving;
        let task = cx
            .background_executor()
            .spawn(async move { ssh::accept(&ssh_trust_directory()?, &key) });
        setup.task = Some(cx.spawn_in(window, async move |view, cx| {
            let result = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                if let Some(setup) = &mut this.ssh {
                    setup.phase = Phase::Ready;
                    setup.message = Some(match result {
                        Ok(()) => ("Host key saved. Connect to start SSH.", false),
                        Err(error) => (error, true),
                    });
                    if this.tab == Tab::Terminal {
                        window.focus(&setup.username.read(cx).focus);
                    }
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}

impl Connection {
    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let content = match &self.phase {
            Phase::Ready => div()
                .flex()
                .flex_col()
                .gap_2()
                .child("SSH username")
                .child(self.username.clone())
                .child(div().text_color(rgb(MUTED)).child("Authentication uses identities in your SSH agent.")),
            Phase::Checking => div().child("Checking the SSH host key…"),
            Phase::Review(key) => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading("Verify the SSH host key"))
                .child("Compare this fingerprint with one received from the server administrator through a trusted channel.")
                .child(div().font_family(super::MONO).child(key.fingerprint().to_owned())),
            Phase::Changed { expected, observed } => div()
                .flex()
                .flex_col()
                .gap_2()
                .text_color(rgb(PROD))
                .child(heading("SSH host key changed"))
                .child("Authentication blocked. Verify the change with the server administrator.")
                .child(format!("Saved fingerprint · {expected}"))
                .child(format!("Observed fingerprint · {observed}")),
            Phase::Saving => div().child("Saving the verified host key…"),
        };
        let controls = div().flex().flex_wrap().gap_2().when(
            !matches!(self.phase, Phase::Saving),
            |controls| {
                controls.child(
                    button("cancel-ssh-setup", "Cancel", false)
                        .track_focus(&self.cancel_focus)
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.ssh = None;
                            this.select(Tab::Home, window, cx);
                        })),
                )
            },
        );
        let controls = match self.phase {
            Phase::Ready | Phase::Changed { .. } => controls.child(
                button(
                    "check-ssh-key",
                    if matches!(self.phase, Phase::Ready) {
                        "Connect"
                    } else {
                        "Check again"
                    },
                    true,
                )
                .on_click(cx.listener(|this, _, window, cx| this.check_ssh(window, cx))),
            ),
            Phase::Review(_) => controls.child(
                button("trust-ssh-key", "Trust verified host key", false)
                    .on_click(cx.listener(|this, _, window, cx| this.trust_ssh_key(window, cx))),
            ),
            Phase::Checking | Phase::Saving => controls,
        };
        div().flex_1().min_h_0().p_3().child(
            div()
                .id("ssh-setup")
                .overflow_y_scroll()
                .max_h_full()
                .max_w(px(620.))
                .min_w_0()
                .flex()
                .flex_col()
                .gap_3()
                .p_3()
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .bg(rgb(SURFACE))
                .child(heading("SSH connection"))
                .child(format!("{} · {}", self.label, self.address))
                .child(content)
                .children(self.message.map(|(message, error)| {
                    div()
                        .text_color(rgb(if error { PROD } else { MUTED }))
                        .child(message)
                }))
                .child(controls),
        )
    }
}
