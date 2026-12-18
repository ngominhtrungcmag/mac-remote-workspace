//! Synthetic wire fixtures for offline replay tests.

/// Builds four complete BGRA records. The last has the same payload length
/// as the first three, but its width and height are swapped.
pub fn replay_with_swapped_last_dimensions() -> Vec<u8> {
    const WIDTH: u32 = 480;
    const HEIGHT: u32 = 270;
    const PIXEL_BYTES: u32 = WIDTH * HEIGHT * 4;
    const BODY_BYTES: u32 = 13 + PIXEL_BYTES;
    let mut bytes = Vec::with_capacity(4 * (4 + BODY_BYTES as usize));
    for (width, height) in [(WIDTH, HEIGHT); 3].into_iter().chain([(HEIGHT, WIDTH)]) {
        bytes.extend_from_slice(&BODY_BYTES.to_be_bytes());
        bytes.push(1);
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&(width * 4).to_be_bytes());
        bytes.resize(bytes.len() + PIXEL_BYTES as usize, 0);
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::Frame;

    #[test]
    fn swapped_dimensions_pass_codec_and_preserve_replay_record_boundaries() {
        const RECORD_BYTES: usize = 17 + 480 * 270 * 4;
        let bytes = replay_with_swapped_last_dimensions();
        let (records, remainder) = bytes.as_chunks::<RECORD_BYTES>();
        assert!(remainder.is_empty());
        let dimensions: Vec<_> = records
            .iter()
            .map(|record| {
                let frame = Frame::decode(record).unwrap();
                (frame.width(), frame.height())
            })
            .collect();
        assert_eq!(dimensions, [(480, 270), (480, 270), (480, 270), (270, 480)]);
    }
}
