use oh_dbpf::Tgi;

use super::Error;

pub(super) struct Reader<'a> {
    data: &'a [u8],
    field: &'static str,
}

impl<'a> Reader<'a> {
    pub(super) fn new(data: &'a [u8], field: &'static str) -> Self {
        Self { data, field }
    }

    pub(super) fn tagged(
        data: &'a [u8],
        tag: &[u8; 4],
        field: &'static str,
    ) -> Result<Self, Error> {
        let data = data.strip_prefix(tag).ok_or(Error::Invalid(field))?;
        Ok(Self::new(data, field))
    }

    pub(super) fn remaining(&self) -> &'a [u8] {
        self.data
    }

    pub(super) fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let (start, rest) = self
            .data
            .split_at_checked(count)
            .ok_or(Error::Truncated(self.field))?;
        self.data = rest;
        Ok(start)
    }

    pub(super) fn skip(&mut self, count: usize) -> Result<(), Error> {
        self.take(count).map(|_| ())
    }

    pub(super) fn skip_items(&mut self, count: usize, size: usize) -> Result<(), Error> {
        self.skip(
            count
                .checked_mul(size)
                .ok_or(Error::Truncated(self.field))?,
        )
    }

    pub(super) fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let (word, rest) = self
            .data
            .split_first_chunk()
            .ok_or(Error::Truncated(self.field))?;
        self.data = rest;
        Ok(*word)
    }

    pub(super) fn word(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }

    pub(super) fn count(&mut self) -> Result<usize, Error> {
        Ok(self.word()? as usize)
    }

    pub(super) fn itg(&mut self) -> Result<Tgi, Error> {
        Ok(Tgi {
            instance: u64::from_le_bytes(self.array()?),
            type_id: self.word()?,
            group: self.word()?,
        })
    }
}
