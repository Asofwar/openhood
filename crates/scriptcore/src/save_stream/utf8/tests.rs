use super::*;
use crate::save_stream::{close, position, seek};

#[test]
fn length_is_in_bytes_and_surrogate_words_are_independent() {
    let units = [0x41, 0, 0x07ff, 0x20ac, 0xd83d, 0xde00];
    let data = [
        13, 65, 0, 0xdf, 0xbf, 0xe2, 0x82, 0xac, 0xed, 0xa0, 0xbd, 0xed, 0xb8, 0x80,
    ];
    let id = memory::create(None);
    assert_eq!(write_text(id, &units, true), 0);
    assert_eq!(memory::to_array(id).unwrap(), data);
    seek(id, 0, 0).unwrap();
    assert_eq!(read_text(id), Ok(Some(units.to_vec())));
    assert_eq!(read_text(id), Ok(None));
    close(id);
    let (length, n) = prefix(16384);
    assert_eq!(&length[..n], &[128, 128, 1]);
}

#[test]
fn array_reads_follow_the_leading_bytes_and_leave_the_next_word() {
    let id = memory::create(None);
    assert_eq!(write_text(id, &[0x20ac, 0x41, 0x424, 0], false), 0);
    seek(id, 0, 0).unwrap();
    let mut out = [0xffff; 3];
    assert_eq!(read_chars(id, &mut out), Ok(3));
    assert_eq!(out, [0x20ac, 0x41, 0x424]);
    assert_eq!(position(id), Ok(6));
    assert_eq!(read_one(id), Ok(0));
    assert_eq!(read_one(id), Err(EOF));
    close(id);
    let id = memory::create(Some(&[65, 0xe2, 0x82]));
    assert_eq!(read_chars(id, &mut out), Err(INVALID_DATA));
    assert_eq!(out[0], 65);
    assert_eq!(position(id), Ok(3));
    close(id);
}

#[test]
fn single_word_uses_different_lengths_from_an_array() {
    let id = memory::create(None);
    for u in [65, 0x424, 0x20ac] {
        assert_eq!(write_one(id, u), 0);
    }
    assert_eq!(memory::to_array(id).unwrap(), [0xd0, 0xe2, 0x82]);
    close(id);
    let id = memory::create(Some(&[0xd0, 0xa4, 0xe2, 0x82, 0xac, 65]));
    assert_eq!(read_one(id), Err(INVALID_DATA));
    assert_eq!(position(id), Ok(2));
    assert_eq!(read_one(id), Err(EOF));
    assert_eq!(position(id), Ok(5));
    assert_eq!(read_one(id), Ok(65));
    close(id);
}

#[test]
fn an_incomplete_prefix_and_an_incomplete_payload_have_different_results() {
    let id = memory::create(Some(&[128]));
    assert_eq!(read_text(id), Ok(None));
    assert_eq!(position(id), Ok(1));
    close(id);
    let id = memory::create(Some(&[5, 65, 66]));
    assert_eq!(read_text(id), Err(EOF));
    assert_eq!(position(id), Ok(3));
    close(id);
    let mut target = [0; 1];
    assert_eq!(decode(&[0xf0, 0x9f, 0x98, 0x80], &mut target), Ok(1));
    assert_eq!(target, [0xf600]);
}
