//! Component property streams. Every child owns its own relative directory.
//! Do not merge matching resource keys across the global and local tables.

use oh_formats::property_stream::Properties;

pub(super) const STREAM: u32 = 0xfff7_5a95;
pub(super) const WORDS: u32 = 0xa474_4bf2;
pub(super) const INDICES: u32 = 0x5149_a9df;
pub(super) const STRING: u32 = 0xc87b_4c72;
pub(super) const BYTE: u32 = 0x52df_1177;
pub(super) const BOOL: u32 = 0x68fe_5f59;
pub(super) const FLOAT: u32 = 0x4edc_d7a9;
pub(super) const FLOATS: u32 = 0x1b80_1a5d;
pub(super) const UINT: u32 = 0xf128_8606;
pub(super) const LONG: u32 = 0xee28_814f;
pub(super) const SHORT: u32 = 0xf328_896c;
pub(super) const INDEX: u32 = 0x0415_642b;

#[derive(Default)]
pub(super) struct Fields(Vec<(u32, Vec<u8>)>);
impl Fields {
    pub(super) fn put(&mut self, tag: u32, value: impl Into<Vec<u8>>) {
        self.0.push((tag, value.into()))
    }
    pub(super) fn word(&mut self, tag: u32, value: u32) {
        self.put(UINT ^ tag, value.to_le_bytes())
    }
    pub(super) fn list(&mut self, tag: u32, values: &[u32]) -> Option<()> {
        let mut bytes = u32::try_from(values.len()).ok()?.to_le_bytes().to_vec();
        bytes.extend(values.iter().flat_map(|v| v.to_le_bytes()));
        self.put(tag, bytes);
        Some(())
    }
    pub(super) fn floats<const N: usize>(&mut self, tag: u32, values: [f32; N]) -> Option<()> {
        self.list(tag ^ FLOATS, &values.map(f32::to_bits))
    }
    pub(super) fn finish(self) -> Option<Vec<u8>> {
        let mut out = vec![1, 0, 0, 0, 0, 0];
        let mut directory = u16::try_from(self.0.len()).ok()?.to_le_bytes().to_vec();
        for (tag, value) in self.0 {
            directory.extend(tag.to_le_bytes());
            directory.extend(u32::try_from(out.len()).ok()?.to_le_bytes());
            out.extend(value);
        }
        let end = u32::try_from(out.len()).ok()?;
        out[2..6].copy_from_slice(&end.to_le_bytes());
        out.extend(directory);
        Some(out)
    }
}

pub(super) struct Read<'a>(Properties<'a>);
impl<'a> Read<'a> {
    pub(super) fn new(data: &'a [u8]) -> Option<Self> {
        Properties::read(data).ok().map(Self)
    }
    pub(super) fn value(&self, tag: u32) -> Option<&'a [u8]> {
        self.0.value(tag).ok()
    }
    pub(super) fn child(&self, tag: u32) -> Option<Self> {
        Self::new(self.value(tag ^ STREAM)?)
    }
    pub(super) fn bytes<const N: usize>(&self, tag: u32) -> Option<[u8; N]> {
        self.value(tag)?.try_into().ok()
    }
    pub(super) fn word(&self, tag: u32) -> Option<u32> {
        Some(u32::from_le_bytes(self.bytes(tag ^ UINT)?))
    }
    pub(super) fn flag(&self, tag: u32) -> u8 {
        u8::from(self.bytes::<1>(tag ^ BOOL).unwrap_or_default() != [0])
    }
    pub(super) fn list(&self, tag: u32) -> Option<Vec<u32>> {
        let (count, entries) = self.value(tag)?.split_first_chunk::<4>()?;
        if (u32::from_le_bytes(*count) as usize).checked_mul(4)? != entries.len() {
            return None;
        }
        entries
            .chunks_exact(4)
            .map(|v| Some(u32::from_le_bytes(v.try_into().ok()?)))
            .collect()
    }
    pub(super) fn floats<const N: usize>(&self, tag: u32) -> Option<[f32; N]> {
        let words: [u32; N] = self.list(tag ^ FLOATS)?.try_into().ok()?;
        let values = words.map(f32::from_bits);
        values.iter().all(|v| v.is_finite()).then_some(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn children_use_offsets_from_their_own_header() {
        let mut inner = Fields::default();
        inner.floats(4, [2., -3., 4.]).unwrap();
        inner.list(4 ^ WORDS, &[3, 2, 1]).unwrap();
        let mut outer = Fields::default();
        outer.word(9, u32::MAX);
        outer.put(STREAM ^ 9, inner.finish().unwrap());
        let bytes = outer.finish().unwrap();
        let row = Read::new(&bytes).unwrap();
        assert_eq!(row.word(9), Some(u32::MAX));
        let inner = row.child(9).unwrap();
        assert_eq!(inner.floats(4), Some([2., -3., 4.]));
        assert_eq!(inner.list(4 ^ WORDS).unwrap(), [3, 2, 1]);
        assert_eq!(inner.floats::<4>(4), None);
    }
}
