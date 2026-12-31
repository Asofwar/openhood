use std::collections::{BTreeMap, HashSet};

use anyhow::{ensure, Context, Result};
use oh_dbpf::Tgi;
use oh_formats::types;
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;

/// One explicitly selected character part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PartSelection {
    /// Resource key in the preset's asset packages.
    #[serde(with = "tgi_string")]
    pub key: Tgi,
    /// Zero-based material preset ordinal. None selects the part's default appearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material_variant: Option<u16>,
}

/// Versioned description of an independently authored character.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CharacterSpec {
    version: u32,
    /// Selected parts in serialized order.
    pub parts: Vec<PartSelection>,
    /// Named finite weights; a negative one does not move vertices.
    #[serde(default)]
    pub morphs: BTreeMap<String, f32>,
}

impl CharacterSpec {
    /// Constructs a preset in the current version and checks its constraints.
    pub fn new(parts: Vec<PartSelection>, morphs: BTreeMap<String, f32>) -> Result<Self> {
        let preset = Self {
            version: VERSION,
            parts,
            morphs,
        };
        preset.validate()?;
        Ok(preset)
    }

    /// Parses the public UTF-8 JSON format preserved by the viewer.
    pub fn from_json(bytes: &[u8]) -> Result<Self> {
        let preset: Self =
            serde_json::from_slice(bytes).context("invalid character preset JSON")?;
        preset.validate()?;
        Ok(preset)
    }

    /// Serializes a validated preset as deterministic, UTF-8 JSON.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        bytes.push(b'\n');
        Ok(bytes)
    }

    /// Checks version, part selection and morph weight constraints.
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.version == VERSION,
            "unsupported character preset version {}",
            self.version
        );
        ensure!(!self.parts.is_empty(), "character preset has no parts");
        let mut seen = HashSet::new();
        for part in &self.parts {
            ensure!(
                part.key.type_id == types::CASP && part.key.instance != 0,
                "invalid part key {}",
                part.key
            );
            ensure!(seen.insert(part.key), "duplicate part key {}", part.key);
        }
        for (name, &weight) in &self.morphs {
            ensure!(!name.trim().is_empty(), "empty morph name");
            // The game keeps a weight as written, also beyond the ends of a slider:
            // Sims made for China and Egypt vary a preset of 1 by up to 0.05.
            ensure!(weight.is_finite(), "invalid morph weight for {name}");
        }
        Ok(())
    }
}

mod tgi_string {
    use oh_dbpf::Tgi;
    use serde::{de::Error, Deserialize, Deserializer, Serializer};

    pub(super) fn serialize<S: Serializer>(key: &Tgi, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(key)
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Tgi, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}
