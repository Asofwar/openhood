//! Read-only D3D9 adapter snapshot. Enumerating modes does not create a
//! rendering device, select a mode or acquire a window.
use std::{ffi::c_void, ptr, sync::OnceLock};

pub(super) struct Adapter {
    pub vendor: u32,
    pub device: u32,
    pub description: String,
    pub driver: [u16; 4],
    pub modes: Vec<[u32; 3]>,
}

#[repr(C)]
struct Identifier {
    driver: [u8; 512],
    description: [u8; 512],
    device_name: [u8; 32],
    driver_version: i64,
    vendor: u32,
    device: u32,
    subsystem: u32,
    revision: u32,
    guid: [u32; 4],
    whql: u32,
}

// IDirect3D9 has an IUnknown prefix and a fixed slot order in the SDK.
// Only the methods used by the snapshot are typed here.
#[repr(C)]
struct Interface {
    table: *const Methods,
}
#[repr(C)]
struct Methods {
    query_and_addref: [usize; 2],
    release: unsafe extern "system" fn(*mut Interface) -> u32,
    register_and_count: [usize; 2],
    identify: unsafe extern "system" fn(*mut Interface, u32, u32, *mut Identifier) -> i32,
    count: unsafe extern "system" fn(*mut Interface, u32, u32) -> u32,
    mode: unsafe extern "system" fn(*mut Interface, u32, u32, u32, *mut [u32; 4]) -> i32,
}
#[link(name = "d3d9")]
extern "system" {
    fn Direct3DCreate9(version: u32) -> *mut Interface;
}
struct Direct3d(*mut Interface);
impl Drop for Direct3d {
    fn drop(&mut self) {
        // SAFETY: one owned reference, released once on the creating thread.
        unsafe {
            ((*(*self.0).table).release)(self.0);
        }
    }
}

fn enumerate() -> Option<Adapter> {
    const SDK: u32 = 32;
    const X8R8G8B8: u32 = 22;
    // SAFETY: the SDK creates the interface on success. All methods below
    // receive a live interface and writable buffers of the SDK-defined sizes.
    unsafe {
        let raw = Direct3DCreate9(SDK);
        if raw.is_null() {
            return None;
        }
        let device = Direct3d(raw);
        let table = &*(*device.0).table;
        let mut id: Identifier = std::mem::zeroed();
        if (table.identify)(raw, 0, 0, &mut id) < 0 {
            return None;
        }
        let mut modes = Vec::new();
        for i in 0..(table.count)(raw, 0, X8R8G8B8) {
            let mut mode = [0; 4];
            if (table.mode)(raw, 0, X8R8G8B8, i, &mut mode) >= 0 {
                modes.push([mode[0], mode[1], mode[2]]);
            }
        }
        let label = id.description.split(|&c| c == 0).next()?;
        Some(Adapter {
            vendor: id.vendor,
            device: id.device,
            description: String::from_utf8_lossy(label).into_owned(),
            driver: std::array::from_fn(|i| (id.driver_version >> (48 - i * 16)) as u16),
            modes,
        })
    }
}

pub(super) fn adapter() -> Option<&'static Adapter> {
    static ADAPTER: OnceLock<Option<Adapter>> = OnceLock::new();
    ADAPTER.get_or_init(enumerate).as_ref()
}

/// Modes of the adapter. Windows lists no adapter while no screen is
/// connected; that is an empty list and not a missing answer.
fn listed(adapter: Option<&Adapter>) -> &[[u32; 3]] {
    adapter.map_or(&[], |adapter| &adapter.modes)
}

fn sorted_modes(modes: &[[u32; 3]]) -> Vec<u64> {
    let mut list: Vec<_> = modes
        .iter()
        .copied()
        .chain([[640, 480, 0], [800, 600, 0]])
        .map(|[w, h, hz]| (u64::from(w) << 32) | u64::from(h << 16 | hz))
        .collect();
    list.sort_unstable();
    list
}

fn packed(modes: &[[u32; 3]]) -> Vec<u32> {
    sorted_modes(modes)
        .into_iter()
        .flat_map(|n| [n as u32, (n >> 32) as u32])
        .collect()
}

/// The caller owns an Automation UInt64 array with one entry per mode.
pub(crate) fn original_resolutions() -> *mut c_void {
    crate::native::safearray::allocate(&sorted_modes(listed(adapter()))).unwrap_or_else(|error| {
        eprintln!("Cannot return display modes: {error:#}");
        ptr::null_mut()
    })
}

pub(crate) fn resolutions() -> *mut c_void {
    crate::slots::allocate_words(&packed(listed(adapter()))).unwrap_or_else(|_| {
        crate::saved_native_reader::record_unimplemented("DeviceConfig_GetResolutionList");
        ptr::null_mut()
    })
}

#[derive(Default)]
pub(super) struct Card {
    pub vendor: String,
    pub name: Option<String>,
    pub unsupported: bool,
}

fn database(cards: &str, vendor: u32, device: u32) -> Card {
    fn id(word: &str) -> Option<u32> {
        let text = word.trim_start_matches("0x").trim_start_matches("0X");
        u32::from_str_radix(text, 16).ok()
    }
    let mut result = Card::default();
    let mut active = false;
    for line in cards.lines() {
        let line = line.trim();
        if line == "end" {
            active = false;
            continue;
        }
        let Some((head, rest)) = line.split_once('"') else {
            continue;
        };
        let Some((label, tail)) = rest.split_once('"') else {
            continue;
        };
        let mut fields = head.split_whitespace();
        match fields.next() {
            Some("vendor") => {
                active = tail.split_whitespace().filter_map(id).any(|n| n == vendor);
                if active {
                    result.vendor = label.to_owned();
                }
            }
            Some("card") if active && fields.next().and_then(id) == Some(device) => {
                result.name = Some(label.to_owned());
                result.unsupported = tail.split_whitespace().next() == Some("unsupported");
                break;
            }
            _ => {}
        }
    }
    result
}

pub(super) fn card() -> Option<&'static Card> {
    static CARD: OnceLock<Option<Card>> = OnceLock::new();
    CARD.get_or_init(|| {
        let adapter = adapter()?;
        let dir = std::env::var_os("OPENHOOD_GAME_DIR")?;
        let bytes =
            std::fs::read(std::path::Path::new(&dir).join("Game/Bin/GraphicsCards.sgr")).ok()?;
        Some(database(
            &String::from_utf8_lossy(&bytes),
            adapter.vendor,
            adapter.device,
        ))
    })
    .as_ref()
}

pub(crate) fn supported() -> i8 {
    i8::from(card().is_some_and(|c| !c.unsupported))
}

pub(super) fn fingerprint() -> Option<String> {
    let a = adapter()?;
    Some(format!(
        "0;{:04x};{:04x};{}",
        a.vendor,
        a.device,
        super::processor()?.speed
    ))
}

pub(crate) fn is_new() -> i8 {
    let Some(id) = fingerprint() else {
        return 0;
    };
    let profile = super::read_profile().unwrap_or_default();
    i8::from(super::profile_entries(&profile, "LastDevice").last() != Some(id.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn original_modes_are_unsigned_64_bit_values() {
        use crate::native::safearray;
        let modes = sorted_modes(&[[900, 700, 75], [640, 480, 0]]);
        let array = safearray::allocate(&modes).unwrap();
        // SAFETY: this test owns the descriptor until its final release.
        unsafe {
            assert_eq!(safearray::read::<u32>(array), None);
            let values = safearray::read::<u64>(array).unwrap().unwrap();
            assert_eq!(values.len(), 4);
            assert_eq!(values[0], values[1]);
            assert_eq!(values[3], (900u64 << 32) | (700 << 16) | 75);
            safearray::release(array).unwrap();
        }
    }

    #[test]
    fn sorted_packed_modes_keep_repeats_and_the_two_extra_modes() {
        assert_eq!(
            packed(&[[900, 700, 75], [640, 480, 0], [900, 700, 60]]),
            [
                480 << 16,
                640,
                480 << 16,
                640,
                600 << 16,
                800,
                700 << 16 | 60,
                900,
                700 << 16 | 75,
                900
            ]
        );
    }

    #[test]
    fn without_an_adapter_the_two_extra_modes_are_listed() {
        assert_eq!(packed(listed(None)), [480 << 16, 640, 600 << 16, 800]);
        // Also on a computer whose screen is off the script gets an array.
        let array = original_resolutions();
        assert!(!array.is_null());
        // SAFETY: this test owns the descriptor until its release.
        unsafe { crate::native::safearray::release(array).unwrap() };
    }

    #[test]
    fn database_limits_matches_to_the_active_vendor_and_uses_aliases() {
        let cards="vendor \"A\" 0x1\ncard 0x20 \"skip\"\nend\nvendor \"B\" 0x2 0x3\ncard 0x20 \"fixture\" unsupported\nend";
        let found = database(cards, 3, 32);
        assert_eq!(found.name.as_deref(), Some("fixture"));
        assert!(found.unsupported);
        assert!(database(cards, 4, 32).name.is_none());
        assert_eq!(std::mem::size_of::<Identifier>(), 1104);
    }
}
