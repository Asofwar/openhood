//! The first two slots manage incoming visits, the remaining four departures.
//! Transfer state is provided by the application. No packages are sent here.
use super::*;

const NONE: i32 = 6;
fn none() -> i32 {
    NONE
}
fn empty() -> i32 {
    15
}
fn absent() -> i32 {
    -1
}
fn unassigned() -> i64 {
    -1
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Slot {
    #[serde(default = "empty")]
    state: i32,
    #[serde(default = "absent")]
    id: i32,
    #[serde(default = "absent")]
    server_slot: i32,
    #[serde(default = "unassigned")]
    host: i64,
    #[serde(default = "unassigned")]
    owner: i64,
    #[serde(default = "unassigned")]
    post: i64,
    guid: i64,
    career: i64,
    level: i32,
    gift: i32,
    name: Option<String>,
    image: Option<Key>,
}
#[derive(Deserialize)]
struct Message {
    sender: i64,
    recipient: i64,
    kind: i32,
    value: i32,
    id: i32,
    text: Option<String>,
}
#[derive(Deserialize)]
pub(super) struct Manager {
    slots: [Slot; 6],
    #[serde(default = "none")]
    hosting: i32,
    #[serde(default = "none")]
    uploading: i32,
    #[serde(default = "none")]
    previous: i32,
    #[serde(default)]
    phase: i32,
    #[serde(default)]
    resource: Key,
    #[serde(default)]
    messages: Vec<Message>,
    #[serde(default)]
    next_message: i32,
}
impl Manager {
    fn slot(&self, slot: i32) -> Option<&Slot> {
        self.slots.get(slot as usize)
    }
    fn available(&self) -> i32 {
        (2..6)
            .find(|&n| {
                let state = self.slots[n as usize].state;
                state >= 7 && !matches!(state, 9..=11)
            })
            .unwrap_or(NONE)
    }
    fn message(&self, id: i32) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id)
    }
    fn add_message(
        &mut self,
        sender: i64,
        recipient: i64,
        kind: i32,
        value: i32,
        text: Option<String>,
    ) -> i32 {
        while self.message(self.next_message).is_some() {
            self.next_message = self.next_message.wrapping_add(1);
        }
        let id = self.next_message;
        self.next_message = id.wrapping_add(1);
        self.messages.insert(
            0,
            Message {
                id,
                sender,
                recipient,
                kind,
                value,
                text,
            },
        );
        id
    }
    fn fail(&mut self, code: u32) {
        let mut reported = false;
        for n in [self.uploading, self.hosting] {
            if let Some(slot) = self.slots.get_mut(n as usize) {
                slot.state = 16;
                events::social(72, code, i64::from(n));
                reported = true;
            }
        }
        self.uploading = NONE;
        if self.hosting != NONE {
            self.phase = 0;
            self.hosting = NONE;
        }
        if !reported {
            events::social(72, code, i64::from(NONE));
        }
    }
}
impl Snapshot {
    fn slot(&self, n: i32) -> Option<&Slot> {
        self.passport.as_ref()?.slot(n)
    }
}
fn status_code(n: i32, state: i32) -> i32 {
    let incoming = n == 0 || n == 1;
    match state {
        1..=3 => 24 + state,
        4 => 30,
        5 => 28,
        6 => 29,
        8 => 35,
        9 => 36,
        10 | 11 if incoming => 35,
        10 => 37,
        11 => 38,
        12 => {
            if incoming {
                34
            } else {
                32
            }
        }
        13 => {
            if incoming {
                33
            } else {
                31
            }
        }
        _ => 0,
    }
}
pub(crate) fn status(n: i32) -> i32 {
    lock().slot(n).map_or(0, |slot| status_code(n, slot.state))
}
pub(crate) fn available() -> i32 {
    lock().passport.as_ref().map_or(NONE, Manager::available)
}
pub(crate) fn active() -> i8 {
    i8::from(
        lock()
            .passport
            .as_ref()
            .is_some_and(|p| (1..=4).contains(&p.phase) || p.uploading != NONE),
    )
}
pub(crate) fn id(n: i32) -> i32 {
    lock().slot(n).map_or(-1, |slot| slot.id)
}
pub(crate) fn level(n: i32) -> i32 {
    lock().slot(n).map_or(0, |slot| slot.level)
}
pub(crate) fn gift(n: i32) -> i32 {
    lock().slot(n).map_or(0, |slot| slot.gift)
}
pub(crate) enum Number {
    Host,
    Owner,
    Guid,
    Career,
}
pub(crate) fn number(n: i32, field: Number) -> i64 {
    let s = lock();
    let slot = s.slot(n);
    match field {
        Number::Host => slot.map_or(-1, |r| r.host),
        Number::Owner => slot.map_or(-1, |r| r.owner),
        Number::Guid => slot.map_or(0, |r| r.guid),
        Number::Career => slot.map_or(0, |r| r.career),
    }
}
pub(crate) fn name(n: i32, invitee: bool) -> *mut c_void {
    let s = lock();
    string(s.slot(n).and_then(|r| {
        if invitee {
            if r.host == -1 {
                return None;
            }
            s.profiles.get(&r.host)?.name.as_deref()
        } else {
            r.name.as_deref()
        }
    }))
}
pub(crate) fn image(n: i32) -> [u8; 16] {
    lock()
        .slot(n)
        .and_then(|slot| slot.image)
        .map_or([255; 16], Key::bytes)
}
pub(crate) fn resource() -> [u8; 16] {
    lock()
        .passport
        .as_ref()
        .map_or([0; 16], |p| p.resource.bytes())
}
pub(crate) fn sender(id: i32) -> i64 {
    lock()
        .passport
        .as_ref()
        .and_then(|p| p.message(id))
        .map_or(0, |m| m.sender)
}
pub(crate) fn message(id: i32, kind: bool) -> i32 {
    lock()
        .passport
        .as_ref()
        .and_then(|p| p.message(id))
        .map_or(-2, |m| if kind { m.kind } else { m.value })
}
pub(crate) fn body(id: i32) -> *mut c_void {
    string(
        lock()
            .passport
            .as_ref()
            .and_then(|p| p.message(id))
            .and_then(|m| m.text.as_deref()),
    )
}

pub(crate) fn reply(id: i32, raw: Option<Vec<u16>>) -> i32 {
    let recipient = {
        let s = lock();
        let Some(m) = s.passport.as_ref().and_then(|p| p.message(id)) else {
            return -1;
        };
        if Some(m.sender) == s.own_id {
            m.recipient
        } else {
            m.sender
        }
    };
    send(recipient, None, 2, -1, decode(raw))
}
pub(crate) fn send_value(n: i32, kind: i32, value: i32) -> i32 {
    let recipient = lock().slot(n).map_or(-1, |p| p.owner);
    send(recipient, Some(n), kind, value, None)
}
fn send(recipient: i64, slot: Option<i32>, kind: i32, value: i32, text: Option<String>) -> i32 {
    if recipient <= 0 {
        return -1;
    }
    let (id, revision) = {
        let mut s = lock();
        let Some(sender) = s.own_id else {
            return -1;
        };
        let Some(p) = s.passport.as_mut() else {
            return -1;
        };
        let id = p.add_message(sender, recipient, kind, value, text.clone());
        (id, s.revision.clone())
    };
    let result = request(
        "passport_message",
        json!([recipient, kind, value, text, id, slot]),
    );
    let mut s = lock();
    if std::sync::Arc::ptr_eq(&revision, &s.revision) {
        if let Some(p) = s.passport.as_mut() {
            if result != 0 {
                p.messages.retain(|m| m.id != id);
            } else if kind == 1 {
                if let Some(slot) = slot.and_then(|n| p.slots.get_mut(n as usize)) {
                    slot.gift = value;
                }
            }
        }
    }
    drop(s);
    if result == 0 {
        id
    } else {
        events::social(74, result, i64::from(id));
        -1
    }
}

pub(crate) fn reset(n: i32) {
    if let Some(slot) = lock()
        .passport
        .as_mut()
        .and_then(|m| m.slots.get_mut(n as usize))
    {
        slot.state = 15;
    }
}
pub(crate) fn clear() {
    if let Some(m) = lock().passport.as_mut() {
        for slot in &mut m.slots {
            slot.state = 15;
        }
    }
    online::dispatch("clear_passport", json!([]));
}
pub(crate) fn failed(code: i32) {
    let mut s = lock();
    if let Some(m) = s.passport.as_mut() {
        m.fail(code as u32);
    } else {
        events::social(72, code as u32, i64::from(NONE));
    }
}

pub(crate) fn cancel(n: i32) {
    cancel_inner(n, true);
}
fn cancel_inner(n: i32, notify: bool) {
    let (post, active, passport) = {
        let mut s = lock();
        let Some(slot) = s
            .passport
            .as_mut()
            .and_then(|p| p.slots.get_mut(n as usize))
        else {
            return;
        };
        let active = slot.state < 7 || matches!(slot.state, 9..=11);
        let post = if slot.state < 7 && slot.post >= 0 {
            Some(std::mem::replace(&mut slot.post, -1))
        } else {
            None
        };
        slot.state = 7;
        let passport = slot.id;
        if let Some(post) = post {
            s.hide_invitation(post);
        }
        (post, active, passport)
    };
    if let Some(post) = post {
        online::dispatch("cancel_invitation", json!([post]));
    }
    if active && notify {
        online::dispatch("cancel_passport", json!([n, passport]));
    }
}
pub(crate) fn complete(result: i32) {
    let (slot, id) = {
        let mut s = lock();
        let Some(m) = s.passport.as_mut() else {
            return;
        };
        let n = std::mem::replace(&mut m.hosting, NONE);
        if n != 0 && n != 1 {
            return;
        }
        if result == 2 {
            m.previous = n;
        }
        (n, m.slots[n as usize].id)
    };
    online::dispatch("complete_passport", json!([slot, id, result]));
}
pub(crate) fn invite(user: i64, passport: i32, fields: [Option<Vec<u16>>; 3]) {
    if lock().own_id.is_none() {
        return;
    }
    cancel_inner(1, false);
    let [career, level, venue] = fields.map(decode);
    {
        let mut s = lock();
        let Some(p) = s.passport.as_mut() else {
            return;
        };
        let slot = &mut p.slots[1];
        slot.owner = user;
        slot.host = user;
        slot.id = passport;
    }
    let result = request("invite_sim", json!([user, passport, career, level, venue]));
    if result != 0 {
        events::social(58, result, 1);
    }
}

pub(crate) fn post_id(id: i64) -> i32 {
    let s = lock();
    let Some(invite) = s.invitation(id) else {
        return -1;
    };
    if invite.kind == 256 {
        if let Some(slot) = s.slot(1).filter(|p| p.state == 5) {
            return slot.id;
        }
    }
    invite.passport
}
pub(crate) fn valid(id: i64) -> i8 {
    let (owner, user, slot) = {
        let s = lock();
        let Some(owner) = s.own_id else {
            return 0;
        };
        let Some(invite) = s.invitation(id).filter(|i| !i.hidden) else {
            return 0;
        };
        if invite.expired {
            drop(s);
            wall::remove(owner, wall::Target::Post(id));
            return 0;
        }
        if invite.kind == 256 {
            let Some(slot) = s.slot(1).filter(|p| p.state == 5) else {
                return 0;
            };
            (owner, slot.host, slot.server_slot)
        } else {
            (owner, invite.author, invite.slot)
        }
    };
    // A synchronous callback may replace the wall. Read the updated invitation.
    online::dispatch("check_invitation", json!([user, slot, id]));
    let current = lock().invitation(id);
    if current
        .is_some_and(|i| !i.hidden && matches!((i.kind, i.status), (2, 1) | (4, 2) | (256, 4)))
    {
        return 1;
    }
    if current.is_some_and(|i| !i.hidden) {
        wall::remove(owner, wall::Target::Post(id));
    }
    0
}
pub(crate) fn accept(id: i64) {
    let (n, peer, remote) = {
        let mut s = lock();
        let invite = if id == -1 { None } else { s.invitation(id) };
        let Some(m) = s.passport.as_mut() else {
            return;
        };
        let n = if id == -1 || invite.is_some_and(|r| r.kind == 256) {
            if m.slots[1].state != 5 {
                return;
            }
            if id != -1 {
                m.slots[1].post = id;
            }
            1
        } else if let Some(r) = invite {
            let slot = &mut m.slots[0];
            slot.owner = r.author;
            slot.server_slot = r.slot;
            slot.post = id;
            0
        } else {
            m.fail(39);
            return;
        };
        m.hosting = n;
        m.previous = NONE;
        let slot = &m.slots[n as usize];
        (n, slot.owner, slot.server_slot)
    };
    let result = request("accept_passport", json!([id, n, peer, remote]));
    if result != 0 {
        failed(result as i32);
    }
}
pub(crate) fn reject(id: i64) {
    let invite = {
        let mut s = lock();
        let invite = s.invitation(id);
        s.hide_invitation(id);
        invite
    };
    online::dispatch(
        "reject_passport",
        json!([id, invite.map(|r| r.author), invite.map(|r| r.slot)]),
    );
}

/// Reserve a departure only after the transfer was encoded. A replying
/// Sim inherits the author of the post as owner, with no assigned host.
pub(crate) enum Destination {
    Send {
        user: i64,
        details: [Option<Vec<u16>>; 3],
    },
    Reply {
        post: u32,
    },
}

pub(crate) struct Departure {
    pub passport: i32,
    pub index: u32,
    pub guid: i64,
    pub career: i64,
    pub level: i32,
    pub sim: String,
}

fn reserve(m: &mut Manager, d: &Departure, owner: i64, host: i64, post: i64) -> bool {
    if m.uploading != NONE {
        return false;
    }
    let Some(slot) = m.slots.get_mut(d.index as usize) else {
        return false;
    };
    m.uploading = d.index as i32;
    *slot = Slot {
        id: d.passport,
        owner,
        host,
        post,
        state: 0,
        server_slot: NONE,
        guid: d.guid,
        career: d.career,
        level: d.level,
        gift: -1,
        name: Some(d.sim.clone()),
        image: None,
    };
    true
}

pub(crate) fn upload(destination: Destination, d: Departure, package: Vec<u8>) -> i8 {
    let (op, owner, host, post, details) = match destination {
        Destination::Send { user, details } => {
            let details = details.map(decode);
            if details.iter().any(Option::is_none) {
                return 0;
            }
            ("create_host_my_sim", user, user, -1, details)
        }
        Destination::Reply { post } => {
            let post = i64::from(post);
            let owner = lock().invitation(post).map_or(-1, |i| i.author);
            (
                "accept_send_me_your_sim",
                owner,
                -1,
                post,
                [None, None, None],
            )
        }
    };
    let accepted = lock()
        .passport
        .as_mut()
        .is_some_and(|m| reserve(m, &d, owner, host, post));
    if !accepted {
        return 0;
    }
    // The package belongs to this request, independent of the travel bin.
    // Keep the dispatch lock-free, as the provider may publish a new snapshot.
    let args = json!([host, post, d.passport, d.index, d.guid, d.career, d.level, d.sim, details]);
    let result = crate::online::with_payload(package, |handle, length| {
        request(op, json!([args, handle, length]))
    });
    if result == 0 {
        return 1;
    }
    if let Some(m) = lock().passport.as_mut().filter(|m| {
        m.uploading == d.index as i32
            && m.slot(m.uploading)
                .is_some_and(|r| r.id == d.passport && r.guid == d.guid)
    }) {
        m.fail(result);
    }
    0
}

#[cfg(test)]
mod tests {
    #[test]
    fn reserve_departure_preserves_owner_and_rejects_second_upload() {
        let mut m: Manager = serde_json::from_str(r#"{"slots":[{},{},{},{},{},{}]}"#).unwrap();
        let d = Departure {
            passport: 7,
            index: 2,
            guid: 21,
            career: 8,
            level: 5,
            sim: "A".into(),
        };
        assert!(reserve(&mut m, &d, 18, -1, 99));
        assert!(!reserve(&mut m, &d, 19, 19, -1));
        let s = &m.slots[2];
        assert_eq!(
            (s.id, s.owner, s.host, s.post, s.server_slot, s.gift),
            (7, 18, -1, 99, NONE, -1)
        );
    }
    use super::*;
    #[test]
    fn travel_slots_exclude_hosts_and_busy_transfers() {
        let mut m: Manager = serde_json::from_str(
            r#"{"slots":[{},{},{"state":4},{"state":10},{"state":11},{"state":7}]}"#,
        )
        .unwrap();
        assert_eq!(m.available(), 5);
        m.slots[5].state = 9;
        assert_eq!(m.available(), 6);
        m.slots[3].state = 15;
        assert_eq!(m.available(), 3);
        assert_eq!((status_code(1, 10), status_code(2, 10)), (35, 37));
        assert_eq!((status_code(0, 13), status_code(5, 13)), (33, 31));
        assert!(m.slot(-1).is_none());
    }
}
