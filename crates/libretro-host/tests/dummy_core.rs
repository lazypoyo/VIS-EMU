//! End-to-end test of the host against a tiny fake core compiled with the system C compiler.
use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};

fn build_dummy_core() -> Option<PathBuf> {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let out = dir.join(libretro_host::core_file_name());
    let src = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/dummy_core.c");
    let status = Command::new("cc")
        .args(["-shared", "-fPIC", "-O1", "-o"])
        .arg(&out)
        .arg(&src)
        .status()
        .ok()?;
    status.success().then_some(out)
}

fn wait_frame(last: u32) -> (u32, u32, u32, Vec<u8>) {
    let t = Instant::now();
    loop {
        if let Some(f) = libretro_host::latest_frame(last) {
            return f;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "no frame within 5s");
        sleep(Duration::from_millis(5));
    }
}

#[test]
fn host_runs_core_converts_pixels_and_forwards_input() {
    let Some(core) = build_dummy_core() else {
        eprintln!("no C compiler available; skipping");
        return;
    };
    let data = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("data");

    // A core that refuses the file must produce a clean error, not a hang.
    let err = libretro_host::start(&core, std::path::Path::new("refuse.bin"), &data).err();
    assert!(err.is_some(), "refusing core should return an error");

    let session = libretro_host::start(&core, std::path::Path::new("game.bin"), &data).expect("start");
    assert!(session.core_name.contains("DummyCore"));
    assert!((session.fps - 120.0).abs() < 0.01);

    let (seq, w, h, px) = wait_frame(0);
    assert_eq!((w, h), (64, 48));
    assert_eq!(px.len(), 64 * 48 * 4);
    // pixel 1: XRGB 0x00112233 -> RGBA 11 22 33 FF (checks channel order + alpha)
    assert_eq!(&px[4..8], &[0x11, 0x22, 0x33, 255]);
    // pixel 2 is green only if the host answered graphics_api = Software
    assert_eq!(&px[8..12], &[0, 255, 0, 255], "host must request the Software renderer");
    // no button held yet: pixel 0 is black
    assert_eq!(&px[0..4], &[0, 0, 0, 255]);
    // second row must not be shifted (pitch handling): all zero
    assert_eq!(&px[64 * 4..64 * 4 + 4], &[0, 0, 0, 255]);

    // hold A (bit 8) -> pixel 0 turns red within a few frames
    libretro_host::set_input(1 << 8);
    let mut last = seq;
    let t = Instant::now();
    loop {
        let (s, _, _, p) = wait_frame(last);
        last = s;
        if p[0..4] == [255, 0, 0, 255] {
            break;
        }
        assert!(t.elapsed() < Duration::from_secs(5), "input never reached the core");
    }
    libretro_host::set_input(0);
    drop(session); // must stop and join cleanly
}
