//! Debug-only visual review. All rows are invented in memory; no live services.
use std::{
    ffi::OsString,
    sync::atomic::{AtomicBool, Ordering},
};

use gpui::{
    App, Bounds, Context, Div, Window, WindowBounds, WindowOptions, canvas, div, prelude::*, px,
    size,
};

use super::{
    Desktop, LaunchMode, ReplayShutdown, Tab,
    home::{Environment, Host, Profile, Protocol},
    settings, theme,
};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

pub(super) const TITLE: &str = "Remote Workspace - Visual QA";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Route {
    Components,
    HostsEmpty,
    HostsPopulated,
    HostEditor,
    Palette,
    TerminalEmpty,
    FilesDisconnected,
    PcLibrary,
    Network,
    Settings,
}

impl Route {
    fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "components" => Self::Components,
            "hosts-empty" => Self::HostsEmpty,
            "hosts-populated" => Self::HostsPopulated,
            "host-editor" => Self::HostEditor,
            "palette" => Self::Palette,
            "terminal-empty" => Self::TerminalEmpty,
            "files-disconnected" => Self::FilesDisconnected,
            "pc-library" => Self::PcLibrary,
            "network" => Self::Network,
            "settings" => Self::Settings,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Options {
    route: Route,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) dark: bool,
    pub(super) vietnamese: bool,
}

impl Options {
    pub(super) fn parse(args: impl Iterator<Item = OsString>) -> Result<Self, &'static str> {
        const USAGE: &str = "Usage: --visual-qa <route> <720|960|1280|1440> <light|dark> <en|vi>";
        let args = args.take(6).collect::<Vec<_>>();
        let [mode, route, width, appearance, language] = args.as_slice() else {
            return Err(USAGE);
        };
        if mode != "--visual-qa" {
            return Err(USAGE);
        }
        let route = route.to_str().and_then(Route::parse).ok_or(USAGE)?;
        let (width, height) = match width.to_str() {
            Some("720") => (720, 620),
            Some("960") => (960, 700),
            Some("1280") => (1280, 800),
            Some("1440") => (1440, 900),
            _ => return Err(USAGE),
        };
        Ok(Self {
            route,
            width,
            height,
            dark: match appearance.to_str() {
                Some("dark") => true,
                Some("light") => false,
                _ => return Err(USAGE),
            },
            vietnamese: match language.to_str() {
                Some("vi") => true,
                Some("en") => false,
                _ => return Err(USAGE),
            },
        })
    }

    pub(super) fn window_options(self, cx: &App) -> WindowOptions {
        let bounds = Bounds::centered(
            None,
            size(px(self.width as f32), px(self.height as f32)),
            cx,
        );
        WindowOptions {
            #[cfg(target_os = "macos")]
            titlebar: Some(gpui::TitlebarOptions {
                title: None,
                appears_transparent: true,
                traffic_light_position: Some(gpui::point(px(15.), px(16.))),
            }),
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // Intentional stress probe below the normal app's 960 px minimum.
            window_min_size: Some(size(px(720.), px(620.))),
            ..Default::default()
        }
    }
}

fn fixture_hosts() -> Vec<Host> {
    [
        (
            "API gateway",
            "api-dev.invalid",
            Protocol::Ssh,
            Environment::Development,
            "backend, lab",
            true,
        ),
        (
            "Build workers — international release verification",
            "build-staging.invalid",
            Protocol::Ssh,
            Environment::Staging,
            "ci, lab",
            false,
        ),
        (
            "Production database · read-only review",
            "database.invalid",
            Protocol::Ssh,
            Environment::Production,
            "database, lab",
            true,
        ),
        (
            "Máy chủ thử nghiệm",
            "vn-stage.invalid",
            Protocol::Ssh,
            Environment::Staging,
            "backend, lab",
            false,
        ),
        (
            "Windows design station",
            "design-pc.invalid",
            Protocol::Rdp,
            Environment::Development,
            "design, lab",
            true,
        ),
        (
            "Windows review desktop",
            "review-pc.invalid",
            Protocol::Rdp,
            Environment::Production,
            "support, lab",
            false,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(
        |(index, (name, address, protocol, environment, tags, favorite))| Host {
            id: format!("00000000-0000-4000-8000-{index:012x}"),
            revision: 1,
            favorite,
            profile: Profile {
                name: name.into(),
                address: address.into(),
                protocol,
                port: if protocol == Protocol::Ssh { 22 } else { 3389 },
                environment,
                tags: tags.into(),
            },
            options: Default::default(),
        },
    )
    .collect()
}

fn seed(desktop: &mut Desktop, options: Options, window: &mut Window, cx: &mut Context<Desktop>) {
    desktop.settings = settings::Screen::visual_fixture(options.dark, options.vietnamese);
    desktop
        .home
        .load_visual_fixture(if options.route == Route::HostsEmpty {
            Vec::new()
        } else {
            fixture_hosts()
        });
    desktop.tab = match options.route {
        Route::HostsEmpty | Route::HostsPopulated | Route::HostEditor | Route::Palette => Tab::Home,
        Route::TerminalEmpty => Tab::Terminal,
        Route::FilesDisconnected => Tab::Files,
        Route::PcLibrary => Tab::Library,
        Route::Network => Tab::Network,
        Route::Settings => Tab::Settings,
        Route::Components => unreachable!(),
    };
    match options.route {
        Route::HostEditor => desktop.home.open_editor(true, window, cx),
        Route::Palette => desktop.palette_open = true,
        _ => {}
    }
    window.focus(&desktop.focus);
}

pub(super) fn open(cx: &mut App, options: Options) {
    // No fixture may run accidentally from the regular launch path.
    if std::env::var_os("MRW_VISUAL_QA").as_deref() != Some(std::ffi::OsStr::new("1")) {
        eprintln!(
            "Launch visual QA with scripts/capture-visual-qa.py (disposable profile required)."
        );
        std::process::exit(2);
    }
    theme::set_runtime_locale(options.vietnamese);
    theme::set_runtime_theme(options.dark, theme::ACCENT);
    // Snapshot-only, not interactive app testing. Do not allow action dispatch,
    // editing or clicks on transport/credential controls in the fixture.
    cx.intercept_keystrokes(|_, window, cx| {
        cx.stop_propagation();
        window.prevent_default();
    })
    .detach();
    cx.on_window_closed(|cx| cx.quit()).detach();

    if options.route == Route::Components {
        super::component_gallery::open_fixture(cx, options);
        return;
    }
    let result = cx.open_window(options.window_options(cx), |window, cx| {
        window.set_window_title(TITLE);
        cx.new(|cx| {
            let (cancel, _) = smol::channel::bounded(1);
            let (_, receive_frames) = smol::channel::bounded(1);
            let shutdown = Rc::new(ReplayShutdown {
                cancel,
                completion: RefCell::new(None),
                smoke_error: Cell::new(None),
            });
            let mut desktop =
                Desktop::new(window, cx, LaunchMode::VisualQa, shutdown, receive_frames);
            seed(&mut desktop, options, window, cx);
            desktop
        })
    });
    if result.is_err() {
        eprintln!("Visual QA window unavailable.");
        std::process::exit(1);
    }
    cx.activate(true);
}

pub(super) fn snapshot_only(content: impl IntoElement) -> Div {
    // Once per fixture process, announce that GPUI reached the paint callback.
    // Capture still needs an independent real WindowServer/compositor image.
    static REPORTED: AtomicBool = AtomicBool::new(false);
    div()
        .relative()
        .size_full()
        .flex()
        .flex_col()
        .capture_any_mouse_down(|_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .capture_any_mouse_up(|_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .child(content)
        .child(
            canvas(
                |_, _, _| (),
                |_, (), window, _| {
                    if !REPORTED.swap(true, Ordering::Relaxed) {
                        window.on_next_frame(|window, _| {
                            let actual = window.viewport_size();
                            println!(
                                "MRW_VISUAL_QA_READY {} {} {:.3}",
                                f32::from(actual.width),
                                f32::from(actual.height),
                                window.scale_factor()
                            );
                            let _ = std::io::Write::flush(&mut std::io::stdout());
                        });
                        window.refresh();
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size(px(1.)),
        )
        // A transparent hit-test barrier prevents controls from receiving clicks
        // even when an overlay renders its own capture/bubble listeners.
        .child(div().absolute().inset_0().occlude())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixture_configuration_is_a_closed_allowlist() {
        let parse = |args: &[&str]| Options::parse(args.iter().map(OsString::from));
        let options = parse(&["--visual-qa", "host-editor", "720", "light", "vi"]).unwrap();
        assert_eq!(
            (
                options.width,
                options.height,
                options.dark,
                options.vietnamese
            ),
            (720, 620, false, true)
        );
        for args in [
            ["--visual-qa", "ssh-live", "720", "light", "en"],
            ["--visual-qa", "components", "10000", "light", "en"],
            ["--visual-qa", "settings", "960", "system", "en"],
            ["--visual-qa", "settings", "1280", "dark", "private"],
        ] {
            assert!(parse(&args).is_err());
        }
        assert!(parse(&["--visual-qa", "settings", "1280", "dark", "en", "--extra"]).is_err());
    }

    #[test]
    fn fixture_rows_are_valid_metadata_without_a_real_endpoint_or_authentication() {
        let mut hosts = fixture_hosts();
        let mut ids = std::collections::HashSet::new();
        assert_eq!(hosts.len(), 6);
        for host in &mut hosts {
            assert!(ids.insert(host.id.clone()));
            assert!(host.profile.validate().is_ok());
            assert!(host.profile.address.ends_with(".invalid"));
            assert_eq!(host.options, Default::default());
        }
        assert!(
            hosts
                .iter()
                .any(|host| host.profile.protocol == Protocol::Rdp)
        );
        assert!(
            hosts
                .iter()
                .any(|host| host.profile.environment == Environment::Production)
        );
    }
}
