//! Opt-in fixed-size synthetic resource probe; not a production PTY.
//! Compare the previous direct parser path with the exact current filter.
#[path = "../src/terminal/output.rs"]
mod output;

fn main() -> Result<(), &'static str> {
    let direct = match std::env::args().nth(1).as_deref() {
        Some("direct") => true,
        Some("filtered") => false,
        _ => return Err("Use direct or filtered (64 MiB synthetic OSC only)."),
    };
    let mut parser = vt100::Parser::new(4, 40, 0);
    let mut filter = output::Filter::default();
    let mut process = |data: &[u8]| {
        if direct {
            parser.process(data);
        } else {
            filter.process(&mut parser, data);
        }
    };
    process(b"visible\x1b]52;c;");
    let payload = [b'x'; 4096];
    for _ in 0..16_384 {
        process(&payload);
    }
    process(b"\x07end");
    assert_eq!(parser.screen().contents(), "visibleend");
    Ok(())
}
