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
    TXTF = 0x0341_ACC9 => "TXTF",
    ANIM = 0x63A3_3EA7 => "ANIM",
    CASP = 0x034A_EECB => "CASP",
    TONE = 0x0354_796A => "TONE",
    SKIN_TONE_PRESET = 0x7268_3C15 => "SkinTonePreset",
    BONE_DELTA = 0x0355_E0A6 => "BOND",
    HAIR_TONE = 0x0355_5BA8 => "TONE",
    TRACK_MASK = 0x0332_60E3 => "TkMk",
    FACE = 0x0358_B08A => "FACE",
    ITUN = 0x03B3_3DDF => "ITUN",
    DETL = 0x03D8_6EA4 => "DETL",
    LOT_LOCATION = 0x046A_7235 => "Lot location",
    LOT_TERRAIN_LAYERS = 0x04EE_6ABB => "Lot terrain layers",
    LOT_KEYS = 0x05ED_1226 => "Lot resource keys",
    SBNO = 0x04F5_1033 => "SBNO",
    SIME = 0x04F8_8964 => "SIME",
    COMPOUND_BLEND = 0x051D_F2DD => "CompoundBlend",
    WALL_FLOOR_COMPOSITOR = 0x0563_919E => "Wall/floor compositor",
    BLEND_INFO = 0x062C_8204 => "BBLN",
    BGEO = 0x067C_AA11 => "BGEO",
    OBJS = 0x06B9_81ED => "OBJS",
    LOT_TERRAIN_PAINT = 0x06DC_847E => "Lot terrain paint",
    PET_BLEND = 0x0A03_7DDA => "PetBlend",
    FUR_BLEND = 0x93D8_4841 => "FurBlend",
    BLEND_UNIT = 0xB52F_5055 => "FBLN",
    LOT_ROOF = 0x11E3_2896 => "Lot roof",
    STBL = 0x2205_57DA => "STBL",
    WORLD_HEIGHTMAP = 0x2AD1_95F2 => "World heightmap",
    IMAG_PNG = 0x2F7D_0004 => "IMAG",
    LOT_WALL = 0x312E_7545 => "Lot walls",
    ROOM_INDEX = 0x0551_2255 => "Lot room index",
    OBJD = 0x319E_4F1D => "OBJD",
    EFFECT_OBJECT = 0x2DA1_8F83 => "Effect object",
    WORLD_TERRAIN_PAINT = 0x3D86_32D0 => "World terrain paint",
    WORLD_TERRAIN_COLLISION = 0x033B_2B66 => "World terrain collision",
    WORLD_TERRAIN_MESH = 0xAE39_399F => "World terrain mesh",
    WORLD_ROADS = 0x9063_660E => "World roads",
    LOT_OBJECT_TUNING = 0x04F7_BDA7 => "Lot object tuning",
    LOT_OBJECTS = 0x4D1A_5589 => "Lot object placements",
    STAIR_STYLE = 0x049C_A4CD => "Catalog modular stairs",
    RAILING_STYLE = 0x04C5_8103 => "Catalog modular railings",
    ROOF_STYLE = 0x91ED_BD3E => "Catalog roof style",
    LOT_GRID = 0xB125_533A => "Lot grid",
    LOT_WALL_ATTRIBUTES = 0xB142_2971 => "Lot wall edge attributes",
    CLIP = 0x6B20_C4F3 => "CLIP",
    VPXY = 0x7368_84F1 => "VPXY",
    AUDT = 0x8070_223D => "AUDT",
    S3SA = 0x073F_AA07 => "S3SA",
    RIG = 0x8EAF_13DE => "_RIG",
    ADS = 0x8FFB_80F6 => "_ADS",
    LDES = 0xD063_545B => "LDES",
    RSLT = 0xD304_4521 => "Routing and containment slots",
    LOT_THUMBNAIL = 0xD84E_7FC6 => "Lot thumbnail medium",
    NGMP = 0xF3A3_8370 => "NGMP",
    ROOF_PATTERN = 0xF1ED_BD86 => "Catalog roof pattern",
}
