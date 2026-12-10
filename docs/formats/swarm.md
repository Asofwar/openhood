# Swarm visual effects

The PC Swarm binary in the Steam 1.67.2 installation has key
`EA5118B0:0051185B:AE1859FADE0A9056`. The VFS resolves the current
variant from DeltaBuild0. It contains an ordered sequence of effect
sections, resource sections, a visual record table, a numeric ID table
and a name table. Each effect or resource section starts with its
16-bit kind and version and a 32-bit row count. A kind of `FFFF` ends
each sequence. The visual table starts with its own version and row
count. Both lookup tables end with a 32-bit all-ones index.

Visual names are NUL-terminated and map to zero-based visual rows.
Visual v2 rows specify LOD distances, weights, a seed and a list of
components. Each component contains a kind and an index into the
corresponding effect section, plus its local transform, LOD range,
per-LOD scales, selection controls and time scale. The command
sequence may reference one emitter multiple times. Integer fields and
scalar curves use big-endian byte order. Serialized vectors, orientation
axes and RGB triples use little-endian floats.

Particle v5 records begin with the emitter flags, timing and source
geometry. Counted rate, size, aspect, rotation, alpha and RGB curves
follow. The draw reference gives resource instances, format, mode,
draw flags and layer. Mode bits `0x80` and `0x40` add a 32-bit word
and an 8-bit field before the draw flags. At the end of the particle row,
environment, surface, random-walk, attractor and path data determine
its end offset. This reader traverses those fields to locate later rows.

In the installed data, `ep2JunkPileTwinkleSmall` is visual row 3702.
Its five commands have different local transforms and share particle
row 4778. The emitter references the original image
`00B2D882:00000000:794456948D5D8EF7` in FullBuild2. The asset loader
decodes that image through the normal DDS path and retains its alpha
and the original draw flags. The reader supports particle, sound and
nested visual commands. Non-image draw formats require further support.

The structure was checked against the installed resource and an
independent parser.
[Swarm binary format](https://modthesims.info/wiki.php?title=Sims_3%3A0xEA5118B0) ·
[S3PI effect reader](https://github.com/ChaosMageX/s3pi-wrappers/tree/master/s3piwrappers.EffectResource)

## Pool waterfall

`ep10PoolWaterfallModern` is visual row 19293 in the same library.
Its v2 command list contains a sound, two instances of particle row
11773, and an instance of child visual row 19290. Kind 0 indexes the
visual table. The child's local transforms are relative to its parent
command. Authored orientation is stored as the three local basis
columns, followed by the local position. The runtime uses this frame
when composing the child commands.

The child visual contains eight particle commands. The full graph
therefore uses seven distinct particle records across ten commands.
The emitters share `00B2D882:00000000:258D44D0573757FF` from
DeltaBuild2, a four-column, two-row atlas. Particle records specify
the selected tile and alignment mode individually. Texture resolution
uses each emitter's original DDS reference.

Sound kind 5 v1 rows occupy 24 bytes. In order they contain the
32-bit flags, 64-bit event instance, and three 32-bit floats for
location update interval, play time and volume. The waterfall
references v1 sound row 1671 with event instance `7C97319A25C39CDA`.
Playback resolves that event through the audio system.

The Swarm library uses a half-open component LOD range. TS3W Steam
1.67.2.024037 selects a component when its stored start is at most the
current ordinal and its stored end is larger (VA `0x91B545`).
The regular world update computes the distance from the view position
to the effect position (VA `0x91BC22`). It starts the ordinal at 1 and
increments it while the distance reaches the threshold at that ordinal
and another distance bound remains (VA `0x91BDE3`). The waterfall's
bounds `[10, 40, 120, 200]` select ordinals 1, 2 and 3 at the thresholds
40 and 120. The bounds at consecutive indices determine the clamped
interpolation factor. A component with multiple scale triples selects
the entries at `ordinal - start` and the following index (VA
`0x919AD0`).

## Runtime input and output

The installed sparkle uses stationary particles from a toroidal source
volume. The effect has no authored seed, no forces, and no animated
texture tiles. Both delay fields carry negative sentinels. Its flat
emission curve repeats, while the size and opacity curves describe the
appearance over each particle's lifetime. Runtime instances retain the
five component transforms independently and sample the original DDS
with the authored draw settings. A render snapshot carries the source
key and draw mode verbatim.

Steam 1.67.2 uses `(-x, z, y)` when moving between the world and Swarm
coordinate bases. The runtime applies this change of basis to the
assembled component and emitter offsets before the parent world pose.

The original shares one random state among its unseeded emitters. At
first use, a zero state is initialized from the low word of the processor
timestamp counter. Subsequent samples use the game's 32-bit multiplicative
generator. OpenHood supplies the configured P01 seed for reproducible
captures, and uses the same timestamp-counter source on x86-64 for
ordinary execution. The effect-time input comes from the active frame.

The saved-lot renderer reads versioned particle packets from the ScriptCore
DLL on published frames. The validated junk-pile row uses camera-aligned
quads with the sampled size as full width and height. Its shader multiplies
the original DDS RGBA by vertex RGBA. The forward pass uses SRCALPHA + ONE,
RGBA writes, LESSEQUAL depth testing, no depth writes and no alpha test.
The particles share the lot depth attachment and run before postprocessing.
The GPU test samples the installed atlas and checks surface occlusion and
overlapping particles on a readback target.

The frame trace reports submitted particles, unsupported rows and active
emitters lacking a resolved parent pose. A standalone scene renderer with
no mounted managed world reports the native visitor as unavailable. Version
one supplies the decoded base image level.
