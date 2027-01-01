use std::time::{Duration, Instant};

use gpui::{
    Bounds, Context, DevicePixels, DispatchPhase, Div, Keystroke, MouseButton, MouseMoveEvent,
    ObjectFit, Pixels, Point, ScrollWheelEvent, Size, TouchPhase, WeakEntity, Window, div, point,
    prelude::*, px,
};

use super::{Desktop, Stage, button, map_point, t, text_tooltip};

const STEP: f32 = 1.25;
const MAX: f32 = 4.;
const SCROLL_IDLE: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum ZoomAction {
    In,
    Out,
    Fit,
}

pub(super) fn shortcut(key: &Keystroke) -> Option<ZoomAction> {
    let mods = key.modifiers;
    if !mods.platform || mods.alt || mods.control || mods.function {
        return None;
    }
    match (mods.shift, key.key.as_str()) {
        (_, "=" | "+") => Some(ZoomAction::In),
        (false, "-") => Some(ZoomAction::Out),
        (false, "0") => Some(ZoomAction::Fit),
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Surface {
    area: Bounds<Pixels>,
    clip: Bounds<Pixels>,
    pub(super) frame: Size<DevicePixels>,
    picture: Bounds<Pixels>,
}

impl Surface {
    pub(super) fn new(
        area: Bounds<Pixels>,
        clip: Bounds<Pixels>,
        frame: Size<DevicePixels>,
        picture: Bounds<Pixels>,
        backing_scale: f32,
    ) -> Self {
        // Match the origin/size snapping done by GPUI's paint_image on the backing display.
        let picture = Bounds::new(
            picture
                .origin
                .map(|p| (p * backing_scale).floor() / backing_scale),
            picture
                .size
                .map(|p| (p * backing_scale).ceil() / backing_scale),
        );
        Self {
            area,
            clip,
            frame,
            picture,
        }
    }

    pub(super) fn position(self, point: Point<Pixels>) -> Option<(u16, u16)> {
        if !contains(self.clip, point) {
            return None;
        }
        map_point(self.picture, point, self.frame.width.0, self.frame.height.0)
    }
}

fn contains(bounds: Bounds<Pixels>, at: Point<Pixels>) -> bool {
    at.x >= bounds.origin.x
        && at.y >= bounds.origin.y
        && at.x < bounds.origin.x + bounds.size.width
        && at.y < bounds.origin.y + bounds.size.height
}

#[derive(Clone, Default)]
struct LocalScroll(Option<Instant>);

#[derive(Debug, PartialEq)]
enum ScrollRoute {
    Zoom,
    Consume,
    Remote,
}

impl LocalScroll {
    fn route(&mut self, event: &ScrollWheelEvent, panning: bool, now: Instant) -> ScrollRoute {
        // GPUI doesn't expose macOS momentumPhase. Keep precise Cmd-scroll and its tail
        // local until a new touch starts or scrolling goes idle (including unphased mice).
        if !event.delta.precise() || matches!(event.touch_phase, TouchPhase::Started) {
            self.0 = None;
        }
        if event.modifiers.platform {
            self.0 = event.delta.precise().then_some(now);
            return ScrollRoute::Zoom;
        }
        if panning
            || self
                .0
                .is_some_and(|last| now.duration_since(last) < SCROLL_IDLE)
        {
            self.0 = event.delta.precise().then_some(now);
            return ScrollRoute::Consume;
        }
        self.0 = None;
        ScrollRoute::Remote
    }
}

#[derive(Clone)]
pub(super) struct Zoom {
    scale: f32,
    // Normalized picture point beneath the viewport center, independent of frame and window size.
    center: Point<f32>,
    pub(super) panning: bool,
    drag: Option<Point<Pixels>>,
    scroll: LocalScroll,
}

impl Default for Zoom {
    fn default() -> Self {
        Self {
            scale: 1.,
            center: point(0.5, 0.5),
            panning: false,
            drag: None,
            scroll: LocalScroll::default(),
        }
    }
}

impl Zoom {
    pub(super) fn picture(
        &self,
        area: Bounds<Pixels>,
        frame: Size<DevicePixels>,
    ) -> Bounds<Pixels> {
        let fit = ObjectFit::Contain.get_bounds(area, frame);
        if self.scale == 1. {
            return fit;
        }
        let dimensions = fit.size.map(|length| length * self.scale);
        let origin = |start: Pixels, viewport: Pixels, image: Pixels, center| {
            let overflow = image - viewport;
            start
                + if overflow > px(0.) {
                    (viewport / 2. - image * center).clamp(-overflow, px(0.))
                } else {
                    -overflow / 2.
                }
        };
        Bounds::new(
            point(
                origin(
                    area.origin.x,
                    area.size.width,
                    dimensions.width,
                    self.center.x,
                ),
                origin(
                    area.origin.y,
                    area.size.height,
                    dimensions.height,
                    self.center.y,
                ),
            ),
            dimensions,
        )
    }

    fn magnify(&mut self, factor: f32, surface: Surface, anchor: Point<Pixels>) -> bool {
        let next = (self.scale * factor).clamp(1., MAX);
        if !next.is_finite() || next == self.scale {
            return false;
        }
        if next == 1. {
            self.scale = 1.;
            self.center = point(0.5, 0.5);
            self.panning = false;
            self.end_drag();
            return true;
        }
        let old = self.picture(surface.area, surface.frame);
        let relative = picture_point(old, anchor).map(|axis| axis.clamp(0., 1.));
        let dimensions = old.size.map(|length| length * (next / self.scale));
        let from_anchor = surface.area.center() - anchor;
        self.scale = next;
        self.center = relative
            + point(
                from_anchor.x / dimensions.width,
                from_anchor.y / dimensions.height,
            );
        self.center = picture_point(
            self.picture(surface.area, surface.frame),
            surface.area.center(),
        );
        true
    }

    fn pan(&mut self, surface: Surface, delta: Point<Pixels>) -> bool {
        let old = self.picture(surface.area, surface.frame);
        self.center = picture_point(old, surface.area.center() - delta);
        let new = self.picture(surface.area, surface.frame);
        self.center = picture_point(new, surface.area.center());
        old != new
    }

    pub(super) fn end_drag(&mut self) {
        self.drag = None;
    }
}

fn picture_point(picture: Bounds<Pixels>, point: Point<Pixels>) -> Point<f32> {
    gpui::point(
        (point.x - picture.origin.x) / picture.size.width,
        (point.y - picture.origin.y) / picture.size.height,
    )
}

pub(super) fn capture_pan_motion(view: WeakEntity<Desktop>, window: &mut Window) {
    // A drag started on the desktop should continue across the viewport edge.
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture {
            let _ = view.update(cx, |this, cx| this.pan_move(event, cx));
        }
    });
}

impl Desktop {
    pub(super) fn zoom_ready(&self, window: &Window) -> bool {
        self.selected
            && self.stage == Stage::Live
            && self.frame.is_some()
            && window.is_window_active()
    }

    pub(super) fn apply_zoom(
        &mut self,
        action: ZoomAction,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if !self.zoom_ready(window) || self.buttons != 0 {
            return;
        }
        let Some(surface) = self.bounds.get() else {
            return;
        };
        let factor = match action {
            ZoomAction::In => STEP,
            ZoomAction::Out => 1. / STEP,
            ZoomAction::Fit => 0.,
        };
        if self.zoom.magnify(factor, surface, surface.area.center()) {
            cx.notify();
        }
    }

    pub(super) fn local_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let route = self
            .zoom
            .scroll
            .route(event, self.zoom.panning, Instant::now());
        if route == ScrollRoute::Remote {
            return false;
        }
        self.wheel = [0.; 2];
        cx.stop_propagation();
        window.prevent_default();
        if route == ScrollRoute::Zoom
            && self.zoom_ready(window)
            && !self.keyboard_menu
            && self.buttons == 0
            && let Some(surface) = self.bounds.get()
            && contains(surface.clip, event.position)
        {
            let delta = event.delta.pixel_delta(px(32.)).y / px(32.);
            let factor = STEP.powf(delta.clamp(-4., 4.));
            if self.zoom.magnify(factor, surface, event.position) {
                cx.notify();
            }
        }
        true
    }

    pub(super) fn pan_down(
        &mut self,
        event: &gpui::MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.zoom.panning {
            return false;
        }
        if self.zoom_ready(window) && !self.keyboard_menu && event.button == MouseButton::Left {
            window.focus(&self.focus);
            self.zoom.drag = Some(event.position);
        }
        window.prevent_default();
        cx.stop_propagation();
        true
    }

    fn pan_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(last) = self.zoom.drag.take()
            && event.dragging()
            && let Some(surface) = self.bounds.get()
        {
            self.zoom.drag = Some(event.position);
            if self.zoom.pan(surface, event.position - last) {
                cx.notify();
            }
            cx.stop_propagation();
        }
    }

    pub(super) fn pan_key(
        &mut self,
        key: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.zoom.panning
            || self.keyboard_menu
            || !self.zoom_ready(window)
            || !self.focus.is_focused(window)
            || key.modifiers.modified()
        {
            return false;
        }
        let delta = match key.key.as_str() {
            "left" => point(px(48.), px(0.)),
            "right" => point(px(-48.), px(0.)),
            "up" => point(px(0.), px(48.)),
            "down" => point(px(0.), px(-48.)),
            "escape" => {
                self.zoom.panning = false;
                self.zoom.end_drag();
                cx.notify();
                return true;
            }
            _ => return false,
        };
        if let Some(surface) = self.bounds.get()
            && self.zoom.pan(surface, delta)
        {
            cx.notify();
        }
        true
    }

    pub(super) fn zoom_controls(&self, cx: &mut Context<Self>) -> Div {
        let fit = self.zoom.scale == 1.;
        let label = if fit {
            t("Fit", "Vừa khung").to_owned()
        } else {
            format!("{:.0}%", self.zoom.scale * 100.)
        };
        let mut controls = div().flex().flex_shrink_0().items_center().gap_1();
        for (id, label, width, hint, action, disabled) in [
            (
                "rdp-zoom-out",
                "−".into(),
                28.,
                t("Zoom out · ⌘−", "Thu nhỏ · ⌘−"),
                ZoomAction::Out,
                fit,
            ),
            (
                "rdp-zoom-fit",
                label,
                78.,
                t(
                    "Fit the desktop in the window · ⌘0",
                    "Thu màn hình từ xa vừa cửa sổ · ⌘0",
                ),
                ZoomAction::Fit,
                fit,
            ),
            (
                "rdp-zoom-in",
                "+".into(),
                28.,
                t("Zoom in · ⌘+ or ⌘-scroll", "Phóng to · ⌘+ hoặc ⌘-cuộn"),
                ZoomAction::In,
                self.zoom.scale == MAX,
            ),
        ] {
            controls = controls.child(
                button(id, label, false)
                    .w(px(width))
                    .px_1()
                    .tooltip(move |_, cx| text_tooltip(hint, cx))
                    .when(disabled, |control| {
                        control.tab_stop(false).cursor_default().opacity(0.55)
                    })
                    .when(!disabled, |control| {
                        control.on_click(cx.listener(move |this, _, window, cx| {
                            this.apply_zoom(action, window, cx)
                        }))
                    }),
            );
        }
        controls.child(
            button("rdp-pan", t("Pan", "Di chuyển"), self.zoom.panning)
                .px_2()
                .whitespace_nowrap()
                .tooltip(move |_, cx| text_tooltip(
                    if fit {
                        t("Zoom in to pan the view", "Phóng to để di chuyển vùng xem")
                    } else {
                        t("Pan the local view by dragging or using the arrow keys. Press Esc to stop.", "Kéo hoặc dùng phím mũi tên để di chuyển vùng xem cục bộ. Nhấn Esc để dừng.")
                    },
                    cx,
                ))
                .when(fit, |control| control.tab_stop(false).cursor_default().opacity(0.55))
                .on_click(cx.listener(|this, _, window, cx| {
                    if this.zoom_ready(window) && this.zoom.scale > 1. {
                        this.release(window, cx);
                        if this.stage == Stage::Live {
                            this.zoom.panning = !this.zoom.panning;
                            this.options.dismiss_popover();
                            window.focus(&this.focus);
                            cx.notify();
                        }
                    }
                })),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Modifiers, ScrollDelta, size};

    fn at(x: f32, y: f32) -> Point<Pixels> {
        point(px(x), px(y))
    }

    fn area() -> Bounds<Pixels> {
        Bounds::new(at(20., 40.), size(px(800.), px(600.)))
    }

    fn frame() -> Size<DevicePixels> {
        size(DevicePixels(1600), DevicePixels(900))
    }

    fn surface(zoom: &Zoom, area: Bounds<Pixels>) -> Surface {
        Surface::new(area, area, frame(), zoom.picture(area, frame()), 2.)
    }

    #[test]
    fn fit_and_pan_map_only_the_visible_picture() {
        let mut zoom = Zoom::default();
        let fit = surface(&zoom, area());
        assert_eq!(fit.position(at(20., 114.9)), None);
        assert_eq!(fit.position(at(20., 115.)), Some((0, 0)));
        assert_eq!(fit.position(at(420., 340.)), Some((800, 450)));

        assert!(zoom.magnify(2., fit, at(420., 340.)));
        let enlarged = surface(&zoom, area());
        assert_eq!(enlarged.position(at(20., 40.)), Some((400, 150)));
        assert_eq!(enlarged.position(at(19.99, 40.)), None);
        assert_eq!(enlarged.position(at(820., 40.)), None);
        assert_eq!(enlarged.position(at(20., 640.)), None);

        assert!(zoom.pan(enlarged, at(5000., 5000.)));
        let near = surface(&zoom, area());
        assert_eq!(near.position(at(20., 40.)), Some((0, 0)));
        assert!(!zoom.pan(near, at(5000., 5000.)));
        assert!(zoom.pan(near, at(-5000., -5000.)));
        let far = surface(&zoom, area());
        assert_eq!(far.position(at(819.99, 639.99)), Some((1599, 899)));
    }

    #[test]
    fn zoom_keeps_a_visible_anchor_and_fit_clears_pan() {
        let mut zoom = Zoom::default();
        let anchor = at(270.25, 240.25);
        let fit = surface(&zoom, area());
        assert!(zoom.magnify(2., fit, anchor));
        let enlarged = surface(&zoom, area());
        assert_eq!(enlarged.position(anchor), fit.position(anchor));
        let bigger_area = Bounds::new(at(0., 0.), size(px(1200.), px(680.)));
        let bigger = surface(&zoom, bigger_area);
        assert_eq!(
            bigger.position(bigger_area.center()),
            enlarged.position(area().center())
        );

        zoom.panning = true;
        zoom.drag = Some(anchor);
        assert!(zoom.magnify(0., bigger, bigger_area.center()));
        assert!(!zoom.panning);
        assert_eq!(zoom.drag, None);
        assert_eq!(
            zoom.picture(bigger_area, frame()),
            ObjectFit::Contain.get_bounds(bigger_area, frame())
        );
    }

    #[test]
    fn zoom_is_bounded_and_pan_keeps_any_remaining_letterbox_centered() {
        let mut zoom = Zoom::default();
        let fit = surface(&zoom, area());
        assert!(zoom.magnify(STEP, fit, area().center()));
        let enlarged = surface(&zoom, area());
        assert!(!zoom.pan(enlarged, at(0., 500.)));
        assert!(zoom.magnify(100., enlarged, area().center()));
        assert_eq!(zoom.scale, MAX);
        assert!(!zoom.magnify(STEP, surface(&zoom, area()), area().center()));
    }

    #[test]
    fn pointer_uses_clipping_and_the_backing_pixel_snapped_image() {
        let clip = Bounds::new(at(11., 11.), size(px(5.), px(5.)));
        let picture = Bounds::new(at(10.3, 10.3), size(px(5.9), px(5.9)));
        let surface = Surface::new(
            clip,
            clip,
            size(DevicePixels(12), DevicePixels(12)),
            picture,
            2.,
        );
        assert_eq!(surface.position(at(10.9, 11.)), None);
        assert_eq!(surface.position(at(11., 11.)), Some((2, 2)));
        assert_eq!(surface.position(at(16., 16.)), None);
    }

    #[test]
    fn precise_command_scroll_and_its_unmodified_tail_never_become_remote_scroll() {
        let now = Instant::now();
        let mut scroll = LocalScroll::default();
        let mut event = ScrollWheelEvent {
            delta: ScrollDelta::Pixels(at(0., 3.)),
            touch_phase: TouchPhase::Started,
            modifiers: Modifiers {
                platform: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Zoom);
        event.modifiers.platform = false;
        event.touch_phase = TouchPhase::Ended;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Consume);
        event.touch_phase = TouchPhase::Moved;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Consume);
        assert_eq!(
            scroll.route(&event, false, now + SCROLL_IDLE),
            ScrollRoute::Remote
        );
        event.modifiers.platform = true;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Zoom);
        event.modifiers.platform = false;
        event.touch_phase = TouchPhase::Started;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Remote);
        assert_eq!(scroll.route(&event, true, now), ScrollRoute::Consume);
        event.delta = ScrollDelta::Lines(point(0., 1.));
        event.modifiers.platform = true;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Zoom);
        event.modifiers.platform = false;
        assert_eq!(scroll.route(&event, false, now), ScrollRoute::Remote);
    }

    #[test]
    fn zoom_shortcuts_leave_plain_keys_and_command_paste_alone() {
        let action = |key| shortcut(&Keystroke::parse(key).unwrap());
        assert_eq!(action("cmd-="), Some(ZoomAction::In));
        assert_eq!(action("cmd-+"), Some(ZoomAction::In));
        assert_eq!(action("cmd-shift-="), Some(ZoomAction::In));
        assert_eq!(action("cmd--"), Some(ZoomAction::Out));
        assert_eq!(action("cmd-0"), Some(ZoomAction::Fit));
        for untouched in ["0", "=", "ctrl-=", "cmd-alt-0", "cmd-v", "cmd-2"] {
            assert_eq!(action(untouched), None, "{untouched}");
        }
    }
}
