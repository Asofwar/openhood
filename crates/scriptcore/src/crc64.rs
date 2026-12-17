//! CRC-64/WE for persisted assembly signatures and content archives.
pub(crate) fn crc(bytes: &[u8]) -> u64 {
    const fn table() -> [u64; 256] {
        let mut table = [0u64; 256];
        let mut n = 0;
        while n < 256 {
            let mut c = (n as u64) << 56;
            let mut i = 0;
            while i < 8 {
                c = (c << 1)
                    ^ if c >> 63 != 0 {
                        0x42f0_e1eb_a9ea_3693
                    } else {
                        0
                    };
                i += 1;
            }
            table[n] = c;
            n += 1;
        }
        table
    }
    const LOOKUP: [u64; 256] = table();
    !bytes.iter().fold(u64::MAX, |value, &b| {
        (value << 8) ^ LOOKUP[usize::from((value >> 56) as u8 ^ b)]
    })
}
