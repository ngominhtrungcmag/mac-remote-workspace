use std::io::{self, Write};
use std::process::ExitCode;

use ironrdp_graphics::rle::decompress_24_bpp;

const WIDTH: u32 = 480;
const HEIGHT: u32 = 270;
const STRIDE: u32 = WIDTH * 4;
const FRAME_COUNT: u32 = 4;
const MEGA_MEGA_COLOR_RUN: u8 = 0xF3;

fn card_color(x: u32, y: u32, marker: u32) -> [u8; 3] {
    const BARS: [[u8; 3]; 8] = [
        [231, 236, 230],
        [101, 224, 243],
        [209, 214, 71],
        [120, 184, 78],
        [220, 105, 188],
        [106, 108, 226],
        [206, 120, 76],
        [42, 42, 42],
    ];

    match y {
        0..=165 => BARS[(x / 60) as usize],
        166..=195 => [(x * 255 / (WIDTH - 1)) as u8; 3],
        _ if x.abs_diff(marker) <= 5 => [94, 228, 201],
        _ if (x / 12 + y / 12).is_multiple_of(2) => [35; 3],
        _ => [54; 3],
    }
}

fn compressed_card(index: u32) -> Vec<u8> {
    let marker = index * 96 + 96;
    let mut compressed = Vec::new();
    for y in (0..HEIGHT).rev() {
        let mut start = 0;
        while start < WIDTH {
            let [red, green, blue] = card_color(start, y, marker);
            let mut end = start + 1;
            while end < WIDTH && card_color(end, y, marker) == [red, green, blue] {
                end += 1;
            }
            compressed.push(MEGA_MEGA_COLOR_RUN);
            compressed.extend_from_slice(&((end - start) as u16).to_le_bytes());
            compressed.extend_from_slice(&[blue, green, red]);
            start = end;
        }
    }
    compressed
}

fn decode_frame(compressed: &[u8]) -> io::Result<Vec<u8>> {
    // IronRDP accepts short streams, so check that the fixture's color runs fill the bitmap.
    let (orders, trailing) = compressed.as_chunks::<6>();
    let remaining = orders.iter().try_fold(WIDTH * HEIGHT, |remaining, order| {
        let run = u32::from(u16::from_le_bytes([order[1], order[2]]));
        if order[0] != MEGA_MEGA_COLOR_RUN || run == 0 {
            return None;
        }
        remaining.checked_sub(run)
    });
    if !trailing.is_empty() || remaining != Some(0) {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let mut bgr = Vec::new();
    decompress_24_bpp(compressed, &mut bgr, WIDTH as usize, HEIGHT as usize)
        .map_err(|_| io::ErrorKind::InvalidData)?;
    if bgr.len() != (WIDTH * HEIGHT * 3) as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }

    let mut wire = Vec::with_capacity(17 + (STRIDE * HEIGHT) as usize);
    wire.extend_from_slice(&(13 + STRIDE * HEIGHT).to_be_bytes());
    wire.push(1);
    for word in [WIDTH, HEIGHT, STRIDE] {
        wire.extend_from_slice(&word.to_be_bytes());
    }
    let (rows, _) = bgr.as_chunks::<{ WIDTH as usize * 3 }>();
    for row in rows.iter().rev() {
        for pixel in row.as_chunks::<3>().0 {
            wire.extend_from_slice(&[pixel[0], pixel[1], pixel[2], 255]);
        }
    }
    Ok(wire)
}

fn replay(mut out: impl Write) -> io::Result<()> {
    for index in 0..FRAME_COUNT {
        out.write_all(&decode_frame(&compressed_card(index))?)?;
    }
    out.flush()
}

#[allow(unsafe_code, reason = "Isolated RDP helper live entry-point FFI")]
fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let mode = args.next();
    if args.next().is_some() {
        return ExitCode::FAILURE;
    }
    #[cfg(target_os = "macos")]
    if mode.as_deref() == Some(std::ffi::OsStr::new("--live")) {
        unsafe extern "C" {
            fn rw_live() -> std::ffi::c_int;
        }
        // SAFETY: process entry point with exclusive use of stdin/stdout, no borrowed pointers.
        return if unsafe { rw_live() } == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        };
    }
    if !mode.is_some_and(|arg| arg == "--offline-replay") {
        return ExitCode::FAILURE;
    }

    match replay(io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_malformed_color_runs() {
        let mut compressed = compressed_card(0);
        assert!(decode_frame(&compressed[..compressed.len() - 1]).is_err());
        assert!(decode_frame(&compressed[..compressed.len() - 6]).is_err());

        compressed.extend_from_slice(&[MEGA_MEGA_COLOR_RUN, 1, 0, 0, 0, 0]);
        assert!(decode_frame(&compressed).is_err());
        compressed.truncate(compressed.len() - 6);
        let opcode = compressed[0];
        compressed[0] = 0xff;
        assert!(decode_frame(&compressed).is_err());
        compressed[0] = opcode;
        compressed[1..3].fill(0);
        assert!(decode_frame(&compressed).is_err());
    }
}
