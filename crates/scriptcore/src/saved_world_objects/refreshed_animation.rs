//! Decides whether an object of a save or world that lists no Animation component has one.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt;

use anyhow::{Context, Result};
use oh_dbpf::Tgi;
use oh_formats::{lot::ANIMATION_COMPONENT, objd, types};

use super::{
    deferred_scripts::refreshed_object_key,
    resource_substitutions::{InstalledSignatures, VisualBinding},
    AnimationComponent, SavedWorldObject,
};

/// How many saved objects have the component, and why.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct AnimationCensus {
    pub(crate) listed: usize,
    pub(crate) added: usize,
    pub(crate) absent: usize,
    pub(crate) unknown: usize,
}

impl fmt::Display for AnimationCensus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            listed,
            added,
            absent,
            unknown,
        } = self;
        write!(
            f,
            "{listed} listed, {added} added by the catalog, {absent} absent, {unknown} unknown"
        )
    }
}

/// Settles the objects whose record does not list Animation.
///
/// The original writes the tag of every component an object has, so a record
/// that passes its signature check describes the whole object. When the check
/// fails, the object is built from the catalog as well, which can add the
/// component and its rig. A catalog that cannot be read, or a check that
/// cannot be decided, leaves the answer unknown.
pub(crate) fn resolve<'a>(
    objects: &mut [SavedWorldObject],
    signatures: &InstalledSignatures,
    read: impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> AnimationCensus {
    let mut census = AnimationCensus::default();
    let mut catalog = HashMap::new();
    for object in objects {
        if object.animation == AnimationComponent::Present {
            census.listed += 1;
            continue;
        }
        let added =
            match signatures.visual_binding(object.catalog, object.visual, object.signatures) {
                VisualBinding::Stored => Some(None),
                VisualBinding::Unresolved => None,
                VisualBinding::RefreshPrimary => object.catalog.and_then(|primary| {
                    *catalog
                        .entry((primary, object.preset))
                        .or_insert_with(|| catalog_animation(primary, object.preset, &read).ok())
                }),
            };
        object.animation = match added {
            Some(Some(rig)) => {
                object.animation_rig = rig;
                census.added += 1;
                AnimationComponent::Present
            }
            Some(None) => {
                census.absent += 1;
                AnimationComponent::Absent
            }
            None => {
                census.unknown += 1;
                AnimationComponent::Unknown
            }
        };
    }
    census
}

/// The rig of the Animation component the catalog adds, or `None` when it
/// adds none. The OBJK list requests the component, and so does a rig the
/// model references. No installed OBJK names a rig key of its own.
fn catalog_animation<'a>(
    primary: Tgi,
    alternate: Option<Tgi>,
    read: impl Fn(Tgi) -> Result<Option<Cow<'a, [u8]>>>,
) -> Result<Option<Option<Tgi>>> {
    let object_key = refreshed_object_key(primary, alternate, &read)?.context("no catalog OBJK")?;
    let listed = objd::objk_has_component(&object_key, ANIMATION_COMPONENT)?;
    let rig = match objd::parse_objk(&object_key)?.filter(|key| key.type_id == types::VPXY) {
        Some(model) => objd::parse_vpxy_references(&read(model)?.context("no catalog model")?)?
            .into_iter()
            .map(|reference| reference.key)
            .find(|key| key.type_id == types::RIG),
        None => None,
    };
    Ok((listed || rig.is_some()).then_some(rig))
}

#[cfg(test)]
mod tests;
