//! Offline subset of the Swift RDP helper wire format (raw BGRA frames).

use std::fmt;

const HEADER_BYTES: usize = 17;
const MAX_BODY_BYTES: usize = 160 << 20;
const MAX_DIMENSION: u32 = 8192;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    Header,
    Length,
    Dimensions,
    Stride,
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Header => "Invalid raw frame header",
            Self::Length => "Invalid raw frame length",
            Self::Dimensions => "Invalid raw frame dimensions",
            Self::Stride => "Invalid raw frame row stride",
        })
    }
}

impl std::error::Error for FrameError {}

pub struct Frame<'a> {
    width: u32,
    height: u32,
    stride: usize,
    pixels: &'a [u8],
}

impl<'a> Frame<'a> {
    pub fn decode(bytes: &'a [u8]) -> Result<Self, FrameError> {
        if bytes.len() < HEADER_BYTES || bytes[4] != 1 {
            return Err(FrameError::Header);
        }
        let word = |offset| u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap());
        let body_len = word(0) as usize;
        if body_len > MAX_BODY_BYTES || bytes.len() - 4 != body_len {
            return Err(FrameError::Length);
        }
        let width = word(5);
        let height = word(9);
        if !(1..=MAX_DIMENSION).contains(&width) || !(1..=MAX_DIMENSION).contains(&height) {
            return Err(FrameError::Dimensions);
        }
        let stride = word(13) as usize;
        if stride < width as usize * 4 {
            return Err(FrameError::Stride);
        }
        let pixels = &bytes[HEADER_BYTES..];
        if stride.checked_mul(height as usize) != Some(pixels.len()) {
            return Err(FrameError::Length);
        }
        Ok(Self {
            width,
            height,
            stride,
            pixels,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn packed_bgra(&self) -> Vec<u8> {
        let row_bytes = self.width as usize * 4;
        let mut packed = Vec::with_capacity(row_bytes * self.height as usize);
        for row in self.pixels.chunks_exact(self.stride) {
            packed.extend_from_slice(&row[..row_bytes]);
        }
        packed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_swift_frame_header_and_removes_padding() {
        let bytes = [
            0, 0, 0, 29, 1, 0, 0, 0, 1, 0, 0, 0, 2, 0, 0, 0, 8, 1, 2, 3, 255, 9, 9, 9, 9, 4, 5, 6,
            255, 9, 9, 9, 9,
        ];
        let frame = Frame::decode(&bytes).unwrap();
        assert_eq!((frame.width(), frame.height()), (1, 2));
        assert_eq!(frame.packed_bgra(), [1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn rejects_malformed_frames() {
        let valid = vec![
            0, 0, 0, 17, 1, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0, 4, 1, 2, 3, 255,
        ];
        for (offset, value, error) in [
            (0, u32::MAX, FrameError::Length),
            (5, 0, FrameError::Dimensions),
            (5, MAX_DIMENSION + 1, FrameError::Dimensions),
            (9, 0, FrameError::Dimensions),
            (9, MAX_DIMENSION + 1, FrameError::Dimensions),
            (13, 3, FrameError::Stride),
            (13, u32::MAX, FrameError::Length),
        ] {
            let mut bytes = valid.clone();
            bytes[offset..offset + 4].copy_from_slice(&value.to_be_bytes());
            assert_eq!(Frame::decode(&bytes).err(), Some(error));
        }
        assert_eq!(Frame::decode(&valid[..16]).err(), Some(FrameError::Header));
        assert_eq!(
            Frame::decode(&valid[..valid.len() - 1]).err(),
            Some(FrameError::Length)
        );
        let mut trailing = valid;
        trailing.push(0);
        assert_eq!(Frame::decode(&trailing).err(), Some(FrameError::Length));
        trailing[4] = 0;
        assert_eq!(Frame::decode(&trailing).err(), Some(FrameError::Header));
    }

    #[test]
    fn accepts_each_dimension_at_its_limit() {
        for (width, height) in [(MAX_DIMENSION, 1), (1, MAX_DIMENSION)] {
            let stride = width * 4;
            let mut bytes = Vec::new();
            bytes.extend_from_slice(&(13 + stride * height).to_be_bytes());
            bytes.push(1);
            for word in [width, height, stride] {
                bytes.extend_from_slice(&word.to_be_bytes());
            }
            bytes.resize(HEADER_BYTES + (stride * height) as usize, 0);
            let frame = Frame::decode(&bytes).unwrap();
            assert_eq!((frame.width(), frame.height()), (width, height));
            assert_eq!(frame.packed_bgra().len(), (stride * height) as usize);
        }
    }
}
