//! Persist runtime surface edits in the lot's own palettes and compositor.
//! Stage all modified resources first. The caller's snapshot is untouched
//! if one of the target records is malformed or cannot be represented.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use anyhow::{ensure, Context, Result};
use oh_dbpf::{Package, Tgi};
use oh_formats::{lot, types};

use super::{
    materials::Material,
    native::rooms::design::{Piece, Target},
    swap, EMPTY,
};

mod compositor;
mod palette;
mod stairs;

type Resources = BTreeMap<Tgi, Vec<u8>>;
type Rows = BTreeMap<Target, [u16; 4]>;
type Surfaces = Vec<(Target, Tgi, Option<Arc<Material>>)>;

pub(crate) fn save_resources(owner: &Arc<Package>, changes: &mut Resources) -> Result<()> {
    let mut lots = BTreeMap::<u64, Surfaces>::new();
    for (target, product, material) in swap::saved() {
        lots.entry(target.lot)
            .or_default()
            .push((target, product, material));
    }
    let mut staged = Resources::new();
    for (lot, surfaces) in lots {
        let mut file = File {
            owner,
            inherited: changes,
            lot,
            staged: Resources::new(),
        };
        file.save(surfaces)
            .with_context(|| format!("saving finishes of lot {lot:#x}"))?;
        staged.extend(file.staged);
    }
    changes.extend(staged);
    Ok(())
}

struct File<'a> {
    owner: &'a Package,
    inherited: &'a Resources,
    lot: u64,
    staged: Resources,
}

impl File<'_> {
    fn key(&self, kind: u32, group: u32) -> Tgi {
        Tgi {
            type_id: kind,
            group,
            instance: self.lot,
        }
    }

    fn get(&self, kind: u32, group: u32) -> Result<Option<Vec<u8>>> {
        let key = self.key(kind, group);
        if let Some(data) = self.staged.get(&key).or_else(|| self.inherited.get(&key)) {
            return Ok(Some(data.clone()));
        }
        let Some(entry) = self
            .owner
            .entries()
            .iter()
            .find(|entry| entry.tgi == key && entry.has_stream())
        else {
            return Ok(None);
        };
        Ok(Some(self.owner.read(entry)?.into_owned()))
    }

    fn require(&self, kind: u32, group: u32) -> Result<Vec<u8>> {
        self.get(kind, group)?
            .with_context(|| format!("missing construction resource {}", self.key(kind, group)))
    }

    fn put(&mut self, kind: u32, group: u32, data: Vec<u8>) {
        self.staged.insert(self.key(kind, group), data);
    }

    fn save(&mut self, surfaces: Surfaces) -> Result<()> {
        let original = self.require(types::LOT_KEYS, 0)?;
        let mut keys = Keys::read(&original)?;
        let raw = self.require(types::WALL_FLOOR_COMPOSITOR, 0)?;
        let mut compositor = compositor::Directory::read(&raw, &original)?;
        let mut bindings = BTreeMap::new();
        let mut rows = Rows::new();
        for (target, product, material) in surfaces {
            let Some(material) = material else {
                let mut style = [keys.index(EMPTY)?; 4];
                if matches!(target.kind, 5 | 6 | 9) {
                    style[0] = keys.index(product)?;
                }
                rows.insert(target, style);
                continue;
            };
            let [first, second, preset] = match bindings.entry(material.key) {
                std::collections::btree_map::Entry::Occupied(e) => *e.get(),
                std::collections::btree_map::Entry::Vacant(e) => {
                    *e.insert(compositor.add(&mut keys, &material)?)
                }
            };
            let product = if target.kind == 4 { EMPTY } else { product };
            rows.insert(target, [keys.index(product)?, first, second, preset]);
        }
        let null = keys.index(EMPTY)?;
        palette::write(self, &rows, null)?;
        stairs::write(self, &rows, null)?;
        let groups: BTreeMap<_, _> = rows
            .iter()
            .filter_map(|(target, &style)| {
                let Piece::Stilts { group } = target.piece else {
                    return None;
                };
                Some((group, style))
            })
            .collect();
        if !groups.is_empty() {
            let data = self.require(lot::stilts::TYPE, 0)?;
            self.put(
                lot::stilts::TYPE,
                0,
                lot::stilts::with_styles(data, &groups)?,
            );
        }
        self.put(types::LOT_KEYS, 0, keys.finish()?);
        self.put(types::WALL_FLOOR_COMPOSITOR, 0, compositor.finish()?);
        Ok(())
    }
}

fn word(bytes: &[u8], offset: usize) -> Result<u32> {
    let data = bytes
        .get(offset..)
        .and_then(|s| s.first_chunk())
        .context("missing construction word")?;
    Ok(u32::from_le_bytes(*data))
}

fn count(n: usize) -> Result<[u8; 4]> {
    Ok(u32::try_from(n)?.to_le_bytes())
}

/// Construction keys can start at zero. The trailing list records the
/// ordinals whose actual definitions are local to the lot compositor.
struct Keys {
    rows: Vec<u8>,
    by_key: BTreeMap<Tgi, u16>,
    present: BTreeSet<u16>,
    local: Vec<u16>,
    cursor: u16,
}

impl Keys {
    fn read(raw: &[u8]) -> Result<Self> {
        let table = lot::parse_editable_key_table(raw)?;
        let mut local = Vec::new();
        if !table.tail.is_empty() {
            let length = word(table.tail, 0)? as usize;
            ensure!(
                table.tail.len() == 4 + length * 2,
                "invalid lot local key list"
            );
            for pair in table.tail[4..].chunks_exact(2) {
                local.push(u16::from_le_bytes([pair[0], pair[1]]));
            }
        }
        let mut by_key = BTreeMap::new();
        for (&id, &key) in &table.keys {
            by_key.entry(key).or_insert(id);
        }
        Ok(Self {
            rows: raw[..raw.len() - table.tail.len()].to_vec(),
            by_key,
            present: table.keys.keys().copied().collect(),
            local,
            cursor: 0,
        })
    }

    fn index(&mut self, key: Tgi) -> Result<u16> {
        if let Some(&id) = self.by_key.get(&key) {
            return Ok(id);
        }
        while self.present.contains(&self.cursor) && self.cursor < u16::MAX {
            self.cursor += 1;
        }
        ensure!(self.cursor < u16::MAX, "construction key table exhausted");
        let id = self.cursor;
        self.present.insert(id);
        self.by_key.insert(key, id);
        self.rows.extend(key.type_id.to_le_bytes());
        self.rows.extend(key.group.to_le_bytes());
        self.rows.extend(key.instance.to_le_bytes());
        self.rows.extend(id.to_le_bytes());
        Ok(id)
    }

    fn definition(&mut self, key: Tgi) -> Result<u16> {
        let id = self.index(key)?;
        if !self.local.contains(&id) {
            self.local.push(id);
        }
        Ok(id)
    }

    fn finish(mut self) -> Result<Vec<u8>> {
        self.rows[3..7].copy_from_slice(&count(self.present.len())?);
        self.rows.extend(count(self.local.len())?);
        for id in self.local {
            self.rows.extend(id.to_le_bytes());
        }
        Ok(self.rows)
    }
}
