//! Pure parsers for individual resource types (GEOM, MLOD/MODL, RCOL, DDS, CASP, OBJD, STBL, tuning XML).
//!
//! See `docs/architecture.md` for where this crate sits in the layer stack.

/// Windows animated pointer resources from the installed game's PE data.
pub mod animated_cursor;
/// EA Layer 3 audio stored in SNR resources or paired SNR and SNS resources.
pub mod audio_ealayer3;
/// Ambient sound layers of a world and their per-world lists.
pub mod audio_layers;
/// Standalone MPEG-1 Layer III tracks.
pub mod audio_mp3;
/// Resident SNR audio of either codec.
pub mod audio_snr;
/// Resources selected by named object sound events.
pub mod audio_tuning;
/// Inline EA XAS audio stored in SNR resources.
pub mod audio_xas;
/// Character part catalog metadata and resource references.
pub mod casp;
/// Catalog deck foundation products and their kind.
pub mod catalog_foundation;
/// Catalog wall products and the build fields lighting reads.
pub mod catalog_wall;
/// Read-only texture recipe and skin tone reference tables.
pub mod character_materials;
/// Named animation channels and encoded keyframes.
pub mod clip;
/// ECMA-335 metadata from managed PE images.
pub mod clr;
/// Compound CAS blend presets and their ordered weighted references.
pub mod compound_blend;
/// Colors of the sky, the water and the light of a world by the hour.
pub mod environment_map;
/// Object footprint areas and slot areas.
pub mod footprint;
/// Character geometry, skinning attributes and local material bindings.
pub mod geom;
/// MPEG-1 Layer III granule decoding for EA Layer 3.
mod layer3;
/// Confirmed lot descriptor fields and wall or floor compositor references.
/// Authored object lights from LITE scenegraph chunks.
pub mod lights;
/// Motion controller and movement style records from LocomotionConfig XML.
pub mod locomotion;
pub mod lot;
/// Lot placement and boundary portal decoding.
pub mod lot_routing;
/// Blend geometry and body or facial blend reference records.
pub mod morphs;
/// Numerical parameters in the documented Motives XML resource.
pub mod motive_tuning;
/// Name hashes mapped to object definition instance IDs.
pub mod name_guid_map;
/// Object catalog metadata and model references.
pub mod objd;
pub mod object_overrides;
/// Nested property streams in character definitions and library metadata.
pub mod property_stream;
/// Scenegraph block directories, mesh layout and buffers.
pub mod rcol;
/// Character and object skeleton bone tables.
pub mod rig;
/// Block-encoded managed assemblies and their PE/CLI metadata.
pub mod s3sa;
/// Active household and base world metadata from a local save.
pub mod save_metadata;
/// Persisted native payload tables in saved worlds.
pub mod save_native;
/// Persisted script object records and their class table.
pub mod save_objects;
/// Linked shader parameters and float definitions from installed SPKG data.
pub mod shader_constants;
pub mod slots;
/// SpeedTree metadata and authored billboards.
pub mod speedtree;
/// Swarm visual effects and particle data.
pub mod swarm;

/// Frame tables for animated object textures.
pub mod animated_texture;
/// Outfits kept in a saved world's Sim service stream.
pub mod saved_outfits;
/// Read-only dependency tables for character definitions and outfits.
pub mod sim_presets;
/// Native shape parameters by species and age.
pub mod species_definitions;
/// Version 2 localization string tables.
pub mod stbl;
/// DDS pixel formats, borrowed mip payloads, and RGBA previews.
pub mod texture;
/// Community labels for known resource type IDs.
pub mod types;

/// Installed world's routing boundaries.
pub mod world_bounds;
/// Ground elevation samples from an installed world.
pub mod world_heightmap;
/// Installed world's ponds.
pub mod world_pond;
/// Installed world's road network.
pub mod world_roads;
/// Installed world's tiled routing graph.
pub mod world_routing;
pub mod world_water;
