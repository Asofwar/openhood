//! Global listings, per-account earned pages and their independent notifications.
use super::*;

#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Rank {
    points: u32,
    code: i64,
    message: Option<String>,
    description: String,
    image: Option<Key>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Statistic {
    count: u32,
    category: i64,
    earned: u32,
    medal: u32,
    platform: u32,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(super) struct Listings {
    catalog: Vec<Badge>,
    catalog_pending: bool,
    statistics: Vec<Statistic>,
    statistics_pending: bool,
}
impl Listings {
    fn pages(&self) -> &[Badge] {
        if self.catalog_pending {
            &[]
        } else {
            &self.catalog
        }
    }
    fn rows(&self) -> &[Statistic] {
        if self.statistics_pending {
            &[]
        } else {
            &self.statistics
        }
    }
    fn stat(&self, owner: i64) -> Option<&Statistic> {
        // The retail entry point takes its row from the first stack word,
        // even though the managed declaration also provides a trailing index.
        self.rows().get(owner as u32 as usize)
    }
    fn begin(&mut self, statistics: bool) -> bool {
        let pending = if statistics {
            &mut self.statistics_pending
        } else {
            &mut self.catalog_pending
        };
        if std::mem::replace(pending, true) {
            return false;
        }
        if statistics {
            self.statistics.clear();
        } else {
            self.catalog.clear();
        }
        true
    }
}

pub(crate) enum Source {
    Catalog(By),
    Earned(i64, u32),
}
impl Source {
    fn get(self, s: &Snapshot) -> Option<&Badge> {
        match self {
            Self::Catalog(by) => by.find(s.listings.pages()),
            Self::Earned(id, index) => s.profiles.get(&id)?.earned.get(index as usize),
        }
    }
}

pub(crate) enum Text {
    Id,
    Name,
    Description,
    Start,
    End,
    Store,
    Categories,
}
pub(crate) fn text(source: Source, field: Text) -> *mut c_void {
    let s = lock();
    let Some(b) = source.get(&s) else {
        return null_mut();
    };
    match field {
        Text::Id => string(Some(&b.id)),
        Text::Name => string(b.name.as_deref()),
        Text::Description => string(b.description.as_deref()),
        Text::Start => string(Some(&date(b.start))),
        Text::End => string(Some(&date(b.end))),
        Text::Store => string(b.store.as_deref()),
        Text::Categories => string(b.categories.as_deref()),
    }
}
pub(crate) fn image(source: Source, gray: bool) -> [u8; 16] {
    source.get(&lock()).map_or([0; 16], |b| {
        if gray {
            b.gray.badge()
        } else {
            b.image.badge()
        }
    })
}
pub(crate) fn points(source: Source) -> u32 {
    let fallback = u32::from(matches!(&source, Source::Catalog(_)));
    source.get(&lock()).map_or(fallback, |b| b.points)
}
pub(crate) fn medal(source: Source) -> u32 {
    source.get(&lock()).map_or(0, |b| b.medal)
}
pub(crate) fn earned_at(source: Source) -> u32 {
    source.get(&lock()).map_or(0, |b| pack_time(b.earned_at))
}
pub(crate) fn count(statistics: bool) -> u32 {
    let s = lock();
    if statistics {
        s.listings.rows().len() as u32
    } else {
        s.listings.pages().len() as u32
    }
}
pub(crate) fn earned_count(id: i64, total: bool) -> u32 {
    lock().profiles.get(&id).map_or(0, |p| {
        if total {
            p.earned_total
        } else {
            p.earned.len() as u32
        }
    })
}
pub(crate) enum Column {
    Count,
    Earned,
    Medal,
    Platform,
}
pub(crate) fn value(owner: i64, column: Column) -> u32 {
    let s = lock();
    let row = s.listings.stat(owner);
    match column {
        Column::Count => row.map_or(1, |r| r.count),
        Column::Earned => row.map_or(1, |r| r.earned),
        Column::Medal => row.map_or(0, |r| r.medal),
        Column::Platform => row.map_or(0, |r| r.platform),
    }
}
pub(crate) fn category(owner: i64) -> i64 {
    lock().listings.stat(owner).map_or(1, |r| r.category)
}

pub(crate) fn rank_points(id: i64) -> u32 {
    lock().profiles.get(&id).map_or(0, |p| p.rank.points)
}
pub(crate) fn rank_code(id: i64) -> i64 {
    lock().profiles.get(&id).map_or(0, |p| p.rank.code)
}
pub(crate) fn rank_text(id: i64, message: bool) -> *mut c_void {
    let s = lock();
    let rank = s.profiles.get(&id).map(|p| &p.rank);
    string(if message {
        rank.and_then(|r| r.message.as_deref())
    } else {
        Some(rank.map_or("", |r| r.description.as_str()))
    })
}
pub(crate) fn rank_image(id: i64) -> [u8; 16] {
    lock()
        .profiles
        .get(&id)
        .and_then(|p| p.rank.image)
        .map_or([u8::MAX; 16], Key::bytes)
}

pub(crate) fn fetch(page: Option<[u32; 2]>, platform: u32) -> u32 {
    let statistics = page.is_none();
    let revision = {
        let mut s = lock();
        if !s.listings.begin(statistics) {
            return 0;
        }
        s.revision.clone()
    };
    let (callback, result) = match page {
        Some([start, count]) => (82, request("badges", json!([start, count, platform]))),
        None => (88, request("badge_stats", json!([platform]))),
    };
    if result != 0 {
        let mut s = lock();
        if std::sync::Arc::ptr_eq(&revision, &s.revision) {
            if statistics {
                s.listings.statistics_pending = false;
            } else {
                s.listings.catalog_pending = false;
            }
        }
        drop(s);
        events::social(callback, result, 0);
    }
    0
}
pub(crate) fn earned(id: i64, start: u32, count: u32, platform: u32) -> u32 {
    {
        let mut s = lock();
        let p = s.profiles.entry(id).or_default();
        if p.earned_start.unwrap_or(u32::MAX) == start {
            let n = p.earned.len();
            drop(s);
            events::social(87, 0, n as i64);
            return 0;
        }
        p.earned.clear();
    }
    let status = request("earned_badges", json!([id, start, count, platform]));
    if status != 0 {
        events::social(87, status, 0);
    }
    0
}
pub(crate) fn challenge(value: Option<Vec<u16>>) -> u32 {
    let Some(id) = lock().own_id else { return 1 };
    request("complete_challenge", json!([id, decode(value)]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn one_listing_can_be_pending_without_clearing_the_other() {
        let mut listings = Listings::default();
        listings.catalog.push(Badge::default());
        listings.statistics.push(Statistic {
            category: -9,
            ..Default::default()
        });
        assert!(listings.begin(false));
        assert!(listings.pages().is_empty());
        assert!(!listings.begin(false));
        assert_eq!(listings.stat(1_i64 << 32).unwrap().category, -9);
        assert!(listings.stat(1).is_none());
        assert!(listings.begin(true));
        assert!(listings.stat(0).is_none());
    }
}
