//! Wall snapshots keep the server ID and the provisional ID for each record.
//! Indices enumerate visible records. Direct IDs also resolve hidden records.
pub(crate) mod gifts;
use super::*;
use std::sync::atomic::{AtomicI64, Ordering};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Wall {
    filter: Option<u32>,
    kinds: Option<u32>,
    pending: bool,
    loaded: bool,
    items: Vec<Entry>,
    offline_count: i32,
    last_notice: Option<i64>,
}
#[derive(Default, Deserialize)]
#[serde(default)]
struct Entry {
    id: i64,
    local: Option<i64>,
    author: i64,
    text: Option<String>,
    image: Option<Key>,
    likes: u32,
    liked: bool,
    kind: u32,
    category: u32,
    time: [u32; 5],
    hidden: bool,
    broadcast: Option<bool>,
    system_gift: bool,
    passport_slot: Option<i32>,
    passport_id: Option<i32>,
    invite_status: Option<i32>,
    save_id: Option<u64>,
    gift: Option<gifts::Gift>,
    comment_count: Option<u32>,
    comments: Vec<Entry>,
}
impl Entry {
    fn effective(&self) -> i64 {
        if self.id == -1 {
            self.local.unwrap_or(-1)
        } else {
            self.id
        }
    }
    fn count(&self) -> u32 {
        self.comment_count
            .unwrap_or_else(|| self.comments.iter().filter(|e| !e.hidden).count() as u32)
    }
    fn index(items: &[Self], id: i64) -> Option<usize> {
        items
            .iter()
            .position(|e| e.effective() == id)
            .or_else(|| items.iter().position(|e| id != -1 && e.local == Some(id)))
    }
    fn find(items: &[Self], id: i64) -> Option<&Self> {
        items.get(Self::index(items, id)?)
    }
    fn find_mut(items: &mut [Self], id: i64) -> Option<&mut Self> {
        let index = Self::index(items, id)?;
        items.get_mut(index)
    }
    fn insert(items: &mut Vec<Self>, item: Self) {
        let i = items.partition_point(|e| e.effective() >= item.effective());
        items.insert(i, item);
    }
}
impl Wall {
    fn normalize(&mut self, system: bool) {
        if !system {
            self.items.sort_by_key(|e| std::cmp::Reverse(e.effective()));
        }
        for e in &mut self.items {
            e.comments.sort_by_key(|c| std::cmp::Reverse(c.effective()));
        }
    }
    fn visible(&self, s: &Snapshot, owner: i64, system: bool, e: &Entry) -> bool {
        let filter = self.filter.unwrap_or(if system { 31 } else { 15 });
        if e.hidden || e.category & filter == 0 {
            return false;
        }
        if system {
            return true;
        }
        match e.kind {
            2 | 4 | 256 => true,
            1024 | 2048 => s.own_id != Some(e.author) || e.system_gift,
            _ if s.own_id != Some(owner) => true,
            _ => {
                let subscribed = s
                    .own()
                    .and_then(|p| p.friends.iter().find(|f| f.id == e.author))
                    .map_or(true, |f| f.subscribed);
                (owner == e.author || subscribed || e.category & 1 != 0)
                    && self.kinds.unwrap_or(u32::MAX) & e.kind != 0
            }
        }
    }
    fn expire(&mut self, now: [u32; 5], limit: Option<i64>) {
        let (Some(limit), Some(now)) = (limit, minutes(now)) else {
            return;
        };
        for item in &mut self.items {
            if matches!(item.kind, 2 | 4) && minutes(item.time).is_some_and(|t| now - t >= limit) {
                item.hidden = true;
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(super) struct Invitation {
    pub(super) author: i64,
    pub(super) kind: u32,
    pub(super) slot: i32,
    pub(super) passport: i32,
    pub(super) status: i32,
    pub(super) hidden: bool,
    pub(super) expired: bool,
}
impl Snapshot {
    pub(super) fn invitation(&self, id: i64) -> Option<Invitation> {
        let e = Target::Post(id).get(self.own()?)?;
        let elapsed = minutes(self.server_time)
            .zip(minutes(e.time))
            .map_or(0, |(now, t)| now - t);
        Some(Invitation {
            author: e.author,
            kind: e.kind,
            slot: e.passport_slot.unwrap_or(6),
            passport: e.passport_id.unwrap_or(-1),
            status: e.invite_status.unwrap_or(16),
            hidden: e.hidden,
            expired: self.invite_minutes.is_some_and(|limit| elapsed >= limit),
        })
    }
    pub(super) fn hide_invitation(&mut self, id: i64) {
        if let Some(e) = self
            .own_id
            .and_then(|owner| self.profiles.get_mut(&owner))
            .and_then(|p| Target::Post(id).get_mut(p))
        {
            e.hidden = true;
        }
    }
}
fn minutes([year, month, day, hour, minute]: [u32; 5]) -> Option<i64> {
    if year == 0 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let y = i64::from(year) - i64::from(month <= 2);
    let m = i64::from(month) + if month <= 2 { 9 } else { -3 };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + i64::from(day);
    Some((days * 24 + i64::from(hour)) * 60 + i64::from(minute))
}
impl Snapshot {
    pub(super) fn normalize_walls(&mut self) {
        for p in self.profiles.values_mut() {
            p.wall.normalize(false);
            p.system_wall.normalize(true);
        }
    }
    fn feed(&self, owner: i64, system: bool) -> Option<&Wall> {
        let p = self.profiles.get(&owner)?;
        Some(if system { &p.system_wall } else { &p.wall })
    }
    fn displayed(&self, owner: i64, system: bool) -> impl Iterator<Item = &Entry> {
        self.feed(owner, system).into_iter().flat_map(move |w| {
            w.items
                .iter()
                .filter(move |e| w.visible(self, owner, system, e))
        })
    }
    pub(super) fn hide_requests(&mut self, user: i64, author: i64) {
        if let Some(p) = self.profiles.get_mut(&user) {
            for item in &mut p.wall.items {
                if item.author == author && matches!(item.kind, 2 | 4 | 256) {
                    item.hidden = true;
                }
            }
        }
    }
}
#[derive(Clone, Copy)]
pub(crate) enum Target {
    Post(i64),
    System(i64),
    Comment(i64, i64),
}
impl Target {
    fn get(self, p: &Profile) -> Option<&Entry> {
        match self {
            Self::System(id) => p.system_wall.items.iter().find(|e| e.id == id),
            Self::Post(id) => Entry::find(&p.wall.items, id),
            Self::Comment(id, c) => Entry::find(&Entry::find(&p.wall.items, id)?.comments, c),
        }
    }
    fn get_mut(self, p: &mut Profile) -> Option<&mut Entry> {
        match self {
            Self::System(id) => p.system_wall.items.iter_mut().find(|e| e.id == id),
            Self::Post(id) => Entry::find_mut(&mut p.wall.items, id),
            Self::Comment(id, c) => {
                Entry::find_mut(&mut Entry::find_mut(&mut p.wall.items, id)?.comments, c)
            }
        }
    }
    fn value(self, s: &Snapshot, owner: i64) -> Option<&Entry> {
        self.get(s.profiles.get(&owner)?)
    }
}
pub(crate) fn count(owner: i64, system: bool) -> u32 {
    lock().displayed(owner, system).count() as u32
}
pub(crate) fn at(owner: i64, index: u32, system: bool) -> i64 {
    lock()
        .displayed(owner, system)
        .nth(index as usize)
        .map_or(0, Entry::effective)
}
pub(crate) fn comment_at(owner: i64, post: i64, index: u32) -> i64 {
    Target::Post(post)
        .value(&lock(), owner)
        .and_then(|e| e.comments.iter().filter(|c| !c.hidden).nth(index as usize))
        .map_or(0, Entry::effective)
}
pub(crate) fn author(owner: i64, target: Target) -> i64 {
    target.value(&lock(), owner).map_or(0, |e| e.author)
}
pub(crate) fn text(owner: i64, target: Target, author: bool) -> *mut c_void {
    let s = lock();
    string(target.value(&s, owner).and_then(|e| {
        if author {
            s.profiles.get(&e.author)?.name.as_deref()
        } else {
            e.text.as_deref()
        }
    }))
}
pub(crate) fn image(owner: i64, target: Target, author: bool) -> [u8; 16] {
    let s = lock();
    target
        .value(&s, owner)
        .and_then(|e| {
            if author {
                s.profiles.get(&e.author)?.image
            } else {
                e.image
            }
        })
        .map_or([u8::MAX; 16], Key::bytes)
}
pub(crate) enum Field {
    Kind,
    Time,
    Likes,
    Comments,
}
pub(crate) fn number(owner: i64, target: Target, field: Field) -> u32 {
    target.value(&lock(), owner).map_or(0, |e| match field {
        Field::Kind => e.kind,
        Field::Time => pack_time(e.time),
        Field::Likes => e.likes,
        Field::Comments => e.count(),
    })
}
pub(crate) fn liked(owner: i64, target: Target) -> i8 {
    i8::from(target.value(&lock(), owner).is_some_and(|e| e.liked))
}
pub(crate) fn to_me(owner: i64, id: i64) -> i8 {
    i8::from(
        Target::Post(id)
            .value(&lock(), owner)
            .is_some_and(|e| e.category & 1 != 0),
    )
}
pub(crate) fn tied(post: i64) -> i8 {
    let s = lock();
    i8::from(s.current_save.is_some_and(|id| {
        s.own()
            .and_then(|p| Target::Post(post).get(p))
            .is_some_and(|e| e.save_id == Some(id))
    }))
}
pub(crate) fn offline_count() -> i32 {
    lock().own().map_or(0, |p| p.wall.offline_count)
}
// The retail getter ignores the supplied index and returns a zero ID.
pub(crate) const fn offline_id(_index: i32) -> i64 {
    0
}
pub(crate) fn clear_offline() {
    let mut s = lock();
    let Some(owner) = s.own_id else {
        return;
    };
    let Some(p) = s.profiles.get_mut(&owner) else {
        return;
    };
    let Some(first) = p.wall.items.first() else {
        return;
    };
    let mark = first.id;
    let notify = p.wall.offline_count == 0;
    p.wall.last_notice = Some(mark);
    p.wall.offline_count = 0;
    drop(s);
    if notify {
        online::dispatch("last_offline_notice", json!([owner, mark]));
    }
}
pub(crate) fn broadcast(owner: i64, id: i64) -> i8 {
    i8::from(
        Target::Post(id)
            .value(&lock(), owner)
            .and_then(|e| e.broadcast)
            .unwrap_or(true),
    )
}

pub(crate) fn fetch(owner: i64, start: u32, max: u32, comments: Option<u32>, filter: u32) -> u32 {
    let system = comments.is_none();
    let callback = if system { 49 } else { 26 };
    let (max, revision) = {
        let mut s = lock();
        let now = s.server_time;
        let limit = s.invite_minutes;
        let cap = if !system && s.own_id != Some(owner) {
            max.min(20)
        } else {
            max
        };
        let p = s.profiles.entry(owner).or_default();
        let w = if system {
            &mut p.system_wall
        } else {
            &mut p.wall
        };
        w.filter = Some(filter);
        if w.pending {
            return 0;
        }
        if (system || w.loaded) && !w.items.is_empty() {
            if !system {
                w.expire(now, limit);
            }
            let n = s.displayed(owner, system).count();
            drop(s);
            events::social(callback, 0, n as i64);
            return 0;
        }
        w.pending = true;
        w.loaded = true;
        (cap, s.revision.clone())
    };
    let status = if let Some(limit) = comments {
        request("get_wall", json!([owner, start, max, limit, filter]))
    } else {
        request("get_system_wall", json!([owner, start, max, 31]))
    };
    if status != 0 {
        let mut s = lock();
        if std::sync::Arc::ptr_eq(&revision, &s.revision) {
            if let Some(p) = s.profiles.get_mut(&owner) {
                let w = if system {
                    &mut p.system_wall
                } else {
                    &mut p.wall
                };
                w.pending = false;
                w.loaded = false;
            }
        }
        drop(s);
        events::social(callback, status, 0);
    }
    0
}
pub(crate) fn comments(owner: i64, post: i64, limit: u32) -> u32 {
    let result = request("get_comments", json!([owner, post, limit]));
    if result != 0 {
        events::social(27, result, 0);
    }
    0
}
pub(crate) fn remove(owner: i64, target: Target) -> u32 {
    let (operation, args) = {
        let mut s = lock();
        let pair = match target {
            Target::Post(id) => {
                let name = match target.value(&s, owner) {
                    Some(e) if matches!(e.kind, 1024 | 2048) && e.system_gift => None,
                    Some(e) if matches!(e.kind, 1024 | 2048) => Some("delete_gift"),
                    _ => Some("delete_post"),
                };
                (name, json!([owner, id]))
            }
            Target::Comment(id, comment) => (Some("delete_comment"), json!([owner, id, comment])),
            Target::System(_) => return 1,
        };
        for p in s.profiles.values_mut() {
            if let Some(e) = target.get_mut(p) {
                if std::mem::replace(&mut e.hidden, true) {
                    continue;
                }
                if let Target::Comment(id, _) = target {
                    if let Some(n) = Target::Post(id)
                        .get_mut(p)
                        .and_then(|e| e.comment_count.as_mut())
                    {
                        *n = n.saturating_sub(1);
                    }
                }
            }
        }
        pair
    };
    operation.map_or(0, |op| request(op, args))
}
pub(crate) fn like(owner: i64, target: Target) -> u32 {
    let (operation, args) = {
        let mut s = lock();
        let Some(item) = target.value(&s, owner) else {
            return 0;
        };
        if item.liked {
            return 0;
        }
        let next = item.likes.saturating_add(1);
        for (&id, p) in &mut s.profiles {
            if matches!(target, Target::System(_)) && id != owner {
                continue;
            }
            if let Some(e) = target.get_mut(p) {
                e.liked = true;
                e.likes = e.likes.max(next);
            }
        }
        match target {
            Target::System(id) => ("like_system_post", json!([owner, id])),
            Target::Post(id) => ("like_post", json!([owner, id])),
            Target::Comment(id, c) => ("like_comment", json!([owner, id, c])),
        }
    };
    request(operation, args)
}
pub(crate) fn hide(owner: i64, id: i64) -> u32 {
    request("hide_post", json!([owner, id]))
}
pub(crate) fn flag(owner: i64, id: i64, comment: Option<i64>, reason: u32) -> u32 {
    if let Some(c) = comment {
        request("flag_comment", json!([owner, id, c, reason]))
    } else {
        request("flag_post", json!([owner, id, reason]))
    }
}
pub(crate) fn share(id: i64, service: u32) -> u32 {
    if lock().own_id.is_none() {
        return 1;
    }
    request("post_to_social", json!([id, service]))
}

static LOCAL: AtomicI64 = AtomicI64::new(1_i64 << 48);

impl Snapshot {
    fn add_pending(
        &mut self,
        owner: i64,
        post: Option<i64>,
        body: String,
        author: i64,
    ) -> Option<i64> {
        let now = self.server_time;
        let w = &mut self.profiles.entry(owner).or_default().wall;
        let parent = if let Some(id) = post {
            let p = Entry::find_mut(&mut w.items, id)?;
            if p.hidden {
                return None;
            }
            Some(p)
        } else {
            None
        };
        let local = LOCAL.fetch_add(1, Ordering::Relaxed);
        let entry = Entry {
            id: -1,
            local: Some(local),
            text: Some(body),
            author,
            time: now,
            kind: 1,
            category: 2,
            ..Default::default()
        };
        if let Some(parent) = parent {
            if let Some(n) = parent.comment_count.as_mut() {
                *n = n.saturating_add(1);
            }
            Entry::insert(&mut parent.comments, entry);
        } else {
            Entry::insert(&mut w.items, entry);
        }
        Some(local)
    }
}
pub(crate) fn send(
    owner: i64,
    post: Option<i64>,
    value: Option<Vec<u16>>,
    image: Option<[u8; 16]>,
) -> u32 {
    let Some(author) = lock().own_id else {
        return 0;
    };
    let callback = if post.is_some() { 47 } else { 44 };
    let Some(body) = decode(value).filter(|v| !v.is_empty() && v != "(null)") else {
        events::social(callback, 10, 0);
        return 0;
    };
    let (local, revision) = {
        let mut s = lock();
        let local = if image.is_some() {
            None
        } else {
            s.add_pending(owner, post, body.clone(), author)
        };
        (local, s.revision.clone())
    };
    let (op, args) = if let Some(id) = post {
        ("send_comment", json!([owner, id, body, local]))
    } else if let Some(bytes) = image {
        let key = crate::resources::managed_key(bytes);
        (
            "send_post_image",
            json!([owner, body, key.type_id, key.group, key.instance]),
        )
    } else {
        ("send_post", json!([owner, body, local]))
    };
    let status = request(op, args);
    if status != 0 {
        let mut s = lock();
        if std::sync::Arc::ptr_eq(&revision, &s.revision) {
            if let (Some(local), Some(p)) = (local, s.profiles.get_mut(&owner)) {
                if let Some(id) = post {
                    if let Some(parent) = Entry::find_mut(&mut p.wall.items, id) {
                        parent.comments.retain(|c| c.local != Some(local));
                        if let Some(n) = parent.comment_count.as_mut() {
                            *n = n.saturating_sub(1);
                        }
                    }
                } else {
                    p.wall.items.retain(|e| e.local != Some(local));
                }
            }
        }
        drop(s);
        events::social(callback, status, 0);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_id_remains_addressable_after_confirmation() {
        let mut s = Snapshot::default();
        let temp = s.add_pending(5, None, "body".into(), 1).unwrap();
        let c = s.add_pending(5, Some(temp), "reply".into(), 2).unwrap();
        let w = &mut s.profiles.get_mut(&5).unwrap().wall;
        w.items[0].id = 42;
        assert_eq!(Target::Comment(temp, c).value(&s, 5).unwrap().author, 2);
        assert_eq!(Target::Post(42).value(&s, 5).unwrap().count(), 1);
    }
    #[test]
    fn unsubscribed_author_can_post_directly_and_invites_expire() {
        let mut s = Snapshot {
            own_id: Some(1),
            ..Default::default()
        };
        let p = s.profiles.entry(1).or_default();
        p.friends.push(Friend {
            id: 2,
            status: 0,
            active: true,
            subscribed: false,
            interaction: [0; 5],
        });
        for (kind, category) in [(1, 1), (1, 8), (4, 8)] {
            p.wall.items.push(Entry {
                author: 2,
                kind,
                category,
                time: [2024, 2, 29, 23, 30],
                ..Default::default()
            });
        }
        assert_eq!(s.displayed(1, false).count(), 2);
        s.profiles
            .get_mut(&1)
            .unwrap()
            .wall
            .expire([2024, 3, 1, 0, 0], Some(30));
        assert_eq!(s.displayed(1, false).count(), 1);
        assert_eq!(s.displayed(1, false).next().unwrap().category, 1);
    }
}
