//! Gift metadata lives on wall entries. The account counters live separately.
use super::*;

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Gift {
    name: Option<String>,
    hal: Option<String>,
    params: Option<String>,
    image: Option<String>,
    required: u32,
    parameter: i32,
    packed: u32,
    accepted: bool,
}
impl Gift {
    fn kind(&self) -> i32 {
        (self.packed & 0xffff) as i32
    }
}
#[derive(Default, Deserialize)]
#[serde(default)]
pub(in crate::social) struct Counters {
    pending: i32,
    recent: i32,
    total: i32,
    first: i64,
    now: i64,
}
impl Counters {
    pub(in crate::social) fn begin_session(&mut self) {
        self.reset(true);
        self.now = 0;
    }
    fn elapsed(&self) -> i32 {
        if self.first == 0 {
            return 0;
        }
        (self.now as i32).wrapping_sub(self.first as i32).max(0) / 60
    }
    fn reset(&mut self, all: bool) {
        self.recent = 0;
        self.first = 0;
        if all {
            self.pending = 2;
            self.total = 0;
        }
    }
    fn sent(&mut self) {
        self.recent = self.recent.wrapping_add(1);
        self.total = self.total.wrapping_add(1);
    }
}

pub(crate) fn accept(owner: i64, post: i64) {
    if let Some(g) = lock()
        .profiles
        .get_mut(&owner)
        .and_then(|p| Target::Post(post).get_mut(p))
        .and_then(|e| e.gift.as_mut())
    {
        g.accepted = true;
    }
}
pub(crate) fn count(owner: i64) -> u32 {
    let s = lock();
    s.feed(owner, false).map_or(0, |w| {
        w.items
            .iter()
            .filter(|e| {
                !e.hidden
                    && e.kind == 1024
                    && e.gift.as_ref().is_some_and(|g| g.kind() != 2)
                    && (Some(e.author) != s.own_id || e.system_gift)
            })
            .count() as u32
    })
}
pub(crate) enum Text {
    Name,
    Hal,
    Params,
    Image,
}
pub(crate) fn text(owner: i64, post: i64, field: Text) -> *mut c_void {
    let s = lock();
    string(
        Target::Post(post)
            .value(&s, owner)
            .and_then(|e| e.gift.as_ref())
            .and_then(|g| match field {
                Text::Name => g.name.as_deref(),
                Text::Hal => g.hal.as_deref(),
                Text::Params => g.params.as_deref(),
                Text::Image => g.image.as_deref(),
            }),
    )
}
pub(crate) enum Flag {
    DefaultText,
    Accepted,
    System,
}
pub(crate) fn flag(owner: i64, post: i64, field: Flag) -> i8 {
    let s = lock();
    i8::from(Target::Post(post).value(&s, owner).is_some_and(|e| {
        e.gift.as_ref().is_some_and(|g| match field {
            Flag::DefaultText => g.packed >> 16 != 0,
            Flag::Accepted => g.accepted,
            Flag::System => e.system_gift,
        })
    }))
}
pub(crate) fn parameter(owner: i64, post: i64, kind: bool) -> i32 {
    Target::Post(post)
        .value(&lock(), owner)
        .and_then(|e| e.gift.as_ref())
        .map_or(0, |g| if kind { g.kind() } else { g.parameter })
}
pub(crate) fn required(owner: i64, post: i64) -> u32 {
    Target::Post(post)
        .value(&lock(), owner)
        .and_then(|e| e.gift.as_ref())
        .map_or(0x80, |g| g.required)
}

pub(crate) fn send(
    target: i64,
    fields: [Option<Vec<u16>>; 5],
    required: u32,
    parameter: i32,
    kind: i32,
    default_text: i32,
) -> u32 {
    let [params, message, name, hal, image] = fields.map(decode);
    let Some(message) = message.filter(|v| !v.is_empty() && v != "(null)") else {
        return 0;
    };
    let packed = ((default_text as u32) << 16) | (kind as u32 & 0xffff);
    let system = target == -1;
    let (user, local, revision) = {
        let mut s = lock();
        let Some(user) = s.own_id else { return 1 };
        if system
            && s.own().is_some_and(|p| {
                p.wall
                    .items
                    .iter()
                    .any(|e| e.kind == 1024 && e.gift.as_ref().is_some_and(|g| g.kind() == kind))
            })
        {
            return 0;
        }
        let Some(local) = s.add_pending(user, None, message.clone(), user) else {
            return 1;
        };
        let Some(e) = s
            .profiles
            .get_mut(&user)
            .and_then(|p| Target::Post(local).get_mut(p))
        else {
            return 1;
        };
        e.kind = if kind == 3 { 2048 } else { 1024 };
        e.system_gift = system;
        e.gift = Some(Gift {
            name: name.clone(),
            hal: hal.clone(),
            params: params.clone(),
            image: image.clone(),
            required,
            parameter,
            packed,
            accepted: false,
        });
        if system {
            s.gifting.pending = kind;
        }
        (user, local, s.revision.clone())
    };
    if system {
        online::dispatch("pending_gift", json!([kind]));
        return 0;
    }
    let status = request(
        "send_gift",
        json!([target, params, message, name, hal, image, required, parameter, packed, local]),
    );
    let mut s = lock();
    if std::sync::Arc::ptr_eq(&s.revision, &revision) {
        if status == 0 {
            if kind == 1 {
                s.gifting.sent();
            }
        } else if let Some(p) = s.profiles.get_mut(&user) {
            p.wall.items.retain(|e| e.local != Some(local));
        }
    }
    drop(s);
    if status != 0 {
        events::social(94, status, 0);
    }
    0
}
// Both exposed getters read the current window in this build.
pub(crate) fn sent() -> i32 {
    lock().gifting.recent
}
pub(crate) fn pending() -> i32 {
    lock().gifting.pending
}
pub(crate) fn elapsed() -> i32 {
    lock().gifting.elapsed()
}
pub(crate) fn reset(all: bool) {
    lock().gifting.reset(all);
    online::dispatch("reset_gift_limits", json!([all]));
}
pub(crate) fn accept_pending(kind: i32) {
    let mut s = lock();
    if s.gifting.pending != kind {
        return;
    }
    s.gifting.pending = 0;
    drop(s);
    online::dispatch("accept_pending_gift", json!([kind]));
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resetting_a_window_keeps_the_other_counters() {
        let mut c = Counters {
            first: 60,
            now: 179,
            pending: 3,
            ..Default::default()
        };
        c.sent();
        assert_eq!(c.elapsed(), 1);
        c.now = 23;
        assert_eq!(c.elapsed(), 0);
        c.reset(false);
        assert_eq!((c.pending, c.recent, c.total, c.first), (3, 0, 1, 0));
        c.reset(true);
        assert_eq!((c.pending, c.total), (2, 0));
    }
}
