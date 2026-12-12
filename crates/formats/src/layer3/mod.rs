//! MPEG-1 Layer III granule decoder (ISO/IEC 11172-3, clause 2.4.3.4).
//!
//! The decoder works on single granules whose side information and main
//! data are handed over directly, as EA Layer 3 stores them; there is no
//! frame header parsing and no bit reservoir. Intensity stereo is not
//! implemented (the 1.67.2 install never uses it).

mod tables;

use std::{f32::consts::PI, sync::OnceLock};

use tables::{PairTable, LINBITS, PAIR_TABLES, QUAD_A_CODES, QUAD_A_LENGTHS, SYNTHESIS_WINDOW};

/// Samples per channel in one granule.
pub(crate) const GRANULE: usize = 576;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Error {
    /// Side information or main data that cannot be decoded.
    Bitstream,
}

/// MSB-first reader over a byte slice.
#[derive(Clone)]
pub(crate) struct Bits<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Bits<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    /// Position in bits from the start of the slice.
    pub(crate) fn position(&self) -> usize {
        self.position
    }

    pub(crate) fn seek(&mut self, position: usize) {
        self.position = position;
    }

    pub(crate) fn bit(&mut self) -> Result<u32, Error> {
        let byte = *self.data.get(self.position / 8).ok_or(Error::Bitstream)?;
        let bit = (byte >> (7 - self.position % 8)) & 1;
        self.position += 1;
        Ok(u32::from(bit))
    }

    /// Read up to 32 bits.
    pub(crate) fn read(&mut self, count: u32) -> Result<u32, Error> {
        debug_assert!(count <= 32);
        let mut value = 0u64;
        for _ in 0..count {
            value = value << 1 | u64::from(self.bit()?);
        }
        Ok(value as u32)
    }
}

/// Side information of one channel in one granule (everything after the
/// scalefactor selection bits).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChannelSide {
    pub part2_3_length: u32,
    pub big_values: u32,
    pub global_gain: u32,
    pub scalefac_compress: u32,
    pub block_type: u8,
    pub mixed_block: bool,
    pub table_select: [u8; 3],
    pub subblock_gain: [u8; 3],
    pub region0_count: u32,
    pub region1_count: u32,
    pub preflag: bool,
    pub scalefac_scale: bool,
    pub count1_table_b: bool,
}

impl ChannelSide {
    /// Read the 59 MPEG-1 bits of one channel's granule side information.
    pub(crate) fn read(bits: &mut Bits) -> Result<Self, Error> {
        let mut side = Self {
            part2_3_length: bits.read(12)?,
            big_values: bits.read(9)?,
            global_gain: bits.read(8)?,
            scalefac_compress: bits.read(4)?,
            ..Self::default()
        };
        if side.big_values > 288 {
            return Err(Error::Bitstream);
        }
        if bits.bit()? == 1 {
            side.block_type = bits.read(2)? as u8;
            if side.block_type == 0 {
                return Err(Error::Bitstream);
            }
            side.mixed_block = bits.bit()? == 1;
            for table in &mut side.table_select[..2] {
                *table = bits.read(5)? as u8;
            }
            for gain in &mut side.subblock_gain {
                *gain = bits.read(3)? as u8;
            }
            // Implicit region boundaries: region 1 starts at sample 36 and
            // region 2 is empty.
            side.region0_count = if side.block_type == 2 && !side.mixed_block {
                8
            } else {
                7
            };
            side.region1_count = 36;
        } else {
            for table in &mut side.table_select {
                *table = bits.read(5)? as u8;
            }
            side.region0_count = bits.read(4)?;
            side.region1_count = bits.read(3)?;
        }
        side.preflag = bits.bit()? == 1;
        side.scalefac_scale = bits.bit()? == 1;
        side.count1_table_b = bits.bit()? == 1;
        Ok(side)
    }

    fn short(&self) -> bool {
        self.block_type == 2
    }
}

/// Scale factor band boundaries for one sample rate.
struct Bands {
    long: [u16; 23],
    short: [u16; 14],
}

const BANDS: [Bands; 3] = [
    // 44.1 kHz
    Bands {
        long: [
            0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 52, 62, 74, 90, 110, 134, 162, 196, 238, 288, 342,
            418, 576,
        ],
        short: [0, 4, 8, 12, 16, 22, 30, 40, 52, 66, 84, 106, 136, 192],
    },
    // 48 kHz
    Bands {
        long: [
            0, 4, 8, 12, 16, 20, 24, 30, 36, 42, 50, 60, 72, 88, 106, 128, 156, 190, 230, 276, 330,
            384, 576,
        ],
        short: [0, 4, 8, 12, 16, 22, 28, 38, 50, 64, 80, 100, 126, 192],
    },
    // 32 kHz
    Bands {
        long: [
            0, 4, 8, 12, 16, 20, 24, 30, 36, 44, 54, 66, 82, 102, 126, 156, 194, 240, 296, 364,
            448, 550, 576,
        ],
        short: [0, 4, 8, 12, 16, 22, 30, 42, 58, 78, 104, 138, 180, 192],
    },
];

const SLEN: [[u32; 2]; 16] = [
    [0, 0],
    [0, 1],
    [0, 2],
    [0, 3],
    [3, 0],
    [1, 1],
    [1, 2],
    [1, 3],
    [2, 1],
    [2, 2],
    [2, 3],
    [3, 1],
    [3, 2],
    [3, 3],
    [4, 2],
    [4, 3],
];

const PRETAB: [u8; 22] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 3, 3, 3, 2, 0,
];

/// Scale factors of one channel: long bands, or short bands × windows.
#[derive(Clone, Copy, Default)]
struct ScaleFactors {
    long: [u8; 22],
    short: [[u8; 3]; 13],
}

struct Constants {
    pow43: Vec<f32>,
    imdct_long: [[f32; 18]; 36],
    imdct_short: [[f32; 6]; 12],
    windows: [[f32; 36]; 4],
    synthesis: [[f32; 32]; 64],
    alias: [(f32, f32); 8],
    pair_trees: Vec<Tree>,
    quad_tree: Tree,
}

/// Binary decoding tree: inner nodes hold child indices, leaves a value.
#[derive(Default)]
struct Tree {
    nodes: Vec<[i32; 2]>,
}

impl Tree {
    fn build(codes: impl Iterator<Item = (u32, u8, u16)>) -> Self {
        let mut tree = Self {
            nodes: vec![[0; 2]],
        };
        for (code, length, value) in codes {
            let mut node = 0;
            for i in (0..u32::from(length)).rev() {
                let bit = (code >> i & 1) as usize;
                if i == 0 {
                    tree.nodes[node][bit] = -1 - i32::from(value);
                } else {
                    if tree.nodes[node][bit] <= 0 {
                        tree.nodes.push([0; 2]);
                        tree.nodes[node][bit] = (tree.nodes.len() - 1) as i32;
                    }
                    node = tree.nodes[node][bit] as usize;
                }
            }
        }
        tree
    }

    fn decode(&self, bits: &mut Bits) -> Result<u16, Error> {
        let mut node = 0usize;
        loop {
            match self.nodes[node][bits.bit()? as usize] {
                0 => return Err(Error::Bitstream),
                next if next < 0 => return Ok((-1 - next) as u16),
                next => node = next as usize,
            }
        }
    }
}

fn constants() -> &'static Constants {
    static CONSTANTS: OnceLock<Constants> = OnceLock::new();
    CONSTANTS.get_or_init(|| {
        let pow43 = (0..8207).map(|i| (i as f64).powf(4. / 3.) as f32).collect();
        let imdct_long = std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                ((std::f64::consts::PI / 72.) * (2 * i + 1 + 18) as f64 * (2 * k + 1) as f64).cos()
                    as f32
            })
        });
        let imdct_short = std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                ((std::f64::consts::PI / 24.) * (2 * i + 1 + 6) as f64 * (2 * k + 1) as f64).cos()
                    as f32
            })
        });
        let sine36 = |i: usize| (PI / 36. * (i as f32 + 0.5)).sin();
        let sine12 = |i: usize| (PI / 12. * (i as f32 + 0.5)).sin();
        // Normal, start, short (12 points) and stop windows.
        let windows = [
            std::array::from_fn(sine36),
            std::array::from_fn(|i| match i {
                0..18 => sine36(i),
                18..24 => 1.,
                24..30 => sine12(i - 18),
                _ => 0.,
            }),
            std::array::from_fn(|i| if i < 12 { sine12(i) } else { 0. }),
            std::array::from_fn(|i| match i {
                0..6 => 0.,
                6..12 => sine12(i - 6),
                12..18 => 1.,
                _ => sine36(i),
            }),
        ];
        let synthesis = std::array::from_fn(|i| {
            std::array::from_fn(|k| {
                ((16 + i) as f64 * (2 * k + 1) as f64 * std::f64::consts::PI / 64.).cos() as f32
            })
        });
        const CI: [f64; 8] = [
            -0.6, -0.535, -0.33, -0.185, -0.095, -0.041, -0.0142, -0.0037,
        ];
        let alias = CI.map(|c| {
            let norm = (1. + c * c).sqrt();
            ((1. / norm) as f32, (c / norm) as f32)
        });
        let pair_trees = PAIR_TABLES
            .iter()
            .map(
                |PairTable {
                     size,
                     codes,
                     lengths,
                 }| {
                    Tree::build((0..codes.len()).map(|i| {
                        let value = (((i / size) << 4) | (i % size)) as u16;
                        (u32::from(codes[i]), lengths[i], value)
                    }))
                },
            )
            .collect();
        let quad_tree =
            Tree::build((0..16).map(|i| (u32::from(QUAD_A_CODES[i]), QUAD_A_LENGTHS[i], i as u16)));
        Constants {
            pow43,
            imdct_long,
            imdct_short,
            windows,
            synthesis,
            alias,
            pair_trees,
            quad_tree,
        }
    })
}

/// Polyphase synthesis history of one channel.
#[derive(Clone)]
struct Synthesis {
    v: [f32; 1024],
}

impl Default for Synthesis {
    fn default() -> Self {
        Self { v: [0.; 1024] }
    }
}

impl Synthesis {
    /// One time slot: 32 subband samples in, 32 PCM samples out.
    fn slot(&mut self, subbands: &[f32; 32], out: &mut [f32]) {
        let n = &constants().synthesis;
        self.v.copy_within(0..960, 64);
        for (v, row) in self.v[..64].iter_mut().zip(n) {
            *v = row.iter().zip(subbands).map(|(c, s)| c * s).sum();
        }
        for (j, out) in out[..32].iter_mut().enumerate() {
            let mut sum = 0.;
            for i in 0..8 {
                sum += self.v[128 * i + j] * SYNTHESIS_WINDOW[64 * i + j];
                sum += self.v[128 * i + 96 + j] * SYNTHESIS_WINDOW[64 * i + 32 + j];
            }
            *out = sum;
        }
    }
}

/// Channel mode of the granules: mono, or stereo with optional mid/side.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Mono,
    Stereo { mid_side: bool },
}

impl Mode {
    pub(crate) fn channels(self) -> usize {
        match self {
            Self::Mono => 1,
            Self::Stereo { .. } => 2,
        }
    }
}

/// Decoder state that carries across granules.
pub(crate) struct Decoder {
    bands: &'static Bands,
    scalefactors: [ScaleFactors; 2],
    overlap: [[[f32; 18]; 32]; 2],
    synthesis: [Synthesis; 2],
}

impl Decoder {
    /// `rate_index` is the MPEG-1 sample rate index (0 = 44.1 kHz, 1 = 48 kHz,
    /// 2 = 32 kHz).
    pub(crate) fn new(rate_index: usize) -> Option<Self> {
        Some(Self {
            bands: BANDS.get(rate_index)?,
            scalefactors: Default::default(),
            overlap: [[[0.; 18]; 32]; 2],
            synthesis: Default::default(),
        })
    }

    /// Decode one granule. `main` starts at the first main data bit and
    /// holds each channel's `part2_3_length` bits in turn. `scfsi` is only
    /// used for the second granule of a frame. Writes `GRANULE` samples per
    /// channel to `out`.
    pub(crate) fn granule(
        &mut self,
        second: bool,
        mode: Mode,
        scfsi: [u8; 2],
        sides: &[ChannelSide],
        main: &mut Bits,
        out: &mut [[f32; GRANULE]],
    ) -> Result<(), Error> {
        let channels = mode.channels();
        if sides.len() != channels || out.len() < channels {
            return Err(Error::Bitstream);
        }
        let mut spectrum = [[0f32; GRANULE]; 2];
        for (ch, side) in sides.iter().enumerate() {
            let start = main.position();
            let scfsi = if second && !side.short() {
                scfsi[ch]
            } else {
                0
            };
            self.read_scalefactors(ch, side, scfsi, main)?;
            let values =
                read_spectrum(side, self.bands, main, start + side.part2_3_length as usize)?;
            main.seek(start + side.part2_3_length as usize);
            requantize(
                side,
                self.bands,
                &self.scalefactors[ch],
                &values,
                &mut spectrum[ch],
            );
        }
        if mode == (Mode::Stereo { mid_side: true }) {
            let (left, right) = spectrum.split_at_mut(1);
            for (m, s) in left[0].iter_mut().zip(right[0].iter_mut()) {
                let (a, b) = (*m, *s);
                *m = (a + b) * std::f32::consts::FRAC_1_SQRT_2;
                *s = (a - b) * std::f32::consts::FRAC_1_SQRT_2;
            }
        }
        for (ch, side) in sides.iter().enumerate() {
            let x = &mut spectrum[ch];
            if side.short() {
                reorder(side, self.bands, x);
            }
            antialias(side, x);
            self.hybrid(ch, side, x);
            let mut slot = [0f32; 32];
            for t in 0..18 {
                for (sb, s) in slot.iter_mut().enumerate() {
                    *s = x[18 * sb + t];
                }
                self.synthesis[ch].slot(&slot, &mut out[ch][32 * t..32 * t + 32]);
            }
        }
        Ok(())
    }

    fn read_scalefactors(
        &mut self,
        ch: usize,
        side: &ChannelSide,
        scfsi: u8,
        bits: &mut Bits,
    ) -> Result<(), Error> {
        let [slen1, slen2] = SLEN[side.scalefac_compress as usize];
        let sf = &mut self.scalefactors[ch];
        if side.short() {
            let mut fresh = ScaleFactors::default();
            if side.mixed_block {
                for band in &mut fresh.long[..8] {
                    *band = bits.read(slen1)? as u8;
                }
                for band in &mut fresh.short[3..6] {
                    for w in band {
                        *w = bits.read(slen1)? as u8;
                    }
                }
            } else {
                for band in &mut fresh.short[..6] {
                    for w in band {
                        *w = bits.read(slen1)? as u8;
                    }
                }
            }
            for band in &mut fresh.short[6..12] {
                for w in band {
                    *w = bits.read(slen2)? as u8;
                }
            }
            *sf = fresh;
            return Ok(());
        }
        // Long blocks; a set selection bit keeps the previous granule's
        // factors for its band group.
        const GROUPS: [std::ops::Range<usize>; 4] = [0..6, 6..11, 11..16, 16..21];
        for (g, range) in GROUPS.into_iter().enumerate() {
            if scfsi >> (3 - g) & 1 == 1 {
                continue;
            }
            let slen = if g < 2 { slen1 } else { slen2 };
            for band in &mut sf.long[range] {
                *band = bits.read(slen)? as u8;
            }
        }
        sf.long[21] = 0;
        Ok(())
    }

    fn hybrid(&mut self, ch: usize, side: &ChannelSide, x: &mut [f32; GRANULE]) {
        let c = constants();
        for sb in 0..32 {
            let block_type = if side.mixed_block && sb < 2 {
                0
            } else {
                side.block_type as usize
            };
            let input = &x[18 * sb..18 * sb + 18];
            let mut z = [0f32; 36];
            if block_type == 2 {
                for w in 0..3 {
                    for i in 0..12 {
                        let y: f32 = (0..6).map(|k| input[3 * k + w] * c.imdct_short[i][k]).sum();
                        z[6 + 6 * w + i] += y * c.windows[2][i];
                    }
                }
            } else {
                for (i, z) in z.iter_mut().enumerate() {
                    let y: f32 = input.iter().zip(&c.imdct_long[i]).map(|(a, b)| a * b).sum();
                    *z = y * c.windows[block_type][i];
                }
            }
            let overlap = &mut self.overlap[ch][sb];
            let out = &mut x[18 * sb..18 * sb + 18];
            for i in 0..18 {
                out[i] = z[i] + overlap[i];
                overlap[i] = z[18 + i];
            }
            if sb % 2 == 1 {
                for v in out.iter_mut().skip(1).step_by(2) {
                    *v = -*v;
                }
            }
        }
    }
}

/// Huffman-decode the big values and count1 regions into quantized values.
fn read_spectrum(
    side: &ChannelSide,
    bands: &Bands,
    bits: &mut Bits,
    end: usize,
) -> Result<[i32; GRANULE], Error> {
    let c = constants();
    let mut values = [0i32; GRANULE];
    let big = 2 * side.big_values as usize;
    let (region1, region2) = if side.block_type != 0 {
        (36, GRANULE)
    } else {
        let r1 = (side.region0_count + 1) as usize;
        let r2 = (side.region0_count + side.region1_count + 2) as usize;
        (
            usize::from(bands.long[r1.min(22)]),
            usize::from(bands.long[r2.min(22)]),
        )
    };
    let mut i = 0;
    while i < big {
        let table = if i < region1 {
            side.table_select[0]
        } else if i < region2 {
            side.table_select[1]
        } else {
            side.table_select[2]
        } as usize;
        let tree = match table {
            0 => {
                i += 2;
                continue;
            }
            4 | 14 => return Err(Error::Bitstream),
            1..16 => &c.pair_trees[table],
            16..24 => &c.pair_trees[16],
            _ => &c.pair_trees[17],
        };
        let pair = tree.decode(bits)?;
        let linbits = LINBITS[table];
        for (n, v) in [pair >> 4, pair & 15].into_iter().enumerate() {
            let mut v = u32::from(v);
            if linbits > 0 && v == 15 {
                v += bits.read(linbits)?;
            }
            let mut v = v as i32;
            if v != 0 && bits.bit()? == 1 {
                v = -v;
            }
            values[i + n] = v;
        }
        i += 2;
    }
    while i + 4 <= GRANULE && bits.position() < end {
        let quad = if side.count1_table_b {
            15 - bits.read(4)? as u16
        } else {
            c.quad_tree.decode(bits)?
        };
        let mut quads = [0i32; 4];
        for (n, q) in quads.iter_mut().enumerate() {
            if quad >> (3 - n) & 1 == 1 {
                *q = if bits.bit()? == 1 { -1 } else { 1 };
            }
        }
        if bits.position() > end {
            break;
        }
        values[i..i + 4].copy_from_slice(&quads);
        i += 4;
    }
    if bits.position() > end {
        // Overrun by the final quadruple, which was dropped above; other
        // overruns mean corrupt data.
        if i < big {
            return Err(Error::Bitstream);
        }
    }
    Ok(values)
}

fn requantize(
    side: &ChannelSide,
    bands: &Bands,
    sf: &ScaleFactors,
    values: &[i32; GRANULE],
    out: &mut [f32; GRANULE],
) {
    let c = constants();
    let global = 0.25 * (side.global_gain as f32 - 210.);
    let multiplier = if side.scalefac_scale { 1. } else { 0.5 };
    let mut scaled = |i: usize, exponent: f32| {
        let v = values[i];
        if v != 0 {
            let magnitude = c.pow43[v.unsigned_abs().min(8206) as usize] * exponent.exp2();
            out[i] = if v < 0 { -magnitude } else { magnitude };
        }
    };
    let long = |band: usize| {
        let pre = if side.preflag { PRETAB[band] } else { 0 };
        global - multiplier * f32::from(sf.long[band] + pre)
    };
    if !side.short() {
        for band in 0..22 {
            let exponent = long(band);
            for i in usize::from(bands.long[band])..usize::from(bands.long[band + 1]) {
                scaled(i, exponent);
            }
        }
        return;
    }
    let first_short = if side.mixed_block {
        for band in 0..8 {
            let exponent = long(band);
            for i in usize::from(bands.long[band])..usize::from(bands.long[band + 1]) {
                scaled(i, exponent);
            }
        }
        3
    } else {
        0
    };
    for band in first_short..13 {
        let start = 3 * usize::from(bands.short[band]);
        let width = usize::from(bands.short[band + 1] - bands.short[band]);
        for w in 0..3 {
            let exponent = global
                - 2. * f32::from(side.subblock_gain[w])
                - multiplier * f32::from(sf.short[band][w]);
            for i in start + w * width..start + (w + 1) * width {
                scaled(i, exponent);
            }
        }
    }
}

/// Interleave the three windows of each short band so that each subband
/// holds `[w0, w1, w2]` triples.
fn reorder(side: &ChannelSide, bands: &Bands, x: &mut [f32; GRANULE]) {
    let source = *x;
    let first = if side.mixed_block { 3 } else { 0 };
    for band in first..13 {
        let start = 3 * usize::from(bands.short[band]);
        let width = usize::from(bands.short[band + 1] - bands.short[band]);
        for w in 0..3 {
            for j in 0..width {
                x[start + 3 * j + w] = source[start + w * width + j];
            }
        }
    }
}

fn antialias(side: &ChannelSide, x: &mut [f32; GRANULE]) {
    let limit = match (side.short(), side.mixed_block) {
        (true, false) => return,
        (true, true) => 2,
        _ => 32,
    };
    let alias = &constants().alias;
    for sb in 1..limit {
        for (i, &(cs, ca)) in alias.iter().enumerate() {
            let a = x[18 * sb - 1 - i];
            let b = x[18 * sb + i];
            x[18 * sb - 1 - i] = a * cs - b * ca;
            x[18 * sb + i] = b * cs + a * ca;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pack `(value, width)` fields MSB-first.
    fn pack(fields: &[(u32, u32)]) -> Vec<u8> {
        let mut bits = Vec::new();
        for &(value, width) in fields {
            for i in (0..width).rev() {
                bits.push((value >> i & 1) as u8);
            }
        }
        bits.chunks(8)
            .map(|c| c.iter().enumerate().fold(0, |b, (i, &v)| b | v << (7 - i)))
            .collect()
    }

    #[test]
    fn every_code_decodes_to_its_pair() {
        let c = constants();
        for (n, table) in PAIR_TABLES.iter().enumerate() {
            for i in 0..table.codes.len() {
                let bytes = pack(&[(u32::from(table.codes[i]), u32::from(table.lengths[i]))]);
                let mut bits = Bits::new(&bytes);
                let value = c.pair_trees[n].decode(&mut bits).unwrap();
                assert_eq!(value, (((i / table.size) << 4) | (i % table.size)) as u16);
                assert_eq!(bits.position(), usize::from(table.lengths[i]));
            }
        }
        for i in 0..16 {
            let bytes = pack(&[(u32::from(QUAD_A_CODES[i]), u32::from(QUAD_A_LENGTHS[i]))]);
            assert_eq!(
                c.quad_tree.decode(&mut Bits::new(&bytes)).unwrap(),
                i as u16
            );
        }
    }

    #[test]
    fn synthesis_matches_the_reference_formula() {
        let mut synthesis = Synthesis::default();
        let mut history: Vec<[f64; 64]> = Vec::new();
        for slot in 0..20 {
            let subbands: [f32; 32] =
                std::array::from_fn(|k| ((slot * 37 + k * 11) % 23) as f32 / 23. - 0.5);
            let mut out = [0f32; 32];
            synthesis.slot(&subbands, &mut out);
            // Matrixing into V, newest first, then the windowed sum.
            history.insert(
                0,
                std::array::from_fn(|i| {
                    (0..32)
                        .map(|k| {
                            ((16 + i) as f64 * (2 * k + 1) as f64 * std::f64::consts::PI / 64.)
                                .cos()
                                * f64::from(subbands[k])
                        })
                        .sum()
                }),
            );
            let v = |n: usize| history.get(n / 64).map_or(0., |h| h[n % 64]);
            for (j, got) in out.iter().enumerate() {
                let want: f64 = (0..8)
                    .map(|i| {
                        v(128 * i + j) * f64::from(SYNTHESIS_WINDOW[64 * i + j])
                            + v(128 * i + 96 + j) * f64::from(SYNTHESIS_WINDOW[64 * i + 32 + j])
                    })
                    .sum();
                assert!((f64::from(*got) - want).abs() < 1e-5, "{slot} {j}");
            }
        }
    }

    #[test]
    fn side_information_fields_are_read_in_order() {
        // part2_3 300, big_values 20, global gain 150, scalefac_compress 9,
        // window switching with a short block, mixed off, tables 1 and 2,
        // subblock gains 1 2 3, preflag 0, scalefac_scale 1, count1 table B.
        let bytes = pack(&[
            (300, 12),
            (20, 9),
            (150, 8),
            (9, 4),
            (1, 1),
            (2, 2),
            (0, 1),
            (1, 5),
            (2, 5),
            (1, 3),
            (2, 3),
            (3, 3),
            (0, 1),
            (1, 1),
            (1, 1),
        ]);
        let side = ChannelSide::read(&mut Bits::new(&bytes)).unwrap();
        assert_eq!(
            side,
            ChannelSide {
                part2_3_length: 300,
                big_values: 20,
                global_gain: 150,
                scalefac_compress: 9,
                block_type: 2,
                mixed_block: false,
                table_select: [1, 2, 0],
                subblock_gain: [1, 2, 3],
                region0_count: 8,
                region1_count: 36,
                preflag: false,
                scalefac_scale: true,
                count1_table_b: true,
            }
        );
        // Window switching with block type 0 is reserved.
        let reserved = pack(&[(0, 21), (0, 12), (1, 1), (0, 2), (0, 25)]);
        assert_eq!(
            ChannelSide::read(&mut Bits::new(&reserved)),
            Err(Error::Bitstream)
        );
    }

    #[test]
    fn a_single_spectral_line_decodes_to_a_finite_tone() {
        // big_values 1 with table 1: the pair (1, 0) at index 2, then a
        // positive sign.
        let index = 2;
        let length = u32::from(PAIR_TABLES[1].lengths[index]);
        let side = ChannelSide {
            part2_3_length: length + 1,
            big_values: 1,
            global_gain: 210,
            table_select: [1, 1, 1],
            region0_count: 7,
            region1_count: 7,
            ..ChannelSide::default()
        };
        let main = pack(&[(u32::from(PAIR_TABLES[1].codes[index]), length), (0, 1)]);
        let mut decoder = Decoder::new(0).unwrap();
        let mut out = [[0f32; GRANULE]; 1];
        let mut energy = 0.;
        for granule in 0..4 {
            let mut bits = Bits::new(&main);
            decoder
                .granule(
                    granule % 2 == 1,
                    Mode::Mono,
                    [0; 2],
                    &[side],
                    &mut bits,
                    &mut out,
                )
                .unwrap();
            assert_eq!(bits.position(), length as usize + 1);
            assert!(out[0].iter().all(|s| s.is_finite() && s.abs() < 1.));
            energy += out[0].iter().map(|s| s * s).sum::<f32>();
        }
        assert!(energy > 1e-3, "{energy}");
    }
}
