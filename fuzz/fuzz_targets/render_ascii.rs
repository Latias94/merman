#![no_main]

use libfuzzer_sys::fuzz_target;
use merman_fuzz::{BoundedAsciiRenderer, bounded_ascii_renderer, fuzz_ascii_bytes};

thread_local! {
    static ASCII_RENDERER: BoundedAsciiRenderer = bounded_ascii_renderer();
}

fuzz_target!(|data: &[u8]| {
    ASCII_RENDERER.with(|renderer| {
        fuzz_ascii_bytes(renderer, data);
    });
});
