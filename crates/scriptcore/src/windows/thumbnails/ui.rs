//! Selection of a UI thumbnail's stored image, before queue submission.
//! Resource lookups happen without either the UI or the job queue lock.

use oh_dbpf::Tgi;
use oh_formats::{catalog_foundation, catalog_wall, objd, types};

use super::{subject, with_bytes, Request, Sizes, Thumbnail, CUSTOM};

/// Some catalog classes embed variant IDs in the low 24 group bits. Look
/// up their common product header under the pack ID alone. Other catalog
/// classes use the complete source group.
pub(super) fn catalog(mut source: Tgi) -> Option<Tgi> {
    match source.type_id {
        types::OBJD
        | types::STAIR_STYLE
        | types::RAILING_STYLE
        | catalog_wall::FINISH_TYPE
        | objd::build::FENCE
        | objd::build::FIREPLACE => source.group &= 0xff00_0000,
        objd::build::SCULPT
        | objd::build::PAINT
        | catalog_foundation::TYPE
        | catalog_wall::TYPE
        | types::ROOF_STYLE
        | types::ROOF_PATTERN => {}
        _ => return None,
    }
    Some(source)
}

fn replacement(source: Tgi) -> Option<Option<u64>> {
    let Some(key) = catalog(source) else {
        return Some(None);
    };
    // A missing product still permits a packaged thumbnail. A product that
    // exists but cannot be parsed must not silently lose its custom image.
    let product = with_bytes(key, |bytes| {
        Ok(match key.type_id {
            types::OBJD => objd::thumbnail_instance(bytes)?,
            catalog_wall::FINISH_TYPE => objd::finish_product(bytes)?.thumbnail_instance,
            kind => objd::build::product(kind, bytes)?.thumbnail_instance,
        })
    })
    .ok()?;
    Some(product.flatten())
}

pub(super) fn image_key(
    request: &Request,
    size: u32,
    replacement: Option<u64>,
    model_image_exists: impl FnOnce(Tgi) -> Option<bool>,
) -> Option<Tgi> {
    let source = request.source;
    if let Some(instance) = replacement {
        return Some(Tgi {
            type_id: CUSTOM + size,
            group: source.group & 0xff00_0000,
            instance,
        });
    }
    // The DDS-specific IDs are groups. Their image keeps the source group
    // and instance. Generic descriptions ask for the matching PNG.
    let type_id = match source.type_id {
        types::DDS => match source.group {
            0x0272_2299 => 0x4638_d6d0 + size,
            0x024b_9fca => 0x85aa_4520 + size,
            0x0276_a838 | 0x02bd_69a0 => 0x56fe_4680 + size,
            0x0e99_28a8 => 0x0e99_21f0 + size,
            0x0233_c64c => 0x7461_adb0 + size,
            _ => types::IMAG_PNG,
        },
        types::MODL => {
            let custom = Tgi {
                type_id: CUSTOM + size,
                group: 0,
                instance: source.instance,
            };
            if model_image_exists(custom)? {
                return Some(custom);
            }
            return request.key(size, None);
        }
        objd::build::FENCE => 0x2653_e3c8 + size,
        types::STAIR_STYLE => 0x5de9_dba0 + size,
        types::RAILING_STYLE => 0x2d42_84f0 + size,
        catalog_wall::FINISH_TYPE => 0x0589_dc44 + size,
        objd::build::FIREPLACE => 0x05b1_7698 + size,
        objd::build::PAINT => 0x05b1_b524 + size,
        0xc4a1_40c0 => 0xf708_262c + size,
        types::FACE | types::SKIN_TONE_PRESET | types::HAIR_TONE => 0x626f_60cc + size,
        types::SIMO
        | types::OBJD
        | types::CASP
        | types::COMPOUND_BLEND
        | types::FUR_BLEND
        | 0x04f8_8964
        | 0xdea2_951c
        | 0x0b3a_415e
        | 0x436f_ee4c
        | 0x9a6b_ff0c
        | 0xf6a0_b710
        | CUSTOM
        | 0x0cc0_ec90
        | 0xdc0f_b990 => return request.key(size, None),
        _ => types::IMAG_PNG,
    };
    Some(Tgi { type_id, ..source })
}

pub(super) fn prepare(request: Request) -> Option<Option<Thumbnail>> {
    let Some((owner, request)) = subject(request)? else {
        return Some(None);
    };
    let sizes = Sizes::installed()?;
    let replacement = replacement(request.source)?;
    let image = Thumbnail::with_keys(owner, request, sizes, |request, size| {
        image_key(request, size, replacement, |key| {
            with_bytes(key, |_| Ok(()))
                .ok()
                .map(|value| value.is_some())
        })
    })?;
    Some(Some(image))
}
