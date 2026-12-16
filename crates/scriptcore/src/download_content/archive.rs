//! Sims3Pack is a directory of byte ranges relative to the end of its
//! XML header. Member names are never used as extraction paths.
use super::packages::{self, Id};
use quick_xml::{events::Event, Reader};

#[derive(Default)]
struct Member {
    name: String,
    length: Option<usize>,
    offset: Option<usize>,
}

pub(super) fn archived(bytes: &[u8]) -> Option<Vec<&[u8]>> {
    if !bytes.starts_with(b"\x07\0\0\0TS3Pack") {
        return None;
    }
    let n = u32::from_le_bytes(bytes.get(13..17)?.try_into().ok()?) as usize;
    let (xml, data) = bytes.get(17..)?.split_at_checked(n)?;
    let mut reader = Reader::from_reader(xml.strip_suffix(&[0]).unwrap_or(xml));
    let mut depth = 0usize;
    let mut members = Vec::new();
    let mut row = None;
    let mut text = String::new();
    loop {
        match reader.read_event().ok()? {
            Event::Start(e) => {
                let name = e.name();
                if depth == 0
                    && !matches!(name.as_ref(), b"Sims3Package" | b"Sims3ChallengePackage")
                {
                    return None;
                }
                if depth == 1 && name.as_ref() == b"PackagedFile" {
                    row = Some(Member::default());
                }
                if depth == 2 {
                    text.clear();
                }
                depth += 1;
            }
            Event::Text(e) if depth == 3 => text.push_str(&e.decode().ok()?),
            Event::CData(e) if depth == 3 => text.push_str(&e.decode().ok()?),
            Event::End(e) => {
                depth = depth.checked_sub(1)?;
                if depth == 2 {
                    if let Some(r) = row.as_mut() {
                        match e.name().as_ref() {
                            b"Name" => r.name = std::mem::take(&mut text),
                            b"Length" => r.length = text.trim().parse().ok(),
                            b"Offset" => r.offset = text.trim().parse().ok(),
                            _ => {}
                        }
                    }
                } else if depth == 1 {
                    if let Some(r) = row.take() {
                        let member = data.get(r.offset?..)?.get(..r.length?)?;
                        if r.name.to_ascii_lowercase().ends_with(".package") {
                            members.push(member);
                        }
                    }
                } else if depth == 0 {
                    break;
                }
            }
            Event::DocType(_) | Event::Eof => return None,
            _ => {}
        }
    }
    members.reverse();
    (!members.is_empty()).then_some(members)
}

pub(super) struct Manifest {
    pub id: Id,
    pub kind: u32,
    pub title: Vec<u16>,
    pub dependencies: Vec<Id>,
    pub paid: bool,
    pub version: u32,
}

pub(super) fn kind(value: &str) -> Option<u32> {
    Some(match value.to_ascii_lowercase().as_str() {
        "sim" => 0x04f8_8964,
        "household" => 0x0b3a_415e,
        "lot" => 0x436f_ee4c,
        "inventory" => 0x0c1d_d59b,
        "object" => 0x05f8_f5d9,
        "caspart" => 0x034a_eecb,
        "pattern" => 0x0341_acc9,
        "haircolorinfo" => 0x0632_61da,
        "pethaircolorinfo" => 0x3a65_af29,
        "objectcolorinfo" => 0x0632_6213,
        "cascolorinfo" => 0x0632_61f0,
        "preset" => 0x044a_e110,
        "world" => 0x06bc_1f92,
        "skin" => 0x0354_796a,
        "outfit" => 0x025e_d6f4,
        "coatset" => 0xdea2_951c,
        "dynamicchallenge" => 0x0c4f_b4f1,
        "passportchallenge" => 0x0c4f_b4f9,
        _ => return None,
    })
}

pub(super) fn describe(raw: &[u8]) -> Option<Manifest> {
    let (id, title) = packages::manifest(raw)?;
    let mut input = Reader::from_reader(raw.strip_suffix(&[0]).unwrap_or(raw));
    let mut ty = None;
    let mut paid = false;
    let mut version = 0;
    let mut dependencies = Vec::new();
    let mut depth = 0usize;
    let mut in_list = false;
    let mut text = String::new();
    loop {
        match input.read_event().ok()? {
            Event::Start(e) => {
                if depth == 0 {
                    for attr in e.attributes() {
                        let a = attr.ok()?;
                        match a.key.as_ref() {
                            b"packagetype" => ty = kind(std::str::from_utf8(&a.value).ok()?),
                            b"paidcontent" => {
                                paid = !a.value.eq_ignore_ascii_case(b"false")
                                    && a.value.as_ref() != b"0"
                            }
                            _ => {}
                        }
                    }
                }
                if depth == 1 {
                    in_list = e.name().as_ref() == b"dependencylist";
                }
                text.clear();
                depth += 1;
            }
            Event::Text(t) => text.push_str(&t.decode().ok()?),
            Event::End(e) => {
                depth = depth.checked_sub(1)?;
                if in_list && depth == 2 && e.name().as_ref() == b"packageid" {
                    dependencies.push(packages::parse_id(
                        &text.encode_utf16().collect::<Vec<_>>(),
                    )?);
                }
                if depth == 1 && e.name().as_ref() == b"assetversion" {
                    version = text.trim().parse().ok()?;
                }
                if depth == 0 {
                    break;
                }
            }
            Event::Eof | Event::DocType(_) => return None,
            _ => {}
        }
    }
    Some(Manifest {
        id,
        title,
        kind: ty?,
        paid,
        dependencies,
        version,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_offsets_skip_images_and_install_dependents_last() {
        let body=b"<Sims3Package><PackagedFile><Name>a.package</Name><Offset>0</Offset><Length>1</Length></PackagedFile><PackagedFile><Name>image.png</Name><Offset>1</Offset><Length>2</Length></PackagedFile><PackagedFile><Name>b.PACKAGE</Name><Offset>3</Offset><Length>2</Length></PackagedFile></Sims3Package>";
        let mut bytes = b"\x07\0\0\0TS3Pack\x01\x01".to_vec();
        bytes.extend((body.len() as u32).to_le_bytes());
        bytes.extend(body);
        bytes.extend(b"a--bc");
        assert_eq!(
            archived(&bytes).unwrap(),
            vec![b"bc".as_slice(), b"a".as_slice()]
        );
        bytes.pop();
        assert!(archived(&bytes).is_none());
    }
    #[test]
    fn package_id_never_comes_from_the_dependency_table() {
        let m=describe(br#"<manifest version="3" packagetype="lot" paidcontent="false"><packageid>0x0102</packageid><packagetitle>A</packagetitle><dependencylist><packageid>0x33</packageid></dependencylist></manifest>"#).unwrap();
        assert_eq!(m.id, [258, 0]);
        assert_eq!(m.dependencies, vec![[51, 0]]);
        assert!(!m.paid);
    }
}
