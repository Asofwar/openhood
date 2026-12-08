use oh_save::{decode, encode, read, write, Error};
use proptest::prelude::*;
use serde::{ser::Error as _, Serialize, Serializer};

#[test]
fn round_trips_and_rejects_version_corruption_and_excess_size() {
    let state = [17_u32, 42, 9];
    let bytes = encode(&state).unwrap();
    assert_eq!(decode::<[u32; 3]>(&bytes).unwrap(), state);

    let mut wrong_version = bytes.clone();
    wrong_version[8..12].copy_from_slice(&2_u32.to_le_bytes());
    assert!(matches!(
        decode::<[u32; 3]>(&wrong_version),
        Err(Error::Version(2))
    ));

    let mut oversized = bytes.clone();
    oversized[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(matches!(decode::<[u32; 3]>(&oversized), Err(Error::Limit)));

    let mut corrupted = bytes.clone();
    *corrupted.last_mut().unwrap() ^= 1;
    assert!(decode::<[u32; 3]>(&corrupted).is_err());
    assert!(decode::<[u32; 3]>(&bytes[..bytes.len() - 1]).is_err());

    let mut trailing = bytes;
    trailing.push(0);
    assert!(decode::<[u32; 3]>(&trailing).is_err());
}

proptest! {
    #[test]
    fn arbitrary_bytes_do_not_panic(bytes in prop::collection::vec(any::<u8>(), 0..4096)) {
        let _ = decode::<u32>(&bytes);
    }
}

#[test]
fn replaces_an_existing_slot_only_after_success() {
    struct FailedSnapshot;

    impl Serialize for FailedSnapshot {
        fn serialize<S: Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(S::Error::custom("snapshot could not be serialized"))
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("household.ohs");
    write(&path, &41_u32).unwrap();
    assert!(write(&path, &FailedSnapshot).is_err());
    assert_eq!(read::<u32>(&path).unwrap(), 41);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    write(&path, &42_u32).unwrap();
    assert_eq!(read::<u32>(&path).unwrap(), 42);
}
