#![no_main]

use libfuzzer_sys::fuzz_target;
use oh_dbpf::Package;

fuzz_target!(|input: &[u8]| {
    let _ = Package::from_slice(input);
    if input.len() >= 96 {
        let mut framed = input.to_vec();
        framed[..12].copy_from_slice(b"DBPF\x02\0\0\0\0\0\0\0");
        let _ = Package::from_slice(&framed);
    }
});
