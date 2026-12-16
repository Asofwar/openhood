use super::*;
use crate::save_stream::{close, position, seek, size, EOF};

struct Handle(u32);

impl Handle {
    fn new(initial: Option<&[u8]>) -> Self {
        let id = create(initial);
        assert_eq!(id >> 24, 0x60);
        Self(id)
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        close(self.0)
    }
}

#[test]
fn streams_are_independent_and_buffer_size_is_fixed() {
    let a = Handle::new(Some(&[10, 11, 12]));
    let b = Handle::new(None);
    assert_ne!(a.0, b.0);
    assert_eq!(seek(a.0, 2, 0), Ok(2));
    assert_eq!(write(a.0, &[42, 43]), IO_ERROR);
    assert_eq!(position(a.0), Ok(3));
    assert_eq!(to_array(a.0).unwrap(), [10, 11, 42]);
    assert_eq!(seek(a.0, 1, 0), Ok(1));
    assert_eq!(seek(a.0, 8, 1), Err(IO_ERROR));
    assert_eq!(position(a.0), Ok(3));
    assert_eq!(position(b.0), Ok(0));
    assert_eq!(seek(b.0, 5, 0), Ok(5));
    assert_eq!(size(b.0), Ok(0));
    assert_eq!(write_int(b.0, 0x7654_3210, 3), 0);
    assert_eq!(write_int(b.0, 1, 5), OUT_OF_RANGE);
    assert_eq!(to_array(b.0).unwrap(), [0, 0, 0, 0, 0, 0x10, 0x32, 0x54]);
    close(a.0);
    assert_eq!(write_int(a.0, 0, 6), CLOSED);
    assert_eq!(copy(b.0, a.0), CLOSED);
    assert_eq!(size(b.0), Ok(8));
}

#[test]
fn copy_rewinds_only_the_source_and_moves_both_positions() {
    let bytes = (0..4099).map(|i| i as u8).collect::<Vec<_>>();
    let source = Handle::new(Some(&bytes));
    let target = Handle::new(None);
    seek(source.0, 37, 0).unwrap();
    assert_eq!(write(target.0, &[99]), 0);
    assert_eq!(copy(target.0, source.0), 0);
    assert_eq!(position(source.0), Ok(4099));
    assert_eq!(position(target.0), Ok(4100));
    let mut data = [0xff; 6];
    seek(target.0, -3, 2).unwrap();
    assert_eq!(read(target.0, &mut data), Ok(3));
    assert_eq!(data, [0, 1, 2, 255, 255, 255]);
    assert_eq!(read(target.0, &mut data), Ok(0));
    let array = to_array(target.0).unwrap();
    assert_eq!(array[0], 99);
    assert_eq!(array[1..], bytes);
    let fixed = Handle::new(Some(&[0; 8]));
    assert_eq!(copy(fixed.0, source.0), IO_ERROR);
    assert_eq!(position(source.0), Ok(4096));
    assert_eq!(to_array(fixed.0).unwrap(), bytes[..8]);
}

#[test]
fn decimal_transposes_words_without_converting_to_a_float() {
    let stream = Handle::new(None);
    let words = |values: [u32; 4]| -> [u8; 16] {
        let mut bytes = [0; 16];
        for (dest, v) in bytes.chunks_exact_mut(4).zip(values) {
            dest.copy_from_slice(&v.to_le_bytes());
        }
        bytes
    };
    let decimal = words([0x801b_0000, 0xaaee_1122, 0xffff_ffff, 0x1234_5678]);
    assert_eq!(write_decimal(stream.0, decimal), 0);
    assert_eq!(
        to_array(stream.0).unwrap(),
        words([0xffff_ffff, 0x1234_5678, 0xaaee_1122, 0x801b_0000])
    );
    seek(stream.0, 0, 0).unwrap();
    assert_eq!(read_decimal(stream.0), Ok(decimal));
    seek(stream.0, 3, 0).unwrap();
    assert_eq!(read_decimal(stream.0), Err(EOF));
    assert_eq!(position(stream.0), Ok(16));
}
