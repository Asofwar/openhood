#![no_main]

use libfuzzer_sys::fuzz_target;
use oh_dbpf::refpack::decompress;

fuzz_target!(|input: &[u8]| {
    let _ = decompress(input);
    let mut framed = vec![0x10, 0xfb, 0, 0x10, 0];
    framed.extend_from_slice(input);
    let _ = decompress(&framed);
});
