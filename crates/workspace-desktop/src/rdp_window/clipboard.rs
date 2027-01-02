use super::*;
use crate::rdp_session::{dib_layout, valid_clipboard};
use std::{io::Cursor, time::Instant};
use zeroize::Zeroizing;

// GPUI doesn't expose changeCount and its generic reader copies arbitrary images
// even when asking for text. Only request one bounded representation, on the UI thread.
#[allow(unsafe_code, reason = "Bounded main-thread macOS pasteboard bridge")]
mod pasteboard {
    use std::ffi::{c_char, c_void};
    type Id = *mut c_void;
    #[link(name = "objc")]
    unsafe extern "C" {
        fn objc_getClass(name: *const c_char) -> Id;
        fn sel_registerName(name: *const c_char) -> Id;
        fn objc_msgSend();
    }
    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSPasteboardTypeString: Id;
        static NSPasteboardTypePNG: Id;
        static NSPasteboardTypeTIFF: Id;
    }
    fn board() -> Id {
        // SAFETY: +[NSPasteboard generalPasteboard] returns a borrowed object.
        unsafe {
            let send: unsafe extern "C" fn(Id, Id) -> Id =
                std::mem::transmute(objc_msgSend as *const ());
            send(
                objc_getClass(c"NSPasteboard".as_ptr()),
                sel_registerName(c"generalPasteboard".as_ptr()),
            )
        }
    }
    pub fn count() -> isize {
        // SAFETY: -changeCount returns NSInteger on both supported 64-bit targets.
        unsafe {
            let send: unsafe extern "C" fn(Id, Id) -> isize =
                std::mem::transmute(objc_msgSend as *const ());
            send(board(), sel_registerName(c"changeCount".as_ptr()))
        }
    }
    pub fn read(image: bool) -> Option<Vec<u8>> {
        // SAFETY: selectors match NSPasteboard and NSData signatures. Copy before
        // the autorelease pool drains; no object or borrowed slice escapes.
        unsafe {
            let get: unsafe extern "C" fn(Id, Id, Id) -> Id =
                std::mem::transmute(objc_msgSend as *const ());
            let len: unsafe extern "C" fn(Id, Id) -> usize =
                std::mem::transmute(objc_msgSend as *const ());
            let bytes: unsafe extern "C" fn(Id, Id) -> *const u8 =
                std::mem::transmute(objc_msgSend as *const ());
            let pb = board();
            let selector = sel_registerName(c"dataForType:".as_ptr());
            let mut data = get(
                pb,
                selector,
                if image {
                    NSPasteboardTypePNG
                } else {
                    NSPasteboardTypeString
                },
            );
            if image && data.is_null() {
                data = get(pb, selector, NSPasteboardTypeTIFF);
            }
            if data.is_null() {
                return None;
            }
            let n = len(data, sel_registerName(c"length".as_ptr()));
            if n == 0 || n > if image { 12 * 1024 * 1024 } else { 65536 } {
                return None;
            }
            let p = bytes(data, sel_registerName(c"bytes".as_ptr()));
            if p.is_null() {
                return None;
            }
            Some(std::slice::from_raw_parts(p, n).to_vec())
        }
    }
}

fn to_dib(data: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
    use image::ImageDecoder;
    let format = image::guess_format(data).ok()?;
    if !matches!(format, image::ImageFormat::Png | image::ImageFormat::Tiff) {
        return None;
    }
    let mut reader = image::ImageReader::with_format(Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0
        || h == 0
        || w > 4096
        || h > 4096
        || w * h > 2_097_152
        || decoder.total_bytes() > 16 * 1024 * 1024
    {
        return None;
    }
    let decoded = image::DynamicImage::from_decoder(decoder).ok()?;
    let mut dib = Zeroizing::new(vec![0; 40]);
    dib[0] = 40;
    dib[4..8].copy_from_slice(&w.to_le_bytes());
    dib[8..12].copy_from_slice(&h.to_le_bytes());
    dib[12] = 1;
    dib[14] = 32;
    dib[20..24].copy_from_slice(&(w * h * 4).to_le_bytes());
    dib.reserve((w * h * 4) as usize);
    // Flatten alpha against white; never send hidden RGB values or metadata.
    for row in decoded.into_rgba8().rows().rev() {
        for pixel in row {
            let [r, g, b, a] = pixel.0;
            let flatten = |c: u8| 255 - (((255 - c) as u16 * a as u16) / 255) as u8;
            dib.extend_from_slice(&[flatten(b), flatten(g), flatten(r), 0]);
        }
    }
    Some(dib)
}

fn to_png(data: &[u8]) -> Option<Vec<u8>> {
    let (w, h, bpp, top_down) = dib_layout(data)?;
    let stride = (w * bpp).next_multiple_of(4);
    let mut rgb = Zeroizing::new(Vec::with_capacity(w * h * 3));
    for y in 0..h {
        let start = 40 + (if top_down { y } else { h - 1 - y }) * stride;
        for p in data[start..start + w * bpp].chunks_exact(bpp) {
            rgb.extend_from_slice(&[p[2], p[1], p[0]]);
        }
    }
    let mut png = Cursor::new(Vec::new());
    image::write_buffer_with_format(
        &mut png,
        &rgb,
        w as u32,
        h as u32,
        image::ColorType::Rgb8,
        image::ImageFormat::Png,
    )
    .ok()?;
    Some(png.into_inner())
}

#[derive(Default)]
pub(super) struct Clipboard {
    pub(super) auto: bool,
    timer: Option<Task<()>>,
    conversion: Option<Task<()>>,
    epoch: u32,
    baseline: Option<isize>,
    offered: bool,
    fetch: Option<Fetch>,
    watchdog: Option<Task<()>>,
    note: Option<&'static str>,
}

struct Fetch {
    image: bool,
    epoch: u32,
    count: isize,
    start: Instant,
}

impl Clipboard {
    pub(super) fn detach(&mut self) {
        // Deactivation already invalidated the epoch. Keep any outstanding
        // response slot until drained, even when the owning window changes.
        self.auto = false;
        self.timer = None;
        self.watchdog = None;
    }
    fn observe(&mut self, count: isize) -> Option<bool> {
        self.baseline
            .replace(count)
            .map(|previous| previous != count)
    }
    fn suspend(&mut self) -> bool {
        self.epoch = self.epoch.wrapping_add(1);
        self.conversion = None;
        self.note = None;
        // Keep the outstanding response slot until drained: CLIPRDR has no request IDs.
        let watching = self.baseline.take().is_some();
        std::mem::take(&mut self.offered) || watching || self.fetch.is_some()
    }
    fn watching(&self, id: u32) -> bool {
        self.auto && self.epoch == id && self.baseline.is_some()
    }
    fn current(&self, fetch: &Fetch, count: isize) -> bool {
        self.epoch == fetch.epoch
            && fetch.count == count
            && fetch.start.elapsed() < Duration::from_secs(8)
    }
}

impl Desktop {
    fn clipboard_ready(&self, window: &Window) -> bool {
        self.options.flags & 1 != 0 && self.input_ready(window) && self.focus.is_focused(window)
    }

    pub(super) fn suspend_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.options.clipboard.suspend() && self.stage == Stage::Live {
            self.send(RemoteInput::SuspendClipboard, window, cx);
        }
    }

    fn tick_clipboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.options.clipboard.auto {
            return;
        }
        if !self.clipboard_ready(window) {
            if self.options.clipboard.baseline.is_some() {
                self.suspend_clipboard(window, cx);
            }
            return;
        }
        let count = pasteboard::count();
        let clip = &mut self.options.clipboard;
        match clip.observe(count) {
            None => {
                let epoch = clip.epoch;
                self.send(RemoteInput::WatchClipboard(epoch), window, cx);
            }
            Some(true) => self.publish_text(count, true, window, cx),
            _ => (),
        }
    }

    fn publish_text(
        &mut self,
        count: isize,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = pasteboard::read(false).map(Zeroizing::new);
        let text = text
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok())
            .filter(|s| valid_clipboard(s));
        if let Some(text) = text
            && pasteboard::count() == count
        {
            if !self.send(
                RemoteInput::Publish(Zeroizing::new(text.to_owned())),
                window,
                cx,
            ) {
                return;
            }
            self.options.clipboard.offered = true;
            if let Some(last) = &mut self.options.clipboard.baseline {
                *last = count;
            }
            if !auto {
                self.options.clipboard.note = Some(t("Text offered", "Đã gửi văn bản"));
            }
        } else if !auto {
            self.options.clipboard.note = Some(t("Text only, max 64 KiB", "Chỉ văn bản ≤ 64 KiB"));
        }
    }

    fn request_clipboard(
        &mut self,
        image: bool,
        auto: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let clip = &self.options.clipboard;
        let count = pasteboard::count();
        if clip.fetch.is_some()
            || clip.conversion.is_some()
            || (auto && clip.baseline != Some(count))
        {
            return;
        }
        let fetch = Fetch {
            image,
            epoch: clip.epoch,
            count,
            start: Instant::now(),
        };
        if self.send(
            if image {
                RemoteInput::FetchImage
            } else {
                RemoteInput::Fetch
            },
            window,
            cx,
        ) {
            self.options.clipboard.fetch = Some(fetch);
            // A stalled helper may never start its own wire timeout. Keep the
            // response slot reserved until it drains, even after UI expiry.
            self.options.clipboard.watchdog = Some(cx.spawn_in(window, async move |view, cx| {
                cx.background_executor().timer(Duration::from_secs(8)).await;
                let _ = view.update_in(cx, |this, window, cx| {
                    if this.clipboard_ready(window)
                        && let Some(fetch) = &this.options.clipboard.fetch
                        && fetch.epoch == this.options.clipboard.epoch
                        && fetch.start.elapsed() >= Duration::from_secs(8)
                    {
                        this.suspend_clipboard(window, cx);
                        this.options.clipboard.note =
                            Some(t("Clipboard timed out", "Hết thời gian chờ bảng nhớ"));
                        cx.notify();
                    }
                });
            }));
            if !auto {
                self.options.clipboard.note = Some(t("Requesting…", "Đang nhận…"));
            }
        }
    }

    fn convert_image(
        &mut self,
        fetch: Fetch,
        data: Zeroizing<Vec<u8>>,
        send: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.options.clipboard.note = Some(t("Converting…", "Đang chuyển đổi…"));
        let work = cx.background_executor().spawn(async move {
            if send {
                to_dib(&data)
            } else {
                to_png(&data).map(Zeroizing::new)
            }
        });
        self.options.clipboard.conversion = Some(cx.spawn_in(window, async move |view, cx| {
            let result = smol::future::or(work, async {
                smol::Timer::after(Duration::from_secs(5)).await;
                None
            })
            .await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.options.clipboard.conversion = None;
                this.options.clipboard.note = Some(t(
                    "No compatible image (max 2 MP)",
                    "Không có ảnh phù hợp (tối đa 2 MP)",
                ));
                if this.clipboard_ready(window)
                    && this.options.clipboard.current(&fetch, pasteboard::count())
                    && let Some(mut bytes) = result
                {
                    if send {
                        if this.send(RemoteInput::PublishImage(bytes), window, cx) {
                            this.options.clipboard.offered = true;
                            this.options.clipboard.note = Some(t("Image offered", "Đã gửi ảnh"));
                        }
                    } else {
                        let image = gpui::Image::from_bytes(
                            gpui::ImageFormat::Png,
                            std::mem::take(&mut *bytes),
                        );
                        cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
                        this.copied();
                    }
                }
                cx.notify();
            });
        }));
    }

    fn copied(&mut self) {
        // Consume our own pasteboard write so that the next tick cannot echo it.
        if let Some(last) = &mut self.options.clipboard.baseline {
            *last = pasteboard::count();
        }
        self.options.clipboard.note = Some(t("Copied to Mac", "Đã chép vào Mac"));
    }

    pub(super) fn clipboard_event(
        &mut self,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Event::ClipboardChanged(id) = event {
            if self.clipboard_ready(window) && self.options.clipboard.watching(id) {
                self.request_clipboard(false, true, window, cx);
            }
            return;
        }
        let Some(fetch) = self.options.clipboard.fetch.take() else {
            return;
        };
        self.options.clipboard.watchdog = None;
        if !self.clipboard_ready(window) || self.options.clipboard.epoch != fetch.epoch {
            return;
        }
        self.options.clipboard.note = Some(t("Nothing copied", "Chưa sao chép"));
        if !self.options.clipboard.current(&fetch, pasteboard::count()) {
            return;
        }
        match event {
            Event::Clipboard(text) if !fetch.image && valid_clipboard(&text) => {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.to_string()));
                self.copied();
            }
            Event::ClipboardImage(data) if fetch.image && !data.is_empty() => {
                self.convert_image(fetch, data, false, window, cx)
            }
            _ => (),
        }
    }

    pub(super) fn clipboard_bar(&self, mut row: Div, cx: &mut Context<Self>) -> Div {
        let sync = button("rdp-sync", t("Auto text ↔", "Tự đồng bộ chữ ↔"), self.options.clipboard.auto)
            .tooltip(|_, cx| {
                text_tooltip(t(
                    "Share new text both ways while focused, including sensitive text (64 KiB max). Images stay manual.",
                    "Tự chép văn bản mới hai chiều khi có tiêu điểm, kể cả nội dung nhạy cảm (≤ 64 KiB). Ảnh chỉ chép thủ công.",
                ), cx)
            });
        row = row.child(sync.on_click(cx.listener(|this, _, window, cx| {
            this.options.dismiss_popover();
            window.focus(&this.focus);
            if !this.clipboard_ready(window) {
                return;
            }
            let enable = !this.options.clipboard.auto;
            this.suspend_clipboard(window, cx);
            if !this.clipboard_ready(window) {
                return;
            }
            this.options.clipboard.auto = enable;
            this.options.clipboard.timer = None;
            if enable {
                this.tick_clipboard(window, cx);
                if !this.options.clipboard.auto {
                    return;
                }
                this.options.clipboard.timer = Some(cx.spawn_in(window, async move |view, cx| {
                    loop {
                        cx.background_executor()
                            .timer(Duration::from_millis(300))
                            .await;
                        if view
                            .update_in(cx, |this, window, cx| this.tick_clipboard(window, cx))
                            .is_err()
                        {
                            break;
                        }
                    }
                }));
            }
            cx.notify();
        })));
        for (id, label, image, send) in [
            (
                "rdp-publish",
                t("Mac → PC text", "Văn bản Mac → PC"),
                false,
                true,
            ),
            (
                "rdp-fetch",
                t("PC → Mac text", "Văn bản PC → Mac"),
                false,
                false,
            ),
            (
                "rdp-image-out",
                t("Mac → PC image", "Ảnh Mac → PC"),
                true,
                true,
            ),
            (
                "rdp-image-in",
                t("PC → Mac image", "Ảnh PC → Mac"),
                true,
                false,
            ),
        ] {
            row = row.child(button(id, label, false).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.options.dismiss_popover();
                    window.focus(&this.focus);
                    if !this.clipboard_ready(window)
                        || this.options.clipboard.conversion.is_some()
                        || this.options.clipboard.fetch.is_some()
                    {
                        return;
                    }
                    if !send {
                        this.request_clipboard(image, false, window, cx);
                    } else if image {
                        let fetch = Fetch {
                            image,
                            epoch: this.options.clipboard.epoch,
                            count: pasteboard::count(),
                            start: Instant::now(),
                        };
                        if let Some(data) = pasteboard::read(true) {
                            this.convert_image(fetch, Zeroizing::new(data), true, window, cx);
                        } else {
                            this.options.clipboard.note = Some(t(
                                "Copy a PNG or TIFF first",
                                "Hãy chép PNG hoặc TIFF trước",
                            ));
                        }
                    } else {
                        this.publish_text(pasteboard::count(), false, window, cx);
                    }
                    cx.notify();
                },
            )));
        }
        row.when_some(self.options.clipboard.note, |row, note| row.child(note))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opt_in_resume_and_self_writes_are_baselines_only() {
        let mut clip = Clipboard::default();
        assert!(!clip.watching(0));
        clip.auto = true;
        assert_eq!(clip.observe(12), None);
        assert_eq!(clip.observe(12), Some(false));
        assert_eq!(clip.observe(13), Some(true));
        clip.baseline = Some(14);
        assert_eq!(clip.observe(14), Some(false));
        let pending = Fetch {
            epoch: 0,
            image: false,
            count: 14,
            start: Instant::now(),
        };
        assert!(clip.current(&pending, 14));
        assert!(!clip.current(&pending, 15));
        assert!(clip.suspend());
        assert!(!clip.current(&pending, 14));
        assert_eq!(clip.observe(20), None);
        assert!(!clip.watching(0));
        assert!(clip.watching(1));
        let expired = Fetch {
            epoch: 1,
            start: Instant::now() - Duration::from_secs(9),
            ..pending
        };
        assert!(!clip.current(&expired, 14));
    }

    #[test]
    fn top_down_padded_bgr_converts_to_bottom_up_bgrx_without_padding_leak() {
        let mut data = vec![0u8; 40];
        data[0] = 40;
        data[4] = 1;
        data[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        data[12] = 1;
        data[14] = 24;
        data.extend_from_slice(&[1, 2, 3, 99, 4, 5, 6, 99]);
        let png = to_png(&data).unwrap();
        assert_eq!(&to_dib(&png).unwrap()[40..], &[4, 5, 6, 0, 1, 2, 3, 0]);
        for i in [0, 4, 8, 12, 14, 16, 20, 32, 36] {
            let mut invalid = data.clone();
            invalid[i] ^= 64;
            assert!(to_png(&invalid).is_none());
        }
        assert!(to_png(&data[..47]).is_none());
        data.push(0);
        assert!(to_png(&data).is_none());
        assert!(to_dib(b"invalid").is_none());
    }
}
