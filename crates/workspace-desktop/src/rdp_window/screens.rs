//! Local presentation only. A dual request alone never authorizes another window.
use super::*;
use gpui::{ContentMask, DevicePixels, DisplayId};

type FrameSize = Size<DevicePixels>;

#[derive(Default)]
pub(super) struct Screens {
    pub(super) requested: bool,
    secondary: Option<WindowHandle<Secondary>>,
    movement: Option<Subscription>,
    failed: bool,
}

fn dual_frame(requested: bool, frame: FrameSize) -> bool {
    requested && (frame.width.0, frame.height.0) == (2560, 800)
}

impl Screens {
    pub(super) fn is_open(&self) -> bool {
        self.secondary.is_some()
    }

    pub(super) fn visible_size(&self, mut frame: FrameSize) -> FrameSize {
        if self.is_open() {
            frame.width.0 /= 2;
        }
        frame
    }

    pub(super) fn reset(&mut self, cx: &mut App) {
        if let Some(handle) = self.secondary.take() {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
        *self = Self::default();
    }
}

// GPUI on macOS enumerates Core Graphics' active displays. Never fall back to
// the default screen if either the source or target disappears.
fn other_display(window: &Window, cx: &App) -> Option<Rc<dyn gpui::PlatformDisplay>> {
    let source = window.display(cx)?.id();
    cx.displays().into_iter().find(|d| d.id() != source)
}

fn on_separate_display<T: Eq>(source: Option<T>, actual: Option<T>, target: T) -> bool {
    source.is_some_and(|id| id != target) && actual == Some(target)
}

impl Desktop {
    pub(super) fn close_screen(&mut self, cx: &mut App) {
        let requested = self.screens.requested;
        if self.screens.is_open() {
            self.bounds.set(None);
        }
        self.screens.reset(cx);
        self.screens.requested = requested;
    }

    pub(super) fn screen_control(&self, row: Div, window: &Window, cx: &mut Context<Self>) -> Div {
        let open = self.screens.is_open();
        if !open && (!self.can_split() || other_display(window, cx).is_none()) {
            return row;
        }
        let label = if open {
            t("Combine here", "Gộp tại đây")
        } else {
            t(
                "Second Mac screen · View only",
                "Màn hình Mac thứ hai · Chỉ xem",
            )
        };
        row.child(
            button("rdp-second-screen", label, open)
                .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.release(window, cx);
                    if this.screens.is_open() {
                        this.close_screen(cx);
                    } else if this.input_ready(window) && this.can_split() {
                        this.open_screen(window, cx);
                    }
                    window.focus(&this.focus);
                    cx.notify();
                })),
        )
        .when(self.screens.failed, |row| {
            row.child(t("Display unavailable", "Màn hình không khả dụng"))
        })
    }

    fn can_split(&self) -> bool {
        self.options.dual
            && !self.fit.enabled
            && self
                .frame
                .as_ref()
                .is_some_and(|f| dual_frame(self.screens.requested, f.size(0)))
    }

    fn open_screen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.screens.failed = true;
        let Some(display) = other_display(window, cx) else {
            return;
        };
        let target = display.id();
        let bounds = display.default_bounds();
        let owner = cx.weak_entity();
        let title = format!(
            "{} — {}",
            self.endpoint,
            t("Display 2 · View only", "Màn hình 2 · Chỉ xem")
        );
        let Ok(handle) = cx.open_window(
            WindowOptions {
                display_id: Some(target),
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                focus: false,
                is_minimizable: false,
                ..Default::default()
            },
            move |window, cx| {
                window.set_window_title(&title);
                let id = window.window_handle().window_id();
                cx.new(|cx: &mut Context<Secondary>| {
                    // Native close and programmatic teardown may race a fresh opt-in.
                    cx.on_release(move |_, cx| {
                        cx.defer(move |cx| {
                            let _ = owner.update(cx, |this, cx| {
                                if this.screens.secondary.is_some_and(|h| h.window_id() == id) {
                                    this.screens.secondary = None;
                                    this.screens.movement = None;
                                    this.bounds.set(None);
                                    cx.notify();
                                }
                            });
                        });
                    })
                    .detach();
                    Secondary {
                        target,
                        frame: None,
                    }
                })
            },
        ) else {
            return;
        };
        self.screens.secondary = Some(handle);
        self.bounds.set(None);
        self.screens.movement = Some(cx.observe_window_bounds(window, move |this, window, cx| {
            if window.display(cx).is_none_or(|d| d.id() == target) {
                this.close_screen(cx);
                cx.notify();
            }
        }));
        if let Some(frame) = self.frame.clone() {
            self.update_screen(&frame, window, cx);
        }
    }

    pub(super) fn update_screen(
        &mut self,
        frame: &Arc<RenderImage>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(handle) = self.screens.secondary else {
            return;
        };
        if !self.input_ready(window) || !dual_frame(self.screens.requested, frame.size(0)) {
            self.close_screen(cx);
            return;
        }
        let source = window.display(cx).map(|d| d.id());
        let shown = handle
            .update(cx, |screen, window, cx| {
                if !on_separate_display(source, window.display(cx).map(|d| d.id()), screen.target) {
                    return false;
                }
                if let Some(old) = screen.frame.replace(frame.clone()) {
                    let _ = window.drop_image(old);
                }
                cx.notify();
                true
            })
            .unwrap_or(false);
        if !shown {
            self.close_screen(cx);
        }
        self.screens.failed = !shown;
    }
}

// No session, keyboard, pointer or clipboard handlers in this window.
struct Secondary {
    target: DisplayId,
    frame: Option<Arc<RenderImage>>,
}

impl Render for Secondary {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut body = div().size_full().flex().flex_col().bg(rgb(0x090b10)).child(
            div()
                .px_4()
                .py_2()
                .text_color(rgb(0xffffff))
                .child(t("Display 2 · View only", "Màn hình 2 · Chỉ xem")),
        );
        if window.display(cx).is_none_or(|d| d.id() != self.target) {
            window.defer(cx, |window, _| window.remove_window());
        } else if let Some(frame) = self.frame.clone() {
            body = body.child(
                canvas(
                    |_, _, _| (),
                    move |area, (), window, cx| {
                        if paint(window, area, frame, Some(true)).is_none() {
                            window.defer(cx, |window, _| window.remove_window());
                        }
                    },
                )
                .w_full()
                .flex_1(),
            );
        }
        body
    }
}

// Clip one shared frame instead of copying two pixel buffers. The visible
// rectangle, not the oversize texture rectangle, is the pointer hit target.
fn rectangles(
    area: Bounds<Pixels>,
    mut frame: FrameSize,
    right: Option<bool>,
) -> (Bounds<Pixels>, Bounds<Pixels>) {
    if right.is_some() {
        frame.width.0 /= 2;
    }
    let visible = ObjectFit::Contain.get_bounds(area, frame);
    let mut texture = visible;
    if let Some(right) = right {
        if right {
            texture.origin.x -= visible.size.width;
        }
        texture.size.width = visible.size.width * 2.;
    }
    (visible, texture)
}

pub(super) fn paint(
    window: &mut Window,
    area: Bounds<Pixels>,
    frame: Arc<RenderImage>,
    right: Option<bool>,
) -> Option<Bounds<Pixels>> {
    let (visible, texture) = rectangles(area, frame.size(0), right);
    window
        .with_content_mask(Some(ContentMask { bounds: visible }), |window| {
            window.paint_image(texture, Default::default(), frame, 0, false)
        })
        .ok()?;
    Some(visible)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_missing_displays_same_screen_and_os_fallback() {
        assert!(on_separate_display(Some(1), Some(2), 2));
        assert!(!on_separate_display(Some(1), Some(1), 1));
        assert!(!on_separate_display(Some(1), Some(3), 2));
        assert!(!on_separate_display(None, Some(2), 2));
        assert!(!on_separate_display(Some(1), None, 2));
    }

    #[test]
    fn require_explicit_dual_request_and_exact_frame() {
        let frame = size(DevicePixels(2560), DevicePixels(800));
        assert!(!Screens::default().is_open());
        assert!(!dual_frame(false, frame));
        assert!(!dual_frame(
            true,
            size(DevicePixels(2560), DevicePixels(1440))
        ));
        assert!(!dual_frame(
            true,
            size(DevicePixels(1280), DevicePixels(800))
        ));
        assert!(dual_frame(true, frame));
    }

    #[test]
    fn halves_share_a_seam_and_primary_input_excludes_letterbox_and_right_monitor() {
        let area = Bounds::new(gpui::point(px(10.), px(20.)), size(px(640.), px(600.)));
        let frame = size(DevicePixels(2560), DevicePixels(800));
        let (visible, left) = rectangles(area, frame, Some(false));
        let (second, right) = rectangles(area, frame, Some(true));
        assert_eq!(visible, second);
        assert_eq!(visible.size, size(px(640.), px(400.)));
        assert_eq!(left.origin.x, visible.origin.x);
        assert_eq!(
            right.origin.x + right.size.width,
            visible.origin.x + visible.size.width
        );
        let at = |x, y| map_point(visible, gpui::point(px(x), px(y)), 1280, 800);
        assert_eq!(at(10., 119.), None);
        assert_eq!(at(10., 120.), Some((0, 0)));
        assert_eq!(at(649.5, 519.5), Some((1279, 799)));
        assert_eq!(at(650., 300.), None);
        let (combined, full) = rectangles(area, frame, None);
        assert_eq!(combined, full);
        assert_eq!(combined.size.height, px(200.));
    }
}
