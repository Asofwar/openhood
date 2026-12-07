use oh_dbpf::{DbpfError, Package, Tgi};
use std::path::Path;

fn put_word(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn header() -> Vec<u8> {
    let mut bytes = vec![0; 96];
    bytes[..4].copy_from_slice(b"DBPF");
    put_word(&mut bytes, 4, 2);
    put_word(&mut bytes, 60, 3);
    bytes
}

fn sample(flags: u32) -> Vec<u8> {
    let mut bytes = header();
    bytes.extend([0xa1, 0xb2, 0xc3]);
    let mut words = vec![flags];
    let keys = [0x1234_abcd, 0x8000_0022, 0x1234_5678];
    for (bit, key) in keys.into_iter().enumerate() {
        if flags & (1 << bit) != 0 {
            words.push(key);
        }
    }
    for (row, fields) in [
        [
            0x1234_abcd,
            0x8000_0022,
            0x1234_5678,
            1,
            96,
            2,
            2,
            0x1234_0000,
        ],
        [
            0x1234_abcd,
            0x8000_0022,
            0x1234_5678,
            2,
            98,
            0x8000_0001,
            5,
            0xabcd_ffff,
        ],
    ]
    .into_iter()
    .enumerate()
    {
        for (bit, field) in fields.into_iter().enumerate() {
            if flags & (1 << bit) == 0 {
                words.push(if row == 1 && bit < 3 {
                    field + 1
                } else {
                    field
                });
            }
        }
    }
    put_word(&mut bytes, 36, 2);
    put_word(&mut bytes, 44, (words.len() * 4) as u32);
    put_word(&mut bytes, 64, 99);
    bytes.extend(words.into_iter().flat_map(u32::to_le_bytes));
    bytes
}

#[test]
fn reads_each_shared_key_layout() {
    for flags in 0..8 {
        let package = Package::from_bytes(sample(flags)).unwrap();
        let [first, second] = package.entries() else {
            panic!("expected two entries");
        };
        assert_eq!(first.tgi.to_string(), "1234ABCD:80000022:1234567800000001");
        assert_eq!(
            second.tgi,
            Tgi {
                type_id: if flags & 1 == 0 {
                    0x1234_abce
                } else {
                    0x1234_abcd
                },
                group: if flags & 2 == 0 {
                    0x8000_0023
                } else {
                    0x8000_0022
                },
                instance: if flags & 4 == 0 {
                    0x1234_5679_0000_0002
                } else {
                    0x1234_5678_0000_0002
                },
            },
        );
        assert_eq!((first.offset, first.file_size, first.mem_size), (96, 2, 2));
        assert_eq!(
            (second.offset, second.file_size, second.mem_size),
            (98, 1, 5)
        );
        assert!(!first.compressed);
        assert!(second.compressed);
        assert_eq!(package.raw(first).unwrap(), [0xa1, 0xb2]);
        assert_eq!(package.raw(second).unwrap(), [0xc3]);

        let mut out_of_bounds = first.clone();
        out_of_bounds.offset = u32::MAX;
        assert!(matches!(
            package.raw(&out_of_bounds),
            Err(DbpfError::OutOfBounds(_))
        ));
    }
}

#[test]
fn accepts_empty_package() {
    let package = Package::from_bytes(header()).unwrap();
    assert!(package.entries().is_empty());
}

#[test]
fn rejects_invalid_header_and_index() {
    let mut bad_magic = sample(0);
    bad_magic[0] = 0;
    assert!(matches!(
        Package::from_bytes(bad_magic),
        Err(DbpfError::InvalidMagic)
    ));

    let mut bad_version = sample(0);
    put_word(&mut bad_version, 8, 1);
    assert!(matches!(
        Package::from_bytes(bad_version),
        Err(DbpfError::UnsupportedVersion { major: 2, minor: 1 })
    ));

    let complete = sample(7);
    for length in 0..complete.len() {
        assert!(Package::from_bytes(complete[..length].to_vec()).is_err());
    }

    for (offset, value) in [(36, u32::MAX), (64, 32), (99, 8), (131, 1)] {
        let mut invalid = sample(0);
        put_word(&mut invalid, offset, value);
        assert!(matches!(
            Package::from_bytes(invalid),
            Err(DbpfError::InvalidIndex(_))
        ));
    }

    for offset in [64, 119] {
        let mut outside = sample(0);
        put_word(&mut outside, offset, u32::MAX);
        assert!(matches!(
            Package::from_bytes(outside),
            Err(DbpfError::OutOfBounds(_))
        ));
    }
}

#[test]
fn parser_does_not_panic_on_random_bytes() {
    let mut state = 0x1234_5678u32;
    let mut random_byte = || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u8
    };
    for trial in 0..10_000 {
        let mut bytes: Vec<u8> = (0..trial % 256).map(|_| random_byte()).collect();
        let _ = Package::from_bytes(bytes.clone());
        if bytes.len() >= 96 {
            // Reach past magic and version checks with random header and index fields.
            bytes[..12].copy_from_slice(&header()[..12]);
            let _ = Package::from_bytes(bytes);
        }

        let mut bytes = sample(trial % 8);
        let offset = usize::from(random_byte()) % bytes.len();
        bytes[offset] ^= random_byte();
        let _ = Package::from_bytes(bytes);
    }
}

#[test]
#[ignore = "requires OPENHOOD_GAME_DIR pointing to a local game installation"]
fn real_game_packages_open() -> std::io::Result<()> {
    let Some(dir) = std::env::var_os("OPENHOOD_GAME_DIR") else {
        return Ok(());
    };
    let mut dirs = vec![Path::new(&dir).to_path_buf()];
    let (mut files, mut entries, mut errors) = (0, 0, 0);
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir)? {
            let item = item?;
            let kind = item.file_type()?;
            let path = item.path();
            if kind.is_dir() {
                dirs.push(path);
            } else if kind.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("package"))
            {
                files += 1;
                match Package::open(&path) {
                    Ok(package) => entries += package.entries().len(),
                    Err(_) => errors += 1,
                }
            }
        }
    }
    println!("files: {files}, entries: {entries}, errors: {errors}");
    assert!(files > 0);
    assert_eq!(errors, 0);
    Ok(())
}
