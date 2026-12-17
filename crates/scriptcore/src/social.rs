//! Per-session social records. Identity and data come from the application.
//! No endpoint, credentials or account data are kept on disk by this module.
pub(crate) mod badges;
pub(crate) mod friends;
pub(crate) mod passport;
pub(crate) mod session;
pub(crate) mod wall;
use crate::online::{self, events};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    ffi::c_void,
    ptr::null_mut,
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
};

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default)]
struct Key {
    instance: u64,
    group: u32,
    type_id: u32,
}
impl Key {
    fn bytes(self) -> [u8; 16] {
        crate::resources::managed_key_bytes(Some(oh_dbpf::Tgi {
            type_id: self.type_id,
            group: self.group,
            instance: self.instance,
        }))
    }
    fn badge(self) -> [u8; 16] {
        if self.instance == u64::MAX {
            [0; 16]
        } else {
            self.bytes()
        }
    }
}

fn date([year, month, day, hour, minute, second]: [i32; 6]) -> String {
    format!("{month}/{day}/{year} {hour}:{minute}:{second}")
}
fn pack_time([year, month, day, hour, minute]: [u32; 5]) -> u32 {
    (((year << 4 | month) << 5 | day) << 5 | hour) << 6 | minute
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Product {
    name: Option<String>,
    image: Key,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Badge {
    id: String,
    name: Option<String>,
    description: Option<String>,
    image: Key,
    start: [i32; 6],
    end: [i32; 6],
    gray: Key,
    store: Option<String>,
    categories: Option<String>,
    points: u32,
    medal: u32,
    earned_at: [u32; 5],
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Privacy {
    profile: u32,
    wall: u32,
    friends: u32,
    post: bool,
    reshare: bool,
    fb: u32,
    twitter: u32,
}

#[derive(Deserialize)]
struct Friend {
    id: i64,
    status: u32,

    #[serde(default = "enabled")]
    active: bool,
    #[serde(default = "enabled")]
    subscribed: bool,
    #[serde(default)]
    interaction: [u32; 5],
}
fn enabled() -> bool {
    true
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Profile {
    loaded: bool,
    entitlements_loaded: bool,
    entitlements: u32,
    name: Option<String>,
    description: Option<String>,
    status: Option<String>,
    latest: Option<String>,
    image: Option<Key>,
    badges: Vec<Badge>,
    rank: badges::Rank,
    earned: Vec<Badge>,
    earned_start: Option<u32>,
    earned_total: u32,
    privacy: Privacy,
    friends: Vec<Friend>,
    friends_changed: bool,
    friends_known: bool,
    friends_loaded: bool,
    fetching_friends: bool,
    friend_order: Option<friends::Order>,
    wall: wall::Wall,
    system_wall: wall::Wall,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Snapshot {
    own_id: Option<i64>,
    profiles: BTreeMap<i64, Profile>,
    products: BTreeMap<u32, Product>,
    server_time: [u32; 5],
    invite_minutes: Option<i64>,
    gifting: wall::gifts::Counters,
    current_save: Option<u64>,
    highest_product: u32,
    share_fb: i32,
    share_twitter: i32,
    external_session: bool,
    passport: Option<passport::Manager>,
    listings: badges::Listings,
    search: Vec<friends::ResultRow>,
    search_count: Option<u32>,
    #[serde(skip)]
    revision: std::sync::Arc<()>,
}

impl Snapshot {
    fn own(&self) -> Option<&Profile> {
        self.profiles.get(&self.own_id?)
    }
    fn visible(&self, id: i64, setting: impl FnOnce(&Privacy) -> u32) -> bool {
        if self.own_id == Some(id) {
            return true;
        }
        match self.profiles.get(&id).map(|p| setting(&p.privacy)) {
            Some(3) => true,
            Some(5) => self
                .own()
                .is_some_and(|me| me.friends.iter().any(|f| f.id == id && f.status == 0)),
            _ => false,
        }
    }
}

static STATE: LazyLock<Mutex<Snapshot>> = LazyLock::new(|| Mutex::new(Snapshot::default()));
fn lock() -> MutexGuard<'static, Snapshot> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn reset() {
    *lock() = Snapshot::default();
}

/// # Safety
/// The application lends len immutable UTF-8 bytes for this call. Publish a
/// complete replacement before its notification. Pass null and zero to detach.
/// Object keys for profiles are decimal, signed 64-bit account identifiers.
#[no_mangle]
pub unsafe extern "system" fn oh_social_snapshot_v1(bytes: *const u8, len: usize) -> i32 {
    if bytes.is_null() && len == 0 {
        reset();
        return 1;
    }
    // SAFETY: the input is borrowed for decoding, never retained.
    let Some(mut snapshot) = (unsafe { online::read_report::<Snapshot>(bytes, len) }) else {
        return 0;
    };
    snapshot.normalize_walls();
    *lock() = snapshot;
    1
}
fn string(s: Option<&str>) -> *mut c_void {
    s.map_or(null_mut(), |v| {
        online::wide(&v.encode_utf16().collect::<Vec<_>>())
    })
}
fn decode(value: Option<Vec<u16>>) -> Option<String> {
    value.map(|v| String::from_utf16_lossy(&v))
}
fn request(operation: &str, args: Value) -> u32 {
    online::dispatch(operation, args).unwrap_or(5)
}

pub(crate) fn time() -> u32 {
    pack_time(lock().server_time)
}
pub(crate) fn product_name(id: u32) -> *mut c_void {
    string(lock().products.get(&id).and_then(|p| p.name.as_deref()))
}
pub(crate) fn product_image(id: u32) -> [u8; 16] {
    lock()
        .products
        .get(&id)
        .map_or([0; 16], |p| p.image.bytes())
}
pub(crate) enum Field {
    Name,
    Description,
    Status,
    Latest,
}
pub(crate) fn text(id: i64, field: Field) -> *mut c_void {
    string(lock().profiles.get(&id).and_then(|p| match field {
        Field::Name => p.name.as_deref(),
        Field::Description => p.description.as_deref(),
        Field::Status => p.status.as_deref(),
        Field::Latest => p.latest.as_deref(),
    }))
}
pub(crate) fn image(id: i64) -> [u8; 16] {
    lock()
        .profiles
        .get(&id)
        .and_then(|p| p.image)
        .map_or([u8::MAX; 16], Key::bytes)
}
pub(crate) fn registered(id: i64) -> i8 {
    i8::from(
        lock()
            .profiles
            .get(&id)
            .is_some_and(|p| p.entitlements != 0),
    )
}

pub(crate) enum Permission {
    Profile,
    Friends,
    Wall,
    Post,
    Reshare,
}
pub(crate) fn permission(id: i64, kind: Permission) -> i8 {
    let s = lock();
    i8::from(
        s.own_id == Some(id)
            || match kind {
                Permission::Profile => s.visible(id, |p| p.profile),
                Permission::Wall => s.visible(id, |p| p.wall),
                Permission::Friends => s.visible(id, |p| p.friends),
                Permission::Post => s.profiles.get(&id).is_some_and(|p| p.privacy.post),
                Permission::Reshare => s.profiles.get(&id).is_some_and(|p| p.privacy.reshare),
            },
    )
}
pub(crate) fn token_status(id: i64, twitter: bool) -> u32 {
    lock().profiles.get(&id).map_or(0, |p| {
        if twitter {
            p.privacy.twitter
        } else {
            p.privacy.fb
        }
    })
}

pub(crate) enum By {
    Index(u32),
    Id(Option<Vec<u16>>),
}
impl By {
    fn find(self, badges: &[Badge]) -> Option<&Badge> {
        match self {
            Self::Index(i) => badges.get(i as usize),
            Self::Id(value) => {
                let id = decode(value)?;
                badges.iter().find(|b| b.id == id)
            }
        }
    }
}
pub(crate) fn badge_count(id: i64) -> u32 {
    lock()
        .profiles
        .get(&id)
        .map_or(0, |p| p.badges.len() as u32)
}
pub(crate) enum BadgeField {
    Name,
    Description,
    Start,
}
pub(crate) fn badge_text(id: i64, by: By, field: BadgeField) -> *mut c_void {
    let s = lock();
    let Some(b) = s.profiles.get(&id).and_then(|p| by.find(&p.badges)) else {
        return null_mut();
    };
    match field {
        BadgeField::Name => string(b.name.as_deref()),
        BadgeField::Description => string(b.description.as_deref()),
        BadgeField::Start => string(Some(&date(b.start))),
    }
}
pub(crate) fn badge_image(id: i64, by: By) -> [u8; 16] {
    lock()
        .profiles
        .get(&id)
        .and_then(|p| by.find(&p.badges))
        .map_or([0; 16], |b| b.image.badge())
}

pub(crate) fn entitlements(id: i64) -> u32 {
    let cached = lock()
        .profiles
        .get(&id)
        .filter(|p| p.entitlements_loaded)
        .map(|p| p.entitlements);
    if let Some(bits) = cached {
        events::social(68, 0, i64::from(bits));
        return bits;
    }
    let result = request("profile_entitlements", json!([id]));
    if result != 0 {
        events::social(68, result, 0);
    }
    lock().profiles.get(&id).map_or(0, |p| p.entitlements)
}

pub(crate) fn profile(id: i64, first: u32, second: u32, refresh: bool) -> u32 {
    {
        let mut s = lock();
        let p = s.profiles.entry(id).or_default();
        if p.loaded && !refresh {
            drop(s);
            events::social(77, 0, 0);
            return 0;
        }
        if !refresh {
            p.loaded = true;
        }
    }
    let status = request(
        if refresh {
            "refresh_profile"
        } else {
            "get_profile"
        },
        json!([id, first, second]),
    );
    if !refresh && status != 0 {
        if let Some(p) = lock().profiles.get_mut(&id) {
            p.loaded = false;
        }
    } else if refresh && status == 0 {
        lock().profiles.entry(id).or_default().loaded = true;
    }
    status
}
pub(crate) fn latest(id: i64) -> u32 {
    request("latest_status", json!([id]))
}
pub(crate) fn edit(id: i64, text: Option<Vec<u16>>, description: bool) -> u32 {
    let value = decode(text).unwrap_or_default();
    if description {
        lock().profiles.entry(id).or_default().description = Some(value.clone());
    }
    request(
        if description {
            "profile_description"
        } else {
            "profile_status"
        },
        json!([id, value]),
    )
}

// No job counter is exposed by the retail implementation.
pub(crate) const fn jobs() -> u32 {
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_accepted_friends_see_restricted_fields() {
        let mut s = Snapshot {
            own_id: Some(8),
            ..Default::default()
        };
        s.profiles.entry(-12).or_default().privacy.wall = 5;
        s.profiles.entry(8).or_default().friends.push(Friend {
            id: -12,
            status: 1,
            active: true,
            subscribed: true,
            interaction: [0; 5],
        });
        assert!(s.visible(8, |p| p.wall));
        assert!(!s.visible(-12, |p| p.wall));
        s.profiles.get_mut(&8).unwrap().friends[0].status = 0;
        assert!(s.visible(-12, |p| p.wall));
        assert!(!s.visible(-12, |p| p.profile));
    }
    #[test]
    fn badge_indexes_and_names_share_records_and_reject_absent_ids() {
        let badges = [Badge {
            id: "A".into(),
            ..Default::default()
        }];
        assert!(By::Index(1).find(&badges).is_none());
        assert!(By::Id(Some(vec![97])).find(&badges).is_none());
        assert!(By::Id(None).find(&badges).is_none());
        assert!(std::ptr::eq(
            By::Id(Some(vec![65])).find(&badges).unwrap(),
            By::Index(0).find(&badges).unwrap()
        ));
        assert_eq!(date([2026, 3, 5, 0, 41, 8]), "3/5/2026 0:41:8");
        assert_eq!(
            Key {
                instance: u64::MAX,
                type_id: 4,
                group: 9
            }
            .badge(),
            [0; 16]
        );
    }
}
