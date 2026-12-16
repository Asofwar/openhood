//! Rust source generation for inspected Windows x64 native imports.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::{self, Write};

use serde::Deserialize;

/// The stubs and the metadata substitutions required for ambiguous imports.
#[derive(Debug)]
pub struct GeneratedStubs {
    pub rust_source: String,
    pub aliases: Vec<Alias>,
    pub import_count: usize,
    pub entry_point_count: usize,
}

/// A distinct Rust export for a specific managed MethodDef.
#[derive(Debug, Eq, PartialEq)]
pub struct Alias {
    pub assembly: String,
    pub token: u32,
    pub symbol: String,
}

/// A malformed manifest or unsupported import in an otherwise valid manifest.
#[derive(Debug)]
pub enum GenerateError {
    Json(serde_json::Error),
    Imports(Vec<String>),
}

impl fmt::Display for GenerateError {
    fn fmt(&self, output: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(error) => write!(output, "invalid native manifest: {error}"),
            Self::Imports(errors) => {
                write!(output, "cannot generate native stubs")?;
                for error in errors {
                    write!(output, "\n{error}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for GenerateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(error) => Some(error),
            Self::Imports(_) => None,
        }
    }
}

#[derive(Deserialize)]
struct Import {
    assembly: String,
    token: u32,
    class: String,
    module: String,
    entry_point: String,
    result: Option<String>,
    result_marshal: Option<String>,
    result_type: Option<String>,
    result_marshaler: Option<String>,
    arguments: Vec<Argument>,
    error: Option<String>,
}

impl Import {
    fn ui_localization(&self, common: bool) -> bool {
        !common
            && self.assembly == "UI"
            && self.class == "Sims3.UI.LocalizedStringService"
            && matches!(
                self.entry_point.as_str(),
                "LocalizedStringService_GetLocalizedStringByUInt64"
                    | "LocalizedStringService_GetLocalizedStringByString"
                    | "LocalizedStringService_GetLocalizedStringByStringKey"
                    | "LocalizedStringService_ChangeLocale"
            )
    }

    // These exact PInvokeRedirect string adapters have an owned LPWStr body
    // and unchanged inputs. Other custom results include arrays, tokens and
    // ANSI strings. Methods with a separate input adapter use their own raw
    // binding, as do the four localized-service imports shared with UI.dll.
    fn has_wide_result_adapter(&self, common: bool) -> bool {
        if self.assembly != "ScriptCore" {
            return false;
        }
        let entry = self.entry_point.as_str();
        match self.binding_class(common) {
            Some("ScriptCore.World") => matches!(
                entry,
                "World_GetWorldFileName"
                    | "World_GetWorldNameKey"
                    | "World_GetLotName"
                    | "World_GetLotNameKey"
                    | "World_GetLotDescription"
                    | "World_GetLotDescriptionKey"
                    | "World_GetLotAddress"
                    | "World_GetLotAddressKey"
                    | "World_GetFloorSurfaceTypeImpl"
                    | "World_ObjectDesigner_GetDesignPresetImpl"
                    | "World_ObjectDesigner_GetObjectDesignPresetImpl"
                    | "World_ObjectDesigner_GetBuildBuyDesignPresetImpl"
            ),
            Some("ScriptCore.UIManager") => matches!(
                entry,
                "UIManager_GetStringPropertyImpl"
                    | "UIManager_ComboBoxGetValueImpl"
                    | "UIManager_GridGetCellTextValueImpl"
                    | "UIManager_GetSaveGameMetadataImpl"
                    | "UIManager_GetWorldMetadataImpl"
                    | "UIManager_GetWorldNameMetadataImpl"
                    | "UIManager_GetCustomMusicInfoImpl"
            ),
            Some("ScriptCore.LocalizedStringService") => matches!(
                entry,
                "LocalizedStringService_GetLocale"
                    | "LocalizedStringService_GetLocalizedLogoSuffix"
                    | "LocalizedStringService_GetLocalizedLogoSuffixEP"
            ),
            Some("ScriptCore.CASUtils") => matches!(
                entry,
                "CASUtils_CompoundBlendGetNameImpl"
                    | "CASUtils_PartDataGetNameImpl"
                    | "CASUtils_PartDataGetPresetImpl"
                    | "CASUtils_TextSearchLookupKeywordResultImpl"
                    | "CASUtils_InjectEyebrowColorImpl"
                    | "CASUtils_InjectTattooOpacity"
                    | "CASUtils_DesignPresetMergeTattooTemplates"
                    | "CASUtils_DesignPresetExtractTattooTemplate"
                    | "CASUtils_FacialBlendGetNameImpl"
                    | "CASUtils_SimOutfitGetPartPresetImpl"
            ),
            Some("ScriptCore.GameUtils") => matches!(
                entry,
                "GameUtils_GetCommandLineSwitch"
                    | "GameUtils_WorldFileSearchGetCurrentImpl"
                    | "GameUtils_GetConfigStringValue"
                    | "GameUtils_GetGenericString"
                    | "GameUtils_GetNativePath"
                    | "GameUtils_GetModFilesName"
                    | "GameUtils_CSVFileGetCurrentImpl"
                    | "GameUtils_CSVFileGetCurrent_ListImpl"
                    | "GameUtils_CSVFileGetLabelsImpl"
            ),
            Some("ScriptCore.DownloadContent") => matches!(
                entry,
                "DownloadContent_GetExportBinPackageNamesImpl"
                    | "DownloadContent_GetExportBinPackageInfoImpl"
            ),
            Some("ScriptCore.Simulator") => matches!(
                entry,
                "Simulator_CreateDnPExportFileImpl"
                    | "Simulator_CreateExportFileImpl"
                    | "Simulator_CreateScriptErrorFileImpl"
            ),
            Some("ScriptCore.EAText") => matches!(
                entry,
                "EAText_GetMoneyString" | "EAText_GetNumberString" | "EAText_GetTimeString"
            ),
            Some("ScriptCore.UserToolUtils") => matches!(
                entry,
                "UserToolUtils_ProductGenericImpl"
                    | "UserToolUtils_FeaturedItemGenericImpl"
                    | "UserToolUtils_GetPresetStringImpl"
            ),
            Some("ScriptCore.LoadSaveManager") => matches!(
                entry,
                "LoadSaveManager_GetLoadSaveFileInfoID_Impl"
                    | "LoadSaveManager_LoadChallengeData"
                    | "LoadSaveManager_LoadPassportData"
            ),
            Some("ScriptCore.SACS") => matches!(
                entry,
                "SACS_GetParamNameImpl"
                    | "SACS_GetParamStringImpl"
                    | "SACS_GetDebugStringImpl"
                    | "SACS_GetActiveClipInfoImpl"
            ),
            _ => false,
        }
    }

    fn original_variant_string(&self, common: bool) -> Result<bool, String> {
        if !self.has_wide_result_adapter(common) {
            return Ok(false);
        }
        match (
            self.result_marshal.as_deref(),
            self.result_type.as_deref(),
            self.result_marshaler.as_deref(),
        ) {
            // Compact ABI-only declarations do not establish string ownership.
            (None, None, None) => Ok(false),
            (
                Some("CustomMarshaler"),
                Some("System.String"),
                Some("ScriptCore.StringFromVariantMarshaler"),
            ) => Ok(true),
            _ => {
                Err("expected System.String with ScriptCore.StringFromVariantMarshaler".to_owned())
            }
        }
    }

    // Only the handler lookup is shared. The original MethodDef, owner, module,
    // argument names and trace policy still describe the actual caller.
    fn binding_class(&self, common: bool) -> Option<&str> {
        if self.ui_localization(common) {
            return Some(match self.entry_point.as_str() {
                "LocalizedStringService_GetLocalizedStringByUInt64"
                | "LocalizedStringService_GetLocalizedStringByString" => {
                    "ScriptCore.LocalizedStringService"
                }
                _ => self.class.as_str(),
            });
        }
        if self.assembly != "ScriptCore" {
            return None;
        }
        match self.class.as_str() {
            "ScriptCore.UTFConnectorUIManager" => (!common
                && self.entry_point.starts_with("UIManager_"))
            .then_some("ScriptCore.UIManager"),
            "ScriptCore.UTFConnectorSimulator" => {
                // These two declarations really do import Sims3Common.
                let file = matches!(
                    self.entry_point.as_str(),
                    "Simulator_CreateDnPExportFileImpl" | "Simulator_CreateExportFileImpl"
                );
                (common == file
                    && self.entry_point.starts_with("Simulator_")
                    && self.entry_point != "Simulator_DoCPPProfile")
                    .then_some("ScriptCore.Simulator")
            }
            class => common.then_some(class),
        }
    }
}

#[derive(Deserialize)]
struct Argument {
    name: String,
    kind: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AbiKind {
    Void,
    Scalar(&'static str),
    Pointer,
    AnsiString,
    WideString,
    BString,
    Aggregate(u32),
}

impl AbiKind {
    fn parse(value: Option<&str>) -> Result<Self, String> {
        Ok(match value {
            Some("void") => Self::Void,
            Some("i8") => Self::Scalar("i8"),
            Some("u8") => Self::Scalar("u8"),
            Some("i16") => Self::Scalar("i16"),
            Some("u16") => Self::Scalar("u16"),
            Some("i32") => Self::Scalar("i32"),
            Some("u32") => Self::Scalar("u32"),
            Some("i64") => Self::Scalar("i64"),
            Some("u64") => Self::Scalar("u64"),
            Some("f32") => Self::Scalar("f32"),
            Some("f64") => Self::Scalar("f64"),
            Some("ptr") => Self::Pointer,
            Some("cstr") => Self::AnsiString,
            Some("wstr") => Self::WideString,
            Some("bstr") => Self::BString,
            Some(value) if value.starts_with("aggregate:") => {
                let size = value["aggregate:".len()..]
                    .parse::<i32>()
                    .ok()
                    .filter(|&size| size > 0)
                    .ok_or_else(|| format!("invalid aggregate size in {value:?}"))?;
                Self::Aggregate(size as u32)
            }
            Some(value) => return Err(format!("unsupported ABI kind {value:?}")),
            None => return Err("missing ABI kind".to_owned()),
        })
    }

    fn rust_type(self) -> String {
        match self {
            Self::Void => "()".to_owned(),
            Self::Scalar(ty) => ty.to_owned(),
            Self::Pointer => "*mut core::ffi::c_void".to_owned(),
            Self::AnsiString => "*const u8".to_owned(),
            Self::WideString | Self::BString => "*const u16".to_owned(),
            Self::Aggregate(size) => format!("NativeAggregate{size}"),
        }
    }

    fn default_result(self) -> String {
        match self {
            Self::Void => String::new(),
            Self::Scalar("f32" | "f64") => "0.0".to_owned(),
            Self::Scalar(_) => "0".to_owned(),
            Self::Pointer => "core::ptr::null_mut()".to_owned(),
            Self::AnsiString | Self::WideString | Self::BString => "core::ptr::null()".to_owned(),
            Self::Aggregate(size) => format!("NativeAggregate{size}([0; {size}])"),
        }
    }

    fn trace_expression(self, index: usize, name: &str) -> String {
        if is_secret(name) {
            return "serde_json::Value::from(\"[REDACTED]\")".to_owned();
        }
        match self {
            Self::Scalar(_) => format!("serde_json::Value::from(_arg{index})"),
            Self::Pointer => format!("serde_json::Value::from(format!(\"{{:p}}\", _arg{index}))"),
            Self::AnsiString => format!("unsafe {{ crate::ansi_argument(_arg{index}) }}"),
            Self::WideString => format!("unsafe {{ crate::wide_argument(_arg{index}) }}"),
            Self::BString => format!("unsafe {{ crate::bstr_argument(_arg{index}) }}"),
            Self::Aggregate(size) => {
                format!("serde_json::Value::from(\"<{size}-byte aggregate>\")")
            }
            Self::Void => unreachable!("void arguments are rejected when loading the manifest"),
        }
    }
}

fn is_secret(name: &str) -> bool {
    let name = name.trim_start_matches('_').to_ascii_lowercase();
    matches!(name.as_str(), "password" | "token" | "credentials")
}

struct ValidatedImport {
    row: Import,
    trace: bool,
    result: AbiKind,
    arguments: Vec<AbiKind>,
    native_body: Option<&'static str>,
    variant_string_result: bool,
}

impl ValidatedImport {
    /// The original Windows entry and the Mono alias have identical pointer
    /// widths but distinct buffer formats. Only dispatch validated signatures.
    fn original_array_body(&self) -> Option<&'static str> {
        self.native_body?;
        match (self.row.class.as_str(), self.row.entry_point.as_str()) {
            ("ScriptCore.World", "World_FindGoodLocationAtCustomDepth") => Some(
                "unsafe { crate::saved_native_reader::placement::find_at_depth(_arg0, crate::native::read_vector3(_arg1.0), _arg2, _arg3, _arg4, _arg5, _arg6, _arg7, _arg8, _arg9, crate::saved_native_reader::placement::PlacementCall::Automation([_arg10, _arg11]), _arg12, _arg13, _arg14 != 0, _arg15, _arg16) }",
            ),
            ("ScriptCore.World", "World_GetDoorRoomsImpl") => Some(
                "crate::saved_native_reader::door_rooms_to(_arg0, _arg1, crate::saved_native_reader::rooms::arrays::ids)",
            ),
            ("ScriptCore.World", "World_GetConnectedRoomsImpl") => Some(
                "crate::saved_native_reader::rooms::connected_to(_arg0, _arg1, _arg2, crate::saved_native_reader::rooms::arrays::ids)",
            ),
            ("ScriptCore.World", "World_GetInsideRoomsAtLevelImpl") => Some(
                "crate::saved_native_reader::rooms::inside_to(_arg0, _arg1, _arg2, crate::saved_native_reader::rooms::arrays::ids)",
            ),
            ("ScriptCore.World", "World_GetTilesWithFloorFeaturesImpl") => Some(
                "crate::saved_native_reader::rooms::features::tiles_to(_arg0, _arg1, _arg2, _arg3, crate::saved_native_reader::rooms::arrays::tiles)",
            ),
            _ => None,
        }
    }

    fn requires_abi_alias(&self) -> bool {
        if self.row.ui_localization(self.trace) {
            return true;
        }
        if self.variant_string_result {
            return true;
        }
        self.row.binding_class(self.trace).is_some_and(|class| {
            matches!(
                (class, self.row.entry_point.as_str()),
                ("ScriptCore.VideoRecorder", "VideoRecorder_GetSettings")
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_CheckDeleteObjectImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_SetBuildBuyGenericCallbackImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_DesignModeSwap_SetNewCompositorImpl"
                    )
                    | ("ScriptCore.World", "World_DesignModeSwap_SetNewPatternImpl")
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_CreateLargePatternThumbnailImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_GetPatternThumbnailImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_SetHairSwatchCompositorImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_SetNewCompositorImpl"
                    )
                    | ("ScriptCore.World", "World_ObjectDesigner_SetNewPatternImpl")
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_SetThumbnailCompositorImpl"
                    )
                    | ("ScriptCore.World", "World_FindGoodLocationAtCustomDepth")
                    | ("ScriptCore.World", "World_FindPointsOnRoofs")
                    | ("ScriptCore.World", "World_FindPointsOnRoofsAbove")
                    | ("ScriptCore.TaskControl", "TaskControl_GetTaskContext")
                    | ("ScriptCore.TaskControl", "TaskControl_SetTaskContext")
                    | ("ScriptCore.TaskControl", "TaskControl_GetMethodChecksum")
                    | ("ScriptCore.World", "World_FindPlacesOnShoreline")
                    | ("ScriptCore.VisualEffect", "Swarm_SetFloatParams")
                    | ("ScriptCore.VisualEffect", "Swarm_SetIntParams")
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetFeaturedCASItemsListFilteredImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetFeaturedItemsListFilteredImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetFeaturedItemsListImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetFeaturedMainMenuItemsListImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetTNSFeatureItemImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetTNSListFeatureItemsImpl"
                    )
                    | ("ScriptCore.UIManager", "UIManager_PickPixelImpl")
                    | (
                        "ScriptCore.UIManager",
                        "UIManager_GetColorPickerSwatchesImpl"
                    )
                    | ("ScriptCore.World", "World_GetPoolRoomsImpl")
                    | ("ScriptCore.VideoRecorder", "VideoRecorder_SetSettings")
                    | ("ScriptCore.VideoRecorder", "VideoRecorder_GetLastPath")
                    | (
                        "ScriptCore.VideoRecorder",
                        "VideoRecorder_GetLastSnapshotPath"
                    )
                    | ("ScriptCore.AutomationUtils", "Automation_GetNextScript")
                    | ("ScriptCore.World", "World_GetObjectScreenCoverageData")
                    | (
                        "ScriptCore.ThumbnailManager",
                        "ThumbnailManager_LookupBBPreviewBound"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetCollectionListImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetCollectionPresetListImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_SetCollectionOrderImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_SetItemOrderInCollectionImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_AddColorInfoPresetImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_CreateDesignPresetThumbnailImpl"
                    )
                    | (
                        "ScriptCore.World",
                        "World_ObjectDesigner_SetDesignPresetCompositorImpl"
                    )
                    | ("ScriptCore.World", "World_GetGameObjTuningDataImpl")
                    | ("ScriptCore.World", "World_SetGameObjTuningDataImpl")
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetMoodletEffectTextIdsImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetMoodletEffectTextValuesImpl"
                    )
                    | (
                        "ScriptCore.Simulator",
                        "Simulator_GetSimulationObjectNameImpl"
                    )
                    | ("ScriptCore.World", "World_FindPlacesToDisembarkOnShoreline")
                    | (
                        "ScriptCore.LocalizedStringService",
                        "LocalizedStringService_GetLocalizedStringByUInt64"
                    )
                    | (
                        "ScriptCore.LocalizedStringService",
                        "LocalizedStringService_GetLocalizedStringByString"
                    )
                    | (
                        "ScriptCore.RouteManager",
                        "RouteManager_PlaceGroupSocialImpl"
                    )
                    | (
                        "ScriptCore.Animation",
                        "Animation_StartRandomClipController"
                    )
                    | ("ScriptCore.World", "World_GetObjectsImpl")
                    | ("ScriptCore.World", "World_RegisterCallbackDelegateImpl")
                    | (
                        "ScriptCore.PersistImports",
                        "Serializer_GetAssemblyHashCode"
                    )
                    | ("ScriptCore.PersistImports", "Serializer_LookupFieldOffsets")
                    | ("ScriptCore.PersistImports", "Serializer_ReadFastFields")
                    | ("ScriptCore.PersistImports", "Serializer_WriteFastFields")
                    | ("ScriptCore.Audio", "Audio_StartSoundArrayImpl")
                    | ("ScriptCore.Audio", "Audio_UpdateSoundArrayImpl")
                    | ("ScriptCore.Audio", "Audio_SoundFinishedCallbackImpl")
                    | ("ScriptCore.Audio", "Audio_SetEventModifiersImpl")
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_CreateHostMySimInvite"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_AcceptSendMeYourSimInvite"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ExportContentImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ExportLotImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ExportHouseholdImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ImportLotContentsImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_StoreLotContentsImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ExportLotContentsToExportBinImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ImportHouseholdContentsImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_StoreHouseholdContentsImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ImportInventoryImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_StoreInventoryImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_SaveCustomSim"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_SaveTravelSim"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_ImportSimDescriptionImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_GetImportedSimResourceKeys"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_GetPackageNameImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_GetImportsFolderImpl"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_GetFirstFilename"
                    )
                    | (
                        "ScriptCore.DownloadContent",
                        "DownloadContent_GetNextFilename"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_ShareHolidayGreetingCard"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBlazeLoginToken"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetLoginToken"
                    )
                    | ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRegCode")
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetPassportInviteeName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetPassportMessageText"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetPassportSimName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetGiftPostGiftHALId"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetGiftPostGiftName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetGiftPostImageKey"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetGiftPostObjectParams"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetWallPostAuthor"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetWallPostText"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetSystemWallPostAuthor"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetSystemWallPostText"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetCommentAuthor"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetCommentText"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetRankMessageKey"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetRankDescription"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeDescription"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeStartDate"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeEndDate"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeCategories"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEarnedBadgeID"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeDescription"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeStartDate"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeEndDate"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeCategories"
                    )
                    | ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeID")
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetBadgeStoreID"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_FriendsGetCrossroadsDesc"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_FriendsGetCrossroadsName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_FriendsGetPersona"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_FriendsGetSearchResultCrossroadsName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetEntitlementName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfilePersona"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileMyStatus"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileCrossroadsDesc"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetLatestStatusUpdateText"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeName"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeDesc"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeStartDate"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeNameIndex"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeDescIndex"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_GetProfileBadgeStartDateIndex"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_RegisterPromptForCredentialsCallback"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_RegisterPromptForShareCredentialsCallback"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_RegisterMemoryUploadStatusChangedCallback"
                    )
                    | (
                        "ScriptCore.SocialFeatures",
                        "SocialFeaturesHost_RegisterSocialFeaturesCallback"
                    )
                    | ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetUserID")
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetPersonaName"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetBlazeServerURL"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetCrossroadsServerURL"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetSims3ServiceUnreachableTitle"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetSims3ServiceUnreachableMsg"
                    )
                    | (
                        "ScriptCore.OnlineFeatures",
                        "OnlineFeaturesHost_GetCookieValueByKey"
                    )
                    | ("ScriptCore.CommandSystem", "Command_RegisterCommandImpl")
                    | ("ScriptCore.CommandSystem", "Command_GetCommandListImpl")
                    | ("ScriptCore.CommandSystem", "Command_GetCommandHelpImpl")
                    | ("ScriptCore.Simulator", "Simulator_EnableYieldAnalysis")
                    | ("ScriptCore.Simulator", "Simulator_CreateObjectImpl")
                    | ("ScriptCore.CacheManager", "CacheManager_ReadCachedData")
                    | ("ScriptCore.CacheManager", "CacheManager_WriteCachedData")
                    | (
                        "ScriptCore.Simulator",
                        "Simulator_GetAllSimulationObjectKeysImpl"
                    )
                    | (
                        "ScriptCore.Simulator",
                        "Simulator_AppendToScriptErrorFileImpl"
                    )
                    | ("ScriptCore.CASUtils", "CASUtils_GetColorInfoBytesImpl")
                    | ("ScriptCore.DeviceConfig", "DeviceConfig_GetResolutionList")
                    | (
                        "ScriptCore.CTProductModularObject",
                        "CTProductModularObject_GetResourceKeysImpl"
                    )
                    | (
                        "ScriptCore.UserToolUtils",
                        "UserToolUtils_GetObjectProductPresetIdListImpl"
                            | "UserToolUtils_GetProductListImpl"
                            | "UserToolUtils_GetProductSetImpl"
                            | "UserToolUtils_GetDeckProductListByTypeImpl"
                            | "UserToolUtils_GetRoofProductListImpl"
                            | "UserToolUtils_GetTerrainProductListByCategoryImpl"
                            | "UserToolUtils_GetWallPatternPresetListByTypeImpl"
                            | "UserToolUtils_GetFloorPatternPresetListByTypeImpl"
                            | "UserToolUtils_GetWallPatternProductListByTypeImpl"
                            | "UserToolUtils_GetFloorPatternProductListByTypeImpl"
                            | "UserToolUtils_GetObjectProductListFilteredImpl"
                    )
                    | (
                        "ScriptCore.Route",
                        "Route_GetObjectsToIgnoreForRoute"
                            | "Route_GetObjectsToIgnoreForRouteEndTurn"
                            | "Route_BeginFollowingRouteAnimationSpecMult"
                            | "Route_UpdateRouteAnimationSpecMult"
                            | "Route_InsertCustomPathAtIndex"
                            | "Route_SetLockKeys"
                            | "Route_FindObstaclesForSimAlongRoute"
                    )
                    | (
                        "ScriptCore.StreamHost",
                        "StreamHost_CreateFromBuffer"
                            | "StreamHost_ToArray"
                            | "StreamHost_ReadByteArray"
                            | "StreamHost_WriteByteArray"
                            | "StreamHost_ReadCharArrayUTF8"
                            | "StreamHost_WriteCharArrayUTF8"
                    )
                    | (
                        "ScriptCore.World",
                        "World_GetDoorRoomsImpl"
                            | "World_GetConnectedRoomsImpl"
                            | "World_GetInsideRoomsAtLevelImpl"
                            | "World_GetTilesWithFloorFeaturesImpl"
                            | "World_GetAllPondIds"
                            | "World_FindPlacesOnRoad"
                            | "World_FindPondRepresentativePositions"
                            | "World_GetRainPuddlesOnLotImpl"
                            | "World_ObjectGetFootprintNameHashes"
                            | "World_ObjectFootprintContainsPoints"
                            | "World_TestObjectPlacementPE"
                            | "World_TestObjectPlacementPQE"
                            | "World_TestObjectPlacementPQEI"
                    )
                    | (
                        "ScriptCore.Slots",
                        "Slots_GetRoutingSlotNamesImpl"
                            | "Slots_GetContainmentSlotNamesImpl"
                            | "Slots_GetChildrenImpl"
                    )
                    | ("ScriptCore.CASUtils", "CASUtils_ExtractHairColorImpl")
                    | ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetBoneDeltaImpl")
                    | (
                        "ScriptCore.CASUtils",
                        "CASUtils_SimBuilderSetPartCompositorImpl"
                    )
                    | ("ScriptCore.CASUtils", "CASUtils_ExtractTattooDimensions")
                    | ("ScriptCore.CASUtils", "CASUtils_InjectTattooDimensions")
                    | ("ScriptCore.CASUtils", "CASUtils_ExtractTattooColors")
                    | ("ScriptCore.CASUtils", "CASUtils_InjectTattooColors")
                    | ("ScriptCore.CASUtils", "CASUtils_ExtractEnabledLayerIndices")
                    | ("ScriptCore.CASUtils", "CASUtils_ExtractEyebrowColorImpl")
                    | (
                        "ScriptCore.CASUtils",
                        "CASUtils_DesignPresetReplaceHairColorsImpl"
                    )
                    | (
                        "ScriptCore.RouteManager",
                        "RouteManager_FootprintSetLockKeys"
                    )
            )
        })
    }

    fn new(row: Import, trace: bool) -> Result<Self, String> {
        if let Some(error) = &row.error {
            return Err(error.clone());
        }
        if row.assembly.is_empty()
            || row
                .assembly
                .chars()
                .any(|ch| matches!(ch, '\t' | '\r' | '\n' | '\0'))
        {
            return Err("invalid assembly name".to_owned());
        }
        if row.token & 0xff00_0000 != 0x0600_0000 || row.token & 0x00ff_ffff == 0 {
            return Err("expected a MethodDef token".to_owned());
        }
        if row.entry_point.is_empty()
            || !row.entry_point.bytes().all(|byte| {
                byte.is_ascii_alphanumeric()
                    || matches!(byte, b'_' | b'.' | b'@' | b'?' | b'$' | b'-')
            })
        {
            return Err("invalid native export name".to_owned());
        }
        let result =
            AbiKind::parse(row.result.as_deref()).map_err(|error| format!("return: {error}"))?;
        // Older manifests mistook UI's orphaned return marshal descriptor for
        // a pointer. The MethodDef and the import both actually return void.
        let result = if row.ui_localization(trace)
            && row.entry_point == "LocalizedStringService_ChangeLocale"
            && row.result_marshal.as_deref() == Some("CustomMarshaler")
            && result == AbiKind::Pointer
        {
            AbiKind::Void
        } else {
            result
        };
        let arguments = row
            .arguments
            .iter()
            .enumerate()
            .map(|(index, argument)| {
                AbiKind::parse(argument.kind.as_deref())
                    .and_then(|kind| match kind {
                        AbiKind::Void => Err("void is not an argument type".to_owned()),
                        other => Ok(other),
                    })
                    .map_err(|error| format!("argument {}: {error}", index + 1))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let native_body = native_forwarder(&row, trace, result, &arguments)?;
        let variant_string_result = native_body.is_some()
            && result == AbiKind::Pointer
            && row.original_variant_string(trace)?;
        // A default-marshaled Boolean and ThumbnailSize both lower to i32.
        // Reject unknown argument orders instead of interpreting a size as a flag.
        if native_body.is_some()
            && row.class == "ScriptCore.UTFConnectorUIManager"
            && row.entry_point == "UIManager_GetCASThumbnailImageImpl"
            && (row.arguments.len() != 6
                || row.arguments[4].name != "liveUpdate"
                || row.arguments[5].name != "size")
        {
            return Err("unexpected UTFConnector CAS thumbnail argument order".to_owned());
        }
        Ok(Self {
            row,
            trace,
            result,
            arguments,
            native_body,
            variant_string_result,
        })
    }
}

fn native_forwarder(
    row: &Import,
    trace: bool,
    result: AbiKind,
    arguments: &[AbiKind],
) -> Result<Option<&'static str>, String> {
    use AbiKind::{Pointer, Scalar, Void};

    let Some(class) = row.binding_class(trace) else {
        return Ok(None);
    };
    let (required_result, required_args, body): (AbiKind, &[AbiKind], _) =
        match (class, row.entry_point.as_str()) {
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GetPregenerationStatus") => (Scalar("u64"), &[], "crate::thumbnail_manager::pregeneration::status()"),
            ("ScriptCore.GameUtils", "GameUtils_RegisterCheats") => (Void, &[], "crate::commands::cheats::register(true);"),
            ("ScriptCore.GameUtils", "GameUtils_UnregisterCheats") => (Void, &[], "crate::commands::cheats::register(false);"),
            ("ScriptCore.UIManager", "UIManager_GetCASThumbnailImageImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("i32"), Scalar("u32"), Scalar("u32"), Scalar("i32"), Scalar("i32")], "crate::windows::image_services::cas_thumbnail(_arg0.0,_arg1,_arg2,_arg3,_arg4,_arg5!=0)"),
            ("ScriptCore.GameUtils", "GameUtils_FreezeLotLODs") => (Void, &[Scalar("i32")], "crate::saved_lot_detail::freeze(_arg0 as u8 != 0);"),
            ("ScriptCore.GameUtils", "GameUtils_SetDebugOption") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "crate::game_settings::set(unsafe { crate::wide_path(_arg0) },unsafe { crate::wide_path(_arg1) })"),
            ("ScriptCore.GameUtils", "GameUtils_SetScreenPostProcessOverride") => (Void, &[Scalar("i32")], "crate::game_settings::screen_override(_arg0);"),
            ("ScriptCore.UIManager", "UIManager_GetCustomMusicInfoImpl") => (Pointer, &[Scalar("u32")], "crate::windows::custom_music::info(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_DestroySceneWindowImpl") => (Void, &[], "crate::windows::services::destroy_scene();"),
            ("ScriptCore.GameUtils", "GameUtils_RemoveStartupScreen") => (Void, &[], "crate::windows::services::remove_startup();"),
            ("ScriptCore.GameUtils", "GameUtils_SwapLoadScreen") => (Void, &[Pointer], "crate::windows::services::swap_screen(_arg0);"),
            ("ScriptCore.GameUtils", "GameUtils_TransitionToQuitImpl") => (Void, &[], "crate::windows::services::quit();"),
            ("ScriptCore.UIManager", "UIManager_CaptureSceneAsImage") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Pointer], "crate::windows::image_services::capture([_arg0,_arg1,_arg2,_arg3,_arg4,_arg5],_arg6)"),
            ("ScriptCore.UIManager", "UIManager_SendBrowserCommandImpl") => (Scalar("i32"), &[Scalar("u32")], "crate::online::launcher::browser_command(_arg0)"),
            ("ScriptCore.UIManager", "UIManager_SetResolutionImpl") => (Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i32")], "crate::windows::services::set_resolution(_arg0,_arg1,_arg2,_arg3 != 0);"),
            ("ScriptCore.UIManager", "UIManager_SetUICallbacksImpl") => (Void, &[Pointer, Pointer, Pointer, Pointer, Pointer, Pointer, Pointer], "crate::windows::services::callbacks([_arg0,_arg1,_arg2,_arg3,_arg4,_arg5,_arg6]);"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_CheckDeleteObjectImpl") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::tool_edit::check_delete(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_DeleteBlueprintsOnLotImpl") => (Void, &[], "crate::saved_native_reader::tool_edit::delete_blueprints()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_FlushCommandQueues") => (Void, &[], "crate::user_tools::flush()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ForwardUserToolMouseEventImpl") => (Void, &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("u32"), Scalar("u32")], "crate::user_tools::input::mouse(_arg0, _arg1, _arg2, _arg3, _arg4)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ForwardUserToolTriggerEventImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::user_tools::input::trigger(_arg0, _arg1)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_IsBlueprintOnLotImpl") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::tool_edit::has_blueprint())"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_IsUserToolBusyImpl") => (Scalar("i8"), &[], "i8::from(crate::user_tools::input::busy())"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetBuildBuyGenericCallbackImpl") => (Void, &[Pointer], "crate::user_tools::events::register(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetCurrentUserToolImpl") => (Scalar("i8"), &[Scalar("i32"), AbiKind::Aggregate(16), AbiKind::Aggregate(16), AbiKind::Aggregate(16), AbiKind::WideString, Scalar("u32")], "i8::from(crate::user_tools::input::set(_arg0, [crate::resources::managed_key(_arg1.0), crate::resources::managed_key(_arg2.0), crate::resources::managed_key(_arg3.0)], unsafe { crate::native::read_string(_arg4, usize::MAX) }, _arg5))"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetUserToolModeImpl") => (Void, &[Scalar("u32")], "crate::user_tools::input::mode(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_TerrainPaintToolActiveImpl") => (Scalar("i8"), &[], "i8::from(crate::user_tools::input::paint_active())"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_TerrainSculptToolActiveImpl") => (Scalar("i8"), &[], "i8::from(crate::user_tools::input::sculpt_active())"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ToolInputGenericImpl") => (Void, &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("i32"), Scalar("i32")], "crate::user_tools::input::generic(_arg0, _arg1, _arg2, _arg3, _arg4)"),
            ("ScriptCore.World", "World_DesignModeSwap_ApplyToObjectImpl") => (Void, &[Scalar("u32")], "crate::design::swap::apply(_arg0);"),
            ("ScriptCore.World", "World_DesignModeSwap_ClearOldCompositorsImpl") => (Void, &[Scalar("u32")], "crate::design::swap::clear(_arg0);"),
            ("ScriptCore.World", "World_DesignModeSwap_CreateImpl") => (Scalar("u32"), &[], "crate::design::swap::create()"),
            ("ScriptCore.World", "World_DesignModeSwap_DisableSubmitOfUndoableImpl") => (Void, &[Scalar("u32"), Scalar("i8")], "crate::design::swap::disable(_arg0,_arg1!=0);"),
            ("ScriptCore.World", "World_DesignModeSwap_GetPatternKeyImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), Scalar("u32")], "NativeAggregate16(crate::design::swap::pattern_key(_arg0,_arg1))"),
            ("ScriptCore.World", "World_DesignModeSwap_IsMaterialBuiltImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::design::swap::built(_arg0))"),
            ("ScriptCore.World", "World_DesignModeSwap_ReleaseImpl") => (Void, &[Scalar("u32")], "crate::design::swap::release(_arg0);"),
            ("ScriptCore.World", "World_DesignModeSwap_SetFloodImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("i8")], "i8::from(crate::design::swap::flood(_arg0,_arg1!=0))"),
            ("ScriptCore.World", "World_DesignModeSwap_SetNewCompositorImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer], "i8::from(unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg2, |bytes| crate::design::swap::set_program(_arg0,_arg1,bytes,false)) })"),
            ("ScriptCore.World", "World_DesignModeSwap_SetNewPatternImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer], "i8::from(unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg2, |bytes| crate::design::swap::set_program(_arg0,_arg1,bytes,true)) })"),
            ("ScriptCore.World", "World_DesignModeSwap_SetSourceBuildBuyImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(12)], "i8::from(crate::design::swap::set_build_buy(_arg0,_arg1,_arg2.0))"),
            ("ScriptCore.World", "World_DesignModeSwap_SetSourceObjectImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u64")], "i8::from(crate::design::swap::set_object(_arg0,_arg1))"),
            ("ScriptCore.World", "World_DesignModeSwap_SetSubsortImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::design::swap::subsort(_arg0,_arg1);"),
            ("ScriptCore.World", "World_DesignModeSwap_StartMaterialBuildImpl") => (Scalar("i8"), &[Scalar("u32"), AbiKind::WideString], "i8::from(crate::design::swap::start(_arg0,unsafe { crate::native::read_string(_arg1,usize::MAX) }))"),
            ("ScriptCore.World", "World_ObjectDesigner_AreSharedCompositorsValidImpl") => (Scalar("i8"), &[], "i8::from(crate::design_presets::shared_compositor_valid())"),
            ("ScriptCore.World", "World_ObjectDesigner_BuildExportImagesImpl") => (Void, &[], "crate::design::build_exports();"),
            ("ScriptCore.World", "World_ObjectDesigner_ClearLargePatternThumbnailImpl") => (Void, &[], "crate::design::clear_large();"),
            ("ScriptCore.World", "World_ObjectDesigner_CreateLargePatternThumbnailImpl") => (Void, &[Scalar("u64"), Scalar("u64"), Pointer], "if let Some(recipe) = unsafe { crate::design::raw::managed_recipe(_arg2) } { crate::design::large(_arg0,_arg1,recipe); }"),
            ("ScriptCore.World", "World_ObjectDesigner_EndDesigningImpl") => (Void, &[Scalar("i8"), AbiKind::WideString], "crate::design::end(_arg0!=0,unsafe { crate::native::read_string(_arg1,usize::MAX) });"),
            ("ScriptCore.World", "World_ObjectDesigner_GetCompositorPreviewImageImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design::compositor_preview(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetCurrentObjectImpl") => (Scalar("u64"), &[], "crate::design::current()"),
            ("ScriptCore.World", "World_ObjectDesigner_GetCurrentPatternImpl") => (AbiKind::Aggregate(16), &[], "NativeAggregate16(crate::design::pattern())"),
            ("ScriptCore.World", "World_ObjectDesigner_GetCurrentPatternTypeImpl") => (Scalar("i32"), &[], "crate::design::pattern_type()"),
            ("ScriptCore.World", "World_ObjectDesigner_GetHairSwatchThumbnailImpl") => (Scalar("u32"), &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::design::hair(_arg0,[_arg1,_arg2,_arg3,_arg4])"),
            ("ScriptCore.World", "World_ObjectDesigner_GetOriginalObjectImpl") => (Scalar("u64"), &[], "crate::design::original()"),
            ("ScriptCore.World", "World_ObjectDesigner_GetPatternKeyImpl") => (AbiKind::Aggregate(16), &[Scalar("u32")], "NativeAggregate16(crate::design::pattern_key(_arg0))"),
            ("ScriptCore.World", "World_ObjectDesigner_GetPatternThumbnailImpl") => (Scalar("u32"), &[Scalar("u64"), Scalar("u64"), Pointer], "unsafe { crate::design::raw::managed_recipe(_arg2) }.map_or(0, |recipe| crate::design::thumbnail(_arg0,_arg1,recipe))"),
            ("ScriptCore.World", "World_ObjectDesigner_IsHairSwatchCompositorValidImpl") => (Scalar("i8"), &[], "i8::from(crate::design::hair_valid())"),
            ("ScriptCore.World", "World_ObjectDesigner_IsProcessingImpl") => (Scalar("i8"), &[], "i8::from(crate::design::processing())"),
            ("ScriptCore.World", "World_ObjectDesigner_SetBuildBuyProductImpl") => (Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16), AbiKind::Aggregate(16)], "i8::from(crate::design::set_product(_arg0,_arg1.0,_arg2.0))"),
            ("ScriptCore.World", "World_ObjectDesigner_SetCASPartImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "i8::from(crate::design::set_part(_arg0.0))"),
            ("ScriptCore.World", "World_ObjectDesigner_SetHairSwatchCompositorImpl") => (Void, &[Pointer], "if let Some(recipe) = unsafe { crate::design::raw::managed_recipe(_arg0) } { crate::design::set_hair(recipe); }"),
            ("ScriptCore.World", "World_ObjectDesigner_SetNewCompositorImpl") => (Void, &[Scalar("u32"), Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1, |bytes| crate::design::set_program(_arg0,bytes,false)) };"),
            ("ScriptCore.World", "World_ObjectDesigner_SetNewPatternImpl") => (Void, &[Scalar("u32"), Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1, |bytes| crate::design::set_program(_arg0,bytes,true)) };"),
            ("ScriptCore.World", "World_ObjectDesigner_SetObjectImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::design::set_object(_arg0))"),
            ("ScriptCore.World", "World_ObjectDesigner_SetPatternImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16), AbiKind::Aggregate(16)], "i8::from(crate::design::set_product(2,_arg0.0,_arg1.0))"),
            ("ScriptCore.World", "World_ObjectDesigner_SetThumbnailCompositorImpl") => (Void, &[Scalar("u64"), Pointer, Pointer], "unsafe { crate::design::raw::managed_thumbnails(_arg0,_arg1,_arg2) };"),
            ("ScriptCore.World", "World_ObjectDesigner_UpdateTextureImpl") => (Void, &[Scalar("u32")], "crate::design::update_texture(_arg0);"),
            ("ScriptCore.VisualEffect", "Swarm_SetTargetObjectAndSlotOrBone") => (Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(12), Scalar("i32")], "crate::saved_native_reader::swarm::target::set(_arg0, _arg1, _arg2, crate::native::read_vector3(_arg3.0), _arg4 as u8 != 0)"),
            ("ScriptCore.World", "World_ObjectPlayVideo") => (Scalar("u32"), &[Scalar("u64"), AbiKind::WideString, Scalar("i8"), Scalar("u32")], "crate::saved_native_reader::scene_media::play_named(_arg0, unsafe { crate::native::effect_name(_arg1) }, _arg2 != 0, _arg3)"),
            ("ScriptCore.World", "World_ObjectPlayVideoFromKey") => (Scalar("u32"), &[Scalar("u64"), AbiKind::Aggregate(16), Scalar("i8")], "crate::saved_native_reader::scene_media::play(_arg0, crate::resources::managed_key(_arg1.0), _arg2 != 0)"),
            ("ScriptCore.World", "World_ObjectStopVideo") => (Void, &[Scalar("u64")], "crate::saved_native_reader::scene_media::stop(_arg0)"),
            ("ScriptCore.World", "World_BurninateWindowImpl") => (Void, &[Scalar("u64")], "crate::saved_native_reader::scene_media::burn(_arg0)"),
            ("ScriptCore.World", "World_ObjectPreloadMaterial") => (Void, &[Scalar("u64"), AbiKind::WideString], "crate::saved_native_reader::scene_media::preload(_arg0, unsafe { crate::native::appearance_name(_arg1) })"),
            ("ScriptCore.World", "World_ObjectSetPainting") => (Void, &[Scalar("u64"), AbiKind::Aggregate(16), Scalar("u32")], "crate::saved_native_reader::scene_media::paint(_arg0, crate::resources::managed_key(_arg1.0), _arg2)"),
            ("ScriptCore.World", "World_ObjectSetSculptureType") => (Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::scene_media::sculpture(_arg0, _arg1)"),
            ("ScriptCore.World", "World_SetIsPaintingTextureInUse") => (Void, &[AbiKind::Aggregate(16), Scalar("i8"), Scalar("i8")], "crate::saved_native_reader::scene_media::retain_painting(crate::resources::managed_key(_arg0.0), _arg1 != 0, _arg2 != 0)"),
            ("ScriptCore.World", "World_RebuildLotCompositorsImpl") => (Void, &[Scalar("u64")], "crate::saved_native_reader::scene_media::rebuild(_arg0)"),
            ("ScriptCore.World", "World_ObjectDetachAutoDestroyEffects") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::scene_media::detach(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_FindGoodLocationAtCustomDepth") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32"), Scalar("i32"), Scalar("u32"), Scalar("u32"), Scalar("i32"), Scalar("i32"), Pointer, Pointer, Scalar("f32"), Scalar("f32"), Pointer, Pointer, Scalar("i8"), Scalar("i32"), Scalar("f32")], "unsafe { crate::saved_native_reader::placement::find_at_depth(_arg0, crate::native::read_vector3(_arg1.0), _arg2, _arg3, _arg4, _arg5, _arg6, _arg7, _arg8, _arg9, crate::saved_native_reader::placement::PlacementCall::Mono([_arg10, _arg11]), _arg12, _arg13, _arg14 != 0, _arg15, _arg16) }"),
            ("ScriptCore.CASUtils", "CASUtils_CASCameraModeImpl") => (Void, &[Scalar("i8")], "crate::saved_native_reader::camera::cas::mode(_arg0 != 0);"),
            ("ScriptCore.CASUtils", "CASUtils_SetCameraOffsetImpl") => (Void, &[Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::camera::cas::offset([_arg0, _arg1, _arg2]);"),
            ("ScriptCore.CASUtils", "CASUtils_SetCameraPoseImpl") => (Scalar("f32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("u32")], "crate::saved_native_reader::camera::cas::pose([_arg0, _arg1], _arg2, _arg3, _arg4)"),
            ("ScriptCore.World", "World_LotClusterTreesImpl") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::lot_state::trees::cluster(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_CreateHouseboatLotImpl") => (Scalar("u64"), &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::lot_state::lifecycle::create(_arg0, _arg1, _arg2, _arg3)"),
            ("ScriptCore.World", "World_DeleteHouseboatLotImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::lot_state::lifecycle::remove(_arg0, true))"),
            ("ScriptCore.World", "World_EnableBuyDebugModeImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::lot_state::modes::buy_debug(_arg0)"),
            ("ScriptCore.World", "World_EnableInGameAdsImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::lot_state::modes::ads(_arg0)"),
            ("ScriptCore.World", "World_SetTestingCheatsEnabledImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::lot_state::modes::testing(_arg0)"),
            ("ScriptCore.World", "World_RestrictBuildBuyInBuildingsImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::lot_state::modes::restrict(_arg0)"),
            ("ScriptCore.World", "World_ExportInfoImpl") => (Void, &[], "crate::saved_native_reader::lot_state::modes::export_info()"),
            ("ScriptCore.World", "World_GetLotWorth") => (Scalar("i32"), &[Scalar("u64")], "crate::saved_native_reader::lot_state::worth::get(_arg0, true)"),
            ("ScriptCore.World", "World_GetUnfurnishedLotWorth") => (Scalar("i32"), &[Scalar("u64")], "crate::saved_native_reader::lot_state::worth::get(_arg0, false)"),
            ("ScriptCore.World", "World_StaysAfterEvictImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::lot_state::worth::stays(_arg0))"),
            ("ScriptCore.World", "World_IsLiveDraggingEnabledImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::lot_state::worth::live_drag(_arg0))"),
            ("ScriptCore.World", "World_BulldozeLotImpl") => (Void, &[Scalar("u64"), Scalar("i8"), Scalar("i8")], "crate::saved_native_reader::rooms::demolition::bulldoze(_arg0, _arg1 != 0, _arg2 != 0)"),
            ("ScriptCore.World", "World_LotIsEmptyImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::rooms::demolition::empty(_arg0))"),
            ("ScriptCore.World", "World_DoorLockStateChangedImpl") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::rooms::changes::door_lock(_arg0, _arg1 as u8 != 0)"),
            ("ScriptCore.World", "World_LotSetForceDoorVisibilityCheckImpl") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::rooms::changes::force_doors(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_SetFloorCutoutStateForObjectImpl") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::rooms::changes::floor(_arg0, _arg1 as u8 != 0)"),
            ("ScriptCore.World", "World_SetIsSimInPool") => (Void, &[Scalar("u64"), Scalar("i8"), Scalar("f32")], "crate::sim_models::set_in_pool(_arg0, _arg1 != 0, _arg2)"),
            ("ScriptCore.World", "World_SetWallCutoutStateForObjectImpl") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::rooms::changes::wall(_arg0, _arg1 as u8 != 0)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_AuthenticateDisc") => (Scalar("i32"), &[], "crate::device_config::media::installed_media()"),
            ("ScriptCore.Simulator", "Simulator_DidSecuritySystemFailImpl") => (Scalar("i32"), &[], "crate::device_config::media::failed()"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_GetLastVideoKey") => (AbiKind::Aggregate(16), &[], "NativeAggregate16(crate::recording::key())"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_Pause") => (Void, &[], "crate::recording::pause()"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_Start") => (Void, &[], "crate::recording::start()"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_Stop") => (Void, &[], "crate::recording::stop()"),
            ("ScriptCore.World", "World_FindPointsOnRoofs") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer], "unsafe { crate::saved_native_reader::roofs::points::random(_arg0, _arg1, _arg2) }"),
            ("ScriptCore.World", "World_FindPointsOnRoofsAbove") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer], "unsafe { crate::saved_native_reader::roofs::points::above(_arg0, _arg1, _arg2) }"),
            ("ScriptCore.World", "World_GetPagodaRoofCurveChoiceImpl") => (Scalar("u32"), &[], "crate::saved_native_reader::roofs::edit::curve()"),
            ("ScriptCore.World", "World_GetRoofSlopeAngleImpl") => (Scalar("u32"), &[], "crate::saved_native_reader::roofs::edit::angle()"),
            ("ScriptCore.World", "World_LotGetAutoRoofStyleImpl") => (AbiKind::Aggregate(16), &[Scalar("u64")], "NativeAggregate16(crate::saved_native_reader::roofs::edit::style(_arg0, false))"),
            ("ScriptCore.World", "World_LotGetDefaultAutoRoofStyleImpl") => (AbiKind::Aggregate(16), &[Scalar("u64")], "NativeAggregate16(crate::saved_native_reader::roofs::edit::style(_arg0, true))"),
            ("ScriptCore.World", "World_LotRemoveAllRoofsImpl") => (Void, &[Scalar("u64")], "crate::saved_native_reader::roofs::edit::remove_all(_arg0)"),
            ("ScriptCore.World", "World_LotSetAutoRoofStyleImpl") => (Void, &[Scalar("u64"), AbiKind::Aggregate(16)], "crate::saved_native_reader::roofs::edit::set_style(_arg0, _arg1.0)"),
            ("ScriptCore.World", "World_SetPagodaRoofCurveChoiceImpl") => (Void, &[Scalar("u32")], "crate::saved_native_reader::roofs::edit::set_curve(_arg0)"),
            ("ScriptCore.World", "World_SetRoofSlopeAngleImpl") => (Void, &[Scalar("u32")], "crate::saved_native_reader::roofs::edit::set_angle(_arg0)"),
            ("ScriptCore.TaskControl", "TaskControl_CanSaveYieldingCall") => (Scalar("i32"), &[Scalar("u32")], "i32::from(crate::tasks::yielding::can_save(_arg0))"),
            ("ScriptCore.TaskControl", "TaskControl_LoadNativeYieldObject") => (Scalar("u32"), &[Scalar("u32"), Scalar("i32")], "crate::tasks::yielding::load(_arg0, _arg1)"),
            ("ScriptCore.TaskControl", "TaskControl_ReleaseYieldingCall") => (Void, &[Scalar("u32")], "crate::tasks::yielding::release(_arg0)"),
            ("ScriptCore.TaskControl", "TaskControl_SaveNativeYieldObject") => (Scalar("i32"), &[Scalar("u32"), Scalar("u32")], "crate::tasks::yielding::save(_arg0, _arg1)"),
            ("ScriptCore.TaskControl", "TaskControl_GetTaskContext") => (Scalar("i32"), &[Scalar("u64"), Scalar("i32"), Pointer], "crate::tasks::control::get(_arg0, _arg1, _arg2)"),
            ("ScriptCore.TaskControl", "TaskControl_SetTaskContext") => (Scalar("i32"), &[Scalar("u64"), Pointer], "crate::tasks::control::set(_arg0, _arg1)"),
            ("ScriptCore.TaskControl", "TaskControl_GetFieldValue") => (Pointer, &[Scalar("u64"), Pointer], "crate::tasks::control::get_value(_arg0, _arg1)"),
            ("ScriptCore.TaskControl", "TaskControl_SetFieldValue") => (Void, &[Scalar("u64"), Pointer, Pointer], "crate::tasks::control::set_value(_arg0, _arg1, _arg2)"),
            ("ScriptCore.TaskControl", "TaskControl_SetFieldReference") => (Void, &[Scalar("u64"), Pointer, Pointer], "crate::tasks::control::link(_arg0, _arg1, _arg2)"),
            ("ScriptCore.TaskControl", "TaskControl_ResolveFieldReference") => (Scalar("i32"), &[Scalar("u64"), Pointer], "crate::tasks::control::resolve(_arg0, _arg1)"),
            ("ScriptCore.TaskControl", "TaskControl_GetMethodChecksum") => (Scalar("i32"), &[Pointer, Pointer], "crate::tasks::control::checksum(_arg0, _arg1)"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_SaveGame_Impl") => (Scalar("u32"), &[Scalar("u32"), Scalar("i32"), Scalar("i32")], "crate::save_handles::save_game(_arg0, _arg1 != 0, _arg2 != 0)"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_SaveWorld") => (Void, &[Pointer], "unsafe { crate::save_handles::save_world(_arg0) }"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderShareOutfitImpl") => (Scalar("i8"), &[Scalar("u32"), AbiKind::WideString, AbiKind::WideString, Scalar("u64")], "i8::from(crate::sim_builder::user_outfits::share(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) }, unsafe { crate::native::read_string(_arg2, usize::MAX) }, _arg3))"),
            ("ScriptCore.World", "World_ObjectDesigner_ShareDesignPresetImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("u32"), Scalar("u32")], "crate::download_content::publish::design::share(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::read_string(_arg1, usize::MAX) }, unsafe { crate::native::read_string(_arg2, usize::MAX) }, _arg3, _arg4)"),
            ("ScriptCore.World", "World_CaptureMeshForSculpture") => (Void, &[Scalar("u64"), Pointer], "crate::sculpture::capture(_arg0, _arg1)"),
            ("ScriptCore.World", "World_DeleteSculptureMesh") => (Void, &[AbiKind::Aggregate(16)], "crate::sculpture::delete(crate::resources::managed_key(_arg0.0))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GeneratePhotoBoothPicture") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Pointer], "{ crate::thumbnail_manager::pictures::Picture::Booth.generate(_arg0, _arg1, _arg2, _arg3); }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GeneratePromPicture") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Pointer], "{ crate::thumbnail_manager::pictures::Picture::Prom.generate(_arg0, _arg1, _arg2, _arg3); }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateSculpture") => (Scalar("i8"), &[AbiKind::Aggregate(16), Pointer], "crate::thumbnail_manager::pictures::sculpture(_arg0.0, _arg1)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateSelfPhotoPicture") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Pointer], "{ crate::thumbnail_manager::pictures::Picture::SelfPhoto.generate(_arg0, _arg1, _arg2, _arg3); }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateServoBotArenaPicture") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer], "crate::thumbnail_manager::pictures::Picture::Arena.generate(_arg0, 0, _arg1, _arg2)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateThumbnailForSimsUsingObject") => (Void, &[Scalar("u64"), Scalar("u32"), Pointer], "{ crate::thumbnail_manager::pictures::Picture::Object.generate(_arg0, 0, _arg1, _arg2); }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_StitchPhotoboothPictures") => (Void, &[AbiKind::Aggregate(16), AbiKind::Aggregate(16), AbiKind::Aggregate(16), AbiKind::Aggregate(16), Scalar("u32"), Pointer], "crate::thumbnail_manager::pictures::stitch([_arg0.0, _arg1.0, _arg2.0, _arg3.0], _arg4, _arg5)"),
            ("ScriptCore.UIManager", "UIManager_ToggleDebugLayoutNamesVisibleImpl") => (Void, &[], "crate::windows::debug_layout::toggle();"),
            ("ScriptCore.UIManager", "UIManager_FrameDrawableGenericImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::windows::frame_border::access(_arg0, _arg1, _arg2, _arg3)"),
            ("ScriptCore.CASUtils", "CASUtils_BuildSimForTCCImpl") => (Void, &[Scalar("u32")], "crate::resources::tcc::build(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_GenerateLowResTexturesFromTCCImpl") => (Void, &[Pointer], "crate::resources::tcc::generate(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderResetAnimationImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::sim_builder::animation::reset(_arg0))"),
            ("ScriptCore.World", "World_PickFloorAtWindowPoint") => (Scalar("i8"), &[Scalar("i32"), Scalar("i32"), Pointer], "unsafe { crate::saved_native_reader::rooms::build::picking::pick(_arg0, _arg1, &[_arg2]) }"),
            ("ScriptCore.World", "World_PickWallAtWindowPoint") => (Scalar("i8"), &[Scalar("i32"), Scalar("i32"), Pointer, Pointer, Pointer], "unsafe { crate::saved_native_reader::rooms::build::picking::pick(_arg0, _arg1, &[_arg2, _arg3, _arg4]) }"),
            ("ScriptCore.World", "World_GetPercentageOfWallsCoveredImpl") => (Scalar("f32"), &[Scalar("u64"), Scalar("i32"), Scalar("i32")], "crate::saved_native_reader::rooms::build::coverage::ratio(_arg0, _arg1, _arg2)"),
            ("ScriptCore.World", "World_FindPlacesOnShoreline") => (Scalar("i8"), &[Scalar("u64"), Pointer, Scalar("u32"), Scalar("i8"), Pointer, Pointer], "unsafe { crate::saved_native_reader::shore_places::arrays(_arg0, _arg1, _arg2, Some(_arg3 != 0), _arg4, _arg5) }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateHouseholdThumbnail") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Pointer], "crate::thumbnail_manager::snapshots::household(_arg0,_arg1,_arg2,_arg3)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateLotThumbnails") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Pointer], "crate::thumbnail_manager::snapshots::lots(_arg0,_arg1,_arg2,None,_arg3)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateLotThumbnailsForGroup") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32"), Pointer], "crate::thumbnail_manager::snapshots::lots(_arg0,_arg1,_arg2,Some(_arg3),_arg4)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_UpdateDirtyLotThumbnails") => (Void, &[Pointer], "crate::thumbnail_manager::snapshots::dirty(_arg0)"),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectColor") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)], "crate::saved_native_reader::swarm::parameters::color(_arg0, crate::native::read_vector3(_arg1.0))"),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectLifeScale") => (Scalar("i8"), &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::swarm::parameters::life(_arg0, _arg1)"),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectModelOverride") => (Scalar("i8"), &[Scalar("u64"), Scalar("i32"), Scalar("i32")], "crate::saved_native_reader::swarm::parameters::model(_arg0, _arg1, _arg2)"),
            ("ScriptCore.VisualEffect", "Swarm_SetFloatParams") => (Scalar("i8"), &[Scalar("u64"), Scalar("i32"), Pointer], "crate::saved_native_reader::swarm::parameters::floats(_arg0, _arg1, unsafe { crate::native::float_array(_arg2) })"),
            ("ScriptCore.VisualEffect", "Swarm_SetIntParams") => (Scalar("i8"), &[Scalar("u64"), Scalar("i32"), Pointer], "crate::saved_native_reader::swarm::parameters::integers(_arg0, _arg1, unsafe { crate::native::route_rooms(_arg2) })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_FeaturedItemGenericImpl") => (Pointer, &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Pointer, Pointer, Pointer, Pointer, Pointer, Pointer], "unsafe { crate::online::storefront::generic(_arg0, _arg1, _arg2, [_arg3, _arg4, _arg5, _arg6, _arg8]) }"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFeaturedCASItemsListFilteredImpl") => (Pointer, &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i32")], "crate::online::storefront::list(crate::storefront::List::Cas { part: _arg0, outfits: _arg1, age_gender: _arg2, limit: _arg3, hat: _arg4 as u8 != 0 })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFeaturedItemsListFilteredImpl") => (Pointer, &[Scalar("u32"), Scalar("u32"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::online::storefront::list(crate::storefront::List::Filtered { include: crate::storefront::Categories { buy: _arg0, build: _arg1, functions: [_arg2, _arg3], room_types: _arg4, rooms: _arg6 }, excluded_types: _arg5, excluded_rooms: _arg7 })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFeaturedItemsListImpl") => (Pointer, &[Scalar("u32")], "crate::online::storefront::list(crate::storefront::List::Product(_arg0))"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFeaturedMainMenuItemsListImpl") => (Pointer, &[], "crate::online::storefront::list(crate::storefront::List::MainMenu)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetSimPointBalanceImpl") => (Scalar("u32"), &[], "crate::online::storefront::balance()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetTNSFeatureItemImpl") => (Pointer, &[], "crate::online::storefront::list(crate::storefront::List::Single)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetTNSListFeatureItemsImpl") => (Pointer, &[], "crate::online::storefront::list(crate::storefront::List::Multiple)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_IncViewCountStoreFeaturedItemImpl") => (Void, &[Scalar("u64")], "crate::online::storefront::viewed(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_MainMenuFeaturedSetUpdateImpl") => (Void, &[Scalar("u64")], "crate::online::storefront::request(_arg0, crate::online::storefront::Request::MainMenuUpdate)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SaveViewCountStoreFeaturedItemImpl") => (Void, &[], "crate::online::storefront::save_views()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ShouldShowFeaturedItemTNSImpl") => (Scalar("i8"), &[], "crate::online::storefront::should_show()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ShouldShowSingleFeaturedItemTNSFirstImpl") => (Scalar("i8"), &[], "crate::online::storefront::single_first()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_TryBuyingStoreFeaturedItemImpl") => (Void, &[Scalar("u64")], "crate::online::storefront::request(_arg0, crate::online::storefront::Request::Purchase)"),
            ("ScriptCore.UIManager", "UIManager_GetWorldMetadataImpl") => (Pointer, &[AbiKind::WideString, Pointer, Pointer, Pointer, Pointer, Pointer], "unsafe { crate::windows::world_metadata::details(crate::wide_path(_arg0).as_deref().unwrap_or_default(), _arg1.cast(), _arg2.cast(), _arg3.cast(), _arg4.cast(), _arg5.cast()) }"),
            ("ScriptCore.UIManager", "UIManager_GetWorldNameMetadataImpl") => (Pointer, &[AbiKind::WideString], "crate::windows::world_metadata::name(unsafe { crate::wide_path(_arg0) }.as_deref().unwrap_or_default())"),
            ("ScriptCore.UIManager", "UIManager_PickPixelImpl") => (Pointer, &[AbiKind::Aggregate(16), Scalar("f32"), Scalar("f32")], "crate::windows::image_services::pick(_arg0.0, _arg1, _arg2)"),
            ("ScriptCore.UIManager", "UIManager_GetColorPickerSwatchesImpl") => (Pointer, &[Scalar("u64")], "crate::windows::image_services::swatches(_arg0)"),
            ("ScriptCore.UIManager", "UIManager_FreezeMouseImpl") => (Void, &[Scalar("i32")], "crate::windows::freeze_mouse(_arg0 != 0);"),
            ("ScriptCore.UIManager", "UIManager_WinAttachToCycleImpl") => (Void, &[Scalar("u32"), Scalar("f32")], "crate::windows::cycling::set(_arg0, Some(_arg1));"),
            ("ScriptCore.UIManager", "UIManager_WinDetachFromCycleImpl") => (Void, &[Scalar("u32")], "crate::windows::cycling::set(_arg0, None);"),
            ("ScriptCore.UIManager", "UIManager_AttachCameraFlashWinProcImpl") => (Void, &[Scalar("u32")], "crate::windows::cycling::attach_flash(_arg0);"),
            ("ScriptCore.UIManager", "UIManager_GridGetCellTextValueImpl") => (Pointer, &[Scalar("u32"), Scalar("i32"), Scalar("i32")], "crate::windows::grid::cell_text::get(_arg0, _arg1, _arg2)"),
            ("ScriptCore.UIManager", "UIManager_GridSetCellTextValueImpl") => (Void, &[Scalar("u32"), Scalar("i32"), Scalar("i32"), AbiKind::WideString], "crate::windows::grid::cell_text::set(_arg0, _arg1, _arg2, unsafe { crate::native::read_string(_arg3, usize::MAX) });"),
            ("ScriptCore.UIManager", "UIManager_ButtonAutoSizeImpl") => (Void, &[Scalar("u32")], "crate::windows::button_size::auto_size(_arg0);"),
            ("ScriptCore.World", "World_ChimneyCapObjectFromFireplaceObjectImpl") => (Scalar("u64"), &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::rooms::owners::chimney_cap(_arg0,_arg1)"),
            ("ScriptCore.World", "World_FireplaceObjectFromChimneyObjectImpl") => (Scalar("u64"), &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::rooms::owners::fireplace(_arg0,_arg1)"),
            ("ScriptCore.World", "World_GetPoolObjectIdForPoolBelowPositionImpl") => (Scalar("u64"), &[AbiKind::Aggregate(12)], "crate::saved_native_reader::rooms::owners::pool_below(crate::native::read_vector3(_arg0.0))"),
            ("ScriptCore.World", "World_GetPoolRoomsImpl") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::rooms::owners::pool_rooms(_arg0, false)"),
            ("ScriptCore.World", "World_StairsGetFloorCoverExtents") => (Void, &[AbiKind::Aggregate(8), Pointer, Pointer], "unsafe { crate::saved_native_reader::rooms::owners::cover(u64::from_le_bytes(_arg0.0), _arg1, _arg2) }"),
            ("ScriptCore.World", "World_StairsGetProductInformation") => (Void, &[AbiKind::Aggregate(12), Pointer, Pointer], "unsafe { crate::saved_native_reader::rooms::owners::product(crate::native::read_vector3(_arg0.0), _arg1, _arg2) }"),
            ("ScriptCore.World", "World_AreHolidayHouseLightsEnabledImpl") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::world_weather::holiday_enabled(_arg0)"),
            ("ScriptCore.World", "World_LotSetHolidayHouseLightsImpl") => (Void, &[Scalar("u64"), Scalar("i32"), Scalar("i32"), Scalar("u16"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::world_weather::holiday_lights(_arg0, _arg1 as u8, _arg2 as u8, _arg3, [_arg4, _arg5, _arg6])"),
            ("ScriptCore.World", "World_LotSetHighlightColorImpl") => (Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::world_weather::highlight_color(_arg0, [_arg1, _arg2, _arg3])"),
            ("ScriptCore.World", "World_LotSetVisibilityImpl") => (Void, &[Scalar("u64"), Scalar("i8"), Scalar("i8")], "crate::saved_native_reader::world_weather::visibility(_arg0, _arg1 != 0, _arg2 != 0)"),
            ("ScriptCore.World", "World_LotUpdateVisibilityImpl") => (Void, &[Scalar("u64")], "crate::saved_native_reader::world_weather::refresh_visibility(_arg0)"),
            ("ScriptCore.World", "World_LotSnowUpdate") => (Void, &[Scalar("u64")], "crate::saved_native_reader::world_weather::snow_update(_arg0)"),
            ("ScriptCore.World", "World_ObjectSetFogAreaEffect") => (Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::world_weather::area_fog(_arg0, [_arg1, _arg2], [_arg3, _arg4], [_arg5, _arg6])"),
            ("ScriptCore.World", "World_FogOfExplorationSetFadeTime") => (Void, &[Scalar("f32")], "crate::saved_native_reader::world_weather::fog_fade(_arg0)"),
            ("ScriptCore.World", "World_RegenImposter") => (Void, &[Scalar("u64")], "crate::saved_native_reader::world_weather::regenerate(_arg0)"),
            ("ScriptCore.World", "World_SetImposterMode") => (Void, &[Scalar("i8")], "crate::saved_native_reader::world_weather::imposter(_arg0 != 0)"),
            ("ScriptCore.World", "World_SetLightingValuesImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::world_weather::lighting(_arg0)"),
            ("ScriptCore.World", "World_SetMapViewActiveLotMode") => (Void, &[Scalar("i32")], "crate::saved_native_reader::world_weather::map_detail(_arg0 as u8 != 0)"),
            ("ScriptCore.World", "World_SetObjectHighlightImpl") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::world_weather::highlight(_arg0, _arg1 as u8 != 0)"),
            ("ScriptCore.World", "World_SetRoomStrobeDelay") => (Void, &[Scalar("u64"), Scalar("i32"), Scalar("f32")], "crate::saved_native_reader::world_weather::strobe(_arg0,_arg1,_arg2)"),
            ("ScriptCore.World", "World_SetVisualOverrideImpl") => (Void, &[Scalar("u32")], "crate::saved_native_reader::world_weather::visual_override(_arg0)"),
            ("ScriptCore.World", "World_DecayLeavesImpl") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::rooms::features::leaves::decay(_arg0,_arg1)"),
            ("ScriptCore.World", "World_DropLeavesFromTreesImpl") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::rooms::features::leaves::drop_from_trees(_arg0,_arg1)"),
            ("ScriptCore.World", "World_GetWorldNameKey") => (Pointer, &[], "crate::world_load::metadata::name_key()"),
            ("ScriptCore.World", "World_LoadTickImpl") => (Void, &[], "crate::world_load::metadata::load_tick()"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSaveUserOutfitImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), Scalar("u64")], "NativeAggregate16(crate::sim_builder::user_outfits::save(_arg0, _arg1))"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitFreeUserOutfitImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "i8::from(crate::sim_builder::user_outfits::free(_arg0.0))"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitDumpImpl") => (Void, &[Scalar("u32")], "crate::resources::outfit::dump(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_ResetTextureImpl") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::component_queries::texture::reset(_arg0, _arg1 != 0);"),
            ("ScriptCore.World", "World_CaptureSceneForMemoryOrPicture") => (Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i8"), Pointer], "crate::scene_picture::request([_arg0, _arg1, _arg2, _arg3, _arg4, _arg5], _arg6 != 0, _arg7)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_SetSettings") => (Void, &[Pointer], "unsafe { crate::recording::set_settings(_arg0) }"),
            ("ScriptCore.AutomationUtils", "Automation_TakeSnapShot") => (Void, &[AbiKind::WideString], "crate::recording::automation_snapshot(unsafe { crate::native::wide_path(_arg0) })"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_GetLastPath") => (Pointer, &[], "crate::recording::path(false)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_GetLastSnapshotPath") => (Pointer, &[], "crate::recording::path(true)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_SetFileName") => (Void, &[AbiKind::WideString], "crate::recording::set_name(unsafe { crate::native::wide_path(_arg0) }, false)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_SetSnapshotFileName") => (Void, &[AbiKind::WideString], "crate::recording::set_name(unsafe { crate::native::wide_path(_arg0) }, true)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_TakeSnapshot") => (Void, &[], "crate::recording::snapshot(false)"),
            ("ScriptCore.VideoRecorder", "VideoRecorder_TakeSnapshotWithUI") => (Void, &[], "crate::recording::snapshot(true)"),
            ("ScriptCore.AutomationUtils", "Automation_EnableNetworkListening") => (Scalar("i8"), &[], "crate::automation::enable()"),
            ("ScriptCore.AutomationUtils", "Automation_GetNextScript") => (Pointer, &[], "crate::automation::next_script()"),
            ("ScriptCore.AutomationUtils", "Automation_SetFailureExitCode") => (Void, &[Scalar("i32")], "crate::automation::failure(_arg0)"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_CreateNativeWriter") => (Scalar("u32"), &[], "crate::native_writer::create()"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_DestroyNativeWriter") => (Void, &[Scalar("u32")], "crate::native_writer::destroy(_arg0)"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_SaveNativeObject") => (Scalar("i32"), &[Scalar("u32"), Scalar("u32")], "crate::native_writer::save_object(_arg0, _arg1)"),
            ("ScriptCore.GameUtils", "GameUtils_HasSaveFileImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "crate::save_metadata_update::has_world(unsafe { crate::wide_path(_arg0) }, unsafe { crate::wide_path(_arg1) })"),
            ("ScriptCore.UIManager", "UIManager_SetSaveGameMetadataImpl") => (Void, &[AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("u64"), Scalar("u64"), Scalar("i32")], "crate::save_metadata_update::set([_arg0,_arg1,_arg2,_arg3].map(|p| unsafe { crate::wide_path(p) }), _arg4, _arg5, _arg6 != 0);"),
            ("ScriptCore.World", "World_GetObjectScreenCoverageData") => (Pointer, &[], "crate::scene_picture::coverage()"),
            ("ScriptCore.World", "World_EnableObjectScreenCoverage") => (Void, &[Scalar("u32")], "crate::scene_picture::enable(_arg0 != 0)"),
            ("ScriptCore.World", "World_ForceVisibilityForPicture") => (Void, &[Scalar("i8")], "crate::scene_picture::force(_arg0 != 0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_CloneObject") => (Scalar("u64"), &[Scalar("u64")], "crate::thumbnail_manager::preparation::clone_object(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SetSceneObject") => (Scalar("u64"), &[Scalar("u64")], "crate::thumbnail_manager::preparation::set_object(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_LookupBBPreviewBound") => (Pointer, &[Scalar("u64")], "crate::thumbnail_manager::preview::bound(_arg0)"),
            ("ScriptCore.World", "World_LoadHeightMapRelatedDataImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::rooms::build::height_data(true, _arg0 as u8 != 0)"),
            ("ScriptCore.World", "World_LotGetEntraceTargetPointImpl") => (AbiKind::Aggregate(12), &[Scalar("u64")], "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::rooms::entrance::point(_arg0)))"),
            ("ScriptCore.World", "World_LotIsEntranceFromTargetPointImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::rooms::entrance::uses_point(_arg0))"),
            ("ScriptCore.World", "World_LotSetEntranceByTargetPointImpl") => (Void, &[Scalar("u64"), Scalar("i8"), AbiKind::Aggregate(12)], "crate::saved_native_reader::rooms::entrance::set_point(_arg0, _arg1 != 0, crate::native::read_vector3(_arg2.0))"),
            ("ScriptCore.World", "World_SetLotFrontDoorImpl") => (Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Scalar("u32")], "i8::from(crate::saved_native_reader::rooms::entrance::set_front_door(_arg0, _arg1, _arg2))"),
            ("ScriptCore.World", "World_UnloadHeightMapRelatedDataImpl") => (Void, &[Scalar("i32")], "crate::saved_native_reader::rooms::build::height_data(false, _arg0 as u8 != 0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetCollectionListImpl") => (Pointer, &[], "crate::download_content::collections::list()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetCollectionPresetListImpl") => (Pointer, &[Scalar("u64")], "crate::download_content::collections::presets(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_CreateNewCollectionImpl") => (Scalar("u64"), &[AbiKind::WideString, Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::download_content::collections::create(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1, oh_dbpf::Tgi { instance: _arg2, group: _arg3, type_id: _arg4 })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ModifyCollectionInfoImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::WideString, Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "i8::from(crate::download_content::collections::modify(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) }, _arg2, oh_dbpf::Tgi { instance: _arg3, group: _arg4, type_id: _arg5 }))"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_DeleteCollectionImpl") => (Void, &[Scalar("u64")], "crate::download_content::collections::delete(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_UpdateItemInCollectionImpl") => (Void, &[Scalar("i32"), Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::download_content::collections::update(_arg0 != 0, _arg1, oh_dbpf::Tgi { instance: _arg2, group: _arg3, type_id: _arg4 }, _arg5)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetCollectionOrderImpl") => (Void, &[Pointer], "crate::download_content::collections::order(unsafe { crate::native::object_ids(_arg0) }.flatten())"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetItemOrderInCollectionImpl") => (Void, &[Scalar("u64"), Pointer, Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1, |keys| crate::download_content::collections::item_order(_arg0, keys, crate::native::route_slot_hashes(_arg2))) }"),
            ("ScriptCore.World", "World_ObjectDesigner_AddColorInfoPresetImpl") => (Void, &[AbiKind::Aggregate(16), Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1, |bytes| { crate::resources::user_presets::put_color(crate::resources::managed_key(_arg0.0), bytes.to_vec()); }) };"),
            ("ScriptCore.World", "World_ObjectDesigner_AddDesignPresetImpl") => (Scalar("u32"), &[AbiKind::WideString, Scalar("u32")], "crate::design_presets::add(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1)"),
            ("ScriptCore.World", "World_ObjectDesigner_ClearObjectDesignPresetImpl") => (Void, &[Scalar("u64")], "crate::design::set_object_preset(_arg0, None);"),
            ("ScriptCore.World", "World_ObjectDesigner_CreateDesignPresetThumbnailImpl") => (Void, &[Scalar("u32"), Pointer, Pointer], "crate::design_presets::create_thumbnail(_arg0, unsafe { [_arg1, _arg2].map(|p| crate::save_stream_bridge::buffers::with_bytes(p, crate::design_presets::channel)) });"),
            ("ScriptCore.World", "World_ObjectDesigner_GetBuildBuyDesignPresetImpl") => (Pointer, &[Scalar("u32"), AbiKind::Aggregate(12)], "crate::design_presets::build_buy_preset(_arg0, _arg1.0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDefaultPresetIdImpl") => (Scalar("u32"), &[], "crate::design_presets::default_id()"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetCountImpl") => (Scalar("u32"), &[], "crate::design_presets::count()"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetIdFromIndexImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design_presets::id(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetImpl") => (Pointer, &[Scalar("u32")], "crate::design_presets::preset(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetIndexFromIdImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design_presets::index(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetIndexFromKeyAndIdImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("u32")], "crate::design_presets::index_for(crate::resources::managed_key(_arg0.0), _arg1)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetSubsortImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design_presets::subsort(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetDesignPresetThumbnailImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design_presets::thumbnail(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetObjectDesignPresetImpl") => (Pointer, &[Scalar("u64")], "crate::design_presets::object_preset(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetPresetContentCategoryFromKeyImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("u32")], "crate::design_presets::category_for(crate::resources::managed_key(_arg0.0), _arg1)"),
            ("ScriptCore.World", "World_ObjectDesigner_GetPresetContentCategoryImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::design_presets::category(_arg0)"),
            ("ScriptCore.World", "World_ObjectDesigner_IsUserColorInfoPresetImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "i8::from(crate::resources::user_presets::has_color(crate::resources::managed_key(_arg0.0)))"),
            ("ScriptCore.World", "World_ObjectDesigner_IsUserDesignPresetImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::design_presets::is_user(_arg0))"),
            ("ScriptCore.World", "World_ObjectDesigner_RemoveColorInfoPresetImpl") => (Void, &[AbiKind::Aggregate(16)], "crate::resources::user_presets::remove_color(crate::resources::managed_key(_arg0.0));"),
            ("ScriptCore.World", "World_ObjectDesigner_RemoveDesignPresetByIdImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::design_presets::remove(_arg0))"),
            ("ScriptCore.World", "World_ObjectDesigner_SetDesignPresetCompositorImpl") => (Void, &[Pointer], "crate::design_presets::set_compositor(unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg0, |bytes| oh_formats::character_materials::parse_recipe(bytes).ok()) });"),
            ("ScriptCore.World", "World_ObjectDesigner_SetPresetInfoImpl") => (Void, &[Scalar("u64"), AbiKind::WideString], "crate::design::set_object_preset(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) });"),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectHeadlineTextureOverride") => (Scalar("i8"), &[Scalar("u64"), AbiKind::WideString], "crate::saved_native_reader::swarm::textures::headline(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.World", "World_HasAnyRoofAtPosImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::roofs::at_position(crate::native::read_vector3(_arg0.0)))"),
            ("ScriptCore.World", "World_HasAnyRoofImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::roofs::has_any(_arg0))"),
            ("ScriptCore.World", "World_HasAnyRoofWithAdjustableSlopeImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::roofs::adjustable(_arg0))"),
            ("ScriptCore.World", "World_HasPagodaRoofsImpl") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::roofs::has_pagoda())"),
            ("ScriptCore.World", "World_HasRoofsWhoseSlopesCantBeChangedImpl") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::roofs::has_fixed())"),
            ("ScriptCore.World", "World_LotAreRoofChangesAllowedImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::roofs::allowed(_arg0, true))"),
            ("ScriptCore.World", "World_LotDoAutoRoofImpl") => (Void, &[Scalar("u64")], "crate::saved_native_reader::roofs::auto_roof(_arg0)"),
            ("ScriptCore.World", "World_LotGetIsAutoRoofEnabledImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::roofs::allowed(_arg0, false))"),
            ("ScriptCore.World", "World_LotRoofVisibleImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::roofs::visible(_arg0))"),
            ("ScriptCore.World", "World_LotShowRoofImpl") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::roofs::show(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_ArePointsConnectedByLand") => (Scalar("i8"), &[AbiKind::Aggregate(12), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::terrain::connected(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0)))"),
            ("ScriptCore.World", "World_BuildRoutingDataImpl") => (Void, &[], "crate::saved_native_reader::terrain::build()"),
            ("ScriptCore.CASUtils", "CASUtils_FrameAllImpl") => (Void, &[Scalar("u32"), Pointer], "crate::windows::scene::frame(_arg0, crate::sim_frame::UI_FRAME_ALL, [[0.; 3]; 2]);"),
            ("ScriptCore.CASUtils", "CASUtils_FrameBoundImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Pointer], "crate::windows::scene::frame(_arg0, crate::sim_frame::UI_FRAME_BOUND, [crate::native::read_vector3(_arg1.0), crate::native::read_vector3(_arg2.0)]);"),
            ("ScriptCore.CASUtils", "CASUtils_FrameHeadImpl") => (Void, &[Scalar("u32"), Pointer], "crate::windows::scene::frame(_arg0, crate::sim_frame::UI_FRAME_HEAD, [[0.; 3]; 2]);"),
            ("ScriptCore.CASUtils", "CASUtils_SetCameraOrientationImpl") => (Void, &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::windows::scene::orient(_arg0, [_arg1, _arg2, _arg3], _arg4);"),
            ("ScriptCore.World", "World_GetGameObjTuningDataImpl") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::lot_state::tuning::get(_arg0)"),
            ("ScriptCore.World", "World_SetGameObjTuningDataImpl") => (Void, &[Scalar("u64"), Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1, |bytes| crate::saved_native_reader::lot_state::tuning::set(_arg0, bytes)) }"),
            ("ScriptCore.World", "World_HandToolAttach") => (Scalar("i8"), &[Scalar("u64"), Scalar("i8")], "i8::from(crate::saved_native_reader::lot_state::hand::hand_attach(_arg0, _arg1 != 0))"),
            ("ScriptCore.World", "World_HandToolDetach") => (Scalar("u64"), &[], "crate::saved_native_reader::lot_state::hand::hand_detach()"),
            ("ScriptCore.World", "World_HandToolShow") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::lot_state::hand::show(true))"),
            ("ScriptCore.World", "World_HandToolHide") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::lot_state::hand::show(false))"),
            ("ScriptCore.World", "World_ReplaceUndoableObjectImpl") => (Void, &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::lot_state::hand::replace(_arg0, _arg1)"),
            ("ScriptCore.World", "World_HasObjectSnowImpl") => (Scalar("i32"), &[Scalar("u64"), Scalar("i8")], "i32::from(crate::saved_native_reader::snow::object_allowed(_arg0, _arg1 != 0))"),
            ("ScriptCore.CASUtils", "CASUtils_PartDataAddDesignPresetImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), AbiKind::WideString], "crate::resources::part_data::add(_arg0.0, unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.CASUtils", "CASUtils_PartDataRemoveDesignPresetImpl") => (Void, &[AbiKind::Aggregate(16), Scalar("u32")], "crate::resources::part_data::remove(_arg0.0, _arg1);"),
            ("ScriptCore.World", "World_GetScreenSpacePosImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12), Pointer], "unsafe { crate::saved_native_reader::camera::screen_position(None, crate::native::read_vector3(_arg0.0), _arg1) }"),
            ("ScriptCore.World", "World_GetObjectScreenSpacePosImpl") => (Scalar("i8"), &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Pointer], "unsafe { crate::saved_native_reader::camera::screen_position(Some(_arg0), [_arg1, _arg2, _arg3], _arg4) }"),
            ("ScriptCore.World", "World_DoesFoundationExistOnLotImpl") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::rooms::build::foundation(_arg0))"),
            ("ScriptCore.World", "World_GetHighestPointOnLot") => (Scalar("f32"), &[Scalar("u64")], "crate::saved_native_reader::rooms::build::highest(_arg0)"),
            ("ScriptCore.World", "World_HasBasementImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::rooms::build::basement(_arg0, _arg1.0))"),
            ("ScriptCore.World", "World_HasDiagonalWallImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::rooms::build::diagonal(_arg0, _arg1.0))"),
            ("ScriptCore.World", "World_HasSolidFloorImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::rooms::build::solid_floor(_arg0, _arg1.0))"),
            ("ScriptCore.World", "World_IsWallVertexACornerImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::rooms::build::corner(_arg0, _arg1.0))"),
            ("ScriptCore.World", "World_WallExistsBetweenPointsImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("i32")], "i8::from(crate::saved_native_reader::rooms::build::between(_arg0, crate::native::read_vector3(_arg1.0), crate::native::read_vector3(_arg2.0), _arg3))"),
            ("ScriptCore.UIManager", "UIManager_AddToTopWindowImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::windows::management::top_window(_arg0, _arg1, true);"),
            ("ScriptCore.UIManager", "UIManager_RemoveFromTopWindowImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::windows::management::top_window(_arg0, _arg1, false);"),
            ("ScriptCore.UIManager", "UIManager_RemoveChildImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::windows::management::remove_child(_arg0, _arg1);"),
            ("ScriptCore.UIManager", "UIManager_DestroyAllChildrenImpl") => (Void, &[Scalar("u32")], "crate::windows::management::destroy_children(_arg0);"),
            ("ScriptCore.UIManager", "UIManager_InitUserToolHelperImpl") => (Void, &[], "crate::windows::management::init_user_tool_helper();"),
            ("ScriptCore.UIManager", "UIManager_BeginModalImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::windows::management::set_modal(_arg0, true))"),
            ("ScriptCore.UIManager", "UIManager_EndModalImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::windows::management::set_modal(_arg0, false))"),
            ("ScriptCore.UIManager", "UIManager_IsModalImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::windows::management::is_modal(_arg0))"),
            ("ScriptCore.UIManager", "UIManager_IsCustomProxyControlImpl") => (Scalar("i8"), &[Scalar("u32")], "i8::from(crate::windows::management::is_custom_proxy(_arg0))"),
            ("ScriptCore.UIManager", "UIManager_GetModalWindowImpl") => (Scalar("u32"), &[], "crate::windows::management::modal_window()"),
            ("ScriptCore.DebugDraw", "DebugDraw_DrawCircle") => (Void, &[AbiKind::Aggregate(12), Scalar("f32"), Scalar("u32")], "let _ = crate::debug_frame::circle(crate::native::read_vector3(_arg0.0), _arg1, _arg2, None);"),
            ("ScriptCore.DebugDraw", "DebugDraw_DrawCircleTimed") => (Scalar("u64"), &[AbiKind::Aggregate(12), Scalar("f32"), Scalar("u32"), Scalar("f32")], "crate::debug_frame::circle(crate::native::read_vector3(_arg0.0), _arg1, _arg2, Some(_arg3))"),
            ("ScriptCore.DebugDraw", "DebugDraw_DrawLine") => (Void, &[AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("u32")], "let _ = crate::debug_frame::line(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0), _arg2, None);"),
            ("ScriptCore.DebugDraw", "DebugDraw_DrawLineTimed") => (Scalar("u64"), &[AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("u32"), Scalar("f32")], "crate::debug_frame::line(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0), _arg2, Some(_arg3))"),
            ("ScriptCore.DebugDraw", "DebugDraw_RemoveTimedDebugDraw") => (Scalar("i8"), &[Scalar("u64")], "crate::debug_frame::remove(_arg0)"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_LoadChallengeData") => (Pointer, &[AbiKind::WideString], "crate::download_content::profile_data::Kind::Challenge.load(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_LoadPassportData") => (Pointer, &[AbiKind::WideString], "crate::download_content::profile_data::Kind::Passport.load(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_SaveChallengeData") => (Scalar("u32"), &[AbiKind::WideString, Scalar("u32"), AbiKind::WideString], "crate::download_content::profile_data::Kind::Challenge.save(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1, unsafe { crate::native::read_string(_arg2, usize::MAX) })"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_SavePassportData") => (Scalar("u32"), &[AbiKind::WideString, Scalar("u32"), AbiKind::WideString], "crate::download_content::profile_data::Kind::Passport.save(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1, unsafe { crate::native::read_string(_arg2, usize::MAX) })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetMoodletEffectTextIdsImpl") => (Pointer, &[Scalar("u32"), Scalar("u64"), Scalar("u32")], "crate::catalog_products::moodlets::text(_arg0, _arg1, _arg2, false)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetMoodletEffectTextValuesImpl") => (Pointer, &[Scalar("u32"), Scalar("u64"), Scalar("u32")], "crate::catalog_products::moodlets::text(_arg0, _arg1, _arg2, true)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetMoodletIconInfoImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u64"), Scalar("u32"), Pointer, Pointer], "unsafe { crate::catalog_products::moodlets::icon(_arg0, _arg1, _arg2, _arg3, _arg4) }"),
            ("ScriptCore.World", "World_CanSeePointImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("u64")], "i8::from(crate::saved_native_reader::route_candidates::can_see_point(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0), _arg2))"),
            ("ScriptCore.World", "World_CanSeeSkyFromPosImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::route_candidates::can_see_sky(crate::native::read_vector3(_arg0.0)))"),
            ("ScriptCore.Simulator", "Simulator_GetSimulationObjectNameImpl") => (Pointer, &[AbiKind::Aggregate(16)], "crate::resources::name_map::simulation_name(_arg0.0)"),
            ("ScriptCore.VisualEffect", "Swarm_SetNeverHide") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::swarm::set_never_hide(_arg0, _arg1 as u8 != 0);"),
            ("ScriptCore.CASUtils", "CASUtils_SetBodyShapeInGameObjectImpl") => (Void, &[Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("u64"), Pointer], "crate::saved_native_reader::component_queries::outfit::shape(_arg4, [_arg0, _arg1, _arg2, _arg3]);"),
            ("ScriptCore.World", "World_FindPlacesToDisembarkOnShoreline") => (Scalar("i8"), &[Scalar("u64"), Pointer, Scalar("u32"), Pointer, Pointer], "unsafe { crate::saved_native_reader::shore_places::arrays(_arg0, _arg1, _arg2, None, _arg3, _arg4) }"),
            ("ScriptCore.World", "World_IsSimNearShoreline") => (Scalar("i8"), &[Scalar("u64"), Pointer], "unsafe { crate::native::near_shore(_arg0, _arg1) }"),
            ("ScriptCore.World", "World_IsSimOnHill") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::lot_queries::on_hill(_arg0))"),
            ("ScriptCore.World", "World_IsSimRoutableImpl") => (Scalar("i8"), &[Scalar("f32"), Scalar("f32")], "i8::from(crate::saved_native_reader::lot_queries::sim_routable(_arg0, _arg1))"),
            ("ScriptCore.World", "World_FindNearbyPointToSwimTo") => (Scalar("i8"), &[AbiKind::Aggregate(12), Scalar("f32"), Scalar("f32"), Pointer], "unsafe { crate::native::nearby_swim(_arg0.0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.World", "World_SetUnchartedLot") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::lot_state::set_uncharted(_arg0, _arg1)"),
            ("ScriptCore.World", "World_GetNearestSwimmingPoint") => (Scalar("i8"), &[AbiKind::Aggregate(12), Pointer, Pointer], "unsafe { crate::native::nearest_swim(_arg0.0, _arg1, _arg2) }"),
            ("ScriptCore.SACS", "SACS_SetRigImpl") => (Scalar("i32"), &[AbiKind::Aggregate(8), AbiKind::Aggregate(16)], "crate::saved_native_reader::slot_links::set_rig(u64::from_le_bytes(_arg0.0), crate::resources::managed_key(_arg1.0))"),
            ("ScriptCore.SACS", "SACS_GetActiveClipCountImpl") => (Scalar("i32"), &[Scalar("u64"), Pointer], "crate::saved_native_reader::sacs::clips::count(_arg0,_arg1)"),
            ("ScriptCore.SACS", "SACS_GetActiveClipInfoImpl") => (Pointer, &[Pointer, Scalar("u32"), Pointer], "unsafe { crate::saved_native_reader::sacs::clips::info(_arg0,_arg1,_arg2) }"),
            ("ScriptCore.SACS", "SACS_DestroyClipInfoHandleImpl") => (Void, &[Pointer], "crate::saved_native_reader::sacs::clips::destroy(_arg0)"),
            ("ScriptCore.SACS", "SACS_GetParamNameImpl") => (Pointer, &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::sacs::strings::name(_arg0,_arg1)"),
            ("ScriptCore.SACS", "SACS_GetParamStringImpl") => (Pointer, &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::sacs::strings::value(_arg0,_arg1)"),
            ("ScriptCore.SACS", "SACS_GetDebugStringImpl") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::sacs::strings::debug(_arg0)"),
            ("ScriptCore.SACS", "SACS_SetClipInterruptibleImpl") => (Void, &[AbiKind::Aggregate(8), Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::component_queries::playback::set_interruptible(u64::from_le_bytes(_arg0.0), _arg1, _arg2 != 0)"),
            ("ScriptCore.SACS", "SACS_CanPauseImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::sacs::can_pause(_arg0, _arg1)"),
            ("ScriptCore.SACS", "SACS_PauseImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::sacs::pause(_arg0, _arg1, true)"),
            ("ScriptCore.SACS", "SACS_ContinueImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "{ crate::saved_native_reader::sacs::pause(_arg0, _arg1, false); }"),
            ("ScriptCore.RouteManager", "RouteManager_GetPositionAndOrientationForRailPathImpl") => (Void, &[Scalar("u64"), Scalar("i32"), Scalar("i32"), Pointer, Pointer], "unsafe { crate::native::write_rail_pose(_arg0,_arg1,_arg2,_arg3,_arg4) }"),
            ("ScriptCore.RouteManager", "RouteManager_AddPoolPortals") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::refresh_slot_portals(_arg0,0)"),
            ("ScriptCore.RouteManager", "RouteManager_AddPlatformPortals") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::refresh_slot_portals(_arg0,4)"),
            ("ScriptCore.RouteManager", "RouteManager_AddDivingBoardPortals") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::refresh_slot_portals(_arg0,5)"),
            ("ScriptCore.RouteManager", "RouteManager_AddWaterSlidePortals") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::refresh_slot_portals(_arg0,6)"),
            ("ScriptCore.RouteManager", "RouteManager_MarkRoomForUpdate") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::mark_routing_room(_arg0,_arg1)"),
            ("ScriptCore.RouteManager", "RouteManager_OnExitBuildBuy") => (Void, &[], "crate::saved_native_reader::finish_editor_routing()"),
            ("ScriptCore.RouteManager", "RouteManager_ForcePlayWeatherEffectForTerrainType") => (Void, &[Scalar("u64"), Scalar("u16")], "crate::saved_native_reader::force_weather(_arg0, _arg1)"),
            ("ScriptCore.RouteManager", "RouteManager_BeginPortalRouting") => (Scalar("u32"), &[Scalar("u64"), AbiKind::Aggregate(80), AbiKind::Aggregate(16)], "crate::saved_native_reader::begin_stairs(_arg0, _arg1.0, _arg2.0)"),
            ("ScriptCore.RouteManager", "RouteManager_IsRouteToObjectUnobstructed") => (Scalar("i32"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::object_obstruction(_arg0, crate::native::read_vector3(_arg1.0), [_arg2,_arg3], _arg4, _arg5)"),
            ("ScriptCore.RouteManager", "RouteManager_PlaceGroupSocialImpl") => (Scalar("i8"), &[Pointer, Pointer, Pointer, Pointer, Scalar("f32")], "unsafe { crate::saved_native_reader::footprints::group::arrays(_arg0, _arg1, _arg2, _arg3, _arg4) }"),
            ("ScriptCore.RouteManager", "RouteManager_PlaceDestinationPointImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12), Pointer], "unsafe { crate::native::place_destination_point(_arg0.0, _arg1) }"),
            ("ScriptCore.Route", "Route_PlaceSocialFootprint") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(12), Scalar("u32"), Scalar("u64")], "crate::saved_native_reader::footprints::social::from_route(_arg0, _arg1, crate::native::read_vector3(_arg2.0), _arg3, _arg4)"),
            ("ScriptCore.RouteManager", "RouteManager_PlaceSocialFootprintObjectImpl") => (Scalar("i8"), &[AbiKind::Aggregate(12), Scalar("u32"), AbiKind::Aggregate(12), Scalar("u32"), Scalar("u64")], "crate::saved_native_reader::footprints::social::from_positions(crate::native::read_vector3(_arg0.0), _arg1, crate::native::read_vector3(_arg2.0), _arg3, _arg4)"),
            ("ScriptCore.Route", "Route_GetEstimatedTravelTime") => (Scalar("f32"), &[Scalar("u32"), Scalar("u32"), Scalar("u64"), AbiKind::Aggregate(16)], "crate::saved_native_reader::estimated_travel_time(_arg0, _arg1, _arg2, _arg3.0)"),
            ("ScriptCore.Route", "Route_SmoothenSubPathConnections") => (Void, &[Scalar("u32")], "crate::saved_native_reader::route_lists::smooth(_arg0);"),
            ("ScriptCore.Animation", "Animation_StartRandomClipController") => (Scalar("u32"), &[Scalar("u64"), Scalar("u32"), Scalar("f32"), AbiKind::Aggregate(16), Pointer, Pointer, Pointer], "crate::saved_native_reader::component_queries::playback::random::start(_arg0,_arg1,_arg2,_arg3.0,unsafe { crate::native::object_ids(_arg4) },unsafe { crate::native::float_array(_arg5) },unsafe { crate::native::float_array(_arg6) })"),
            ("ScriptCore.Animation", "Animation_StopRandomClipController") => (Void, &[Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::component_queries::playback::random::stop(_arg0,_arg1,_arg2);"),
            ("ScriptCore.Animation", "Animation_PlayProcedurallyMotionAccumulatedAnimation") => (Void, &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(16), AbiKind::Aggregate(12), AbiKind::Aggregate(12)], "crate::saved_native_reader::component_queries::playback::procedural::play(_arg0,_arg1,_arg2.0,_arg3.0,_arg4.0);"),
            ("ScriptCore.Animation", "Animation_MeasureControllerDistanceTravelled") => (AbiKind::Aggregate(12), &[Scalar("u64"), AbiKind::Aggregate(16)], "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::component_queries::measure_displacement(_arg0,_arg1.0)))"),
            ("ScriptCore.Animation", "Animation_CreateTransformController") => (Void, &[Scalar("u64")], "crate::saved_native_reader::component_queries::transform::create(_arg0);"),
            ("ScriptCore.Animation", "Animation_SetBonePosition") => (Void, &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(12), Scalar("f32")], "crate::saved_native_reader::component_queries::transform::set(_arg0,_arg1,_arg2.0,_arg3);"),
            ("ScriptCore.Animation", "Animation_ForceAnimation") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::component_queries::transform::force(_arg0,_arg1);"),
            ("ScriptCore.World", "World_ObjectSetHiddenFlagsWithWorldFootprint") => (Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::footprints::hidden_with_world(_arg0,_arg1);"),
            ("ScriptCore.World", "World_TestIfObjectsIntersect") => (Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Pointer], "crate::saved_native_reader::footprints::pair::test(_arg0, _arg1, unsafe { crate::saved_native_reader::placement_pqi::vector::<16>(_arg2) })"),
            ("ScriptCore.Queries", "Query_GetObjectsOverlappingObject") => (Pointer, &[Pointer, Scalar("u64")], "crate::saved_native_reader::footprints::overlapping_objects(_arg0,_arg1)"),
            ("ScriptCore.World", "World_GetObjectsImpl") => (Pointer, &[Scalar("u64"), AbiKind::Aggregate(12)], "crate::saved_native_reader::lot_queries::tiles::objects(_arg0,_arg1.0)"),
            ("ScriptCore.World", "World_GetObjectCountImpl") => (Scalar("u32"), &[Scalar("u64"), AbiKind::Aggregate(12)], "crate::saved_native_reader::lot_queries::tiles::count(_arg0,_arg1.0)"),
            ("ScriptCore.CameraController", "Camera_StartFlyThrough") => (Void, &[Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::camera::flight::start(_arg0,_arg1!=0);"),
            ("ScriptCore.CameraController", "Camera_GetCustomFlyThroughIndex") => (Scalar("u32"), &[], "crate::saved_native_reader::camera::flight::index()"),
            ("ScriptCore.CameraController", "Camera_ActivatePhotographMode") => (Void, &[Scalar("u64"), Scalar("i8"), Scalar("f32"), Scalar("f32"), Scalar("u32")], "crate::saved_native_reader::camera::photo::activate(_arg0,_arg1!=0,[_arg2,_arg3],_arg4);"),
            ("ScriptCore.World", "World_ParentLotToHouseboatImpl") => (Void, &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::lot_state::houseboat::bind(_arg0,_arg1);"),
            ("ScriptCore.World", "World_GetHouseboatParentImpl") => (AbiKind::Aggregate(8), &[Scalar("u64")], "NativeAggregate8(crate::saved_native_reader::lot_state::houseboat::parent(_arg0).to_le_bytes())"),
            ("ScriptCore.World", "World_GetHouseboatDisplayToWorldPositionImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), Pointer], "unsafe { crate::saved_native_reader::lot_state::houseboat::transform(_arg0,crate::native::read_vector3(_arg1.0),None,_arg2,core::ptr::null_mut(),true) }"),
            ("ScriptCore.World", "World_GetHouseboatDisplayToWorldPositionAndForwardImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Pointer, Pointer], "unsafe { crate::saved_native_reader::lot_state::houseboat::transform(_arg0,crate::native::read_vector3(_arg1.0),Some(crate::native::read_vector3(_arg2.0)),_arg3,_arg4,true) }"),
            ("ScriptCore.World", "World_GetWorldToHouseboatDisplayPositionImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), Pointer], "unsafe { crate::saved_native_reader::lot_state::houseboat::transform(_arg0,crate::native::read_vector3(_arg1.0),None,_arg2,core::ptr::null_mut(),false) }"),
            ("ScriptCore.World", "World_GetWorldToHouseboatDisplayPositionAndForwardImpl") => (Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Pointer, Pointer], "unsafe { crate::saved_native_reader::lot_state::houseboat::transform(_arg0,crate::native::read_vector3(_arg1.0),Some(crate::native::read_vector3(_arg2.0)),_arg3,_arg4,false) }"),
            ("ScriptCore.CameraController", "Camera_EnableHouseboatFollow") => (Void, &[Scalar("u64")], "crate::saved_native_reader::lot_state::houseboat::follow(_arg0);"),
            ("ScriptCore.CameraController", "Camera_Lock") => (Void, &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::camera::lock(_arg0, crate::native::read_vector3(_arg1.0),_arg2,_arg3,_arg4,_arg5);"),
            ("ScriptCore.CameraController", "Camera_Unlock") => (Void, &[], "crate::saved_native_reader::camera::unlock();"),
            ("ScriptCore.CameraController", "Camera_TetherToLot") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::camera::tether::lot(_arg0,_arg1!=0);"),
            ("ScriptCore.CameraController", "Camera_TetherToObject") => (Void, &[Scalar("u64")], "crate::saved_native_reader::camera::tether::object(_arg0);"),
            ("ScriptCore.CameraController", "Camera_Untether") => (Void, &[], "crate::saved_native_reader::camera::tether::clear();"),
            ("ScriptCore.CameraController", "Camera_FocusOnLot") => (Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::camera::tether::focus(_arg0,_arg1,_arg2,_arg3,None);"),
            ("ScriptCore.CameraController", "Camera_FocusOnLotForBuildBuy") => (Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::camera::tether::focus(_arg0,_arg1,_arg2,_arg3,Some(_arg4));"),
            ("ScriptCore.CameraController", "Camera_SetMotion") => (Void, &[Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::camera::motion::set(_arg0, _arg1);"),
            ("ScriptCore.CameraController", "Camera_SetRotating") => (Void, &[Scalar("i8")], "crate::saved_native_reader::camera::motion::rotate(_arg0);"),
            ("ScriptCore.CameraController", "Camera_SetControllerType") => (Scalar("i8"), &[Scalar("u32")], "crate::saved_native_reader::camera::controller::select(_arg0)"),
            ("ScriptCore.CameraController", "Camera_SetGameEntryMode") => (Scalar("i8"), &[Scalar("i8")], "crate::saved_native_reader::camera::controller::entry(_arg0)"),
            ("ScriptCore.CameraController", "Camera_SetTutorialMode") => (Scalar("i8"), &[Scalar("i8")], "crate::saved_native_reader::camera::controller::tutorial(_arg0)"),
            ("ScriptCore.CameraController", "Camera_SetOnStairs") => (Void, &[Scalar("i8")], "crate::saved_native_reader::camera::controller::stairs(_arg0);"),
            ("ScriptCore.CameraController", "Camera_EnableNHoodPlopMode") => (Void, &[], "crate::saved_native_reader::camera::controller::plop(true);"),
            ("ScriptCore.CameraController", "Camera_DisableNHoodPlopMode") => (Void, &[], "crate::saved_native_reader::camera::controller::plop(false);"),
            ("ScriptCore.CameraController", "Camera_RequestLerpToPositionAndTarget") => (Void, &[AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("f32"), Scalar("i8")], "crate::saved_native_reader::camera::travel::request(Some(crate::native::read_vector3(_arg0.0)), crate::native::read_vector3(_arg1.0), _arg2, _arg3 != 0);"),
            ("ScriptCore.CameraController", "Camera_RequestLerpToTarget") => (Void, &[AbiKind::Aggregate(12), Scalar("f32"), Scalar("i8")], "crate::saved_native_reader::camera::travel::request(None, crate::native::read_vector3(_arg0.0), _arg1, _arg2 != 0);"),
            ("ScriptCore.CameraController", "Camera_FinishTimeLerp") => (Void, &[], "crate::saved_native_reader::camera::travel::finish();"),
            ("ScriptCore.CameraController", "Camera_GetPitchDegrees") => (Scalar("f32"), &[], "crate::saved_native_reader::camera::orientation()[0]"),
            ("ScriptCore.CameraController", "Camera_GetYawDegrees") => (Scalar("f32"), &[], "crate::saved_native_reader::camera::orientation()[1]"),
            ("ScriptCore.CameraController", "Camera_GetRegularZoomLimits") => (Void, &[Pointer, Pointer], "unsafe { crate::saved_native_reader::camera::regular_limits(_arg0, _arg1) };"),
            ("ScriptCore.CameraController", "Camera_GetDistanceFromTargetToObject") => (Scalar("f32"), &[Scalar("u64")], "crate::saved_native_reader::camera::distance_to_object(_arg0)"),
            ("ScriptCore.CameraController", "Camera_IsHorizontalRotationInverted") => (Scalar("i8"), &[], "crate::saved_native_reader::camera::inverted(\"InvertHorizontalRotation\")"),
            ("ScriptCore.CameraController", "Camera_IsVerticalRotationInverted") => (Scalar("i8"), &[], "crate::saved_native_reader::camera::inverted(\"InvertVerticalRotation\")"),
            ("ScriptCore.CameraController", "Camera_RegisterCallbackMethod") => (Void, &[Scalar("u32"), AbiKind::WideString, AbiKind::WideString], "crate::script_events::camera_method(_arg0, _arg1, _arg2);"),
            ("ScriptCore.World", "World_RegisterCallbackMethodImpl") => (Void, &[Scalar("u32"), AbiKind::WideString, AbiKind::WideString], "crate::script_events::method(_arg0, _arg1, _arg2);"),
            ("ScriptCore.World", "World_RegisterCallbackDelegateImpl") => (Void, &[Scalar("u32"), Pointer], "crate::script_events::delegate(_arg0, _arg1);"),
            ("ScriptCore.PersistImports", "Serializer_GetAssemblyHashCode") => (Pointer, &[Pointer], "crate::serializer::assembly_hash(_arg0)"),
            ("ScriptCore.PersistImports", "Serializer_LookupFieldOffsets") => (Scalar("u32"), &[Pointer], "crate::serializer::lookup(_arg0)"),
            ("ScriptCore.PersistImports", "Serializer_ReadFastFields") => (Scalar("i32"), &[Pointer, Pointer, Scalar("u32")], "crate::serializer::fields(false, _arg0, _arg1, _arg2) as i32"),
            ("ScriptCore.PersistImports", "Serializer_WriteFastFields") => (Scalar("u32"), &[Pointer, Pointer, Scalar("u32")], "crate::serializer::fields(true, _arg0, _arg1, _arg2)"),
            ("ScriptCore.PersistImports", "Serializer_ReadPrimitiveArray") => (Scalar("i32"), &[Pointer, Scalar("u32"), Scalar("u8")], "crate::serializer::array(false, _arg0, _arg1, _arg2)"),
            ("ScriptCore.PersistImports", "Serializer_WritePrimitiveArray") => (Scalar("i32"), &[Pointer, Scalar("u32"), Scalar("u8")], "crate::serializer::array(true, _arg0, _arg1, _arg2)"),
            ("ScriptCore.Audio", "Audio_StartSoundMP3Impl") => (Scalar("u32"), &[AbiKind::WideString], "crate::saved_native_reader::music::start(unsafe { crate::native::read_string(_arg0, 259) })"),
            ("ScriptCore.Audio", "Audio_StartSoundArrayImpl") => (Scalar("u32"), &[AbiKind::WideString, AbiKind::WideString, Pointer], "unsafe { crate::sound_arrays::start(_arg0,_arg1,_arg2) }"),
            ("ScriptCore.Audio", "Audio_UpdateSoundArrayImpl") => (Scalar("i8"), &[Scalar("u32"), AbiKind::WideString, Pointer], "unsafe { crate::sound_arrays::update(_arg0,_arg1,_arg2) }"),
            ("ScriptCore.Audio", "Audio_SoundFinishedCallbackImpl") => (Void, &[Scalar("u32"), Pointer], "crate::sound_callbacks::finished(_arg0,_arg1 as usize)"),
            ("ScriptCore.Audio", "Audio_SetEventModifiersImpl") => (Void, &[Pointer, Pointer, Pointer, Pointer], "crate::sound_callbacks::modifiers([_arg0 as usize,_arg1 as usize,_arg2 as usize,_arg3 as usize])"),
            ("ScriptCore.DownloadContent", "DownloadContent_CreateHostMySimInvite") => (Scalar("i8"), &[Scalar("i64"), Scalar("i32"), Scalar("u32"), Scalar("i64"), Scalar("i64"), Scalar("i32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Pointer, Pointer, Pointer, Pointer], "unsafe { crate::download_content::publish::items::invite(crate::social::passport::Destination::Send{user:_arg0,details:[crate::native::read_string(_arg7,usize::MAX),crate::native::read_string(_arg8,usize::MAX),crate::native::read_string(_arg9,usize::MAX)]},_arg1,_arg2,_arg3,_arg4,_arg5,crate::native::read_string(_arg6,usize::MAX),[_arg10,_arg11,_arg12,_arg13]) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_AcceptSendMeYourSimInvite") => (Scalar("i8"), &[Scalar("u32"), Scalar("i32"), Scalar("u32"), Scalar("i64"), Scalar("i64"), Scalar("i32"), AbiKind::WideString, Pointer, Pointer, Pointer, Pointer], "unsafe { crate::download_content::publish::items::invite(crate::social::passport::Destination::Reply{post:_arg0},_arg1,_arg2,_arg3,_arg4,_arg5,crate::native::read_string(_arg6,usize::MAX),[_arg7,_arg8,_arg9,_arg10]) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportContentImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u64"), AbiKind::WideString, Pointer, Pointer, Pointer, Pointer, Scalar("i64")], "unsafe { crate::download_content::publish::items::export(_arg0,_arg1,crate::native::read_string(_arg2,usize::MAX),[_arg3,_arg4,_arg5,_arg6],_arg7) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportResourceImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16), AbiKind::WideString, AbiKind::WideString], "crate::download_content::publish::items::resource(_arg0.0,unsafe { crate::native::read_string(_arg1, usize::MAX) },unsafe { crate::native::read_string(_arg2, usize::MAX) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportHouseholdImpl") => (Scalar("i8"), &[AbiKind::WideString, Pointer], "unsafe { crate::download_content::publish::share(crate::wide_path(_arg0),_arg1,false) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportLotImpl") => (Scalar("i8"), &[AbiKind::WideString, Pointer], "unsafe { crate::download_content::publish::share(crate::wide_path(_arg0),_arg1,true) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_InstallContentImpl") => (Scalar("u32"), &[AbiKind::WideString], "crate::download_content::install::install(unsafe { crate::wide_path(_arg0) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_UnInstallContentImpl") => (Scalar("u32"), &[AbiKind::WideString], "crate::download_content::install::uninstall(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_LoadNewlyDownloadedChallenges") => (Void, &[], "crate::download_content::install::load_challenges()"),
            ("ScriptCore.DownloadContent", "DownloadContent_DownloadChallenges") => (Scalar("i8"), &[], "crate::download_content::challenges::download()"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetNumChallengeManifestEntries") => (Scalar("u32"), &[], "crate::download_content::challenges::count()"),
            ("ScriptCore.DownloadContent", "DownloadContent_RefreshChallengeManifest") => (Void, &[], "crate::download_content::challenges::refresh()"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetChallengeManifestEntry") => (Scalar("u8"), &[Scalar("u32"), Pointer], "unsafe { crate::download_content::challenges::get(_arg0,_arg1) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ManifestContainsChallengeGuid") => (Scalar("u8"), &[AbiKind::WideString], "crate::download_content::challenges::contains(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportLotContentsImpl") => (Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Pointer, Pointer, Pointer, Pointer, Pointer], "unsafe { crate::download_content::lot_bin::place(_arg0,_arg1,_arg2,_arg3,_arg4,_arg5,_arg6) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_StoreLotContentsImpl") => (Scalar("u64"), &[Scalar("u64"), Pointer, Pointer, Pointer, Scalar("i64")], "unsafe { crate::download_content::lot_bin::store(_arg0,_arg1,_arg2,_arg3,_arg4) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportLotContentsFromExportBinImpl") => (Scalar("u64"), &[AbiKind::WideString, Pointer], "unsafe { crate::download_content::lot_bin::from_library(crate::wide_path(_arg0),_arg1) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportLotContentsToExportBinImpl") => (Pointer, &[Scalar("u64")], "crate::download_content::lot_bin::to_library(_arg0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_ExportLotContentsToTravelBinImpl") => (Void, &[Scalar("u64")], "crate::download_content::lot_bin::travel(_arg0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_DeleteLotContentsImpl") => (Scalar("i8"), &[Scalar("u64")], "crate::download_content::lot_bin::delete(_arg0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportHouseholdContentsFromExportBinImpl") => (Scalar("u64"), &[AbiKind::WideString], "crate::download_content::relocate::from_library(unsafe { crate::wide_path(_arg0) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportHouseholdContentsFromTravelBinImpl") => (Scalar("u64"), &[], "crate::download_content::relocate::from_travel()"),
            ("ScriptCore.DownloadContent", "DownloadContent_StoreHouseholdContentsImpl") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer, Pointer], "unsafe { crate::download_content::household::store(_arg0,_arg1,_arg2,_arg3) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportHouseholdContentsImpl") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer, Pointer], "unsafe { crate::download_content::household::import(_arg0,_arg1,_arg2,_arg3) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_DeleteHouseholdContentsImpl") => (Scalar("i8"), &[Scalar("u64")], "crate::download_content::household::delete(_arg0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_StoreInventoryImpl") => (Scalar("u64"), &[Pointer, Pointer, Pointer], "unsafe { crate::download_content::inventory::store(_arg0,_arg1,_arg2) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportInventoryImpl") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer, Pointer], "unsafe { crate::download_content::inventory::import(_arg0,_arg1,_arg2,_arg3) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_DeleteInventoryImpl") => (Scalar("i8"), &[Scalar("u64")], "crate::download_content::inventory::delete(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateHouseholdSimThumbnail") => (Void, &[AbiKind::Aggregate(16), Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u8"), Scalar("i8"), Scalar("u32"), Pointer], "crate::thumbnail_manager::generation::Sim{outfit:_arg0.0, group:_arg2,sizes:_arg3, technique:_arg4, invalidate:_arg5!=0,age_gender:_arg6}.generate(_arg7)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_KeyExistsInDB") => (Scalar("i8"), &[AbiKind::Aggregate(16), Scalar("u64"), Scalar("i32"), Scalar("i32"), Scalar("i32"), Scalar("i32")], "crate::thumbnail_manager::database::Query{source:_arg0.0,template:_arg1,index:_arg2,size:_arg3,camera:_arg4,technique:_arg5}.exists()"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_InvalidateThumbnail") => (Void, &[Scalar("i32"), AbiKind::Aggregate(16), Scalar("u64"), Scalar("i32"), Scalar("i32"), Scalar("i32"), Scalar("i32")], "crate::thumbnail_manager::database::Query{source:_arg1.0,template:_arg2,index:_arg3,size:_arg4,camera:_arg5,technique:_arg6}.invalidate(_arg0 as u8 != 0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_InvalidateLotThumbnails") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32")], "crate::thumbnail_manager::database::lot(_arg0,_arg1,_arg2,None)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_InvalidateLotThumbnailsForGroup") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::thumbnail_manager::database::lot(_arg0,_arg1,_arg2,Some(_arg3))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_InvalidateHouseholdSimThumbnail") => (Void, &[AbiKind::Aggregate(16), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::thumbnail_manager::database::sim(_arg1,_arg2,_arg3)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_GenerateTravelSimThumbnail") => (Scalar("i8"), &[AbiKind::Aggregate(16), Scalar("u64"), Scalar("u32"), Scalar("u8")], "crate::thumbnail_manager::database::travel(_arg0.0,_arg1,_arg2,_arg3)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_IsCheatSaveSimFaceEnabled") => (Scalar("i8"), &[], "i8::from(crate::thumbnail_manager::RETAIL_FACE_EXPORT)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SaveSimFaceThumbnail") => (Scalar("i8"), &[AbiKind::Aggregate(16), Scalar("u32"), Scalar("u32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString], "i8::from(crate::thumbnail_manager::RETAIL_FACE_EXPORT)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SetCheatSaveSimFace") => (Void, &[Scalar("i32")], "()"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddModel") => (Scalar("u64"), &[Scalar("u32")], "crate::thumbnail_manager::preparation::model(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddSimBuilder") => (Scalar("u64"), &[Scalar("u32")], "crate::thumbnail_manager::preparation::builder(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddBoneDeltaFromBuilder") => (Scalar("u64"), &[Scalar("u32")], "crate::thumbnail_manager::preparation::bones(_arg0)"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_NotifyPreparationCompleted") => (Void, &[], "crate::thumbnail_manager::preparation::notify()"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddPose") => (Scalar("u64"), &[AbiKind::Aggregate(16)], "crate::thumbnail_manager::preparation::edit(|s| s.poses.push(crate::resources::managed_key(_arg0.0)))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddRig") => (Scalar("u64"), &[AbiKind::Aggregate(16)], "crate::thumbnail_manager::preparation::edit(|s| s.rigs.push(crate::resources::managed_key(_arg0.0)))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddNameSpace") => (Scalar("u64"), &[Scalar("u32")], "crate::thumbnail_manager::preparation::edit(|s| s.namespaces.push(_arg0))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddOccultState") => (Scalar("u64"), &[Scalar("u32")], "crate::thumbnail_manager::preparation::edit(|s| s.occult.push(_arg0))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddRotation") => (Scalar("u64"), &[Scalar("f32")], "crate::thumbnail_manager::preparation::edit(|s| s.rotations.push(_arg0))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_AddDisplacement") => (Scalar("u64"), &[Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::thumbnail_manager::preparation::edit(|s| s.offsets.push([_arg0,_arg1,_arg2]))"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SetHouseholdCamera") => (Void, &[Scalar("u32")], "{ crate::thumbnail_manager::preparation::edit(|s| s.camera = Some(_arg0)); }"),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SetLotView") => (Void, &[AbiKind::Aggregate(12)], "{ crate::thumbnail_manager::preparation::edit(|s| s.lot_view = Some(crate::native::read_vector3(_arg0.0))); }"),
            ("ScriptCore.DownloadContent", "DownloadContent_SaveCustomSim") => (Scalar("i8"), &[Pointer, Pointer, Pointer, AbiKind::WideString, AbiKind::Aggregate(16), Scalar("i32"), Scalar("u32")], "{let name=unsafe { crate::wide_path(_arg3) }; unsafe { crate::download_content::sim_storage::custom(_arg0,_arg1,_arg2,name,_arg4.0,_arg5,_arg6) } }"),
            ("ScriptCore.DownloadContent", "DownloadContent_SaveTravelSim") => (Scalar("i8"), &[Pointer, Pointer, Pointer, AbiKind::Aggregate(16), Pointer], "unsafe { crate::download_content::sim_storage::travel(_arg0,_arg1,_arg2,_arg3.0,_arg4) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_ImportSimDescriptionImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16), Pointer, Pointer, Pointer], "unsafe { crate::download_content::sim_storage::description(_arg0.0,_arg1,_arg2,_arg3) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetImportedSimResourceKeys") => (Scalar("i32"), &[Pointer, Scalar("i32")], "unsafe { crate::download_content::sim_storage::imported(_arg0,_arg1) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_DeleteCustomSim") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "crate::download_content::sim_storage::delete(_arg0.0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_DeleteExportBinPackageImpl") => (Scalar("i32"), &[AbiKind::WideString], "crate::download_content::export_bin::delete(unsafe { crate::wide_path(_arg0) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_HideExportBinPackageImpl") => (Scalar("i32"), &[AbiKind::WideString], "crate::download_content::export_bin::hide(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_UnhideAllExportBinPackagesImpl") => (Scalar("i32"), &[], "crate::download_content::export_bin::unhide_all()"),
            ("ScriptCore.DownloadContent", "DownloadContent_SetPackageEnabledImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("i32")], "crate::download_content::packages::set_enabled(_arg0.0,_arg1)"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetPackageNameImpl") => (Pointer, &[AbiKind::Aggregate(16)], "crate::download_content::packages::name(_arg0.0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetLocalKeyFromSourceKey") => (Scalar("i8"), &[AbiKind::Aggregate(16), AbiKind::Aggregate(16), Pointer], "unsafe {crate::download_content::packages::local_key(_arg0.0,_arg1.0,_arg2)}"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_IsPackInstalled") => (Scalar("i32"), &[AbiKind::WideString], "crate::download_content::packages::installed(unsafe {crate::native::read_string(_arg0,usize::MAX)})"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetContentSourceImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16)], "crate::download_content::source::source(_arg0.0)"),
            ("ScriptCore.DownloadContent", "DownloadContent_IsCustomContentImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "i8::from(crate::download_content::source::source(_arg0.0)!=1)"),
            ("ScriptCore.DownloadContent", "DownloadContent_IsCustomContentEnabled") => (Scalar("i8"), &[], "crate::download_content::source::enabled()"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetBaseGameId") => (Void, &[Pointer, Pointer], "unsafe { crate::download_content::launcher::base(_arg0,_arg1) };"),
            ("ScriptCore.DownloadContent", "DownloadContent_InitImpl") => (Void, &[], "crate::download_content::launcher::init();"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetImportsFolderImpl") => (Pointer, &[], "crate::download_content::launcher::folder()"),
            ("ScriptCore.DownloadContent", "DownloadContent_SetExportMode") => (Void, &[Scalar("u16")], "crate::download_content::launcher::mode(false,_arg0);"),
            ("ScriptCore.DownloadContent", "DownloadContent_SetSimSaveMode") => (Void, &[Scalar("u16")], "crate::download_content::launcher::mode(true,_arg0);"),
            ("ScriptCore.DownloadContent", "DownloadContent_IsDevBuild") => (Scalar("i8"), &[], "crate::download_content::launcher::development()"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetFirstFilename") => (Pointer, &[], "crate::download_content::launcher::file(true)"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetNextFilename") => (Pointer, &[], "crate::download_content::launcher::file(false)"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetFirstPackageId") => (Scalar("i8"), &[Pointer], "unsafe { crate::download_content::launcher::package(true,_arg0,None) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetNextPackageId") => (Scalar("i32"), &[Pointer], "i32::from(unsafe { crate::download_content::launcher::package(false,_arg0,None) })"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetFirstPackageEnableData") => (Scalar("i8"), &[Pointer, Pointer], "unsafe { crate::download_content::launcher::package(true,_arg0,Some(_arg1)) }"),
            ("ScriptCore.DownloadContent", "DownloadContent_GetNextPackageEnableData") => (Scalar("i8"), &[Pointer, Pointer], "unsafe { crate::download_content::launcher::package(false,_arg0,Some(_arg1)) }"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_WaitForDownload") => (Void, &[Scalar("u64"), Pointer], "crate::tasks::requests::download(_arg0,_arg1);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_ShareMemory") => (Void, &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(16), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("i8"), Scalar("u32")], "crate::online::share::memory(_arg0,_arg1,_arg2.0,[unsafe { crate::native::read_string(_arg3, usize::MAX) },unsafe { crate::native::read_string(_arg4, usize::MAX) },unsafe { crate::native::read_string(_arg5, usize::MAX) }],_arg6,_arg7);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_ShareHolidayGreetingCard") => (Void, &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(16), AbiKind::WideString, AbiKind::WideString, Pointer], "crate::online::share::card(_arg0,_arg1,_arg2.0,[unsafe { crate::native::read_string(_arg3, usize::MAX) },unsafe { crate::native::read_string(_arg4, usize::MAX) }],unsafe { crate::native::object_ids(_arg5) });"),
            ("ScriptCore.Juice", "Juice_TelemetryLogCoverage") => (Void, &[AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("i32")], "if crate::online::telemetry::enabled(){ crate::online::telemetry::coverage([unsafe { crate::native::read_string(_arg0, usize::MAX) },unsafe { crate::native::read_string(_arg1, usize::MAX) },unsafe { crate::native::read_string(_arg2, usize::MAX) }],_arg3); }"),
            ("ScriptCore.Juice", "Juice_TelemetryLogEvent") => (Void, &[AbiKind::WideString, AbiKind::WideString, Scalar("f32"), Scalar("i32"), Scalar("f32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::Aggregate(12), AbiKind::Aggregate(12)], "if crate::online::telemetry::enabled(){ crate::online::telemetry::event([unsafe { crate::native::read_string(_arg0, usize::MAX) },unsafe { crate::native::read_string(_arg1, usize::MAX) },unsafe { crate::native::read_string(_arg5, usize::MAX) },unsafe { crate::native::read_string(_arg6, usize::MAX) },unsafe { crate::native::read_string(_arg7, usize::MAX) },unsafe { crate::native::read_string(_arg8, usize::MAX) }],_arg2,_arg3,_arg4,[_arg9.0,_arg10.0]); }"),
            ("ScriptCore.Juice", "Juice_TelemetrySetState") => (Void, &[AbiKind::WideString, AbiKind::WideString], "if crate::online::telemetry::enabled(){ crate::online::telemetry::state(unsafe { crate::native::read_string(_arg0, usize::MAX) },unsafe { crate::native::read_string(_arg1, usize::MAX) }); }"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_LogTelemetryEvent") => (Void, &[Scalar("i32"), Scalar("i32"), AbiKind::WideString], "if crate::online::telemetry::enabled(){ crate::online::telemetry::online_event(_arg0,_arg1,unsafe { crate::native::read_string(_arg2, usize::MAX) }); }"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetStoreManifestFile") => (Scalar("i32"), &[], "crate::online::launcher::manifest()"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_PostPipeMessage") => (Scalar("i8"), &[Scalar("i32"), Scalar("i32"), AbiKind::WideString], "crate::online::launcher::pipe(_arg0,_arg1,unsafe { crate::native::read_string(_arg2, usize::MAX) })"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_StartLauncher") => (Void, &[Scalar("i32")], "crate::online::launcher::launch(_arg0);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_OverrideInGameBrowserUrl") => (Void, &[AbiKind::WideString], "crate::online::launcher::browser(unsafe { crate::native::read_string(_arg0, usize::MAX) },false);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_OverrideInGameBrowserUrlXroads") => (Void, &[AbiKind::WideString], "crate::online::launcher::browser(unsafe { crate::native::read_string(_arg0, usize::MAX) },true);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_FunctionProxy") => (AbiKind::WideString, &[Scalar("i32")], "crate::online::launcher::proxy(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_StartLauncherImpl") => (Void, &[], "crate::online::launcher::launch(1);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_ClearOfflineTNSMessages") => (Void, &[], "crate::social::wall::clear_offline();"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumOfflineTNSMessages") => (Scalar("i32"), &[], "crate::social::wall::offline_count()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetOfflineTNSMessageId") => (Scalar("i64"), &[Scalar("i32")], "crate::social::wall::offline_id(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsTiedToCurentSave") => (Scalar("i8"), &[Scalar("i64")], "crate::social::wall::tied(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBlazeLoginToken") => (Pointer, &[], "crate::social::session::provided(2,0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetLoginToken") => (Pointer, &[], "crate::social::session::provided(1,0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRegCode") => (Pointer, &[Scalar("u32")], "crate::social::session::provided(0,_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetHighestRegCode") => (Scalar("u32"), &[], "crate::social::session::highest()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetID") => (Scalar("i64"), &[], "crate::social::session::account()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetShareToFB") => (Scalar("i32"), &[], "crate::social::session::share(false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetShareToTwitter") => (Scalar("i32"), &[], "crate::social::session::share(true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsLoggedInFromLauncherOrWeb") => (Scalar("i8"), &[], "crate::social::session::launcher()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_Login") => (Scalar("u32"), &[], "crate::social::session::login()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_Logout") => (Scalar("u32"), &[Scalar("i32")], "crate::social::session::logout(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_AcceptHostMySimInvite") => (Void, &[Scalar("i64")], "crate::social::passport::accept(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_CancelPassport") => (Void, &[Scalar("i32")], "crate::social::passport::cancel(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_CompletePassportHosting") => (Void, &[Scalar("i32")], "crate::social::passport::complete(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_CreateSendMeYourSimInvite") => (Void, &[Scalar("i64"), Scalar("i32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString], "crate::social::passport::invite(_arg0,_arg1,[unsafe { crate::native::read_string(_arg2, usize::MAX) },unsafe { crate::native::read_string(_arg3, usize::MAX) },unsafe { crate::native::read_string(_arg4, usize::MAX) }]);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_DebugClearAllPassportState") => (Void, &[], "crate::social::passport::clear();"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportGiftedItem") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::gift(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportId") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::id(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportIdFromPost") => (Scalar("i32"), &[Scalar("i64")], "crate::social::passport::post_id(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportInviteeName") => (Pointer, &[Scalar("i32")], "crate::social::passport::name(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportMessageSenderId") => (Scalar("i64"), &[Scalar("i32")], "crate::social::passport::sender(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportMessageText") => (Pointer, &[Scalar("i32")], "crate::social::passport::body(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportMessageType") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::message(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportMessageValue") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::message(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportSimImage") => (AbiKind::Aggregate(16), &[Scalar("i32")], "NativeAggregate16(crate::social::passport::image(_arg0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportSimLevel") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::level(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportSimName") => (Pointer, &[Scalar("i32")], "crate::social::passport::name(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportSimResourceKey") => (AbiKind::Aggregate(16), &[], "NativeAggregate16(crate::social::passport::resource())"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportStatus") => (Scalar("i32"), &[Scalar("i32")], "crate::social::passport::status(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_HandlePassportUploadError") => (Void, &[Scalar("i32")], "crate::social::passport::failed(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsPassportPostValid") => (Scalar("i8"), &[Scalar("i64")], "crate::social::passport::valid(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsPassportUploadOrDownloadActive") => (Scalar("i8"), &[], "crate::social::passport::active()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_RejectPassportInvite") => (Void, &[Scalar("i64")], "crate::social::passport::reject(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_ReplyToPassportMessage") => (Scalar("i32"), &[Scalar("i32"), AbiKind::WideString], "crate::social::passport::reply(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_ResetPassportSlot") => (Void, &[Scalar("i32")], "crate::social::passport::reset(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SendPassportMessage") => (Scalar("i32"), &[Scalar("i32"), Scalar("i32"), Scalar("i32")], "crate::social::passport::send_value(_arg0,_arg1,_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportCareerId") => (Scalar("i64"), &[Scalar("i32")], "crate::social::passport::number(_arg0,crate::social::passport::Number::Career)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportGuid") => (Scalar("i64"), &[Scalar("i32")], "crate::social::passport::number(_arg0,crate::social::passport::Number::Guid)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportSimOwner") => (Scalar("i64"), &[Scalar("i32")], "crate::social::passport::number(_arg0,crate::social::passport::Number::Owner)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPassportHost") => (Scalar("i64"), &[Scalar("i32")], "crate::social::passport::number(_arg0,crate::social::passport::Number::Host)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftTimeLimitElapseTimeMinutes") => (Scalar("i32"), &[], "crate::social::wall::gifts::elapsed()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumGiftsSentInTimeLimit")
            | ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetTotalNumberGiftsSent") => (Scalar("i32"), &[], "crate::social::wall::gifts::sent()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfGiftPosts") => (Scalar("u32"), &[Scalar("i64")], "crate::social::wall::gifts::count(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPendingDevGiftType") => (Scalar("i32"), &[], "crate::social::wall::gifts::pending()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_MarkGiftPostAsAccepted") => (Void, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::accept(_arg0,_arg1);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_ResetAllGiftingValues") => (Void, &[], "crate::social::wall::gifts::reset(true);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_ResetGiftTimeLimit") => (Void, &[], "crate::social::wall::gifts::reset(false);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SetDevGiftToAccepted") => (Void, &[Scalar("i32")], "crate::social::wall::gifts::accept_pending(_arg0);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftParam") => (Scalar("i32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::parameter(_arg0,_arg1,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftType") => (Scalar("i32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::parameter(_arg0,_arg1,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftRequiredEP") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::required(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SendGiftPost") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("u32"), Scalar("i32"), Scalar("i32"), Scalar("i32")], "crate::social::wall::gifts::send(_arg0,[unsafe { crate::native::read_string(_arg1, usize::MAX) },unsafe { crate::native::read_string(_arg2, usize::MAX) },unsafe { crate::native::read_string(_arg3, usize::MAX) },unsafe { crate::native::read_string(_arg4, usize::MAX) },unsafe { crate::native::read_string(_arg5, usize::MAX) }],_arg6,_arg7,_arg8,_arg9)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftHALId") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::text(_arg0,_arg1,crate::social::wall::gifts::Text::Hal)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftName") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::text(_arg0,_arg1,crate::social::wall::gifts::Text::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostImageKey") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::text(_arg0,_arg1,crate::social::wall::gifts::Text::Image)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostObjectParams") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::text(_arg0,_arg1,crate::social::wall::gifts::Text::Params)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostDefaultText") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::flag(_arg0,_arg1,crate::social::wall::gifts::Flag::DefaultText)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostGiftAccepted") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::flag(_arg0,_arg1,crate::social::wall::gifts::Flag::Accepted)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetGiftPostIsSystemGift") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::gifts::flag(_arg0,_arg1,crate::social::wall::gifts::Flag::System)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfWallPosts") => (Scalar("u32"), &[Scalar("i64")], "crate::social::wall::count(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfSystemWallPosts") => (Scalar("u32"), &[Scalar("i64")], "crate::social::wall::count(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostXroadsID") => (Scalar("i64"), &[Scalar("i64"), Scalar("u32")], "crate::social::wall::at(_arg0,_arg1,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostXroadsID") => (Scalar("i64"), &[Scalar("i64"), Scalar("u32")], "crate::social::wall::at(_arg0,_arg1,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentXroadsID") => (Scalar("i64"), &[Scalar("i64"), Scalar("i64"), Scalar("u32")], "crate::social::wall::comment_at(_arg0,_arg1,_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostImage") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("i64")], "NativeAggregate16(crate::social::wall::image(_arg0,crate::social::wall::Target::Post(_arg1),false))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostIsPostToMyWall") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::to_me(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostPassportBroadcast") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::broadcast(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWall") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::wall::fetch(_arg0,_arg1,_arg2,Some(_arg3),_arg4)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemPostsWall") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::wall::fetch(_arg0,_arg1,_arg2,None,_arg3)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostComments") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("u32")], "crate::social::wall::comments(_arg0,_arg1,_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfComments") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Post(_arg1),crate::social::wall::Field::Comments)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SendPost") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString], "crate::social::wall::send(_arg0,None,unsafe { crate::native::read_string(_arg1, usize::MAX) },None)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SendPostImage") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString, AbiKind::Aggregate(16)], "crate::social::wall::send(_arg0,None,unsafe { crate::native::read_string(_arg1, usize::MAX) },Some(_arg2.0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SendComment") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), AbiKind::WideString], "crate::social::wall::send(_arg0,Some(_arg1),unsafe { crate::native::read_string(_arg2, usize::MAX) },None)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_DeletePost") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::remove(_arg0,crate::social::wall::Target::Post(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_DeleteComment") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::remove(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_HidePost") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::hide(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FlagPost") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("u32")], "crate::social::wall::flag(_arg0,_arg1,None,_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FlagComment") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("i64"), Scalar("u32")], "crate::social::wall::flag(_arg0,_arg1,Some(_arg2),_arg3)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_PostToSocial") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::wall::share(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostAuthor") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::Post(_arg1),true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostAuthorImage") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("i64")], "NativeAggregate16(crate::social::wall::image(_arg0,crate::social::wall::Target::Post(_arg1),true))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostNucleusID") => (Scalar("i64"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::author(_arg0,crate::social::wall::Target::Post(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostText") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::Post(_arg1),false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostUserLiked") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::liked(_arg0,crate::social::wall::Target::Post(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_LikePost") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::like(_arg0,crate::social::wall::Target::Post(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfLikes") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Post(_arg1),crate::social::wall::Field::Likes)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostTime") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Post(_arg1),crate::social::wall::Field::Time)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallPostType") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Post(_arg1),crate::social::wall::Field::Kind)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostAuthor") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::System(_arg1),true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostAuthorImage") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("i64")], "NativeAggregate16(crate::social::wall::image(_arg0,crate::social::wall::Target::System(_arg1),true))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostNucleusID") => (Scalar("i64"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::author(_arg0,crate::social::wall::Target::System(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostText") => (Pointer, &[Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::System(_arg1),false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostUserLiked") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::liked(_arg0,crate::social::wall::Target::System(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_LikeSystemPost") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::like(_arg0,crate::social::wall::Target::System(_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfSystemPostLikes") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::System(_arg1),crate::social::wall::Field::Likes)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostTime") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::System(_arg1),crate::social::wall::Field::Time)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetSystemWallPostType") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::System(_arg1),crate::social::wall::Field::Kind)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentAuthor") => (Pointer, &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2),true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentAuthorImage") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "NativeAggregate16(crate::social::wall::image(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2),true))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentNucleusID") => (Scalar("i64"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::author(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentText") => (Pointer, &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::text(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2),false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCommentUserLiked") => (Scalar("i8"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::liked(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_LikeComment") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::like(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfCommentLikes") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2),crate::social::wall::Field::Likes)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetWallCommentTime") => (Scalar("u32"), &[Scalar("i64"), Scalar("i64"), Scalar("i64")], "crate::social::wall::number(_arg0,crate::social::wall::Target::Comment(_arg1,_arg2),crate::social::wall::Field::Time)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRankCode") => (Scalar("i64"), &[Scalar("i64")], "crate::social::badges::rank_code(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRankPoints") => (Scalar("u32"), &[Scalar("i64")], "crate::social::badges::rank_points(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRankMessageKey") => (Pointer, &[Scalar("i64")], "crate::social::badges::rank_text(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRankDescription") => (Pointer, &[Scalar("i64")], "crate::social::badges::rank_text(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetRankImageKey") => (AbiKind::Aggregate(16), &[Scalar("i64")], "NativeAggregate16(crate::social::badges::rank_image(_arg0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatCategory") => (Scalar("i64"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::category(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfBadges") => (Scalar("u32"), &[], "crate::social::badges::count(false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfBadgeStatistics") => (Scalar("u32"), &[Scalar("i64")], "crate::social::badges::count(true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfEarnedBadges") => (Scalar("u32"), &[Scalar("i64")], "crate::social::badges::earned_count(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetTotalNumberOfEarnedBadges") => (Scalar("u32"), &[Scalar("i64")], "crate::social::badges::earned_count(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadges") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::badges::fetch(Some([_arg0,_arg1]),_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatistics") => (Scalar("u32"), &[Scalar("u32")], "crate::social::badges::fetch(None,_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadges") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::badges::earned(_arg0,_arg1,_arg2,_arg3)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_PostChallengeCompletion") => (Scalar("u32"), &[AbiKind::WideString], "crate::social::badges::challenge(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatCount") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::value(_arg0,crate::social::badges::Column::Count)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatEarnedCount") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::value(_arg0,crate::social::badges::Column::Earned)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatMedalType") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::value(_arg0,crate::social::badges::Column::Medal)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStatPlatform") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::value(_arg0,crate::social::badges::Column::Platform)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeName") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeDescription") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::Description)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeStartDate") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::Start)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeEndDate") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::End)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeCategories") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::Categories)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeID") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Earned(_arg0,_arg1),crate::social::badges::Text::Id)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgePoints") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::points(crate::social::badges::Source::Earned(_arg0,_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeGrayImageKey") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("u32")], "NativeAggregate16(crate::social::badges::image(crate::social::badges::Source::Earned(_arg0,_arg1),true))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeImageKey") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("u32")], "NativeAggregate16(crate::social::badges::image(crate::social::badges::Source::Earned(_arg0,_arg1),false))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeMedalType") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::medal(crate::social::badges::Source::Earned(_arg0,_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEarnedBadgeEarnedDate") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::badges::earned_at(crate::social::badges::Source::Earned(_arg0,_arg1))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeName") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeDescription") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::Description)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStartDate") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::Start)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeEndDate") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::End)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeCategories") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::Categories)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeID") => (Pointer, &[Scalar("u32")], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Index(_arg0)),crate::social::badges::Text::Id)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeStoreID") => (Pointer, &[AbiKind::WideString], "crate::social::badges::text(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),crate::social::badges::Text::Store)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgePoints") => (Scalar("u32"), &[AbiKind::WideString], "crate::social::badges::points(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeGrayImageKey") => (AbiKind::Aggregate(16), &[AbiKind::WideString], "NativeAggregate16(crate::social::badges::image(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),true))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetBadgeImageKey") => (AbiKind::Aggregate(16), &[AbiKind::WideString], "NativeAggregate16(crate::social::badges::image(crate::social::badges::Source::Catalog(crate::social::By::Id(unsafe { crate::native::read_string(_arg0, usize::MAX) })),false))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetCrossroadsDesc") => (Pointer, &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "crate::social::friends::label(_arg0,_arg1,_arg2,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetCrossroadsName")
            | ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetPersona") => (Pointer, &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "crate::social::friends::label(_arg0,_arg1,_arg2,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetFriendImage") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "NativeAggregate16(crate::social::friends::portrait(_arg0,_arg1,_arg2))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetFriendStatus") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::friends::status_at(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetFriendStatusID") => (Scalar("u32"), &[Scalar("i64")], "crate::social::friends::status(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetNucleusID") => (Scalar("i64"), &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "crate::social::friends::account(_arg0,_arg1,_arg2)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetSearchResultCrossroadsName") => (Pointer, &[Scalar("u32")], "crate::social::friends::result_name(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetSearchResultImageKey") => (AbiKind::Aggregate(16), &[Scalar("u32")], "NativeAggregate16(crate::social::friends::result_image(_arg0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsGetSearchResultNucleusID") => (Scalar("i64"), &[Scalar("u32")], "crate::social::friends::result_account(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_FriendsHaveFriendsChanged") => (Scalar("i8"), &[Scalar("i64")], "crate::social::friends::changed(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetFriendCount") => (Scalar("u32"), &[Scalar("u32")], "crate::social::friends::request_count(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetFriends") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::friends::fetch(_arg0,_arg1,_arg2,_arg3,_arg4,_arg5)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfFriends") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32")], "crate::social::friends::count(_arg0,_arg1)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfSearchResults") => (Scalar("u32"), &[], "crate::social::friends::results()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_HasFriends") => (Scalar("i8"), &[], "crate::social::friends::has()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsSubscribed") => (Scalar("i8"), &[Scalar("i64")], "crate::social::friends::subscribed(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SetFriendSubscription") => (Void, &[Scalar("i64"), Scalar("i32")], "crate::social::friends::subscribe(_arg0,_arg1);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SearchForFriend") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString, Scalar("u32"), Scalar("i32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::social::friends::find(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) },[i64::from(_arg2),i64::from(_arg3),i64::from(_arg4),i64::from(_arg5),i64::from(_arg6),i64::from(_arg7),i64::from(_arg8)])"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_InviteToBeFriend") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Invite);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_AcceptFriendInvite") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Accept);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_RejectFriendInvite") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Reject);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_BlockFriend") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Block);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_UnblockFriend") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Unblock);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_RemoveFriend") => (Void, &[Scalar("i64")], "crate::social::friends::change(_arg0,crate::social::friends::Action::Remove);"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfile") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "crate::social::profile(_arg0,_arg1,_arg2,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_RefreshProfile") => (Scalar("u32"), &[Scalar("i64"), Scalar("u32"), Scalar("u32")], "crate::social::profile(_arg0,_arg1,_arg2,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetCrossroadsTime") => (Scalar("u32"), &[], "crate::social::time()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetJobCount") => (Scalar("u32"), &[], "crate::social::jobs()"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEntitlementImageKey") => (AbiKind::Aggregate(16), &[Scalar("u32")], "NativeAggregate16(crate::social::product_image(_arg0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetEntitlementName") => (Pointer, &[Scalar("u32")], "crate::social::product_name(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileEntitlements") => (Scalar("u32"), &[Scalar("i64")], "crate::social::entitlements(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileImage") => (AbiKind::Aggregate(16), &[Scalar("i64")], "NativeAggregate16(crate::social::image(_arg0))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_HasRegisteredProduct") => (Scalar("i8"), &[Scalar("i64")], "crate::social::registered(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetNumberOfProfileBadges") => (Scalar("u32"), &[Scalar("i64")], "crate::social::badge_count(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetLatestStatusUpdate") => (Scalar("u32"), &[Scalar("i64")], "crate::social::latest(_arg0)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SetProfileMyStatus") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString], "crate::social::edit(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) },false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_SetProfileCrossroadsDesc") => (Scalar("u32"), &[Scalar("i64"), AbiKind::WideString], "crate::social::edit(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) },true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileName")
            | ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfilePersona") => (Pointer, &[Scalar("i64")], "crate::social::text(_arg0,crate::social::Field::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileMyStatus") => (Pointer, &[Scalar("i64")], "crate::social::text(_arg0,crate::social::Field::Status)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileCrossroadsDesc") => (Pointer, &[Scalar("i64")], "crate::social::text(_arg0,crate::social::Field::Description)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetLatestStatusUpdateText") => (Pointer, &[Scalar("i64")], "crate::social::text(_arg0,crate::social::Field::Latest)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsProfileViewable") => (Scalar("i8"), &[Scalar("i64")], "crate::social::permission(_arg0,crate::social::Permission::Profile)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsWallActivityViewable") => (Scalar("i8"), &[Scalar("i64")], "crate::social::permission(_arg0,crate::social::Permission::Wall)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsFriendsListViewable") => (Scalar("i8"), &[Scalar("i64")], "crate::social::permission(_arg0,crate::social::Permission::Friends)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsPostAllowed") => (Scalar("i8"), &[Scalar("i64")], "crate::social::permission(_arg0,crate::social::Permission::Post)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsReshareAllowed") => (Scalar("i8"), &[Scalar("i64")], "crate::social::permission(_arg0,crate::social::Permission::Reshare)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsFbTokenValid") => (Scalar("u32"), &[Scalar("i64")], "crate::social::token_status(_arg0,false)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetPrivacySettingsIsTwitterTokenValid") => (Scalar("u32"), &[Scalar("i64")], "crate::social::token_status(_arg0,true)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeName") => (Pointer, &[Scalar("i64"), AbiKind::WideString], "crate::social::badge_text(_arg0,crate::social::By::Id(unsafe { crate::native::read_string(_arg1, usize::MAX) }),crate::social::BadgeField::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeDesc") => (Pointer, &[Scalar("i64"), AbiKind::WideString], "crate::social::badge_text(_arg0,crate::social::By::Id(unsafe { crate::native::read_string(_arg1, usize::MAX) }),crate::social::BadgeField::Description)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeImageKey") => (AbiKind::Aggregate(16), &[Scalar("i64"), AbiKind::WideString], "NativeAggregate16(crate::social::badge_image(_arg0,crate::social::By::Id(unsafe { crate::native::read_string(_arg1, usize::MAX) })))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeStartDate") => (Pointer, &[Scalar("i64"), AbiKind::WideString], "crate::social::badge_text(_arg0,crate::social::By::Id(unsafe { crate::native::read_string(_arg1, usize::MAX) }),crate::social::BadgeField::Start)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeNameIndex") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badge_text(_arg0,crate::social::By::Index(_arg1),crate::social::BadgeField::Name)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeDescIndex") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badge_text(_arg0,crate::social::By::Index(_arg1),crate::social::BadgeField::Description)"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeImageKeyIndex") => (AbiKind::Aggregate(16), &[Scalar("i64"), Scalar("u32")], "NativeAggregate16(crate::social::badge_image(_arg0,crate::social::By::Index(_arg1)))"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetProfileBadgeStartDateIndex") => (Pointer, &[Scalar("i64"), Scalar("u32")], "crate::social::badge_text(_arg0,crate::social::By::Index(_arg1),crate::social::BadgeField::Start)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_RegisterPromptForCredentialsCallback") => (Void, &[Pointer], "crate::online::events::register(1,_arg0,\"OnlineFeaturesHost_RegisterPromptForCredentialsCallback\");"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_RegisterPromptForShareCredentialsCallback") => (Void, &[Pointer], "crate::online::events::register(2,_arg0,\"OnlineFeaturesHost_RegisterPromptForShareCredentialsCallback\");"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_RegisterMemoryUploadStatusChangedCallback") => (Void, &[Pointer], "crate::online::events::register(3,_arg0,\"OnlineFeaturesHost_RegisterMemoryUploadStatusChangedCallback\");"),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_RegisterSocialFeaturesCallback") => (Void, &[Pointer], "crate::online::events::register(4,_arg0,\"SocialFeaturesHost_RegisterSocialFeaturesCallback\");"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_HandlePromptForCredentialsResponse") => (Void, &[Scalar("i8")], "crate::online::events::answer(false,_arg0!=0);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_HandlePromptForShareCredentialsResponse") => (Void, &[Scalar("i8")], "crate::online::events::answer(true,_arg0!=0);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetSharingInfoStatus") => (Scalar("u32"), &[], "crate::online::info()"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetSharingServiceStatus") => (Scalar("u32"), &[Scalar("u32")], "crate::online::sharing_status(_arg0)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_IsSharingServiceEnabled") => (Scalar("i8"), &[Scalar("u32")], "crate::online::enabled(_arg0,false)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_IsRegisteredWithSharingService") => (Scalar("i8"), &[Scalar("u32")], "crate::online::enabled(_arg0,true)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_UnregisteredFromSharingService") => (Void, &[Scalar("u32")], "crate::online::unregister(_arg0);"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetAvailableEntitlements") => (Scalar("u32"), &[Scalar("u32")], "crate::online::count(crate::online::Count::Entitlements)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetNumberOfMemoriesShared") => (Scalar("u32"), &[], "crate::online::count(crate::online::Count::Shared)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetNumberOfCustomMemoriesShared") => (Scalar("u32"), &[], "crate::online::count(crate::online::Count::Custom)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_IsLoggedIn") => (Scalar("i8"), &[], "crate::online::logged_in()"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_RequestStatusUpdate") => (Void, &[], "crate::online::refresh();"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetUserID") => (Pointer, &[], "crate::online::text(crate::online::Field::User)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetPersonaName") => (Pointer, &[], "crate::online::text(crate::online::Field::Persona)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetBlazeServerURL") => (Pointer, &[], "crate::online::text(crate::online::Field::Blaze)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetCrossroadsServerURL") => (Pointer, &[], "crate::online::text(crate::online::Field::Crossroads)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetSims3ServiceUnreachableTitle") => (Pointer, &[], "crate::online::text(crate::online::Field::Title)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetSims3ServiceUnreachableMsg") => (Pointer, &[], "crate::online::text(crate::online::Field::Message)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_IsConnectedToInternet") => (Scalar("i8"), &[], "crate::online::connected()"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_CheckConnectionURL") => (Scalar("i8"), &[AbiKind::WideString], "crate::online::check_url(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_GetCookieValueByKey") => (Pointer, &[Scalar("i32")], "crate::online::cookie(_arg0)"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_SetCookieValueByKey") => (Void, &[Scalar("i32"), AbiKind::WideString], "crate::online::store_cookie(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) });"),
            ("ScriptCore.CommandSystem", "Command_RegisterCommandImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString, Pointer, Scalar("i32")], "crate::commands::register(unsafe { crate::native::read_string(_arg0, usize::MAX) },unsafe { crate::native::read_string(_arg1, usize::MAX) },_arg2,_arg3)"),
            ("ScriptCore.CommandSystem", "Command_UnregisterCommandImpl") => (Void, &[AbiKind::WideString], "crate::commands::unregister(unsafe { crate::native::read_string(_arg0, usize::MAX) });"),
            ("ScriptCore.CommandSystem", "Command_ExecuteCommandStringImpl") => (Scalar("i8"), &[AbiKind::WideString], "crate::commands::execute(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CommandSystem", "Command_GetCommandListImpl") => (Pointer, &[], "crate::commands::list()"),
            ("ScriptCore.CommandSystem", "Command_GetCommandHelpImpl") => (Pointer, &[AbiKind::WideString], "crate::commands::help(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.Simulator", "MonoScriptHost_GetEnumSimpleName") => (AbiKind::AnsiString, &[Pointer, Scalar("u64")], "crate::enum_values::name(_arg0,_arg1)"),
            ("ScriptCore.Simulator", "MonoScriptHost_GetEnumSimpleHash") => (Scalar("u32"), &[Pointer, Scalar("u64")], "crate::enum_values::hash(_arg0,_arg1)"),
            ("ScriptCore.GameUtils", "GameUtils_DumpMemoryReport") => (Void, &[Scalar("u32"), Pointer], "crate::profile::request_report(_arg0,_arg1,true);"),
            ("ScriptCore.GameUtils", "GameUtils_DumpProfilerReport") => (Void, &[Scalar("u32"), Pointer], "crate::profile::request_report(_arg0,_arg1,false);"),
            ("ScriptCore.GameUtils", "GameUtils_DumpResourceCacheSummary") => (Void, &[], "crate::profile::cache_summary();"),
            ("ScriptCore.Simulator", "Simulator_DoCPPProfile") => (Scalar("i32"), &[Scalar("u32"), Scalar("u32")], "crate::profile::control(_arg0,_arg1)"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_BeginLoadEventImpl") => (Void, &[AbiKind::WideString], "crate::profile::begin_load(unsafe { crate::native::read_string(_arg0, usize::MAX) });"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_EndLoadEventImpl") => (Void, &[], "crate::profile::end_load();"),
            ("ScriptCore.Simulator", "Simulator_EnableYieldAnalysis") => (Void, &[Pointer, Pointer, Pointer], "crate::tasks::configure_analysis(_arg0,_arg1,_arg2);"),
            ("ScriptCore.Simulator", "Simulator_DisableYieldAnalysis") => (Void, &[], "crate::tasks::stop_analysis();"),
            ("ScriptCore.Objects", "Objects_Clone") => (Scalar("u64"), &[Scalar("u64")], "crate::saved_native_reader::object_clone::clone_object(_arg0)"),
            ("ScriptCore.Simulator", "Simulator_CreateObjectImpl") => (Scalar("u64"), &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Pointer], "unsafe { crate::object_factory::create_from_buffer(_arg0,_arg1,_arg2,_arg3) }"),
            ("ScriptCore.DataFactory", "DataFactory_GetPrototypeResourceImpl") => (Pointer, &[Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::data_factory::prototype(_arg0,_arg1,_arg2)"),
            ("ScriptCore.DataFactory", "DataFactory_GetDataClassResourceImpl") => (Pointer, &[Pointer], "crate::data_factory::data_class(_arg0)"),
            ("ScriptCore.DataFactory", "DataFactory_ReleasePrototypeResourceImpl") => (Void, &[Pointer], "crate::data_factory::release(_arg0,true);"),
            ("ScriptCore.DataFactory", "DataFactory_ReleaseDataClassResourceImpl") => (Void, &[Pointer], "crate::data_factory::release(_arg0,false);"),
            ("ScriptCore.DataFactory", "DataFactory_GetDataClassNameImpl") => (Pointer, &[Pointer], "crate::data_factory::name(_arg0,false)"),
            ("ScriptCore.DataFactory", "DataFactory_GetDataClassAssemblyNameImpl") => (Pointer, &[Pointer], "crate::data_factory::name(_arg0,true)"),
            ("ScriptCore.DataFactory", "DataFactory_GetXMLStringFromPrototypeResourceImpl") => (Pointer, &[Pointer], "crate::data_factory::xml(_arg0)"),
            ("ScriptCore.CacheManager", "CacheManager_IsCachingAllowed") => (Scalar("i8"), &[AbiKind::WideString], "crate::database_cache::allowed(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CacheManager", "CacheManager_ReadDatabaseChecksum") => (Scalar("i8"), &[AbiKind::WideString, Pointer, Pointer, Pointer], "unsafe { crate::database_cache::checksum(crate::native::read_string(_arg0,usize::MAX),_arg1,_arg2,_arg3) }"),
            ("ScriptCore.CacheManager", "CacheManager_ReadCachedData") => (Scalar("i8"), &[AbiKind::WideString, Pointer], "unsafe { crate::database_cache::read_array(crate::native::read_string(_arg0,usize::MAX),_arg1) }"),
            ("ScriptCore.CacheManager", "CacheManager_ReadCachedDataAsStream") => (Scalar("u32"), &[AbiKind::WideString], "crate::database_cache::read_stream(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CacheManager", "CacheManager_WriteCachedData") => (Void, &[AbiKind::WideString, Pointer, Scalar("u32")], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg1,|bytes|crate::database_cache::write_array(crate::native::read_string(_arg0,usize::MAX),bytes,_arg2)) };"),
            ("ScriptCore.CacheManager", "CacheManager_WriteCachedDataFromStream") => (Void, &[AbiKind::WideString, Scalar("u32")], "crate::database_cache::write_stream(unsafe { crate::native::read_string(_arg0, usize::MAX) },_arg1);"),
            ("ScriptCore.CacheManager", "CacheManager_ClearCache") => (Void, &[], "crate::database_cache::clear();"),
            ("ScriptCore.Simulator", "Simulator_GetUsedBytesImpl") => (Scalar("i64"), &[], "crate::tasks::managed_bytes()"),
            ("ScriptCore.Simulator", "Simulator_ClearReflectionCache") => (Void, &[], "crate::tasks::clear_reflection_cache();"),
            ("ScriptCore.Simulator", "Simulator_IsInitDoneImpl") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::initialization_complete(_arg0)"),
            ("ScriptCore.Simulator", "Simulator_SetYieldingDisabledImpl") => (Void, &[Scalar("i8")], "crate::tasks::disable_yielding(_arg0!=0);"),
            ("ScriptCore.Simulator", "Simulator_GetAllSimulationObjectKeysImpl") => (Pointer, &[], "crate::resources::simulation_keys()"),
            ("ScriptCore.Simulator", "Simulator_LoadNthXmlAsDocument") => (Pointer, &[Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::resources::nth_document(_arg0,_arg1,_arg2,_arg3)"),
            ("ScriptCore.Simulator", "Simulator_LoadNthXmlAsString") => (AbiKind::AnsiString, &[Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::resources::nth_string(_arg0,_arg1,_arg2,_arg3)"),
            ("ScriptCore.Simulator", "Simulator_CreateExportFileImpl") => (Pointer, &[Pointer, AbiKind::WideString], "unsafe { crate::script_files::create(_arg0,crate::native::read_string(_arg1,usize::MAX),false) }"),
            ("ScriptCore.Simulator", "Simulator_CreateDnPExportFileImpl") => (Pointer, &[Pointer], "unsafe { crate::script_files::create(_arg0,Some(\"DnP\".encode_utf16().collect()),false) }"),
            ("ScriptCore.Simulator", "Simulator_CreateScriptErrorFileImpl") => (Pointer, &[Pointer], "unsafe { crate::script_files::create(_arg0,None,true) }"),
            ("ScriptCore.Simulator", "Simulator_AppendToScriptErrorFileImpl") => (Scalar("i8"), &[Scalar("u32"), Pointer], "unsafe { crate::save_stream_bridge::buffers::with_chars(_arg1, |text| crate::script_files::append(_arg0,text)) }"),
            ("ScriptCore.Simulator", "Simulator_CloseScriptErrorFileImpl") => (Scalar("i8"), &[Scalar("u32")], "crate::script_files::close(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_WaitForSimService") => (Void, &[Pointer], "crate::tasks::requests::service(_arg0,false);"),
            ("ScriptCore.GameUtils", "GameUtils_WaitForTextureCompositor") => (Void, &[Pointer], "crate::tasks::requests::service(_arg0,true);"),
            ("ScriptCore.GameUtils", "GameUtils_StartupYield") => (Void, &[Pointer], "crate::tasks::requests::startup(_arg0);"),
            ("ScriptCore.GameUtils", "GameUtils_WaitForFrameEvaluation") => (Void, &[Pointer], "crate::tasks::requests::frame(_arg0);"),
            ("ScriptCore.GameUtils", "GameUtils_WaitForSceneReadiness") => (Void, &[Scalar("u32"), Pointer], "crate::tasks::requests::scene(_arg0,_arg1);"),
            ("ScriptCore.World", "World_WaitForDetailedLots") => (Void, &[Pointer, Scalar("u64"), Scalar("u32")], "crate::tasks::requests::detail(_arg0,_arg1,_arg2);"),
            ("ScriptCore.CASUtils", "CASUtils_SimServiceEnableTimeSlicing") => (Void, &[Scalar("i8")], "crate::sim_builder::model::time_slicing(_arg0!=0);"),
            ("ScriptCore.GameUtils", "GameUtils_GetNativePath") => (Pointer, &[AbiKind::WideString], "crate::resources::game_paths::native_path(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.GameUtils", "GameUtils_GetModFilesCount") => (Scalar("u32"), &[], "crate::resources::game_paths::mod_count()"),
            ("ScriptCore.GameUtils", "GameUtils_GetModFilesName") => (Pointer, &[Scalar("u32")], "crate::resources::game_paths::mod_name(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_GetCurrentFps") => (Scalar("f32"), &[], "crate::game_time::fps()"),
            ("ScriptCore.GameUtils", "GameUtils_SetMemoryTrackingMode") => (Void, &[Scalar("u32")], "crate::runtime_stats::set_mode(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_GetCurrentMemoryUsage") => (Scalar("f32"), &[], "crate::runtime_stats::usage()"),
            ("ScriptCore.GameUtils", "GameUtils_IsSingleThreadedMode") => (Scalar("i8"), &[], "crate::runtime_stats::single_threaded()"),
            ("ScriptCore.GameUtils", "GameUtils_IsPreExistingInstallation") => (Scalar("i8"), &[], "0"),
            ("ScriptCore.GameUtils", "GameUtils_IsValidInstallation") => (Scalar("i8"), &[], "crate::game_locale::valid_installation()"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_GetCurrentGameGuid_Impl") => (Scalar("u64"), &[], "crate::save_handles::game_guid()"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_ResetSaveLocation_Impl") => (Void, &[], "crate::save_handles::reset_location()"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_GetCurrentSaveGameInfo_Impl") => (Scalar("u32"), &[], "crate::save_handles::current()"),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_GetLoadSaveFileInfoID_Impl") => (Pointer, &[Scalar("u32")], "crate::save_handles::identifier(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_DeleteSaveFileImpl") => (Scalar("i8"), &[AbiKind::WideString], "crate::save_changes::delete(unsafe { crate::wide_path(_arg0) })"),
            ("ScriptCore.GameUtils", "GameUtils_RenameSaveFileImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "crate::save_changes::change(unsafe { crate::wide_path(_arg0) },unsafe { crate::wide_path(_arg1) },false)"),
            ("ScriptCore.GameUtils", "GameUtils_CopySaveFileImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "crate::save_changes::change(unsafe { crate::wide_path(_arg0) },unsafe { crate::wide_path(_arg1) },true)"),
            ("ScriptCore.GameUtils", "GameUtils_IsSaveGameCorruptedByEP1") => (Scalar("i8"), &[AbiKind::WideString], "crate::save_changes::ep1(unsafe { crate::wide_path(_arg0) },false)"),
            ("ScriptCore.GameUtils", "GameUtils_FixSaveGameCorruptedByEP1") => (Scalar("i8"), &[AbiKind::WideString], "crate::save_changes::ep1(unsafe { crate::wide_path(_arg0) },true)"),
            ("ScriptCore.GameUtils", "GameUtils_GetGenericString") => (Pointer, &[Scalar("u32")], "crate::game_strings::get(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_SetGenericString") => (Scalar("i8"), &[Scalar("u32"), AbiKind::WideString], "crate::game_strings::set(_arg0,unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.GameUtils", "GameUtils_HasValidFilenameChars") => (Scalar("i8"), &[AbiKind::WideString], "crate::game_strings::filename(unsafe { crate::native::read_string(_arg0, usize::MAX) },false)"),
            ("ScriptCore.GameUtils", "GameUtils_IsValidFilename") => (Scalar("i8"), &[AbiKind::WideString], "crate::game_strings::filename(unsafe { crate::native::read_string(_arg0, usize::MAX) },true)"),
            ("ScriptCore.GameUtils", "GameUtils_CSVFileGetLabelsImpl") => (Pointer, &[Scalar("u32")], "crate::csv_reader::get(_arg0,true)"),
            ("ScriptCore.GameUtils", "GameUtils_CreateCSVFileImpl") => (Scalar("u32"), &[AbiKind::WideString], "crate::csv_reader::create(unsafe { crate::wide_path(_arg0) },false)"),
            ("ScriptCore.GameUtils", "GameUtils_CSVFileMoveNextImpl")
            | ("ScriptCore.GameUtils", "GameUtils_CSVFileMoveNext_ListImpl") => (Scalar("i8"), &[Scalar("u32")], "crate::csv_reader::step(_arg0,false)"),
            ("ScriptCore.GameUtils", "GameUtils_CSVFileSetToBeginImpl")
            | ("ScriptCore.GameUtils", "GameUtils_CSVFileSetToBegin_ListImpl") => (Scalar("i8"), &[Scalar("u32")], "crate::csv_reader::step(_arg0,true)"),
            ("ScriptCore.GameUtils", "GameUtils_CSVFileGetCurrentImpl")
            | ("ScriptCore.GameUtils", "GameUtils_CSVFileGetCurrent_ListImpl") => (Pointer, &[Scalar("u32")], "crate::csv_reader::get(_arg0,false)"),
            ("ScriptCore.GameUtils", "GameUtils_DeleteCSVFileImpl")
            | ("ScriptCore.GameUtils", "GameUtils_DeleteCSVFile_ListImpl") => (Void, &[Scalar("u32")], "crate::csv_reader::delete(_arg0)"),
            ("ScriptCore.GameUtils", "GameUtils_CreateCSVFile_ListImpl") => (Scalar("u32"), &[AbiKind::WideString], "crate::csv_reader::create(unsafe { crate::wide_path(_arg0) },true)"),
            ("ScriptCore.Audio", "Audio_EnableGroupImpl") => (Void, &[Scalar("u32"), Scalar("i32")], "crate::saved_native_reader::enable_sound_group(_arg0,(_arg1 as u8)!=0)"),
            ("ScriptCore.Audio", "Audio_PlayObjectGetSoundImpl") => (Scalar("u32"), &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::start_target_sound(_arg0,Some(_arg1),\"obj_get\",0,\"Audio_PlayObjectGetSoundImpl\")"),
            ("ScriptCore.Audio", "Audio_PlayObjectPutSoundImpl") => (Scalar("u32"), &[Scalar("u64"), Scalar("u64")], "crate::saved_native_reader::start_target_sound(_arg0,Some(_arg1),\"obj_put\",0,\"Audio_PlayObjectPutSoundImpl\")"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_EnableRegistryTelemetry") => (Void, &[Scalar("i32")], "crate::device_config::profile::telemetry::set(_arg0)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsRegistryTelemetryEnabled") => (Scalar("i8"), &[], "crate::device_config::profile::telemetry::enabled()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_ApplyOptions") => (Void, &[], "crate::device_config::profile::commit(true)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_SaveOptions") => (Void, &[], "crate::device_config::profile::commit(false)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetErrorCode") => (Scalar("u32"), &[], "crate::device_config::state::error()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetErrorLine") => (Scalar("i32"), &[], "crate::device_config::state::line()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetVideoCardLevel") => (Scalar("i32"), &[], "crate::device_config::state::card_level()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsCardRecognized") => (Scalar("i8"), &[], "crate::device_config::state::recognized()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsAASupported") => (Scalar("i8"), &[], "i8::from(crate::device_config::state::config(\"DisallowEdgeSmoothing\",0)==0)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsDriverOld") => (Scalar("i8"), &[], "i8::from(crate::device_config::state::config(\"ReportOldGraphicsDriver\",0)!=0)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetOptionDefault") => (Scalar("i8"), &[AbiKind::WideString, Pointer], "unsafe { crate::device_config::state::option(crate::wide_path(_arg0),_arg1,true) }"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_SetOption") => (Scalar("i8"), &[AbiKind::WideString, Scalar("u32")], "crate::device_config::state::set_option(unsafe { crate::wide_path(_arg0) },_arg1)"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_SetProperty") => (Void, &[AbiKind::WideString, Scalar("i32")], "crate::device_config::state::set_property(unsafe { crate::wide_path(_arg0) },_arg1)"),
            ("ScriptCore.GameUtils", "GameUtils_GetConfigValue") => (Scalar("i8"), &[AbiKind::WideString, Pointer], "unsafe { crate::device_config::state::config_word(crate::wide_path(_arg0),_arg1) }"),
            ("ScriptCore.GameUtils", "GameUtils_GetConfigStringValue") => (Pointer, &[AbiKind::WideString, AbiKind::WideString], "crate::device_config::state::config_text(unsafe { crate::wide_path(_arg0) },unsafe { crate::native::read_string(_arg1,usize::MAX) })"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetResolutionList") => (Pointer, &[], "crate::device_config::video::resolutions()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsCardSupported") => (Scalar("i8"), &[], "crate::device_config::video::supported()"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsMac") => (Scalar("i8"), &[], "i8::from(cfg!(target_os = \"macos\"))"),
            ("ScriptCore.DeviceConfig", "DeviceConfig_IsNewConfiguration") => (Scalar("i8"), &[], "crate::device_config::video::is_new()"),
            ("ScriptCore.CTProductModularObject", "CTProductModularObject_LoadImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16)], "crate::catalog_products::modular::load(_arg0.0)"),
            ("ScriptCore.CTProductModularObject", "CTProductModularObject_FreeImpl") => (Void, &[Scalar("u32")], "crate::catalog_products::modular::free(_arg0)"),
            ("ScriptCore.CTProductModularObject", "CTProductModularObject_GetModularObjectTypeImpl") => (Scalar("u16"), &[Scalar("u32")], "crate::catalog_products::modular::kind(_arg0)"),
            ("ScriptCore.CTProductModularObject", "CTProductModularObject_GetResourceKeysImpl") => (Scalar("i8"), &[Scalar("u32"), Pointer], "unsafe { crate::catalog_products::modular::keys(_arg0,_arg1) }"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetProductListImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::list(_arg0,None)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetProductSetImpl") => (Pointer, &[Scalar("u32"), Scalar("u32")], "crate::catalog_products::lists::list(_arg0,Some(_arg1))"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetDeckProductListByTypeImpl") => (Pointer, &[Scalar("u32"), Scalar("i32")], "crate::catalog_products::lists::special(3,_arg0,_arg1)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetRoofProductListImpl") => (Pointer, &[Scalar("i32")], "crate::catalog_products::lists::special(6,0,_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetTerrainProductListByCategoryImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::special(18,_arg0,0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetWallPatternPresetListByTypeImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::surface_presets(2,_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFloorPatternPresetListByTypeImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::surface_presets(1,_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetWallPatternProductListByTypeImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::surface_products(2,_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetFloorPatternProductListByTypeImpl") => (Pointer, &[Scalar("u32")], "crate::catalog_products::lists::surface_products(1,_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetProductCategoryImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32")], "crate::catalog_products::lists::category(_arg0,_arg1)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetObjectProductListFilteredImpl") => (Pointer, &[Scalar("u32"), Scalar("u32"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32")], "crate::catalog_products::lists::filtered(crate::catalog_products::lists::Filters { buy:_arg0,build:_arg1,functions:[_arg2,_arg3],room_types:_arg4,excluded_types:_arg5,rooms:_arg6,excluded_rooms:_arg7 })"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetPresetIdFromProductAndStringImpl") => (Scalar("u32"), &[Scalar("u32"), AbiKind::WideString, Scalar("i8")], "crate::catalog_products::presets::find(_arg0,unsafe {crate::native::read_string(_arg1,usize::MAX)},_arg2!=0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetPresetStringImpl") => (Pointer, &[Scalar("u32"), Scalar("u64"), Scalar("u32")], "crate::catalog_products::presets::get_string(_arg0, _arg1, _arg2)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetObjectProductPresetIdListImpl") => (Pointer, &[Scalar("u32"), Scalar("u64"), Scalar("u32")], "crate::catalog_products::presets::ids(_arg0, _arg1, _arg2)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetBuildModePriceScaleImpl") => (Scalar("f32"), &[], "crate::user_tools::PriceScale::Build.get()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetBuildModePriceScaleImpl") => (Void, &[Scalar("f32")], "crate::user_tools::PriceScale::Build.set(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetBuyModePriceScaleImpl") => (Scalar("f32"), &[], "crate::user_tools::PriceScale::Buy.get()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetBuyModePriceScaleImpl") => (Void, &[Scalar("f32")], "crate::user_tools::PriceScale::Buy.set(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetElectronicsPriceScaleImpl") => (Scalar("f32"), &[], "crate::user_tools::PriceScale::Electronics.get()"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_SetElectronicsPriceScaleImpl") => (Void, &[Scalar("f32")], "crate::user_tools::PriceScale::Electronics.set(_arg0)"),
            ("ScriptCore.UserToolUtils", "UserToolUtils_IsCatalogLoadedImpl") => (Scalar("i8"), &[], "i8::from(crate::catalog_products::loaded())"),
            ("ScriptCore.World", "World_GetCatalogRefundRateImpl") => (Scalar("f32"), &[], "crate::catalog_products::refund_rate()"),
            ("ScriptCore.World", "World_GetNumSpeedTreesImpl") => (Scalar("u32"), &[Scalar("u64")], "crate::saved_native_reader::plant_bounds::tree_count(_arg0)"),
            ("ScriptCore.World", "World_GetLotAdditionalPropertyValue") => (Scalar("f32"), &[Scalar("u64")], "crate::saved_native_reader::lot_state::additional(_arg0)"),
            ("ScriptCore.World", "World_GetEmptyLotWorth") => (Scalar("i32"), &[Scalar("u64")], "crate::saved_native_reader::lot_state::land::worth(_arg0)"),
            ("ScriptCore.World", "World_GetLotAddress") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::Address)"),
            ("ScriptCore.World", "World_GetLotDescription") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::Description)"),
            ("ScriptCore.World", "World_GetLotDescriptionKey") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::DescriptionKey)"),
            ("ScriptCore.World", "World_SetLotName") => (Void, &[Scalar("u64"), AbiKind::WideString], "crate::saved_native_reader::lot_state::set_name(_arg0, false, unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.World", "World_SetLotDescription") => (Void, &[Scalar("u64"), AbiKind::WideString], "crate::saved_native_reader::lot_state::set_name(_arg0, true, unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.World", "World_GetLotType") => (Scalar("i32"), &[Scalar("u64")], "crate::saved_native_reader::component_queries::lot_kind(_arg0, crate::saved_native_reader::component_queries::LotKindQuery::Class) as i32"),
            ("ScriptCore.World", "World_SetLotType") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::lot_state::set_class(_arg0, _arg1 as u32)"),
            ("ScriptCore.World", "World_SetResidentialLotSubType") => (Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::lot_state::set_subtype(_arg0, 0, _arg1)"),
            ("ScriptCore.World", "World_SetCommercialLotSubType") => (Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::lot_state::set_subtype(_arg0, 1, _arg1)"),
            ("ScriptCore.World", "World_SetLotBuildBuyEnabledFlag") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::lot_state::set_build_buy(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_MarkLotWorthDirty") => (Void, &[Scalar("u64")], "crate::saved_native_reader::lot_state::mark_worth_dirty(_arg0)"),
            ("ScriptCore.World", "World_IsDarkLotRenderingEnabled") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::lot_state::oh_dark_lot_v1(_arg0)"),
            ("ScriptCore.World", "World_SetDarkLotRendering") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::lot_state::set_dark(_arg0, _arg1 != 0)"),
            ("ScriptCore.World", "World_ObjectSetCustomLightRig") => (Void, &[Scalar("u64"), AbiKind::WideString], "crate::saved_native_reader::light_rigs::assign(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) })"),
            ("ScriptCore.World", "World_GetUpdateLightRigsImpl") => (Scalar("i8"), &[], "i8::from(crate::saved_native_reader::light_rigs::enabled())"),
            ("ScriptCore.World", "World_SetUpdateLightRigsImpl") => (Void, &[Scalar("i8")], "crate::saved_native_reader::light_rigs::enable(_arg0 != 0)"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetHighlightModeImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::sim_builder::picking::mode(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetHighlightIndexImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::sim_builder::picking::index(_arg0, false, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetSelectionIndexImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::sim_builder::picking::index(_arg0, true, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetBodyTypeAndRegionFromPickDataImpl") => (Void, &[Scalar("u32"), Scalar("i32"), Pointer, Pointer], "unsafe { crate::sim_builder::picking::decode(_arg0, _arg1, _arg2, _arg3) };"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetPickDataFromBodyTypeAndRegionImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("i32"), Scalar("i32")], "crate::sim_builder::picking::encode(_arg0, _arg1, _arg2)"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderApplyBoneDeltasImpl") => (Void, &[Scalar("u32")], "crate::sim_builder::model::apply_deltas(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderAttachToSceneObjectImpl") => (Void, &[Scalar("u32"), Scalar("u64")], "crate::sim_builder::model::attach(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetupCASRoomObjectImpl") => (Void, &[Scalar("u32"), Scalar("u64")], "crate::saved_native_reader::cas_scene::room(_arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimsVisibleInCASImpl") => (Void, &[Scalar("i8")], "crate::saved_native_reader::cas_scene::visible(_arg0 != 0);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetNumBonesImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::sim_builder::bones::count(_arg0)"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetBoneDeltaImpl") => (Pointer, &[Scalar("u32"), Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::sim_builder::bones::query(_arg0, _arg1, _arg2, _arg3, _arg4) }"),
            ("ScriptCore.CASUtils", "CASUtils_SetModelInGameObjectImpl") => (Void, &[Scalar("u32"), Scalar("u64")], "crate::saved_native_reader::component_queries::outfit::set_model(_arg0, _arg1, None);"),
            ("ScriptCore.CASUtils", "CASUtils_SetModelInGameObjectDelayedImpl") => (Void, &[Scalar("u32"), Scalar("u64"), Pointer], "crate::saved_native_reader::component_queries::outfit::set_model(_arg0, _arg1, Some(_arg2));"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderBuildModelImpl") => (Void, &[Scalar("u32"), Scalar("i32"), Pointer], "crate::sim_builder::model::build(_arg0, _arg1, _arg2);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderProcessModelImpl") => (Void, &[Scalar("u32"), Pointer], "crate::sim_builder::model::process(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetModelHandleImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::sim_builder::model::get_handle(_arg0)"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderCachePartImpl") => (Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16)], "i8::from(crate::sim_builder::part_cache::cache(_arg0, _arg1.0))"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderUncachePartImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(16)], "crate::sim_builder::part_cache::uncache(_arg0, _arg1.0);"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetPartCompositorImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(16), Scalar("u32"), Scalar("i8"), Scalar("u32"), Pointer, Pointer], "unsafe { crate::save_stream_bridge::buffers::with_bytes(_arg5, |data| crate::sim_builder::apply_preset::set_compositor(_arg0, _arg1.0, _arg2, _arg3 != 0, _arg4, data)) };"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetPatternKeyImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), AbiKind::Aggregate(16), Scalar("u32"), Pointer], "NativeAggregate16(crate::sim_builder::apply_preset::pattern_key(_arg0, _arg1.0, _arg2))"),
            ("ScriptCore.CASUtils", "CASUtils_CompareCompositeTattooPresets") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "i8::from(crate::tattoo::compare(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::read_string(_arg1, usize::MAX) }))"),
            ("ScriptCore.CASUtils", "CASUtils_DesignPresetMergeTattooTemplates") => (Pointer, &[AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, AbiKind::WideString], "crate::tattoo::merge(unsafe { crate::native::read_string(_arg0, usize::MAX) }, [unsafe { crate::native::read_string(_arg1, usize::MAX) }, unsafe { crate::native::read_string(_arg2, usize::MAX) }, unsafe { crate::native::read_string(_arg3, usize::MAX) }, unsafe { crate::native::read_string(_arg4, usize::MAX) }, unsafe { crate::native::read_string(_arg5, usize::MAX) }])"),
            ("ScriptCore.CASUtils", "CASUtils_DesignPresetExtractTattooTemplate") => (Pointer, &[AbiKind::WideString, AbiKind::WideString, Scalar("u32")], "crate::tattoo::extract(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::read_string(_arg1, usize::MAX) }, _arg2)"),
            ("ScriptCore.CASUtils", "CASUtils_GetTattooTemplateIndex") => (Scalar("i32"), &[AbiKind::WideString, AbiKind::WideString, Scalar("i8")], "crate::tattoo::index(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::read_string(_arg1, usize::MAX) }, _arg2 != 0)"),
            ("ScriptCore.CASUtils", "CASUtils_ExtractTattooDimensions") => (Pointer, &[AbiKind::WideString, Scalar("i8")], "crate::tattoo::dimensions(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1 != 0)"),
            ("ScriptCore.CASUtils", "CASUtils_InjectTattooDimensions") => (Pointer, &[AbiKind::WideString, Pointer], "crate::tattoo::set_dimensions(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::float_array(_arg1) }.flatten())"),
            ("ScriptCore.CASUtils", "CASUtils_ExtractTattooColors") => (Pointer, &[AbiKind::WideString, Scalar("u32")], "crate::tattoo::colors(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1)"),
            ("ScriptCore.CASUtils", "CASUtils_InjectTattooColors") => (Pointer, &[AbiKind::WideString, Pointer, Scalar("u32")], "crate::tattoo::set_colors(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::tattoo_colors(_arg1) }, _arg2)"),
            ("ScriptCore.CASUtils", "CASUtils_ExtractTattooOpacity") => (Scalar("u32"), &[AbiKind::WideString], "crate::tattoo::opacity(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CASUtils", "CASUtils_InjectTattooOpacity") => (Pointer, &[AbiKind::WideString, Scalar("u32")], "crate::tattoo::set_opacity(unsafe { crate::native::read_string(_arg0, usize::MAX) }, _arg1)"),
            ("ScriptCore.CASUtils", "CASUtils_ExtractEnabledLayerIndices") => (Pointer, &[AbiKind::WideString], "crate::tattoo::enabled_layers(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CASUtils", "CASUtils_DesignPresetCompareImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "i8::from(oh_formats::objd::design_presets_equal(unsafe { crate::native::read_string(_arg0, usize::MAX) }.as_deref(), unsafe { crate::native::read_string(_arg1, usize::MAX) }.as_deref()))"),
            ("ScriptCore.CASUtils", "CASUtils_ExtractEyebrowColorImpl") => (Pointer, &[AbiKind::WideString], "crate::hair_color::extract_eyebrow(unsafe { crate::native::read_string(_arg0, usize::MAX) })"),
            ("ScriptCore.CASUtils", "CASUtils_InjectEyebrowColorImpl") => (Pointer, &[Scalar("u32"), AbiKind::Aggregate(72), AbiKind::WideString, Scalar("u32")], "crate::hair_color::inject_eyebrow(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) }, _arg3)"),
            ("ScriptCore.CASUtils", "CASUtils_DesignPresetReplaceHairColorsImpl") => (Pointer, &[AbiKind::WideString, Pointer], "crate::hair_color::replace(unsafe { crate::native::read_string(_arg0, usize::MAX) }, unsafe { crate::native::color_words(_arg1) })"),
            // The retail editor save methods have no output apart from cleared keys. User outfits use a separate writer.
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSavePartPresetImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(16), AbiKind::WideString, AbiKind::WideString], "{}"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSaveCompoundBlendImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), Scalar("u32"), AbiKind::WideString], "NativeAggregate16([0; 16])"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSaveOutfitImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), AbiKind::WideString, Scalar("i8"), Scalar("u64")], "NativeAggregate16([0; 16])"),
            // The 1.67.2 skin preset writer always clears the returned key without storing a resource.
            ("ScriptCore.CASUtils", "CASUtils_GetSkinTonePresetImpl") => (AbiKind::Aggregate(48), &[AbiKind::Aggregate(16)], "NativeAggregate48(crate::resources::skin::preset(_arg0.0))"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSaveSkinTonePresetImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), AbiKind::WideString], "NativeAggregate16([0; 16])"),
            ("ScriptCore.CASUtils", "CASUtils_GetNumSkinColorsImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("u32")], "crate::resources::skin::count(_arg0.0, _arg1)"),
            ("ScriptCore.CASUtils", "CASUtils_GetSkinColorGeneticImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16), Scalar("u32"), Scalar("u32")], "i8::from(crate::resources::skin::genetic(_arg0.0, _arg1, _arg2))"),
            ("ScriptCore.CASUtils", "CASUtils_GetSkinColorDominantImpl") => (Scalar("i8"), &[AbiKind::Aggregate(16)], "i8::from(crate::resources::skin::dominant(_arg0.0))"),
            ("ScriptCore.CASUtils", "CASUtils_GetSkinToneRampKeyImpl") => (AbiKind::Aggregate(16), &[AbiKind::Aggregate(16)], "NativeAggregate16(crate::resources::skin::ramp(_arg0.0))"),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetSkinToneRampKeyImpl") => (AbiKind::Aggregate(16), &[Scalar("u32")], "NativeAggregate16(crate::sim_builder::skin_ramp(_arg0))"),
            ("ScriptCore.CASUtils", "CASUtils_GetDefaultThumbnailCASPartKeyImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "NativeAggregate16(crate::resources::thumbnail_cas_part(_arg0, _arg1, _arg2))"),
            ("ScriptCore.CASUtils", "CASUtils_PartDataGetNameImpl") => (Pointer, &[AbiKind::Aggregate(16)], "crate::resources::part_data::name(_arg0.0)"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetPartPresetImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(16), AbiKind::WideString], "crate::resources::outfit::set_preset(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) });"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetNumCurlsImpl") => (Void, &[Scalar("u32"), Scalar("f32")], "crate::resources::outfit::set_curls(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetCurlPixelRadiusImpl") => (Void, &[Scalar("u32"), Scalar("f32")], "crate::resources::outfit::set_curl_radius(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetFurMapImpl") => (Void, &[Scalar("u32"), AbiKind::Aggregate(16)], "crate::resources::outfit::set_fur_map(_arg0, _arg1.0);"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchCreateImpl") => (Scalar("u32"), &[], "crate::cas_text_search::create()"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchFreeImpl") => (Void, &[Scalar("u32")], "crate::cas_text_search::free(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchAddKeywordImpl") => (Void, &[Scalar("u32"), AbiKind::WideString, AbiKind::Aggregate(16)], "crate::cas_text_search::add(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) }, _arg2.0);"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchStartSearchImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("i8"), AbiKind::WideString], "crate::cas_text_search::start(_arg0, _arg1 != 0, unsafe { crate::native::read_string(_arg2, usize::MAX) })"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchEndSearchImpl") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::cas_text_search::end(_arg0, _arg1);"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchSearchImpl") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Scalar("f32")], "crate::cas_text_search::search(_arg0, _arg1, _arg2)"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchCountResultsImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32")], "crate::cas_text_search::count(_arg0, _arg1, false)"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchCountKeywordResultsImpl") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32")], "crate::cas_text_search::count(_arg0, _arg1, true)"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchLookupResultImpl") => (AbiKind::Aggregate(72), &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "NativeAggregate72(crate::cas_text_search::part(_arg0, _arg1, _arg2))"),
            ("ScriptCore.CASUtils", "CASUtils_TextSearchLookupKeywordResultImpl") => (Pointer, &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::cas_text_search::keyword(_arg0, _arg1, _arg2)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitLoadImpl") => (Scalar("u32"), &[AbiKind::Aggregate(16)], "crate::blend_unit::load(_arg0.0)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitFreeImpl") => (Void, &[Scalar("u32")], "crate::blend_unit::free(_arg0);"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetLocalizationKeyImpl") => (Scalar("u64"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| u.localization)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitIsBidirectionalImpl") => (Scalar("i8"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| i8::from(u.bidirectional))"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetNumBlendKeysImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| u.keys.len() as u32)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetRegionImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| u.region)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetCategoryImpl") => (Scalar("u32"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| u.category)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetSortIndexImpl") => (Scalar("i32"), &[Scalar("u32")], "crate::blend_unit::get(_arg0, |u| u.sort_index)"),
            ("ScriptCore.CASUtils", "CASUtils_BlendUnitGetBlendKeyAtIndexImpl") => (AbiKind::Aggregate(16), &[Scalar("u32"), Scalar("u32")], "NativeAggregate16(crate::blend_unit::key(_arg0, _arg1))"),
            // The array form accepts the GUID buffer but does not filter by it.
            ("ScriptCore.World", "World_FindPlacesOnRoad") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer, Scalar("u32"), Scalar("u32"), Scalar("f32"), Pointer, Pointer], "unsafe { crate::saved_native_reader::road_places::arrays(_arg0, _arg2, _arg3, _arg4, _arg5, _arg6, _arg7) }"),
            ("ScriptCore.World", "World_GetAllPondIds") => (Scalar("i8"), &[Scalar("u64"), Pointer], "unsafe { crate::saved_native_reader::ponds::publish_array(_arg0, _arg1, crate::saved_native_reader::ponds::oh_world_pond_ids) }"),
            ("ScriptCore.World", "World_FindPondRepresentativePositions") => (Scalar("i8"), &[Scalar("u64"), Pointer], "unsafe { crate::saved_native_reader::ponds::publish_array(_arg0, _arg1, crate::saved_native_reader::ponds::oh_world_pond_positions) }"),
            ("ScriptCore.World", "World_GetRainPuddlesOnLotImpl") => (Scalar("i8"), &[Scalar("u64"), Pointer], "unsafe { crate::saved_native_reader::ponds::publish_array(_arg0, _arg1, crate::saved_native_reader::puddles::oh_world_rain_puddles) }"),
            ("ScriptCore.World", "World_ArePointsInSameBodyOfWater") => (Scalar("i8"), &[AbiKind::Aggregate(12), AbiKind::Aggregate(12)], "i8::from(crate::saved_native_reader::ponds::same_water_body(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0)))"),
            ("ScriptCore.World", "World_ObjectSetOpacityTransition") => (Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::update_appearance(_arg0, Some(oh_world::native_objects::appearance::Command::OpacityTransition { start: _arg1, duration: _arg2, target: _arg3 }), \"World_ObjectSetOpacityTransition\");"),
            ("ScriptCore.World", "World_ObjectSetDoNotDrawModel") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::set_model_suppressed(_arg0, _arg1 as u8 != 0);"),
            ("ScriptCore.World", "World_ObjectSetCurrentLotFlag") => (Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::set_model_current_lot(_arg0, _arg1 as u8 != 0);"),
            ("ScriptCore.Route", "Route_FindObstaclesForSimAlongRoute") => (Pointer, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::find_route_obstacles(_arg0, _arg1)"),
            ("ScriptCore.Route", "Route_SetAGS") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::set_route_profile(_arg0, _arg1);"),
            ("ScriptCore.RouteManager", "RouteManager_SetPortalAgeGenderFlags") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::set_portal_permissions(_arg0, _arg1)"),
            ("ScriptCore.RouteManager", "RouteManager_IsStairObject") => (Scalar("i8"), &[Scalar("u64")], "i8::from(crate::saved_native_reader::is_stair_object(_arg0))"),
            ("ScriptCore.Route", "Route_GetObstructionAtWorldOrLotPoint") => (Scalar("u64"), &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("f32")], "crate::saved_native_reader::obstruction_at_world_or_lot_point(_arg0, [_arg1, _arg2, _arg3])"),
            ("ScriptCore.Route", "Route_SetLockKeys") => (Void, &[Scalar("u32"), Pointer], "crate::route_lock_bridge::set_keys(unsafe { crate::native::object_ids(_arg1) }, \"Route_SetLockKeys\", |keys| crate::saved_native_reader::set_route_lock_keys(_arg0, keys));"),
            ("ScriptCore.RouteManager", "RouteManager_FootprintSetLockKeys") => (Void, &[Scalar("u64"), Scalar("u32"), Pointer], "crate::route_lock_bridge::set_keys(unsafe { crate::native::object_ids(_arg2) }, \"RouteManager_FootprintSetLockKeys\", |keys| crate::saved_native_reader::set_footprint_lock_keys(_arg0, _arg1, keys));"),
            ("ScriptCore.Route", "Route_Replace") => (Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::route_lists::replace(_arg0, _arg1, _arg2);"),
            ("ScriptCore.Route", "Route_Append") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::route_lists::append(_arg0, _arg1, _arg2 != 0) as u32"),
            ("ScriptCore.Route", "Route_SelfIntersectionTest") => (Scalar("i32"), &[Scalar("u32")], "crate::saved_native_reader::with_route(_arg0, |route| route.self_intersects()).unwrap_or_default() as i32"),
            ("ScriptCore.Route", "Route_SubdividePathsWithSelfIntersections") => (Void, &[Scalar("u32")], "crate::saved_native_reader::route_lists::subdivide(_arg0);"),
            ("ScriptCore.Route", "Route_Split") => (Scalar("u32"), &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::edit_route_segment(_arg0, crate::saved_routes::paths::Edit::Split(_arg1))"),
            ("ScriptCore.Route", "Route_AppendSegment") => (Scalar("u32"), &[Scalar("u32"), AbiKind::Aggregate(12)], "crate::saved_native_reader::edit_route_segment(_arg0, crate::saved_routes::paths::Edit::Append(crate::native::read_vector3(_arg1.0)))"),
            ("ScriptCore.Route", "Route_Merge") => (Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::edit_route_segment(_arg0, crate::saved_routes::paths::Edit::Merge(_arg1, _arg2));"),
            ("ScriptCore.Route", "Route_Truncate") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::edit_route_segment(_arg0, crate::saved_routes::paths::Edit::Truncate(_arg1));"),
            ("ScriptCore.Route", "Route_Tesselate") => (Void, &[Scalar("u32"), Scalar("f32")], "crate::saved_native_reader::edit_route_segment(_arg0, crate::saved_routes::paths::Edit::Tessellate(_arg1));"),
            ("ScriptCore.Route", "Route_InsertCustomPathAtIndex") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer, Scalar("i8"), Scalar("i8"), Scalar("u32")], "i8::from(crate::saved_native_reader::route_lists::custom(_arg0, _arg1, unsafe { crate::native::float_array(_arg2) }.flatten(), _arg3 != 0, _arg4 != 0, _arg5))"),
            ("ScriptCore.Route", "Route_InsertPortalSubPathAtIndex") => (Scalar("i32"), &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(8)], "i32::from(crate::saved_native_reader::route_lists::portal(_arg0, _arg1, u64::from_le_bytes(_arg2.0)))"),
            ("ScriptCore.Route", "Route_InsertRouteSubPathsAtIndex") => (Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::route_lists::insert(_arg0, _arg1, _arg2);"),
            ("ScriptCore.Route", "Route_SubstitutePathsFromRoute") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32")], "i8::from(crate::saved_native_reader::route_lists::substitute(_arg0, _arg1))"),
            ("ScriptCore.RouteManager", "RouteManager_CanTransitionWalkstyle") => (Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Scalar("u32")], "i8::from(crate::saved_native_reader::can_transition_walkstyle(_arg0, _arg1, _arg2))"),
            ("ScriptCore.RouteManager", "RouteManager_IsObjectRouting") => (Scalar("i8"), &[Scalar("u64"), Pointer, Pointer], "unsafe { crate::native::write_routing_motion(_arg0, _arg1, _arg2) }"),
            // Both companion arrays use the counted input marshaler.
            ("ScriptCore.Route", "Route_BeginFollowingRouteAnimationSpecMult") => (Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16), Pointer, Pointer, Scalar("i8"), Scalar("u32")], "i8::from(crate::saved_native_reader::start_route_group(_arg0, _arg1.0, unsafe { crate::native::route_members(_arg2, _arg3) }, _arg4 != 0, _arg5))"),
            ("ScriptCore.Route", "Route_UpdateRouteAnimationSpecMult") => (Void, &[Scalar("u32"), Scalar("u64"), AbiKind::Aggregate(16), Pointer, Pointer], "crate::saved_native_reader::update_route_group(_arg0, _arg2.0, unsafe { crate::native::route_members(_arg3, _arg4) });"),
            // Updates use the follower stored in the route, including when the redundant GUID differs.
            ("ScriptCore.Route", "Route_UpdateRouteAnimationSpec") => (Void, &[Scalar("u32"), Scalar("u64"), AbiKind::Aggregate(16)], "crate::saved_native_reader::update_route_spec(_arg0, _arg2.0);"),
            ("ScriptCore.RouteManager", "RouteManager_SetAvoidanceFieldForSnorkeling") => (Void, &[Scalar("u64")], "crate::saved_native_reader::route_avoidance::snorkel(_arg0, true);"),
            ("ScriptCore.RouteManager", "RouteManager_ResetAvoidanceFieldForSnorkeling") => (Void, &[Scalar("u64")], "crate::saved_native_reader::route_avoidance::snorkel(_arg0, false);"),
            ("ScriptCore.RouteManager", "RouteManager_InitShutdownPairedAvoidance") => (Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::route_avoidance::pair(_arg0, _arg1, _arg2, _arg3 != 0);"),
            ("ScriptCore.RouteManager", "RouteManager_SetSteeringOption") => (Void, &[Scalar("u64"), Scalar("u32"), Scalar("i8")], "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::SteeringOption(_arg1, _arg2 != 0));"),
            ("ScriptCore.RouteManager", "RouteManager_SetAvoidanceFieldRangeScale") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::AvoidanceRange(_arg1));"),
            ("ScriptCore.RouteManager", "RouteManager_SetAvoidanceFieldSmoothing") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::AvoidanceSmoothing(_arg1));"),
            ("ScriptCore.RouteManager", "RouteManager_SetAvoidanceFieldUseAdvancedAvoidance") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::AdvancedAvoidance(_arg1 != 0));"),
            ("ScriptCore.RouteManager", "RouteManager_SetShouldHandleObstructionsEncountered") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::HandleObstructions(_arg1 != 0));"),
            ("ScriptCore.RouteManager", "RouteManager_GetFootBoundaryRectForAgeSpecies") => (AbiKind::Aggregate(16), &[Scalar("u32")], "NativeAggregate16(crate::resources::foot_boundary_rect(_arg0))"),
            ("ScriptCore.RouteManager", "RouteManager_SetRoutingDisplayOption") => (Void, &[Scalar("u32"), Scalar("u32")], "crate::saved_native_reader::route_display::set(_arg0, _arg1);"),
            ("ScriptCore.RouteManager", "RouteManager_GetRoutingDisplayOption") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::route_display::get(_arg0)"),
            ("ScriptCore.Route", "Route_GetNumInterestPoints") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::with_route(_arg0, |r| r.interest_count()).unwrap_or(0)"),
            ("ScriptCore.Route", "Route_GetInterestPointAtIndex") => (AbiKind::Aggregate(64), &[Scalar("u32"), Scalar("u32")], "NativeAggregate64(crate::saved_native_reader::with_route(_arg0, |r| r.interest_point(_arg1)).unwrap_or([0; 64]))"),
            ("ScriptCore.Route", "Route_SetPathData") => (Void, &[Scalar("u32"), Pointer], "unsafe { crate::native::set_route_path_data(_arg0, _arg1) };"),
            ("ScriptCore.Route", "Route_SetPathEndOrientation") => (Void, &[Scalar("u32"), Scalar("u32"), AbiKind::Aggregate(64)], "crate::saved_native_reader::set_path_end_orientation(_arg0, _arg1, _arg2.0);"),
            ("ScriptCore.Route", "Route_Clone") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::create_routes::copy(_arg0, true)"),
            ("ScriptCore.Route", "Route_CreateRouteWithSameGoal") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::create_routes::copy(_arg0, false)"),
            ("ScriptCore.Route", "Route_ClearRoutePaths") => (Void, &[Scalar("u32")], "let _ = crate::saved_native_reader::with_route(_arg0, |r| r.clear_paths());"),
            ("ScriptCore.Route", "Route_AddObjectToIgnoreForRouteEndTurn") => (Void, &[Scalar("u32"), Scalar("u64")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.add_end_turn_ignore(_arg1));"),
            ("ScriptCore.Route", "Route_ClearObjectToIgnoreForRouteEndTurn") => (Void, &[Scalar("u32")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.clear_end_turn_ignore());"),
            ("ScriptCore.Route", "Route_RemoveObjectToIgnoreForRoute") => (Void, &[Scalar("u32"), Scalar("u64")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.remove_ignored_object(_arg1, false));"),
            ("ScriptCore.Route", "Route_RemoveObjectToIgnoreForRouteEndTurn") => (Void, &[Scalar("u32"), Scalar("u64")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.remove_ignored_object(_arg1, true));"),
            ("ScriptCore.Route", "Route_RemoveObjectFromForbiddenPortalList") => (Void, &[Scalar("u32"), Scalar("u64")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.allow_portal(_arg1));"),
            ("ScriptCore.Route", "Route_SetPreferredPortal") => (Void, &[Scalar("u32"), Scalar("u64")], "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.set_preferred_portal(_arg1));"),
            ("ScriptCore.Route", "Route_GetObjectsToIgnoreForRoute") => (Pointer, &[Scalar("u32")], "crate::saved_routes::ignored_objects(_arg0, false)"),
            ("ScriptCore.Route", "Route_GetObjectsToIgnoreForRouteEndTurn") => (Pointer, &[Scalar("u32")], "crate::saved_routes::ignored_objects(_arg0, true)"),
            ("ScriptCore.RouteEvent", "RouteEvent_CreateRouteEvent") => (Scalar("u32"), &[], "crate::saved_native_reader::route_events::create()"),
            ("ScriptCore.RouteEvent", "RouteEvent_DestroyRouteEvent") => (Void, &[Scalar("u32")], "crate::saved_native_reader::route_events::destroy(_arg0);"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventType") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| u32::from(e.kind)).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventDistanceRemaining") => (Scalar("f32"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.remaining).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventDistanceTravelled") => (Scalar("f32"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.travelled).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetObjectID") => (Scalar("u64"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.object).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetData") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.data[0]).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetData2") => (Scalar("u32"), &[Scalar("u32")], "crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.data[1]).unwrap_or_default()"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventPosition") => (Scalar("u32"), &[Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::route_event_bridge::write_coordinates(crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.position), [_arg1, _arg2, _arg3]) }"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventSource") => (Scalar("u32"), &[Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::route_event_bridge::write_coordinates(crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.source), [_arg1, _arg2, _arg3]) }"),
            ("ScriptCore.RouteEvent", "RouteEvent_GetRouteEventDirection") => (Scalar("u32"), &[Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::route_event_bridge::write_coordinates(crate::saved_native_reader::route_events::lookup(_arg0).map(|e| e.direction), [_arg1, _arg2, _arg3]) }"),
            ("ScriptCore.StreamHost", "StreamHost_WriteStringUTF8") => (Scalar("i32"), &[Scalar("u32"), AbiKind::BString], "unsafe { crate::save_stream_bridge::write_string(_arg0, _arg1) }"),
            ("ScriptCore.StreamHost", "StreamHost_WriteCharUTF8") => (Scalar("i32"), &[Scalar("u32"), Scalar("u16")], "crate::save_stream::utf8::write_one(_arg0, _arg1)"),
            ("ScriptCore.StreamHost", "StreamHost_ReadCharArrayUTF8") => (Scalar("i32"), &[Scalar("u32"), Pointer, Scalar("i32"), Scalar("i32")], "unsafe { crate::save_stream_bridge::buffers::read_chars(_arg0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.StreamHost", "StreamHost_WriteCharArrayUTF8") => (Scalar("i32"), &[Scalar("u32"), Pointer, Scalar("i32"), Scalar("i32")], "unsafe { crate::save_stream_bridge::buffers::write_chars(_arg0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.StreamHost", "StreamHost_Create") => (Scalar("u32"), &[], "crate::save_stream::memory::create(None)"),
            ("ScriptCore.StreamHost", "StreamHost_CreateFromBuffer") => (Scalar("u32"), &[Pointer], "unsafe { crate::save_stream_bridge::buffers::create(_arg0) }"),
            ("ScriptCore.StreamHost", "StreamHost_CopyStream") => (Scalar("i32"), &[Scalar("u32"), Scalar("u32")], "crate::save_stream::memory::copy(_arg0, _arg1)"),
            ("ScriptCore.StreamHost", "StreamHost_ToArray") => (Pointer, &[Scalar("u32")], "crate::save_stream_bridge::buffers::to_array(_arg0)"),
            ("ScriptCore.StreamHost", "StreamHost_ReadByteArray") => (Scalar("i32"), &[Scalar("u32"), Pointer, Scalar("i32"), Scalar("i32")], "unsafe { crate::save_stream_bridge::buffers::read_bytes(_arg0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.StreamHost", "StreamHost_WriteByteArray") => (Scalar("i32"), &[Scalar("u32"), Pointer, Scalar("i32"), Scalar("i32")], "unsafe { crate::save_stream_bridge::buffers::write_bytes(_arg0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.StreamHost", "StreamHost_WriteInt") => (Scalar("i32"), &[Scalar("u32"), Scalar("i32"), Scalar("i32")], "crate::save_stream::memory::write_int(_arg0, _arg1, _arg2)"),
            ("ScriptCore.StreamHost", "StreamHost_WriteInt64") => (Scalar("i32"), &[Scalar("u32"), Scalar("i64")], "crate::save_stream::memory::write(_arg0, &_arg1.to_le_bytes())"),
            ("ScriptCore.StreamHost", "StreamHost_WriteFloat") => (Scalar("i32"), &[Scalar("u32"), Scalar("f32")], "crate::save_stream::memory::write(_arg0, &_arg1.to_le_bytes())"),
            ("ScriptCore.StreamHost", "StreamHost_WriteDouble") => (Scalar("i32"), &[Scalar("u32"), Scalar("f64")], "crate::save_stream::memory::write(_arg0, &_arg1.to_le_bytes())"),
            ("ScriptCore.StreamHost", "StreamHost_WriteDecimal") => (Scalar("i32"), &[Scalar("u32"), AbiKind::Aggregate(16)], "crate::save_stream::memory::write_decimal(_arg0, _arg1.0)"),
            ("ScriptCore.StreamHost", "StreamHost_ReadDecimal") => (Scalar("i32"), &[Scalar("u32"), Pointer], "crate::save_stream_bridge::buffers::read_decimal(_arg0, _arg1)"),
            // Placement errors and obstruction IDs are returned in separate 64-bit arrays.
            ("ScriptCore.World", "World_TestObjectPlacementPE") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::saved_native_reader::placement_pqi::diagnose(\"World_TestObjectPlacementPE\", _arg0, _arg1, std::ptr::null(), _arg2, std::ptr::null(), crate::saved_native_reader::placement_pqi::errors::Outputs::new(_arg3, _arg4, _arg5, _arg6, true)) }"),
            ("ScriptCore.World", "World_TestObjectPlacementPQE") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer, Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::saved_native_reader::placement_pqi::diagnose(\"World_TestObjectPlacementPQE\", _arg0, _arg1, std::ptr::null(), _arg2, _arg3, crate::saved_native_reader::placement_pqi::errors::Outputs::new(_arg4, _arg5, _arg6, _arg7, false)) }"),
            ("ScriptCore.World", "World_TestObjectPlacementPQEI") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer, Pointer, Scalar("u32"), Pointer, Pointer, Pointer], "unsafe { crate::saved_native_reader::placement_pqi::diagnose(\"World_TestObjectPlacementPQEI\", _arg0, _arg1, _arg2, _arg3, _arg4, crate::saved_native_reader::placement_pqi::errors::Outputs::new(_arg5, _arg6, _arg7, _arg8, false)) }"),
            // These overloads use the current orientation or an explicit quaternion, without exclusions.
            ("ScriptCore.World", "World_TestObjectPlacementP") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer], "unsafe { crate::saved_native_reader::placement_pqi::pose(\"World_TestObjectPlacementP\", _arg0, _arg1, std::ptr::null(), _arg2, std::ptr::null()) }"),
            ("ScriptCore.World", "World_TestObjectPlacementPQ") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer], "unsafe { crate::saved_native_reader::placement_pqi::pose(\"World_TestObjectPlacementPQ\", _arg0, _arg1, std::ptr::null(), _arg2, _arg3) }"),
            ("ScriptCore.World", "World_ObjectFootprintContainsPoint") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(12)], "crate::saved_native_reader::footprints::contains::point(_arg0, _arg1, crate::native::read_vector3(_arg2.0))"),
            ("ScriptCore.World", "World_ObjectFootprintContainsPoints") => (Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer], "unsafe { crate::saved_native_reader::footprints::contains::points(_arg0, _arg1, _arg2, _arg3) }"),
            ("ScriptCore.World", "World_ObjectGetFootprintNameHashes") => (Pointer, &[Scalar("u64")], "crate::saved_native_reader::footprints::contains::names(_arg0)"),
            ("ScriptCore.World", "World_ObjectResetBindPose") => (Void, &[Scalar("u64")], "crate::saved_native_reader::component_queries::reset_bind_pose(_arg0, false);"),
            ("ScriptCore.World", "World_ObjectResetBindPoseWithRotation") => (Void, &[Scalar("u64")], "crate::saved_native_reader::component_queries::reset_bind_pose(_arg0, true);"),
            ("ScriptCore.Animation", "Animation_EnableDisableLargeAnimalEvalNode") => (Void, &[Scalar("u64"), Scalar("i8")], "crate::saved_native_reader::component_queries::large_animal_node(_arg0, _arg1 != 0);"),
            ("ScriptCore.World", "World_ObjectGetPlacementMode") => (Scalar("u32"), &[Scalar("u64")], "crate::saved_native_reader::wall_placement::mode(_arg0)"),
            ("ScriptCore.World", "World_ObjectSetPlacementMode") => (Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::wall_placement::set_mode(_arg0, _arg1);"),
            ("ScriptCore.World", "World_ObjectGetElevationOffset") => (Scalar("f32"), &[Scalar("u64")], "crate::saved_native_reader::wall_placement::elevation(_arg0)"),
            ("ScriptCore.World", "World_ObjectSetElevationOffset") => (Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::wall_placement::set_elevation(_arg0, _arg1);"),
            ("ScriptCore.World", "World_ObjectCanBeMovedUpAndDownOnWall") => (Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::wall_placement::can_move(_arg0)"),
            ("ScriptCore.World", "World_ObjectGetProductKey") => (AbiKind::Aggregate(16), &[Scalar("u64")], "NativeAggregate16(crate::saved_native_reader::object_resource_key(_arg0))"),
            ("ScriptCore.World", "World_ObjectSetModelKey") => (Void, &[Scalar("u64"), AbiKind::Aggregate(16)], "crate::saved_native_reader::object_set_model_key(_arg0, crate::resources::managed_key(_arg1.0));"),
            ("ScriptCore.Objects", "Objects_SetTransform") => (Void, &[Scalar("u64"), AbiKind::Aggregate(64)], "crate::saved_native_reader::set_object_transform(_arg0, _arg1.0);"),
            ("ScriptCore.Objects", "Objects_GetBoundingBox") => (AbiKind::Aggregate(24), &[Scalar("u64")], "NativeAggregate24(crate::saved_native_reader::map_tag::object_box(_arg0))"),
            // Containment queries leave the occupancy and animation flags alone.
            ("ScriptCore.Slots", "Slots_CanAttachToSlotImpl") => (Scalar("i32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u8"), Scalar("u8")], "crate::slots::can_attach(_arg0, _arg1, _arg2, None)"),
            ("ScriptCore.Slots", "Slots_CanAttachToSlotWithOffsetImpl") => (Scalar("i32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u8"), Scalar("u8"), Pointer, Pointer, Scalar("f32")], "unsafe { crate::slots::can_attach_with_offset(_arg0, _arg1, _arg2, [_arg5, _arg6], _arg7) }"),
            ("ScriptCore.Slots", "Slots_AttachToBoneWithOffsetImpl") => (Scalar("i32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u8"), Scalar("u8"), Pointer, Pointer, Scalar("f32")], "unsafe { crate::slots::attach_to_bone_with_offset(_arg0, _arg1, _arg2, [_arg3, _arg4], [_arg5, _arg6], _arg7) }"),
            ("ScriptCore.Slots", "Slots_GetParentSlotImpl") => (Scalar("u32"), &[Scalar("u64"), Pointer], "unsafe { crate::slots::parent_slot(_arg0, _arg1) }"),
            // Steam 1.67.2 terminates these calls at the entry point. The signature still matters.
            ("ScriptCore.Animation", "Animation_SetMissingAnimationCallback") => (Void, &[Pointer], "{}"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_BeginEventImpl") => (Void, &[AbiKind::AnsiString], "{}"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_EndEventImpl")
            | ("ScriptCore.DownloadContent", "DownloadContent_ShutdownImpl")
            | ("ScriptCore.GameUtils", "GameUtils_DumpProfilerScopeAverages")
            | ("ScriptCore.GameUtils", "GameUtils_ResetProfilerPeaks")
            | ("ScriptCore.GameUtils", "GameUtils_ResetLoadEvents") => (Void, &[], "{}"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_MarkerImpl") => (Void, &[AbiKind::WideString], "{}"),
            ("ScriptCore.ProfilerUtils", "ProfilerUtils_CounterImpl")
            | ("ScriptCore.ProfilerUtils", "ProfilerUtils_DeltaImpl") => (Void, &[AbiKind::WideString, Scalar("i32")], "{}"),
            ("ScriptCore.StreamHost", "StreamHost_Flush") => (Void, &[Scalar("u32")], "{}"),
            ("ScriptCore.EATrace", "EATrace_ShouldLogImpl") => (Scalar("i8"), &[Scalar("i32"), AbiKind::WideString], "0_i8"),
            ("ScriptCore.World", "World_ObjectDesigner_SaveCurrentPresetAsXmlImpl") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "0_i8"),
            ("ScriptCore.GameUtils", "GameUtils_IsCallstackProfilingEnabled") => (Scalar("i8"), &[], "0_i8"),
            ("ScriptCore.EATrace", "EATrace_LogImpl") => (Scalar("i32"), &[Scalar("i32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString, Scalar("i32"), AbiKind::WideString], "0_i32"),
            ("ScriptCore.EATrace", "EATrace_TraceImpl")
            | ("ScriptCore.EATrace", "EATrace_FailImpl") => (Scalar("i32"), &[AbiKind::WideString, AbiKind::WideString, Scalar("i32"), AbiKind::WideString], "0_i32"),
            ("ScriptCore.EATrace", "EATrace_WarnImpl")
            | ("ScriptCore.EATrace", "EATrace_NotifyImpl")
            | ("ScriptCore.EATrace", "EATrace_AssertImpl")
            | ("ScriptCore.EATrace", "EATrace_VerifyImpl") => (Scalar("i32"), &[Scalar("i32"), AbiKind::WideString, AbiKind::WideString, Scalar("i32"), AbiKind::WideString], "0_i32"),
            ("ScriptCore.GameUtils", "GameUtils_GetFrameNumber") => (Scalar("u32"), &[], "0_u32"),
            ("ScriptCore.RouteManager", "RouteManager_GetSteeringObjectRadius") => (Scalar("f32"), &[Scalar("u64")], "0.0_f32"),
            ("ScriptCore.GameUtils", "GameUtils_AddOrConfigureProfiler")
            | ("ScriptCore.GameUtils", "GameUtils_AddOrConfigureLogReporter") => (Scalar("i8"), &[AbiKind::WideString, AbiKind::WideString], "1_i8"),
            ("ScriptCore.Slots", "Slots_AttachToSlotImpl") => (
                Scalar("i32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u8"), Scalar("u8")],
                "crate::slots::attach_to_slot(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            ("ScriptCore.Slots", "Slots_AttachToSlotWithOffsetImpl") => (
                Scalar("i32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u8"), Scalar("u8"), Pointer, Pointer, Scalar("f32")],
                "unsafe { crate::slots::attach_to_slot_with_offset(_arg0, _arg1, _arg2, [_arg3, _arg4], [_arg5, _arg6], _arg7) }",
            ),
            ("ScriptCore.Animation", "Animation_CreateTimeController") => (
                Void, &[Scalar("u64")], "crate::time_controller::create(_arg0)",
            ),
            ("ScriptCore.Animation", "Animation_SetBoneTimeRotation") => (
                Void, &[Scalar("u64"), Scalar("u32"), Scalar("f32")],
                "crate::time_controller::set_bone_rotation(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Objects", "Objects_SetVisibleForLOS") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::visible_for_los(_arg0, Some(_arg1 as u8 != 0))",
            ),
            ("ScriptCore.World", "World_CanSeeObjectImpl") => (
                Scalar("i8"),
                &[AbiKind::Aggregate(12), Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::can_see_object(crate::native::read_vector3(_arg0.0), _arg1, _arg2 != 0)",
            ),
            ("ScriptCore.Objects", "Objects_IsVisibleForLOS") => (
                Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::visible_for_los(_arg0, None)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_GetWorldName") => (
                Scalar("i32"), &[], "crate::world_name::current()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_GetWorldType") => (
                Scalar("i32"), &[], "crate::world_name::current_type()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_CreateWorldFileSearchImpl") => (
                Scalar("u32"), &[Scalar("u32")], "crate::world_file_search::create(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_WorldFileSearchCompleteImpl") => (
                Scalar("i8"), &[Scalar("u32")], "crate::world_file_search::complete(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_WorldFileSearchMoveNextImpl") => (
                Scalar("i8"), &[Scalar("u32")], "crate::world_file_search::move_next(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_WorldFileSearchGetCurrentImpl") => (
                Pointer, &[Scalar("u32")], "crate::world_file_search::current(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_WorldFileSearchFreeSearchImpl") => (
                Void, &[Scalar("u32")], "crate::world_file_search::free(_arg0);",
            ),
            ("ScriptCore.GameUtils", "GameUtils_SetGameTimeScaleImpl") => (
                Void, &[Scalar("f32")], "crate::game_time::set_scale(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_GetGameTimeScaleImpl") => (
                Scalar("f32"), &[], "crate::game_time::scale()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_SetGameTimeSpeedLevel") => (
                Void, &[Scalar("i32")], "crate::game_time::set_level(_arg0)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_GetGameTimeSpeedLevel") => (
                Scalar("i32"), &[], "crate::game_time::level()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_PauseImpl") => (
                Void, &[], "crate::game_time::set_paused(true)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_UnpauseImpl") => (
                Void, &[], "crate::game_time::set_paused(false)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_IsPausedImpl") => (
                Scalar("i8"), &[], "crate::game_time::paused()",
            ),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_InvalidateHouseholdThumbnail") => (
                Void, &[Scalar("u64"), Scalar("u64"), Scalar("u32")],
                "crate::household_thumbnails::invalidate(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_GetProductImpl") => (
                Scalar("u32"), &[Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32")],
                "crate::catalog_products::get(_arg0, _arg1, _arg2, _arg3)",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ProductGenericImpl") => (
                Pointer, &[Scalar("u32"), Scalar("u32"), Pointer, Pointer, Pointer, Pointer, Pointer],
                "unsafe { crate::catalog_products::generic(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5, _arg6) }",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_CheckObjectPlacementImpl") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32")],
                "crate::catalog_products::check_object_placement(_arg0, _arg1)",
            ),
            ("ScriptCore.NameGuidMapService", "NameGuidMapService_GetGuidByNameHash") => (
                Scalar("u64"), &[Scalar("u64")],
                "crate::resources::guid_by_name_hash(_arg0)",
            ),
            ("ScriptCore.NameGuidMapService", "NameGuidMapService_GetGuidByName") => (
                Scalar("u64"), &[AbiKind::WideString],
                "crate::resources::guid_by_name(unsafe { crate::wide_path(_arg0) }.as_deref().and_then(std::ffi::OsStr::to_str))",
            ),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_CreateLoadSaveFileInfo_Impl") => (
                Scalar("u32"),
                &[AbiKind::WideString],
                "crate::save_handles::create(unsafe { crate::wide_path(_arg0) }.as_deref())",
            ),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_ReleaseLoadSaveFileInfoHandle_Impl") => (
                Scalar("i8"),
                &[Scalar("u32")],
                "crate::save_handles::release(_arg0)",
            ),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_LoadGame_Impl") => (
                Scalar("i8"),
                &[Scalar("u32")],
                "crate::save_handles::load(_arg0)",
            ),
            ("ScriptCore.LoadSaveManager", "LoadSaveManager_LoadNativeObject") => (
                Scalar("u32"),
                &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::load_object(_arg0, _arg1)",
            ),
            ("ScriptCore.Simulator", "Simulator_DisableScriptImpl") => (
                Void, &[Scalar("u64")], "crate::object_factory::disable_script(_arg0);",
            ),
            ("ScriptCore.Simulator", "Simulator_DestroyObjectImpl") => (
                Void, &[Scalar("u64")], "crate::object_factory::destroy(_arg0);",
            ),
            ("ScriptCore.Simulator", "Simulator_GetTaskImpl") => (
                Pointer,
                &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::get_task(_arg0, _arg1)",
            ),
            ("ScriptCore.Queries", "Query_CountObjectsInRange") => (
                Scalar("u32"),
                &[Pointer, AbiKind::Aggregate(12), Scalar("f32")],
                "crate::saved_native_reader::count_in_range(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            ("ScriptCore.Queries", "Query_GetObjectsInRange") => (
                Pointer,
                &[Pointer, AbiKind::Aggregate(12), Scalar("f32")],
                "crate::saved_native_reader::query_in_range(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            ("ScriptCore.Queries", "Query_GetSimsOverlappingFootprint") => (
                Pointer,
                &[Pointer, Scalar("u64"), Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::footprints::overlapping_sims(_arg0, _arg1, _arg2, _arg3)",
            ),
            ("ScriptCore.Queries", "Query_GetObjects") => (
                Pointer,
                &[Pointer],
                "crate::saved_native_reader::query_all(_arg0)",
            ),
            ("ScriptCore.Queries", "Query_CountObjects") => (
                Scalar("u32"),
                &[Pointer],
                "crate::saved_native_reader::count_all(_arg0)",
            ),
            ("ScriptCore.Queries", "Query_CountGlobalObjects") => (
                Scalar("u32"),
                &[Pointer],
                "crate::saved_native_reader::count_global(_arg0)",
            ),
            ("ScriptCore.Queries", "Query_GetGlobalObjects") => (
                Pointer,
                &[Pointer],
                "crate::saved_native_reader::query_global(_arg0)",
            ),
            ("ScriptCore.Queries", "Query_GetObjectsOnLot") => (
                Pointer,
                &[Pointer, Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::query_on_lot(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Queries", "Query_CountObjectsOnLot") => (
                Scalar("u32"),
                &[Pointer, Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::count_on_lot(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Objects", "Objects_GetPosition") => (
                AbiKind::Aggregate(12),
                &[Scalar("u64")],
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::object_position(_arg0)))",
            ),
            ("ScriptCore.Objects", "Objects_GetDisplayPosition") => (
                AbiKind::Aggregate(12),
                &[Scalar("u64")],
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::object_display_position(_arg0)))",
            ),
            ("ScriptCore.Objects", "Objects_DoPreLeavingValidSpatialConfiguration") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::spatial_cutout_transition(_arg0, \"Objects_DoPreLeavingValidSpatialConfiguration\");",
            ),
            ("ScriptCore.Objects", "Objects_DoPostReachingValidSpatialConfiguration") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::spatial_cutout_transition(_arg0, \"Objects_DoPostReachingValidSpatialConfiguration\");",
            ),
            ("ScriptCore.Objects", "Objects_EnableDropShadow") => (
                Void,
                &[Scalar("u64"), Scalar("i32")],
                // The managed bool is marshaled as a 32-bit BOOL; the native reads its low byte.
                "crate::saved_native_reader::enable_drop_shadow(_arg0, _arg1 as u8 != 0)",
            ),
            ("ScriptCore.Objects", "Objects_GetHeightAboveFloor") => (
                Scalar("f32"),
                &[Scalar("u64")],
                "crate::saved_native_reader::object_height_above_floor(_arg0)",
            ),
            ("ScriptCore.Objects", "Objects_GetForward") => (
                AbiKind::Aggregate(12),
                &[Scalar("u64")],
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::object_forward(_arg0)))",
            ),
            ("ScriptCore.Objects", "Objects_GetTransform") => (
                AbiKind::Aggregate(64),
                &[Scalar("u64")],
                "NativeAggregate64(crate::saved_native_reader::object_transform(_arg0))",
            ),
            ("ScriptCore.Objects", "Objects_SetPosition") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::set_object_position(_arg0, crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.Objects", "Objects_SetForward") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::set_object_forward(_arg0, crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.Objects", "Objects_SetRotation") => (
                Void, &[Scalar("u64"), Scalar("f32")],
                "crate::saved_native_reader::set_object_rotation(_arg0, _arg1);",
            ),
            ("ScriptCore.Objects", "Objects_GetLotId") => (
                Scalar("u64"), &[Scalar("u64")],
                "crate::saved_native_reader::object_lot_id(_arg0)",
            ),
            ("ScriptCore.Objects", "Objects_GetLevel") => (
                Scalar("i32"), &[Scalar("u64")],
                "crate::saved_native_reader::object_level(_arg0)",
            ),
            ("ScriptCore.Objects", "Objects_GetRoomId") => (
                Scalar("i32"), &[Scalar("u64")],
                "crate::saved_native_reader::object_room_id(_arg0)",
            ),
            ("ScriptCore.Objects", "Objects_GetLocation") => (
                Void,
                &[Scalar("u64"), Pointer, Pointer, Pointer],
                "unsafe { crate::native::write_object_location(_arg0, _arg1, _arg2, _arg3) };",
            ),
            ("ScriptCore.Objects", "Objects_IsValid") => (
                Scalar("i8"),
                &[Scalar("u64")],
                "crate::saved_native_reader::object_is_valid(_arg0)",
            ),
            ("ScriptCore.ScriptProxy", "ScriptProxy_GetResourceKeyImpl") => (
                AbiKind::Aggregate(16),
                &[Scalar("u64")],
                "NativeAggregate16(crate::saved_native_reader::object_resource_key(_arg0))",
            ),
            ("ScriptCore.EventQueue", "EventQueue_CreateEventQueueImpl") => (
                Scalar("u32"), &[Pointer], "unsafe { crate::saved_event_queues::create(_arg0) }",
            ),
            ("ScriptCore.EventQueue", "EventQueue_ReleaseEventQueueImpl") => (
                Void, &[Scalar("u32")], "crate::saved_event_queues::release(_arg0);",
            ),
            ("ScriptCore.Route", "Route_PlanFromPoint") => (
                AbiKind::Aggregate(72), &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "NativeAggregate72(crate::saved_native_reader::plan_route_from_point(_arg0, [_arg1, _arg2, _arg3]))",
            ),
            ("ScriptCore.Route", "Route_Plan") => (
                AbiKind::Aggregate(72), &[Scalar("u32")],
                "NativeAggregate72(crate::saved_native_reader::plan_route(_arg0))",
            ),
            ("ScriptCore.Route", "Route_SetRouteActionResult") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.set_action_result(_arg1));",
            ),
            ("ScriptCore.Route", "Route_Replan") => (
                AbiKind::Aggregate(72), &[Scalar("u32")],
                "NativeAggregate72(crate::saved_native_reader::replan_route(_arg0))",
            ),
            ("ScriptCore.Route", "Route_ReplanFromPosition") => (
                AbiKind::Aggregate(72), &[Scalar("u32"), AbiKind::Aggregate(12)],
                "NativeAggregate72(crate::saved_native_reader::replan_route_from_position(_arg0, crate::native::read_vector3(_arg1.0)))",
            ),
            ("ScriptCore.Route", "Route_GetDestPoint") => (
                Scalar("i8"), &[Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_dest_point(_arg0, _arg1) }",
            ),
            ("ScriptCore.Route", "Route_StopFollowingRoute") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("i32")],
                "i8::from(crate::saved_native_reader::stop_route(_arg0, _arg1))",
            ),
            ("ScriptCore.Route", "Route_BeginFollowingRouteAnimationSpec") => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16), Scalar("u32")],
                "i8::from(crate::saved_native_reader::start_route(_arg0, _arg1.0, _arg2))",
            ),
            ("ScriptCore.Route", "Route_IsActive") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::saved_native_reader::with_route(_arg0, |route| route.is_active()).unwrap_or(false))",
            ),
            ("ScriptCore.Route", "Route_IsPointRoutable") => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(12)],
                "i8::from(crate::saved_native_reader::route_point_routable(_arg0, crate::native::read_vector3(_arg1.0)))",
            ),
            ("ScriptCore.Route", "Route_GetLastCompletedSegment") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.last_completed_segment()).unwrap_or(0)",
            ),
            ("ScriptCore.Route", "Route_GetDistanceRemaining") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.distance_remaining()).unwrap_or(0.)",
            ),
            ("ScriptCore.Route", "Route_IsPointObstructedBySim") => (
                Scalar("u64"), &[Scalar("u32"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::route_sim_obstruction(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            ("ScriptCore.Route", "Route_GetDestinationObstruction") => (
                Scalar("u64"), &[Scalar("u32")],
                "crate::saved_native_reader::route_destination_obstruction(_arg0)",
            ),
            ("ScriptCore.Route", "Route_GetObstructionAtPoint") => (
                Scalar("u64"), &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::route_point_obstruction(_arg0, [_arg1, _arg2, _arg3])",
            ),
            ("ScriptCore.Random", "Random_NextDoubleImpl") => (
                Scalar("f64"), &[], "crate::random::next_double()",
            ),
            ("ScriptCore.Route", "Route_SetLoopStart") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.set_loop_start(_arg1));",
            ),
            ("ScriptCore.Route", "Route_IsLoop") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::saved_native_reader::with_route(_arg0, |route| route.is_loop()).unwrap_or(false))",
            ),
            ("ScriptCore.Route", "Route_PopPath") => (
                Void, &[Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.pop_path());",
            ),
            ("ScriptCore.Route", "Route_ResetCurrentPath") => (
                Void, &[Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.reset_current_path());",
            ),
            ("ScriptCore.Route", "Route_GetPathDistanceRemaining") => (
                Scalar("f32"), &[Scalar("u32"), Scalar("u32")],
                "crate::saved_routes::selection::path_remaining(_arg0, _arg1)",
            ),
            ("ScriptCore.Route", "Route_GetNumPaths") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.num_paths()).unwrap_or(0)",
            ),
            ("ScriptCore.Route", "Route_GetNumNodes") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.num_nodes()).unwrap_or(0)",
            ),
            ("ScriptCore.Route", "Route_GetDistanceBetweenSegments") => (
                Scalar("f32"), &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.distance_between(_arg1, _arg2)).unwrap_or(0.)",
            ),
            ("ScriptCore.Route", "Route_CreateSegmentAtDistanceBeforeEndOfRoute") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::create_segment_before_route_end(_arg0, _arg1);",
            ),
            ("ScriptCore.Route", "Route_GetPointAtDistanceOnPathway") => (
                Void, &[Scalar("u32"), Scalar("f32"), Pointer, Pointer, Pointer],
                "unsafe { crate::native::write_route_sample(_arg0, _arg1, _arg2, _arg3, _arg4, false); }",
            ),
            ("ScriptCore.Route", "Route_GetPointAtDistanceOnRoute") => (
                Void, &[Scalar("u32"), Scalar("f32"), Pointer, Pointer, Pointer],
                "unsafe { crate::native::write_route_sample(_arg0, _arg1, _arg2, _arg3, _arg4, true); }",
            ),
            ("ScriptCore.Route", "Route_GetNumSegments") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.num_segments()).unwrap_or(0)",
            ),
            ("ScriptCore.Route", "Route_GetRouteLength") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.route_length()).unwrap_or(0.)",
            ),
            ("ScriptCore.Route", "Route_GetPathLength") => (
                Scalar("f32"), &[Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.path_length(_arg1)).unwrap_or(0.)",
            ),
            ("ScriptCore.Route", "Route_GetPathData") => (
                AbiKind::Aggregate(32), &[Scalar("u32"), Scalar("u32")],
                "NativeAggregate32(crate::saved_native_reader::with_route(_arg0, |route| route.path_data(_arg1)).unwrap_or([0; 32]))",
            ),
            ("ScriptCore.Route", "Route_GetSegmentIdAtIndex") => (
                Scalar("u32"), &[Scalar("u32"), Scalar("u32")],
                "crate::saved_routes::paths::segment_id(_arg0, _arg1)",
            ),
            ("ScriptCore.Route", "Route_GetSegmentAtDistanceBeforeEnd") => (
                Scalar("u32"), &[Scalar("u32"), Scalar("f32"), Scalar("i8")],
                "crate::saved_native_reader::route_segment_before(_arg0, None, _arg1, _arg2 != 0)",
            ),
            ("ScriptCore.Route", "Route_GetSegmentAtDistanceBeforeSegment") => (
                Scalar("u32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Scalar("i8")],
                "crate::saved_native_reader::route_segment_before(_arg0, Some(_arg1), _arg2, _arg3 != 0)",
            ),
            ("ScriptCore.Route", "Route_GetPathStartPoint") => (
                Void, &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::PathStart); }",
            ),
            ("ScriptCore.Route", "Route_GetPathEndPoint") => (
                Void, &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::PathEnd); }",
            ),
            ("ScriptCore.Route", "Route_GetPathStartDirection") => (
                Void, &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::PathStartDirection); }",
            ),
            ("ScriptCore.Route", "Route_GetPathEndDirection") => (
                Void, &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::PathEndDirection); }",
            ),
            ("ScriptCore.Route", "Route_GetSegmentStartPoint") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::SegmentStart) }",
            ),
            ("ScriptCore.Route", "Route_GetSegmentEndPoint") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::SegmentEnd) }",
            ),
            ("ScriptCore.Route", "Route_GetSegmentStartDirection") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::SegmentStartDirection) }",
            ),
            ("ScriptCore.Route", "Route_GetSegmentEndDirection") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Pointer],
                "unsafe { crate::native::write_route_vector(_arg0, _arg1, _arg2, crate::saved_routes::paths::Vector::SegmentEndDirection) }",
            ),
            ("ScriptCore.Route", "Route_DestroyRoute") => (
                Void, &[Scalar("u32")], "crate::saved_native_reader::release_object(_arg0, 0x25);",
            ),
            ("ScriptCore.Route", "Route_ClearObjectToIgnoreForRoute") => (
                Void, &[Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.clear_ignored_objects());",
            ),
            ("ScriptCore.Route", "Route_AddObjectToIgnoreForRoute") => (
                Void, &[Scalar("u32"), Scalar("u64")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.add_ignored_object(_arg1));",
            ),
            ("ScriptCore.Route", "Route_CreateRoute") => (
                Scalar("u32"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::create_routes::create(_arg0, _arg1)",
            ),
            ("ScriptCore.Route", "Route_ClearDestinationList") => (
                Void, &[Scalar("u32")],
                "crate::saved_native_reader::create_routes::clear(_arg0);",
            ),
            ("ScriptCore.Route", "Route_AddLotDestination") => (
                Scalar("i32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Pointer, Scalar("u64")],
                "i32::from(crate::saved_native_reader::create_routes::add(_arg0, _arg1, _arg2, unsafe { crate::native::float_array(_arg3) }, oh_formats::save_native::route::DestinationShape::Lot { lot_id: _arg4 }))",
            ),
            ("ScriptCore.Route", "Route_AddPointDestination") => (
                Scalar("i32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Pointer, AbiKind::Aggregate(12), AbiKind::Aggregate(12)],
                "i32::from(crate::saved_native_reader::create_routes::add(_arg0, _arg1, _arg2, unsafe { crate::native::float_array(_arg3) }, oh_formats::save_native::route::DestinationShape::Point { position: crate::native::read_vector3(_arg4.0), direction: crate::native::read_vector3(_arg5.0) }))",
            ),
            ("ScriptCore.Route", "Route_AddRadialRangeDestination") => (
                Scalar("i32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Pointer, Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("u32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "i32::from(crate::saved_native_reader::create_routes::add(_arg0, _arg1, _arg2, unsafe { crate::native::float_array(_arg3) }, oh_formats::save_native::route::DestinationShape::Radial { target_id: _arg4, center_point: crate::native::read_vector3(_arg5.0), cone_vector: crate::native::read_vector3(_arg6.0), facing_preference: _arg7, cone_angle_radians: _arg8, preferred_spacing: _arg9, min_radius: _arg10, max_radius: _arg11, preferred_radius: _arg12, vertical_raycast_offset: _arg13 }))",
            ),
            ("ScriptCore.Route", "Route_AddSlotArrayDestination") => (
                Scalar("i32"), &[Scalar("u32"), Scalar("u32"), Scalar("f32"), Scalar("u32"), Scalar("i8"), Pointer, Scalar("u64"), Pointer, Pointer],
                "i32::from(crate::saved_native_reader::create_routes::add_slots(_arg0, _arg1, _arg2, unsafe { crate::native::float_array(_arg5) }, crate::saved_native_reader::create_routes::SlotArray { slot_type: _arg3, snap: _arg4 != 0, target: _arg6, hashes: unsafe { crate::native::route_slot_hashes(_arg7) }, weights: unsafe { crate::native::float_array(_arg8) } }))",
            ),
            ("ScriptCore.Route", "Route_SetValidRooms") => (
                Void, &[Scalar("u32"), Scalar("u64"), Pointer, Scalar("i32")],
                "crate::saved_native_reader::create_routes::set_rooms(_arg0, _arg1, unsafe { crate::native::route_rooms(_arg2) }, _arg3);",
            ),
            ("ScriptCore.Route", "Route_ClearForbiddenPortalList") => (
                Void, &[Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.clear_forbidden_portals());",
            ),
            ("ScriptCore.Route", "Route_AddObjectToForbiddenPortalList") => (
                Void, &[Scalar("u32"), Scalar("u64")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.forbid_portal(_arg1));",
            ),
            ("ScriptCore.Route", "Route_SetFollower") => (
                Void, &[Scalar("u32"), Scalar("u64")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.set_follower(_arg1));",
            ),
            ("ScriptCore.Route", "Route_GetRouteMetaType") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_route(_arg0, |route| route.meta_type()).unwrap_or(0)",
            ),
            ("ScriptCore.Route", "Route_SetRouteMetaType") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "let _ = crate::saved_native_reader::with_route(_arg0, |route| route.set_meta_type(_arg1));",
            ),
            ("ScriptCore.Route", "Route_GetOption") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("i64"), Scalar("i8")],
                "i8::from(crate::saved_native_reader::with_route(_arg0, |route| route.get_option(_arg1, _arg2 != 0)).unwrap_or(false))",
            ),
            ("ScriptCore.Route", "Route_SetOption") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("i64"), Scalar("i8"), Scalar("i8")],
                "i8::from(crate::saved_native_reader::with_route(_arg0, |route| route.set_option(_arg1, _arg2 != 0, _arg3 != 0)).unwrap_or(false))",
            ),
            ("ScriptCore.Slots", "Slots_GetContainedObjectImpl") => (
                Scalar("u64"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::component_queries::contained_object(_arg0, _arg1)",
            ),
            ("ScriptCore.Animation", "Animation_GetClipInstanceId") => (
                Scalar("u64"), &[AbiKind::WideString],
                "crate::clip_ids::named_instance(unsafe { crate::wide_path(_arg0) })",
            ),
            ("ScriptCore.Animation", "Animation_ClipExists") => (
                Scalar("u8"), &[Scalar("u64"), Scalar("u32")],
                "crate::clip_ids::clip_exists(_arg0, _arg1)",
            ),
            ("ScriptCore.Animation", "Animation_GetClipInstanceIdForAges") => (
                Scalar("u64"), &[AbiKind::WideString, Scalar("u32"), Scalar("u32")],
                "crate::clip_ids::clip_instance_id(unsafe { crate::wide_path(_arg0) }, _arg1, _arg2)",
            ),
            ("ScriptCore.Animation", "Animation_HasAnimation") => (
                Scalar("u8"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::component_queries::has_animation(_arg0, _arg1)",
            ),
            ("ScriptCore.Animation", "Animation_StopAllAnimation") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::stop_all_animation(_arg0);",
            ),
            ("ScriptCore.Animation", "Animation_PlayPose") => (
                Void, &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::saved_native_reader::component_queries::play_pose(_arg0, _arg1, _arg2.0);",
            ),
            ("ScriptCore.Animation", "Animation_PlayAnimation") => (
                Void, &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(16), Scalar("f32"), Scalar("i32")],
                "crate::saved_native_reader::component_queries::playback::play_animation(_arg0, _arg1, _arg2.0, _arg3, _arg4 as u8 != 0);",
            ),
            ("ScriptCore.Animation", "Animation_SetPMAAnimationFinishedCallback") => (
                Void, &[Pointer],
                "crate::saved_native_reader::component_queries::playback::set_finished_callback(_arg0);",
            ),
            ("ScriptCore.Animation", "Animation_SetLookAtsHidden") => (
                Void, &[Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::component_queries::set_look_ats_hidden(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.Animation", "Animation_EnableDisableForceDiscontinuousOnParenting") => (
                Void, &[Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::component_queries::force_discontinuous_on_parenting(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.Animation", "Animation_EnableDisableScubaDivingMode") => (
                Void, &[Scalar("u64"), Scalar("i8"), Scalar("i8")],
                "crate::saved_native_reader::component_queries::scuba_diving(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_GetColorInfoBytesImpl") => (
                Pointer, &[AbiKind::Aggregate(16)],
                "crate::resources::color_info(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CreatePartSearchImpl") => (
                Scalar("u32"), &[],
                "crate::key_search::create(oh_formats::types::CASP)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_PartSearchGetCurrentImpl") => (
                AbiKind::Aggregate(72), &[Scalar("u32")],
                "NativeAggregate72(crate::key_search::current_part(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CreateKeySearchImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::key_search::create(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_KeySearchCompleteImpl" | "CASUtils_PartSearchCompleteImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::key_search::complete(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_KeySearchMoveNextImpl" | "CASUtils_PartSearchMoveNextImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::key_search::move_next(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_KeySearchGetCurrentImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::key_search::current(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_KeySearchFreeSearchImpl" | "CASUtils_PartSearchFreeSearchImpl") => (
                Void, &[Scalar("u32")],
                "crate::key_search::free(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendLoadImpl") => (
                Scalar("u32"), &[AbiKind::Aggregate(16)],
                "crate::compound_blend::load(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendGetRegionImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::compound_blend::region(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendGetAgeGenderImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::compound_blend::age_gender(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendGetNumBlendsImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::compound_blend::count(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendGetNameImpl") => (
                Pointer, &[Scalar("u32")],
                "crate::compound_blend::name(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendGetBlendInfoImpl") => (
                AbiKind::Aggregate(24), &[Scalar("u32"), Scalar("u32")],
                "NativeAggregate24(crate::compound_blend::info(_arg0, _arg1))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompoundBlendFreeImpl") => (
                Void, &[Scalar("u32")],
                "crate::compound_blend::free(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitLoadImpl") => (
                Scalar("u32"), &[AbiKind::Aggregate(16)],
                "crate::resources::sim_outfit_load(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitUncacheImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(16)],
                "crate::outfit_cache::uncache(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitAddRefImpl") => (
                Void, &[AbiKind::Aggregate(16)],
                "crate::outfit_cache::add_ref(_arg0.0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_GetRigKeyImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::saved_native_reader::sim_rig_key(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetRigKeyImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::saved_native_reader::sim_outfit_rig_key(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetAgeGenderSpeciesImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::resources::sim_outfit_age_gender_species(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetNumCurlsImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::curls(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetCurlPixelRadiusImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::curl_radius(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetFurMapImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::resources::outfit::fur_map(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetNumBlendsImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::resources::outfit::blend_count(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetBlendInfoImpl") => (
                AbiKind::Aggregate(24), &[Scalar("u32"), Scalar("u32")],
                "NativeAggregate24(crate::resources::outfit::blend(_arg0, _arg1))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetUniformComponentsImpl") => (
                Scalar("u64"), &[Scalar("u32")],
                "crate::resources::outfit::uniform(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetSkinToneKeyImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::resources::outfit::skin_tone(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetSkinToneIndexImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::skin_tone_index(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetSecondaryNormalMapWeightImpl") => (
                Scalar("f32"), &[Scalar("u32"), Scalar("u32")],
                "crate::resources::outfit::normal(_arg0, _arg1)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetMorphWeightAImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::morph(_arg0, 0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetMorphWeightBImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::morph(_arg0, 1)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetMorphWeightCImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::morph(_arg0, 2)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetMorphWeightDImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::resources::outfit::morph(_arg0, 3)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetMorphWeightAImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::resources::outfit::set_morph(_arg0, 0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetMorphWeightBImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::resources::outfit::set_morph(_arg0, 1, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetMorphWeightCImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::resources::outfit::set_morph(_arg0, 2, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitSetMorphWeightDImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::resources::outfit::set_morph(_arg0, 3, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetHairBaseColorImpl") => (
                AbiKind::Aggregate(12), &[Scalar("u32")],
                "NativeAggregate12(crate::native::write_vector3(crate::resources::outfit::color(_arg0, 0)))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetHairHaloLowColorImpl") => (
                AbiKind::Aggregate(12), &[Scalar("u32")],
                "NativeAggregate12(crate::native::write_vector3(crate::resources::outfit::color(_arg0, 1)))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetHairHaloHighColorImpl") => (
                AbiKind::Aggregate(12), &[Scalar("u32")],
                "NativeAggregate12(crate::native::write_vector3(crate::resources::outfit::color(_arg0, 2)))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetNumPartsImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::resources::sim_outfit_part_count(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetPartImpl") => (
                AbiKind::Aggregate(72), &[Scalar("u32"), Scalar("u32")],
                "NativeAggregate72(crate::resources::sim_outfit_part(_arg0, _arg1))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitGetPartPresetImpl") => (
                Pointer, &[Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::resources::outfit::part_preset(_arg0, _arg1.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimOutfitFreeImpl") => (
                Void, &[Scalar("u32")],
                "crate::resources::sim_outfit_free(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_PartDataNumPresetsImpl") => (
                Scalar("u32"), &[AbiKind::Aggregate(16)],
                "crate::resources::part_data::count(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_PartDataGetPresetImpl") => (
                Pointer, &[AbiKind::Aggregate(16), Scalar("u32")],
                "crate::resources::part_data::text(_arg0.0, _arg1)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_PartDataGetPresetIdImpl") => (
                Scalar("u32"), &[AbiKind::Aggregate(16), Scalar("u32")],
                "crate::resources::part_data::id(_arg0.0, _arg1)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_PartDataIsUserPresetImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(16), Scalar("u32")],
                "i8::from(crate::resources::part_data::is_user(_arg0.0, _arg1))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FindReplacementPartForCategoryImpl") => (
                AbiKind::Aggregate(72), &[AbiKind::Aggregate(16), Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "NativeAggregate72(crate::resources::replacement_cas_part(_arg0.0, _arg1, _arg2, _arg3))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_GetCASPartImpl") => (
                AbiKind::Aggregate(72), &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i8")],
                "NativeAggregate72(crate::resources::select_cas_part(_arg0, _arg1, _arg2, _arg3 != 0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderCreateImpl") => (
                Scalar("u32"), &[],
                "crate::sim_builder::create()",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderFreeImpl") => (
                Void, &[Scalar("u32")],
                "crate::sim_builder::free(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetAgeGenderSpeciesImpl") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "crate::sim_builder::set_age_gender_species(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetSkinToneImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::sim_builder::set_skin_tone(_arg0, _arg1.0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetSkinToneIndexImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_skin_tone_index(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderClearFacialBlendsImpl") => (
                Void, &[Scalar("u32")],
                "crate::sim_builder::clear_facial_blends(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetFacialBlendImpl") => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16), Scalar("f32")],
                "i8::from(crate::sim_builder::blends::set(_arg0, _arg1.0, _arg2))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetFacialBlendImpl") => (
                Scalar("f32"), &[Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::sim_builder::blends::get(_arg0, _arg1.0)",
            ),
            // Both managed overloads are bound to one receiver. It reads
            // the builder and key only, regardless of the optional tbIndex.
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderAddPartImpl") if arguments.len() == 3 => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16), Scalar("i32")],
                "i8::from(crate::sim_builder::parts::add(_arg0, _arg1.0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderAddPartImpl") => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(16)],
                "i8::from(crate::sim_builder::parts::add(_arg0, _arg1.0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderRemovePartImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::sim_builder::parts::remove(_arg0, _arg1.0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderClearPartsImpl") => (
                Void, &[Scalar("u32"), Scalar("i8"), Pointer],
                "crate::sim_builder::parts::clear(_arg0, _arg1 != 0, _arg2);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_ExtractHairColorImpl") => (
                Pointer, &[AbiKind::WideString],
                "crate::hair_color::extract(unsafe { crate::native::read_string(_arg0, usize::MAX) })",
            ),
            ("ScriptCore.CASUtils", "CASUtils_InjectHairColorsImpl") => (
                Pointer, &[Scalar("u32"), AbiKind::Aggregate(72), AbiKind::WideString, Pointer],
                "crate::hair_color::inject(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) }, unsafe { crate::native::color_words(_arg3) })",
            ),
            ("ScriptCore.CASUtils", "CASUtils_ApplyPresetToPartImpl") => (
                Scalar("i8"), &[Scalar("u32"), AbiKind::Aggregate(72), AbiKind::WideString],
                "i8::from(crate::sim_builder::apply_preset::apply(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) }))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetPartPresetImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(16), AbiKind::WideString],
                "crate::sim_builder::parts::set_preset(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) });",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderCacheOutfitImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32"), AbiKind::WideString, Scalar("u64"), Scalar("i32")],
                "NativeAggregate16(crate::sim_builder::cache::save(_arg0, unsafe { crate::native::read_string(_arg1, usize::MAX) }, _arg2, _arg3 != 0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetSecondaryNormalMapWeightImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_secondary_normal_map_weight(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetHairBaseColorImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(12)],
                "crate::sim_builder::set_hair_color(_arg0, 0, crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetHairHaloLowColorImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(12)],
                "crate::sim_builder::set_hair_color(_arg0, 1, crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetHairHaloHighColorImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(12)],
                "crate::sim_builder::set_hair_color(_arg0, 2, crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetTextureSizeImpl") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "crate::sim_builder::set_texture_size(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetTextureSizeImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::sim_builder::texture_size(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetUseCompressionImpl") => (
                Void, &[Scalar("u32"), Scalar("i8")],
                "crate::sim_builder::set_use_compression(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetUseCompressionImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::sim_builder::use_compression(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetCacheAtlasesImpl") => (
                Void, &[Scalar("u32"), Scalar("i8")],
                "crate::sim_builder::set_cache_atlases(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetWaitForTexturesImpl") => (
                Void, &[Scalar("u32"), Scalar("i8")],
                "crate::sim_builder::set_wait_for_textures(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetWaitForTexturesImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::sim_builder::wait_for_textures(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetNumCurlsImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_num_curls(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetNumCurlsImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::num_curls(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetCurlPixelRadiusImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_curl_pixel_radius(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetCurlPixelRadiusImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::curl_pixel_radius(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetFurMapImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(16)],
                "crate::sim_builder::set_fur_map(_arg0, _arg1.0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetFurMapImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::sim_builder::fur_map(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetMorphWeightAImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_morph_weight(_arg0, 0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetMorphWeightAImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::morph_weight(_arg0, 0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetMorphWeightBImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_morph_weight(_arg0, 1, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetMorphWeightBImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::morph_weight(_arg0, 1)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetMorphWeightCImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_morph_weight(_arg0, 2, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetMorphWeightCImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::morph_weight(_arg0, 2)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderSetMorphWeightDImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::sim_builder::set_morph_weight(_arg0, 3, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetMorphWeightDImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::sim_builder::morph_weight(_arg0, 3)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetIsDirtyImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::sim_builder::is_dirty(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SimBuilderGetIsRigDirtyImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::sim_builder::is_rig_dirty(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendLoadImpl") => (
                Scalar("u32"), &[AbiKind::Aggregate(16)],
                "crate::facial_blend::load(_arg0.0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendGetNameImpl") => (
                Pointer, &[Scalar("u32")],
                "crate::facial_blend::name(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendGetBlendTypeImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::facial_blend::blend_type(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendGetRegionFlagsImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::facial_blend::region_flags(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendSupportsAgeGenderSpeciesImpl") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32")],
                "i8::from(crate::facial_blend::supports(_arg0, _arg1))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_FacialBlendFreeImpl") => (
                Void, &[Scalar("u32")],
                "crate::facial_blend::free(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CASPartLoadImpl") => (
                AbiKind::Aggregate(72), &[AbiKind::Aggregate(16)],
                "NativeAggregate72(crate::resources::cas_part_load(_arg0.0))",
            ),
            ("ScriptCore.World", "World_EnableCustomLightRiggingImpl") => (
                Void, &[Scalar("i8")],
                "crate::ambient_world::enable_custom_light_rigging(_arg0 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_GetOutfitInGameObjectImpl") => (
                AbiKind::Aggregate(16), &[Scalar("u64")],
                "NativeAggregate16(crate::saved_native_reader::component_queries::outfit(_arg0))",
            ),
            ("ScriptCore.CASUtils", "CASUtils_AbortDelayedModelSwapImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::abort_delayed_model_swap(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_CompleteDelayedModelSwapImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::outfit::complete(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_AddPieMenuTweakEvalNode") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::menu::install(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SetPieMenuHeadScale") => (
                Void, &[Scalar("f32")],
                "crate::saved_native_reader::menu::set_scale(_arg0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_InitSceneImpl") => (
                Void, &[Scalar("u32"), Pointer],
                "crate::windows::scene::init(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_IsSceneLoadedImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "crate::windows::scene::loaded(_arg0)",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SetupSimHeadSceneImpl") => (
                Void, &[Scalar("u32"), Scalar("f32"), Scalar("f32"), Pointer],
                "crate::windows::scene::setup_head(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_AddObjectToBabyMakerSceneWindowImpl") => (
                Void, &[Scalar("u32"), Scalar("u64"), Pointer],
                "crate::windows::scene::add(_arg0, _arg1);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_RemoveObjectFromBabyMakerSceneWindowImpl") => (
                Void, &[Scalar("u32"), Scalar("u64"), Pointer],
                "crate::windows::scene::remove(_arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_CreateLookAtTaskImpl") => (
                Scalar("u32"), &[Scalar("u64"), Scalar("i32"), Scalar("i32")],
                "crate::saved_native_reader::look_at::create(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_DestroyLookAtTaskImpl") => (
                Void, &[Scalar("u32")],
                "crate::saved_native_reader::look_at::destroy(_arg0);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_EnableLookAtTaskImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::enable(_arg0)",
            ),
            ("ScriptCore.LookAtMgr", "LookAt_FlushLookAtQueueImpl") => (
                Scalar("i32"), &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::look_at::flush(_arg0, _arg1)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetAttenuatorPitchImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.pitch)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetAttenuatorYawImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.yaw)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetHoldJointLimitsImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::saved_native_reader::look_at::read(_arg0, true, |t| t.hold_limits))",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetIgnoreFrustumImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::saved_native_reader::look_at::read(_arg0, true, |t| t.ignore_frustum))",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetLookAwaySpeedImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 0., |t| t.rates.away)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetLookTowardsCurveRateImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.curve)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetLookTowardsSpeedImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 0., |t| t.rates.towards)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetRightTiltnessImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.tilt)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetTargetObjectIdImpl") => (
                Scalar("u64"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::target(_arg0)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetTargetOffsetVectorImpl") => (
                AbiKind::Aggregate(12), &[Scalar("u32")],
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::look_at::read(_arg0, [0.; 3], |t| t.target.offset)))",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetTargetSlotNameHashImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 0, |t| t.target.slot)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetTorsoPercentImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.torso)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_GetTorsoThresholdImpl") => (
                Scalar("f32"), &[Scalar("u32")],
                "crate::saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.threshold)",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetAttenuatorPitchImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.pitch = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetAttenuatorYawImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.yaw = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetBlendInFramesImpl") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.blend_frames = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetEventHandlerImpl") => (
                Void, &[Scalar("u32"), Pointer],
                "crate::saved_native_reader::look_at::set_handler(_arg0, _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetHoldJointLimitsImpl") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.hold_limits = _arg1 != 0);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetIgnoreFrustumImpl") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.ignore_frustum = _arg1 != 0);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetLookAwaySpeedImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.rates.away = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetLookTowardsCurveRateImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.rates.curve = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetLookTowardsSpeedImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.rates.towards = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetRightTiltnessImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.tilt = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetTargetObjectIdImpl") => (
                Void, &[Scalar("u32"), Scalar("u64")],
                "crate::saved_native_reader::look_at::set_target(_arg0, _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetTargetOffsetVectorImpl") => (
                Void, &[Scalar("u32"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.target.offset = crate::native::read_vector3(_arg1.0));",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetTargetSlotNameHashImpl") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::look_at::write(_arg0, true, |t| t.target.slot = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetTorsoPercentImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.rates.torso = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_SetTorsoThresholdImpl") => (
                Void, &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::look_at::write(_arg0, false, |t| t.rates.threshold = _arg1);",
            ),
            ("ScriptCore.LookAtTask", "LookAt_StopLookAtTaskImpl") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::look_at::stop(_arg0, _arg1 != 0);",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SetOutfitInGameObjectImpl") => (
                Void, &[AbiKind::Aggregate(16), Scalar("u64"), Pointer],
                "crate::saved_native_reader::component_queries::outfit::set(_arg0.0,_arg1,core::ptr::null_mut());",
            ),
            ("ScriptCore.CASUtils", "CASUtils_SetOutfitInGameObjectDelayedImpl") => (
                Void, &[AbiKind::Aggregate(16), Scalar("u64"), Pointer, Pointer],
                "crate::saved_native_reader::component_queries::outfit::set(_arg0.0,_arg1,_arg2);",
            ),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetCurrentResolution") => (
                Void, &[Pointer, Pointer, Pointer, Pointer],
                "unsafe { crate::device_config::get_current_resolution(_arg0, _arg1, _arg2, _arg3) }",
            ),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetProcessorLevel") => (
                Scalar("i32"), &[],
                "crate::device_config::processor_level()",
            ),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetOption") => (
                Scalar("i8"), &[AbiKind::WideString, Pointer],
                "unsafe { crate::device_config::get_option(crate::wide_path(_arg0), _arg1) }",
            ),
            ("ScriptCore.DeviceConfig", "DeviceConfig_GetProperty") => (
                Scalar("i32"), &[AbiKind::WideString, Scalar("i32")],
                "crate::device_config::get_property(unsafe { crate::wide_path(_arg0) }, _arg1)",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_GetExportBinPackageNamesImpl") => (
                Pointer, &[], "crate::download_content::export_bin::list()",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_GetExportBinPackageInfoImpl") => (
                Pointer, &[AbiKind::WideString],
                "crate::download_content::export_bin::info(unsafe { crate::wide_path(_arg0) })",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_RefreshExportBin") => (
                Void, &[], "crate::download_content::export_bin::refresh();",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_IsAnyExportBinPackageHiddenImpl") => (
                Scalar("i32"), &[], "i32::from(crate::download_content::export_bin::has_hidden())",
            ),
            ("ScriptCore.ThumbnailManager", "ThumbnailManager_SetCallbacks") => (
                Void, &[Pointer, Pointer], "crate::thumbnail_manager::set_callbacks(_arg0 as usize, _arg1 as usize);",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_SetSimSavedCallbackImpl") => (
                Void, &[Pointer], "crate::download_content::set_sim_saved_callback(_arg0);",
            ),
            ("ScriptCore.DownloadContent", "DownloadContent_GenerateGUIDImpl") => (
                Scalar("u64"), &[], "crate::download_content::generate_guid()",
            ),
            ("ScriptCore.World", "World_IsEditInGameFromWBModeImpl") => (Scalar("i8"), &[], "0"),
            ("ScriptCore.World", "World_GetLotLocationImpl") => (
                Scalar("u64"), &[AbiKind::Aggregate(12), Pointer, Scalar("i32")],
                "crate::saved_native_reader::component_queries::lot_location(crate::native::read_vector3(_arg0.0), _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetSeaLevelImpl") => (
                Scalar("f32"), &[], "crate::saved_native_reader::ponds::sea_level()",
            ),
            ("ScriptCore.World", "World_GetWorldPositionImpl") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12), Pointer],
                "crate::saved_native_reader::component_queries::world_position(_arg0, _arg1.0, _arg2);",
            ),
            ("ScriptCore.World", "World_GetTerrainExtentsImpl") => (
                AbiKind::Aggregate(16), &[],
                "NativeAggregate16(crate::saved_native_reader::terrain_extents())",
            ),
            ("ScriptCore.World", "World_GetLotMainEntranceLocationImpl") => (
                Scalar("i8"), &[Scalar("u64"), Pointer],
                "crate::saved_native_reader::component_queries::lot_main_entrance_location(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_GetLotLocationAtFloorImpl") => (
                Scalar("u64"), &[AbiKind::Aggregate(12), Pointer, Scalar("i32")],
                "crate::saved_native_reader::component_queries::lot_location_at_floor(crate::native::read_vector3(_arg0.0), _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_LotWasRefreshedImpl") => (
                Scalar("i8"), &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::component_queries::lot_was_refreshed(_arg0))",
            ),
            ("ScriptCore.World", "World_IsOnRoofImpl") => (
                Scalar("i8"), &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::component_queries::is_on_roof(_arg0))",
            ),
            ("ScriptCore.World", "World_IsOnPlatformImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::placement::is_on_platform(crate::native::read_vector3(_arg0.0))",
            ),
            ("ScriptCore.World", "World_GetObjectTombRoomIdImpl") => (
                Scalar("i16"), &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::tomb_room(_arg0)",
            ),
            ("ScriptCore.World", "World_TreesWithinRadialRangeImpl") => (
                Scalar("u32"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("f32")],
                "crate::saved_native_reader::plant_bounds::trees_in_radius(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            ("ScriptCore.World", "World_GetLotBeautifulVistaBuf") => (
                Scalar("f32"), &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_beautiful_vista(_arg0)",
            ),
            ("ScriptCore.World", "World_GetLotName") => (
                Pointer, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::Name)",
            ),
            ("ScriptCore.World", "World_GetLotNameKey") => (
                Pointer, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::NameKey)",
            ),
            ("ScriptCore.World", "World_GetLotAddressKey") => (
                Pointer, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_text_string(_arg0, crate::saved_native_reader::component_queries::LotText::AddressKey)",
            ),
            ("ScriptCore.World", "World_GetLotIsPartiallyInSea") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::outside_lot::partially_in_sea(_arg0)",
            ),
            ("ScriptCore.World", "World_FindPlaceOutsideLot") => (
                Scalar("i8"), &[Scalar("u64"), Pointer, Pointer],
                "unsafe { crate::saved_native_reader::outside_lot::find_place(_arg0, _arg1, _arg2) }",
            ),
            ("ScriptCore.World", "World_FindPlaceOnRoad") => (
                Scalar("i8"), &[Scalar("u64"), Pointer, Scalar("u32"), Pointer, Pointer],
                "unsafe { crate::native::find_place_on_road(_arg0, _arg1, _arg2, _arg3, _arg4) }",
            ),
            ("ScriptCore.World", "World_FindPlaceOnRoadOffScreen") => (
                Scalar("i8"), &[Scalar("u64"), Pointer, Scalar("u32"), Scalar("f32"), Pointer, Pointer],
                "unsafe { crate::saved_native_reader::offscreen_road::find(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5) }",
            ),
            ("ScriptCore.World", "World_TestObjectPlacementPQI") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer, Pointer],
                "unsafe { crate::saved_native_reader::placement_pqi::test(_arg0, _arg1, _arg2, _arg3, _arg4) }",
            ),
            ("ScriptCore.World", "World_FindGoodLocation") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32"), Scalar("i32"), Scalar("u32"), Scalar("u32"), Scalar("i32"), Scalar("i32"), Pointer, Pointer, Pointer, Pointer, Scalar("i8"), Scalar("i32"), Scalar("f32")],
                "unsafe { crate::saved_native_reader::placement::find_good_location(_arg0, crate::native::read_vector3(_arg1.0), _arg2, _arg3, _arg4, _arg5, _arg6, _arg7, _arg8, _arg9, _arg10, _arg11, _arg12 != 0, _arg13, _arg14) }",
            ),
            ("ScriptCore.World", "World_FindGoodLocationForSpecialLotObject") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Scalar("u64"), Pointer, Pointer],
                "unsafe { crate::native::find_special_lot_location(_arg0, _arg1, _arg2, _arg3, _arg4) }",
            ),
            ("ScriptCore.World", "World_LotSetTerrainHeightImpl") => (
                Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::lot_terrain::set_height(_arg0, _arg1, _arg2, _arg3)",
            ),
            ("ScriptCore.World", "World_IsCameraRoutableImpl") => (
                Scalar("i8"), &[Scalar("f32"), Scalar("f32")],
                "i8::from(crate::saved_native_reader::lot_queries::camera_routable(_arg0, _arg1))",
            ),
            ("ScriptCore.World", "World_GetLevelHeightImpl") => (
                Scalar("f32"), &[Scalar("f32"), Scalar("f32"), Scalar("i32")],
                "crate::saved_native_reader::lot_queries::level_height(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetTerrainHeightImpl") => (
                Scalar("f32"), &[Scalar("f32"), Scalar("f32"), Scalar("i8")],
                "crate::saved_native_reader::terrain_height(_arg0, _arg1, _arg2 != 0)",
            ),
            ("ScriptCore.World", "World_SetWallCutawayFocusPosImpl") => (
                Void, &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::lot_queries::set_wall_focus(crate::native::read_vector3(_arg0.0));",
            ),
            ("ScriptCore.World", "World_LotGetPtInsideImpl") => (
                AbiKind::Aggregate(12), &[Scalar("u64")],
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::lot_queries::point_inside(_arg0)))",
            ),
            ("ScriptCore.World", "World_IsDeckFoundationAtLotLocImpl") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("i32")],
                "i8::from(crate::saved_native_reader::lot_queries::is_deck(_arg0, [_arg1, _arg2], _arg3))",
            ),
            ("ScriptCore.World", "World_HasPoolImpl") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)],
                "i8::from(crate::saved_native_reader::lot_queries::pools::has_pool(_arg0, _arg1.0))",
            ),
            ("ScriptCore.World", "World_IsInPoolImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "i8::from(crate::saved_native_reader::lot_queries::pools::is_in_pool(crate::native::read_vector3(_arg0.0)))",
            ),
            ("ScriptCore.World", "World_LotGetCornersImpl") => (
                AbiKind::Aggregate(48), &[Scalar("u64")],
                "NativeAggregate48(crate::saved_native_reader::component_queries::lot_corners(_arg0))",
            ),
            ("ScriptCore.World", "World_LotGetWorldToLotTransformImpl") => (
                AbiKind::Aggregate(64), &[Scalar("u64")],
                "NativeAggregate64(crate::saved_native_reader::component_queries::world_to_lot_transform(_arg0))",
            ),
            ("ScriptCore.World", "World_GetWorldFileName") => (
                Pointer, &[], "crate::world_load::file_name()",
            ),
            ("ScriptCore.World", "World_GetLotSaveFileName") => (
                Pointer, &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_save_file_name(_arg0).cast_mut().cast()",
            ),
            ("ScriptCore.World", "World_GetResidentialLotSubType") => (
                Scalar("u32"), &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_kind(_arg0, crate::saved_native_reader::component_queries::LotKindQuery::ResidentialSubtype)",
            ),
            ("ScriptCore.World", "World_GetCommercialLotSubType") => (
                Scalar("u32"), &[Scalar("u64")],
                "crate::saved_native_reader::component_queries::lot_kind(_arg0, crate::saved_native_reader::component_queries::LotKindQuery::CommercialSubtype)",
            ),
            ("ScriptCore.World", "World_GetLotBuildBuyEnabledFlag") => (
                Scalar("i8"), &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::component_queries::lot_kind(_arg0, crate::saved_native_reader::component_queries::LotKindQuery::BuildBuyEnabled) != 0)",
            ),
            ("ScriptCore.World", "World_IsHouseboatLotImpl") => (
                Scalar("i8"), &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::component_queries::lot_kind(_arg0, crate::saved_native_reader::component_queries::LotKindQuery::Houseboat) != 0)",
            ),
            ("ScriptCore.Slots", "Slots_EnableSlotImpl") => (
                Scalar("u8"), &[Scalar("u64"), Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::enable_slot(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Slots", "Slots_IsSlotEnabledImpl") => (
                Scalar("u8"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::slot_enabled(_arg0, _arg1)",
            ),
            ("ScriptCore.Slots", "Slots_GetParentIdImpl") => (
                Scalar("u64"), &[Scalar("u64")],
                "crate::saved_native_reader::parent_id(_arg0)",
            ),
            ("ScriptCore.Slots", "Slots_DetachFromParentImpl") => (
                Scalar("u8"), &[Scalar("u64")],
                "crate::saved_native_reader::detach_from_parent(_arg0)",
            ),
            ("ScriptCore.Slots", "Slots_GetChildrenImpl") => (
                Pointer, &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::slot_links::children(_arg0, _arg1)",
            ),
            ("ScriptCore.Slots", "Slots_GetRoutingSlotNamesImpl") => (
                Pointer,
                &[Scalar("u64")],
                "crate::slots::slot_names(_arg0, crate::slots::SlotCategory::Routing)",
            ),
            ("ScriptCore.Slots", "Slots_GetContainmentSlotNamesImpl") => (
                Pointer,
                &[Scalar("u64")],
                "crate::slots::slot_names(_arg0, crate::slots::SlotCategory::Containment)",
            ),
            ("ScriptCore.Slots", "Slots_GetPositionOfSlotImpl") => (
                AbiKind::Aggregate(12),
                &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u8")],
                "NativeAggregate12(crate::native::write_vector3(crate::slots::slot_position(_arg0, _arg1, _arg2, _arg3)))",
            ),
            ("ScriptCore.Slots", "Slots_GetMatrixOfSlotImpl") => (
                AbiKind::Aggregate(64),
                &[Scalar("u64"), Scalar("u32")],
                "NativeAggregate64(crate::slots::slot_matrix(_arg0, _arg1))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_AddStairPortals") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::add_stair_portals(_arg0)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_AddPortal") => (
                Scalar("u32"),
                &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("f32"), Scalar("u32"), Scalar("i32"), Scalar("u64")],
                "crate::saved_native_reader::add_portal(_arg0, crate::native::read_vector3(_arg1.0), crate::native::read_vector3(_arg2.0), _arg3, _arg4, _arg5, _arg6)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_DestroyPortalHandle") => (
                Void, &[Scalar("u32")],
                "crate::saved_native_reader::destroy_portal_handle(_arg0);",
            ),
            ("ScriptCore.RouteManager", "RouteManager_AddPortalLocationVariation") => (
                Scalar("i8"),
                &[Scalar("u64"), Scalar("u32"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), AbiKind::Aggregate(12), AbiKind::Aggregate(12), Scalar("u64")],
                "crate::saved_native_reader::add_portal_location_variation(_arg1, [_arg2.0, _arg3.0, _arg4.0, _arg5.0].map(crate::native::read_vector3), _arg6)",
            ),
            ("ScriptCore.World", "World_HandToolGetObjectHeld") => (
                Scalar("u64"), &[], "crate::saved_native_reader::lot_state::hand::hand_object()",
            ),
            ("ScriptCore.RouteManager", "RouteManager_RemovePortals") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::remove_portals(_arg0)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetOceanPortalOwner") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::set_ocean_portal_owner(_arg0)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetPortalLockStatus") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::set_portal_lock_status(_arg0, _arg1)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetPortalCost") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("f32")],
                "crate::saved_native_reader::set_portal_cost(_arg0, _arg1)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetDebugIdentifier") => (
                Void, &[Scalar("u64"), AbiKind::WideString],
                "unsafe { crate::native::set_steering_debug_identifier(_arg0, _arg1) }",
            ),
            ("ScriptCore.RouteManager", "RouteManager_ResetSteering") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::reset_steering(_arg0);",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetTravellingEventInterval") => (
                Void, &[Scalar("u64"), Scalar("f32")],
                "crate::saved_native_reader::set_travel_interval(_arg0, _arg1);",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetCarSpeed") => (
                Void, &[Scalar("u64"), Scalar("f32")],
                "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::Speed(_arg1));",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetCarAcceleration") => (
                Void, &[Scalar("u64"), Scalar("f32")],
                "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::Acceleration(_arg1));",
            ),
            ("ScriptCore.RouteManager", "RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec") => (
                Scalar("f32"), &[Scalar("u64"), AbiKind::Aggregate(16)],
                "crate::saved_native_reader::minimum_locomotion_distance(_arg0, _arg1.0)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetFadePriority") => (
                Void, &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::FadePriority(_arg1));",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetIsPlayerObject") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::PlayerObject(_arg1 as u8 != 0));",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetRouteSoundSpec") => (
                Void, &[Scalar("u64"), AbiKind::WideString, AbiKind::WideString],
                "unsafe { crate::native::set_route_sound_spec(_arg0, _arg1, _arg2) };",
            ),
            ("ScriptCore.RouteManager", "RouteManager_AddDiscourageFootprint") => (
                Scalar("i8"),
                &[Scalar("u64"), Pointer, Scalar("i32"), Scalar("i8"), Scalar("i8"), Scalar("i8")],
                "i8::from(unsafe { crate::native::contour_vertices(_arg1, _arg2) }.is_some_and(|vertices| crate::saved_native_reader::change_dynamic_footprint(_arg0, oh_world::native_objects::DynamicFootprintKind::Discourage { high_impassable: _arg3 != 0, placement: _arg5 != 0 }, Some((vertices, _arg4 != 0)))))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_RemoveDiscourageFootprint") => (
                Scalar("i8"),
                &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::change_dynamic_footprint(_arg0, oh_world::native_objects::DynamicFootprintKind::Discourage { high_impassable: false, placement: false }, None))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_AddPrivateFootprint") => (
                Scalar("i8"),
                &[Scalar("u64"), Pointer, Scalar("i32"), Scalar("i8")],
                "i8::from(unsafe { crate::native::contour_vertices(_arg1, _arg2) }.is_some_and(|vertices| crate::saved_native_reader::change_dynamic_footprint(_arg0, oh_world::native_objects::DynamicFootprintKind::Private, Some((vertices, _arg3 != 0)))))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_RemovePrivateFootprint") => (
                Scalar("i8"),
                &[Scalar("u64")],
                "i8::from(crate::saved_native_reader::change_dynamic_footprint(_arg0, oh_world::native_objects::DynamicFootprintKind::Private, None))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_FootprintAddLockKey") => (
                Void, &[Scalar("u64"), Scalar("u32"), Scalar("u64")],
                "crate::saved_native_reader::change_footprint_lock(_arg0, oh_world::native_objects::FootprintLockChange::Add(_arg1, _arg2))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_FootprintRemoveLockKey") => (
                Void, &[Scalar("u64"), Scalar("u32"), Scalar("u64")],
                "crate::saved_native_reader::change_footprint_lock(_arg0, oh_world::native_objects::FootprintLockChange::Remove(_arg1, _arg2))",
            ),
            ("ScriptCore.RouteManager", "RouteManager_FootprintClearLockKeys") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::change_footprint_lock(_arg0, oh_world::native_objects::FootprintLockChange::Clear)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_FootprintHasLockKey") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Scalar("u64")],
                "crate::saved_native_reader::footprint_has_lock_key(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_IsOkToIdleAtCurrentLocation") => (
                Scalar("u32"), &[Scalar("u64"), Pointer, Scalar("f32"), Scalar("u32")],
                "crate::saved_native_reader::idle_at_current_location(_arg0, || unsafe { crate::native::object_ids(_arg1) }, _arg2, _arg3)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_IsSlotUnobstructed") => (
                Scalar("i32"),
                &[Scalar("u64"), Scalar("u32"), Scalar("i8"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("i8")],
                "crate::saved_native_reader::slot_obstruction(_arg0, _arg1, _arg2 != 0, [_arg3, _arg4], _arg5, _arg6, _arg7 != 0)",
            ),
            ("ScriptCore.RouteManager", "RouteManager_RoutingBlockerCheck2d") => (
                Scalar("i32"),
                &[AbiKind::Aggregate(8), Scalar("i32"), AbiKind::Aggregate(8), Scalar("i32"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::routing_blocker_check_2d([_arg0.0, _arg2.0], [_arg1, _arg3], [_arg4, _arg5], [_arg6, _arg7])",
            ),
            ("ScriptCore.RouteManager", "RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies") => (
                AbiKind::Aggregate(16), &[Scalar("u32")],
                "NativeAggregate16(crate::resources::dynamic_avoidance_rect(_arg0))",
            ),
            ("ScriptCore.SACS", "SACS_StopAllAnimationImpl") => (
                Scalar("i32"), &[AbiKind::Aggregate(8)],
                "crate::saved_native_reader::stop_all_animation(u64::from_le_bytes(_arg0.0))",
            ),
            ("ScriptCore.SACS", "SACS_AcquireDriverImpl") => (
                Scalar("u32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("i32"), Pointer],
                "crate::saved_native_reader::sacs::acquire::yielding(_arg0, oh_dbpf::Tgi { type_id: _arg3, group: _arg2, instance: _arg1 }, _arg4, _arg5)",
            ),
            ("ScriptCore.SACS", "SACS_AcquireDriverNoYieldImpl") => (
                Scalar("u32"), &[Scalar("u64"), Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::acquire_driver(_arg0, oh_dbpf::Tgi { type_id: _arg3, group: _arg2, instance: _arg1 }, _arg4)",
            ),
            ("ScriptCore.SACS", "SACS_ReleaseDriverImpl") => (
                Void, &[Scalar("u32")], "crate::saved_native_reader::release_object(_arg0, 0x20);",
            ),
            ("ScriptCore.SACS", "SACS_IsEventQueueValidImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "i8::from(crate::saved_native_reader::with_driver(_arg0, |driver| driver.queue_valid()).unwrap_or(false))",
            ),
            ("ScriptCore.SACS", "SACS_SetEventQueueImpl") => (
                Void, &[Scalar("u32"), Scalar("u32")],
                "let queue = crate::saved_event_queues::retain(_arg1); crate::saved_native_reader::with_driver(_arg0, |driver| driver.attach_queue(queue));",
            ),
            ("ScriptCore.SACS", "SACS_HasActorImpl") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32")],
                "i8::from(crate::saved_native_reader::with_driver(_arg0, |driver| driver.has_actor(_arg1)).unwrap_or(false))",
            ),
            ("ScriptCore.SACS", "SACS_SetActorImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), Scalar("u64")],
                "crate::saved_native_reader::set_driver_actor(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.SACS", "SACS_GetDefaultPriorityImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::sacs::default_priority(_arg0)",
            ),
            ("ScriptCore.SACS", "SACS_GetParamImpl") => (
                Scalar("u32"), &[Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::with_driver(_arg0, |driver| driver.param(_arg1)).unwrap_or_default()",
            ),
            ("ScriptCore.SACS", "SACS_SetParamImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::with_driver(_arg0, |driver| driver.set_param(_arg1, _arg2));",
            ),
            ("ScriptCore.SACS", "SACS_SetParamStringImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), AbiKind::WideString],
                "crate::saved_native_reader::sacs::set_text(_arg0, _arg1, unsafe { crate::native::read_string(_arg2, usize::MAX) });",
            ),
            ("ScriptCore.SACS", "SACS_SetParamCompositeImpl") => (
                Void, &[Scalar("u32"), AbiKind::WideString, AbiKind::WideString, Scalar("u32")],
                "unsafe { crate::saved_native_reader::sacs::composite::set(_arg0, _arg1, _arg2, _arg3) }",
            ),
            ("ScriptCore.SACS", "SACS_SetParamCompositeStringValImpl") => (
                Void, &[Scalar("u32"), AbiKind::WideString, AbiKind::WideString, AbiKind::WideString],
                "unsafe { crate::saved_native_reader::sacs::composite::set_string(_arg0, _arg1, _arg2, _arg3) }",
            ),
            ("ScriptCore.SACS", "SACS_GetNumParamsImpl") => (
                Scalar("u32"), &[Scalar("u32")],
                "crate::saved_native_reader::with_driver(_arg0, |driver| driver.num_params()).unwrap_or_default()",
            ),
            ("ScriptCore.SACS", "SACS_EnterStateImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::enter_sacs_state(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.SACS", "SACS_RequestStateImpl") => (
                Scalar("i32"), &[Scalar("u32"); 7],
                "crate::saved_native_reader::sacs::request_state(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5, _arg6)",
            ),
            ("ScriptCore.SACS", "SACS_UpdateEventFilterImpl") => (
                Void, &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::with_driver(_arg0, |driver| driver.update_event_filter(_arg1, _arg2, _arg3, _arg4));",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadInt") => (
                Scalar("i32"),
                &[Scalar("u32"), Scalar("i32"), Pointer],
                "crate::save_stream_bridge::read_int(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadInt64") => (
                Scalar("i32"),
                &[Scalar("u32"), Pointer],
                "crate::save_stream_bridge::read_int64(_arg0, _arg1)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadFloat") => (
                Scalar("i32"),
                &[Scalar("u32"), Pointer],
                "crate::save_stream_bridge::read_float(_arg0, _arg1)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadDouble") => (
                Scalar("i32"),
                &[Scalar("u32"), Pointer],
                "crate::save_stream_bridge::read_double(_arg0, _arg1)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadCharUTF8") => (
                Scalar("i32"),
                &[Scalar("u32"), Pointer],
                "crate::save_stream_bridge::read_char(_arg0, _arg1)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_ReadStringUTF8") => (
                Scalar("i32"),
                &[Scalar("u32"), Pointer],
                "crate::save_stream_bridge::read_string(_arg0, _arg1)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_GetSize") => (
                Scalar("i32"),
                &[Scalar("u32")],
                "crate::save_stream_bridge::size(_arg0)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_GetPosition") => (
                Scalar("i32"),
                &[Scalar("u32")],
                "crate::save_stream_bridge::position(_arg0)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_SetPosition") => (
                Scalar("i32"),
                &[Scalar("u32"), Scalar("i32"), Scalar("i32")],
                "crate::save_stream_bridge::seek(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.StreamHost", "StreamHost_Close") => (
                Void,
                &[Scalar("u32")],
                "crate::save_stream::close(_arg0);",
            ),
            ("ScriptCore.Simulator", "Simulator_SleepImpl") => (
                Scalar("i8"),
                &[Scalar("u32")],
                "crate::tasks::legacy_sleep(_arg0)",
            ),
            ("ScriptCore.Simulator", "Simulator_WakeImpl") => (
                Void,
                &[Scalar("u64"), Scalar("i8")],
                "let _ = crate::tasks::oh_task_wake(_arg0, _arg1);",
            ),
            ("ScriptCore.Simulator", "Simulator_GetCurrentTaskImpl") => {
                (Scalar("u64"), &[], "crate::tasks::oh_task_current()")
            }
            ("ScriptCore.Simulator", "Simulator_GetTickCountImpl") => (
                Scalar("i64"),
                &[],
                "i64::try_from(crate::tasks::oh_task_now()).unwrap_or(i64::MAX)",
            ),
            ("ScriptCore.Simulator", "Simulator_AddObjectImpl") => (
                Void,
                &[Pointer, Scalar("u64")],
                "let _ = crate::tasks::oh_task_add_legacy_proxy(_arg0, _arg1);",
            ),
            ("ScriptCore.Simulator", "Simulator_LoadXmlAsDocument") => (
                Pointer,
                &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
                "crate::resources::load_xml(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Simulator", "Simulator_CountResources") => (
                Scalar("u32"),
                &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
                "crate::resources::count_resources(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Simulator", "Simulator_LoadXmlAsString") => (
                AbiKind::AnsiString,
                &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
                "crate::resources::load_xml_text(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.GameUtils", "GameUtils_GetProductFlags") => (
                Scalar("u32"),
                &[],
                "crate::resources::installed_product_flags()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_StartupComplete") => {
                (Void, &[], "crate::boot_events::startup_complete();")
            }
            ("ScriptCore.GameUtils", "GameUtils_TransitionToNotInWorldImpl") => (
                Void,
                &[],
                "crate::boot_events::transition_to_not_in_world();",
            ),
            // The retail build returns immediately for both load markers.
            ("ScriptCore.GameUtils", "GameUtils_BeginLoadEvent") => {
                (Void, &[AbiKind::WideString], "let _ = _arg0;")
            }
            ("ScriptCore.GameUtils", "GameUtils_EndLoadEvent") => (Void, &[], "{}"),
            // These three entries share the same immediate return in the retail build.
            ("ScriptCore.GameUtils", "GameUtils_ResetProfilerScopeAverages") => (Void, &[], "{}"),
            ("ScriptCore.GameUtils", "GameUtils_UpdateLocalAutonomyRadiusDisplay")
            | ("ScriptCore.RouteManager", "RouteManager_SetCarSpeedGlobalMultiplier") => {
                (Void, &[Scalar("f32")], "let _ = _arg0;")
            }
            ("ScriptCore.GameUtils", "GameUtils_ToggleDebugInfo") => (
                Void,
                &[Scalar("i32")],
                "crate::travel_settings::toggle_debug_info(_arg0 != 0);",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetMinimumDistanceForCarTravel") => (
                Void,
                &[Scalar("f32")],
                "crate::travel_settings::set_minimum_car_distance(_arg0);",
            ),
            ("ScriptCore.RouteManager", "RouteManager_SetMinimumDistanceForBoatTravel") => (
                Void,
                &[Scalar("f32")],
                "crate::travel_settings::set_minimum_boat_distance(_arg0);",
            ),
        ("ScriptCore.LocalizedStringService", "LocalizedStringService_GetLocalizedStringByUInt64") => {
            (Pointer, &[Scalar("u64")], "crate::game_locale::localized_string(_arg0)")
        }
        ("Sims3.UI.LocalizedStringService", "LocalizedStringService_GetLocalizedStringByStringKey") => (
            Pointer,
            &[AbiKind::WideString],
            "crate::game_locale::localized_string_by_key(unsafe { crate::native::read_string(_arg0, usize::MAX) })",
        ),
        ("Sims3.UI.LocalizedStringService", "LocalizedStringService_ChangeLocale") => (
            Void,
            &[AbiKind::WideString],
            "crate::game_locale::change_locale(unsafe { crate::native::read_string(_arg0, usize::MAX) })",
        ),
        ("ScriptCore.LocalizedStringService", "LocalizedStringService_GetLocalizedStringByString") => (
            Pointer,
            &[AbiKind::WideString],
            "unsafe { crate::native::localized_string_by_name(_arg0) }",
        ),
        ("ScriptCore.LocalizedStringService", "LocalizedStringService_GetLocale") => {
            (Pointer, &[], "crate::game_locale::locale()")
        }
        ("ScriptCore.LocalizedStringService", "LocalizedStringService_GetLocalizedLogoSuffix") => {
            (Pointer, &[], "crate::game_locale::localized_logo_suffix(false)")
        }
        ("ScriptCore.LocalizedStringService", "LocalizedStringService_GetLocalizedLogoSuffixEP") => {
            (Pointer, &[], "crate::game_locale::localized_logo_suffix(true)")
        }
        ("ScriptCore.EAText", "EAText_Compare") => (
            Scalar("i32"),
            &[AbiKind::WideString, AbiKind::WideString],
            "unsafe { crate::ea_text::compare(_arg0, _arg1) }",
        ),
        ("ScriptCore.EAText", "EAText_GetMoneyString") => {
            (Pointer, &[Scalar("i64")], "crate::ea_text::money_string(_arg0)")
        }
        ("ScriptCore.EAText", "EAText_GetNumberString") => {
            (Pointer, &[Scalar("f64")], "crate::ea_text::number_string(_arg0)")
        }
        ("ScriptCore.EAText", "EAText_GetTimeString") => (
            Pointer,
            &[Scalar("i32"), Scalar("i32"), Scalar("i32"), Scalar("i8")],
            "crate::ea_text::time_string(_arg0, _arg1, _arg2, _arg3 != 0)",
        ),
        ("ScriptCore.GameUtils", "GameUtils_GetCommandLineSwitch") => (
            Pointer,
            &[AbiKind::WideString],
            "crate::resources::command_line_switch(unsafe { crate::wide_argument(_arg0) }.as_str().unwrap_or_default())",
        ),
        ("ScriptCore.GameUtils", "GameUtils_IsValidSavegame") => (
            Scalar("i8"),
            &[AbiKind::WideString],
            "crate::saved_menu_metadata::is_valid_slot(unsafe { crate::wide_path(_arg0) }.as_deref().unwrap_or_default())",
        ),
        ("ScriptCore.GameUtils", "GameUtils_TransitionToLoadWorldImpl") => (
            Void,
            &[AbiKind::WideString],
            "crate::world_load::request(unsafe { crate::wide_path(_arg0) }.as_deref().unwrap_or_default());",
        ),
        ("ScriptCore.CameraController", "Camera_LoadTuning") => (
            Void,
            &[Scalar("u32"), Pointer, Scalar("i8")],
            "crate::saved_native_reader::camera::load_tuning(_arg0, unsafe { crate::native::float_array(_arg1) }, _arg2);",
        ),
        ("ScriptCore.CameraController", "Camera_Shake") => (
            Void, &[Scalar("f32"), Pointer, Pointer, Pointer, Pointer],
            "crate::saved_native_reader::camera::shake::request(_arg0, [_arg1, _arg2, _arg3, _arg4].map(|p| unsafe { crate::native::float_array(p) }));",
        ),
        ("ScriptCore.CameraController", "Camera_SetPositionAndTarget") => (
            Void,
            &[AbiKind::Aggregate(12), AbiKind::Aggregate(12)],
            "crate::saved_native_reader::camera::set_position_and_target(crate::native::read_vector3(_arg0.0), crate::native::read_vector3(_arg1.0));",
        ),
        ("ScriptCore.CameraController", "Camera_RequestLerpToZoomAndRotation") => (
            Void, &[Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
            "crate::saved_native_reader::camera::map::lerp(_arg0, _arg1, _arg2, _arg3);",
        ),
        ("ScriptCore.CameraController", "Camera_EnableMapViewMode") => (
            Void, &[Scalar("f32")],
            "crate::saved_native_reader::camera::map::enable(_arg0);",
        ),
        ("ScriptCore.CameraController", "Camera_DisableMapViewMode") => (
            Void, &[Scalar("f32"), Scalar("f32"), Scalar("f32")],
            "crate::saved_native_reader::camera::map::disable(_arg0, _arg1, _arg2);",
        ),
        ("ScriptCore.CameraController", "Camera_GetControllerType") => (
            Scalar("u32"), &[],
            "crate::saved_native_reader::camera::controller_type()",
        ),
        ("ScriptCore.CameraController", "Camera_IsMapViewModeEnabled") => (
            Scalar("i8"), &[],
            "crate::saved_native_reader::camera::is_map_view_mode_enabled()",
        ),
        ("ScriptCore.CameraController", "Camera_GetObjectFollowId") => (
            Scalar("u64"), &[],
            "crate::saved_native_reader::camera::object_follow_id()",
        ),
        ("ScriptCore.CameraController", "Camera_EnableObjectFollow") => (
            Void, &[Scalar("u64"), AbiKind::Aggregate(12)],
            "crate::saved_native_reader::camera::enable_object_follow(_arg0, crate::native::read_vector3(_arg1.0));",
        ),
        ("ScriptCore.CameraController", "Camera_DisableObjectFollow") => (
            Void, &[],
            "crate::saved_native_reader::camera::disable_object_follow();",
        ),
        ("ScriptCore.CameraController", "Camera_GetPosition") => (
            AbiKind::Aggregate(12), &[],
            "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::position()))",
        ),
        ("ScriptCore.CameraController", "Camera_GetTarget") => (
            AbiKind::Aggregate(12), &[],
            "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::target()))",
        ),
        ("ScriptCore.CameraController", "Camera_GetLODInterestPosition") => (
            AbiKind::Aggregate(12), &[],
            "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::lod_interest_position()))",
        ),
        ("ScriptCore.CameraController", "Camera_GetZoom") => (
            Scalar("f32"), &[],
            "crate::saved_native_reader::camera::zoom()",
        ),
            ("ScriptCore.World", "World_ChangeStairStateImpl") => (
                Void, &[Scalar("u64"), Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::change_stair_state(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_ObjectSetGhostState") => (
                Void, &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
                "crate::saved_native_reader::object_set_ghost_state(_arg0, _arg1, _arg2);",
            ),
            ("ScriptCore.World", "World_ObjectPropagateFade") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::object_propagate_fade(_arg0,_arg1 as u8!=0);",
            ),
            ("ScriptCore.World", "World_IsObjectOnScreenImpl") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::camera::object_on_screen(_arg0)",
            ),
            ("ScriptCore.World", "World_GetRoomIdImpl") => (
                Scalar("i16"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32")],
                "crate::saved_native_reader::room_at_lot_location(_arg0, _arg1.0, _arg2)",
            ),
            ("ScriptCore.World", "World_WallExistsBetweenImpl") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::wall_exists_between(_arg0, _arg1.0, _arg2.0)",
            ),
            ("ScriptCore.World", "World_UpdateMoodStateImpl") => (
                Void, &[Scalar("u32"), Scalar("i8"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("i32")],
                "crate::mood::update(_arg1 != 0, [_arg2, _arg3, _arg4], _arg5);",
            ),
            ("ScriptCore.World", "World_ObjectSetNeverFade") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::object_set_never_fade(_arg0,_arg1 as u8!=0);",
            ),
            ("ScriptCore.World", "World_ObjectRemoveVisualOverride") => (
                Scalar("i8"), &[Scalar("u64"),Scalar("u32")],
                "crate::saved_native_reader::object_remove_visual_override(_arg0,_arg1 as u16)",
            ),
            ("ScriptCore.World", "World_ScratchObjectImpl") => (
                Void, &[Scalar("u64"),Scalar("i8")],
                "crate::saved_native_reader::scratch_object(_arg0,_arg1!=0);",
            ),
            ("ScriptCore.World", "World_SetObjectSnowImpl") => (
                Void, &[Scalar("u64"),Scalar("i8")],
                "crate::saved_native_reader::set_object_snow(_arg0,_arg1!=0);",
            ),
            ("ScriptCore.VisualEffect", "Swarm_CreateVisualEffect") => (
                Scalar("u64"), &[AbiKind::WideString], "crate::saved_native_reader::swarm::create(unsafe {crate::native::effect_name(_arg0)})",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetPosAndOrient") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(12), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::swarm::set_frame(_arg0,crate::native::read_vector3(_arg1.0),crate::native::read_vector3(_arg2.0),crate::native::read_vector3(_arg3.0));",
            ),
            ("ScriptCore.VisualEffect", "Swarm_RegisterCallbackMethod") => (
                Void, &[Scalar("u32"),AbiKind::WideString,AbiKind::WideString], "crate::saved_native_reader::swarm::register(_arg0,unsafe {crate::wide_path(_arg1)}.map(|s|s.to_string_lossy().into_owned()),unsafe {crate::wide_path(_arg2)}.map(|s|s.to_string_lossy().into_owned()));",
            ),
            ("ScriptCore.VisualEffect", "Swarm_StartVisualEffect") => (
                Scalar("i8"), &[Scalar("u64"),Scalar("i32"),Scalar("i32")], "crate::saved_native_reader::swarm::transition(_arg0, oh_world::native_objects::effect::EffectCommand::Start{transition:_arg1,notify:_arg2 as u8 != 0})",
            ),
            ("ScriptCore.VisualEffect", "Swarm_StopVisualEffect") => (
                Scalar("i8"), &[Scalar("u64"),Scalar("i32")], "crate::saved_native_reader::swarm::transition(_arg0, oh_world::native_objects::effect::EffectCommand::Stop{transition:_arg1})",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetAutoDestroy") => (
                Void, &[Scalar("u64"), Scalar("i32")], "crate::saved_native_reader::swarm::set_auto_destroy(_arg0, _arg1 as u8 != 0);",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectTextureOverride") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Scalar("i32"), Scalar("u32")],
                "crate::saved_native_reader::swarm::textures::set(_arg0, &[(_arg1, _arg2, _arg3)])",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectDoubleTextureOverride") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u64"), Scalar("i32"), Scalar("u32"), Scalar("u64"), Scalar("i32"), Scalar("u32")],
                "crate::saved_native_reader::swarm::textures::set(_arg0, &[(_arg1, _arg2, _arg3), (_arg4, _arg5, _arg6)])",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectThumbnailTextureOverride") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(16), Scalar("u64"), Scalar("i32"), Scalar("i32"), Scalar("u32"), Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::swarm::textures::thumbnail(_arg0, _arg1.0, _arg2, _arg3, _arg4, (_arg5, _arg6), _arg7)",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetEffectColorScale") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::swarm::set_color_scale(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            ("ScriptCore.VisualEffect", "Swarm_SetPickOverriderId") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u64")],
                "crate::saved_native_reader::swarm::set_pick_overrider(_arg0, _arg1)",
            ),
            ("ScriptCore.VisualEffect", "Swarm_HasEffectStarted") => (
                Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::swarm::has_started(_arg0)",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_InitUserToolManagerImpl") => (
                Void, &[], "crate::user_tools::init_manager()",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_ShutdownUserToolManagerImpl") => (
                Void, &[], "crate::user_tools::shutdown_manager()",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_OnCloseImpl") => (
                Void, &[], "crate::user_tools::on_close()",
            ),
            ("ScriptCore.UserToolUtils", "UserToolUtils_UserToolGenericImpl") => (
                Void, &[Scalar("u32"), Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u32")],
                "crate::user_tools::generic_with_product(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            ("ScriptCore.Audio", "Audio_InitWorldImpl") => (
                Scalar("i8"), &[], "crate::saved_native_reader::ambience::init_world()",
            ),
            ("ScriptCore.Audio", "Audio_ShutdownWorldImpl") => (
                Void, &[], "crate::saved_native_reader::ambience::shutdown_world()",
            ),
            ("ScriptCore.Audio", "Audio_StartObjectSoundImpl") => (
                Scalar("u32"), &[Scalar("u64"), AbiKind::WideString, Scalar("i32")],
                "unsafe { crate::native::start_object_sound(_arg0, _arg1, u32::from(_arg2 != 0), \"Audio_StartObjectSoundImpl\") }",
            ),
            ("ScriptCore.Audio", "Audio_StartObjectSoundWithFlagsImpl") => (
                Scalar("u32"), &[Scalar("u64"), AbiKind::WideString, Scalar("u32")],
                "unsafe { crate::native::start_object_sound(_arg0, _arg1, _arg2, \"Audio_StartObjectSoundWithFlagsImpl\") }",
            ),
            ("ScriptCore.Audio", "Audio_StartSoundAtPositionImpl") => (
                Scalar("u32"), &[AbiKind::WideString, AbiKind::Aggregate(12)],
                "unsafe { crate::native::start_sound_at_position(_arg0, crate::native::read_vector3(_arg1.0)) }",
            ),
            ("ScriptCore.Audio", "Audio_StartSoundImpl") => (
                Scalar("u32"), &[AbiKind::WideString],
                "unsafe { crate::native::start_sound(_arg0) }",
            ),
            ("ScriptCore.Audio", "Audio_StopSoundImpl") => (
                Scalar("i8"), &[Scalar("u32")], "crate::saved_native_reader::stop_sound(_arg0)",
            ),
            ("ScriptCore.Audio", "Audio_SetSoundPropertyImpl") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::set_sound_property(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.Audio", "Audio_PauseGroupImpl") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::pause_sound_group(_arg0, _arg1 & 0xFF != 0)",
            ),
            ("ScriptCore.Audio", "Audio_StopGroupImpl") => (
                Void, &[Scalar("u32"), Scalar("i32")],
                "crate::saved_native_reader::stop_sound_group(_arg0, _arg1 != 0)",
            ),
            ("ScriptCore.Audio", "Audio_CreateSoundImpl") => (
                Scalar("u32"), &[AbiKind::WideString],
                "unsafe { crate::native::create_sound(_arg0) }",
            ),
            ("ScriptCore.Audio", "Audio_StartSoundByIdImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "crate::saved_native_reader::start_sound_by_id(_arg0)",
            ),
            ("ScriptCore.Audio", "Audio_MuteAllObjectSoundsImpl") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::mute_all_object_sounds(_arg0, _arg1 != 0)",
            ),
            ("ScriptCore.Audio", "Audio_StopSoundArrayImpl") => (
                Scalar("i8"), &[Scalar("u32")],
                "crate::saved_native_reader::sound_arrays::stop(_arg0)",
            ),
            ("ScriptCore.Audio", "Audio_SetSoundArrayGainImpl") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("f32")],
                "crate::saved_native_reader::sound_arrays::set_gain(_arg0, _arg1)",
            ),
            ("ScriptCore.Audio", "Audio_StopObjectSoundImpl") => (
                Void, &[Scalar("u64"), Scalar("u32")], "crate::saved_native_reader::stop_object_sound(_arg0, Some(_arg1))",
            ),
            ("ScriptCore.Audio", "Audio_StopAllObjectSoundImpl") => (
                Void, &[Scalar("u64")], "crate::saved_native_reader::stop_object_sound(_arg0, None)",
            ),
            ("ScriptCore.World", "World_LightGetDimmerImpl") => (
                Scalar("f32"), &[Scalar("u64")], "crate::saved_native_reader::light_dimmer(_arg0)",
            ),
            ("ScriptCore.World", "World_LightSetDimmerImpl") => (
                Void, &[Scalar("u64"), Scalar("f32")], "crate::saved_native_reader::set_light_dimmer(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_LightSetColorImpl") => (
                Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::set_light_color(_arg0, _arg1, _arg2, _arg3)",
            ),
            ("ScriptCore.World", "World_GetGlobalObjectManagerId") => (
                Scalar("u64"),
                &[],
                "crate::saved_native_reader::global_object_manager_id()",
            ),
            ("ScriptCore.World", "World_SetStartTime") => (
                Void, &[Scalar("i64")], "crate::ambient_world::set_start_time(_arg0)",
            ),
            ("ScriptCore.World", "World_SetAdvancedTime") => (
                Void, &[Scalar("i64")], "crate::ambient_world::set_advanced_time(_arg0)",
            ),
            ("ScriptCore.WeatherControl", "WeatherControl_SetSettings") => (
                Void, &[Pointer], "crate::weather::set_settings(unsafe { crate::native::float_array(_arg0) })",
            ),
            ("ScriptCore.WeatherControl", "WeatherControl_GetSettings") => (
                Pointer, &[], "crate::weather::settings_result()",
            ),
            ("ScriptCore.GameUtils", "GameUtils_SetWeatherOverride") => (
                Void, &[Scalar("f32"), Scalar("f32")], "crate::clouds::set_override(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_RandomizeCloudinessImmediately") => (
                Void, &[Scalar("f32")], "crate::clouds::randomize(_arg0)",
            ),
            ("ScriptCore.World", "World_LotSetDisplayLevelImpl") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::display_level::set_display_level(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_LotRoofUpImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::display_level::roof_up(_arg0)",
            ),
            ("ScriptCore.World", "World_LotChangeDisplayLevelImpl") => (
                Void, &[Scalar("u64"), Scalar("i8")],
                "crate::saved_native_reader::display_level::change_display_level(_arg0, _arg1 != 0)",
            ),
            ("ScriptCore.World", "World_LotGetDisplayLevelInfoImpl") => (
                AbiKind::Aggregate(24), &[Scalar("u64")],
                "NativeAggregate24(crate::saved_native_reader::display_level::display_level_info(_arg0))",
            ),
            ("ScriptCore.World", "World_SetActiveLotImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::display_level::set_active_lot(_arg0)",
            ),
            ("ScriptCore.World", "World_SetFocusLotImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::lot_focus::set_focus_lot(_arg0)",
            ),
            ("ScriptCore.World", "World_GetNumPonds") => (
                Scalar("u32"), &[Scalar("u64")], "crate::saved_native_reader::ponds::pond_count(_arg0)",
            ),
            ("ScriptCore.World", "World_CapturePhoto") => (
                Void, &[Scalar("u32"), Pointer, Pointer],
                "crate::photo_capture::request(_arg0, unsafe { crate::native::object_ids(_arg1) }, _arg2)",
            ),
            ("ScriptCore.World", "World_GetPondAtPoint") => (
                Scalar("u32"), &[Scalar("u64"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::ponds::pond_at_point(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            ("ScriptCore.World", "World_GetPondInfo") => (
                Scalar("i8"), &[Scalar("u32"), Scalar("u64"), Pointer],
                "unsafe { crate::saved_native_reader::ponds::pond_info(_arg0, _arg1, _arg2) }",
            ),
            ("ScriptCore.World", "World_HasAnyRoofOrFloorAbovePosImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::roof_above::at_position(crate::native::read_vector3(_arg0.0))",
            ),
            ("ScriptCore.World", "World_HasAnySnowAtPoint") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::snow::has_any_snow(crate::native::read_vector3(_arg0.0))",
            ),
            ("ScriptCore.World", "World_GetPondLevelImpl") => (
                Scalar("i8"), &[Scalar("f32"), Scalar("f32"), Pointer],
                "unsafe { crate::saved_native_reader::ponds::pond_level(_arg0, _arg1, _arg2) }",
            ),
            ("ScriptCore.World", "World_HasAnyValidRainPuddlesOnLotImpl") => (
                Scalar("i8"), &[Scalar("u64")], "crate::saved_native_reader::puddles::has_rain_puddles(_arg0)",
            ),
            ("ScriptCore.World", "World_ForceMoonCycleImpl") => (
                Void, &[Scalar("i32")], "crate::lunar_cycle::force_cycle(_arg0)",
            ),
            ("ScriptCore.World", "World_SetMoonCycleImpl") => (
                Void, &[Scalar("i32")], "crate::lunar_cycle::set_cycle(_arg0)",
            ),
            ("ScriptCore.World", "World_GetMoonCycleImpl") => (
                Scalar("i32"), &[], "crate::lunar_cycle::cycle()",
            ),
            ("ScriptCore.World", "World_ForceMoonPhaseImpl") => (
                Void, &[Scalar("i32")], "crate::lunar_cycle::force_phase(_arg0)",
            ),
            ("ScriptCore.World", "World_SetMoonPhaseImpl") => (
                Void, &[Scalar("i32")], "crate::lunar_cycle::set_phase(_arg0)",
            ),
            ("ScriptCore.World", "World_GetMoonPhaseImpl") => (
                Scalar("i32"), &[], "crate::lunar_cycle::phase()",
            ),
            ("ScriptCore.World", "World_GetNumDaysUntilFullMoonImpl") => (
                Scalar("i32"), &[], "crate::lunar_cycle::days_until_full()",
            ),
            ("ScriptCore.World", "World_GetSunriseTime") => (
                Scalar("f32"), &[], "crate::sky_time::sunrise()",
            ),
            ("ScriptCore.World", "World_GetSunsetTime") => (
                Scalar("f32"), &[], "crate::sky_time::sunset()",
            ),
            ("ScriptCore.ScriptProxy", "ScriptProxy_SetResetState") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::set_reset_state(_arg0, _arg1);",
            ),
            ("ScriptCore.GameUtils", "GameUtils_IsWorldInstalled") => (
                Scalar("i8"), &[Scalar("u32")],
                "crate::world_name::is_installed(_arg0)",
            ),
            ("ScriptCore.World", "World_IsPosInsideGreenhouseImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::is_pos_inside_greenhouse(crate::native::read_vector3(_arg0.0))",
            ),
            ("ScriptCore.World", "World_GetTerrainTypeImpl") => (
                Scalar("i32"), &[Scalar("f32"), Scalar("f32"), Scalar("i32")],
                "crate::saved_native_reader::terrain_type(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetTerrainSurfaceTypeImpl") => (
                Scalar("i32"), &[Scalar("f32"), Scalar("f32"), Scalar("i32")],
                "crate::saved_native_reader::rooms::terrain_surface::index(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_IsPositionOutsideImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12)],
                "crate::saved_native_reader::is_position_outside(crate::native::read_vector3(_arg0.0))",
            ),
            ("ScriptCore.World", "World_GetRoomIdAtPosImpl") => (
                Scalar("i16"), &[AbiKind::Aggregate(12), Scalar("i32")],
                "crate::saved_native_reader::room_at_position(crate::native::read_vector3(_arg0.0), _arg1)",
            ),
            ("ScriptCore.World", "World_GetRoomIdAtPosOnLotImpl") => (
                Scalar("i16"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32")],
                "crate::saved_native_reader::rooms::at_position(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            ("ScriptCore.World", "World_GetDoorRoomsImpl") => (
                Pointer, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_native_reader::door_rooms(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_GetConnectedRoomsImpl") => (
                Pointer, &[Scalar("u64"), Scalar("i32"), Scalar("i32")],
                "crate::saved_native_reader::rooms::connected(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetInsideRoomsAtLevelImpl") => (
                Pointer, &[Scalar("u64"), Scalar("i32"), Scalar("i32")],
                "crate::saved_native_reader::rooms::inside(_arg0, _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetLotFrontDoorImpl") => (
                Scalar("u64"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::rooms::front_door(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_GetInformationAboutRoomImpl") => (
                AbiKind::Aggregate(24), &[Scalar("u64"), Scalar("i32"), Scalar("i32")],
                "NativeAggregate24(crate::saved_native_reader::rooms::information(_arg0, _arg1, _arg2))",
            ),
            ("ScriptCore.World", "World_SetFloorFeaturesImpl") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32"), Scalar("i8"), Scalar("u16")],
                "crate::saved_native_reader::rooms::features::set(_arg0, _arg1.0, _arg2, _arg3 != 0, _arg4);",
            ),
            ("ScriptCore.World", "World_HasFloorFeaturesImpl") => (
                Scalar("i8"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32"), Scalar("u16")],
                "crate::saved_native_reader::rooms::features::has(_arg0, _arg1.0, _arg2, _arg3)",
            ),
            ("ScriptCore.World", "World_HasFloorFeaturesWorldPosImpl") => (
                Scalar("i8"), &[AbiKind::Aggregate(12), Scalar("i32"), Scalar("u16")],
                "crate::saved_native_reader::puddles::world_feature(crate::native::read_vector3(_arg0.0), _arg1, _arg2)",
            ),
            ("ScriptCore.World", "World_GetTilesWithFloorFeaturesImpl") => (
                Pointer, &[Scalar("u64"), Scalar("i32"), Scalar("i32"), Scalar("u16")],
                "crate::saved_native_reader::rooms::features::tiles(_arg0, _arg1, _arg2, _arg3)",
            ),
            ("ScriptCore.World", "World_GetFloorSurfaceTypeImpl") => (
                Pointer, &[Scalar("u64"), AbiKind::Aggregate(12)],
                "crate::saved_native_reader::rooms::surface::name(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            ("ScriptCore.World", "World_GetFloorFeatureMaskImpl") => (
                Scalar("u16"), &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32")],
                "crate::saved_native_reader::rooms::features::mask(_arg0, _arg1.0)",
            ),
            ("ScriptCore.World", "World_AddObjectToObjectManagerImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::add_object_to_manager(_arg0);",
            ),
            ("ScriptCore.World", "World_AddObjectToObjectManagersImpl") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32"), AbiKind::Aggregate(12), Scalar("u32")],
                "crate::saved_native_reader::add_object_to_managers(_arg0, _arg1, crate::native::read_vector3(_arg2.0), crate::native::read_vector3(_arg4.0))",
            ),
            ("ScriptCore.World", "World_AddObjectToSceneImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::add_object_to_scene(_arg0);",
            ),
            ("ScriptCore.World", "World_RemoveObjectFromObjectManagerImpl") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::remove_object_from_manager(_arg0);",
            ),
            ("ScriptCore.World", "World_GetManagerIdForObject") => (
                Scalar("u64"), &[Scalar("u64")],
                "crate::saved_native_reader::object_manager_id(_arg0)",
            ),
            ("ScriptCore.World", "World_MoveObjectToObjectManager") => (
                Void, &[Scalar("u64"), Scalar("u64")],
                "crate::saved_native_reader::move_object_to_manager(_arg0, _arg1);",
            ),
            ("ScriptCore.World", "World_ObjectSetHiddenFlags") => (
                Void, &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::set_object_hidden(_arg0, _arg1);",
            ),
            ("ScriptCore.World", "World_ObjectResetParentVisibilityFlags") => (
                Void, &[Scalar("u64")],
                "crate::saved_native_reader::reset_parent_visibility(_arg0);",
            ),
            ("ScriptCore.World", "World_ObjectSetModel") => (
                Void, &[Scalar("u64"), AbiKind::WideString, Scalar("u32")],
                "crate::saved_native_reader::object_set_model(_arg0, unsafe {crate::native::model_name_hash(_arg1)}, _arg2);",
            ),
            ("ScriptCore.World", "World_ObjectSetMaterial") => (
                Void, &[Scalar("u64"), AbiKind::WideString, Scalar("f32"), Scalar("i8")],
                "crate::saved_native_reader::update_appearance(_arg0, unsafe {crate::native::appearance_name(_arg1)}.map(|name| oh_world::native_objects::appearance::Command::Material{name, duration:_arg2, transition:_arg3!=0}), \"World_ObjectSetMaterial\");",
            ),
            ("ScriptCore.World", "World_ObjectSetGeometryVisibilityState") => (
                Void, &[Scalar("u64"), AbiKind::WideString],
                "crate::saved_native_reader::update_appearance(_arg0, unsafe {crate::native::appearance_name(_arg1)}.map(oh_world::native_objects::appearance::Command::Geometry), \"World_ObjectSetGeometryVisibilityState\");",
            ),
            ("ScriptCore.World", "World_ObjectSetVisualOverride") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer],
                "crate::saved_native_reader::set_visual_override(_arg0, _arg1, unsafe { crate::native::float_array(_arg2) })",
            ),
            ("ScriptCore.World", "World_ObjectSetOpacity") => (
                Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::update_appearance(_arg0, Some(oh_world::native_objects::appearance::Command::Opacity{target:_arg1,duration:_arg2}), \"World_ObjectSetOpacity\");",
            ),
            ("ScriptCore.World", "World_ObjectSetColorTint") => (
                Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::update_appearance(_arg0, Some(oh_world::native_objects::appearance::Command::ColorTint{rgb:[_arg1,_arg2,_arg3],duration:_arg4,explicit:false}), \"World_ObjectSetColorTint\");",
            ),
            // In 1.67.2 the explicit transition packs the first RGB triplet
            // twice and reads the fourth float as the duration.
            ("ScriptCore.World", "World_ObjectSetColorTintTransition") => (
                Void, &[Scalar("u64"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32"), Scalar("f32")],
                "crate::saved_native_reader::update_appearance(_arg0, Some(oh_world::native_objects::appearance::Command::ColorTint{rgb:[_arg1,_arg2,_arg3],duration:_arg4,explicit:true}), \"World_ObjectSetColorTintTransition\");",
            ),
            ("ScriptCore.World", "World_ObjectEnableFootprint") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Scalar("i8")],
                "crate::saved_native_reader::footprints::enable_import(_arg0, _arg1, _arg2 != 0)",
            ),
            ("ScriptCore.World", "World_ObjectGetFootprintExtents") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32"), Pointer, Pointer, Pointer],
                "unsafe { crate::native::write_footprint_extents(_arg0, _arg1, _arg2, _arg3, _arg4) }",
            ),
            ("ScriptCore.World", "World_ObjectIsFootprintEnabled") => (
                Scalar("i8"), &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::footprints::is_enabled(_arg0, _arg1)",
            ),
            ("ScriptCore.World", "World_ObjectResetFootprintState") => (
                Scalar("i8"), &[Scalar("u64")],
                "crate::saved_native_reader::footprints::reset(_arg0)",
            ),
            ("ScriptCore.World", "World_ObjectGetHiddenFlags") => (
                Scalar("u32"), &[Scalar("u64")],
                "crate::saved_native_reader::object_hidden_flags(_arg0)",
            ),
            ("ScriptCore.World", "World_ObjectSetPosition") => (
                Void, &[Scalar("u64"), AbiKind::Aggregate(12), Scalar("i32")],
                "crate::saved_native_reader::world_object_set_position(_arg0, crate::native::read_vector3(_arg1.0), _arg2);",
            ),
            ("ScriptCore.World", "World_SetRoomMarkerSeed") => (
                Void, &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::set_room_marker_seed(_arg0, _arg1);",
            ),
            ("ScriptCore.World", "World_ClearRoomMarkerSeed") => (
                Void, &[Scalar("u64"), Scalar("u32")],
                "crate::saved_native_reader::clear_room_marker_seed(_arg0, _arg1);",
            ),
            ("ScriptCore.World", "World_LotSetDetailPriority") => (
                Void, &[Scalar("u64"), Scalar("i32")],
                "crate::saved_lot_detail::set_priority(_arg0, _arg1);",
            ),
            ("ScriptCore.World", "World_ResourceExistsImpl") => (
                Scalar("i8"),
                &[AbiKind::Aggregate(16)],
                "crate::resources::resource_exists(_arg0.0)",
            ),
            ("ScriptCore.World", "World_DeleteTravelDBResource") => (
                Scalar("i8"),
                &[AbiKind::Aggregate(16)],
                "crate::photo_resource::delete(_arg0.0)",
            ),
            ("ScriptCore.UIManager", "UIManager_GetSaveGameMetadataImpl") => (
                Pointer,
                &[AbiKind::WideString, Pointer, Pointer],
                "unsafe { crate::saved_menu_metadata::get(crate::wide_path(_arg0).as_deref().unwrap_or_default(), _arg1.cast(), _arg2.cast()) }",
            ),
            ("ScriptCore.UIManager", "UIManager_GetMainWindowImpl") => {
                (Scalar("u32"), &[], "crate::windows::main_window()")
            }
            ("ScriptCore.UIManager", "UIManager_GetClassIDImpl") => (
                Scalar("u32"),
                &[Scalar("u32")],
                "crate::windows::class_id(_arg0)",
            ),
        ("ScriptCore.UIManager", "UIManager_GetInstanceIDImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::instance_id(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_GetCustomControlIDImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::custom_control_id(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_GetPickInfoImpl") => (
            Void,
            &[Scalar("u32"), Pointer, Pointer, Pointer, Pointer, Pointer, Pointer, Pointer],
            "unsafe { crate::windows::pick::get(_arg0, [_arg1, _arg2, _arg3, _arg4, _arg5, _arg6, _arg7]) };",
        ),
        ("ScriptCore.UIManager", "UIManager_GetChildByIDImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("u32"), Scalar("i8")],
            "crate::windows::child_by_id(_arg0, _arg1, _arg2 != 0)",
        ),
        ("ScriptCore.UIManager", "UIManager_InitUIHierarchyImpl") => {
            (Void, &[], "crate::windows::init_ui_hierarchy();")
        }
        ("ScriptCore.UIManager", "UIManager_UpdateResolutionImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i32")],
            "crate::windows::update_resolution(_arg0, _arg1);",
        ),
        ("ScriptCore.UIManager", "UIManager_InitMapTagSystemImpl") => (
            Void,
            &[
                AbiKind::Aggregate(8),
                Scalar("f32"), Scalar("f32"), Scalar("f32"),
                Scalar("f32"), Scalar("f32"), Scalar("f32"),
                Scalar("f32"), Scalar("f32"), Scalar("f32"),
                AbiKind::Aggregate(16), Scalar("f32"), Scalar("f32"), Scalar("u32"),
            ],
            "crate::windows::map_tags::init(_arg0.0, [_arg1, _arg2, _arg3, _arg4, _arg5, _arg6, _arg7, _arg8, _arg9], _arg10.0, [_arg11, _arg12], _arg13);",
        ),
        ("ScriptCore.UIManager", "UIManager_UpdateMapTagCameraImpl") => {
            (Void, &[], "crate::windows::map_tags::update_camera();")
        }
        ("ScriptCore.UIManager", "UIManager_UpdateMapTagsImpl") => {
            (Void, &[], "crate::windows::map_tags::update_tags();")
        }
        ("ScriptCore.UIManager", "UIManager_GetMapTagInfoImpl") => (
            Scalar("i8"), &[Scalar("u64"), Pointer, Pointer],
            "unsafe { crate::saved_native_reader::map_tag::info(_arg0, _arg1, _arg2) }",
        ),
        ("ScriptCore.UIManager", "UIManager_CullMapTagByPositionImpl") => (
            Scalar("i8"), &[AbiKind::Aggregate(12)],
            "crate::windows::map_tags::visible(crate::native::read_vector3(_arg0.0))",
        ),
        ("ScriptCore.UIManager", "UIManager_ShutdownMapTagSystemImpl") => {
            (Void, &[], "crate::windows::map_tags::shutdown();")
        }
        ("ScriptCore.World", "World_WinAttachToObjImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u64"), AbiKind::Aggregate(12), AbiKind::Aggregate(8),
                Scalar("i8"), Scalar("i8"), Scalar("i8")],
            "crate::windows::map_tags::attach_object(_arg0, _arg1, _arg2.0, _arg3.0, _arg4 != 0, _arg5 != 0, _arg6 != 0);",
        ),
        ("ScriptCore.World", "World_WinAttachToWorldPositionImpl") => (
            Void,
            &[Scalar("u32"), AbiKind::Aggregate(12), AbiKind::Aggregate(8),
                Scalar("i8"), Scalar("i8"), Scalar("i8"), Scalar("i8")],
            "crate::windows::map_tags::attach_point(_arg0, _arg1.0, _arg2.0, _arg3 != 0, _arg4 != 0, _arg5 != 0, _arg6 != 0);",
        ),
        ("ScriptCore.World", "World_WinDetachFromWorldPositionImpl" | "World_WinDetachFromObjImpl") => (
            Void, &[Scalar("u32"), Scalar("i8"), Scalar("i8")],
            "crate::windows::map_tags::detach(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.World", "World_SetMapTagStickToScreenBoundsImpl") => (
            Void, &[Scalar("u32"), Scalar("i8")],
            "crate::windows::map_tags::set_sticky(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.World", "World_ForceMaptagTickImpl") => (
            Void, &[Scalar("u32")],
            "crate::windows::map_tags::force_tick(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetUInt32PropertyImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::uint32_property(_arg0, _arg1).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetUInt32PropertyImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_SetUInt32PropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "if !crate::windows::set_uint32_property(_arg0, _arg1, _arg2) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetUInt32PropertyImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_DestroyWindowImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::destroy_window(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_DestroyDrawableImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::destroy_drawable(_arg0);",
        ),
        (
            "ScriptCore.UIManager",
            "UIManager_DestroyUIImageImpl" | "UIManager_DestroyUIHitMaskImpl",
        ) => (
            Void,
            &[Scalar("u32")],
            "crate::windows::destroy_image(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetCursorPositionImpl") => (
            Void,
            &[Pointer],
            "unsafe { crate::windows::cursor_position(_arg0) };",
        ),
        ("ScriptCore.UIManager", "UIManager_SetCursorPositionImpl") => (
            Void,
            &[Pointer],
            "unsafe { crate::windows::set_cursor_position(_arg0) };",
        ),
        ("ScriptCore.UIManager", "UIManager_GetCaptureTargetImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::input::get_capture(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_GetFocusImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::input::get_focus(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_SetCaptureTargetImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("i32")],
            "crate::windows::input::set_capture(_arg0, _arg1, _arg2 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_ReleaseCaptureImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::input::release_capture(_arg0, _arg1);",
        ),
        ("ScriptCore.UIManager", "UIManager_SetFocusImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::input::set_focus(_arg0, _arg1);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetWindowFromPointImpl") => (
            Scalar("u32"),
            &[Pointer],
            "crate::windows::window_from_point(unsafe { crate::windows::read_point(_arg0) })",
        ),
        ("ScriptCore.UIManager", "UIManager_LoadLayoutAndAddToWindowByIDImpl") => (
            Scalar("u32"),
            &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "crate::windows::load_layout_by_id(_arg0, _arg1, _arg2, _arg3)",
        ),
        ("ScriptCore.UIManager", "UIManager_LoadLayoutImpl") => (
            Scalar("u32"),
            &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
            "crate::windows::load_layout_detached(_arg0, _arg1, _arg2)",
        ),
        ("ScriptCore.UIManager", "UIManager_LoadLayoutAndAddToWindowImpl") => (
            Scalar("u32"),
            &[Scalar("u64"), Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "crate::windows::load_layout_into(_arg0, _arg1, _arg2, _arg3)",
        ),
        ("ScriptCore.UIManager", "UIManager_GetChildByIndexImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("u32")],
            "match crate::windows::child_by_index(_arg0, _arg1) { Some(child) => child, None => { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetChildByIndexImpl\"); 0 } }",
        ),
        ("ScriptCore.UIManager", "UIManager_MoveDrawOrderImpl") => (
            Void,
            &[Scalar("u32"), Scalar("i32")],
            "crate::windows::move_draw_order(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetPhysicalAreaImpl") => (
            Void,
            &[Scalar("u32"), Pointer],
            "if !unsafe { crate::windows::physical_area_into(_arg0, _arg1) } { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetPhysicalAreaImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_WindowScreenTransformImpl") => (
            Void,
            &[Scalar("u32"), Pointer, Pointer, Scalar("i32")],
            "if !unsafe { crate::windows::window_screen_transform_into(_arg0, _arg1, _arg2, _arg3 != 0) } { crate::saved_native_reader::record_initialization_stub(\"UIManager_WindowScreenTransformImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_GetThumbnailImageImpl") => (
            Scalar("u32"),
            &[
                AbiKind::Aggregate(16), Scalar("u64"), Scalar("i32"), Scalar("u32"),
                Scalar("i32"), Scalar("i8"), Scalar("i32"), Scalar("i32"),
                Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("i8"), Scalar("u32"),
            ],
            "crate::windows::thumbnail_image(_arg0.0, _arg1, _arg2, _arg3, _arg4, _arg5 != 0, _arg6, _arg7, _arg8, _arg9, _arg10, _arg11 != 0, _arg12).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetThumbnailImageImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_GetDrawablePropertyImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "crate::windows::drawable_property(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetDrawablePropertyImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_GetImagePropertyImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "crate::windows::image_property(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetImagePropertyImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_SetImagePropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "if !crate::windows::set_image_property(_arg0, _arg1, _arg2, _arg3) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetImagePropertyImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_NewEffectImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::new_effect(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_DestroyEffectImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::destroy_effect(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_TriggerEffectImpl") => (
            Void,
            &[Scalar("u32"), Scalar("i8")],
            "crate::windows::trigger_effect(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_ResetEffectImpl") => (
            Void,
            &[Scalar("u32"), Scalar("i8")],
            "crate::windows::reset_effect(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_InvalidateImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::invalidate(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_SetFloatPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("f32")],
            "if !crate::windows::set_float_property(_arg0, _arg1, _arg2) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetFloatPropertyImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_GetVector2FloatPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Pointer],
            "if !unsafe { crate::windows::vector2_float_into(_arg0, _arg1, _arg2) } { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetVector2FloatPropertyImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_SetVector2FloatPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Pointer],
            "if !unsafe { crate::windows::set_vector2_float_from(_arg0, _arg1, _arg2.cast_const()) } { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetVector2FloatPropertyImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_EffectListGenericImpl") => (
            Scalar("i32"),
            &[Scalar("u32"), Scalar("u32"), Scalar("i32"), Scalar("u32")],
            "crate::windows::effect_list(_arg0, _arg1, _arg2, _arg3).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_EffectListGenericImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_AddTriggerHookImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), AbiKind::WideString, Scalar("i32"), Scalar("i32"), Scalar("i32")],
            "unsafe { crate::native::add_trigger_hook(_arg0, _arg1, _arg2, _arg3, _arg4) }",
        ),
        ("ScriptCore.UIManager", "UIManager_ActivateTriggerHookImpl") => (
            Scalar("i8"),
            &[Scalar("u32")],
            "i8::from(crate::windows::activate_trigger_hook(_arg0, true))",
        ),
        ("ScriptCore.UIManager", "UIManager_DeactivateTriggerHookImpl") => (
            Scalar("i8"),
            &[Scalar("u32")],
            "i8::from(crate::windows::activate_trigger_hook(_arg0, false))",
        ),
        ("ScriptCore.UIManager", "UIManager_RemoveTriggerHookImpl") => (
            Scalar("i8"),
            &[Scalar("u32")],
            "i8::from(crate::windows::remove_trigger_hook(_arg0))",
        ),
        ("ScriptCore.UIManager", "UIManager_SetupScrollbarsImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("u32")],
            "if !crate::windows::setup_scrollbars(_arg0, _arg1, _arg2) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetupScrollbarsImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_ComboBoxGenericImpl") => (
            Scalar("i32"),
            &[Scalar("u32"), Scalar("u32"), Scalar("i32"), AbiKind::WideString],
            "unsafe { crate::native::combo_box_generic(_arg0, _arg1, _arg2, _arg3) }",
        ),
        ("ScriptCore.UIManager", "UIManager_ComboBoxGetValueImpl") => (
            Pointer, &[Scalar("u32"), Scalar("i32")],
            "crate::windows::combo::get_value(_arg0, _arg1)",
        ),
        ("ScriptCore.UIManager", "UIManager_GridGenericImpl") => (
            Scalar("i8"),
            &[Scalar("u32"), Scalar("u32"), Pointer, Pointer, Pointer, Pointer],
            "if let Some(result) = unsafe { crate::windows::grid_generic_from(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5) } { result } else { crate::saved_native_reader::record_initialization_stub(\"UIManager_GridGenericImpl\"); 0 }",
        ),
        ("ScriptCore.UIManager", "UIManager_LoadUIImageImpl") => (
            Scalar("u32"),
            &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
            "crate::windows::load_ui_image(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_LoadUIImageImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_LoadUIHitMaskImpl") => (
            Scalar("u32"),
            &[Scalar("u64"), Scalar("u32"), Scalar("u32")],
            "crate::windows::load_ui_hit_mask(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_LoadUIHitMaskImpl\"); 0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_InvalidateCursorImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::invalidate_cursor(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_SetOverrideCursorImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::set_override_cursor(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetWindowCursorImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::window_cursor(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_RegisterWindowCursorImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Pointer, Scalar("i32")],
            "crate::windows::register_window_cursor(_arg0, _arg1, unsafe { crate::windows::read_point(_arg2) }, _arg3 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_IsWindowAttachedImpl") => (
            Scalar("i8"),
            &[Scalar("u32")],
            "i8::from(crate::windows::is_window_attached(_arg0))",
        ),
        ("ScriptCore.UIManager", "UIManager_RegisterCustomControlFactoryImpl") => (
            Void,
            &[Scalar("u32"), Scalar("i32")],
            "crate::windows::register_custom_control_factory(_arg0, _arg1 != 0);",
        ),
        ("ScriptCore.UIManager", "UIManager_RegisterCustomControlDelegatesImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Scalar("u16"), Pointer, Pointer],
            "crate::windows::register_custom_control_delegates(_arg0, _arg1, _arg2, _arg3, _arg4);",
        ),
        ("ScriptCore.GameUtils", "GameUtils_EnableSceneDraw") => (
            Void,
            &[Scalar("i32")],
            "crate::windows::enable_scene_draw(_arg0 != 0);",
        ),
        ("ScriptCore.GameUtils", "GameUtils_InitSceneWindowImpl") => (
            Void,
            &[],
            "crate::windows::init_scene_window();",
        ),
        ("ScriptCore.UIManager", "UIManager_SetRectFloatPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Pointer],
            "unsafe { crate::windows::set_rect_float_from(_arg0, _arg1, _arg2.cast_const()) }",
        ),
        ("ScriptCore.UIManager", "UIManager_SetStringPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), AbiKind::WideString],
            "unsafe { crate::native::set_window_string(_arg0, _arg1, _arg2) }",
        ),
        ("ScriptCore.UIManager", "UIManager_GetStringPropertyImpl") => (
            Pointer, &[Scalar("u32"), Scalar("u32")],
            "crate::windows::string_property(_arg0, _arg1)",
        ),
        ("ScriptCore.UIManager", "UIManager_TextAutoSizeImpl") => (
            Void, &[Scalar("u32"), Scalar("i32")],
            "crate::windows::text_auto_size(_arg0, _arg1 != 0)",
        ),
        ("ScriptCore.UIManager", "UIManager_ShutdownLayoutImpl") => (
            Void, &[Scalar("u32")],
            "crate::windows::shutdown_layout(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_DestroyLayoutImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::destroy_layout(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetParentWindowImpl") => (
            Scalar("u32"),
            &[Scalar("u32")],
            "crate::windows::parent_window(_arg0)",
        ),
        ("ScriptCore.UIManager", "UIManager_AddChildImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32")],
            "if !crate::windows::add_child_window(_arg0, _arg1) { crate::saved_native_reader::record_initialization_stub(\"UIManager_AddChildImpl\"); }",
        ),
        ("ScriptCore.UIManager", "UIManager_GetFloatPropertyImpl") => (
            Scalar("f32"),
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::float_property(_arg0, _arg1).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetFloatPropertyImpl\"); 0.0 })",
        ),
        ("ScriptCore.UIManager", "UIManager_GetRectFloatPropertyImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32"), Pointer],
            "match crate::windows::rect_float_property(_arg0, _arg1) { Some(rect) => unsafe { crate::windows::write_rect(_arg2, rect) }, None => crate::saved_native_reader::record_initialization_stub(\"UIManager_GetRectFloatPropertyImpl\") }",
        ),
        ("ScriptCore.UIManager", "UIManager_RegisterEventImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::register_event(_arg0, _arg1);",
        ),
        ("ScriptCore.UIManager", "UIManager_DeRegisterEventImpl") => (
            Void,
            &[Scalar("u32"), Scalar("u32")],
            "crate::windows::deregister_event(_arg0, _arg1);",
        ),
        ("ScriptCore.UIManager", "UIManager_DeRegisterAllEventsImpl") => (
            Void,
            &[Scalar("u32")],
            "crate::windows::deregister_all_events(_arg0);",
        ),
        ("ScriptCore.UIManager", "UIManager_GetWindowByExportIDImpl") => (
            Scalar("u32"),
            &[Scalar("u32"), Scalar("i32")],
            "crate::windows::exported_window(_arg0, _arg1)",
        ),
            ("ScriptCore.StopWatch", "StopWatch_CreateStopwatch") => (
                Scalar("u32"),
                &[Scalar("i32")],
                "crate::stopwatch::create(_arg0)",
            ),
            ("ScriptCore.StopWatch", "StopWatch_DestroyStopwatch") => {
                (Void, &[Scalar("u32")], "crate::stopwatch::destroy(_arg0);")
            }
            ("ScriptCore.StopWatch", "StopWatch_StartStopwatch") => {
                (Void, &[Scalar("u32")], "crate::stopwatch::start(_arg0);")
            }
            ("ScriptCore.StopWatch", "StopWatch_StopStopwatch") => {
                (Void, &[Scalar("u32")], "crate::stopwatch::stop(_arg0);")
            }
            ("ScriptCore.StopWatch", "StopWatch_ResetStopwatch") => {
                (Void, &[Scalar("u32")], "crate::stopwatch::reset(_arg0);")
            }
            ("ScriptCore.StopWatch", "StopWatch_RestartStopwatch") => {
                (Void, &[Scalar("u32")], "crate::stopwatch::restart(_arg0);")
            }
            ("ScriptCore.StopWatch", "StopWatch_GetElapsedTimeStopwatch") => (
                Scalar("u32"),
                &[Scalar("u32")],
                "crate::stopwatch::elapsed(_arg0)",
            ),
            ("ScriptCore.StopWatch", "StopWatch_GetElapsedTimeFloatStopwatch") => (
                Scalar("f32"),
                &[Scalar("u32")],
                "crate::stopwatch::elapsed_f32(_arg0)",
            ),
            ("ScriptCore.StopWatch", "StopWatch_SetElapsedTimeStopwatch") => (
                Void,
                &[Scalar("u32"),Scalar("u32")],
                "crate::stopwatch::set_elapsed(_arg0, _arg1);",
            ),
            ("ScriptCore.StopWatch", "StopWatch_SetElapsedTimeFloatStopwatch") => (
                Void,
                &[Scalar("u32"),Scalar("f32")],
                "crate::stopwatch::set_elapsed_f32(_arg0, _arg1);",
            ),
            ("ScriptCore.StopWatch", "StopWatch_IsRunningStopwatch") => (
                Scalar("i8"),
                &[Scalar("u32")],
                "crate::stopwatch::is_running(_arg0)",
            ),
            ("ScriptCore.OnlineFeatures","OnlineFeaturesHost_IsSims3ServiceUnreachable")=>(Scalar("i8"),&[],"crate::online::unreachable()"),
            ("ScriptCore.OnlineFeatures","OnlineFeaturesHost_IsStatusUpdateComplete")=>(Scalar("i8"),&[],"crate::online::complete()"),
            ("ScriptCore.OnlineFeatures", "OnlineFeaturesHost_Login") => (
                Scalar("u32"),
                &[AbiKind::WideString, AbiKind::WideString, Pointer],
                "unsafe { crate::native::offline_login(_arg2) }",
            ),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_IsLoggedIn") => (
                Scalar("i8"), &[], "crate::native::SERVICES.is_logged_in()",
            ),
            ("ScriptCore.VideoRecorder", "VideoRecorder_GetStatus") => (
                Scalar("u32"), &[], "crate::native::SERVICES.recording_status()",
            ),
            ("ScriptCore.SocialFeatures", "SocialFeaturesHost_GetAvailableTravelSlot") => {
                (Scalar("i32"), &[], "crate::social::passport::available()")
            }
            ("ScriptCore.VideoRecorder", "VideoRecorder_GetSettings") => {
                (Pointer, &[], "crate::recording::settings()")
            }
            _ => return Ok(None),
        };
    if result != required_result || arguments != required_args {
        return Err("installed native binding has an unsupported signature".to_owned());
    }
    Ok(Some(body))
}

/// Generates Windows x64 extern-system exports for Sims3Common and UTFConnector.
///
/// UTFConnector imports are silent in the Sims3Common trace. Only verified
/// ScriptCore UI and simulator pairs share native handlers across modules.
/// Import declarations with an ambiguous export name each receive a distinct alias.
pub fn generate_stubs(json: &str) -> Result<GeneratedStubs, GenerateError> {
    let rows: Vec<Import> = serde_json::from_str(json).map_err(GenerateError::Json)?;
    let mut groups = BTreeMap::<String, Vec<ValidatedImport>>::new();
    let mut method_defs = BTreeSet::new();
    let mut errors = Vec::new();
    let mut aggregates = BTreeSet::new();

    for row in rows {
        let module = row.module.to_ascii_lowercase();
        let trace = match module.as_str() {
            "sims3common" | "sims3common.dll" => true,
            "utfconnector" | "utfconnector.dll" => false,
            _ => continue,
        };
        let description = format!(
            "{}:{:#010x} {}!{}",
            row.assembly, row.token, row.module, row.entry_point
        );
        match ValidatedImport::new(row, trace) {
            Ok(import) => {
                let identity = (import.row.assembly.clone(), import.row.token);
                if !method_defs.insert(identity) {
                    errors.push(format!("{description}: duplicate MethodDef"));
                    continue;
                }
                for kind in import.arguments.iter().chain([&import.result]) {
                    if let AbiKind::Aggregate(size) = kind {
                        aggregates.insert(*size);
                    }
                }
                groups
                    .entry(import.row.entry_point.clone())
                    .or_default()
                    .push(import);
            }
            Err(error) => errors.push(format!("{description}: {error}")),
        }
    }
    if groups.is_empty() && errors.is_empty() {
        errors.push("manifest has no supported native imports".to_owned());
    }
    if !errors.is_empty() {
        errors.sort_unstable();
        return Err(GenerateError::Imports(errors));
    }

    let generated = emit_stubs(groups, aggregates, method_defs.len());
    Ok(generated)
}

fn emit_stubs(
    groups: BTreeMap<String, Vec<ValidatedImport>>,
    aggregates: BTreeSet<u32>,
    import_count: usize,
) -> GeneratedStubs {
    let mut rust_source =
        String::from("// Generated from an inspected Windows x64 import manifest.\n");
    for size in aggregates {
        // Win64 passes 1/2/4/8-byte aggregates as integers, all other sizes
        // indirectly. The stubs do not read their opaque bytes.
        writeln!(
            rust_source,
            "#[repr(C)]\npub struct NativeAggregate{size}([u8; {size}]);"
        )
        .unwrap();
    }
    let entry_point_count = groups.len();
    let originals: BTreeSet<_> = groups.keys().cloned().collect();
    let mut aliases = Vec::new();
    let mut symbol_index = 0usize;
    let mut function_index = 0usize;
    for (symbol, mut imports) in groups {
        imports.sort_unstable_by(|left, right| {
            (&left.row.assembly, left.row.token).cmp(&(&right.row.assembly, right.row.token))
        });
        // Retain the original export. Mono uses an alias for every declaration
        // of this symbol whenever multiple MethodDefs import it.
        emit_function(&mut rust_source, &imports[0], &symbol, function_index);
        function_index += 1;
        if imports.len() > 1 || imports[0].requires_abi_alias() {
            for import in imports {
                let symbol = loop {
                    let candidate = format!("__openhood_stub_{symbol_index}");
                    symbol_index += 1;
                    if !originals.contains(&candidate) {
                        break candidate;
                    }
                };
                emit_function(&mut rust_source, &import, &symbol, function_index);
                function_index += 1;
                aliases.push(Alias {
                    assembly: import.row.assembly,
                    token: import.row.token,
                    symbol,
                });
            }
        }
    }
    GeneratedStubs {
        rust_source,
        aliases,
        import_count,
        entry_point_count,
    }
}

fn emit_function(output: &mut String, import: &ValidatedImport, symbol: &str, index: usize) {
    let params = import
        .arguments
        .iter()
        .enumerate()
        .map(|(index, kind)| format!("_arg{index}: {}", kind.rust_type()))
        .collect::<Vec<_>>()
        .join(", ");
    let body = if import.requires_abi_alias() && symbol == import.row.entry_point {
        import.original_array_body()
    } else {
        import.native_body
    };
    // A dedicated raw handler always wins. For plain string returns the
    // original symbol consumes exactly one LPWStr produced by the same body
    // that the redirected Mono declaration calls directly.
    let wrap_wide =
        body.is_none() && symbol == import.row.entry_point && import.variant_string_result;
    let body = if wrap_wide { import.native_body } else { body };
    let reads_strings = (import.trace || body.is_some())
        && import
            .arguments
            .iter()
            .zip(&import.row.arguments)
            .any(|(kind, argument)| {
                matches!(
                    kind,
                    AbiKind::AnsiString | AbiKind::WideString | AbiKind::BString
                ) && !is_secret(&argument.name)
            });
    output.push('\n');
    let safety = if reads_strings {
        output.push_str(
            "/// # Safety\n/// Non-null string arguments must be readable, NUL-terminated Mono buffers.\n",
        );
        "unsafe "
    } else {
        ""
    };
    let result = match import.result {
        AbiKind::Void => String::new(),
        kind => format!(" -> {}", kind.rust_type()),
    };
    writeln!(
        output,
        "#[export_name = {symbol:?}]\npub {safety}extern \"system\" fn oh_generated_{index}({params}){result} {{"
    ).unwrap();
    let zone = format!(
        "oh-scriptcore::{}::{}",
        import.row.class, import.row.entry_point
    );
    writeln!(
        output,
        "    #[cfg(feature = \"tracy\")]\n    let _profile = crate::profile::native_call({zone:?});"
    )
    .unwrap();
    if import.trace {
        let arguments = if import.arguments.is_empty() {
            "Vec::new".to_owned()
        } else {
            let args = import
                .arguments
                .iter()
                .zip(&import.row.arguments)
                .enumerate()
                .map(|(index, (kind, argument))| {
                    if index == 0
                        && *kind == AbiKind::Aggregate(16)
                        && import.row.class == "ScriptCore.CASUtils"
                        && import.row.entry_point == "CASUtils_GetColorInfoBytesImpl"
                    {
                        return "serde_json::Value::from(crate::resources::managed_key(_arg0.0).to_string())".to_owned();
                    }
                    if index == 1
                        && *kind == AbiKind::Aggregate(16)
                        && import.row.class == "ScriptCore.RouteManager"
                        && import.row.entry_point
                            == "RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec"
                    {
                        return "serde_json::json!(_arg1.0)".to_owned();
                    }
                    if index == 1
                        && *kind == AbiKind::Aggregate(16)
                        && import.arguments.first() == Some(&AbiKind::Scalar("u32"))
                        && import.row.class == "ScriptCore.Route"
                        && matches!(import.row.entry_point.as_str(), "Route_BeginFollowingRouteAnimationSpec" | "Route_BeginFollowingRouteAnimationSpecMult")
                    {
                        return "crate::saved_native_reader::route_start_argument(_arg0, _arg1.0)"
                            .to_owned();
                    }
                    if *kind == AbiKind::Pointer
                        && import.native_body.is_some()
                        && import.row.class == "ScriptCore.World"
                    {
                        let width = match (import.row.entry_point.as_str(), index) {
                            ("World_TestObjectPlacementP" | "World_TestObjectPlacementPQ"
                            | "World_TestObjectPlacementPE" | "World_TestObjectPlacementPQE", 2)
                            | ("World_TestObjectPlacementPQI" | "World_TestObjectPlacementPQEI", 3) => Some(3),
                            ("World_TestObjectPlacementPQ" | "World_TestObjectPlacementPQE", 3)
                            | ("World_TestObjectPlacementPQI" | "World_TestObjectPlacementPQEI", 4) => Some(4),
                            _ => None,
                        };
                        if let Some(n) = width {
                            return format!(
                                "serde_json::json!(unsafe {{ crate::saved_native_reader::placement_pqi::vector::<{n}>(_arg{index}) }})"
                            );
                        }
                    }
                    if index == 1
                        && *kind == AbiKind::Aggregate(12)
                        && import.row.class == "ScriptCore.World"
                        && matches!(
                            import.row.entry_point.as_str(),
                            "World_GetWorldPositionImpl"
                                | "World_HasPoolImpl"
                                | "World_SetFloorFeaturesImpl"
                                | "World_HasFloorFeaturesImpl"
                                | "World_GetFloorFeatureMaskImpl"
                        )
                        && !is_secret(&argument.name)
                    {
                        return "crate::native::lot_location_argument(_arg1.0)".to_owned();
                    }
                    if *kind == AbiKind::Aggregate(12)
                        && matches!(
                            (
                                import.row.class.as_str(),
                                import.row.entry_point.as_str(),
                                index
                            ),
                            (
                                "ScriptCore.Queries",
                                "Query_CountObjectsInRange" | "Query_GetObjectsInRange",
                                1
                            ) | (
                                "ScriptCore.CameraController",
                                "Camera_SetPositionAndTarget",
                                0 | 1
                            ) | (
                                "ScriptCore.CameraController",
                                "Camera_EnableObjectFollow",
                                1
                            ) | (
                                "ScriptCore.Objects",
                                "Objects_SetPosition" | "Objects_SetForward",
                                1
                            ) | ("ScriptCore.Route", "Route_ReplanFromPosition", 1)
                                | ("ScriptCore.Route", "Route_IsPointRoutable", 1)
                                | ("ScriptCore.World", "World_ObjectSetPosition", 1)
                                | (
                                    "ScriptCore.World",
                                    "World_AddObjectToObjectManagersImpl",
                                    2 | 4
                                )
                                | ("ScriptCore.World", "World_IsPositionOutsideImpl", 0)
                                | ("ScriptCore.World", "World_IsInPoolImpl", 0)
                                | ("ScriptCore.World", "World_GetRoomIdAtPosImpl", 0)
                                | ("ScriptCore.World", "World_GetRoomIdAtPosOnLotImpl", 1)
                                | ("ScriptCore.World", "World_GetFloorSurfaceTypeImpl", 1)
                                | ("ScriptCore.World", "World_HasFloorFeaturesWorldPosImpl", 0)
                                | ("ScriptCore.World", "World_CanSeeObjectImpl", 0)
                                | ("ScriptCore.World", "World_GetPondAtPoint", 1)
                                | ("ScriptCore.World", "World_ArePointsInSameBodyOfWater", 0 | 1)
                                | ("ScriptCore.World", "World_TreesWithinRadialRangeImpl", 1)
                                | ("ScriptCore.World", "World_FindGoodLocation", 1)
                                | ("ScriptCore.World", "World_HasAnyRoofOrFloorAbovePosImpl", 0)
                                | ("ScriptCore.World", "World_HasAnySnowAtPoint", 0)
                        )
                    {
                        return format!("crate::native::vector3_argument(_arg{index}.0)");
                    }
                    if matches!(import.row.class.as_str(),"ScriptCore.OnlineFeatures"|"ScriptCore.SocialFeatures"|"ScriptCore.Juice")
                        && matches!(kind,AbiKind::WideString|AbiKind::AnsiString|AbiKind::BString){
                        return "serde_json::Value::from(\"[REDACTED]\")".to_owned();
                    }
                    kind.trace_expression(index, &argument.name)
                })
                .collect::<Vec<_>>()
                .join(", ");
            format!("|| vec![{args}]")
        };
        writeln!(
            output,
            "    crate::record_native_call({:?}, {:?}, {arguments});",
            import.row.class, import.row.entry_point
        )
        .unwrap();
    }
    if let Some(body) = body {
        match (import.row.class.as_str(), import.row.entry_point.as_str()) {
            _ if wrap_wide => {
                writeln!(output, "    let wide = {body};").unwrap();
                writeln!(
                    output,
                    "    unsafe {{ crate::native::variant::take_wide(wide) }}"
                )
                .unwrap();
            }
            ("ScriptCore.UTFConnectorUIManager", "UIManager_GetCASThumbnailImageImpl") => {
                writeln!(output, "    let (_arg4, _arg5) = (_arg5, _arg4);").unwrap();
                writeln!(output, "    {body}").unwrap();
            }
            ("ScriptCore.UTFConnectorSimulator", "Simulator_SleepImpl") => {
                // The connector wrapper branches to reset on true. The shared
                // scheduler reports the opposite: true grants a permit.
                writeln!(output, "    i8::from(({body}) == 0)").unwrap();
            }
            _ => writeln!(output, "    {body}").unwrap(),
        }
    } else {
        if import.trace
            && matches!(
                import.row.class.as_str(),
                "ScriptCore.Route"
                    | "ScriptCore.RouteManager"
                    | "ScriptCore.SACS"
                    | "ScriptCore.EventQueue"
                    | "ScriptCore.Queries"
            )
        {
            writeln!(
                output,
                "    crate::saved_native_reader::record_unimplemented({:?});",
                import.row.entry_point
            )
            .unwrap();
        } else {
            writeln!(
                output,
                "    crate::saved_native_reader::record_initialization_stub({:?});",
                import.row.entry_point
            )
            .unwrap();
        }
        let default = import.result.default_result();
        if !default.is_empty() {
            writeln!(output, "    {default}").unwrap();
        }
    }
    writeln!(output, "}}").unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn import(token: u32, module: &str, entry_point: &str, result: &str) -> Value {
        json!({
            "assembly": "Fixture",
            "token": token,
            "class": "Fixture.Native",
            "module": module,
            "entry_point": entry_point,
            "result": result,
            "arguments": [
                {"name": "number", "kind": "f64"},
                {"name": "text", "kind": "wstr"},
                {"name": "password", "kind": "cstr"},
                {"name": "address", "kind": "ptr"}
            ],
            "error": null
        })
    }

    #[test]
    fn retail_diagnostics_accept_only_their_verified_widths() {
        for (class, entry, result, arguments, answer) in [
            (
                "EATrace",
                "EATrace_ShouldLogImpl",
                "i8",
                &["i32", "wstr"][..],
                "0_i8",
            ),
            (
                "EATrace",
                "EATrace_FailImpl",
                "i32",
                &["wstr", "wstr", "i32", "wstr"],
                "0_i32",
            ),
            ("GameUtils", "GameUtils_GetFrameNumber", "u32", &[], "0_u32"),
            (
                "GameUtils",
                "GameUtils_AddOrConfigureProfiler",
                "i8",
                &["wstr", "wstr"],
                "1_i8",
            ),
            (
                "ProfilerUtils",
                "ProfilerUtils_BeginEventImpl",
                "void",
                &["cstr"],
                "{}",
            ),
            (
                "RouteManager",
                "RouteManager_GetSteeringObjectRadius",
                "f32",
                &["u64"],
                "0.0_f32",
            ),
            (
                "CASUtils",
                "CASUtils_SimBuilderSavePartPresetImpl",
                "void",
                &["u32", "aggregate:16", "wstr", "wstr"],
                "{}",
            ),
            (
                "CASUtils",
                "CASUtils_SimBuilderSaveCompoundBlendImpl",
                "aggregate:16",
                &["u32", "u32", "wstr"],
                "NativeAggregate16([0; 16])",
            ),
            (
                "CASUtils",
                "CASUtils_SimBuilderSaveOutfitImpl",
                "aggregate:16",
                &["u32", "wstr", "i8", "u64"],
                "NativeAggregate16([0; 16])",
            ),
        ] {
            let mut row = import(0x0600_0001, "Sims3Common", entry, result);
            row["class"] = json!(format!("ScriptCore.{class}"));
            row["assembly"] = json!("ScriptCore");
            row["arguments"] = Value::Array(
                arguments
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name":format!("v{i}"),"kind":kind}))
                    .collect(),
            );
            let output = generate_stubs(&json!([row.clone()]).to_string())
                .unwrap()
                .rust_source;
            assert!(!output.contains("record_initialization_stub"), "{entry}");
            assert!(!output.contains("record_unimplemented"), "{entry}");
            assert!(output.contains(answer), "{entry}");
            row["result"] = json!("f64");
            assert!(generate_stubs(&json!([row]).to_string()).is_err());
        }
    }

    #[test]
    fn forwards_parent_visibility_reset_with_a_full_object_id() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common",
            "World_ObjectResetParentVisibilityFlags",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([{"name":"guid", "kind":"u64"}]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::reset_parent_visibility(_arg0);"));
        declaration["arguments"][0]["kind"] = json!("u32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn forwards_individual_object_location_fields_with_their_native_widths() {
        for (name, result, getter) in [
            ("Objects_GetLotId", "u64", "object_lot_id"),
            ("Objects_GetLevel", "i32", "object_level"),
            ("Objects_GetRoomId", "i32", "object_room_id"),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common", name, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Objects");
            declaration["arguments"] = json!([{"name":"guid", "kind":"u64"}]);
            let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::saved_native_reader::{getter}(_arg0)")),
                "{name}"
            );
            declaration["result"] = json!("u32");
            assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
        }
    }

    #[test]
    fn forwards_display_position_as_a_vector_for_a_full_object_id() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common",
            "Objects_GetDisplayPosition",
            "aggregate:12",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Objects");
        declaration["arguments"] = json!([{"name":"guid", "kind":"u64"}]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::object_display_position(_arg0)))"
        ));
        declaration["arguments"][0]["kind"] = json!("u32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn forwards_and_traces_object_direction_as_a_vector() {
        let mut declaration = import(0x0600_0001, "Sims3Common", "Objects_SetForward", "void");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Objects");
        declaration["arguments"] = json!([
            {"name":"guid", "kind":"u64"}, {"name":"forward", "kind":"aggregate:12"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("set_object_forward(_arg0, crate::native::read_vector3(_arg1.0))"));
        assert!(generated
            .rust_source
            .contains("crate::native::vector3_argument(_arg1.0)"));
        declaration["arguments"][1]["kind"] = json!("ptr");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn forwards_the_installed_lot_detail_priority_signature() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common",
            "World_LotSetDetailPriority",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"lot", "kind":"u64"}, {"name":"priority", "kind":"i32"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_lot_detail::set_priority(_arg0, _arg1);"));
        declaration["arguments"][1]["kind"] = json!("u32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn instruments_every_generated_entry_point_including_silent_aliases() {
        let common = import(0x0600_0001, "Sims3Common.dll", "Shared", "i32");
        let silent = import(0x0600_0002, "UTFConnector.dll", "Shared", "i32");
        let generated = generate_stubs(&json!([common, silent]).to_string()).unwrap();
        assert_eq!(
            generated.rust_source.matches(
                "#[cfg(feature = \"tracy\")]\n    let _profile = crate::profile::native_call(\"oh-scriptcore::Fixture.Native::Shared\");"
            ).count(),
            3
        );
    }

    #[test]
    fn binds_the_steering_debug_identifier_to_the_wide_string_import() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "RouteManager_SetDebugIdentifier",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.RouteManager");
        declaration["arguments"] = json!([
            {"name": "guid", "kind": "u64"},
            {"name": "identifier", "kind": "wstr"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("unsafe { crate::native::set_steering_debug_identifier(_arg0, _arg1) }"));
        assert!(!generated.rust_source.contains("record_unimplemented"));
    }

    #[test]
    fn binds_detach_from_parent_with_a_one_byte_result() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Slots_DetachFromParentImpl",
            "u8",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Slots");
        declaration["arguments"] = json!([{"name": "child", "kind": "u64"}]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::detach_from_parent(_arg0)"));
    }

    #[test]
    fn hair_color_injection_uses_automation_only_on_the_original_export() {
        let mut row = import(
            0x0600_0012,
            "Sims3Common.dll",
            "CASUtils_InjectHairColorsImpl",
            "ptr",
        );
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!("ScriptCore.CASUtils");
        row["arguments"] = json!([
            {"name":"builder","kind":"u32"}, {"name":"part","kind":"aggregate:72"},
            {"name":"preset","kind":"wstr"}, {"name":"colors","kind":"ptr"}
        ]);
        let generated = generate_stubs(&json!([row]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(generated.aliases[0].symbol.as_str())
            .unwrap();
        assert!(original.contains("crate::native::cas::inject_hair(_arg0, _arg1.0,"));
        assert!(!original.contains("crate::native::color_words(_arg3)"));
        assert!(alias.contains("crate::hair_color::inject(_arg0, _arg1.0,"));
        assert!(alias.contains("crate::native::color_words(_arg3)"));
        for body in [original, alias] {
            assert!(body.contains("crate::native::read_string(_arg2, usize::MAX)"));
        }
    }

    #[test]
    fn apply_preset_forwards_the_whole_part_and_nullable_utf16() {
        let mut row = import(
            0x0600_0001,
            "Sims3Common",
            "CASUtils_ApplyPresetToPartImpl",
            "i8",
        );
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!("ScriptCore.CASUtils");
        row["arguments"] = json!([
            {"name":"handle","kind":"u32"},
            {"name":"part","kind":"aggregate:72"},
            {"name":"xml","kind":"wstr"}
        ]);
        let source = generate_stubs(&json!([row.clone()]).to_string())
            .unwrap()
            .rust_source;
        assert!(source.contains("i8::from(crate::sim_builder::apply_preset::apply(_arg0, _arg1.0, unsafe { crate::native::read_string(_arg2, usize::MAX) }))"));
        row["arguments"][1]["kind"] = json!("aggregate:16");
        assert!(generate_stubs(&json!([row]).to_string()).is_err());
    }

    #[test]
    fn sim_builder_add_part_uses_the_same_receiver_for_both_aliases() {
        let declaration = |token, indexed| {
            let mut row = import(token, "Sims3Common", "CASUtils_SimBuilderAddPartImpl", "i8");
            row["assembly"] = json!("ScriptCore");
            row["class"] = json!("ScriptCore.CASUtils");
            row["arguments"] =
                json!([{"name":"handle","kind":"u32"}, {"name":"key","kind":"aggregate:16"}]);
            if indexed {
                row["arguments"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"tbIndex", "kind":"i32"}));
            }
            row
        };
        let plain = declaration(0x0600_0001, false);
        let mut indexed = declaration(0x0600_0002, true);
        let source = generate_stubs(&json!([plain, indexed.clone()]).to_string())
            .unwrap()
            .rust_source;
        assert!(source.contains("__openhood_stub_0"));
        assert!(source.contains("__openhood_stub_1"));
        assert_eq!(
            source
                .matches("crate::sim_builder::parts::add(_arg0, _arg1.0)")
                .count(),
            3
        );
        indexed["arguments"][2]["kind"] = json!("u64");
        assert!(generate_stubs(&json!([indexed]).to_string()).is_err());
    }

    #[test]
    fn sim_builder_bindings_validate_the_managed_argument_widths() {
        for (method, result, kinds, body) in [
            ("Create", "u32", vec![], "create()"),
            (
                "SetUseCompression",
                "void",
                vec!["u32", "i8"],
                "set_use_compression(_arg0, _arg1 != 0)",
            ),
            (
                "SetSkinTone",
                "void",
                vec!["u32", "aggregate:16"],
                "set_skin_tone(_arg0, _arg1.0)",
            ),
            (
                "SetNumCurls",
                "void",
                vec!["u32", "f32"],
                "set_num_curls(_arg0, _arg1)",
            ),
            (
                "GetMorphWeightD",
                "f32",
                vec!["u32"],
                "morph_weight(_arg0, 3)",
            ),
            ("Free", "void", vec!["u32"], "free(_arg0)"),
        ] {
            let name = format!("CASUtils_SimBuilder{method}Impl");
            let mut declaration = import(0x0600_0001, "Sims3Common", &name, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = Value::Array(
                kinds
                    .into_iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name":format!("v{i}"), "kind": kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
            assert!(generated
                .rust_source
                .contains(&format!("crate::sim_builder::{body}")));
            declaration["result"] = json!("u64");
            assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
        }
    }

    #[test]
    fn binds_the_first_sim_component_and_lot_queries() {
        let cases = [
            (
                "ScriptCore.Slots",
                "Slots_AttachToSlotImpl",
                "i32",
                json!([{"name": "child", "kind": "u64"}, {"name": "parent", "kind": "u64"},
                       {"name": "slot", "kind": "u32"}, {"name": "occupy", "kind": "u8"},
                       {"name": "bind", "kind": "u8"}]),
                "crate::slots::attach_to_slot(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            (
                "ScriptCore.Slots",
                "Slots_GetContainedObjectImpl",
                "u64",
                json!([{"name": "parent", "kind": "u64"}, {"name": "slot", "kind": "u32"}]),
                "component_queries::contained_object(_arg0, _arg1)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_GetClipInstanceId",
                "u64",
                json!([{"name": "name", "kind": "wstr"}]),
                "crate::clip_ids::named_instance(",
            ),
            (
                "ScriptCore.Animation",
                "Animation_ClipExists",
                "u8",
                json!([{"name": "instance", "kind": "u64"}, {"name": "group", "kind": "u32"}]),
                "crate::clip_ids::clip_exists(_arg0, _arg1)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_GetClipInstanceIdForAges",
                "u64",
                json!([{"name": "name", "kind": "wstr"}, {"name": "a", "kind": "u32"}, {"name": "b", "kind": "u32"}]),
                "crate::clip_ids::clip_instance_id(",
            ),
            (
                "ScriptCore.Animation",
                "Animation_HasAnimation",
                "u8",
                json!([{"name": "id", "kind": "u64"}, {"name": "priority", "kind": "u32"}]),
                "component_queries::has_animation(_arg0, _arg1)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_PlayPose",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "priority", "kind": "u32"}, {"name": "clip", "kind": "aggregate:16"}]),
                "component_queries::play_pose(_arg0, _arg1, _arg2.0)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_PlayAnimation",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "priority", "kind": "u32"}, {"name": "clip", "kind": "aggregate:16"}, {"name": "scale", "kind": "f32"}, {"name": "yield", "kind": "i32"}]),
                "component_queries::playback::play_animation(_arg0, _arg1, _arg2.0, _arg3, _arg4 as u8 != 0)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_SetPMAAnimationFinishedCallback",
                "void",
                json!([{"name": "callback", "kind": "ptr"}]),
                "component_queries::playback::set_finished_callback(_arg0)",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetOceanPortalOwner",
                "i8",
                json!([{"name": "id", "kind": "u64"}]),
                "set_ocean_portal_owner(_arg0)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_SetLookAtsHidden",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "hidden", "kind": "i8"}]),
                "component_queries::set_look_ats_hidden(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_EnableDisableForceDiscontinuousOnParenting",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "enable", "kind": "i8"}]),
                "component_queries::force_discontinuous_on_parenting(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.Animation",
                "Animation_EnableDisableScubaDivingMode",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "enable", "kind": "i8"}, {"name": "extra", "kind": "i8"}]),
                "component_queries::scuba_diving(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_DestroyPortalHandle",
                "void",
                json!([{"name": "handle", "kind": "u32"}]),
                "destroy_portal_handle(_arg0)",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_AddPortalLocationVariation",
                "i8",
                json!([
                    {"name": "id", "kind": "u64"},
                    {"name": "handle", "kind": "u32"},
                    {"name": "start", "kind": "aggregate:12"},
                    {"name": "end", "kind": "aggregate:12"},
                    {"name": "variation_start", "kind": "aggregate:12"},
                    {"name": "variation_end", "kind": "aggregate:12"},
                    {"name": "flags", "kind": "u64"}
                ]),
                "add_portal_location_variation(_arg1,",
            ),
            (
                "ScriptCore.World",
                "World_IsObjectOnScreenImpl",
                "i8",
                json!([{"name": "id", "kind": "u64"}]),
                "camera::object_on_screen(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_GetRoomIdImpl",
                "i16",
                json!([
                    {"name": "lot", "kind": "u64"},
                    {"name": "location", "kind": "aggregate:12"},
                    {"name": "definition", "kind": "i32"}
                ]),
                "room_at_lot_location(_arg0, _arg1.0, _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_GetRoomIdAtPosOnLotImpl",
                "i16",
                json!([
                    {"name": "lot", "kind": "u64"},
                    {"name": "position", "kind": "aggregate:12"},
                    {"name": "definition", "kind": "i32"}
                ]),
                "rooms::at_position(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_WallExistsBetweenImpl",
                "i8",
                json!([
                    {"name": "lot", "kind": "u64"},
                    {"name": "from", "kind": "aggregate:12"},
                    {"name": "to", "kind": "aggregate:12"}
                ]),
                "wall_exists_between(_arg0, _arg1.0, _arg2.0)",
            ),
            (
                "ScriptCore.World",
                "World_ObjectSetNeverFade",
                "void",
                json!([{"name": "id", "kind": "u64"}, {"name": "enabled", "kind": "i32"}]),
                "object_set_never_fade(_arg0,_arg1 as u8!=0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_GetOutfitInGameObjectImpl",
                "aggregate:16",
                json!([{"name": "id", "kind": "u64"}]),
                "component_queries::outfit(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_AbortDelayedModelSwapImpl",
                "void",
                json!([{"name": "id", "kind": "u64"}]),
                "component_queries::abort_delayed_model_swap(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_CompleteDelayedModelSwapImpl",
                "void",
                json!([{"name":"id","kind":"u64"}]),
                "component_queries::outfit::complete(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_AddPieMenuTweakEvalNode",
                "void",
                json!([{"name":"id","kind":"u64"}]),
                "saved_native_reader::menu::install(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_SetPieMenuHeadScale",
                "void",
                json!([{"name":"scale","kind":"f32"}]),
                "saved_native_reader::menu::set_scale(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_InitSceneImpl",
                "void",
                json!([{"name":"window","kind":"u32"},{"name":"callback","kind":"ptr"}]),
                "windows::scene::init(_arg0, _arg1)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_IsSceneLoadedImpl",
                "i8",
                json!([{"name":"window","kind":"u32"}]),
                "windows::scene::loaded(_arg0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_SetupSimHeadSceneImpl",
                "void",
                json!([{"name":"window","kind":"u32"},{"name":"x","kind":"f32"},{"name":"y","kind":"f32"},{"name":"callback","kind":"ptr"}]),
                "windows::scene::setup_head(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_AddObjectToBabyMakerSceneWindowImpl",
                "void",
                json!([{"name":"window","kind":"u32"},{"name":"id","kind":"u64"},{"name":"callback","kind":"ptr"}]),
                "windows::scene::add(_arg0, _arg1)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_RemoveObjectFromBabyMakerSceneWindowImpl",
                "void",
                json!([{"name":"window","kind":"u32"},{"name":"id","kind":"u64"},{"name":"callback","kind":"ptr"}]),
                "windows::scene::remove(_arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_CreateLookAtTaskImpl",
                "u32",
                json!([{"name":"owner","kind":"u64"},{"name":"priority","kind":"i32"},{"name":"joints","kind":"i32"}]),
                "saved_native_reader::look_at::create(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_DestroyLookAtTaskImpl",
                "void",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::destroy(_arg0)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_EnableLookAtTaskImpl",
                "i8",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::enable(_arg0)",
            ),
            (
                "ScriptCore.LookAtMgr",
                "LookAt_FlushLookAtQueueImpl",
                "i32",
                json!([{"name":"owner","kind":"u64"},{"name":"priority","kind":"i32"}]),
                "saved_native_reader::look_at::flush(_arg0, _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetAttenuatorPitchImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.pitch)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetAttenuatorYawImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.yaw)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetHoldJointLimitsImpl",
                "i8",
                json!([{"name":"task","kind":"u32"}]),
                "i8::from(crate::saved_native_reader::look_at::read(_arg0, true, |t| t.hold_limits))",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetIgnoreFrustumImpl",
                "i8",
                json!([{"name":"task","kind":"u32"}]),
                "i8::from(crate::saved_native_reader::look_at::read(_arg0, true, |t| t.ignore_frustum))",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetLookAwaySpeedImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 0., |t| t.rates.away)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetLookTowardsCurveRateImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.curve)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetLookTowardsSpeedImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 0., |t| t.rates.towards)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetRightTiltnessImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.tilt)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetTargetObjectIdImpl",
                "u64",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::target(_arg0)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetTargetOffsetVectorImpl",
                "aggregate:12",
                json!([{"name":"task","kind":"u32"}]),
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::look_at::read(_arg0, [0.; 3], |t| t.target.offset)))",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetTargetSlotNameHashImpl",
                "u32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 0, |t| t.target.slot)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetTorsoPercentImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.torso)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_GetTorsoThresholdImpl",
                "f32",
                json!([{"name":"task","kind":"u32"}]),
                "saved_native_reader::look_at::read(_arg0, 1., |t| t.rates.threshold)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetAttenuatorPitchImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.pitch = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetAttenuatorYawImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.yaw = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetBlendInFramesImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"frames","kind":"u32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.blend_frames = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetEventHandlerImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"handler","kind":"ptr"}]),
                "saved_native_reader::look_at::set_handler(_arg0, _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetHoldJointLimitsImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"i32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.hold_limits = _arg1 != 0)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetIgnoreFrustumImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"i32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.ignore_frustum = _arg1 != 0)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetLookAwaySpeedImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.rates.away = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetLookTowardsCurveRateImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.rates.curve = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetLookTowardsSpeedImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.rates.towards = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetRightTiltnessImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.tilt = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetTargetObjectIdImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"target","kind":"u64"}]),
                "saved_native_reader::look_at::set_target(_arg0, _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetTargetOffsetVectorImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"offset","kind":"aggregate:12"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.target.offset = crate::native::read_vector3(_arg1.0))",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetTargetSlotNameHashImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"u32"}]),
                "saved_native_reader::look_at::write(_arg0, true, |t| t.target.slot = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetTorsoPercentImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.rates.torso = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_SetTorsoThresholdImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"value","kind":"f32"}]),
                "saved_native_reader::look_at::write(_arg0, false, |t| t.rates.threshold = _arg1)",
            ),
            (
                "ScriptCore.LookAtTask",
                "LookAt_StopLookAtTaskImpl",
                "void",
                json!([{"name":"task","kind":"u32"},{"name":"immediate","kind":"i32"}]),
                "saved_native_reader::look_at::stop(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_SetOutfitInGameObjectImpl",
                "void",
                json!([{"name":"outfit","kind":"aggregate:16"},{"name":"id","kind":"u64"},{"name":"callback","kind":"ptr"}]),
                "component_queries::outfit::set(_arg0.0,_arg1,core::ptr::null_mut())",
            ),
            (
                "ScriptCore.CASUtils",
                "CASUtils_SetOutfitInGameObjectDelayedImpl",
                "void",
                json!([{"name":"outfit","kind":"aggregate:16"},{"name":"id","kind":"u64"},{"name":"ready","kind":"ptr"},{"name":"callback","kind":"ptr"}]),
                "component_queries::outfit::set(_arg0.0,_arg1,_arg2)",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_GetExportBinPackageNamesImpl",
                "ptr",
                json!([]),
                "crate::download_content::export_bin::list()",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_GetExportBinPackageInfoImpl",
                "ptr",
                json!([{"name":"name","kind":"wstr"}]),
                "crate::download_content::export_bin::info(unsafe { crate::wide_path(_arg0) })",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_RefreshExportBin",
                "void",
                json!([]),
                "crate::download_content::export_bin::refresh()",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_IsAnyExportBinPackageHiddenImpl",
                "i32",
                json!([]),
                "i32::from(crate::download_content::export_bin::has_hidden())",
            ),
            (
                "ScriptCore.ThumbnailManager",
                "ThumbnailManager_SetCallbacks",
                "void",
                json!([{"name":"prepare","kind":"ptr"},{"name":"pregenerate","kind":"ptr"}]),
                "crate::thumbnail_manager::set_callbacks(_arg0 as usize, _arg1 as usize)",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_SetSimSavedCallbackImpl",
                "void",
                json!([{"name":"callback","kind":"ptr"}]),
                "crate::download_content::set_sim_saved_callback(_arg0)",
            ),
            (
                "ScriptCore.DownloadContent",
                "DownloadContent_GenerateGUIDImpl",
                "u64",
                json!([]),
                "crate::download_content::generate_guid()",
            ),
            (
                "ScriptCore.DeviceConfig",
                "DeviceConfig_GetCurrentResolution",
                "void",
                json!([
                    {"name": "width", "kind": "ptr"},
                    {"name": "height", "kind": "ptr"},
                    {"name": "refresh", "kind": "ptr"},
                    {"name": "fullscreen", "kind": "ptr"}
                ]),
                "crate::device_config::get_current_resolution(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "ScriptCore.DeviceConfig",
                "DeviceConfig_GetProcessorLevel",
                "i32",
                json!([]),
                "crate::device_config::processor_level()",
            ),
            (
                "ScriptCore.DeviceConfig",
                "DeviceConfig_GetOption",
                "i8",
                json!([{"name": "name", "kind": "wstr"}, {"name": "value", "kind": "ptr"}]),
                "crate::device_config::get_option(",
            ),
            (
                "ScriptCore.World",
                "World_IsEditInGameFromWBModeImpl",
                "i8",
                json!([]),
                "World_IsEditInGameFromWBModeImpl",
            ),
            (
                "ScriptCore.World",
                "World_GetLotLocationImpl",
                "u64",
                json!([{"name": "position", "kind": "aggregate:12"}, {"name": "location", "kind": "ptr"}, {"name": "room", "kind": "i32"}]),
                "component_queries::lot_location(",
            ),
            (
                "ScriptCore.World",
                "World_LotRoofUpImpl",
                "void",
                json!([{"name": "lot", "kind": "u64"}]),
                "display_level::roof_up(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_GetSeaLevelImpl",
                "f32",
                json!([]),
                "ponds::sea_level()",
            ),
            (
                "ScriptCore.World",
                "World_GetWorldPositionImpl",
                "void",
                json!([{"name": "lot", "kind": "u64"}, {"name": "tile", "kind": "aggregate:12"}, {"name": "position", "kind": "ptr"}]),
                "component_queries::world_position(_arg0, _arg1.0, _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_GetTerrainExtentsImpl",
                "aggregate:16",
                json!([]),
                "terrain_extents()",
            ),
            (
                "ScriptCore.World",
                "World_GetLotMainEntranceLocationImpl",
                "i8",
                json!([{"name": "lot", "kind": "u64"}, {"name": "location", "kind": "ptr"}]),
                "component_queries::lot_main_entrance_location(_arg0, _arg1)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotLocationAtFloorImpl",
                "u64",
                json!([{"name": "position", "kind": "aggregate:12"}, {"name": "location", "kind": "ptr"}, {"name": "room", "kind": "i32"}]),
                "component_queries::lot_location_at_floor(",
            ),
            (
                "ScriptCore.World",
                "World_LotWasRefreshedImpl",
                "i8",
                json!([{"name": "lot", "kind": "u64"}]),
                "component_queries::lot_was_refreshed(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_IsOnRoofImpl",
                "i8",
                json!([{"name": "id", "kind": "u64"}]),
                "component_queries::is_on_roof(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_IsOnPlatformImpl",
                "i8",
                json!([{"name": "position", "kind": "aggregate:12"}]),
                "placement::is_on_platform(crate::native::read_vector3(_arg0.0))",
            ),
            (
                "ScriptCore.World",
                "World_GetObjectTombRoomIdImpl",
                "i16",
                json!([{"name": "id", "kind": "u64"}]),
                "component_queries::tomb_room(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_TreesWithinRadialRangeImpl",
                "u32",
                json!([{"name": "owner", "kind": "u64"}, {"name": "centre", "kind": "aggregate:12"}, {"name": "radius", "kind": "f32"}]),
                "plant_bounds::trees_in_radius(_arg0, crate::native::read_vector3(_arg1.0), _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotBeautifulVistaBuf",
                "f32",
                json!([{"name": "lot", "kind": "u64"}]),
                "component_queries::lot_beautiful_vista(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotName",
                "ptr",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotText::Name)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotNameKey",
                "ptr",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotText::NameKey)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotAddressKey",
                "ptr",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotText::AddressKey)",
            ),
            (
                "ScriptCore.World",
                "World_HasAnyRoofOrFloorAbovePosImpl",
                "i8",
                json!([{"name":"position","kind":"aggregate:12"}]),
                "roof_above::at_position(crate::native::read_vector3(_arg0.0))",
            ),
            (
                "ScriptCore.World",
                "World_SetWallCutawayFocusPosImpl",
                "void",
                json!([{"name":"point","kind":"aggregate:12"}]),
                "lot_queries::set_wall_focus(crate::native::read_vector3(_arg0.0));",
            ),
            (
                "ScriptCore.World",
                "World_LotGetPtInsideImpl",
                "aggregate:12",
                json!([{"name": "lot", "kind": "u64"}]),
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::lot_queries::point_inside(_arg0)))",
            ),
            (
                "ScriptCore.World",
                "World_IsDeckFoundationAtLotLocImpl",
                "i8",
                json!([{"name":"lot","kind":"u64"},{"name":"x","kind":"f32"},{"name":"z","kind":"f32"},{"name":"level","kind":"i32"}]),
                "lot_queries::is_deck(_arg0, [_arg1, _arg2], _arg3)",
            ),
            (
                "ScriptCore.World",
                "World_HasPoolImpl",
                "i8",
                json!([{"name":"lot","kind":"u64"},{"name":"location","kind":"aggregate:12"}]),
                "i8::from(crate::saved_native_reader::lot_queries::pools::has_pool(_arg0, _arg1.0))",
            ),
            (
                "ScriptCore.World",
                "World_IsInPoolImpl",
                "i8",
                json!([{"name":"position","kind":"aggregate:12"}]),
                "i8::from(crate::saved_native_reader::lot_queries::pools::is_in_pool(crate::native::read_vector3(_arg0.0)))",
            ),
            (
                "ScriptCore.World",
                "World_LotGetCornersImpl",
                "aggregate:48",
                json!([{"name": "lot", "kind": "u64"}]),
                "NativeAggregate48(crate::saved_native_reader::component_queries::lot_corners(_arg0))",
            ),
            (
                "ScriptCore.World",
                "World_LotGetWorldToLotTransformImpl",
                "aggregate:64",
                json!([{"name": "lot", "kind": "u64"}]),
                "world_to_lot_transform(_arg0))",
            ),
            (
                "ScriptCore.World",
                "World_GetWorldFileName",
                "ptr",
                json!([]),
                "world_load::file_name()",
            ),
            (
                "ScriptCore.World",
                "World_GetLotSaveFileName",
                "ptr",
                json!([{"name": "lot", "kind": "u64"}]),
                "lot_save_file_name(_arg0).cast_mut().cast()",
            ),
            (
                "ScriptCore.ThumbnailManager",
                "ThumbnailManager_InvalidateHouseholdThumbnail",
                "void",
                json!([
                    {"name":"householdId", "kind":"u64"},
                    {"name":"cacheId", "kind":"u64"},
                    {"name":"sizeMask", "kind":"u32"},
                ]),
                "household_thumbnails::invalidate(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_ProductGenericImpl",
                "ptr",
                json!([
                    {"name": "product", "kind": "u32"},
                    {"name": "operation", "kind": "u32"},
                    {"name": "word", "kind": "ptr"},
                    {"name": "instance", "kind": "ptr"},
                    {"name": "group", "kind": "ptr"},
                    {"name": "type_id", "kind": "ptr"},
                    {"name": "value", "kind": "ptr"},
                ]),
                "catalog_products::generic(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5, _arg6)",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_CheckObjectPlacementImpl",
                "i8",
                json!([{"name": "product", "kind": "u32"}, {"name": "surface", "kind": "u32"}]),
                "catalog_products::check_object_placement(_arg0, _arg1)",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_InitUserToolManagerImpl",
                "void",
                json!([]),
                "user_tools::init_manager()",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_UserToolGenericImpl",
                "void",
                json!([
                    {"name": "operation", "kind": "u32"},
                    {"name": "object", "kind": "u64"},
                    {"name": "a", "kind": "u32"},
                    {"name": "b", "kind": "u32"},
                    {"name": "c", "kind": "u32"},
                ]),
                "user_tools::generic_with_product(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_InitWorldImpl",
                "i8",
                json!([]),
                "ambience::init_world()",
            ),
            (
                "ScriptCore.Audio",
                "Audio_ShutdownWorldImpl",
                "void",
                json!([]),
                "ambience::shutdown_world()",
            ),
            (
                "ScriptCore.Audio",
                "Audio_StartSoundImpl",
                "u32",
                json!([{"name": "name", "kind": "wstr"}]),
                "native::start_sound(_arg0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_StopSoundImpl",
                "i8",
                json!([{"name": "handle", "kind": "u32"}]),
                "stop_sound(_arg0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_SetSoundPropertyImpl",
                "i8",
                json!([
                    {"name": "handle", "kind": "u32"},
                    {"name": "key", "kind": "u32"},
                    {"name": "value", "kind": "f32"},
                ]),
                "set_sound_property(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_PauseGroupImpl",
                "void",
                json!([{"name": "group", "kind": "u32"}, {"name": "pause", "kind": "i32"}]),
                "pause_sound_group(_arg0, _arg1 & 0xFF != 0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_StopGroupImpl",
                "void",
                json!([{"name": "group", "kind": "u32"}, {"name": "hard", "kind": "i32"}]),
                "stop_sound_group(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_CreateSoundImpl",
                "u32",
                json!([{"name": "name", "kind": "wstr"}]),
                "native::create_sound(_arg0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_StartSoundByIdImpl",
                "i8",
                json!([{"name": "handle", "kind": "u32"}]),
                "start_sound_by_id(_arg0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_MuteAllObjectSoundsImpl",
                "void",
                json!([{"name": "object", "kind": "u64"}, {"name": "mute", "kind": "i32"}]),
                "mute_all_object_sounds(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_StopSoundArrayImpl",
                "i8",
                json!([{"name": "id", "kind": "u32"}]),
                "sound_arrays::stop(_arg0)",
            ),
            (
                "ScriptCore.Audio",
                "Audio_SetSoundArrayGainImpl",
                "i8",
                json!([{"name": "id", "kind": "u32"}, {"name": "gain", "kind": "f32"}]),
                "sound_arrays::set_gain(_arg0, _arg1)",
            ),
            (
                "ScriptCore.Queries",
                "Query_CountObjects",
                "u32",
                json!([{"name": "type", "kind": "ptr"}]),
                "count_all(_arg0)",
            ),
            (
                "ScriptCore.Queries",
                "Query_CountGlobalObjects",
                "u32",
                json!([{"name": "type", "kind": "ptr"}]),
                "count_global(_arg0)",
            ),
            (
                "ScriptCore.StopWatch",
                "StopWatch_SetElapsedTimeStopwatch",
                "void",
                json!([{"name":"timer","kind":"u32"},{"name":"value","kind":"u32"}]),
                "set_elapsed(_arg0, _arg1)",
            ),
            (
                "ScriptCore.StopWatch",
                "StopWatch_SetElapsedTimeFloatStopwatch",
                "void",
                json!([{"name":"timer","kind":"u32"},{"name":"value","kind":"f32"}]),
                "set_elapsed_f32(_arg0, _arg1)",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetPortalLockStatus",
                "i8",
                json!([{"name": "lot", "kind": "u64"}, {"name": "locked", "kind": "i8"}]),
                "set_portal_lock_status(_arg0, _arg1)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotIsPartiallyInSea",
                "i8",
                json!([{"name":"lot","kind":"u64"}]),
                "outside_lot::partially_in_sea(_arg0)",
            ),
            (
                "ScriptCore.World",
                "World_FindPlaceOutsideLot",
                "i8",
                json!([{"name":"lot","kind":"u64"},{"name":"index","kind":"ptr"},{"name":"position","kind":"ptr"}]),
                "outside_lot::find_place(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_FindPlaceOnRoad",
                "i8",
                json!([{"name": "object", "kind": "u64"}, {"name": "position", "kind": "ptr"}, {"name": "kind", "kind": "u32"}, {"name": "place", "kind": "ptr"}, {"name": "rotation", "kind": "ptr"}]),
                "find_place_on_road(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            (
                "ScriptCore.World",
                "World_FindPlaceOnRoadOffScreen",
                "i8",
                json!([{"name": "object", "kind": "u64"}, {"name": "position", "kind": "ptr"}, {"name": "kind", "kind": "u32"}, {"name": "distance", "kind": "f32"}, {"name": "place", "kind": "ptr"}, {"name": "rotation", "kind": "ptr"}]),
                "offscreen_road::find(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5)",
            ),
            (
                "ScriptCore.World",
                "World_FindGoodLocationForSpecialLotObject",
                "i8",
                json!([{"name": "object", "kind": "u64"}, {"name": "near", "kind": "u64"}, {"name": "lot", "kind": "u64"}, {"name": "position", "kind": "ptr"}, {"name": "rotation", "kind": "ptr"}]),
                "find_special_lot_location(_arg0, _arg1, _arg2, _arg3, _arg4)",
            ),
            (
                "ScriptCore.World",
                "World_IsCameraRoutableImpl",
                "i8",
                json!([{"name": "x", "kind": "f32"}, {"name": "z", "kind": "f32"}]),
                "lot_queries::camera_routable(_arg0, _arg1)",
            ),
            (
                "ScriptCore.World",
                "World_GetLevelHeightImpl",
                "f32",
                json!([{"name": "x", "kind": "f32"}, {"name": "z", "kind": "f32"}, {"name": "level", "kind": "i32"}]),
                "lot_queries::level_height(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.World",
                "World_LotSetTerrainHeightImpl",
                "void",
                json!([
                    {"name":"lot", "kind":"u64"},
                    {"name":"x", "kind":"f32"},
                    {"name":"z", "kind":"f32"},
                    {"name":"height", "kind":"f32"}
                ]),
                "lot_terrain::set_height(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "ScriptCore.World",
                "World_GetTerrainHeightImpl",
                "f32",
                json!([{"name": "x", "kind": "f32"}, {"name": "z", "kind": "f32"}, {"name": "objects", "kind": "i8"}]),
                "terrain_height(_arg0, _arg1, _arg2 != 0)",
            ),
            (
                "ScriptCore.World",
                "World_GetResidentialLotSubType",
                "u32",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotKindQuery::ResidentialSubtype)",
            ),
            (
                "ScriptCore.World",
                "World_GetCommercialLotSubType",
                "u32",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotKindQuery::CommercialSubtype)",
            ),
            (
                "ScriptCore.World",
                "World_GetLotBuildBuyEnabledFlag",
                "i8",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotKindQuery::BuildBuyEnabled) != 0)",
            ),
            (
                "ScriptCore.World",
                "World_IsHouseboatLotImpl",
                "i8",
                json!([{"name": "lot", "kind": "u64"}]),
                "LotKindQuery::Houseboat) != 0)",
            ),
        ];
        for (class, entry, result, arguments, body) in cases {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(class);
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(body), "{entry}");
            if matches!(entry, "World_GetWorldPositionImpl" | "World_HasPoolImpl") {
                assert!(generated
                    .rust_source
                    .contains("crate::native::lot_location_argument(_arg1.0)"));
            }
            if entry == "World_IsInPoolImpl" {
                assert!(generated
                    .rust_source
                    .contains("crate::native::vector3_argument(_arg0.0)"));
            }
            if entry == "World_TreesWithinRadialRangeImpl" {
                assert!(generated
                    .rust_source
                    .contains("crate::native::vector3_argument(_arg1.0)"));
            }
            assert!(
                !generated.rust_source.contains("record_initialization_stub"),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_the_parent_slot_lookup_as_a_guid_return() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Slots_GetParentIdImpl",
            "u64",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Slots");
        declaration["arguments"] = json!([{"name": "child", "kind": "u64"}]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::parent_id(_arg0)"));
    }

    #[test]
    fn binds_idle_location_query_to_its_unsigned_result_and_guid_array() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "RouteManager_IsOkToIdleAtCurrentLocation",
            "u32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.RouteManager");
        declaration["arguments"] = json!([
            {"name": "guid", "kind": "u64"},
            {"name": "ignore", "kind": "ptr"},
            {"name": "radius", "kind": "f32"},
            {"name": "flags", "kind": "u32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::idle_at_current_location(_arg0, || unsafe { crate::native::object_ids(_arg1) }, _arg2, _arg3)"));
    }

    #[test]
    fn binds_slot_obstruction_without_narrowing_the_slot_or_option_masks() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "RouteManager_IsSlotUnobstructed",
            "i32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.RouteManager");
        declaration["arguments"] = json!([
            {"name": "object", "kind": "u64"},
            {"name": "slot", "kind": "u32"},
            {"name": "checkForSims", "kind": "i8"},
            {"name": "options", "kind": "u64"},
            {"name": "options2", "kind": "u64"},
            {"name": "ignore", "kind": "u64"},
            {"name": "ags", "kind": "u32"},
            {"name": "exit", "kind": "i8"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "slot_obstruction(_arg0, _arg1, _arg2 != 0, [_arg3, _arg4], _arg5, _arg6, _arg7 != 0)"
        ));
    }

    #[test]
    fn binds_routing_blocker_with_two_inline_vector2_values() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "RouteManager_RoutingBlockerCheck2d",
            "i32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.RouteManager");
        declaration["arguments"] = json!([
            {"name": "start", "kind": "aggregate:8"},
            {"name": "startLevel", "kind": "i32"},
            {"name": "end", "kind": "aggregate:8"},
            {"name": "endLevel", "kind": "i32"},
            {"name": "options", "kind": "u64"},
            {"name": "options2", "kind": "u64"},
            {"name": "firstIgnore", "kind": "u64"},
            {"name": "secondIgnore", "kind": "u64"},
            {"name": "agsFlags", "kind": "u32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "routing_blocker_check_2d([_arg0.0, _arg2.0], [_arg1, _arg3], [_arg4, _arg5], [_arg6, _arg7])"
        ));
    }

    #[test]
    fn binds_compound_blend_imports_with_structured_keys_and_results() {
        for (name, result, args, dispatch) in [
            ("Load", "u32", &["aggregate:16"][..], "load(_arg0.0)"),
            ("GetRegion", "u32", &["u32"], "region(_arg0)"),
            ("GetAgeGender", "u32", &["u32"], "age_gender(_arg0)"),
            ("GetNumBlends", "u32", &["u32"], "count(_arg0)"),
            ("GetName", "ptr", &["u32"], "name(_arg0)"),
            (
                "GetBlendInfo",
                "aggregate:24",
                &["u32", "u32"],
                "info(_arg0, _arg1)",
            ),
            ("Free", "void", &["u32"], "free(_arg0)"),
        ] {
            let entry = format!("CASUtils_CompoundBlend{name}Impl");
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", &entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = args
                .iter()
                .enumerate()
                .map(|(index, kind)| json!({"name": format!("p{index}"), "kind": kind}))
                .collect();
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::compound_blend::{dispatch}")),
                "{entry}"
            );
        }
    }

    #[test]
    fn sim_outfit_part_preset_matches_the_complete_slot_key() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "CASUtils_SimOutfitGetPartPresetImpl",
            "ptr",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CASUtils");
        declaration["arguments"] = json!([
            {"name":"handle","kind":"u32"},
            {"name":"part","kind":"aggregate:16"},
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::resources::outfit::part_preset(_arg0, _arg1.0)"));
    }

    #[test]
    fn sim_outfit_getters_use_the_loaded_outfit_and_the_declared_abi() {
        for (name, result, second, dispatch) in [
            ("NumCurls", "f32", false, "curls(_arg0)"),
            ("CurlPixelRadius", "f32", false, "curl_radius(_arg0)"),
            ("FurMap", "aggregate:16", false, "fur_map(_arg0)"),
            ("NumBlends", "u32", false, "blend_count(_arg0)"),
            ("BlendInfo", "aggregate:24", true, "blend(_arg0, _arg1)"),
            ("UniformComponents", "u64", false, "uniform(_arg0)"),
            ("SkinToneKey", "aggregate:16", false, "skin_tone(_arg0)"),
            ("SkinToneIndex", "f32", false, "skin_tone_index(_arg0)"),
            (
                "SecondaryNormalMapWeight",
                "f32",
                true,
                "normal(_arg0, _arg1)",
            ),
            ("MorphWeightA", "f32", false, "morph(_arg0, 0)"),
            ("MorphWeightB", "f32", false, "morph(_arg0, 1)"),
            ("MorphWeightC", "f32", false, "morph(_arg0, 2)"),
            ("MorphWeightD", "f32", false, "morph(_arg0, 3)"),
            ("HairBaseColor", "aggregate:12", false, "color(_arg0, 0)"),
            ("HairHaloLowColor", "aggregate:12", false, "color(_arg0, 1)"),
            (
                "HairHaloHighColor",
                "aggregate:12",
                false,
                "color(_arg0, 2)",
            ),
        ] {
            let entry = format!("CASUtils_SimOutfitGet{name}Impl");
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", &entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = if second {
                json!([{"name":"handle","kind":"u32"},{"name":"index","kind":"u32"}])
            } else {
                json!([{"name":"handle","kind":"u32"}])
            };
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::resources::outfit::{dispatch}")),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_each_outfit_morph_write_by_handle_and_scalar() {
        for (i, letter) in ["A", "B", "C", "D"].into_iter().enumerate() {
            let entry = format!("CASUtils_SimOutfitSetMorphWeight{letter}Impl");
            let mut decl = import(0x0600_0001, "Sims3Common.dll", &entry, "void");
            decl["assembly"] = json!("ScriptCore");
            decl["class"] = json!("ScriptCore.CASUtils");
            decl["arguments"] =
                json!([{"name":"handle","kind":"u32"},{"name":"weight","kind":"f32"}]);
            let generated = generate_stubs(&json!([decl]).to_string()).unwrap();
            assert!(generated.rust_source.contains(&format!(
                "crate::resources::outfit::set_morph(_arg0, {i}, _arg1);"
            )));
        }
    }

    #[test]
    fn binds_rig_lookups_as_distinct_key_queries() {
        for (entry, dispatch) in [
            ("CASUtils_GetRigKeyImpl", "sim_rig_key"),
            ("CASUtils_SimOutfitGetRigKeyImpl", "sim_outfit_rig_key"),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "aggregate:16");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = json!([{ "name": "source", "kind": "u32" }]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(&format!(
                "NativeAggregate16(crate::saved_native_reader::{dispatch}(_arg0))"
            )));
            assert!(!generated.rust_source.contains("record_initialization_stub"));
        }
    }

    #[test]
    fn binds_minimum_locomotion_distance_to_owner_and_animation_spec() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec",
            "f32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.RouteManager");
        declaration["arguments"] = json!([
            {"name": "owner", "kind": "u64"},
            {"name": "spec", "kind": "aggregate:16"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("minimum_locomotion_distance(_arg0, _arg1.0)"));
        assert!(!generated.rust_source.contains("record_unimplemented"));
    }

    #[test]
    fn binds_separate_species_rectangles_as_16_byte_values() {
        for (entry, reader) in [
            (
                "RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies",
                "dynamic_avoidance_rect",
            ),
            (
                "RouteManager_GetFootBoundaryRectForAgeSpecies",
                "foot_boundary_rect",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "aggregate:16");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.RouteManager");
            declaration["arguments"] = json!([{ "name": "flags", "kind": "u32" }]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(&format!(
                "NativeAggregate16(crate::resources::{reader}(_arg0))"
            )));
            assert!(!generated.rust_source.contains("record_unimplemented"));
        }
    }

    #[test]
    fn counts_objects_in_range_with_a_type_vector_and_radius() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Query_CountObjectsInRange",
            "u32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Queries");
        declaration["arguments"] = json!([
            {"name": "type", "kind": "ptr"},
            {"name": "center", "kind": "aggregate:12"},
            {"name": "radius", "kind": "f32"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "crate::saved_native_reader::count_in_range(_arg0, crate::native::read_vector3(_arg1.0), _arg2)"
        ));
        assert!(generated
            .rust_source
            .contains("crate::native::vector3_argument(_arg1.0)"));
        assert!(!generated.rust_source.contains("record_unimplemented"));
        declaration["result"] = json!("ptr");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn overlapping_sims_use_the_typed_array_query_and_preserve_the_expansion() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Query_GetSimsOverlappingFootprint",
            "ptr",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Queries");
        declaration["arguments"] = json!([
            {"name":"type","kind":"ptr"}, {"name":"owner","kind":"u64"},
            {"name":"name","kind":"u32"}, {"name":"expansion","kind":"f32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.aliases.is_empty());
        assert!(generated.rust_source.contains(
            "crate::saved_native_reader::footprints::overlapping_sims(_arg0, _arg1, _arg2, _arg3)"
        ));
        assert!(!generated.rust_source.contains("record_unimplemented"));
        declaration["arguments"][3]["kind"] = json!("i32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn recognizes_the_spatial_query_center_as_a_vector() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Query_GetObjectsInRange",
            "ptr",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Queries");
        declaration["arguments"] = json!([
            {"name": "type", "kind": "ptr"},
            {"name": "center", "kind": "aggregate:12"},
            {"name": "radius", "kind": "f32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::native::vector3_argument(_arg1.0)"));
    }

    #[test]
    fn placement_pqi_uses_an_input_array_and_two_by_reference_arguments() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "World_TestObjectPlacementPQI",
            "i8",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"object","kind":"u64"}, {"name":"options","kind":"u32"},
            {"name":"ignore","kind":"ptr"}, {"name":"position","kind":"ptr"},
            {"name":"orientation","kind":"ptr"}
        ]);
        let source = generate_stubs(&json!([declaration]).to_string())
            .unwrap()
            .rust_source;
        assert!(source.contains(
            "saved_native_reader::placement_pqi::test(_arg0, _arg1, _arg2, _arg3, _arg4)"
        ));
        assert!(source.contains("placement_pqi::vector::<3>(_arg3)"));
        assert!(source.contains("placement_pqi::vector::<4>(_arg4)"));
        assert!(!source.contains("placement_pqi::vector::<2>"));
        assert!(!source.contains("record_initialization_stub"));
    }

    #[test]
    fn binds_world_find_good_location_and_traces_the_input_vector() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "World_FindGoodLocation",
            "i8",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"id","kind":"u64"}, {"name":"start","kind":"aggregate:12"},
            {"name":"direction","kind":"i32"}, {"name":"initial","kind":"i32"},
            {"name":"facings","kind":"u32"}, {"name":"constraints","kind":"u32"},
            {"name":"room","kind":"i32"}, {"name":"platform","kind":"i32"},
            {"name":"validator","kind":"ptr"}, {"name":"ignored","kind":"ptr"},
            {"name":"point","kind":"ptr"}, {"name":"angle","kind":"ptr"},
            {"name":"worldOnly","kind":"i8"}, {"name":"scale","kind":"i32"},
            {"name":"radius","kind":"f32"}
        ]);
        let source = generate_stubs(&json!([declaration]).to_string())
            .unwrap()
            .rust_source;
        assert!(source.contains("crate::saved_native_reader::placement::find_good_location("));
        assert!(source.contains("crate::native::vector3_argument(_arg1.0)"));
        assert!(!source.contains("record_initialization_stub"));
    }

    #[test]
    fn binds_mood_state_to_accessory_output_using_the_installed_abi() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "World_UpdateMoodStateImpl",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"index","kind":"u32"},
            {"name":"shown","kind":"i8"},
            {"name":"red","kind":"f32"},
            {"name":"green","kind":"f32"},
            {"name":"blue","kind":"f32"},
            {"name":"mood","kind":"i32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::mood::update(_arg1 != 0, [_arg2, _arg3, _arg4], _arg5)"));
        assert!(!generated.rust_source.contains("record_initialization_stub"));
    }

    #[test]
    fn binds_line_of_sight_to_the_saved_world_with_a_byte_flag() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "World_CanSeeObjectImpl",
            "i8",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name": "eyePos", "kind": "aggregate:12"},
            {"name": "targetId", "kind": "u64"},
            {"name": "passThrough", "kind": "i8"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "crate::saved_native_reader::can_see_object(crate::native::read_vector3(_arg0.0), _arg1, _arg2 != 0)"
        ));
        assert!(generated
            .rust_source
            .contains("crate::native::vector3_argument(_arg0.0)"));
    }

    #[test]
    fn binds_world_file_searches_with_the_installed_abi() {
        for (entry, result, operation) in [
            ("GameUtils_CreateWorldFileSearchImpl", "u32", "create"),
            ("GameUtils_WorldFileSearchCompleteImpl", "i8", "complete"),
            ("GameUtils_WorldFileSearchMoveNextImpl", "i8", "move_next"),
            ("GameUtils_WorldFileSearchGetCurrentImpl", "ptr", "current"),
            ("GameUtils_WorldFileSearchFreeSearchImpl", "void", "free"),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.GameUtils");
            declaration["arguments"] = json!([{"name": "handle", "kind": "u32"}]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::world_file_search::{operation}(_arg0)")),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_the_cas_part_search_cursor_and_72_byte_result() {
        for (entry, result, call) in [
            (
                "CASUtils_CreatePartSearchImpl",
                "u32",
                "crate::key_search::create(oh_formats::types::CASP)",
            ),
            (
                "CASUtils_PartSearchCompleteImpl",
                "i8",
                "i8::from(crate::key_search::complete(_arg0))",
            ),
            (
                "CASUtils_PartSearchMoveNextImpl",
                "i8",
                "i8::from(crate::key_search::move_next(_arg0))",
            ),
            (
                "CASUtils_PartSearchGetCurrentImpl",
                "aggregate:72",
                "NativeAggregate72(crate::key_search::current_part(_arg0))",
            ),
            (
                "CASUtils_PartSearchFreeSearchImpl",
                "void",
                "crate::key_search::free(_arg0);",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = if entry == "CASUtils_CreatePartSearchImpl" {
                json!([])
            } else {
                json!([{"name": "handle", "kind": "u32"}])
            };
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_unimplemented"),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_resource_key_searches_and_outfit_queries() {
        for (entry, result, call) in [
            (
                "CASUtils_SimOutfitGetAgeGenderSpeciesImpl",
                "u32",
                "crate::resources::sim_outfit_age_gender_species(_arg0)",
            ),
            (
                "CASUtils_CreateKeySearchImpl",
                "u32",
                "crate::key_search::create(_arg0)",
            ),
            (
                "CASUtils_KeySearchCompleteImpl",
                "i8",
                "i8::from(crate::key_search::complete(_arg0))",
            ),
            (
                "CASUtils_KeySearchMoveNextImpl",
                "i8",
                "i8::from(crate::key_search::move_next(_arg0))",
            ),
            (
                "CASUtils_KeySearchGetCurrentImpl",
                "aggregate:16",
                "NativeAggregate16(crate::key_search::current(_arg0))",
            ),
            (
                "CASUtils_KeySearchFreeSearchImpl",
                "void",
                "crate::key_search::free(_arg0);",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = json!([{"name": "handle", "kind": "u32"}]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_cas_part_preset_queries_by_key_with_index_or_id() {
        for (name, result, args, call) in [
            ("NumPresets", "u32", 1, "count(_arg0.0)"),
            ("GetPreset", "ptr", 2, "text(_arg0.0, _arg1)"),
            ("GetPresetId", "u32", 2, "id(_arg0.0, _arg1)"),
            ("IsUserPreset", "i8", 2, "is_user(_arg0.0, _arg1)"),
        ] {
            let entry = format!("CASUtils_PartData{name}Impl");
            let mut row = import(0x0600_0001, "Sims3Common.dll", &entry, result);
            row["assembly"] = json!("ScriptCore");
            row["class"] = json!("ScriptCore.CASUtils");
            row["arguments"] = json!([{"name":"key","kind":"aggregate:16"}]);
            if args > 1 {
                row["arguments"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"name":"id","kind":"u32"}));
            }
            let generated = generate_stubs(&json!([row]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::resources::part_data::{call}")),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_category_replacement_with_an_inline_key_and_part() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "CASUtils_FindReplacementPartForCategoryImpl",
            "aggregate:72",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CASUtils");
        declaration["arguments"] = json!([
            {"name":"nakedKey","kind":"aggregate:16"},
            {"name":"ageGenderSpecies","kind":"u32"},
            {"name":"category","kind":"u32"},
            {"name":"bodyType","kind":"u32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "NativeAggregate72(crate::resources::replacement_cas_part(_arg0.0, _arg1, _arg2, _arg3))"
        ));
    }

    #[test]
    fn binds_cas_part_selection_with_all_four_filters_and_an_inline_result() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "CASUtils_GetCASPartImpl",
            "aggregate:72",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CASUtils");
        declaration["arguments"] = json!([
            {"name":"ageGenderSpecies","kind":"u32"},
            {"name":"category","kind":"u32"},
            {"name":"bodyType","kind":"u32"},
            {"name":"random","kind":"i8"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "NativeAggregate72(crate::resources::select_cas_part(_arg0, _arg1, _arg2, _arg3 != 0))"
        ));
    }

    #[test]
    fn binds_every_facial_blend_query_with_its_resource_abi() {
        let handle = json!([{"name": "handle", "kind": "u32"}]);
        for (operation, result, arguments, call) in [
            (
                "Load",
                "u32",
                json!([{"name": "key", "kind": "aggregate:16"}]),
                "load(_arg0.0)",
            ),
            ("GetName", "ptr", handle.clone(), "name(_arg0)"),
            ("GetBlendType", "u32", handle.clone(), "blend_type(_arg0)"),
            (
                "GetRegionFlags",
                "u32",
                handle.clone(),
                "region_flags(_arg0)",
            ),
            (
                "SupportsAgeGenderSpecies",
                "i8",
                json!([{"name":"handle","kind":"u32"},{"name":"flags","kind":"u32"}]),
                "supports(_arg0, _arg1)",
            ),
            ("Free", "void", handle, "free(_arg0);"),
        ] {
            let entry = format!("CASUtils_FacialBlend{operation}Impl");
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", &entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.CASUtils");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(
                generated
                    .rust_source
                    .contains(&format!("crate::facial_blend::{call}")),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_saved_world_activation_services_with_the_installed_abi() {
        for (class, entry, result, arguments, call) in [
            (
                "ScriptCore.World",
                "World_CapturePhoto",
                "void",
                json!([{"name":"style","kind":"u32"},{"name":"objects","kind":"ptr"},{"name":"callback","kind":"ptr"}]),
                "crate::photo_capture::request(_arg0, unsafe { crate::native::object_ids(_arg1) }, _arg2)",
            ),
            (
                "ScriptCore.SocialFeatures",
                "SocialFeaturesHost_IsLoggedIn",
                "i8",
                json!([]),
                "crate::native::SERVICES.is_logged_in()",
            ),
            (
                "ScriptCore.VideoRecorder",
                "VideoRecorder_GetStatus",
                "u32",
                json!([]),
                "crate::native::SERVICES.recording_status()",
            ),
            (
                "ScriptCore.DeviceConfig",
                "DeviceConfig_GetProperty",
                "i32",
                json!([{"name":"name", "kind":"wstr"}, {"name":"default", "kind":"i32"}]),
                "crate::device_config::get_property(unsafe { crate::wide_path(_arg0) }, _arg1)",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_OnCloseImpl",
                "void",
                json!([]),
                "crate::user_tools::on_close()",
            ),
            (
                "ScriptCore.UserToolUtils",
                "UserToolUtils_ShutdownUserToolManagerImpl",
                "void",
                json!([]),
                "crate::user_tools::shutdown_manager()",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_RequestLerpToZoomAndRotation",
                "void",
                json!([{"name":"zoom", "kind":"f32"}, {"name":"pitch", "kind":"f32"}, {"name":"yaw", "kind":"f32"}, {"name":"seconds", "kind":"f32"}]),
                "camera::map::lerp(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_EnableMapViewMode",
                "void",
                json!([{"name":"seconds", "kind":"f32"}]),
                "camera::map::enable(_arg0)",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_DisableMapViewMode",
                "void",
                json!([{"name":"distance", "kind":"f32"}, {"name":"pitch", "kind":"f32"}, {"name":"seconds", "kind":"f32"}]),
                "camera::map::disable(_arg0, _arg1, _arg2)",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetControllerType",
                "u32",
                json!([]),
                "crate::saved_native_reader::camera::controller_type()",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_IsMapViewModeEnabled",
                "i8",
                json!([]),
                "crate::saved_native_reader::camera::is_map_view_mode_enabled()",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetObjectFollowId",
                "u64",
                json!([]),
                "crate::saved_native_reader::camera::object_follow_id()",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_EnableObjectFollow",
                "void",
                json!([{"name":"object", "kind":"u64"}, {"name":"offset", "kind":"aggregate:12"}]),
                "camera::enable_object_follow(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_DisableObjectFollow",
                "void",
                json!([]),
                "camera::disable_object_follow()",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetPosition",
                "aggregate:12",
                json!([]),
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::position()))",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetTarget",
                "aggregate:12",
                json!([]),
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::target()))",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetLODInterestPosition",
                "aggregate:12",
                json!([]),
                "NativeAggregate12(crate::native::write_vector3(crate::saved_native_reader::camera::lod_interest_position()))",
            ),
            (
                "ScriptCore.CameraController",
                "Camera_GetZoom",
                "f32",
                json!([]),
                "crate::saved_native_reader::camera::zoom()",
            ),
            (
                "ScriptCore.UIManager",
                "UIManager_ShutdownLayoutImpl",
                "void",
                json!([{"name":"layout", "kind":"u32"}]),
                "crate::windows::shutdown_layout(_arg0)",
            ),
            (
                "ScriptCore.UIManager",
                "UIManager_GetStringPropertyImpl",
                "ptr",
                json!([{"name":"window", "kind":"u32"}, {"name":"field", "kind":"u32"}]),
                "crate::windows::string_property(_arg0, _arg1)",
            ),
            (
                "ScriptCore.UIManager",
                "UIManager_TextAutoSizeImpl",
                "void",
                json!([{"name":"window", "kind":"u32"}, {"name":"height", "kind":"i32"}]),
                "crate::windows::text_auto_size(_arg0, _arg1 != 0)",
            ),
            (
                "ScriptCore.World",
                "World_DeleteTravelDBResource",
                "i8",
                json!([{"name":"key", "kind":"aggregate:16"}]),
                "crate::photo_resource::delete(_arg0.0)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(class);
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_initialization_stub"),
                "{entry}"
            );
            declaration["result"] = json!("f64");
            assert!(
                generate_stubs(&json!([declaration]).to_string()).is_err(),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_the_locale_and_logo_suffixes() {
        for (entry, call, arguments) in [
            (
                "LocalizedStringService_GetLocalizedStringByUInt64",
                "crate::game_locale::localized_string(_arg0)",
                json!([{"name": "key", "kind": "u64"}]),
            ),
            (
                "LocalizedStringService_GetLocalizedStringByString",
                "unsafe { crate::native::localized_string_by_name(_arg0) }",
                json!([{"name": "key", "kind": "wstr"}]),
            ),
            (
                "LocalizedStringService_GetLocale",
                "crate::game_locale::locale()",
                json!([]),
            ),
            (
                "LocalizedStringService_GetLocalizedLogoSuffix",
                "crate::game_locale::localized_logo_suffix(false)",
                json!([]),
            ),
            (
                "LocalizedStringService_GetLocalizedLogoSuffixEP",
                "crate::game_locale::localized_logo_suffix(true)",
                json!([]),
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "ptr");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.LocalizedStringService");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_ui_localization_for_both_shared_and_standalone_symbols() {
        for (suffix, argument, result, call, shared) in [
            (
                "GetLocalizedStringByString",
                "wstr",
                "ptr",
                "crate::native::localized_string_by_name(",
                true,
            ),
            (
                "GetLocalizedStringByUInt64",
                "u64",
                "ptr",
                "crate::game_locale::localized_string(",
                true,
            ),
            (
                "GetLocalizedStringByStringKey",
                "wstr",
                "ptr",
                "crate::game_locale::localized_string_by_key(",
                false,
            ),
            (
                "ChangeLocale",
                "wstr",
                "void",
                "crate::game_locale::change_locale(",
                false,
            ),
        ] {
            let entry = format!("LocalizedStringService_{suffix}");
            let mut ui = import(0x0600_0001, "UTFConnector.dll", &entry, result);
            ui["assembly"] = json!("UI");
            ui["class"] = json!("Sims3.UI.LocalizedStringService");
            ui["arguments"] = json!([{"name":"key","kind":argument}]);
            let mut declarations = vec![ui.clone()];
            if shared {
                let mut common = ui.clone();
                common["assembly"] = json!("ScriptCore");
                common["module"] = json!("Sims3Common");
                common["class"] = json!("ScriptCore.LocalizedStringService");
                declarations.push(common);
            }
            let generated = generate_stubs(&json!(declarations).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), if shared { 2 } else { 1 });
            let mut bodies = generated.rust_source.split("#[export_name = ").skip(1);
            let original = bodies.next().unwrap();
            assert!(original.contains(call), "{entry}");
            assert_eq!(original.contains("variant::take_wide"), result == "ptr");
            for alias in &generated.aliases {
                let body = bodies.next().unwrap();
                assert!(body.contains(&alias.symbol));
                assert!(body.contains(call));
                assert!(!body.contains("variant::take_wide"));
                assert!(!body.contains("record_initialization_stub"));
            }
            if result == "void" {
                let mut legacy = ui.clone();
                legacy["result"] = json!("ptr");
                assert!(generate_stubs(&json!([legacy]).to_string()).is_err());
                legacy["result_marshal"] = json!("CustomMarshaler");
                let corrected = generate_stubs(&json!([legacy]).to_string()).unwrap();
                assert_eq!(corrected.rust_source, generated.rust_source);
            }
            let mut other = ui.clone();
            other["assembly"] = json!("Other");
            let absent = generate_stubs(&json!([other]).to_string()).unwrap();
            assert!(!absent.rust_source.contains(call));
            ui["arguments"][0]["kind"] = json!("u32");
            assert!(generate_stubs(&json!([ui]).to_string()).is_err());
        }
    }

    #[test]
    fn binds_the_collator_compare() {
        let mut declaration = import(0x0600_0001, "Sims3Common.dll", "EAText_Compare", "i32");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.EAText");
        declaration["arguments"] = json!([
            {"name": "s1", "kind": "wstr"},
            {"name": "s2", "kind": "wstr"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("unsafe { crate::ea_text::compare(_arg0, _arg1) }"));
        assert!(!generated
            .rust_source
            .contains("record_initialization_stub(\"EAText_Compare\")"));
    }

    #[test]
    fn binds_the_text_formatting_natives() {
        for (entry, call, arguments) in [
            (
                "EAText_GetMoneyString",
                "crate::ea_text::money_string(_arg0)",
                json!([{"name": "amount", "kind": "i64"}]),
            ),
            (
                "EAText_GetNumberString",
                "crate::ea_text::number_string(_arg0)",
                json!([{"name": "number", "kind": "f64"}]),
            ),
            (
                "EAText_GetTimeString",
                "crate::ea_text::time_string(_arg0, _arg1, _arg2, _arg3 != 0)",
                json!([
                    {"name": "hour", "kind": "i32"},
                    {"name": "minute", "kind": "i32"},
                    {"name": "second", "kind": "i32"},
                    {"name": "useTwelveHourClock", "kind": "i8"}
                ]),
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "ptr");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.EAText");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_manager_changes_and_scene_entry_to_the_saved_world() {
        for (entry, call) in [
            (
                "World_AddObjectToObjectManagerImpl",
                "crate::saved_native_reader::add_object_to_manager(_arg0);",
            ),
            (
                "World_RemoveObjectFromObjectManagerImpl",
                "crate::saved_native_reader::remove_object_from_manager(_arg0);",
            ),
            (
                "World_AddObjectToSceneImpl",
                "crate::saved_native_reader::add_object_to_scene(_arg0);",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "void");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.World");
            declaration["arguments"] = json!([{"name": "objectId", "kind": "u64"}]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_map_tag_setup_and_the_two_frame_updates() {
        let mut setup = vec!["aggregate:8"];
        setup.extend(["f32"; 9]);
        setup.extend(["aggregate:16", "f32", "f32", "u32"]);
        for (entry, kinds, call) in [
            (
                "UIManager_InitMapTagSystemImpl",
                setup,
                "map_tags::init(_arg0.0, [_arg1, _arg2, _arg3, _arg4, _arg5, _arg6, _arg7, _arg8, _arg9], _arg10.0, [_arg11, _arg12], _arg13)",
            ),
            ("UIManager_UpdateMapTagCameraImpl", vec![], "map_tags::update_camera()"),
            ("UIManager_UpdateMapTagsImpl", vec![], "map_tags::update_tags()"),
        ] {
            let mut row = import(0x0600_0001, "Sims3Common.dll", entry, "void");
            row["assembly"] = json!("ScriptCore");
            row["class"] = json!("ScriptCore.UIManager");
            row["arguments"] = Value::Array(kinds.into_iter().enumerate()
                .map(|(i, kind)| json!({"name": format!("arg{i}"), "kind": kind}))
                .collect());
            let source = generate_stubs(&json!([row]).to_string()).unwrap().rust_source;
            assert!(source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_map_tag_camera_queries_and_both_sides_of_world_attachments() {
        let attach = [
            "u32",
            "u64",
            "aggregate:12",
            "aggregate:8",
            "i8",
            "i8",
            "i8",
        ];
        let point = ["u32", "aggregate:12", "aggregate:8", "i8", "i8", "i8", "i8"];
        let detach = ["u32", "i8", "i8"];
        for (entry, result, kinds, call) in [
            ("World_WinAttachToObjImpl", "void", &attach[..],
             "map_tags::attach_object(_arg0, _arg1, _arg2.0, _arg3.0, _arg4 != 0, _arg5 != 0, _arg6 != 0)"),
            ("World_WinAttachToWorldPositionImpl", "void", &point[..],
             "map_tags::attach_point(_arg0, _arg1.0, _arg2.0, _arg3 != 0, _arg4 != 0, _arg5 != 0, _arg6 != 0)"),
            ("World_WinDetachFromWorldPositionImpl", "void", &detach[..], "map_tags::detach(_arg0, _arg1 != 0)"),
            ("World_WinDetachFromObjImpl", "void", &detach[..], "map_tags::detach(_arg0, _arg1 != 0)"),
            ("World_SetMapTagStickToScreenBoundsImpl", "void", &["u32", "i8"][..], "map_tags::set_sticky(_arg0, _arg1 != 0)"),
            ("World_ForceMaptagTickImpl", "void", &["u32"][..], "map_tags::force_tick(_arg0)"),
            ("UIManager_GetMapTagInfoImpl", "i8", &["u64", "ptr", "ptr"][..], "map_tag::info(_arg0, _arg1, _arg2)"),
            ("UIManager_CullMapTagByPositionImpl", "i8", &["aggregate:12"][..], "map_tags::visible(crate::native::read_vector3(_arg0.0))"),
            ("UIManager_ShutdownMapTagSystemImpl", "void", &[][..], "map_tags::shutdown()"),
        ] {
            let mut row = import(0x0600_0001, "Sims3Common.dll", entry, result);
            row["assembly"] = json!("ScriptCore");
            row["class"] = json!(if entry.starts_with("World_") {
                "ScriptCore.World"
            } else {
                "ScriptCore.UIManager"
            });
            row["arguments"] = Value::Array(kinds.iter().enumerate()
                .map(|(i, kind)| json!({"name": format!("arg{i}"), "kind": kind}))
                .collect());
            let source = generate_stubs(&json!([row]).to_string()).unwrap().rust_source;
            assert!(source.contains(call), "{entry}");
        }
    }

    #[test]
    fn scene_pick_requires_a_window_and_seven_output_pointers() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "UIManager_GetPickInfoImpl",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.UIManager");
        declaration["arguments"] = json!([
            {"name":"window", "kind":"u32"}, {"name":"x", "kind":"ptr"},
            {"name":"y", "kind":"ptr"}, {"name":"object", "kind":"ptr"},
            {"name":"type", "kind":"ptr"}, {"name":"world", "kind":"ptr"},
            {"name":"display", "kind":"ptr"}, {"name":"cas", "kind":"ptr"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "windows::pick::get(_arg0, [_arg1, _arg2, _arg3, _arg4, _arg5, _arg6, _arg7])"
        ));
        declaration["arguments"][3]["kind"] = json!("u64");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn binds_the_headless_pointer_and_window_teardown() {
        for (entry, result, arguments, call) in [
            (
                "UIManager_SetOverrideCursorImpl",
                "void",
                json!([{"name": "cursor", "kind": "u32"}]),
                "crate::windows::set_override_cursor(_arg0);",
            ),
            (
                "UIManager_GetWindowCursorImpl",
                "u32",
                json!([{"name": "cursor", "kind": "u32"}]),
                "crate::windows::window_cursor(_arg0)",
            ),
            (
                "UIManager_GetInstanceIDImpl",
                "u32",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::instance_id(_arg0)",
            ),
            (
                "UIManager_GetCustomControlIDImpl",
                "u32",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::custom_control_id(_arg0)",
            ),
            (
                "UIManager_DestroyWindowImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::destroy_window(_arg0);",
            ),
            (
                "UIManager_DestroyUIImageImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::destroy_image(_arg0);",
            ),
            (
                "UIManager_DestroyUIHitMaskImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::destroy_image(_arg0);",
            ),
            (
                "UIManager_DestroyDrawableImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::destroy_drawable(_arg0);",
            ),
            (
                "UIManager_GetChildByIDImpl",
                "u32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "id", "kind": "u32"},
                    {"name": "recursive", "kind": "i8"}
                ]),
                "crate::windows::child_by_id(_arg0, _arg1, _arg2 != 0)",
            ),
            (
                "UIManager_InitUIHierarchyImpl",
                "void",
                json!([]),
                "crate::windows::init_ui_hierarchy();",
            ),
            (
                "UIManager_UpdateResolutionImpl",
                "void",
                json!([{"name": "width", "kind": "u32"}, {"name": "height", "kind": "u32"},
                       {"name": "refresh", "kind": "u32"}, {"name": "fullscreen", "kind": "i32"}]),
                "crate::windows::update_resolution(_arg0, _arg1);",
            ),
            (
                "UIManager_DestroyLayoutImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::destroy_layout(_arg0);",
            ),
            (
                "UIManager_GetParentWindowImpl",
                "u32",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::parent_window(_arg0)",
            ),
            (
                "UIManager_AddChildImpl",
                "void",
                json!([{"name": "p", "kind": "u32"}, {"name": "c", "kind": "u32"}]),
                "crate::windows::add_child_window(_arg0, _arg1)",
            ),
            (
                "UIManager_GetFloatPropertyImpl",
                "f32",
                json!([{"name": "h", "kind": "u32"}, {"name": "p", "kind": "u32"}]),
                "crate::windows::float_property(_arg0, _arg1)",
            ),
            (
                "UIManager_GetRectFloatPropertyImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "value", "kind": "ptr"}
                ]),
                "crate::windows::write_rect(_arg2, rect)",
            ),
            (
                "UIManager_SetRectFloatPropertyImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "value", "kind": "ptr"}
                ]),
                "crate::windows::set_rect_float_from(_arg0, _arg1, _arg2.cast_const())",
            ),
            (
                "UIManager_SetStringPropertyImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "value", "kind": "wstr"}
                ]),
                "crate::native::set_window_string(_arg0, _arg1, _arg2)",
            ),
            (
                "UIManager_RegisterCustomControlDelegatesImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "t", "kind": "u16"},
                    {"name": "get", "kind": "ptr"},
                    {"name": "set", "kind": "ptr"}
                ]),
                "crate::windows::register_custom_control_delegates(_arg0, _arg1, _arg2, _arg3, _arg4);",
            ),
            (
                "UIManager_GetUInt32PropertyImpl",
                "u32",
                json!([{"name": "h", "kind": "u32"}, {"name": "p", "kind": "u32"}]),
                "crate::windows::uint32_property(_arg0, _arg1)",
            ),
            (
                "UIManager_SetUInt32PropertyImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "v", "kind": "u32"}
                ]),
                "crate::windows::set_uint32_property(_arg0, _arg1, _arg2)",
            ),
            (
                "UIManager_LoadLayoutAndAddToWindowByIDImpl",
                "u32",
                json!([
                    {"name": "instance", "kind": "u64"},
                    {"name": "group", "kind": "u32"},
                    {"name": "type", "kind": "u32"},
                    {"name": "id", "kind": "u32"}
                ]),
                "crate::windows::load_layout_by_id(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "UIManager_LoadLayoutImpl",
                "u32",
                json!([
                    {"name": "instance", "kind": "u64"},
                    {"name": "group", "kind": "u32"},
                    {"name": "type", "kind": "u32"}
                ]),
                "crate::windows::load_layout_detached(_arg0, _arg1, _arg2)",
            ),
            (
                "UIManager_LoadLayoutAndAddToWindowImpl",
                "u32",
                json!([
                    {"name": "instance", "kind": "u64"},
                    {"name": "group", "kind": "u32"},
                    {"name": "type", "kind": "u32"},
                    {"name": "h", "kind": "u32"}
                ]),
                "crate::windows::load_layout_into(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "UIManager_IsWindowAttachedImpl",
                "i8",
                json!([{"name": "h", "kind": "u32"}]),
                "i8::from(crate::windows::is_window_attached(_arg0))",
            ),
            (
                "UIManager_GetChildByIndexImpl",
                "u32",
                json!([{"name": "h", "kind": "u32"}, {"name": "i", "kind": "u32"}]),
                "crate::windows::child_by_index(_arg0, _arg1)",
            ),
            (
                "UIManager_MoveDrawOrderImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}, {"name": "f", "kind": "i32"}]),
                "crate::windows::move_draw_order(_arg0, _arg1 != 0);",
            ),
            (
                "UIManager_GetPhysicalAreaImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}, {"name": "area", "kind": "ptr"}]),
                "crate::windows::physical_area_into(_arg0, _arg1)",
            ),
            (
                "UIManager_WindowScreenTransformImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "i", "kind": "ptr"},
                    {"name": "o", "kind": "ptr"},
                    {"name": "s", "kind": "i32"}
                ]),
                "if !unsafe { crate::windows::window_screen_transform_into(_arg0, _arg1, _arg2, _arg3 != 0) } { crate::saved_native_reader::record_initialization_stub(\"UIManager_WindowScreenTransformImpl\"); }",
            ),
            (
                "UIManager_GetThumbnailImageImpl",
                "u32",
                json!([
                    {"name": "key", "kind": "aggregate:16"},
                    {"name": "templateObjectId", "kind": "u64"},
                    {"name": "index", "kind": "i32"},
                    {"name": "ageGender", "kind": "u32"},
                    {"name": "size", "kind": "i32"},
                    {"name": "liveUpdate", "kind": "i8"},
                    {"name": "camera", "kind": "i32"},
                    {"name": "technique", "kind": "i32"},
                    {"name": "geoState", "kind": "u32"},
                    {"name": "matState", "kind": "u32"},
                    {"name": "placeholder", "kind": "u32"},
                    {"name": "doNotCache", "kind": "i8"},
                    {"name": "additionalSizesToCache", "kind": "u32"}
                ]),
                "crate::windows::thumbnail_image(_arg0.0, _arg1, _arg2, _arg3, _arg4, _arg5 != 0, _arg6, _arg7, _arg8, _arg9, _arg10, _arg11 != 0, _arg12)",
            ),
            (
                "UIManager_GetDrawablePropertyImpl",
                "u32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "i", "kind": "u32"}
                ]),
                "crate::windows::drawable_property(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetDrawablePropertyImpl\"); 0 })",
            ),
            (
                "UIManager_GetImagePropertyImpl",
                "u32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "i", "kind": "u32"}
                ]),
                "crate::windows::image_property(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_GetImagePropertyImpl\"); 0 })",
            ),
            (
                "UIManager_SetImagePropertyImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "u32"},
                    {"name": "i", "kind": "u32"},
                    {"name": "m", "kind": "u32"}
                ]),
                "if !crate::windows::set_image_property(_arg0, _arg1, _arg2, _arg3) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetImagePropertyImpl\"); }",
            ),
            (
                "UIManager_NewEffectImpl",
                "u32",
                json!([{"name":"kind", "kind":"u32"}]),
                "crate::windows::new_effect(_arg0)",
            ),
            (
                "UIManager_DestroyEffectImpl",
                "void",
                json!([{"name":"h", "kind":"u32"}]),
                "crate::windows::destroy_effect(_arg0)",
            ),
            (
                "UIManager_TriggerEffectImpl",
                "void",
                json!([{"name":"h", "kind":"u32"}, {"name":"reverse", "kind":"i8"}]),
                "crate::windows::trigger_effect(_arg0, _arg1 != 0)",
            ),
            (
                "UIManager_ResetEffectImpl",
                "void",
                json!([{"name":"h", "kind":"u32"}, {"name":"reverse", "kind":"i8"}]),
                "crate::windows::reset_effect(_arg0, _arg1 != 0)",
            ),
            (
                "UIManager_InvalidateImpl",
                "void",
                json!([{"name":"h", "kind":"u32"}]),
                "crate::windows::invalidate(_arg0)",
            ),
            (
                "UIManager_SetFloatPropertyImpl",
                "void",
                json!([{"name":"h","kind":"u32"}, {"name":"p","kind":"u32"}, {"name":"value","kind":"f32"}]),
                "crate::windows::set_float_property(_arg0, _arg1, _arg2)",
            ),
            (
                "UIManager_GetVector2FloatPropertyImpl",
                "void",
                json!([{"name":"h","kind":"u32"}, {"name":"p","kind":"u32"}, {"name":"value","kind":"ptr"}]),
                "crate::windows::vector2_float_into(_arg0, _arg1, _arg2)",
            ),
            (
                "UIManager_SetVector2FloatPropertyImpl",
                "void",
                json!([{"name":"h","kind":"u32"}, {"name":"p","kind":"u32"}, {"name":"value","kind":"ptr"}]),
                "crate::windows::set_vector2_float_from(_arg0, _arg1, _arg2.cast_const())",
            ),
            (
                "UIManager_EffectListGenericImpl",
                "i32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "op", "kind": "u32"},
                    {"name": "i", "kind": "i32"},
                    {"name": "e", "kind": "u32"}
                ]),
                "crate::windows::effect_list(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "UIManager_AddTriggerHookImpl",
                "u32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "name", "kind": "wstr"},
                    {"name": "a", "kind": "i32"},
                    {"name": "b", "kind": "i32"},
                    {"name": "f", "kind": "i32"}
                ]),
                "unsafe { crate::native::add_trigger_hook(_arg0, _arg1, _arg2, _arg3, _arg4) }",
            ),
            (
                "UIManager_ActivateTriggerHookImpl",
                "i8",
                json!([{"name": "id", "kind": "u32"}]),
                "i8::from(crate::windows::activate_trigger_hook(_arg0, true))",
            ),
            (
                "UIManager_SetupScrollbarsImpl",
                "void",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "a", "kind": "u32"},
                    {"name": "b", "kind": "u32"}
                ]),
                "if !crate::windows::setup_scrollbars(_arg0, _arg1, _arg2) { crate::saved_native_reader::record_initialization_stub(\"UIManager_SetupScrollbarsImpl\"); }",
            ),
            (
                "UIManager_ComboBoxGenericImpl",
                "i32",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "o", "kind": "u32"},
                    {"name": "i", "kind": "i32"},
                    {"name": "v", "kind": "wstr"}
                ]),
                "unsafe { crate::native::combo_box_generic(_arg0, _arg1, _arg2, _arg3) }",
            ),
            (
                "UIManager_ComboBoxGetValueImpl",
                "ptr",
                json!([{"name": "h", "kind": "u32"}, {"name": "i", "kind": "i32"}]),
                "crate::windows::combo::get_value(_arg0, _arg1)",
            ),
            (
                "UIManager_GridGenericImpl",
                "i8",
                json!([
                    {"name": "h", "kind": "u32"},
                    {"name": "o", "kind": "u32"},
                    {"name": "a", "kind": "ptr"},
                    {"name": "b", "kind": "ptr"},
                    {"name": "c", "kind": "ptr"},
                    {"name": "d", "kind": "ptr"}
                ]),
                "if let Some(result) = unsafe { crate::windows::grid_generic_from(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5) } { result } else { crate::saved_native_reader::record_initialization_stub(\"UIManager_GridGenericImpl\"); 0 }",
            ),
            (
                "UIManager_LoadUIImageImpl",
                "u32",
                json!([
                    {"name": "i", "kind": "u64"},
                    {"name": "g", "kind": "u32"},
                    {"name": "t", "kind": "u32"}
                ]),
                "crate::windows::load_ui_image(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_LoadUIImageImpl\"); 0 })",
            ),
            (
                "UIManager_LoadUIHitMaskImpl",
                "u32",
                json!([
                    {"name": "i", "kind": "u64"},
                    {"name": "g", "kind": "u32"},
                    {"name": "t", "kind": "u32"}
                ]),
                "crate::windows::load_ui_hit_mask(_arg0, _arg1, _arg2).unwrap_or_else(|| { crate::saved_native_reader::record_initialization_stub(\"UIManager_LoadUIHitMaskImpl\"); 0 })",
            ),
            (
                "UIManager_InvalidateCursorImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::invalidate_cursor(_arg0);",
            ),
            (
                "UIManager_RegisterWindowCursorImpl",
                "void",
                json!([
                    {"name": "c", "kind": "u32"},
                    {"name": "h", "kind": "u32"},
                    {"name": "p", "kind": "ptr"},
                    {"name": "r", "kind": "i32"}
                ]),
                "crate::windows::register_window_cursor(_arg0, _arg1, unsafe { crate::windows::read_point(_arg2) }, _arg3 != 0);",
            ),
            (
                "UIManager_RegisterCustomControlFactoryImpl",
                "void",
                json!([{"name": "id", "kind": "u32"}, {"name": "b", "kind": "i32"}]),
                "crate::windows::register_custom_control_factory(_arg0, _arg1 != 0);",
            ),
            (
                "UIManager_RegisterEventImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}, {"name": "e", "kind": "u32"}]),
                "crate::windows::register_event(_arg0, _arg1);",
            ),
            (
                "UIManager_DeRegisterEventImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}, {"name": "e", "kind": "u32"}]),
                "crate::windows::deregister_event(_arg0, _arg1);",
            ),
            (
                "UIManager_DeRegisterAllEventsImpl",
                "void",
                json!([{"name": "h", "kind": "u32"}]),
                "crate::windows::deregister_all_events(_arg0);",
            ),
            (
                "UIManager_GetCursorPositionImpl",
                "void",
                json!([{"name": "p", "kind": "ptr"}]),
                "unsafe { crate::windows::cursor_position(_arg0) };",
            ),
            (
                "UIManager_SetCursorPositionImpl",
                "void",
                json!([{"name": "p", "kind": "ptr"}]),
                "unsafe { crate::windows::set_cursor_position(_arg0) };",
            ),
            (
                "UIManager_GetCaptureTargetImpl",
                "u32",
                json!([{"name":"a0","kind":"u32"}]),
                "crate::windows::input::get_capture(_arg0)",
            ),
            (
                "UIManager_GetFocusImpl",
                "u32",
                json!([{"name":"a0","kind":"u32"}]),
                "crate::windows::input::get_focus(_arg0)",
            ),
            (
                "UIManager_SetCaptureTargetImpl",
                "void",
                json!([{"name":"a0","kind":"u32"}, {"name":"a1","kind":"u32"}, {"name":"a2","kind":"i32"}]),
                "crate::windows::input::set_capture(_arg0, _arg1, _arg2 != 0);",
            ),
            (
                "UIManager_ReleaseCaptureImpl",
                "void",
                json!([{"name":"a0","kind":"u32"}, {"name":"a1","kind":"u32"}]),
                "crate::windows::input::release_capture(_arg0, _arg1);",
            ),
            (
                "UIManager_SetFocusImpl",
                "void",
                json!([{"name":"a0","kind":"u32"}, {"name":"a1","kind":"u32"}]),
                "crate::windows::input::set_focus(_arg0, _arg1);",
            ),
            (
                "UIManager_GetWindowFromPointImpl",
                "u32",
                json!([{"name": "p", "kind": "ptr"}]),
                "crate::windows::window_from_point(unsafe { crate::windows::read_point(_arg0) })",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.UIManager");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn binds_new_route_goals_with_counted_arrays_and_value_vectors() {
        for (entry, ret, kinds, call) in [
            (
                "Route_CreateRoute",
                "u32",
                "u64 u32",
                "create_routes::create(_arg0, _arg1)",
            ),
            (
                "Route_ClearDestinationList",
                "void",
                "u32",
                "create_routes::clear(_arg0)",
            ),
            (
                "Route_AddLotDestination",
                "i32",
                "u32 u32 f32 ptr u64",
                "Lot { lot_id: _arg4 }",
            ),
            (
                "Route_AddPointDestination",
                "i32",
                "u32 u32 f32 ptr aggregate:12 aggregate:12",
                "direction: crate::native::read_vector3(_arg5.0)",
            ),
            (
                "Route_AddRadialRangeDestination",
                "i32",
                "u32 u32 f32 ptr u64 aggregate:12 aggregate:12 u32 f32 f32 f32 f32 f32 f32",
                "preferred_spacing: _arg9",
            ),
            (
                "Route_AddSlotArrayDestination",
                "i32",
                "u32 u32 f32 u32 i8 ptr u64 ptr ptr",
                "create_routes::add_slots(_arg0, _arg1, _arg2",
            ),
            (
                "Route_SetValidRooms",
                "void",
                "u32 u64 ptr i32",
                "crate::native::route_rooms(_arg2)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, ret);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            declaration["arguments"] = kinds
                .split_whitespace()
                .enumerate()
                .map(|(i, kind)| json!({"name": format!("arg{i}"), "kind": kind}))
                .collect();
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_unimplemented"),
                "{entry}"
            );
            if entry == "Route_AddSlotArrayDestination" {
                for input in [
                    "float_array(_arg5)",
                    "route_slot_hashes(_arg7)",
                    "float_array(_arg8)",
                    "slot_type: _arg3, snap: _arg4 != 0, target: _arg6",
                ] {
                    assert!(generated.rust_source.contains(input), "{entry}: {input}");
                }
            } else if entry.starts_with("Route_Add") {
                assert!(generated
                    .rust_source
                    .contains("crate::native::float_array(_arg3)"));
            }
        }
    }

    #[test]
    fn binds_the_follower_forbidden_portals_and_meta_type_of_saved_routes() {
        for (entry, ret, arguments, call) in [
            (
                "Route_SetFollower",
                "void",
                json!([{"name": "route", "kind": "u32"}, {"name": "follower", "kind": "u64"}]),
                "with_route(_arg0, |route| route.set_follower(_arg1))",
            ),
            (
                "Route_ClearForbiddenPortalList",
                "void",
                json!([{"name": "route", "kind": "u32"}]),
                "route.clear_forbidden_portals()",
            ),
            (
                "Route_AddObjectToForbiddenPortalList",
                "void",
                json!([{"name": "route", "kind": "u32"}, {"name": "portal", "kind": "u64"}]),
                "route.forbid_portal(_arg1)",
            ),
            (
                "Route_GetRouteMetaType",
                "u32",
                json!([{"name": "route", "kind": "u32"}]),
                "route.meta_type()).unwrap_or(0)",
            ),
            (
                "Route_SetRouteMetaType",
                "void",
                json!([{"name": "route", "kind": "u32"}, {"name": "kind", "kind": "u32"}]),
                "route.set_meta_type(_arg1)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, ret);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
        }
    }

    #[test]
    fn traces_the_animation_spec_of_a_single_route_follower() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Route_BeginFollowingRouteAnimationSpec",
            "i8",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Route");
        declaration["arguments"] = json!([
            {"name":"route", "kind":"u32"},
            {"name":"spec", "kind":"aggregate:16"},
            {"name":"flags", "kind":"u32"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("route_start_argument(_arg0, _arg1.0)"));
    }

    #[test]
    fn binds_plan_from_point_as_three_coordinates() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Route_PlanFromPoint",
            "aggregate:72",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Route");
        declaration["arguments"] = json!([
            {"name":"route","kind":"u32"}, {"name":"x","kind":"f32"},
            {"name":"y","kind":"f32"}, {"name":"z","kind":"f32"},
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "NativeAggregate72(crate::saved_native_reader::plan_route_from_point(_arg0, [_arg1, _arg2, _arg3]))"
        ));
        assert!(!generated.rust_source.contains("record_unimplemented"));

        declaration["arguments"] = json!([
            {"name":"route","kind":"u32"}, {"name":"position","kind":"aggregate:12"},
        ]);
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn binds_route_planning_and_action_results() {
        for (entry, ret, argument, call) in [
            (
                "Route_Plan",
                "aggregate:72",
                None,
                "NativeAggregate72(crate::saved_native_reader::plan_route(_arg0))",
            ),
            (
                "Route_SetRouteActionResult",
                "void",
                Some("u32"),
                "route.set_action_result(_arg1)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, ret);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            let mut args = vec![json!({"name":"route", "kind":"u32"})];
            if let Some(kind) = argument {
                args.push(json!({"name":"value", "kind":kind}));
            }
            declaration["arguments"] = json!(args);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_unimplemented"),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_indexed_path_and_segment_queries() {
        let input = [
            ("PopPath", "void", 1, "route.pop_path()"),
            ("ResetCurrentPath", "void", 1, "route.reset_current_path()"),
            ("IsLoop", "i8", 1, "route.is_loop()"),
            (
                "GetPathDistanceRemaining",
                "f32",
                2,
                "selection::path_remaining(_arg0, _arg1)",
            ),
            ("GetNumPaths", "u32", 1, "route.num_paths()"),
            ("GetNumNodes", "u32", 1, "route.num_nodes()"),
            ("GetNumSegments", "u32", 1, "route.num_segments()"),
            ("GetRouteLength", "f32", 1, "route.route_length()"),
            ("GetPathLength", "f32", 2, "route.path_length(_arg1)"),
            (
                "GetPathData",
                "aggregate:32",
                2,
                "NativeAggregate32(crate::saved_native_reader::with_route",
            ),
            (
                "GetSegmentIdAtIndex",
                "u32",
                2,
                "paths::segment_id(_arg0, _arg1)",
            ),
            ("GetPathStartPoint", "void", 3, "Vector::PathStart)"),
            ("GetPathEndPoint", "void", 3, "Vector::PathEnd)"),
            (
                "GetPathStartDirection",
                "void",
                3,
                "Vector::PathStartDirection)",
            ),
            (
                "GetPathEndDirection",
                "void",
                3,
                "Vector::PathEndDirection)",
            ),
            ("GetSegmentStartPoint", "i8", 3, "Vector::SegmentStart)"),
            ("GetSegmentEndPoint", "i8", 3, "Vector::SegmentEnd)"),
            (
                "GetSegmentStartDirection",
                "i8",
                3,
                "Vector::SegmentStartDirection)",
            ),
            (
                "GetSegmentEndDirection",
                "i8",
                3,
                "Vector::SegmentEndDirection)",
            ),
        ];
        let args = [
            json!({"name":"route","kind":"u32"}),
            json!({"name":"index","kind":"u32"}),
            json!({"name":"result","kind":"ptr"}),
        ];
        for (query, ret, n, call) in input {
            let entry = format!("Route_{query}");
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", &entry, ret);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            declaration["arguments"] = json!(&args[..n]);
            let source = generate_stubs(&json!([declaration]).to_string())
                .unwrap()
                .rust_source;
            assert!(source.contains(call), "{entry}");
            assert!(!source.contains("record_unimplemented"), "{entry}");
        }
    }

    #[test]
    fn binds_the_replan_from_position_dest_point_and_stop_of_saved_routes() {
        for (entry, ret, arguments, call) in [
            (
                "Route_CreateSegmentAtDistanceBeforeEndOfRoute",
                "void",
                json!([{"name":"route","kind":"u32"},{"name":"distance","kind":"f32"}]),
                "create_segment_before_route_end(_arg0, _arg1)",
            ),
            (
                "Route_GetDistanceBetweenSegments",
                "f32",
                json!([{"name":"route","kind":"u32"},{"name":"start","kind":"u32"},{"name":"end","kind":"u32"}]),
                "route.distance_between(_arg1, _arg2)",
            ),
            (
                "Route_GetPointAtDistanceOnPathway",
                "void",
                json!([{"name":"route","kind":"u32"},{"name":"distance","kind":"f32"},{"name":"point","kind":"ptr"},{"name":"direction","kind":"ptr"},{"name":"index","kind":"ptr"}]),
                "write_route_sample(_arg0, _arg1, _arg2, _arg3, _arg4, false)",
            ),
            (
                "Route_GetPointAtDistanceOnRoute",
                "void",
                json!([{"name":"route","kind":"u32"},{"name":"distance","kind":"f32"},{"name":"point","kind":"ptr"},{"name":"direction","kind":"ptr"},{"name":"index","kind":"ptr"}]),
                "write_route_sample(_arg0, _arg1, _arg2, _arg3, _arg4, true)",
            ),
            (
                "Route_GetSegmentAtDistanceBeforeEnd",
                "u32",
                json!([{"name":"route","kind":"u32"},{"name":"distance","kind":"f32"},{"name":"create","kind":"i8"}]),
                "route_segment_before(_arg0, None, _arg1, _arg2 != 0)",
            ),
            (
                "Route_GetSegmentAtDistanceBeforeSegment",
                "u32",
                json!([{"name":"route","kind":"u32"},{"name":"segment","kind":"u32"},{"name":"distance","kind":"f32"},{"name":"create","kind":"i8"}]),
                "route_segment_before(_arg0, Some(_arg1), _arg2, _arg3 != 0)",
            ),
            (
                "Route_SetLoopStart",
                "void",
                json!([{"name":"route","kind":"u32"},{"name":"startPathIndex","kind":"i32"}]),
                "route.set_loop_start(_arg1)",
            ),
            (
                "Route_ReplanFromPosition",
                "aggregate:72",
                json!([{"name": "route", "kind": "u32"}, {"name": "position", "kind": "aggregate:12"}]),
                "replan_route_from_position(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            (
                "Route_GetDestPoint",
                "i8",
                json!([{"name": "route", "kind": "u32"}, {"name": "position", "kind": "ptr"}]),
                "crate::native::write_route_dest_point(_arg0, _arg1)",
            ),
            (
                "Route_StopFollowingRoute",
                "i8",
                json!([{"name": "route", "kind": "u32"}, {"name": "mode", "kind": "i32"}]),
                "crate::saved_native_reader::stop_route(_arg0, _arg1)",
            ),
            (
                "Route_BeginFollowingRouteAnimationSpec",
                "i8",
                json!([{"name": "route", "kind": "u32"}, {"name": "spec", "kind": "aggregate:16"}, {"name": "flags", "kind": "u32"}]),
                "crate::saved_native_reader::start_route(_arg0, _arg1.0, _arg2)",
            ),
            (
                "Route_IsActive",
                "i8",
                json!([{"name":"route", "kind":"u32"}]),
                "route.is_active()).unwrap_or(false)",
            ),
            (
                "Route_IsPointRoutable",
                "i8",
                json!([{"name":"route", "kind":"u32"}, {"name":"point", "kind":"aggregate:12"}]),
                "i8::from(crate::saved_native_reader::route_point_routable(_arg0, crate::native::read_vector3(_arg1.0)))",
            ),
            (
                "Route_GetLastCompletedSegment",
                "u32",
                json!([{"name": "route", "kind": "u32"}]),
                "route.last_completed_segment()).unwrap_or(0)",
            ),
            (
                "Route_GetDistanceRemaining",
                "f32",
                json!([{"name": "route", "kind": "u32"}]),
                "route.distance_remaining()).unwrap_or(0.)",
            ),
            (
                "Route_IsPointObstructedBySim",
                "u64",
                json!([{"name":"route", "kind":"u32"}, {"name":"point", "kind":"aggregate:12"}]),
                "route_sim_obstruction(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            (
                "Route_GetDestinationObstruction",
                "u64",
                json!([{"name":"route", "kind":"u32"}]),
                "route_destination_obstruction(_arg0)",
            ),
            (
                "Route_GetObstructionAtPoint",
                "u64",
                json!([{"name":"route", "kind":"u32"}, {"name":"x", "kind":"f32"},
                    {"name":"y", "kind":"f32"}, {"name":"z", "kind":"f32"}]),
                "route_point_obstruction(_arg0, [_arg1, _arg2, _arg3])",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, ret);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_unimplemented"),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_focus_lot_and_the_retail_autonomy_display_entry() {
        for (class, entry, kind, call) in [
            (
                "ScriptCore.World",
                "World_SetFocusLotImpl",
                "u64",
                "crate::saved_native_reader::lot_focus::set_focus_lot(_arg0)",
            ),
            (
                "ScriptCore.GameUtils",
                "GameUtils_UpdateLocalAutonomyRadiusDisplay",
                "f32",
                "let _ = _arg0;",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "void");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(class);
            declaration["arguments"] = json!([{"name":"value", "kind":kind}]);
            let source = generate_stubs(&json!([declaration]).to_string())
                .unwrap()
                .rust_source;
            assert!(source.contains(call), "{entry}");
            assert!(!source.contains("record_initialization_stub"), "{entry}");
            assert!(source.contains("record_native_call"), "{entry}");
        }
    }

    #[test]
    fn binds_start_up_route_and_debug_settings() {
        for (class, entry, arguments, call) in [
            (
                "ScriptCore.GameUtils",
                "GameUtils_ToggleDebugInfo",
                // A platform-invoke `bool` is a four-byte Win32 BOOL.
                json!([{"name": "on", "kind": "i32"}]),
                "crate::travel_settings::toggle_debug_info(_arg0 != 0);",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetMinimumDistanceForCarTravel",
                json!([{"name": "d", "kind": "f32"}]),
                "crate::travel_settings::set_minimum_car_distance(_arg0);",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetMinimumDistanceForBoatTravel",
                json!([{"name": "d", "kind": "f32"}]),
                "crate::travel_settings::set_minimum_boat_distance(_arg0);",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_ResetSteering",
                json!([{"name": "guid", "kind": "u64"}]),
                "crate::saved_native_reader::reset_steering(_arg0);",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetTravellingEventInterval",
                json!([{"name":"guid","kind":"u64"},{"name":"interval","kind":"f32"}]),
                "crate::saved_native_reader::set_travel_interval(_arg0, _arg1);",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetCarSpeedGlobalMultiplier",
                json!([{"name": "m", "kind": "f32"}]),
                "let _ = _arg0;",
            ),
            (
                "ScriptCore.RouteManager",
                "RouteManager_SetIsPlayerObject",
                json!([{"name": "guid", "kind": "u64"}, {"name": "state", "kind": "i32"}]),
                "update_vehicle_route(_arg0, oh_world::native_objects::vehicle::VehicleRouteUpdate::PlayerObject(_arg1 as u8 != 0))",
            ),
            (
                "ScriptCore.GameUtils",
                "GameUtils_ResetProfilerScopeAverages",
                json!([]),
                "{}",
            ),
            (
                "ScriptCore.GameUtils",
                "GameUtils_EnableSceneDraw",
                json!([{"name": "enabled", "kind": "i32"}]),
                "crate::windows::enable_scene_draw(_arg0 != 0);",
            ),
            (
                "ScriptCore.GameUtils",
                "GameUtils_InitSceneWindowImpl",
                json!([]),
                "crate::windows::init_scene_window();",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "void");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(class);
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(call), "{entry}");
            assert!(
                !generated.rust_source.contains("record_initialization_stub"),
                "{entry}"
            );
        }
    }

    #[test]
    fn binds_camera_shake_to_four_ordered_counted_curves() {
        let mut declaration = import(0x0600_0001, "Sims3Common.dll", "Camera_Shake", "void");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CameraController");
        declaration["arguments"] = json!([
            {"name":"lifespan", "kind":"f32"},
            {"name":"freqX", "kind":"ptr"},
            {"name":"freqY", "kind":"ptr"},
            {"name":"ampX", "kind":"ptr"},
            {"name":"ampY", "kind":"ptr"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "camera::shake::request(_arg0, [_arg1, _arg2, _arg3, _arg4].map(|p| unsafe { crate::native::float_array(p) }))"
        ));
        declaration["arguments"][4]["kind"] = json!("f32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn passes_camera_tuning_values_as_a_counted_float_array() {
        let mut declaration = import(0x0600_0001, "Sims3Common.dll", "Camera_LoadTuning", "void");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CameraController");
        declaration["arguments"] = json!([
            {"name": "type", "kind": "u32"},
            {"name": "vars", "kind": "ptr"},
            {"name": "b", "kind": "i8"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.rust_source.contains(
            "crate::saved_native_reader::camera::load_tuning(_arg0, unsafe { crate::native::float_array(_arg1) }, _arg2);"
        ));
    }

    #[test]
    fn binds_both_camera_vectors_for_the_live_camera() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Camera_SetPositionAndTarget",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.CameraController");
        declaration["arguments"] = json!([
            {"name": "position", "kind": "aggregate:12"},
            {"name": "target", "kind": "aggregate:12"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::camera::set_position_and_target"));
        for index in [0, 1] {
            assert!(generated
                .rust_source
                .contains(&format!("crate::native::vector3_argument(_arg{index}.0)")));
        }
    }

    #[test]
    fn binds_the_verified_lot_object_count_abi() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Query_CountObjectsOnLot",
            "u32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Queries");
        declaration["arguments"] = json!([
            {"name": "type", "kind": "ptr"},
            {"name": "lot", "kind": "u64"},
            {"name": "room", "kind": "i32"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::count_on_lot(_arg0, _arg1, _arg2)"));

        declaration["result"] = json!("ptr");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn binds_animation_stop_and_state_request_with_checked_scalar_abis() {
        for (class, name, result, args, target) in [
            (
                "Animation",
                "Animation_StopAllAnimation",
                "void",
                vec!["u64"],
                "component_queries::stop_all_animation(_arg0)",
            ),
            (
                "SACS",
                "SACS_RequestStateImpl",
                "i32",
                vec!["u32"; 7],
                "sacs::request_state(_arg0, _arg1, _arg2, _arg3, _arg4, _arg5, _arg6)",
            ),
            (
                "SACS",
                "SACS_AcquireDriverImpl",
                "u32",
                vec!["u64", "u64", "u32", "u32", "i32", "ptr"],
                "sacs::acquire::yielding(_arg0, oh_dbpf::Tgi { type_id: _arg3, group: _arg2, instance: _arg1 }, _arg4, _arg5)",
            ),
            (
                "SACS",
                "SACS_SetParamStringImpl",
                "void",
                vec!["u32", "u32", "wstr"],
                "sacs::set_text(_arg0, _arg1, unsafe { crate::native::read_string(_arg2, usize::MAX) }",
            ),
            (
                "SACS",
                "SACS_SetParamCompositeImpl",
                "void",
                vec!["u32", "wstr", "wstr", "u32"],
                "sacs::composite::set(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "SACS",
                "SACS_SetParamCompositeStringValImpl",
                "void",
                vec!["u32", "wstr", "wstr", "wstr"],
                "sacs::composite::set_string(_arg0, _arg1, _arg2, _arg3)",
            ),
            (
                "SACS",
                "SACS_GetDefaultPriorityImpl",
                "u32",
                vec!["u32"],
                "sacs::default_priority(_arg0)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", name, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(format!("ScriptCore.{class}"));
            declaration["arguments"] = args
                .into_iter()
                .enumerate()
                .map(|(i, kind)| json!({"name": format!("arg{i}"), "kind": kind}))
                .collect();
            let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
            assert!(generated.rust_source.contains(target));
            declaration["arguments"][0]["kind"] = json!("i8");
            assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
        }
    }

    #[test]
    fn binds_the_verified_sacs_enter_state_abi() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "SACS_EnterStateImpl",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.SACS");
        declaration["arguments"] = json!([
            {"name": "driver", "kind": "u32"},
            {"name": "actor", "kind": "u32"},
            {"name": "state", "kind": "u32"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::enter_sacs_state(_arg0, _arg1, _arg2);"));

        declaration["arguments"][1]["kind"] = json!("u64");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    fn variant_string_import(owner: &str, entry: &str, args: &[&str]) -> Value {
        let mut row = import(0x0600_0001, "Sims3Common.dll", entry, "ptr");
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!(format!("ScriptCore.{owner}"));
        row["result_marshal"] = json!("CustomMarshaler");
        row["result_type"] = json!("System.String");
        row["result_marshaler"] = json!("ScriptCore.StringFromVariantMarshaler");
        row["arguments"] = json!(args
            .iter()
            .map(|kind| json!({"name": "value", "kind": kind}))
            .collect::<Vec<_>>());
        row
    }

    #[test]
    fn original_strings_consume_the_wide_result_once_and_keep_a_mono_alias() {
        let samples: &[(&str, &str, &[&str])] = &[
            ("World", "World_GetLotName", &["u64"]),
            (
                "UIManager",
                "UIManager_GetStringPropertyImpl",
                &["u32", "u32"],
            ),
            (
                "LocalizedStringService",
                "LocalizedStringService_GetLocale",
                &[],
            ),
            ("CASUtils", "CASUtils_CompoundBlendGetNameImpl", &["u32"]),
            ("GameUtils", "GameUtils_GetGenericString", &["u32"]),
            (
                "DownloadContent",
                "DownloadContent_GetExportBinPackageNamesImpl",
                &[],
            ),
            ("Simulator", "Simulator_CreateScriptErrorFileImpl", &["ptr"]),
            ("EAText", "EAText_GetMoneyString", &["i64"]),
            (
                "UserToolUtils",
                "UserToolUtils_GetPresetStringImpl",
                &["u32", "u64", "u32"],
            ),
            (
                "LoadSaveManager",
                "LoadSaveManager_GetLoadSaveFileInfoID_Impl",
                &["u32"],
            ),
            ("SACS", "SACS_GetDebugStringImpl", &["u64"]),
        ];
        for &(owner, entry, args) in samples {
            let row = variant_string_import(owner, entry, args);
            let output = generate_stubs(&json!([row]).to_string()).unwrap();
            assert_eq!(output.aliases.len(), 1, "{entry}");
            let (original, alias) = output
                .rust_source
                .split_once(&format!("#[export_name = {:?}]", output.aliases[0].symbol))
                .unwrap();
            assert_eq!(original.matches("let wide = ").count(), 1, "{entry}");
            assert_eq!(
                original.matches("variant::take_wide(wide)").count(),
                1,
                "{entry}"
            );
            assert!(!alias.contains("variant::take_wide"), "{entry}");
            assert!(
                !output.rust_source.contains("record_initialization_stub"),
                "{entry}"
            );
        }
    }

    #[test]
    fn generic_string_conversion_needs_both_the_managed_shape_and_the_consumer() {
        let row = variant_string_import("GameUtils", "GameUtils_GetGenericString", &["u32"]);
        for (field, other) in [
            ("result_type", "System.UInt32[]"),
            ("result_type", "System.Object"),
            ("result_marshal", "SafeArray"),
            ("result_marshaler", "ScriptCore.StringFromAnsiPtrMarshaler"),
        ] {
            let mut changed = row.clone();
            changed[field] = json!(other);
            assert!(
                generate_stubs(&json!([changed]).to_string()).is_err(),
                "{field}"
            );
        }
        let mut old = row;
        old.as_object_mut().unwrap().remove("result_type");
        old.as_object_mut().unwrap().remove("result_marshaler");
        assert!(generate_stubs(&json!([old]).to_string()).is_err());
        for (owner, entry) in [
            ("GameUtils", "GameUtils_Unrecognized"),
            (
                "LocalizedStringService",
                "LocalizedStringService_GetLocalizedStringByString",
            ),
            (
                "LocalizedStringService",
                "LocalizedStringService_GetLocalizedStringByUInt64",
            ),
            (
                "LocalizedStringService",
                "LocalizedStringService_GetLocalizedStringByStringKey",
            ),
            (
                "LocalizedStringService",
                "LocalizedStringService_ChangeLocale",
            ),
            ("CASUtils", "CASUtils_InjectHairColorsImpl"),
            ("CASUtils", "CASUtils_DesignPresetReplaceHairColorsImpl"),
            ("UserToolUtils", "UserToolUtils_GetCollectionListImpl"),
            ("UserToolUtils", "UserToolUtils_GetFeaturedItemsListImpl"),
            ("DataFactory", "DataFactory_GetDataClassNameImpl"),
            ("Simulator", "Simulator_GetTaskImpl"),
            ("Simulator", "Simulator_GetSimulationObjectNameImpl"),
        ] {
            let import: Import =
                serde_json::from_value(variant_string_import(owner, entry, &[])).unwrap();
            assert!(!import.original_variant_string(true).unwrap(), "{entry}");
        }
    }

    #[test]
    fn duplicated_string_imports_share_one_automation_export_and_two_wide_aliases() {
        let mut connector = variant_string_import(
            "UTFConnectorUIManager",
            "UIManager_GetStringPropertyImpl",
            &["u32", "u32"],
        );
        connector["module"] = json!("UTFConnector.dll");
        let mut primary = connector.clone();
        primary["class"] = json!("ScriptCore.UIManager");
        primary["module"] = json!("Sims3Common.dll");
        primary["token"] = json!(0x0600_0002);
        let output = generate_stubs(&json!([connector, primary]).to_string()).unwrap();
        assert_eq!(output.aliases.len(), 2);
        assert_eq!(output.rust_source.matches("::string_property(").count(), 3);
        assert_eq!(
            output
                .rust_source
                .matches("variant::take_wide(wide)")
                .count(),
            1
        );
        assert_eq!(output.rust_source.matches("record_native_call(").count(), 1);
    }

    fn connector_import(class: &str, entry: &str, result: &str, args: &[&str]) -> Value {
        let mut row = import(0x0600_0001, "UTFConnector.dll", entry, result);
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!(format!("ScriptCore.UTFConnector{class}"));
        row["arguments"] = json!(args
            .iter()
            .map(|kind| { json!({"name": "value", "kind": kind}) })
            .collect::<Vec<_>>());
        row
    }

    #[test]
    fn connector_reuses_verified_ui_handlers_without_inheriting_common_logging() {
        let mut ui = connector_import(
            "UIManager",
            "UIManager_SetStringPropertyImpl",
            "void",
            &["u32", "u32", "wstr"],
        );
        ui["module"] = json!("UtfConnector");
        let mut primary = ui.clone();
        primary["token"] = json!(0x0600_0002);
        primary["module"] = json!("Sims3Common.dll");
        primary["class"] = json!("ScriptCore.UIManager");
        let pair = generate_stubs(&json!([ui.clone(), primary]).to_string()).unwrap();
        assert_eq!(pair.aliases.len(), 2);
        assert!(pair.rust_source.contains(
            "oh-scriptcore::ScriptCore.UTFConnectorUIManager::UIManager_SetStringPropertyImpl"
        ));
        assert_eq!(
            pair.rust_source
                .matches("crate::record_native_call(")
                .count(),
            1
        );
        assert_eq!(
            pair.rust_source
                .matches("crate::native::set_window_string(")
                .count(),
            3
        );
        assert_eq!(pair.rust_source.matches("pub unsafe extern").count(), 3);
        assert!(!pair.rust_source.contains("record_initialization_stub"));

        let mut wrong = ui.clone();
        wrong["arguments"][2]["kind"] = json!("cstr");
        assert!(generate_stubs(&json!([wrong]).to_string()).is_err());
        for (field, value) in [
            ("module", "Sims3Common"),
            ("class", "ScriptCore.UIManager"),
            ("class", "ScriptCore.UTFConnectorEATrace"),
            ("assembly", "Other"),
            ("entry_point", "UIManager_UnrecognizedImpl"),
        ] {
            let mut other = ui.clone();
            other[field] = json!(value);
            let stub = generate_stubs(&json!([other]).to_string()).unwrap();
            assert!(!stub
                .rust_source
                .contains("crate::native::set_window_string("));
            assert!(stub.rust_source.contains("record_initialization_stub"));
        }
    }

    #[test]
    fn connector_keeps_array_adapters_on_token_aliases_even_without_a_sibling() {
        let row = connector_import(
            "Simulator",
            "Simulator_GetAllSimulationObjectKeysImpl",
            "ptr",
            &[],
        );
        let generated = generate_stubs(&json!([row]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(&format!(
                "#[export_name = {:?}]",
                generated.aliases[0].symbol
            ))
            .unwrap();
        assert!(original.contains("record_initialization_stub"));
        assert!(!original.contains("crate::resources::simulation_keys()"));
        assert!(alias.contains("crate::resources::simulation_keys()"));
        assert!(!alias.contains("crate::record_native_call("));
    }

    #[test]
    fn connector_file_exports_use_common_module_and_their_own_trace_identity() {
        for (entry, kinds) in [
            ("Simulator_CreateDnPExportFileImpl", &["ptr"][..]),
            ("Simulator_CreateExportFileImpl", &["ptr", "wstr"][..]),
        ] {
            let mut row = connector_import("Simulator", entry, "ptr", kinds);
            let wrong = generate_stubs(&json!([row.clone()]).to_string()).unwrap();
            assert!(!wrong.rust_source.contains("crate::script_files::create("));
            row["module"] = json!("sImS3CoMmOn");
            let file = generate_stubs(&json!([row]).to_string()).unwrap();
            assert!(file.rust_source.contains("crate::script_files::create("));
            assert!(file.rust_source.contains(&format!(
                "crate::record_native_call(\"ScriptCore.UTFConnectorSimulator\", {entry:?},"
            )));
        }
    }

    #[test]
    fn connector_distinguishes_equal_width_cas_positions() {
        let mut row = connector_import(
            "UIManager",
            "UIManager_GetCASThumbnailImageImpl",
            "u32",
            &["aggregate:16", "i32", "u32", "u32", "i32", "i32"],
        );
        row["arguments"][4]["name"] = json!("liveUpdate");
        row["arguments"][5]["name"] = json!("size");
        let mut primary = row.clone();
        primary["class"] = json!("ScriptCore.UIManager");
        primary["module"] = json!("Sims3Common");
        primary["arguments"][4]["name"] = json!("size");
        primary["arguments"][5]["name"] = json!("liveUpdate");
        row["token"] = json!(0x0600_0002);
        let pair = generate_stubs(&json!([primary, row.clone()]).to_string()).unwrap();
        assert_eq!(pair.aliases.len(), 2);
        assert_eq!(
            pair.rust_source
                .matches("let (_arg4, _arg5) = (_arg5, _arg4);")
                .count(),
            1
        );
        assert!(pair.rust_source.contains("::cas_thumbnail("));
        row["arguments"][4]["name"] = json!("size");
        row["arguments"][5]["name"] = json!("liveUpdate");
        assert!(generate_stubs(&json!([row]).to_string()).is_err());
    }

    #[test]
    fn connector_sleep_reports_interruption_instead_of_a_permit() {
        let row = connector_import("Simulator", "Simulator_SleepImpl", "i8", &["u32"]);
        let mut primary = row.clone();
        primary["class"] = json!("ScriptCore.Simulator");
        primary["module"] = json!("Sims3Common.dll");
        primary["token"] = json!(0x0600_0002);
        let pair = generate_stubs(&json!([row, primary]).to_string()).unwrap();
        let (_, connector) = pair
            .rust_source
            .split_once(&format!("#[export_name = {:?}]", pair.aliases[0].symbol))
            .unwrap();
        let (connector, normal) = connector
            .split_once(&format!("#[export_name = {:?}]", pair.aliases[1].symbol))
            .unwrap();
        assert!(connector.contains("i8::from((crate::tasks::legacy_sleep(_arg0)) == 0)"));
        assert!(!connector.contains("record_native_call"));
        assert!(normal.contains("crate::tasks::legacy_sleep(_arg0)"));
        assert!(!normal.contains("== 0"));
    }

    #[test]
    fn binds_the_verified_simulator_sleep_import_only() {
        let mut real = import(0x0600_0001, "Sims3Common.dll", "Simulator_SleepImpl", "i8");
        real["assembly"] = json!("ScriptCore");
        real["class"] = json!("ScriptCore.Simulator");
        real["arguments"] = json!([{"name": "ticks", "kind": "u32"}]);
        let mut silent = real.clone();
        silent["token"] = json!(0x0600_0002);
        silent["module"] = json!("UTFConnector.dll");
        let generated = generate_stubs(&json!([real.clone(), silent]).to_string()).unwrap();
        assert_eq!(
            generated
                .rust_source
                .matches("crate::tasks::legacy_sleep(_arg0)")
                .count(),
            2
        );
        real["result"] = json!("i32");
        let error = generate_stubs(&json!([real]).to_string()).err().unwrap();
        assert!(error.to_string().contains("unsupported signature"));
    }

    #[test]
    fn object_color_tint_signatures_bind_the_visual_state() {
        for (name, floats, explicit) in [
            ("World_ObjectSetColorTint", 4, false),
            ("World_ObjectSetColorTintTransition", 7, true),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", name, "void");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.World");
            let mut args = vec![json!({"name":"owner","kind":"u64"})];
            args.extend((0..floats).map(|i| json!({"name":format!("p{i}"),"kind":"f32"})));
            declaration["arguments"] = json!(args);
            let source = generate_stubs(&json!([declaration.clone()]).to_string())
                .unwrap()
                .rust_source;
            assert!(source.contains("update_appearance(_arg0"));
            assert!(source.contains(&format!(
                "Command::ColorTint{{rgb:[_arg1,_arg2,_arg3],duration:_arg4,explicit:{explicit}}}"
            )));
            declaration["arguments"][floats]["kind"] = json!("u32");
            assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
        }
    }

    #[test]
    fn scratch_object_uses_the_owner_and_one_byte_flag() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "World_ScratchObjectImpl",
            "void",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"owner","kind":"u64"},
            {"name":"enabled","kind":"i8"}
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::saved_native_reader::scratch_object(_arg0,_arg1!=0);"));
        declaration["arguments"][1]["kind"] = json!("i32");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn game_utils_world_type_uses_the_saved_world_scope() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "GameUtils_GetWorldType",
            "i32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.GameUtils");
        declaration["arguments"] = json!([]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::world_name::current_type()"));
    }

    #[test]
    fn verifies_game_time_scale_and_speed_level_abis() {
        for (entry, result, argument, target) in [
            (
                "GameUtils_SetGameTimeScaleImpl",
                "void",
                Some("f32"),
                "set_scale(_arg0)",
            ),
            ("GameUtils_GetGameTimeScaleImpl", "f32", None, "scale()"),
            (
                "GameUtils_SetGameTimeSpeedLevel",
                "void",
                Some("i32"),
                "set_level(_arg0)",
            ),
            ("GameUtils_GetGameTimeSpeedLevel", "i32", None, "level()"),
            ("GameUtils_PauseImpl", "void", None, "set_paused(true)"),
            ("GameUtils_UnpauseImpl", "void", None, "set_paused(false)"),
            ("GameUtils_IsPausedImpl", "i8", None, "paused()"),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.GameUtils");
            declaration["arguments"] = json!(argument
                .map(|kind| json!({"name": "value", "kind": kind}))
                .into_iter()
                .collect::<Vec<_>>());
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated
                .rust_source
                .contains(&format!("crate::game_time::{target}")));
        }
    }

    #[test]
    fn online_status_checks_report_a_terminal_offline_state() {
        for name in [
            "OnlineFeaturesHost_IsSims3ServiceUnreachable",
            "OnlineFeaturesHost_IsStatusUpdateComplete",
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", name, "i8");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.OnlineFeatures");
            declaration["arguments"] = json!([]);
            let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
            let target = if name.ends_with("Complete") {
                "complete"
            } else {
                "unreachable"
            };
            assert!(generated
                .rust_source
                .contains(&format!("crate::online::{target}()")));

            declaration["module"] = json!("UTFConnector.dll");
            let silent = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(silent.rust_source.contains("\n    0\n}"));
        }
    }

    #[test]
    fn online_login_uses_the_verified_offline_abi() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "OnlineFeaturesHost_Login",
            "u32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.OnlineFeatures");
        declaration["arguments"] = json!([
            {"name": "username", "kind": "wstr"},
            {"name": "password", "kind": "wstr"},
            {"name": "errorMessage", "kind": "ptr"},
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::native::offline_login(_arg2)"));
        assert!(generated.rust_source.contains("[REDACTED]"));
        declaration["arguments"][2]["kind"] = json!("wstr");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn offline_passport_does_not_advertise_a_host_slot() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "SocialFeaturesHost_GetAvailableTravelSlot",
            "i32",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.SocialFeatures");
        declaration["arguments"] = json!([]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::social::passport::available()"));
    }

    #[test]
    fn binds_slot_availability_to_the_native_component() {
        for (entry_point, body, write) in [
            (
                "Slots_EnableSlotImpl",
                "enable_slot(_arg0, _arg1, _arg2)",
                true,
            ),
            (
                "Slots_IsSlotEnabledImpl",
                "slot_enabled(_arg0, _arg1)",
                false,
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry_point, "u8");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Slots");
            let mut args = vec![
                json!({"name": "guid", "kind": "u64"}),
                json!({"name": "slot", "kind": "u32"}),
            ];
            if write {
                args.push(json!({"name": "enabled", "kind": "i32"}));
            }
            declaration["arguments"] = json!(args);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated
                .rust_source
                .contains(&format!("crate::saved_native_reader::{body}")));
        }
    }

    #[test]
    fn binds_slot_queries_as_native_aggregates() {
        for (entry_point, size, body, arguments) in [
            (
                "Slots_GetPositionOfSlotImpl",
                12,
                "crate::slots::slot_position(_arg0, _arg1, _arg2, _arg3)",
                json!([
                    { "name": "guid", "kind": "u64" },
                    { "name": "slot", "kind": "u32" },
                    { "name": "level_query", "kind": "u32" },
                    { "name": "adjust", "kind": "u8" }
                ]),
            ),
            (
                "Slots_GetMatrixOfSlotImpl",
                64,
                "crate::slots::slot_matrix(_arg0, _arg1)",
                json!([{ "name": "guid", "kind": "u64" }, { "name": "slot", "kind": "u32" }]),
            ),
        ] {
            let mut declaration = import(
                0x0600_07fa,
                "Sims3Common.dll",
                entry_point,
                &format!("aggregate:{size}"),
            );
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Slots");
            declaration["arguments"] = arguments;
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(body));
            assert!(generated
                .rust_source
                .contains(&format!("-> NativeAggregate{size}")));
        }
    }

    #[test]
    fn floor_queries_pass_the_world_vector_and_trace_it() {
        for (entry, result, kinds, target) in [
            (
                "World_GetFloorSurfaceTypeImpl",
                "ptr",
                &["u64", "aggregate:12"][..],
                "rooms::surface::name(_arg0, crate::native::read_vector3(_arg1.0))",
            ),
            (
                "World_HasFloorFeaturesWorldPosImpl",
                "i8",
                &["aggregate:12", "i32", "u16"],
                "puddles::world_feature(crate::native::read_vector3(_arg0.0), _arg1, _arg2)",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.World");
            declaration["arguments"] = Value::Array(
                kinds
                    .iter()
                    .map(|kind| json!({"name":"v","kind":kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert!(generated.rust_source.contains(target), "{entry}");
            let vector = kinds.iter().position(|&k| k == "aggregate:12").unwrap();
            assert!(generated
                .rust_source
                .contains(&format!("vector3_argument(_arg{vector}.0)")));
            assert!(generated.aliases.is_empty());
        }
    }

    #[test]
    fn named_footprint_extents_bind_both_vectors_and_the_signed_level() {
        let name = "World_ObjectGetFootprintExtents";
        let mut declaration = import(0x0600_0001, "Sims3Common.dll", name, "i8");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.World");
        declaration["arguments"] = json!([
            {"name":"owner", "kind":"u64"},
            {"name":"name", "kind":"u32"},
            {"name":"min", "kind":"ptr"},
            {"name":"max", "kind":"ptr"},
            {"name":"level", "kind":"ptr"}
        ]);
        let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(generated.aliases.is_empty());
        assert!(generated
            .rust_source
            .contains("crate::native::write_footprint_extents(_arg0, _arg1, _arg2, _arg3, _arg4)"));
        assert!(!generated.rust_source.contains("record_initialization_stub"));
    }

    #[test]
    fn counted_world_outputs_are_bound_only_on_the_rewritten_signature() {
        for (name, result, kinds, target) in [
            (
                "World_ObjectGetFootprintNameHashes",
                "ptr",
                &["u64"][..],
                "footprints::contains::names(",
            ),
            (
                "World_ObjectFootprintContainsPoints",
                "i8",
                &["u64", "u32", "ptr", "ptr"],
                "footprints::contains::points(",
            ),
            (
                "World_TestObjectPlacementPE",
                "i8",
                &["u64", "u32", "ptr", "u32", "ptr", "ptr", "ptr"],
                "placement_pqi::diagnose(",
            ),
            (
                "World_TestObjectPlacementPQE",
                "i8",
                &["u64", "u32", "ptr", "ptr", "u32", "ptr", "ptr", "ptr"],
                "placement_pqi::diagnose(",
            ),
            (
                "World_TestObjectPlacementPQEI",
                "i8",
                &[
                    "u64", "u32", "ptr", "ptr", "ptr", "u32", "ptr", "ptr", "ptr",
                ],
                "placement_pqi::diagnose(",
            ),
        ] {
            let mut row = import(0x0600_0001, "Sims3Common.dll", name, result);
            row["assembly"] = json!("ScriptCore");
            row["class"] = json!("ScriptCore.World");
            row["arguments"] = Value::Array(
                kinds
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name":format!("a{i}"),"kind":kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([row]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1, "{name}");
            let (original, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(!original.contains(target));
            assert!(alias.contains(target));
        }
    }

    #[test]
    fn room_queries_bind_automation_arrays_and_counted_mono_aliases() {
        for (name, result, kinds, method) in [
            ("GetDoorRooms", "ptr", &["u64", "i32"][..], "door_rooms"),
            (
                "GetConnectedRooms",
                "ptr",
                &["u64", "i32", "i32"][..],
                "connected",
            ),
            (
                "SetFloorFeatures",
                "void",
                &["u64", "aggregate:12", "i32", "i8", "u16"],
                "features::set",
            ),
            (
                "HasFloorFeatures",
                "i8",
                &["u64", "aggregate:12", "i32", "u16"],
                "features::has",
            ),
            (
                "GetTilesWithFloorFeatures",
                "ptr",
                &["u64", "i32", "i32", "u16"],
                "features::tiles",
            ),
            (
                "GetTerrainSurfaceType",
                "i32",
                &["f32", "f32", "i32"],
                "terrain_surface::index",
            ),
            (
                "GetFloorFeatureMask",
                "u16",
                &["u64", "aggregate:12", "i32"],
                "features::mask",
            ),
            (
                "GetInsideRoomsAtLevel",
                "ptr",
                &["u64", "i32", "i32"],
                "inside",
            ),
            ("GetLotFrontDoor", "u64", &["u64", "u32"], "front_door"),
            (
                "GetInformationAboutRoom",
                "aggregate:24",
                &["u64", "i32", "i32"],
                "information",
            ),
        ] {
            let entry = format!("World_{name}Impl");
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", &entry, result);
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.World");
            declaration["arguments"] = Value::Array(
                kinds
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name": format!("a{i}"), "kind": kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            let module = if name == "GetDoorRooms" {
                "crate::saved_native_reader"
            } else {
                "crate::saved_native_reader::rooms"
            };
            let target = format!("{module}::{method}(");
            assert_eq!(
                generated.aliases.len(),
                usize::from(result == "ptr"),
                "{name}"
            );
            let body = if let Some(alias) = generated.aliases.first() {
                let (original, alias) = generated
                    .rust_source
                    .split_once(&format!("#[export_name = {:?}]", alias.symbol))
                    .unwrap();
                assert!(!original.contains(&target));
                let writer = if name == "GetTilesWithFloorFeatures" {
                    "tiles"
                } else {
                    "ids"
                };
                assert!(original.contains(&format!("{module}::{method}_to(")));
                assert!(original.contains(&format!("rooms::arrays::{writer})")));
                assert!(!original.contains("record_initialization_stub"));
                assert!(!alias.contains("rooms::arrays::"));
                alias
            } else {
                &generated.rust_source
            };
            assert!(body.contains(&target), "{name}");
            if method.starts_with("features::") && kinds[1] == "aggregate:12" {
                assert!(body.contains("crate::native::lot_location_argument(_arg1.0)"));
            }
        }
    }

    #[test]
    fn color_info_uses_a_counted_result_only_for_the_redirected_import() {
        let mut row = import(
            0x0600_0001,
            "Sims3Common.dll",
            "CASUtils_GetColorInfoBytesImpl",
            "ptr",
        );
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!("ScriptCore.CASUtils");
        row["arguments"] = json!([{ "name": "key", "kind": "aggregate:16" }]);
        let generated = generate_stubs(&json!([row]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(&format!(
                "#[export_name = {:?}]",
                generated.aliases[0].symbol
            ))
            .unwrap();
        assert!(!original.contains("crate::resources::color_info"));
        assert!(original.contains("crate::resources::raw_color_info(_arg0.0)"));
        assert!(!alias.contains("crate::resources::raw_color_info"));
        assert!(alias.contains("crate::resources::color_info(_arg0.0)"));
    }

    #[test]
    fn slot_names_use_a_managed_array_alias() {
        for entry_point in [
            "Slots_GetRoutingSlotNamesImpl",
            "Slots_GetContainmentSlotNamesImpl",
        ] {
            let mut declaration = import(0x0600_07fa, "Sims3Common.dll", entry_point, "ptr");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Slots");
            declaration["arguments"] = json!([{ "name": "guid", "kind": "u64" }]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1);
            let (original, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(original.contains("crate::slots::native_slot_names("));
            assert!(!original.contains("record_initialization_stub"));
            assert!(!original.contains("crate::slots::slot_names("));
            assert!(alias.contains("crate::slots::slot_names("));
            assert!(!alias.contains("crate::slots::native_slot_names("));
        }
    }

    #[test]
    fn hair_colors_read_the_full_string_and_return_distinct_array_representations() {
        let mut row = import(
            0x0600_0001,
            "Sims3Common.dll",
            "CASUtils_ExtractHairColorImpl",
            "ptr",
        );
        row["assembly"] = json!("ScriptCore");
        row["class"] = json!("ScriptCore.CASUtils");
        row["arguments"] = json!([{ "name": "designPreset", "kind": "wstr" }]);
        let generated = generate_stubs(&json!([row]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(&format!(
                "#[export_name = {:?}]",
                generated.aliases[0].symbol
            ))
            .unwrap();
        assert!(!original.contains("crate::hair_color::extract"));
        assert!(original.contains(
            "crate::hair_color::raw_extract(unsafe { crate::native::read_string(_arg0, usize::MAX) })"
        ));
        assert!(!alias.contains("crate::hair_color::raw_extract"));
        assert!(alias.contains(
            "crate::hair_color::extract(unsafe { crate::native::read_string(_arg0, usize::MAX) })"
        ));
    }

    #[test]
    fn lock_key_arrays_use_matching_readers_for_original_and_alias() {
        for (class, entry, kinds) in [
            ("ScriptCore.Route", "Route_SetLockKeys", &["u32", "ptr"][..]),
            (
                "ScriptCore.RouteManager",
                "RouteManager_FootprintSetLockKeys",
                &["u64", "u32", "ptr"][..],
            ),
        ] {
            let mut decl = import(0x0600_0001, "Sims3Common.dll", entry, "void");
            decl["assembly"] = json!("ScriptCore");
            decl["class"] = json!(class);
            decl["arguments"] = Value::Array(
                kinds
                    .iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name":format!("a{i}"),"kind":kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([decl]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1);
            let (bare, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(bare.contains("crate::native::safearray::read::<u64>"));
            assert!(bare.contains("crate::route_lock_bridge::set_keys"));
            assert!(!bare.contains("crate::native::object_ids"));
            assert!(alias.contains("crate::native::object_ids"));
            assert!(alias.contains("crate::route_lock_bridge::set_keys"));
        }
    }

    #[test]
    fn ignored_route_objects_require_an_array_alias_in_both_forms() {
        for entry in [
            "Route_GetObjectsToIgnoreForRoute",
            "Route_GetObjectsToIgnoreForRouteEndTurn",
        ] {
            let mut declaration = import(0x0600_0800, "Sims3Common.dll", entry, "ptr");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!("ScriptCore.Route");
            declaration["arguments"] = json!([{ "name": "handle", "kind": "u32" }]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1);
            let (direct, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(direct.contains(&format!(
                "saved_routes::native_ignored_objects(_arg0, {})",
                entry.ends_with("EndTurn")
            )));
            assert!(!direct.contains("saved_routes::ignored_objects("));
            assert!(alias.contains(&format!(
                "saved_routes::ignored_objects(_arg0, {})",
                entry.ends_with("EndTurn")
            )));
        }
    }

    #[test]
    fn route_vectors_preserve_both_windows_and_mono_contracts() {
        for (class, entry, result, args, native, managed) in [
            (
                "ScriptCore.RouteManager",
                "RouteManager_PlaceGroupSocialImpl",
                "i8",
                &["ptr", "ptr", "ptr", "ptr", "f32"][..],
                "footprints::group::native_arrays(",
                "footprints::group::arrays(",
            ),
            (
                "ScriptCore.Route",
                "Route_InsertCustomPathAtIndex",
                "i8",
                &["u32", "u32", "ptr", "i8", "i8", "u32"],
                "route_arrays::points(_arg2)",
                "native::float_array(_arg2)",
            ),
            (
                "ScriptCore.Route",
                "Route_BeginFollowingRouteAnimationSpecMult",
                "i8",
                &["u32", "aggregate:16", "ptr", "ptr", "i8", "u32"],
                "route_arrays::members(_arg2, _arg3)",
                "native::route_members(_arg2, _arg3)",
            ),
            (
                "ScriptCore.Route",
                "Route_UpdateRouteAnimationSpecMult",
                "void",
                &["u32", "u64", "aggregate:16", "ptr", "ptr"],
                "route_arrays::members(_arg3, _arg4)",
                "native::route_members(_arg3, _arg4)",
            ),
            (
                "ScriptCore.Route",
                "Route_FindObstaclesForSimAlongRoute",
                "ptr",
                &["u64", "u32"],
                "saved_native_reader::native_route_obstacles(",
                "saved_native_reader::find_route_obstacles(",
            ),
        ] {
            let mut decl = import(0x0600_0001, "Sims3Common.dll", entry, result);
            decl["assembly"] = json!("ScriptCore");
            decl["class"] = json!(class);
            decl["arguments"] = Value::Array(
                args.iter()
                    .enumerate()
                    .map(|(i, kind)| json!({"name":format!("a{i}"),"kind":kind}))
                    .collect(),
            );
            let generated = generate_stubs(&json!([decl]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1);
            let (original, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(original.contains(native), "{entry}");
            assert!(!original.contains(managed), "{entry}");
            assert!(alias.contains(managed), "{entry}");
            assert!(!alias.contains(native), "{entry}");
        }
    }

    #[test]
    fn slot_children_use_a_managed_array_alias_with_a_slot_name() {
        let entry = "Slots_GetChildrenImpl";
        let mut declaration = import(0x0600_0800, "Sims3Common.dll", entry, "ptr");
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.Slots");
        declaration["arguments"] = json!([
            { "name": "guid", "kind": "u64" },
            { "name": "name", "kind": "u32" }
        ]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(&format!(
                "#[export_name = {:?}]",
                generated.aliases[0].symbol
            ))
            .unwrap();
        let call = "crate::saved_native_reader::slot_links::children(_arg0, _arg1)";
        let direct = "crate::saved_native_reader::slot_links::native_children(_arg0, _arg1)";
        assert!(original.contains(direct));
        assert!(!original.contains("record_initialization_stub"));
        assert!(!original.contains(call));
        assert!(alias.contains(call));
        assert!(!alias.contains(direct));
        declaration["arguments"][1]["kind"] = json!("u64");
        assert!(generate_stubs(&json!([declaration]).to_string()).is_err());
    }

    #[test]
    fn recording_strings_wrap_only_original_results_in_native_variants() {
        for (class, entry, method) in [
            (
                "ScriptCore.VideoRecorder",
                "VideoRecorder_GetLastPath",
                "crate::recording::path(false)",
            ),
            (
                "ScriptCore.VideoRecorder",
                "VideoRecorder_GetLastSnapshotPath",
                "crate::recording::path(true)",
            ),
            (
                "ScriptCore.AutomationUtils",
                "Automation_GetNextScript",
                "crate::automation::next_script()",
            ),
        ] {
            let mut declaration = import(0x0600_0001, "Sims3Common.dll", entry, "ptr");
            declaration["assembly"] = json!("ScriptCore");
            declaration["class"] = json!(class);
            declaration["arguments"] = json!([]);
            let generated = generate_stubs(&json!([declaration]).to_string()).unwrap();
            assert_eq!(generated.aliases.len(), 1);
            let (original, alias) = generated
                .rust_source
                .split_once(&format!(
                    "#[export_name = {:?}]",
                    generated.aliases[0].symbol
                ))
                .unwrap();
            assert!(original.contains(&format!("crate::native::variant::take_wide({method})")));
            assert!(alias.contains(method));
            assert!(!alias.contains("crate::native::variant::take_wide"));
        }
    }

    #[test]
    fn video_settings_use_separate_arrays_for_the_original_and_managed_alias() {
        let mut declaration = import(
            0x0600_0001,
            "Sims3Common.dll",
            "VideoRecorder_GetSettings",
            "ptr",
        );
        declaration["assembly"] = json!("ScriptCore");
        declaration["class"] = json!("ScriptCore.VideoRecorder");
        declaration["arguments"] = json!([]);
        let generated = generate_stubs(&json!([declaration.clone()]).to_string()).unwrap();
        assert_eq!(generated.aliases.len(), 1);
        let (original, alias) = generated
            .rust_source
            .split_once(&format!(
                "#[export_name = {:?}]",
                generated.aliases[0].symbol
            ))
            .unwrap();
        assert!(original.contains("crate::recording::raw_settings()"));
        assert!(!original.contains("crate::recording::settings()"));
        assert!(alias.contains("crate::recording::settings()"));

        declaration["module"] = json!("UTFConnector.dll");
        let silent = generate_stubs(&json!([declaration]).to_string()).unwrap();
        assert!(silent.rust_source.contains("core::ptr::null_mut()"));
    }

    #[test]
    fn binds_the_xml_import_with_its_exact_resource_key_order() {
        let mut xml = import(
            0x0600_0001,
            "Sims3Common.dll",
            "Simulator_LoadXmlAsDocument",
            "ptr",
        );
        xml["assembly"] = json!("ScriptCore");
        xml["class"] = json!("ScriptCore.Simulator");
        xml["arguments"] = json!([
            {"name": "instanceId", "kind": "u64"},
            {"name": "groupId", "kind": "u32"},
            {"name": "typeId", "kind": "u32"}
        ]);
        let generated = generate_stubs(&json!([xml.clone()]).to_string()).unwrap();
        assert!(generated
            .rust_source
            .contains("crate::resources::load_xml(_arg0, _arg1, _arg2)"));
        xml["arguments"][0]["kind"] = json!("u32");
        assert!(generate_stubs(&json!([xml]).to_string()).is_err());
    }

    #[test]
    fn generates_typed_default_stubs_and_aliases_every_ambiguous_declaration() {
        let common = import(0x0600_0001, "Sims3Common", "Native", "aggregate:12");
        let silent = import(0x0600_0002, "UTFConnector.dll", "Native", "i32");
        let other = import(0x0600_0003, "Sims3Common.dll", "Other", "void");
        let forward = generate_stubs(&json!([common, silent, other]).to_string()).unwrap();
        let reverse = generate_stubs(&json!([other, silent, common]).to_string()).unwrap();
        assert_eq!(forward.rust_source, reverse.rust_source);
        assert_eq!(forward.aliases, reverse.aliases);
        assert_eq!(forward.import_count, 3);
        assert_eq!(forward.entry_point_count, 2);
        assert_eq!(forward.aliases.len(), 2);
        assert_ne!(forward.aliases[0].symbol, forward.aliases[1].symbol);
        assert_eq!(forward.aliases[0].token, 0x0600_0001);
        assert_eq!(forward.aliases[1].token, 0x0600_0002);
        assert!(forward.rust_source.contains("extern \"system\""));
        assert!(forward.rust_source.contains("#[export_name = \"Native\"]"));
        assert!(forward.rust_source.contains("#[export_name = \"Other\"]"));
        assert!(forward
            .rust_source
            .contains("struct NativeAggregate12([u8; 12])"));
        assert!(forward.rust_source.contains("NativeAggregate12([0; 12])"));
        assert!(forward.rust_source.contains("_arg0: f64"));
        assert!(forward.rust_source.contains("crate::wide_argument(_arg1)"));
        assert!(!forward.rust_source.contains("crate::ansi_argument(_arg2)"));
        assert!(forward.rust_source.contains("[REDACTED]"));
        assert!(forward.rust_source.contains("format!(\"{:p}\", _arg3)"));
        // Both original representatives and aliases may be entered directly.
        // The silent alias never calls the trace hook.
        assert_eq!(
            forward
                .rust_source
                .matches("crate::record_native_call")
                .count(),
            3
        );
        assert_eq!(forward.rust_source.matches(", || vec![").count(), 3);
    }

    #[test]
    fn rejects_bad_native_shapes_without_emitting_a_partial_library() {
        let mut malformed = import(0x0600_0001, "Sims3Common", "Bad", "void");
        malformed["arguments"][0]["kind"] = Value::Null;
        let mut missing = import(0x0600_0002, "Sims3Common", "Missing", "void");
        missing["error"] = json!("missing return layout");
        let broken = generate_stubs(&json!([malformed, missing]).to_string()).unwrap_err();
        let error = broken.to_string();
        assert!(error.contains("Bad") && error.contains("argument"));
        assert!(error.contains("Missing") && error.contains("missing return layout"));

        let injection = import(0x0600_0003, "Sims3Common", "Bad\nExport", "i32");
        assert!(generate_stubs(&json!([injection]).to_string()).is_err());
        let duplicate = import(0x0600_0004, "Sims3Common", "Repeated", "i32");
        assert!(generate_stubs(&json!([duplicate, duplicate]).to_string()).is_err());
        assert!(generate_stubs("[]").is_err());
    }
}
