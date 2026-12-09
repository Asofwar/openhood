macro_rules! resource_types {
    ($($constant:ident = $id:literal => $name:literal),+ $(,)?) => {
        $(
            #[doc = concat!("DBPF resource type ", $name, ".")]
            pub const $constant: u32 = $id;
        )+

        /// Returns the community name for a known resource type.
        pub fn name(type_id: u32) -> Option<&'static str> {
            match type_id {
                $($constant => Some($name),)+
                _ => None,
            }
        }
    };
}

// Source: https://modthesims.info/wiki.php?title=Sims_3%3APackedFileTypes
resource_types! {
    BONE = 0x00AE_6C67 => "BONE",
    DDS = 0x00B2_D882 => "_IMG",
    GEOM = 0x015A_1849 => "GEOM",
    NMAP = 0x0166_038C => "NMAP",
    MODL = 0x0166_1233 => "MODL",
    AUDIO_SNR = 0x01A5_27DB => "SNR",
    MATD = 0x01D0_E75D => "MATD",
    SKIN = 0x01D0_E76B => "SKIN",
    MLOD = 0x01D1_0F34 => "MLOD",
    AUDIO_SNS = 0x01EE_F63A => "SNS",
    MTST = 0x0201_9972 => "MTST",
    SPT2 = 0x021D_7E8C => "SPT2",
    SIMO = 0x025E_D6F4 => "SIMO",
    VOCE = 0x029E_333B => "VOCE",
    MIXR = 0x02C9_EFF2 => "MIXR",
    OBJK = 0x02DC_343F => "OBJK",
    XML = 0x0333_406C => "_XML",
    TXTC = 0x033A_1435 => "TXTC",
    CASP = 0x034A_EECB => "CASP",
    TONE = 0x0354_796A => "TONE",
    BONE_DELTA = 0x0355_E0A6 => "BOND",
    HAIR_TONE = 0x0355_5BA8 => "TONE",
    FACE = 0x0358_B08A => "FACE",
    ITUN = 0x03B3_3DDF => "ITUN",
    DETL = 0x03D8_6EA4 => "DETL",
    LOT_LOCATION = 0x046A_7235 => "Lot location",
    SBNO = 0x04F5_1033 => "SBNO",
    SIME = 0x04F8_8964 => "SIME",
    WALL_FLOOR_COMPOSITOR = 0x0563_919E => "Wall/floor compositor",
    BLEND_INFO = 0x062C_8204 => "BBLN",
    BGEO = 0x067C_AA11 => "BGEO",
    OBJS = 0x06B9_81ED => "OBJS",
    LOT_TERRAIN_PAINT = 0x06DC_847E => "Lot terrain paint",
    PET_BLEND = 0x0A03_7DDA => "PetBlend",
    BLEND_UNIT = 0xB52F_5055 => "FBLN",
    LOT_ROOF = 0x11E3_2896 => "Lot roof",
    STBL = 0x2205_57DA => "STBL",
    WORLD_HEIGHTMAP = 0x2AD1_95F2 => "World heightmap",
    IMAG_PNG = 0x2F7D_0004 => "IMAG",
    LOT_WALL = 0x312E_7545 => "Lot walls",
    OBJD = 0x319E_4F1D => "OBJD",
    WORLD_TERRAIN_PAINT = 0x3D86_32D0 => "World terrain paint",
    CLIP = 0x6B20_C4F3 => "CLIP",
    VPXY = 0x7368_84F1 => "VPXY",
    AUDT = 0x8070_223D => "AUDT",
    S3SA = 0x073F_AA07 => "S3SA",
    RIG = 0x8EAF_13DE => "_RIG",
    ADS = 0x8FFB_80F6 => "_ADS",
    LDES = 0xD063_545B => "LDES",
    LOT_THUMBNAIL = 0xD84E_7FC6 => "Lot thumbnail medium",
    NGMP = 0xF3A3_8370 => "NGMP",
}
