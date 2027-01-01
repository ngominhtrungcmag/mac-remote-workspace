use super::*;
use gpui::{Bounds, WindowBounds, WindowOptions, px, size};

pub(crate) fn open_settings(host: String, port: u16, cx: &mut App) -> Result<(), &'static str> {
    let endpoint = rdp_launch::endpoint(&host, port).map_err(|e| e.message())?;
    for handle in cx
        .windows()
        .iter()
        .filter_map(|handle| handle.downcast::<Settings>())
    {
        if handle
            .read(cx)
            .is_ok_and(|editor| editor.endpoint == endpoint)
        {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            return Ok(());
        }
    }
    let bounds = Bounds::centered(None, size(px(660.), px(530.)), cx);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(580.), px(460.))),
            ..Default::default()
        },
        move |window, cx| {
            window.set_window_title(&format!("{} — {endpoint}", t("PC settings", "Cài đặt PC")));
            cx.new(|cx: &mut Context<Settings>| {
                let view = cx.weak_entity();
                window.on_window_should_close(cx, move |_, cx| {
                    view.upgrade().is_none_or(|editor| !editor.read(cx).saving)
                });
                let mut editor = Settings {
                    host,
                    port,
                    endpoint,
                    gateway: cx.new(|cx| {
                        Input::new("Gateway address:port", String::new(), 259, cx)
                            .with_placeholder_vi("Địa chỉ:cổng của RD Gateway")
                    }),
                    focus: cx.focus_handle(),
                    section: Section::General,
                    draft: Preferences::default(),
                    baseline: None,
                    loaded: false,
                    saved: false,
                    saving: false,
                    error: None,
                };
                editor.reload(window, cx);
                editor
            })
        },
    )
    .map_err(|_| t("Could not open PC settings.", "Không thể mở cài đặt PC."))?;
    Ok(())
}

impl Settings {
    pub(super) fn existing_tab(
        &self,
        cx: &App,
    ) -> Option<(gpui::WindowHandle<super::super::RdpTabs>, u64)> {
        cx.windows().into_iter().find_map(|handle| {
            let handle = handle.downcast::<super::super::RdpTabs>()?;
            let tabs = handle.read(cx).ok()?;
            tabs.sessions.iter().find_map(|(id, entity)| {
                let pc = entity.read(cx);
                (pc.endpoint == self.endpoint && !pc.ready_to_reconnect()).then_some((handle, id))
            })
        })
    }

    fn connect_or_focus(&self, allow_connect: bool, cx: &mut App) -> bool {
        if let Some((handle, id)) = self.existing_tab(cx) {
            return handle
                .update(cx, |tabs, window, cx| {
                    tabs.select(id, window, cx);
                    window.activate_window();
                })
                .is_ok();
        }
        !allow_connect || rdp_launch::open(&self.host, self.port, cx).is_ok()
    }
    fn populate(&mut self, prefs: Option<Preferences>, cx: &mut Context<Self>) {
        self.saved = prefs.is_some();
        self.baseline = prefs.clone();
        self.draft = prefs.unwrap_or_default();
        let address = gateway_label(&self.draft.gateway).expect("validated gateway");
        self.gateway.update(cx, |field, cx| {
            field.prefill(address);
            cx.notify();
        });
        self.loaded = true;
        self.error = None;
    }

    pub(super) fn reload(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.loaded = false;
        self.error = None;
        window.focus(&self.focus);
        let (host, port) = (self.host.clone(), self.port);
        cx.spawn_in(window, async move |view, cx| {
            let result = smol::unblock(move || Store::for_pc(&host, port)?.load()).await;
            let _ = view.update_in(cx, |this, _, cx| {
                match result {
                    Ok(prefs) => this.populate(prefs, cx),
                    Err(_) => {
                        this.error = Some(t(
                            "Could not verify saved settings. No connection was made.",
                            "Không thể xác minh cài đặt đã lưu. Chưa kết nối.",
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn cancel(&mut self, window: &mut Window, _: &mut Context<Self>) {
        if !self.saving {
            window.remove_window();
        }
    }

    pub(super) fn save(&mut self, connect: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.loaded || self.saving || self.gateway.read(cx).has_marked_text() {
            return;
        }
        let Ok(route) = parse_route(&self.gateway.read(cx).value) else {
            self.error = Some(t(
                "Enter gateway.example.com:443 or leave blank for a direct connection.",
                "Nhập gateway.example.com:443 hoặc để trống để kết nối trực tiếp.",
            ));
            self.section = Section::General;
            window.focus(&self.gateway.read(cx).focus);
            cx.notify();
            return;
        };
        self.draft.gateway = route;
        self.write(Change::Save(self.draft.clone()), connect, window, cx);
    }

    pub(super) fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving || (!self.saved && self.error.is_none()) {
            return;
        }
        let answer = window.prompt(gpui::PromptLevel::Warning,
            t("Reset saved settings for this PC?", "Đặt lại cài đặt đã lưu cho PC này?"),
            Some(t("This removes the saved gateway and restores direct connections. Credentials and certificates are unchanged.", "Thao tác này xóa cổng đã lưu và khôi phục kết nối trực tiếp. Tài khoản và chứng chỉ được giữ nguyên.")),
            &[gpui::PromptButton::cancel(t("Cancel", "Hủy")), gpui::PromptButton::ok(t("Reset", "Đặt lại"))],cx);
        cx.spawn_in(window, async move |view, cx| {
            if answer.await == Ok(1) {
                let _ = view.update_in(cx, |this, window, cx| {
                    this.write(Change::Reset, false, window, cx)
                });
            }
        })
        .detach();
    }

    fn write(
        &mut self,
        change: Change,
        connect: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.saving {
            return;
        }
        self.saving = true;
        let allow_connect = connect && self.existing_tab(cx).is_none();
        self.error = None;
        window.focus(&self.focus);
        let (host, port) = (self.host.clone(), self.port);
        let expected = self.baseline.clone();
        let blocked = !self.loaded;
        cx.spawn_in(window, async move |view, cx| {
            let result = smol::unblock(move || {
                Store::for_pc(&host, port)?.commit(&change, &expected, blocked)?;
                Ok::<_, io::Error>(change)
            })
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Change::Reset) => {
                        this.section = Section::General;
                        this.populate(None, cx);
                    }
                    Ok(Change::Save(prefs)) => {
                        this.populate(Some(prefs), cx);
                        if connect && !this.connect_or_focus(allow_connect, cx) {
                            this.error = Some(t(
                                "Saved, but the desktop could not open.",
                                "Đã lưu nhưng không thể mở màn hình từ xa.",
                            ));
                        } else {
                            window.remove_window();
                        }
                    }
                    Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                        this.loaded = false;
                        this.error = Some(t(
                            "Settings changed elsewhere. Reload to review them.",
                            "Cài đặt đã thay đổi ở nơi khác. Hãy tải lại để kiểm tra.",
                        ));
                    }
                    Err(_) => {
                        this.error = Some(t(
                            "Could not update PC settings. Check local file permissions.",
                            "Không thể cập nhật cài đặt PC. Hãy kiểm tra quyền truy cập tệp.",
                        ))
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}
