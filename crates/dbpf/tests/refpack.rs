use oh_dbpf::refpack::{compress, decompress, RefPackError};
use proptest::prelude::*;

#[test]
fn decodes_each_command_and_overlapping_matches() {
    let encoded = [
        0x50, 0xfb, 0, 0, 19, // header
        0xe0, b'a', b'b', b'c', b'd', // 4 literals
        0x01, 0, b'e', // one literal, then 3 bytes at distance 1
        0x80, 0x40, 3, b'f', // one literal, then 4 bytes at distance 4
        0xc0, 0, 3, 0, // 5 bytes at distance 4
        0xfd, b'!', // stop with one final literal
    ];
    assert_eq!(decompress(&encoded).unwrap(), b"abcdeeeefeeefeeefe!");
}

#[test]
fn decodes_four_byte_size_and_final_literals() {
    assert_eq!(
        decompress(&[0x90, 0xfb, 0, 0, 0, 3, 0xff, b'a', b'b', b'c']).unwrap(),
        b"abc"
    );
}

#[test]
fn rejects_invalid_streams() {
    let valid = [0x10, 0xfb, 0, 0, 6, 0xe0, 1, 2, 3, 4, 0xfe, 5, 6];
    for end in 0..valid.len() {
        assert!(decompress(&valid[..end]).is_err());
    }
    for input in [[0x11, 0xfb, 0, 0, 0, 0xfc], [0x10, 0xfa, 0, 0, 0, 0xfc]] {
        assert!(matches!(
            decompress(&input),
            Err(RefPackError::InvalidHeader)
        ));
    }
    assert!(matches!(
        decompress(&[0x90, 0xfb, 0x10, 0, 0, 1, 0xfc]),
        Err(RefPackError::SizeLimit { .. })
    ));
    assert!(matches!(
        decompress(&[0x10, 0xfb, 0, 0, 3, 0x00, 0x00, 0xfc]),
        Err(RefPackError::InvalidDistance { .. })
    ));
    assert!(matches!(
        decompress(&[0x10, 0xfb, 0, 0, 3, 0xe0, 1, 2, 3, 4, 0xfc]),
        Err(RefPackError::OutputOverflow { .. })
    ));
    assert!(matches!(
        decompress(&[0x10, 0xfb, 0, 0, 1, 0xfc]),
        Err(RefPackError::SizeMismatch { .. })
    ));
}

#[test]
fn round_trips_empty_and_long_runs() {
    assert_eq!(decompress(&compress(b"").unwrap()).unwrap(), b"");
    let repeated = vec![0x91; 1 << 20];
    let encoded = compress(&repeated).unwrap();
    assert!(encoded.len() < repeated.len());
    assert_eq!(decompress(&encoded).unwrap(), repeated);
}

#[test]
fn encoder_uses_wide_header_past_24_bit_limit() {
    let repeated = vec![0x77; 1 << 24];
    let encoded = compress(&repeated).unwrap();
    assert_eq!(&encoded[..6], &[0x90, 0xfb, 1, 0, 0, 0]);
    assert_eq!(decompress(&encoded).unwrap(), repeated);
}

proptest! {
    #[test]
    fn round_trips_random_buffers(bytes in prop::collection::vec(any::<u8>(), 0..8192)) {
        let output = decompress(&compress(&bytes).unwrap()).unwrap();
        prop_assert_eq!(output, bytes);
    }

    #[test]
    fn arbitrary_and_mutated_streams_do_not_panic(
        bytes in prop::collection::vec(any::<u8>(), 0..384),
        changes in prop::collection::vec((any::<usize>(), any::<u8>()), 0..12),
    ) {
        let _ = decompress(&bytes);
        let mut framed = vec![0x10, 0xfb, 0, 1, 0];
        framed.extend(&bytes);
        let _ = decompress(&framed);
        let mut encoded = compress(&bytes).unwrap();
        for (index, mask) in changes {
            let offset = 5 + index % (encoded.len() - 5);
            encoded[offset] ^= mask;
        }
        let _ = decompress(&encoded);
    }
}
