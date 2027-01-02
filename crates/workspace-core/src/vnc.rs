//! Offline RFB 3.8 fixture decoder. No network/session/authentication authority.
//! The negotiation probe rejects every security offer: TLS/SSH identity and
//! authentication are not implemented. Frame parsing is independently testable.
use std::fmt;

pub const MAX_DIMENSION: u16 = 4096;
pub const MAX_PIXEL_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_RECTANGLES: usize = 64;
pub const MAX_UPDATE_BYTES: usize = 4 + MAX_RECTANGLES * 12 + MAX_PIXEL_BYTES;
const MAX_NAME_BYTES: usize = 1024;
const MAX_FAILURE_BYTES: usize = 1024;
const MAX_SECURITY_TYPES: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RfbError {
    Version,
    Truncated,
    TrailingData,
    Limit,
    Dimensions,
    PixelFormat,
    SecurityRejected,
    SecureTransportNotImplemented,
    SecurityOffer,
    MessageType,
    Encoding,
    Allocation,
    GeometryMismatch,
}

impl fmt::Display for RfbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Version => "Unsupported RFB version",
            Self::Truncated => "Incomplete RFB message",
            Self::TrailingData => "Unexpected RFB message bytes",
            Self::Limit => "RFB resource limit exceeded",
            Self::Dimensions => "Invalid framebuffer or rectangle size",
            Self::PixelFormat => "Unsupported RFB pixel format",
            Self::SecurityRejected => "RFB security offer rejected",
            Self::SecureTransportNotImplemented => "Secure VNC transport is not implemented",
            Self::SecurityOffer => "Invalid RFB security offer",
            Self::MessageType => "Unsupported RFB message",
            Self::Encoding => "Unsupported RFB rectangle encoding",
            Self::Allocation => "Could not allocate bounded framebuffer",
            Self::GeometryMismatch => "Framebuffer geometry or format changed",
        })
    }
}
impl std::error::Error for RfbError {}

struct Cursor<'a>(&'a [u8]);
impl<'a> Cursor<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8], RfbError> {
        if len > self.0.len() {
            return Err(RfbError::Truncated);
        }
        let (value, rest) = self.0.split_at(len);
        self.0 = rest;
        Ok(value)
    }
    fn u8(&mut self) -> Result<u8, RfbError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, RfbError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> Result<u32, RfbError> {
        let b = self.take(4)?;
        Ok(u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn finish(self) -> Result<(), RfbError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(RfbError::TrailingData)
        }
    }
}

/// The only parsed version. No downgrade/fallback and no outbound response.
pub fn validate_version(bytes: &[u8]) -> Result<(), RfbError> {
    if bytes == b"RFB 003.008\n" {
        Ok(())
    } else {
        Err(RfbError::Version)
    }
}

/// Inspect a complete RFB 3.8 security offer. Always fail closed: even an
/// advertised secure extension is not proof of encryption or peer identity.
/// No security selection or credential bytes are returned.
pub fn reject_security_offer(bytes: &[u8]) -> RfbError {
    fn inspect(bytes: &[u8]) -> Result<RfbError, RfbError> {
        if bytes.len() > 5 + MAX_FAILURE_BYTES {
            return Err(RfbError::Limit);
        }
        let mut cursor = Cursor(bytes);
        let count = usize::from(cursor.u8()?);
        if count == 0 {
            let length = cursor.u32()? as usize;
            if length > MAX_FAILURE_BYTES {
                return Err(RfbError::Limit);
            }
            cursor.take(length)?; // untrusted failure text never surfaced
            cursor.finish()?;
            return Ok(RfbError::SecurityRejected);
        }
        if count > MAX_SECURITY_TYPES {
            return Err(RfbError::Limit);
        }
        let types = cursor.take(count)?;
        cursor.finish()?;
        let mut seen = [false; 256];
        for &kind in types {
            if kind == 0 || seen[kind as usize] {
                return Err(RfbError::SecurityOffer);
            }
            seen[kind as usize] = true;
        }
        // IANA 18 TLS, 19 VeNCrypt, 23 Secure Tunnel, 24 Integrated SSH.
        // These are recognized labels, not implemented/verified protocols.
        Ok(
            if types.iter().any(|kind| matches!(kind, 18 | 19 | 23 | 24)) {
                RfbError::SecureTransportNotImplemented
            } else {
                RfbError::SecurityRejected
            },
        )
    }
    match inspect(bytes) {
        Ok(reason) | Err(reason) => reason,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Dimensions {
    width: u16,
    height: u16,
}

impl Dimensions {
    fn new(width: u16, height: u16) -> Result<Self, RfbError> {
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(RfbError::Dimensions);
        }
        let dimension = Self { width, height };
        if dimension.bytes()? > MAX_PIXEL_BYTES {
            return Err(RfbError::Limit);
        }
        Ok(dimension)
    }
    fn bytes(self) -> Result<usize, RfbError> {
        usize::from(self.width)
            .checked_mul(usize::from(self.height))
            .and_then(|n| n.checked_mul(4))
            .ok_or(RfbError::Limit)
    }
}

/// Parsed offline ServerInit: only fixed RGB888 (32 bpp, 24 depth, shifts
/// 16/8/0) in either byte order. The name is bounded and deliberately discarded.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ServerInit {
    dimensions: Dimensions,
    big_endian: bool,
}

impl ServerInit {
    pub fn decode(bytes: &[u8]) -> Result<Self, RfbError> {
        if bytes.len() > 24 + MAX_NAME_BYTES {
            return Err(RfbError::Limit);
        }
        let mut cursor = Cursor(bytes);
        let dimensions = Dimensions::new(cursor.u16()?, cursor.u16()?)?;
        let format = cursor.take(16)?;
        if format[0] != 32
            || format[1] != 24
            || format[2] > 1
            || format[3] != 1
            || format[4..13] != [0, 255, 0, 255, 0, 255, 16, 8, 0]
        {
            return Err(RfbError::PixelFormat);
        }
        let name_len = cursor.u32()? as usize;
        if name_len > MAX_NAME_BYTES {
            return Err(RfbError::Limit);
        }
        cursor.take(name_len)?;
        cursor.finish()?;
        Ok(Self {
            dimensions,
            big_endian: format[2] == 1,
        })
    }

    pub fn width(self) -> u16 {
        self.dimensions.width
    }
    pub fn height(self) -> u16 {
        self.dimensions.height
    }
    pub fn contains_point(self, x: u16, y: u16) -> bool {
        x < self.width() && y < self.height()
    }
    pub fn pixel_bytes(self) -> usize {
        // Dimensions constructor already validates this multiplication.
        usize::from(self.width()) * usize::from(self.height()) * 4
    }
}

struct Rectangle<'a> {
    x: u16,
    y: u16,
    size: Dimensions,
    pixels: &'a [u8],
}

/// Complete offline FramebufferUpdate. Borrows pixel data; metadata allocation
/// is capped (64 rectangles). No framebuffer mutation until all bytes validate.
pub struct RawUpdate<'a> {
    init: ServerInit,
    rectangles: Vec<Rectangle<'a>>,
}

impl<'a> RawUpdate<'a> {
    pub fn decode(init: ServerInit, bytes: &'a [u8]) -> Result<Self, RfbError> {
        if bytes.len() > MAX_UPDATE_BYTES {
            return Err(RfbError::Limit);
        }
        let mut cursor = Cursor(bytes);
        if cursor.u8()? != 0 {
            return Err(RfbError::MessageType);
        }
        cursor.u8()?; // RFC padding ignored
        let count = usize::from(cursor.u16()?);
        if count > MAX_RECTANGLES {
            return Err(RfbError::Limit);
        }
        let mut rectangles = Vec::new();
        rectangles
            .try_reserve_exact(count)
            .map_err(|_| RfbError::Allocation)?;
        let mut pixel_total = 0usize;
        for _ in 0..count {
            let x = cursor.u16()?;
            let y = cursor.u16()?;
            let size = Dimensions::new(cursor.u16()?, cursor.u16()?)?;
            if x.checked_add(size.width)
                .is_none_or(|right| right > init.width())
                || y.checked_add(size.height)
                    .is_none_or(|bottom| bottom > init.height())
            {
                return Err(RfbError::Dimensions);
            }
            if cursor.u32()? != 0 {
                return Err(RfbError::Encoding); // only Raw, no pseudo/compression
            }
            let pixel_bytes = size.bytes()?;
            pixel_total = pixel_total
                .checked_add(pixel_bytes)
                .ok_or(RfbError::Limit)?;
            if pixel_total > MAX_PIXEL_BYTES {
                return Err(RfbError::Limit);
            }
            rectangles.push(Rectangle {
                x,
                y,
                size,
                pixels: cursor.take(pixel_bytes)?,
            });
        }
        cursor.finish()?;
        Ok(Self { init, rectangles })
    }
    pub fn rectangle_count(&self) -> usize {
        self.rectangles.len()
    }
}

/// A private-owned opaque BGRA framebuffer. No graphics/native I/O.
/// Allocation only from validated ServerInit with fixed 32 MiB pixel ceiling.
pub struct Framebuffer {
    init: ServerInit,
    pixels: Vec<u8>,
}
impl Framebuffer {
    pub fn new(init: ServerInit) -> Result<Self, RfbError> {
        let len = init.pixel_bytes();
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(len)
            .map_err(|_| RfbError::Allocation)?;
        pixels.resize(len, 0);
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        Ok(Self { init, pixels })
    }
    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }
    /// Exact dimensions and pixel format required. Rectangles are composited
    /// in wire order; overlapping rectangles update earlier pixels.
    pub fn apply(&mut self, update: &RawUpdate<'_>) -> Result<(), RfbError> {
        if update.init != self.init {
            return Err(RfbError::GeometryMismatch);
        }
        let stride = usize::from(self.init.width()) * 4;
        for rect in &update.rectangles {
            let row_len = usize::from(rect.size.width) * 4;
            for (index, row) in rect.pixels.chunks_exact(row_len).enumerate() {
                let start = (usize::from(rect.y) + index) * stride + usize::from(rect.x) * 4;
                for (dst, src) in self.pixels[start..start + row_len]
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(row.as_chunks::<4>().0)
                {
                    if self.init.big_endian {
                        dst.copy_from_slice(&[src[3], src[2], src[1], 255]);
                    } else {
                        dst.copy_from_slice(&[src[0], src[1], src[2], 255]);
                    }
                }
            }
        }
        Ok(())
    }
}
