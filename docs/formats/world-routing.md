# World routing graph

Resource `05CD4BB3` in the installed world stores the graph used for routing between regions of the world. The selected Aurora Skies save leaves this resource in its installed `.world` package. Aurora Skies and most other worlds store version 2, Sunset Valley and Riverview store version 1. The decoder reads both.

## Version 2 layout

All integer fields are little-endian. Offsets are in bytes.

| Region | Fields |
| --- | --- |
| Graph header | `u32 version`, `u32 columns`, `u32 rows` |
| Tile index | `columns * rows` entries of `u32`, relative to the end of the tile index |
| Tile | `u16 vertex_count`, then `vertex_count` entries of `u16` relative to the start of this tile |
| Vertex | `u8 degree`, `u16 usage`, `u8 local_x`, `u8 local_z` |
| Vertex targets | `degree` entries of `u16` |
| Vertex path kinds | `degree` entries of `u8` in the same order as targets |

Tile coordinates advance along X first. The vertex target packs the target's local vertex index in bits 0–9, the target tile's X offset plus 3 in bits 10–12, and the target tile's Z offset plus 3 in bits 13–15. The offsets are relative to the source tile. The decoder resolves each target to an index in the decoded graph.

For each horizontal axis, the native coordinate conversion uses `world_origin + 32 * tile_coordinate + 0.125 * local_coordinate`. Neither local coordinate stores height. The raw path kind describes the class of the connection. The community reference lists classes for paths through a lot, road segments, footpaths, object footprints and the general routing mesh. The decoder retains vertex usage and path kinds as read. The graph by itself establishes connectivity between vertices. A route from an arbitrary world point to a vertex or from a vertex to an exact destination also needs the corresponding terrain and lot routing data.

## Version 1 layout

The header, the tile index and the target packing are those of version 2. A vertex differs in two fields:

- `usage` is a single byte, so the vertex header takes four bytes.
- The path kinds are present only when bit `0x40` of `usage` is set. Every vertex of the two installed worlds has it.

The game widens `usage` when it loads the graph. The high byte is the ground surface: 40 for vertex kind 1, 10 for kind 7 and 31 for kind 13, where the kind is `usage & 0x1F`. For the other kinds the game asks the terrain. Version 2 graphs of the installed worlds store the same three values and zero for all other kinds, so the decoder uses zero there. No OpenHood code reads the high byte yet.

Sunset Valley decodes to 39,265 vertices and 159,662 directed connections, Riverview to 45,850 and 200,234.

The game refuses no version number: it reads anything below 2 as version 1 and everything else as version 2. The decoder does the same.

## Local verification

Aurora Skies resource `05CD4BB3:00000000:0000000000000001` decodes to a 64 by 64 grid with 35,730 vertices and 154,348 directed connections. All targets resolve. The sample has 30,620 cross-tile connections and a reverse connection for each directed connection. The observed path kinds are 1, 2, 3, 5, 6 and 7.

The field and edge layouts were verified against the local installed resource. The tile stride and position quantization were verified against the resource loader and coordinate helper in the local `TS3W.exe` for compatibility. Mod The Sims documents an older resource version. [World Routing format reference](https://modthesims.info/wiki.php?title=Sims_3%3A0x05CD4BB3)

## Restriction map

Resource `05DA8AF6:00000000:0000000000000001` supplies the WBND mask. The observed one-layer version starts with the little-endian marker `0xA5FF0300`, width and height at offsets 4 and 8, and two 16-cell block dimensions at 12 and 16. The layer count at 20 is 1. The layer byte count at 24 is measured from offset 28. Offset 28 holds the number of explicit blocks and offset 32 has a zero marker. Records start at 33.

A block stores a big-endian 16-bit block number and a byte mode. Block numbering advances along X before Z. Mode 0 stores all 256 row-major cells and mode 1 stores a uniform value. The native writer omits zero-filled blocks, and the whole resource when no block remains. A world without it has no restrictions. A zero permits walking, `0x80` permits the camera and restricts walking, and `0xff` is outside the routing area. [World Boundaries format reference](https://modthesims.info/wiki.php?title=Sims_3%3A0x05DA8AF6)

## Saved-route diagnostic

The current search handles outdoor pedestrian paths and full-circle radial destinations. It connects the saved start and the radial endpoint to kind-7 mesh edges, checks each segment against WBND and the padded bounds of every saved lot, and samples world terrain for Y. Local connectors are limited to eight metres. The search ranks candidates by horizontal path length. Candidate weighting, dynamic collision and movement along the published path still need native compatibility work.
