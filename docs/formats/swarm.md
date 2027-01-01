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
and the original draw flags. The visual graph reader resolves particle,
sound, nested visual, metaparticle, sequence, model, ribbon, beam and decal commands. Rows of every
other section are typed by the component reader below, but the graph
does not use them yet.
Non-image draw formats require further support.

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
Playback resolves that event through the audio system. The row flags do
not change the voice. When the component starts, TS3W Steam
1.67.2 copies bits 0 and 1 into the play message. Bit 0 is
not sent on. Bit 1 becomes property `0x0347538C`, which is written in three
places and read nowhere in TS3W.exe or TSLHost.dll. The message always
carries the source position. The waterfall row has flags 2, the
`ep6bubblecolumn_main` row has flags 8, and both play the same way.

The Swarm library uses a half-open component LOD range. TS3W Steam
1.67.2.024037 selects a component when its stored start is at most the
current ordinal and its stored end is larger.
The regular world update computes the distance from the view position
to the effect position. It starts the ordinal at 1 and
increments it while the distance reaches the threshold at that ordinal
and another distance bound remains. The waterfall's
bounds `[10, 40, 120, 200]` select ordinals 1, 2 and 3 at the thresholds
40 and 120. The bounds at consecutive indices determine the clamped
interpolation factor. A component with multiple scale triples selects
the entries at `ordinal - start` and the following index.

A visual whose own LOD bound list is empty uses a list owned by the
effect manager instead. When TS3W attaches a visual descriptor to an
instance it records whether the descriptor has any bounds of its own; the
world update reads the descriptor's list when it has, and the manager's
list otherwise. The manager fills its list with three bounds
`[0, 100, 200]` when it is built, and no later change to that list was
found, so it is treated as fixed. With these bounds a visual stays at
ordinal 1 below 100 and uses ordinal 2 from 100 onwards; the
interpolation factor runs from 0 to 1 over `[0, 100)` and over
`[100, 200]`, and stays at 1 beyond 200. The installed butterflies
(`butterflyMonarchFree` and its child visuals) take this path.

Visual flag bit 20 replaces the distance by a measure of the place in the
view, with three weights of the visual. The first weight is added in full
for a visual straight behind the camera and not at all for one straight
ahead. The second would weigh the direction of the visual itself and is zero
in the whole library, so OpenHood refuses other values. The third multiplies
the distance. Fireworks use `[200, 0, 1]` or `[100, 0, 1]`: behind the camera
they count as farther away.

Commands of one kind can carry a selection group and a chance. The runtime
rolls one number below 65 536 when the group changes and starts the first
command at which the running sum of chances passes the roll. The sums are
per kind of component. A full sum is 65 535, so all commands after it start
as well: a lightning strike draws one of its ribbons and every metaparticle.
The roll happens when the LOD reaches the group.
A roll over the first states of a metaparticle picks the one it begins with,
and the states without a group keep the numbers after it: this is how a fish
in a bowl gets its place. Sequences are rolled like every other component:
the love tester of World Adventures shows one of its four lamps this way.

The time scale of a placement multiplies the seconds that its component gets
in each step, whatever its kind.

A nested visual takes only the size from its LOD scales. It is interpolated
within the band like the scales of an emitter, and scales the visual about
its origin.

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
one supplies the decoded base image level. Version four includes explicit
four-corner segments for ribbons. Each edge carries its own
colour values. The low six bits of the draw mode select the blending: 0
(`decal`) is source-over and 4 (`additive`) adds. Mode 3 (`depthDecal`) does
not blend. It keeps the pixels whose alpha byte exceeds 128 and writes depth.
It has a queue of its own, unless layer 1, 2 or 4 gives it another one.
OpenHood draws that queue before the blended sprites. This order is inferred,
not confirmed in the original. The bubbles of thought balloons use the mode.
The other modes write no depth. Modes 1 (`decalInvertDepth`) and 5
(`additiveInvertDepth`) blend like 0 and 4, but only where the stored depth is
nearer than the sprite or equal. Modes 2 (`decalIgnoreDepth`) and 6
(`additiveIgnoreDepth`) have no depth test. Mode 17 (`subtractive`) subtracts
the colour times its alpha from the picture. Mode 11 (`clipAlpha`) stores an
opacity in the word after the mode. It drops the pixels where the texture
alpha times the vertex alpha is below 0.2 and blends the others source-over
with that opacity. Mode 7 (`modulate`) multiplies the picture by the colour;
no installed effect uses it or mode 9. OpenHood does not draw it and the
normal map modes, and names each such mode once in the log.

Mode 16 names a material of the library instead of an image. The low half of
the material's header is the hash of its shader. All installed materials but
the privacy mosaic use `FluidEffect`, which replaces the picture by a bent and
tinted copy of the scene behind the sprite, without blending:

- Nothing is drawn where the texture alpha times the vertex alpha is below
  `alphaCutoff`.
- The scene is read at an offset of the normal map's XY times
  `RefractionDistortionScale`, `clipAlphaOpacity`, the vertex alpha and 0.1.
- The colour is scene × tint × `MultiplyValue` + `AdditiveValue` + highlight ×
  `specularScale`. The tint is the texture times the vertex colour. By
  `EdgeDarkening` it approaches itself times the squared cosine between the
  normal and the view. The highlight is the environment map and the lights
  with exponent 10, times a Fresnel term with offset 0.2.
- The normal map is used in world axes, without a tangent basis.
- Without a layer of its own the sprite is in the queue of layer two.

The defaults are 0.2 for `alphaCutoff`, 0.5 for `clipAlphaOpacity` and 1 for
`specularScale` and `MultiplyValue`. The shader file has no default for
`EdgeDarkening` and `AdditiveValue`, which some materials leave out. OpenHood
takes zero there. That is not confirmed, nor is it known whether these sprites
store their depth (OpenHood does not). Of the four lights of the original
OpenHood uses one: the sun, or the light of the parent's room. The environment
is the reflection probe of the lot. All refractive surfaces of a frame share
one copy of the solid scene, so other sprites do not show through them.

## Metaparticles and sequences

Kind 2 and kind 4 commands start visuals by name. The visual graph resolves
each name once when its parent starts. An empty name, or a name the library
does not define, gives no visual. The original treats it the same way. A
name whose graph contains a feature OpenHood does not reproduce is an
error. The check follows nested names and stops at cycles.

In TS3W 1.67.2, a metaparticle is a particle system in which each
particle owns a running child visual.

- **Start.** The component resets the cycle clock and emission credit.
  It draws the start delay, or the retrigger interval when there is no
  delay. The first update after a hard start adds the preroll once. A hard
  start does nothing with a limited number of cycles and neither flag bit 2
  nor bit 31. If the
  child visual is missing, start does nothing and the component stays
  inactive.
- **Emission.** There are three modes:
  - Continuous works in steps of at most 1/15 s. Each step
    adds the rate curve, sampled at the cycle phase, to a fractional
    credit. The whole births spread evenly over the step, and each new
    particle is advanced by its share of the step.
  - Burst starts `ceil(rate * emit scale)` particles each
    time the phase crosses a cycle boundary. It skips a burst whose
    particles would already have died.
  - Maintain tops the population up to the rate.

  Cycle counts, retrigger gaps, cycle kills and the "hold last cycle"
  flag follow the same boundary logic in both timed modes. When the last
  cycle ends, the component stops softly. Flag bit 31 instead keeps the
  frame time inside the current cycle.
- **Particle setup.** Setup draws, in order:
  1. the lifetime, which may come out below zero: such a particle ends at its
     first step;
  2. the source point (torus, inscribed ellipsoid by rejection, or box);
  3. the direction box and the speed;
  4. the size, alpha and colour variations.

  Setup then applies the radial impulse and moves the point and velocity
  through the component transform. Flag bit 11 scales the size by the
  transform scale. For alignment 0, the heading is taken from the
  transform with the game's polynomial arctangent. With flag
  bit 20, setup also starts both random walks. Flag bit 19 starts one pair of
  walks for the whole component instead and bends its force with them.
  Flag bit 3 moves the newborn ahead by half of the first size key along its
  velocity divided by the drawn speed. A particle born on a path or without
  speed has no such lead.
- **Motion.** Rows without collision, walks, attractor or
  heavy drag use one trapezoidal step. Other rows use substeps of at most
  1/15 s: position, walks (re-drawn when their timers run out), global
  force, attractor pull from the strength curve, and drag. The attractor
  kills a particle inside its kill range. Flag bit 25 guides the particle
  from its current position and velocity to the next point on a cubic
  Hermite arc. When the target exceeds the reset speed times the remaining
  interval the particle age returns to the previous point's time.
  After the last timed point motion continues under the ordinary forces.
  Bit 26 samples the path directly by age and takes precedence over bit 25.
  Parameter 14 supplies a replacement path. Otherwise each particle uses
  the path of the state in which it was born.
- **Child visuals.** Each child is placed at its
  particle position. It is scaled by the size curve, the particle
  variation and the size parameter. Alignment 0 turns it about local up
  by the heading. Alignments 2 to 4 point local X, Y or Z along the
  velocity. The alpha curve and the clamped colour curve tint everything
  the child draws.

  Curves for roll, pitch and heading then turn the child, in that order.
  All three are multiplied by one factor of the particle: each authored
  variation draws it anew, so the last one decides. Alignment 1 multiplies
  the curves by the heading of the component. A damping value makes the
  heading of the flight follow a turn in steps of 1/15 s. The screw rate
  turns the child about the axis of its component as it turns a sprite.
  Wiggles then move the drawn child, not the particle, with the formula and
  the emission clock of a particle emitter.
- **Death.** When a particle dies, its child is stopped and
  kept until it finishes. The death visual starts at the particle
  position.
- **Collision.** Surfaces act only in detailed motion, after each
  substep's velocity update, and only when the row sets
  flag bit 12. The two building surfaces select a storey on the first
  update. One tests the particle against the floor and ceiling. A nonzero
  first point X sets a ceiling offset above the floor. The other tests
  the step against wall edges in the storey's horizontal plane. Neither
  collides outside a building. Both particle and metaparticle emitters
  keep the selected storey for subsequent updates. The collision flag
  gates each authored record individually, including repeated pairs of
  walls and floors. A hit restores the previous position and applies
  bounce and slide to the updated velocity. A lethal contact preserves
  the surface index for the corresponding death visual. TS3W runs one
  contact loop for every kind of surface: a death probability between 0 and
  1 draws a random number per contact, and the death visual starts no
  matter which surface killed the particle.
- **Snow.** Surface `0xD567204E` never hits. When one of its flags `0x0E` is
  set, a birth gets the height of the ground below it: lot floor, bridge or
  terrain, plus the snow depth, plus the first number of its first point.
- **Water.** Surface `0x0DB63D03` never hits either. The emitter takes the
  level of the open water, or of the terrain if that is higher, once at its
  first update, adds the first number of the first point and gives this
  height to every birth. Splashes and wakes of swimmers use it.
- **Planes.** Surface `0x8E88FAB0` is a quad given by a corner and two
  edges. On the emitter's first update the corners go
  through the component placement as particles are born, and the normal
  is the edges' normalized cross product turned by the placement. A
  substep hits the plane when it moves against the normal and a sphere
  moving from the previous position touches the plane inside the quad.
  A sphere that already overlaps the plane from the front
  is pushed back to touching it. The sphere's radius is the surface radius
  times the scale of the houseboat, if any, and the particle's drawn size.
  The inside test takes the sphere's touching point, drops the normal's
  largest axis and counts edge crossings. A hit particle
  stops with its centre where the sphere touches. Death
  probability 1 then kills it, and the surface's death visual starts at
  that point in the world. TS3W hands the visual
  to the world, so OpenHood keeps it with the emitter until it finishes
  and ends it only on a hard stop. Otherwise the normal
  part of its velocity is reversed and scaled by the bounce, and the
  tangential part is scaled by the slide, both as `v - n(1 + bounce) -
  t(1 - slide)`. `ep6bubblecolumn_main` caps its column with such a plane,
  so the bubbles vanish at the top. The fishing spot effects such as
  `fishanchovyactive` let jumping fish fall back through a water plane
  with a radius of 0.05, and each one starts a splash.
- **Ground.** Surface `0x0E2A3A26` is the ground of the world: terrain and
  lot floors at level zero, without bridges. A step hits when the ground
  below its start, seen from above, is higher than its end. A step of less
  than a tenth of a unit across meets level ground. A longer one meets the
  line between the gaps at its two ends. The normal is always vertical. The
  ocean fish of Island Paradise turn back from the sea floor with it.
- **Balls.** Surface `0xCE9F4D94` is a ball that the row gives by a point and
  a radius. It is placed once, on the first update, through the component
  and stays there. A particle that meets it is put back on the ball and
  bounces if flag bit 0 is set. The bubbles of a diver carry such a ball.
- **Metaparticle impacts.** A metaparticle uses the same finite quad and
  moving sphere. Placement happens once on the first update, including
  when the emitter is off a lot. Surfaces run in authored order within each
  substep. The next surface sees the previous contact position. A lethal
  contact ends the substep and starts the death visual of that surface at
  the centre of the sphere in the world. This is independent of
  the metaparticle's own death component. A bounce, expiry or hard stop
  cannot start the surface death visual. The impact can keep drawing
  after the flying child stops.

A sequence starts its elements' visuals one at a time. Each start begins
at the first element.

- **Element windows.** An element with a non-negative time range holds
  for a random time in that range. An element with a negative range holds
  until its visual is no longer live.
- **Advancing.** The sequence moves at most one element per update.
  After the last element, it loops if flag bit 0 is set and otherwise
  stops.
- **The previous visual.** By default it stops softly and lingers until
  it finishes. Flag bit 2 stops it hard, and also makes the sequence's
  own stop hard. Flag bit 3 leaves it running.
- **Parameters.** Placement emit, size and alpha parameters do not reach
  sequences.

## Frame of a visual

A visual row starts with its 32-bit flags. After two 32-bit words that are
not used here follow the least and the greatest size on the screen, two
little-endian floats at offset 12.

In TS3W 1.67.2 a visual has two transforms: the frame that everything in it
lives in, and the place of the visual in that frame, where the births
happen. The frame starts as the world. A nested visual and the visual of a
metaparticle take over the frame of their holder. In every update the flags
change the two transforms in this order:

| Bit | Named installed visuals | Meaning |
| --- | --- | --- |
| 11 | 704 | both transforms lose their turn and keep place and scale |
| 16 | 71 | a scale about the origin keeps the size on the screen in the authored range; bit 17 makes the limits hard |
| 7 | 5382 | rigid: the place becomes part of the frame, so what was emitted moves, turns and scales with the owner |
| 0 and 1 | 371 | the frame turns about the origin of the visual: X points at the camera, Y to the right of the picture, Z to its top |

The size of a sprite is multiplied by the scale of the frame, never by the
scale of the place. The parts of a thought balloon therefore need bit 7: the
size curves of the metaparticles that carry them are scales of the place and
reach the sprites only through the frame. The bubble, its picture and the
two dots are authored to the right, above and at different depths towards
the camera. Without the turn the picture lies behind the bubble as soon as
the Sim looks away from the camera.

OpenHood applies bits 7 and 11 and the pair 0 and 1. It does not apply:

- bit 0 alone (15 visuals), a turn about the vertical by a camera axis that
  is not identified;
- bit 2 (90), an offset of each component towards the camera;
- bit 3 (21), which takes the camera as the place, and bit 4 (3), which
  takes it as the frame;
- bit 10, which no named visual has, and bit 16. The balloons have bit 16 with the range 0.2 to 15, which
  only matters very close to the camera or very far from it.

In a turned frame a snow or water surface moves a birth along the up axis of
the frame. What TS3W does there is not known.

## Particle emitters

In TS3W 1.67.2, a kind 1 command runs a particle emitter.
The owner's pose and the command's placement give the emitter its place in
the world. A particle takes its start position and velocity from there and
then lives in the frame of its visual. That frame is the world, so the
particle does not follow the owner, unless the visual is rigid (see
[Frame of a visual](#frame-of-a-visual)). In the world only a particle that
follows a path (physics type 2) is placed anew from the emitter in every
update, so it goes with the owner. Births share out the
way that the emitter went since the last update, unless it moved by more
than one unit, as in a teleport. Wind, gravity and the directional force of
the row act along the axes of the frame. An attractor goes with the emitter.
Metaparticles, the particles of the visuals they carry, and trails live in
the same frame, but metaparticle births are not spread along the way. The
particles of an effect that belongs to a houseboat live in the basis of the
boat. OpenHood does not have that basis yet.

- **Start.** A soft start (argument zero) never prerolls. A hard start adds
  the preroll to the first update, or puts the clock at the end of the cycle
  with flag bit 28. With a limited number of cycles and neither bit 2 nor
  bit 28 a hard start does nothing. Start clears the cycle phase, the emission credit and the
  wiggle clock. It draws the start delay, or the retrigger gap when no delay
  is authored. With flag bit 19 it also starts the emitter random walk, which
  bends the directional force until its timer runs out and is redrawn.
- **Emission.** Continuous emission uses steps of at most
  1/100 s. Each step adds the rate curve at the cycle phase to a fractional
  credit. Flag bits 8, 9 and 10 multiply the rate by the transform scale, its
  square or its cube. Burst and maintain work as in
  metaparticles. Flag bit 27 kills all particles at each cycle boundary, bit 2
  holds the last cycle, and bit 28 clamps the frame to the current cycle.
- **Particle setup.** Setup draws, in order:
  1. the lifetime;
  2. the start frame of an animated atlas;
  3. the source point and the velocity, as for metaparticles;
  4. the size, aspect, alpha and colour variations;
  5. the rotation variation;
  6. the per-axis offsets of the model rotation axis.

  With flag bit 31 a path whose first point has time zero replaces step 3,
  and a timed last point replaces the lifetime. Flag bit 3
  moves a stretched sprite half its projected length ahead.
- **Motion.** Physics type 2 follows the path. The particle
  position is a cubic Hermite curve between the path points around its age,
  with the volume centre and mean direction as the implicit start point.
  Type 1, and type 0 with heavy drag, use substeps of 1/100 s with the
  directional force, the attractor (bits 23 and 24) and drag. Other rows use
  one trapezoidal step.
- **End of a visual.** TS3W Steam 1.67.2 checks every started visual after
  the world update. The visual ends, with a hard stop, once none of its
  components is active, unless its flags carry `0x20`. An ended visual is no
  longer updated, so a view that leaves a LOD range and comes back does not
  start it again. A visual with `0x20` keeps running, and its components do
  start again. A nested visual ends by its own flags. It runs again only when
  the LOD of the visual that holds it selects it again. A visual that is
  soft-stopped, by a script or by the LOD of the visual that holds it, ends
  in the same way, with or without `0x20`: components with placement flag 1
  are cut as soon as the others have wound down. In the
  installed library most looping effects carry the flag and one-shot effects
  such as `ep2meteorShower` do not.
- **Placement flag 1.** A component with this bit does not count in that
  check: its visual ends without waiting for it. The bit changes nothing in
  how the component itself plays. OpenHood accepts it on emitters, nested
  visuals and sounds. One case is `ep6bubblecolumn_main`.
- **Linked emitters.** Placement flag 2 chains
  emitters in command order, and placement flag 4 ends a chain. A particle
  of a linked emitter that lives out its life, or is killed by a cycle,
  continues in the next emitter. It starts again from age zero with a new
  lifetime, and the receiver starts if it was idle. When a linked emitter
  finishes, the receiver stops softly too. A receiver never bears particles
  of its own, whatever its rate says. Metaparticles form chains in the same
  way and keep the visual that they carry, unless the next row names another
  one. The old visual then vanishes at once and the new one starts in its
  place: coloured eyes blink this way. OpenHood refuses a chain with other
  components.
- **Size and alpha.** Without flag bit 25 the size scale applies at birth.
  With bit 25 it applies to every draw. Bit 11 also applies the transform
  scale at birth.
- **Sprites.** Tiled textures step through their atlas cells by age and
  frame speed. The screw rate turns a particle about the vertical axis
  through the emitter, by its height or, with bit 29, by its horizontal
  distance. Wiggles add sine offsets driven by the emitter clock.
- **Model particles (flag bit 21).** The draw resource is a
  model instance in group 1. Alignments 2 to 4 point the model along the
  velocity; other alignments keep its own axes. The extra float delays the
  heading change, so the model eases towards a new heading over frames. A
  quarter turn stands the Y-up model in the Z-up Swarm basis. The model then
  spins about the authored axis curve plus its variation, and is scaled by
  the size curve.
- **Missing resources.** A sprite whose image is missing draws the
  `birch_leaf` texture (DDS `290777A5194EC6FC`). A sprite whose draw mode
  uses a material draws the material's diffuse map. A model particle always
  keeps its model key, and a model missing from the resources draws nothing.
- **Not reproduced.** OpenHood leaves out the rows of a visual (and plays
  the others) that have world gravity or wind, surfaces with an identifier
  that is not described above, hit
  effects, loop boxes and terrain maps. Placement flag 8 has
  no known effect on the emitter and is accepted.

## Ribbons

A ribbon lays points behind its component, one per segment length, or takes
them from parameter 14. The flags choose the strip:

| Bit | Meaning |
| ---: | --- |
| 0 | the points come from the script |
| 1, 2 | the two edges have their own colour, alpha; the strip is drawn in two halves with the base values in the middle |
| 3 | the strip faces the camera; with bit 7 every segment does, without it the first one does and the others carry its side around bends |
| 4 | the curves over the length slip along the strip; taper and fade do not |
| 5, 6 | without bit 3, the strip widens along the X axis, or along the X axis that the component had when it laid the point; with neither, along the vertical axis |
| 8 | the ribbon holds its last state |
| 9 | the directional force carries the points, and each is then pulled to one segment length from the point before it |
| 13 | the points stay in the world while the component moves |

The start and end alpha curves fade the two ends. Lit colour (bit 12), wind,
gravity and the two maps are not reproduced and leave the ribbon out.

## Component records

`component_sections` reads every effect section of the binary and types
each row. Row boundaries come from the same layout walker that the visual
reader uses, and each typed row must consume exactly its bytes. In the
Steam 1.67.2 library all 30 669 rows of the 14 sections are read this way:

| Kind | Name | Version | Rows |
|---:|---|---:|---:|
| 1 | Particle | 5 | 14 502 |
| 2 | Metaparticle | 1 | 3 733 |
| 3 | Decal | 2 | 31 |
| 4 | Sequence | 1 | 10 246 |
| 5 | Sound | 1 | 2 015 |
| 6 | Shake | 1 | 1 |
| 7 | Camera | 1 | 2 |
| 8 | Model | 1 | 6 |
| 9 | Screen | 1 | 3 |
| 11 | Game | 1 | 0 |
| 12 | Fast particle | 1 | 0 |
| 13 | Distribute | 1 | 1 |
| 14 | Ribbon | 2 | 120 |
| 15 | Beam (Sprite in the reader) | 2 | 9 |

Kind 10 does not occur. Byte order follows the general rule: integers,
scalars and scalar curves are big-endian; vectors, ranges, bounding boxes,
orientation rows and RGB values are little-endian floats. A curve is a
32-bit count followed by its keys. Strings are NUL-terminated.

Shared blocks:

- Emission parameters: lifetime range, preroll, delay range, retrigger
  range, direction box (two vectors), speed range, source volume box (two
  vectors) and, except in fast particles, a torus width.
- Environment (particles and metaparticles): wiggles (rate, rate direction,
  wiggle direction), four screen-bloom bytes, loop-box color and alpha
  curves, surfaces, six terrain-map repulsion values, a death probability,
  an altitude range and the force, emit-rate and emit-color map IDs.
- Surface: flags, 64-bit ID, bounce, slide, collision radius, death
  probability, pin offset, two effect names (on hit and on death) and a
  list of points.
- Random walk: time and strength ranges, turn range, turn offset, mix,
  a curve of turn offsets and a loop type byte.
- Attractor: strength curve, range and kill range. Path points hold a
  position, a velocity and a time.
- Draw reference: the layout already described for particles.

Kind-specific content:

- Particle (1): after the emitter fields used by the runtime come the
  environment, one random walk, the attractor origin and attractor, the
  path, and the version 2–5 additions: an unnamed vector with a point list,
  a byte, a float and one scale applied to all axes.
- Metaparticle (2): a 64-bit flag word, emission parameters, rate curve
  with its period and unsigned 32-bit cycle count, size, pitch, roll and
  heading curves with their variations and offsets, color and alpha with
  variations. Then the name of the visual started for each particle and
  the name of the visual started at its death, align mode, directional and
  global forces, wind, gravity, radial force and its location, drag, screw
  rate, the environment, two random walks, a preferred direction, align
  damping, bank amount and restore, attractor origin and attractor, the
  path and a tractor reset speed. `butterflyMonarchFree` uses row 35,
  which starts `butterflyMonarch` for each particle and has no death visual.
- Decal (3): flags, texture instance, a byte and a word of unestablished
  meaning, a byte for what follows the lifetime (0 starts again, 1 ends the
  decal, 2 keeps the last frame), lifetime, rotation, size, alpha, color and aspect
  curves, three variations, texture repeat and offset, emit-color map and a
  final byte present from version 2: the number of the value that a parameter
  with pairs of value and number holds for this row.
- Sequence (4): a list of elements, each a time range and a visual name,
  then a flag word.
- Sound (5): described above.
- Shake (6): lifetime, fade time, strength and frequency curves, aspect
  ratio, base table byte and falloff.
- Camera (7): flags, 16-bit view flags, lifetime, seven curves (heading,
  pitch, roll, distance, field of view, near and far clip), camera ID and a
  16-bit cubemap reference.
- Model (8): flags, model instance, size, color, alpha, a list of animated
  channels (length range, curve, curve variation, speed scale, channel and
  mode bytes), material instance and override set. A visual command of this
  type attaches one model to its transform without a particle emitter.
  The six installed rows have no animation channels or separate material.
  Each occurrence has independent size, tint, opacity and model overrides.
  The frame visitor supplies the model key and transform to the same MODL
  consumer as model particles. The renderer still requires its supported
  ParticleAnim material and skips absent keys.
- Screen (9): mode, flags, color, strength and distance curves, lifetime,
  delay, falloff, distance base, texture, filter passes (kind, destination,
  source and a byte parameter list), temporary buffers (screen ratio and
  size), and parameter lists of floats, 3-vectors, 2-vectors and 32-bit
  resource references.
- Game (11): flags, message ID, four data words, a message string and a
  lifetime.
- Fast particle (12): flags, emission parameters without torus width,
  rate curve with period, 16-bit cycles and speed scale, size, color and
  alpha curves, draw reference, align mode and the basic forces. The
  installation has no rows of this kind, so its layout is not confirmed by
  data; the walker now uses the published layout, which is eight bytes
  longer at the start than the earlier assumption.
- Distribute (13): flags, density, the name of the scattered visual,
  start, source type and size, a local transform (16-bit flags, scale,
  three orientation rows and a position), size and orientation curves with
  variations and offsets, color and alpha, surfaces, emit, color and pin map
  IDs, altitude range, draw reference, override set and a message ID.
- Ribbon (14): flags, lifetime range, offset and width curves, taper,
  fade, alpha decay, color and alpha curves over time, length and edge,
  start- and end-edge alpha, segment count and length, draw reference, UV
  tiling, two slip speeds, UV repeat (version 2; one before), directional
  force, wind, gravity, emit-color and force map IDs and map repulsion.
- Beam (15) contains flags, two subdivision words, the cycle length and a
  16-bit cycle count. Width, RGB and opacity curves are followed by texture
  scroll, repeats and two fade rates. These four big-endian floats precede
  two little-endian endpoint vectors. Fifteen big-endian floats include
  tangent angles and lengths, angular motion and noise controls. A draw
  reference and the texture override selector finish the row. The runtime
  generates a camera-facing strip along a cubic Hermite curve. Its endpoints
  can be updated independently while the visual plays.

Field names and order were checked against the independent parser cited
above and against the installed library. Synthetic tests cover every kind,
the agreement of each typed row with the layout walker and every
truncation.
