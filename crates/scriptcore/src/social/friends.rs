//! The search filter numbers differ from the list status numbers.
use super::*;

const ALL: u32 = 6;
const RECENT: u32 = 7;
const MISSING: u32 = 9;
fn category(filter: u32) -> u32 {
    match filter {
        1 => 1,
        2 => 0,
        3 => 2,
        4 => 4,
        5 => 5,
        6 => RECENT,
        _ => ALL,
    }
}
#[derive(Clone, Copy, Default, Deserialize)]
#[serde(default)]
pub(super) struct Order {
    filter: u32,
    sort: u32,
    reverse: bool,
}

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct ResultRow {
    id: i64,
    name: Option<String>,
    image: Key,
}

impl Snapshot {
    fn group(&self, id: i64, status: u32) -> Vec<&Friend> {
        let Some(profile) = self.profiles.get(&id) else {
            return Vec::new();
        };
        if status > RECENT {
            return Vec::new();
        }
        let mut items: Vec<_> = profile
            .friends
            .iter()
            .filter(|f| {
                f.active
                    && f.status < ALL
                    && (f.status == status || status == ALL || status == RECENT && f.status == 0)
            })
            .collect();
        if status == RECENT {
            items.sort_by_key(|f| std::cmp::Reverse(f.interaction));
            items.truncate(16);
        }
        if let Some(order) = profile
            .friend_order
            .filter(|o| category(o.filter) == status)
        {
            items.sort_by(|a, b| {
                let cmp = if order.sort == 2 {
                    b.interaction.cmp(&a.interaction)
                } else {
                    let name = |f: &Friend| {
                        self.profiles
                            .get(&f.id)
                            .and_then(|p| p.name.as_deref())
                            .unwrap_or("")
                    };
                    name(a)
                        .bytes()
                        .map(|c| c.to_ascii_lowercase())
                        .cmp(name(b).bytes().map(|c| c.to_ascii_lowercase()))
                };
                if order.reverse && order.sort <= 4 {
                    cmp.reverse()
                } else {
                    cmp
                }
            });
        }
        items
    }
    fn friend(&self, id: i64) -> Option<&Friend> {
        self.own()?.friends.iter().find(|f| f.id == id)
    }
    fn friend_at(&self, id: i64, index: u32, status: u32) -> Option<&Friend> {
        self.group(id, status).get(index as usize).copied()
    }
    fn apply(&mut self, id: i64, action: Action) {
        let Some(user) = self.own_id else { return };
        let status = match action {
            Action::Accept => 0,
            Action::Invite => 1,
            Action::Block => 4,
            Action::Remove | Action::Unblock | Action::Reject => MISSING,
        };
        if matches!(action, Action::Invite | Action::Block) && !self.profiles.contains_key(&id) {
            let row = self.search.iter().find(|r| r.id == id);
            let profile = Profile {
                name: row.and_then(|r| r.name.clone()),
                image: row.map(|r| r.image),
                ..Default::default()
            };
            self.profiles.insert(id, profile);
        }
        let me = self.profiles.entry(user).or_default();
        if let Some(f) = me.friends.iter_mut().find(|f| f.id == id) {
            f.status = status;
        } else if matches!(action, Action::Invite | Action::Block) {
            me.friends.push(Friend {
                id,
                status,
                active: true,
                subscribed: true,
                interaction: [1, 1, 1, 0, 0],
            });
            me.friends_changed = true;
        }
        me.friend_order = None;
        if matches!(action, Action::Block | Action::Remove) {
            self.hide_requests(user, id);
        }
    }
}
pub(crate) fn has() -> i8 {
    i8::from(
        lock().own().is_some_and(|p| {
            p.friends_known || p.friends.iter().any(|f| f.active && f.status == 0)
        }),
    )
}
pub(crate) fn changed(id: i64) -> i8 {
    i8::from(
        lock()
            .profiles
            .get_mut(&id)
            .is_some_and(|p| std::mem::take(&mut p.friends_changed)),
    )
}
pub(crate) fn status(id: i64) -> u32 {
    lock().friend(id).map_or(MISSING, |f| f.status)
}
pub(crate) fn status_at(id: i64, index: u32) -> u32 {
    lock().friend_at(id, index, ALL).map_or(0, |f| f.status)
}
pub(crate) fn count(id: i64, status: u32) -> u32 {
    lock().group(id, status).len() as u32
}
pub(crate) fn account(id: i64, index: u32, status: u32) -> i64 {
    lock().friend_at(id, index, status).map_or(0, |f| f.id)
}
pub(crate) fn label(id: i64, index: u32, status: u32, description: bool) -> *mut c_void {
    let s = lock();
    string(
        s.friend_at(id, index, status)
            .and_then(|f| s.profiles.get(&f.id))
            .and_then(|p| {
                if description {
                    p.description.as_deref()
                } else {
                    p.name.as_deref()
                }
            }),
    )
}
pub(crate) fn portrait(id: i64, index: u32, status: u32) -> [u8; 16] {
    let s = lock();
    s.friend_at(id, index, status).map_or([0; 16], |f| {
        s.profiles
            .get(&f.id)
            .and_then(|p| p.image)
            .map_or([u8::MAX; 16], Key::bytes)
    })
}

pub(crate) fn fetch(id: i64, start: u32, max: u32, filter: u32, sort: u32, direction: u32) -> u32 {
    {
        let mut s = lock();
        let p = s.profiles.entry(id).or_default();
        p.friend_order = Some(Order {
            filter,
            sort,
            reverse: direction != 0,
        });
        if p.friends_loaded && p.friends.iter().any(|f| f.active && f.status < ALL) {
            if !p.fetching_friends {
                let status = if filter == 6 { ALL } else { category(filter) };
                let n = s.group(id, status).len() as i64;
                drop(s);
                events::social(4, 0, n);
            }
            return 0;
        }
        p.fetching_friends = true;
        p.friends_loaded = true;
    }
    let result = request(
        "get_friends",
        json!([id, start, max, filter, sort, direction]),
    );
    if result != 0 {
        if let Some(p) = lock().profiles.get_mut(&id) {
            p.fetching_friends = false;
            p.friends_loaded = false;
        }
        events::social(4, result, 0);
    }
    // The asynchronous completion reports the outcome of this particular API.
    0
}
pub(crate) fn find(id: i64, term: Option<Vec<u16>>, options: [i64; 7]) -> u32 {
    {
        let mut s = lock();
        s.search.clear();
        s.search_count = None;
    }
    let [status, within, product, start, max, sort, direction] = options;
    request(
        "search_friend",
        json!([
            id,
            decode(term),
            status,
            within,
            product,
            start,
            max,
            sort,
            direction
        ]),
    )
}
pub(crate) fn request_count(status: u32) -> u32 {
    lock().search.clear();
    request("friend_count", json!([status]))
}
pub(crate) fn results() -> u32 {
    let s = lock();
    s.search_count.unwrap_or(s.search.len() as u32)
}
pub(crate) fn result_account(index: u32) -> i64 {
    lock().search.get(index as usize).map_or(0, |r| r.id)
}
pub(crate) fn result_name(index: u32) -> *mut c_void {
    string(
        lock()
            .search
            .get(index as usize)
            .and_then(|r| r.name.as_deref()),
    )
}
pub(crate) fn result_image(index: u32) -> [u8; 16] {
    lock()
        .search
        .get(index as usize)
        .map_or([0; 16], |r| r.image.badge())
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Invite,
    Block,
    Unblock,
    Accept,
    Reject,
    Remove,
}
pub(crate) fn change(id: i64, action: Action) {
    let (operation, callback) = match action {
        Action::Invite => ("invite_friend", 19),
        Action::Block => ("block_friend", 20),
        Action::Unblock => ("unblock_friend", 21),
        Action::Accept => ("accept_friend", 22),
        Action::Reject => ("reject_friend", 23),
        Action::Remove => ("remove_friend", 24),
    };
    let (revision, old) = {
        let s = lock();
        if s.own_id.is_none() {
            return;
        }
        (
            s.revision.clone(),
            s.friend(id).map_or(MISSING, |f| f.status),
        )
    };
    let result = request(operation, json!([id, old]));
    if result != 0 {
        events::social(callback, result, id);
        return;
    }
    let mut s = lock();
    // Synchronous providers can return a fresh authoritative list in dispatch.
    if std::sync::Arc::ptr_eq(&s.revision, &revision) {
        s.apply(id, action);
    }
}

pub(crate) fn subscribed(id: i64) -> i8 {
    let s = lock();
    i8::from(s.own().is_some() && s.friend(id).map_or(true, |f| f.subscribed))
}
pub(crate) fn subscribe(id: i64, value: i32) {
    let (revision, user, old) = {
        let s = lock();
        let Some(user) = s.own_id else {
            return;
        };
        (
            s.revision.clone(),
            user,
            s.friend(id).is_some_and(|f| f.subscribed),
        )
    };
    let result = request("subscribe_friend", json!([id, value, old]));
    if result != 0 {
        events::social(25, result, id);
        return;
    }
    let enabled = value as u8 != 0;
    {
        let mut s = lock();
        if std::sync::Arc::ptr_eq(&s.revision, &revision) {
            if let Some(f) = s
                .profiles
                .get_mut(&user)
                .and_then(|p| p.friends.iter_mut().find(|f| f.id == id))
            {
                f.subscribed = enabled;
            }
        }
    }
    if enabled {
        request("get_wall", json!([user, 0, 60, 3, 0]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn counts_and_views_use_distinct_filter_numbers() {
        let mut s = Snapshot {
            own_id: Some(23),
            ..Default::default()
        };
        for id in 1..=19 {
            s.apply(id, Action::Invite);
            if id != 2 {
                s.apply(id, Action::Accept);
            }
            s.profiles.get_mut(&23).unwrap().friends[id as usize - 1].interaction =
                [2026, 11, id as u32, 12, 0];
        }
        assert_eq!(s.group(23, ALL).len(), 19);
        assert_eq!(s.group(23, category(2)).len(), 18);
        assert_eq!(s.group(23, RECENT).len(), 16);
        assert_eq!(s.friend_at(23, 0, RECENT).unwrap().id, 19);
        s.apply(19, Action::Remove);
        assert_eq!(s.group(23, ALL).len(), 18);
        assert_eq!(s.friend_at(23, 0, RECENT).unwrap().id, 18);
        assert!(s.friend_at(23, 0, u32::MAX).is_none());
    }
}
