//! macOS bridge to the optional, release-bundled Sparkle updater.

#![allow(unsafe_code, reason = "Objective-C Sparkle bridge")]

use std::rc::Rc;
use std::time::Duration;

use block2::{Block, RcBlock};
use gpui::{Context, Div, ParentElement, StatefulInteractiveElement, Styled, div, px, rgb};
use objc2::{
    DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, Bool},
};
use objc2_foundation::{NSBundle, NSError, NSObject, NSString, ns_string};

use super::{
    Desktop, ReplayShutdown,
    components::{button, section_card},
    terminal_ui,
    theme::{self, t},
};

const RELEASES: &str = "https://github.com/ngominhtrungcmag/remote-workspace/releases";
type Install = RcBlock<dyn Fn()>;

define_class!(
    // SAFETY: NSObject has no subclassing requirements; Sparkle invokes its
    // updater delegate on the main thread with the signature declared below.
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    #[ivars = Box<dyn Fn(Install)>]
    struct Delegate;

    impl Delegate {
        #[unsafe(method(updater:shouldPostponeRelaunchForUpdate:untilInvokingBlock:))]
        fn postpone(&self, _: &AnyObject, _: &AnyObject, install: &Block<dyn Fn()>) -> Bool {
            self.ivars()(install.copy());
            Bool::YES
        }
    }
);

struct Sparkle {
    updater: Retained<AnyObject>,
    _controller: Retained<AnyObject>,
    _delegate: Retained<Delegate>,
}

impl Sparkle {
    fn start(mtm: MainThreadMarker, install: Box<dyn Fn(Install)>) -> Option<Self> {
        let bundle = NSBundle::mainBundle();
        bundle.objectForInfoDictionaryKey(ns_string!("SUPublicEDKey"))?;
        let framework_path = bundle
            .privateFrameworksURL()?
            .URLByAppendingPathComponent(ns_string!("Sparkle.framework"))?;
        let framework = NSBundle::bundleWithURL(&framework_path)?;

        // SAFETY: Load the pinned framework from the running app's own bundle.
        // The selectors and ownership conventions are from Sparkle 2.11.2's
        // SPUStandardUpdaterController and SPUUpdater headers. All use the main thread.
        unsafe {
            framework.loadAndReturnError().ok()?;
            let class = framework.classNamed(ns_string!("SPUStandardUpdaterController"))?;
            let delegate: Retained<Delegate> =
                msg_send![super(Delegate::alloc(mtm).set_ivars(install)), init];
            let raw_controller: *mut AnyObject = msg_send![class, alloc];
            let raw_controller: *mut AnyObject = msg_send![raw_controller,
                initWithStartingUpdater: Bool::NO,
                updaterDelegate: &*delegate,
                userDriverDelegate: None::<&AnyObject>,
            ];
            let controller = Retained::from_raw(raw_controller)?;
            let updater: Retained<AnyObject> = msg_send![&*controller, updater];
            let _: () = msg_send![&*updater, clearFeedURLFromUserDefaults];
            let started: Bool =
                msg_send![&*updater, startUpdater: std::ptr::null_mut::<*mut NSError>()];
            started.as_bool().then_some(Self {
                updater,
                _controller: controller,
                _delegate: delegate,
            })
        }
    }

    fn automatic_checks(&self) -> bool {
        // SAFETY: Valid SPUUpdater; only accessed by the main-thread desktop view.
        let enabled: Bool = unsafe { msg_send![&*self.updater, automaticallyChecksForUpdates] };
        enabled.as_bool()
    }

    fn toggle_automatic_checks(&self) {
        let enabled = Bool::new(!self.automatic_checks());
        // SAFETY: Valid SPUUpdater, on the main thread.
        let _: () = unsafe { msg_send![&*self.updater, setAutomaticallyChecksForUpdates: enabled] };
    }

    fn check(&self) -> bool {
        // SAFETY: Valid SPUUpdater, on the main thread.
        unsafe {
            let available: Bool = msg_send![&*self.updater, canCheckForUpdates];
            if available.as_bool() {
                let _: () = msg_send![&*self.updater, checkForUpdates];
            }
            available.as_bool()
        }
    }
}

#[derive(Default)]
pub(super) struct Updater {
    version: Option<String>,
    sparkle: Option<Sparkle>,
    preparing_restart: bool,
}

impl Updater {
    pub(super) fn start(cx: &Context<Desktop>, shutdown: Rc<ReplayShutdown>) -> Self {
        let version = NSBundle::mainBundle()
            .objectForInfoDictionaryKey(ns_string!("CFBundleShortVersionString"))
            .and_then(|version| version.downcast::<NSString>().ok())
            .map(|version| version.to_string());
        let view = cx.weak_entity();
        let task_cx = cx.to_async();
        let sparkle = MainThreadMarker::new().and_then(|mtm| {
            Sparkle::start(
                mtm,
                Box::new(move |install| {
                    let view = view.clone();
                    let shutdown = shutdown.clone();
                    task_cx
                        .spawn(async move |cx| {
                            let executor = cx.background_executor().clone();
                            let mut notified = false;
                            // Sparkle has obtained consent to restart. Finish or let the user
                            // cancel SFTP transfers through their normal controls before doing so.
                            let terminals = loop {
                                match view.update(cx, |desktop, cx| {
                                    if desktop.files.active_transfer_count() > 0 {
                                        if !notified {
                                            desktop.show_toast(t(
                                        "Update ready. Waiting for active transfers to finish.",
                                        "Bản cập nhật đã sẵn sàng. Đang chờ truyền tệp hoàn tất.",
                                    ), cx);
                                        }
                                        return None;
                                    }
                                    desktop.closing = true;
                                    desktop.updater.preparing_restart = true;
                                    desktop.ssh.take();
                                    desktop.network.reset_ai();
                                    desktop.network.stop_tunnels();
                                    desktop.save_restored_sessions();
                                    cx.notify();
                                    Some(desktop.stop_all_terminals())
                                }) {
                                    Ok(Some(terminals)) => break terminals,
                                    Ok(None) => notified = true,
                                    Err(_) => return,
                                }
                                executor.timer(Duration::from_millis(250)).await;
                            };
                            terminal_ui::wait_stopped(terminals, executor).await;
                            if let Some(reaped) = shutdown.begin() {
                                let _ = reaped.await;
                            }
                            // Sparkle owns installation and termination/relaunch. Let its
                            // normal UI handle an installation error and allow another try.
                            let _ = view.update(cx, |desktop, cx| {
                                desktop.closing = false;
                                desktop.updater.preparing_restart = false;
                                cx.notify();
                            });
                            install.call(());
                        })
                        .detach();
                }),
            )
        });
        Self {
            version,
            sparkle,
            preparing_restart: false,
        }
    }

    pub(super) fn preparing_restart(&self) -> bool {
        self.preparing_restart
    }

    pub(super) fn view(&self, cx: &mut Context<Desktop>) -> Div {
        let version = self
            .version
            .as_ref()
            .map(|version| format!("{} {version}", t("Installed version:", "Phiên bản đã cài:")));
        let mut actions = div().flex().flex_wrap().gap_2();
        let description = if let Some(sparkle) = &self.sparkle {
            let automatic = sparkle.automatic_checks();
            actions = actions
                .child(
                    button(
                        "check-updates",
                        t("Check for Updates…", "Kiểm tra cập nhật…"),
                        true,
                    )
                    .on_click(cx.listener(|desktop, _, _, cx| {
                        if !desktop.updater.sparkle.as_ref().is_some_and(Sparkle::check) {
                            desktop.show_toast(
                                t(
                                    "An update check is already in progress.",
                                    "Đang kiểm tra bản cập nhật.",
                                ),
                                cx,
                            );
                        }
                    })),
                )
                .child(
                    button(
                        "auto-updates",
                        if automatic {
                            t("Turn Off Automatic Checks", "Tắt tự động kiểm tra")
                        } else {
                            t("Turn On Automatic Checks", "Bật tự động kiểm tra")
                        },
                        false,
                    )
                    .on_click(cx.listener(|desktop, _, _, cx| {
                        if let Some(sparkle) = &desktop.updater.sparkle {
                            sparkle.toggle_automatic_checks();
                            cx.notify();
                        }
                    })),
                );
            t(
                "Remote Workspace checks GitHub for signed stable releases. Installing an update requires your approval.",
                "Remote Workspace kiểm tra các bản stable có chữ ký trên GitHub. Bạn xác nhận trước khi cài đặt.",
            )
        } else {
            t(
                "Automatic updates require a signed release with the updater enabled. You can download releases from GitHub.",
                "Cập nhật tự động cần bản phát hành có chữ ký và đã bật trình cập nhật. Bạn có thể tải bản phát hành từ GitHub.",
            )
        };
        actions = actions.child(
            button(
                "github-releases",
                t("GitHub Releases", "Bản phát hành trên GitHub"),
                false,
            )
            .on_click(cx.listener(|_, _, _, cx| cx.open_url(RELEASES))),
        );
        section_card(
            t("Software Updates", "Cập nhật phần mềm"),
            version,
            div()
                .flex()
                .flex_col()
                .gap_3()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(theme::muted()))
                        .child(description),
                )
                .child(actions),
        )
    }
}
