//! The streams that questions about points of a saved lot read.

use std::{borrow::Cow, rc::Rc};
#[cfg(native_stubs)]
use std::{cell::RefCell, collections::HashMap};

use anyhow::Result;
use oh_dbpf::{Package, Tgi};

use super::read_lot_resource;

type Stream<'a> = Rc<Cow<'a, [u8]>>;

pub(crate) trait LotStreams {
    fn package(&self) -> &Package;

    /// The first entry under `key`, which must be there and have a stream.
    fn resource(&self, key: Tgi) -> Result<Stream<'_>>;

    /// As [`Package::stream`].
    fn stream(&self, key: Tgi) -> Result<Option<Stream<'_>>>;
}

impl LotStreams for Package {
    fn package(&self) -> &Package {
        self
    }

    fn resource(&self, key: Tgi) -> Result<Stream<'_>> {
        read_lot_resource(self, key).map(Rc::new)
    }

    fn stream(&self, key: Tgi) -> Result<Option<Stream<'_>>> {
        Ok(Package::stream(self, key)?.map(Rc::new))
    }
}

/// Finds and unpacks each stream of a package once. A search asks about
/// hundreds of points of one lot. The borrowed package cannot change
/// meanwhile. An error is not kept, so it is told again.
#[cfg(native_stubs)]
pub(crate) struct KeptStreams<'a> {
    package: &'a Package,
    resources: RefCell<HashMap<Tgi, Stream<'a>>>,
    streams: RefCell<HashMap<Tgi, Option<Stream<'a>>>>,
}

#[cfg(native_stubs)]
impl<'a> KeptStreams<'a> {
    pub(crate) fn new(package: &'a Package) -> Self {
        Self {
            package,
            resources: RefCell::default(),
            streams: RefCell::default(),
        }
    }
}

#[cfg(native_stubs)]
impl LotStreams for KeptStreams<'_> {
    fn package(&self) -> &Package {
        self.package
    }

    fn resource(&self, key: Tgi) -> Result<Stream<'_>> {
        if let Some(kept) = self.resources.borrow().get(&key) {
            return Ok(Rc::clone(kept));
        }
        let read = Rc::new(read_lot_resource(self.package, key)?);
        self.resources.borrow_mut().insert(key, Rc::clone(&read));
        Ok(read)
    }

    fn stream(&self, key: Tgi) -> Result<Option<Stream<'_>>> {
        if let Some(kept) = self.streams.borrow().get(&key) {
            return Ok(kept.clone());
        }
        let read = self.package.stream(key)?.map(Rc::new);
        self.streams.borrow_mut().insert(key, read.clone());
        Ok(read)
    }
}
