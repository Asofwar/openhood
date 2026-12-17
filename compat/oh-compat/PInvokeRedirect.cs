using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Text;
using Mono.Cecil;
using Mono.Cecil.Cil;

namespace OpenHood.Compat
{
    /// <summary>Redirects selected native imports and adapts unsupported bare references.</summary>
    public static class PInvokeRedirect
    {
        private static readonly object sync = new object();
        private static Dictionary<string, Dictionary<int, ImportAdjustment>> pending;

        private sealed class ImportAdjustment
        {
            internal readonly string Alias;
            internal readonly int[] OpaquePositions;
            internal readonly string OriginalModule;
            internal readonly string OriginalEntryPoint;

            internal ImportAdjustment(string alias, int[] opaquePositions, string module, string entryPoint)
            {
                Alias = alias;
                OpaquePositions = opaquePositions;
                OriginalModule = module;
                OriginalEntryPoint = entryPoint;
            }
        }

        /// <summary>
        /// Accepts UTF-8 lines with assembly name, decimal MethodDef token, alias, and optional
        /// comma-separated parameter positions. Zero selects the result. An empty alias keeps the entry point.
        /// A generated row also includes the original import module and entry point.
        /// </summary>
        public static bool Configure(byte[] aliases)
        {
            var configuration = new Dictionary<string, Dictionary<int, ImportAdjustment>>(StringComparer.Ordinal);
            var symbols = new HashSet<string>(StringComparer.Ordinal);
            using (var reader = new StringReader(new UTF8Encoding(false, true).GetString(aliases)))
            {
                string line;
                int row = 0;
                while ((line = reader.ReadLine()) != null)
                {
                    row++;
                    var fields = line.Split('\t');
                    int token;
                    if ((fields.Length != 3 && fields.Length != 4 && fields.Length != 6)
                        || string.IsNullOrWhiteSpace(fields[0])
                        || (fields.Length == 6 && (fields[4].Length == 0 || fields[5].Length == 0))
                        || !int.TryParse(fields[1], NumberStyles.None, CultureInfo.InvariantCulture, out token)
                        || (token & unchecked((int)0xff000000)) != 0x06000000
                        || (token & 0x00ffffff) == 0)
                        throw new FormatException("Invalid P/Invoke adjustment on line " + row + ".");

                    string alias = fields[2];
                    int[] positions = fields.Length >= 4 && fields[3].Length != 0
                        ? ParseOpaquePositions(fields[3], row) : new int[0];
                    if (alias.Length == 0 ? positions.Length == 0 : !IsExportName(alias))
                        throw new FormatException("Invalid P/Invoke alias on line " + row + ".");

                    Dictionary<int, ImportAdjustment> assembly;
                    if (!configuration.TryGetValue(fields[0], out assembly))
                    {
                        assembly = new Dictionary<int, ImportAdjustment>();
                        configuration.Add(fields[0], assembly);
                    }
                    if (assembly.ContainsKey(token) || (alias.Length != 0 && !symbols.Add(alias)))
                        throw new FormatException("Duplicate P/Invoke adjustment on line " + row + ".");
                    assembly.Add(token, new ImportAdjustment(alias, positions,
                        fields.Length == 6 ? fields[4] : null, fields.Length == 6 ? fields[5] : null));
                }
            }
            lock (sync)
                pending = configuration;
            return true;
        }

        /// <summary>Applies the configured entry points and marshaling descriptors in a manifest module.</summary>
        public static byte[] Rewrite(byte[] image)
        {
            if (image == null)
                throw new ArgumentNullException("image");
            lock (sync)
            {
                if (pending == null)
                    throw new InvalidOperationException("Configure P/Invoke aliases before rewriting.");
                if (pending.Count == 0)
                    return image;
                return AssemblyRewriter.WithDependencies(resolver => RewriteLocked(image, resolver));
            }
        }

        /// <summary>Discards the configuration and reports whether all redirects were applied.</summary>
        public static bool Clear()
        {
            lock (sync)
            {
                bool complete = pending == null || pending.Count == 0;
                pending = null;
                return complete;
            }
        }

        private static byte[] RewriteLocked(byte[] image, MemoryAssemblyResolver resolver)
        {
            using (var input = new MemoryStream(image, false))
            using (var assembly = AssemblyDefinition.ReadAssembly(input, resolver.Reader()))
            {
                Dictionary<int, ImportAdjustment> aliases;
                if (!pending.TryGetValue(assembly.Name.Name, out aliases))
                    return image;

                var module = assembly.MainModule;
                if (assembly.Name.HasPublicKey || (module.Attributes & ModuleAttributes.StrongNameSigned) != 0)
                    throw new InvalidOperationException("Cannot redirect P/Invoke in a strong-named image.");

                AdjustSimulatorSleep(module, "ScriptCore.Simulator");
                AdjustSimulatorSleep(module, "ScriptCore.UTFConnectorSimulator");
                AdjustStringReturns(module, "ScriptCore.Simulator", 1, "Simulator_GetSimulationObjectNameImpl");
                AdjustYieldAnalysis(module);
                AdjustStringReturns(module, "ScriptCore.CommandSystem", 1,
                    "Command_GetCommandListImpl", "Command_GetCommandHelpImpl");
                AdjustArrayParameter(module, "ScriptCore.Simulator", "Simulator_CreateObjectImpl", 4, 3,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustGameUtilsStringReturns(module);
                AdjustProductGenericReturn(module);
                AdjustArrayParameter(module, "ScriptCore.UserToolUtils", "UserToolUtils_SetCollectionOrderImpl", 1, 0,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.UserToolUtils", "UserToolUtils_SetItemOrderInCollectionImpl", 3, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.UserToolUtils", "UserToolUtils_SetItemOrderInCollectionImpl", 3, 2,
                    "System.UInt32[]", VariantType.UI4, typeof(SlotNamesMarshaler), "slot-input");
                AdjustLocalizedStringReturns(module);
                AdjustArrayParameter(module, "ScriptCore.World", "World_SetGameObjTuningDataImpl", 2, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustStringReturns(module, "ScriptCore.AutomationUtils", 0, "Automation_GetNextScript");
                AdjustStringReturns(module, "ScriptCore.VideoRecorder", 0,
                    "VideoRecorder_GetLastPath", "VideoRecorder_GetLastSnapshotPath");
                AdjustArrayParameter(module, "ScriptCore.VideoRecorder", "VideoRecorder_SetSettings", 1, 0,
                    "System.UInt32[]", VariantType.None, typeof(SlotNamesMarshaler), "slot-input");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_CreateHostMySimInvite", 14, 10,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_CreateHostMySimInvite", 14, 11,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_CreateHostMySimInvite", 14, 12,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_CreateHostMySimInvite", 14, 13,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_AcceptSendMeYourSimInvite", 11, 7,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_AcceptSendMeYourSimInvite", 11, 8,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_AcceptSendMeYourSimInvite", 11, 9,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_AcceptSendMeYourSimInvite", 11, 10,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportContentImpl", 8, 3,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportContentImpl", 8, 4,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportContentImpl", 8, 5,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportContentImpl", 8, 6,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportLotImpl", 2, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_ExportHouseholdImpl", 2, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreLotContentsImpl", 5, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreLotContentsImpl", 5, 2,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreLotContentsImpl", 5, 3,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustStringReturns(module, "ScriptCore.DownloadContent", 1,
                    "DownloadContent_ExportLotContentsToExportBinImpl");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreHouseholdContentsImpl", 4, 1,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreHouseholdContentsImpl", 4, 2,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreHouseholdContentsImpl", 4, 3,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreInventoryImpl", 3, 0,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreInventoryImpl", 3, 1,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_StoreInventoryImpl", 3, 2,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveCustomSim", 7, 0,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveCustomSim", 7, 1,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveCustomSim", 7, 2,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveTravelSim", 5, 0,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveTravelSim", 5, 1,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.DownloadContent", "DownloadContent_SaveTravelSim", 5, 2,
                    "System.Byte[]", VariantType.UI1, typeof(StreamBufferMarshaler), "bytes");
                AdjustStringReturns(module, "ScriptCore.DownloadContent", 1,
                    "DownloadContent_GetPackageNameImpl");
                AdjustStringReturns(module, "ScriptCore.DownloadContent", 1,
                    "DownloadContent_GetImportsFolderImpl",
                    "DownloadContent_GetFirstFilename",
                    "DownloadContent_GetNextFilename");
                AdjustArrayParameter(module, "ScriptCore.OnlineFeatures", "OnlineFeaturesHost_ShareHolidayGreetingCard", 6, 5,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 1,
                    "SocialFeaturesHost_GetBlazeLoginToken",
                    "SocialFeaturesHost_GetLoginToken",
                    "SocialFeaturesHost_GetRegCode");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 1,
                    "SocialFeaturesHost_GetPassportInviteeName",
                    "SocialFeaturesHost_GetPassportMessageText",
                    "SocialFeaturesHost_GetPassportSimName");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 2,
                    "SocialFeaturesHost_GetGiftPostGiftHALId",
                    "SocialFeaturesHost_GetGiftPostGiftName",
                    "SocialFeaturesHost_GetGiftPostImageKey",
                    "SocialFeaturesHost_GetGiftPostObjectParams");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 3,
                    "SocialFeaturesHost_GetWallPostAuthor",
                    "SocialFeaturesHost_GetWallPostText",
                    "SocialFeaturesHost_GetSystemWallPostAuthor",
                    "SocialFeaturesHost_GetSystemWallPostText",
                    "SocialFeaturesHost_GetCommentAuthor",
                    "SocialFeaturesHost_GetCommentText");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 2,
                    "SocialFeaturesHost_GetRankMessageKey",
                    "SocialFeaturesHost_GetRankDescription",
                    "SocialFeaturesHost_GetEarnedBadgeName",
                    "SocialFeaturesHost_GetEarnedBadgeDescription",
                    "SocialFeaturesHost_GetEarnedBadgeStartDate",
                    "SocialFeaturesHost_GetEarnedBadgeEndDate",
                    "SocialFeaturesHost_GetEarnedBadgeCategories",
                    "SocialFeaturesHost_GetEarnedBadgeID",
                    "SocialFeaturesHost_GetBadgeName",
                    "SocialFeaturesHost_GetBadgeDescription",
                    "SocialFeaturesHost_GetBadgeStartDate",
                    "SocialFeaturesHost_GetBadgeEndDate",
                    "SocialFeaturesHost_GetBadgeCategories",
                    "SocialFeaturesHost_GetBadgeID",
                    "SocialFeaturesHost_GetBadgeStoreID");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 3,
                    "SocialFeaturesHost_FriendsGetCrossroadsDesc",
                    "SocialFeaturesHost_FriendsGetCrossroadsName",
                    "SocialFeaturesHost_FriendsGetPersona",
                    "SocialFeaturesHost_FriendsGetSearchResultCrossroadsName");
                AdjustStringReturns(module, "ScriptCore.SocialFeatures", 2,
                    "SocialFeaturesHost_GetEntitlementName",
                    "SocialFeaturesHost_GetProfileName",
                    "SocialFeaturesHost_GetProfilePersona",
                    "SocialFeaturesHost_GetProfileMyStatus",
                    "SocialFeaturesHost_GetProfileCrossroadsDesc",
                    "SocialFeaturesHost_GetLatestStatusUpdateText",
                    "SocialFeaturesHost_GetProfileBadgeName",
                    "SocialFeaturesHost_GetProfileBadgeDesc",
                    "SocialFeaturesHost_GetProfileBadgeStartDate",
                    "SocialFeaturesHost_GetProfileBadgeNameIndex",
                    "SocialFeaturesHost_GetProfileBadgeDescIndex",
                    "SocialFeaturesHost_GetProfileBadgeStartDateIndex");
                AdjustStringReturns(module, "ScriptCore.OnlineFeatures", 1,
                    "OnlineFeaturesHost_GetUserID",
                    "OnlineFeaturesHost_GetPersonaName",
                    "OnlineFeaturesHost_GetBlazeServerURL",
                    "OnlineFeaturesHost_GetCrossroadsServerURL",
                    "OnlineFeaturesHost_GetSims3ServiceUnreachableTitle",
                    "OnlineFeaturesHost_GetSims3ServiceUnreachableMsg",
                    "OnlineFeaturesHost_GetCookieValueByKey");
                AdjustStringReturns(module, "ScriptCore.DataFactory", 1, "DataFactory_GetDataClassNameImpl",
                    "DataFactory_GetDataClassAssemblyNameImpl", "DataFactory_GetXMLStringFromPrototypeResourceImpl");
                // The installed declaration supplies the managed UInt32 element type
                // but leaves the SafeArray subtype unspecified.
                AdjustArrayParameter(module, "ScriptCore.CASUtils", "CASUtils_InjectHairColorsImpl", 4, 3,
                    "System.UInt32[]", VariantType.None, typeof(SlotNamesMarshaler), "color-input");
                AdjustArrayParameter(module, "ScriptCore.CASUtils", "CASUtils_DesignPresetReplaceHairColorsImpl", 2, 1,
                    "System.UInt32[]", VariantType.None, typeof(SlotNamesMarshaler), "color-input");
                AdjustArrayParameter(module, "ScriptCore.CASUtils", "CASUtils_InjectTattooColors", 3, 1,
                    "System.UInt32[]", VariantType.None, typeof(SlotNamesMarshaler), "color-input");
                AdjustArrayParameter(module, "ScriptCore.CASUtils", "CASUtils_SimBuilderSetPartCompositorImpl", 7, 5,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                foreach (var entry in new[] {
                    "World_DesignModeSwap_SetNewCompositorImpl", "World_DesignModeSwap_SetNewPatternImpl",
                    "World_ObjectDesigner_GetPatternThumbnailImpl", "World_ObjectDesigner_CreateLargePatternThumbnailImpl",
                    "World_ObjectDesigner_SetThumbnailCompositorImpl"
                })
                    AdjustArrayParameter(module, "ScriptCore.World", entry, 3, 2,
                        "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectDesigner_SetThumbnailCompositorImpl", 3, 1,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                foreach (var entry in new[] {
                    "World_ObjectDesigner_SetNewCompositorImpl", "World_ObjectDesigner_SetNewPatternImpl"
                })
                    AdjustArrayParameter(module, "ScriptCore.World", entry, 2, 1,
                        "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectDesigner_SetHairSwatchCompositorImpl", 1, 0,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustFloatArrayParameter(module, "ScriptCore.CASUtils", "CASUtils_InjectTattooDimensions", 2, 1);
                AdjustArrayParameter(module, "ScriptCore.Animation", "Animation_StartRandomClipController", 7, 4,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustFloatArrayParameter(module, "ScriptCore.Animation", "Animation_StartRandomClipController", 7, 5);
                AdjustFloatArrayParameter(module, "ScriptCore.Animation", "Animation_StartRandomClipController", 7, 6);
                AdjustFloatArrayParameter(module, "ScriptCore.World", "World_ObjectSetVisualOverride", 3, 2);
                AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectDesigner_AddColorInfoPresetImpl", 2, 1,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectDesigner_SetDesignPresetCompositorImpl", 1, 0,
                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                for (int i = 1; i <= 2; ++i)
                    AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectDesigner_CreateDesignPresetThumbnailImpl", 3, i,
                        "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                AdjustFloatArrayParameter(module, "ScriptCore.VisualEffect", "Swarm_SetFloatParams", 3, 2);
                AdjustArrayParameter(module, "ScriptCore.VisualEffect", "Swarm_SetIntParams", 3, 2,
                    "System.Int32[]", VariantType.None, typeof(RouteRoomMarshaler));
                AdjustFloatArrayParameter(module, "ScriptCore.CameraController", "Camera_LoadTuning", 3, 1);
                for (int i = 1; i <= 4; ++i)
                    AdjustFloatArrayParameter(module, "ScriptCore.CameraController", "Camera_Shake", 5, i);
                AdjustFloatArrayParameter(module, "ScriptCore.Route", "Route_AddLotDestination", 5, 3);
                AdjustFloatArrayParameter(module, "ScriptCore.Route", "Route_AddPointDestination", 6, 3);
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_BeginFollowingRouteAnimationSpecMult", 6, 2,
                    "System.UInt32[]", VariantType.UI4, typeof(SlotNamesMarshaler), "slot-input");
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_BeginFollowingRouteAnimationSpecMult", 6, 3,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_UpdateRouteAnimationSpecMult", 5, 3,
                    "System.UInt32[]", VariantType.UI4, typeof(SlotNamesMarshaler), "slot-input");
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_UpdateRouteAnimationSpecMult", 5, 4,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustFloatArrayParameter(module, "ScriptCore.Route", "Route_AddRadialRangeDestination", 14, 3);
                AdjustFloatArrayParameter(module, "ScriptCore.Route", "Route_AddSlotArrayDestination", 9, 5);
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_AddSlotArrayDestination", 9, 7,
                    "System.UInt32[]", VariantType.UI4, typeof(SlotNamesMarshaler), "slot-input");
                AdjustFloatArrayParameter(module, "ScriptCore.Route", "Route_AddSlotArrayDestination", 9, 8);
                AdjustArrayParameter(module, "ScriptCore.Route", "Route_SetValidRooms", 4, 2,
                    "System.Int32[]", VariantType.I4, typeof(RouteRoomMarshaler));
                AdjustArrayParameter(module, "ScriptCore.RouteManager", "RouteManager_IsOkToIdleAtCurrentLocation", 4, 1,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_FindPlacesOnRoad", 8, 1,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_TestObjectPlacementPQI", 5, 2,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_TestObjectPlacementPQEI", 9, 2,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_ObjectFootprintContainsPoints", 4, 2,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_CapturePhoto", 3, 1,
                    "Sims3.SimIFace.ObjectGuid[]", VariantType.None, typeof(PhotoBridge));
                AdjustWeatherSettings(module);
                AdjustArrayParameter(module, "ScriptCore.World", "World_FindGoodLocation", 15, 9,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustArrayParameter(module, "ScriptCore.World", "World_FindGoodLocationAtCustomDepth", 17, 9,
                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                AdjustPlacementValidator(module);
                foreach (var entry in aliases)
                {
                    var method = module.LookupToken(entry.Key) as MethodDefinition;
                    var import = method != null && method.IsPInvokeImpl ? method.PInvokeInfo : null;
                    if (import == null || import.Module == null || !IsRedirectedModule(import.Module.Name)
                        || (entry.Value.OriginalModule != null
                            && (import.Module.Name != entry.Value.OriginalModule
                                || import.EntryPoint != entry.Value.OriginalEntryPoint)))
                        throw new InvalidOperationException("Invalid P/Invoke alias target in "
                            + assembly.Name.Name + " at token 0x" + entry.Key.ToString("x8", CultureInfo.InvariantCulture) + ".");
                    if (entry.Value.Alias.Length != 0)
                    {
                        AdjustVideoSettingsReturn(method, import);
                        AdjustUIImageResult(method, import);
                        AdjustUiLocalization(method, import);
                        AdjustColorArrayReturn(method, import);
                        AdjustFloatArrayReturn(method, import);
                        AdjustSlotArrayReturn(method, import);
                        AdjustProductArrayReturn(method, import);
                        if (method.DeclaringType.FullName == "ScriptCore.DownloadContent" && IsEngineImportModule(import.Module.Name))
                        {
                            if (import.EntryPoint == "DownloadContent_GetImportedSimResourceKeys")
                                AdjustContentOutputs(method, 2, 0);
                            else if (import.EntryPoint == "DownloadContent_ImportLotContentsImpl")
                                AdjustContentOutputs(method, 7, 4, 5, 6);
                            else if (import.EntryPoint == "DownloadContent_ImportHouseholdContentsImpl")
                                AdjustContentOutputs(method, 4, 1, 2, 3);
                            else if (import.EntryPoint == "DownloadContent_ImportInventoryImpl")
                                AdjustContentOutputs(method, 4, 1, 2, 3);
                            else if (import.EntryPoint == "DownloadContent_ImportSimDescriptionImpl")
                                AdjustContentOutputs(method, 4, 1, 2, 3);
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.TaskControl"
                            && IsEngineImportModule(import.Module.Name))
                            AdjustTaskControl(method, import.EntryPoint);
                        bool simulationKeys = IsBinding(method, "ScriptCore.Simulator")
                            && import.EntryPoint == "Simulator_GetAllSimulationObjectKeysImpl";
                        bool coverage = method.DeclaringType.FullName == "ScriptCore.World"
                            && IsEngineImportModule(import.Module.Name)
                            && import.EntryPoint == "World_GetObjectScreenCoverageData";
                        if (simulationKeys || coverage || (method.DeclaringType.FullName == "ScriptCore.DeviceConfig"
                            && import.EntryPoint == "DeviceConfig_GetResolutionList"
                            && IsEngineImportModule(import.Module.Name)))
                        {
                            var result = method.MethodReturnType;
                            var array = result.MarshalInfo as SafeArrayMarshalInfo;
                            if (method.ReturnType.FullName != "System.UInt64[]" || method.Parameters.Count != 0
                                || array == null || array.ElementType != VariantType.UI8)
                                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                            result.MarshalInfo = new CustomMarshalInfo
                            {
                                UnmanagedType = string.Empty,
                                ManagedType = method.Module.ImportReference(typeof(SlotNamesMarshaler)),
                                Cookie = simulationKeys ? "simulation-keys" :
                                    coverage ? "screen-coverage" : "resolution-list"
                            };
                            result.HasFieldMarshal = true;
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.CTProductModularObject"
                            && import.EntryPoint == "CTProductModularObject_GetResourceKeysImpl"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            if (method.Parameters.Count != 2 || method.ReturnType.FullName != "System.Boolean"
                                || method.Parameters[0].ParameterType.FullName != "System.UInt32"
                                || method.Parameters[1].ParameterType.FullName != "System.Byte[]&")
                                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                            AdoptArrayOutputs(method, new[] { method.Parameters[1] }, "AdoptKeyTable");
                        }
                        AdjustWorldArrayReturn(method, import);
                        AdjustWorldArrayOutputs(method, import);
                        if (method.DeclaringType.FullName == "ScriptCore.RouteManager"
                            && import.EntryPoint == "RouteManager_PlaceGroupSocialImpl" && IsEngineImportModule(import.Module.Name))
                        {
                            var args = method.Parameters;
                            if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean || args.Count != 5
                                || args[4].ParameterType.MetadataType != MetadataType.Single)
                                throw new InvalidOperationException("Unexpected signature for " + method.FullName + ".");
                            for (int i=0; i<2; ++i)
                                AdjustArrayParameter(module,"ScriptCore.RouteManager",import.EntryPoint,5,i,
                                    "System.UInt64[]",VariantType.UI8,typeof(SlotNamesMarshaler),"object-ids");
                            var outputs = new[] { args[2], args[3] };
                            foreach (var result in outputs)
                            {
                                var shape = result.MarshalInfo as SafeArrayMarshalInfo;
                                if (result.ParameterType.FullName != "System.Single[]&"
                                    || shape == null || shape.ElementType != VariantType.R4)
                                    throw new InvalidOperationException("Unexpected result for " + method.FullName + ".");
                            }
                            AdoptArrayOutputs(method, outputs, "AdoptRoadValues", args[4]);
                        }
                        AdjustStreamBuffer(method, import);
                        if (method.DeclaringType.FullName == "ScriptCore.CacheManager"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            if (import.EntryPoint == "CacheManager_ReadCachedData")
                            {
                                if (!method.IsStatic || method.Parameters.Count != 2
                                    || method.ReturnType.FullName != "System.Boolean"
                                    || method.Parameters[0].ParameterType.FullName != "System.String"
                                    || method.Parameters[1].ParameterType.FullName != "System.Byte[]&")
                                    throw new InvalidOperationException("Invalid cache output for " + method.FullName + ".");
                                var shape = method.Parameters[1].MarshalInfo as SafeArrayMarshalInfo;
                                if (shape == null || shape.ElementType != VariantType.None)
                                    throw new InvalidOperationException("Invalid cache array type.");
                                AdoptArrayOutputs(method, new[] { method.Parameters[1] }, "AdoptCachedBytes");
                            }
                            else if (import.EntryPoint == "CacheManager_WriteCachedData")
                                AdjustArrayParameter(module, "ScriptCore.CacheManager", import.EntryPoint, 3, 1,
                                    "System.Byte[]", VariantType.None, typeof(StreamBufferMarshaler), "bytes");
                        }
                        if (IsBinding(method, "ScriptCore.Simulator")
                            && import.EntryPoint == "Simulator_AppendToScriptErrorFileImpl")
                        {
                            if (!method.IsStatic || method.Parameters.Count != 2
                                || method.ReturnType.FullName != "System.Boolean"
                                || method.Parameters[0].ParameterType.FullName != "System.UInt32"
                                || method.Parameters[1].ParameterType.FullName != "System.Char[]"
                                || method.Parameters[1].HasMarshalInfo)
                                throw new InvalidOperationException("Unexpected script error buffer in " + method.FullName + ".");
                            var text = method.Parameters[1];
                            text.IsIn = true;
                            text.IsOut = false;
                            text.MarshalInfo = new CustomMarshalInfo
                            {
                                UnmanagedType = string.Empty,
                                ManagedType = module.ImportReference(typeof(StreamBufferMarshaler)),
                                Cookie = "chars"
                            };
                            text.HasFieldMarshal = true;
                        }
                        AdjustRoutePoints(method, import);
                        if (import.EntryPoint == "Route_SetLockKeys" || import.EntryPoint == "RouteManager_FootprintSetLockKeys")
                        {
                            bool route = import.EntryPoint == "Route_SetLockKeys";
                            string owner = route ? "ScriptCore.Route" : "ScriptCore.RouteManager";
                            if (assembly.Name.Name != "ScriptCore" || method.DeclaringType.FullName != owner
                                || !IsEngineImportModule(import.Module.Name) || !method.IsStatic
                                || method.ReturnType.FullName != "System.Void")
                                throw new InvalidOperationException("Unexpected route lock key import.");
                            int count = route ? 2 : 3;
                            AdjustArrayParameter(module, owner, import.EntryPoint, count, count - 1,
                                "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.Audio"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            string audio = import.EntryPoint;
                            if (audio == "Audio_StartSoundArrayImpl" || audio == "Audio_UpdateSoundArrayImpl")
                                AdjustArrayParameter(module, "ScriptCore.Audio", audio, 3, 2,
                                    "System.UInt64[]", VariantType.UI8, typeof(SlotNamesMarshaler), "object-ids");
                            else if (audio == "Audio_SoundFinishedCallbackImpl" || audio == "Audio_SetEventModifiersImpl")
                            {
                                bool finished = audio == "Audio_SoundFinishedCallbackImpl";
                                if (method.Parameters.Count != (finished ? 2 : 4))
                                    throw new InvalidOperationException("Unexpected audio registration arity.");
                                foreach (var p in method.Parameters.Skip(finished ? 1 : 0))
                                {
                                    if (p.ParameterType.FullName != "System.Delegate" || p.MarshalInfo == null
                                        || p.MarshalInfo.NativeType != NativeType.IntF)
                                        throw new InvalidOperationException("Unexpected audio registration signature.");
                                    p.MarshalInfo = OpaqueMarshalInfo(module);
                                    p.HasFieldMarshal = true;
                                }
                            }
                        }
                        if (import.EntryPoint == "Command_RegisterCommandImpl"
                            && method.DeclaringType.FullName == "ScriptCore.CommandSystem"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            var arg = method.Parameters.Count == 4 ? method.Parameters[2] : null;
                            if (arg == null || arg.ParameterType.FullName != "System.Delegate"
                                || arg.MarshalInfo == null || arg.MarshalInfo.NativeType != NativeType.IntF)
                                throw new InvalidOperationException("Unexpected command delegate ABI.");
                            arg.MarshalInfo = OpaqueMarshalInfo(module);
                            arg.HasFieldMarshal = true;
                        }
                        if (import.EntryPoint == "UserToolUtils_SetBuildBuyGenericCallbackImpl"
                            && method.DeclaringType.FullName == "ScriptCore.UserToolUtils"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            var arg = method.Parameters.Count == 1 ? method.Parameters[0] : null;
                            if (arg == null || arg.ParameterType.FullName != "System.Delegate"
                                || arg.MarshalInfo == null || arg.MarshalInfo.NativeType != NativeType.IntF)
                                throw new InvalidOperationException("Unexpected build/buy delegate ABI.");
                            arg.MarshalInfo = OpaqueMarshalInfo(module);
                            arg.HasFieldMarshal = true;
                        }
                        if ((import.EntryPoint == "OnlineFeaturesHost_RegisterPromptForCredentialsCallback"
                            || import.EntryPoint == "OnlineFeaturesHost_RegisterPromptForShareCredentialsCallback"
                            || import.EntryPoint == "OnlineFeaturesHost_RegisterMemoryUploadStatusChangedCallback"
                            || import.EntryPoint == "SocialFeaturesHost_RegisterSocialFeaturesCallback")
                            && IsEngineImportModule(import.Module.Name))
                        {
                            var arg = method.Parameters.Count == 1 ? method.Parameters[0] : null;
                            if (arg == null || arg.MarshalInfo == null || arg.MarshalInfo.NativeType != NativeType.IntF
                                || !arg.ParameterType.FullName.StartsWith(method.DeclaringType.FullName + "/CppCb", StringComparison.Ordinal))
                                throw new InvalidOperationException("Unexpected service callback signature.");
                            arg.MarshalInfo = OpaqueMarshalInfo(module);
                            arg.HasFieldMarshal = true;
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.PersistImports"
                            && IsEngineImportModule(import.Module.Name)
                            && (import.EntryPoint == "Serializer_LookupFieldOffsets"
                                || import.EntryPoint == "Serializer_ReadFastFields"
                                || import.EntryPoint == "Serializer_WriteFastFields"))
                        {
                            int index = import.EntryPoint == "Serializer_LookupFieldOffsets" ? 0 : 1;
                            var arg = method.Parameters.Count == (index == 0 ? 1 : 3) ? method.Parameters[index] : null;
                            if (arg == null || arg.ParameterType.FullName != "ScriptCore.PersistFastField[]"
                                || arg.MarshalInfo != null)
                                throw new InvalidOperationException("Unexpected fast field table.");
                            arg.MarshalInfo = OpaqueMarshalInfo(module);
                            arg.HasFieldMarshal = true;
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.PersistImports"
                            && import.EntryPoint == "Serializer_GetAssemblyHashCode"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            if (method.Parameters.Count != 1
                                || method.Parameters[0].ParameterType.FullName != "System.Reflection.Assembly"
                                || method.ReturnType.FullName != "System.Object")
                                throw new InvalidOperationException("Unexpected assembly hash signature.");
                            if (!entry.Value.OpaquePositions.Contains(1))
                            {
                                method.Parameters[0].MarshalInfo = OpaqueMarshalInfo(module);
                                method.Parameters[0].HasFieldMarshal = true;
                            }
                        }
                        if (method.DeclaringType.FullName == "ScriptCore.World"
                            && import.EntryPoint == "World_RegisterCallbackDelegateImpl"
                            && IsEngineImportModule(import.Module.Name))
                        {
                            var arg = method.Parameters.Count == 2 ? method.Parameters[1] : null;
                            if (arg == null || arg.ParameterType.FullName != "System.Delegate"
                                || arg.MarshalInfo == null || arg.MarshalInfo.NativeType != NativeType.IntF)
                                throw new InvalidOperationException("Unexpected world event delegate.");
                            arg.MarshalInfo = OpaqueMarshalInfo(module);
                            arg.HasFieldMarshal = true;
                        }
                        import.EntryPoint = entry.Value.Alias;
                    }
                    foreach (int position in entry.Value.OpaquePositions)
                        ApplyOpaqueMarshal(method, position);
                }

                using (var output = new MemoryStream())
                {
                    assembly.Write(output);
                    byte[] rewritten = output.ToArray();
                    pending.Remove(assembly.Name.Name);
                    return rewritten;
                }
            }
        }

        private static void AdjustFloatArrayReturn(MethodDefinition method, PInvokeInfo import)
        {
            bool preview = method.DeclaringType.FullName == "ScriptCore.ThumbnailManager"
                && import.EntryPoint == "ThumbnailManager_LookupBBPreviewBound";
            bool tattoo = method.DeclaringType.FullName == "ScriptCore.CASUtils"
                && import.EntryPoint == "CASUtils_ExtractTattooDimensions";
            if (method.Module.Assembly.Name.Name != "ScriptCore"
                || (!preview && !tattoo)
                || !IsEngineImportModule(import.Module.Name))
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            if (method.ReturnType.FullName != "System.Single[]"
                || method.Parameters.Count != (preview ? 1 : 2)
                || method.Parameters[0].ParameterType.FullName != (preview ? "System.UInt64" : "System.String")
                || (tattoo && method.Parameters[1].ParameterType.FullName != "System.Boolean")
                || array == null || array.ElementType != VariantType.R4)
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = method.Module.ImportReference(typeof(FloatArrayMarshaler)),
                Cookie = "result"
            };
            result.HasFieldMarshal = true;
        }

        private static void AdjustUIImageResult(MethodDefinition method, PInvokeInfo import)
        {
            if (!IsBinding(method, "ScriptCore.UIManager"))
                return;
            bool connector = method.DeclaringType.FullName == "ScriptCore.UTFConnectorUIManager";
            var args = method.Parameters;
            // Both trailing slots are i32 in the lowered ABI. The connector
            // places liveUpdate first. The generated native alias swaps them.
            if (connector && import.EntryPoint == "UIManager_GetCASThumbnailImageImpl")
            {
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.UInt32
                    || args.Count != 6 || args[0].ParameterType.FullName != "Sims3.SimIFace.ResourceKey"
                    || args[1].ParameterType.MetadataType != MetadataType.Int32
                    || args[2].ParameterType.MetadataType != MetadataType.UInt32
                    || args[3].ParameterType.MetadataType != MetadataType.UInt32
                    || args[4].ParameterType.MetadataType != MetadataType.Boolean || args[4].HasMarshalInfo
                    || args[5].ParameterType.FullName != "Sims3.SimIFace.ThumbnailSize")
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                return;
            }
            bool pixel = import.EntryPoint == "UIManager_PickPixelImpl";
            if (!pixel && import.EntryPoint != "UIManager_GetColorPickerSwatchesImpl")
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            var variant = result.MarshalInfo as CustomMarshalInfo;
            // Only the primary swatch declaration uses VT_UINT (23).
            bool validMarshal = !pixel && connector
                ? variant != null && variant.ManagedType != null
                    && variant.ManagedType.FullName == "ScriptCore.StringFromVariantMarshaler"
                : array != null && array.ElementType == (pixel ? VariantType.R4 : (VariantType)23);
            if (!method.IsStatic || !validMarshal
                || method.ReturnType.FullName != (pixel ? "System.Single[]" : "System.UInt32[]")
                || args.Count != (pixel ? 3 : 1)
                || args[0].ParameterType.FullName != (pixel ? "Sims3.SimIFace.ResourceKey" : "System.UInt64")
                || (pixel && (args[1].ParameterType.FullName != "System.Single"
                    || args[2].ParameterType.FullName != "System.Single")))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = method.Module.ImportReference(pixel ? typeof(FloatArrayMarshaler) : typeof(SlotNamesMarshaler)),
                Cookie = pixel ? "result" : string.Empty
            };
            result.HasFieldMarshal = true;
        }

        private static void AdjustColorArrayReturn(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            bool tattoo = import.EntryPoint == "CASUtils_ExtractTattooColors";
            bool words = tattoo || import.EntryPoint == "CASUtils_ExtractEnabledLayerIndices"
                || import.EntryPoint == "CASUtils_ExtractHairColorImpl"
                || import.EntryPoint == "CASUtils_ExtractEyebrowColorImpl";
            if (module.Assembly.Name.Name != "ScriptCore"
                || method.DeclaringType.FullName != "ScriptCore.CASUtils"
                || (!words && import.EntryPoint != "CASUtils_GetColorInfoBytesImpl")
                || !IsEngineImportModule(import.Module.Name))
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            if (method.ReturnType.FullName != (words ? "System.UInt32[]" : "System.Byte[]")
                || method.Parameters.Count != (tattoo ? 2 : 1)
                || (tattoo && method.Parameters[1].ParameterType.FullName != "System.UInt32")
                || method.Parameters[0].ParameterType.FullName != (words ? "System.String" : "Sims3.SimIFace.ResourceKey")
                || (words && (!method.Parameters[0].HasMarshalInfo
                    || method.Parameters[0].MarshalInfo.NativeType != NativeType.LPWStr))
                || array == null || array.ElementType != (words ? VariantType.UI4 : VariantType.UI1))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(SlotNamesMarshaler)),
                Cookie = words ? string.Empty : "color-bytes"
            };
            result.HasFieldMarshal = true;
        }

        private static void AdjustVideoSettingsReturn(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            if (module.Assembly.Name.Name != "ScriptCore"
                || method.DeclaringType.FullName != "ScriptCore.VideoRecorder"
                || import.EntryPoint != "VideoRecorder_GetSettings"
                || !IsEngineImportModule(import.Module.Name))
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            if (method.ReturnType.FullName != "System.Int32[]" || method.Parameters.Count != 0
                || array == null || array.ElementType != VariantType.I4)
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(VideoSettingsMarshaler)),
                Cookie = string.Empty
            };
            result.HasFieldMarshal = true;
        }

        // The public wrapper builds a local float[] and passes it by
        // reference. The import only reads it. Adapt the load as well as
        // the parameter so the existing counted input marshaler owns it.
        private static void AdjustRoutePoints(MethodDefinition method, PInvokeInfo import)
        {
            if (method.Module.Assembly.Name.Name != "ScriptCore"
                || method.DeclaringType.FullName != "ScriptCore.Route"
                || import.EntryPoint != "Route_InsertCustomPathAtIndex")
                return;
            var points = method.Parameters.Count == 6 ? method.Parameters[2] : null;
            var reference = points == null ? null : points.ParameterType as ByReferenceType;
            var array = points == null ? null : points.MarshalInfo as SafeArrayMarshalInfo;
            if (!method.IsStatic || reference == null || reference.ElementType.FullName != "System.Single[]"
                || array == null || array.ElementType != VariantType.R4)
                throw new InvalidOperationException("Unexpected custom route array signature.");

            var calls = method.DeclaringType.Methods.Where(m => m.HasBody)
                .SelectMany(m => m.Body.Instructions)
                .Where(i => i.OpCode == OpCodes.Call && i.Operand == method).ToArray();
            if (calls.Length == 0)
                throw new InvalidOperationException("Custom route array has no managed caller.");
            foreach (var call in calls)
            {
                var load = call;
                for (int i = 0; i < 4 && load != null; ++i)
                    load = load.Previous;
                var local = load == null ? null : load.Operand as VariableDefinition;
                if (local == null || local.VariableType.FullName != "System.Single[]"
                    || (load.OpCode != OpCodes.Ldloca_S && load.OpCode != OpCodes.Ldloca))
                    throw new InvalidOperationException("Unexpected custom route array call.");
                load.OpCode = load.OpCode == OpCodes.Ldloca_S ? OpCodes.Ldloc_S : OpCodes.Ldloc;
            }
            points.ParameterType = reference.ElementType;
            points.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = method.Module.ImportReference(typeof(FloatArrayMarshaler)),
                Cookie = string.Empty
            };
            points.HasFieldMarshal = true;
        }

        private static void AdjustStreamBuffer(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            if (module.Assembly.Name.Name != "ScriptCore" || method.DeclaringType.FullName != "ScriptCore.StreamHost"
                || !IsEngineImportModule(import.Module.Name))
                return;
            var name = import.EntryPoint;
            if (name == "StreamHost_ToArray")
            {
                var result = method.MethodReturnType;
                var type = result.MarshalInfo as SafeArrayMarshalInfo;
                if (method.Parameters.Count != 1 || method.Parameters[0].ParameterType.MetadataType != MetadataType.UInt32
                    || method.ReturnType.FullName != "System.Byte[]" || type == null || type.ElementType != VariantType.None)
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                result.MarshalInfo = new CustomMarshalInfo
                {
                    UnmanagedType = string.Empty,
                    ManagedType = module.ImportReference(typeof(SlotNamesMarshaler)),
                    Cookie = "stream-result"
                };
                result.HasFieldMarshal = true;
                return;
            }
            bool create = name == "StreamHost_CreateFromBuffer";
            bool wide = name == "StreamHost_ReadCharArrayUTF8" || name == "StreamHost_WriteCharArrayUTF8";
            if (!create && !wide && name != "StreamHost_ReadByteArray" && name != "StreamHost_WriteByteArray")
                return;
            if (method.Parameters.Count != (create ? 1 : 4)
                || (!create && (method.Parameters[0].ParameterType.MetadataType != MetadataType.UInt32
                    || method.Parameters[2].ParameterType.MetadataType != MetadataType.Int32
                    || method.Parameters[3].ParameterType.MetadataType != MetadataType.Int32)))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            var data = method.Parameters[create ? 0 : 1];
            var array = data.MarshalInfo as SafeArrayMarshalInfo;
            if (data.ParameterType.FullName != (wide ? "System.Char[]" : "System.Byte[]")
                || array == null || array.ElementType != VariantType.None)
                throw new InvalidOperationException("Unexpected array for " + method.FullName + ".");
            // Mono must marshal the original array even for a read. Native
            // writes are immediately visible in the pinned storage.
            data.IsIn = true;
            data.IsOut = false;
            data.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(StreamBufferMarshaler)),
                Cookie = wide ? "chars" : "bytes"
            };
            data.HasFieldMarshal = true;
        }

        private static void AdjustProductArrayReturn(MethodDefinition method, PInvokeInfo import)
        {
            if (method.Module.Assembly.Name.Name != "ScriptCore"
                || method.DeclaringType.FullName != "ScriptCore.UserToolUtils"
                || !IsEngineImportModule(import.Module.Name))
                return;
            const string u = "System.UInt32";
            const string wide = "System.UInt64";
            string[] expected;
            bool featured = false;
            switch (import.EntryPoint)
            {
                case "UserToolUtils_GetFeaturedMainMenuItemsListImpl":
                case "UserToolUtils_GetTNSFeatureItemImpl":
                case "UserToolUtils_GetTNSListFeatureItemsImpl":
                    featured = true;
                    expected = new string[0];
                    break;
                case "UserToolUtils_GetFeaturedItemsListImpl":
                    featured = true;
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetFeaturedItemsListFilteredImpl":
                    featured = true;
                    expected = new[] { u, u, wide, wide, wide, wide, u, u };
                    break;
                case "UserToolUtils_GetFeaturedCASItemsListFilteredImpl":
                    featured = true;
                    expected = new[] { u, u, u, u, "System.Boolean" };
                    break;
                case "UserToolUtils_GetWallPatternProductListByTypeImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetFloorPatternProductListByTypeImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetWallPatternPresetListByTypeImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetFloorPatternPresetListByTypeImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetProductListImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetProductSetImpl":
                    expected = new[] { u, u };
                    break;
                case "UserToolUtils_GetDeckProductListByTypeImpl":
                    expected = new[] { u, "System.Int32" };
                    break;
                case "UserToolUtils_GetRoofProductListImpl":
                    expected = new[] { "System.Boolean" };
                    break;
                case "UserToolUtils_GetTerrainProductListByCategoryImpl":
                    expected = new[] { u };
                    break;
                case "UserToolUtils_GetObjectProductPresetIdListImpl":
                case "UserToolUtils_GetMoodletEffectTextIdsImpl":
                case "UserToolUtils_GetMoodletEffectTextValuesImpl":
                    expected = new[] { u, wide, u };
                    break;
                case "UserToolUtils_GetCollectionPresetListImpl":
                    expected = new[] { wide };
                    break;
                case "UserToolUtils_GetObjectProductListFilteredImpl":
                    expected = new[] { u, u, wide, wide, wide, wide, u, u };
                    break;
                default:
                    return;
            }
            var result = method.MethodReturnType;
            var variant = result.MarshalInfo as CustomMarshalInfo;
            if (method.ReturnType.FullName != (featured ? "System.UInt64[]" : "System.UInt32[]")
                || !method.Parameters.Select(p => p.ParameterType.FullName).SequenceEqual(expected)
                || variant == null || variant.ManagedType == null
                || variant.ManagedType.FullName != "ScriptCore.StringFromVariantMarshaler")
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = method.Module.ImportReference(typeof(SlotNamesMarshaler)),
                Cookie = featured ? "featured-items" : string.Empty
            };
            result.HasFieldMarshal = true;
        }

        private static void AdjustSlotArrayReturn(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            bool children = import.EntryPoint == "Slots_GetChildrenImpl";
            bool route = method.DeclaringType.FullName == "ScriptCore.Route"
                && (import.EntryPoint == "Route_GetObjectsToIgnoreForRoute"
                    || import.EntryPoint == "Route_GetObjectsToIgnoreForRouteEndTurn");
            bool obstacles = method.DeclaringType.FullName == "ScriptCore.Route"
                && import.EntryPoint == "Route_FindObstaclesForSimAlongRoute";
            bool tile = method.DeclaringType.FullName == "ScriptCore.World" && import.EntryPoint == "World_GetObjectsImpl";
            bool pair = children || obstacles || tile;
            bool wide = pair || route;
            bool footprint = method.DeclaringType.FullName == "ScriptCore.World"
                && import.EntryPoint == "World_ObjectGetFootprintNameHashes";
            bool slots = method.DeclaringType.FullName == "ScriptCore.Slots"
                && (children || import.EntryPoint == "Slots_GetRoutingSlotNamesImpl"
                    || import.EntryPoint == "Slots_GetContainmentSlotNamesImpl");
            if (module.Assembly.Name.Name != "ScriptCore" || (!slots && !footprint && !route && !obstacles && !tile)
                || !IsEngineImportModule(import.Module.Name))
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            if (method.ReturnType.FullName != (wide ? "System.UInt64[]" : "System.UInt32[]")
                || method.Parameters.Count != (pair ? 2 : 1)
                || method.Parameters[0].ParameterType.FullName != (route ? "System.UInt32" : "System.UInt64")
                || (pair && method.Parameters[1].ParameterType.FullName != (tile ? "Sims3.SimIFace.LotLocation" : "System.UInt32"))
                || array == null || array.ElementType != (wide ? VariantType.UI8 : VariantType.UI4))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(SlotNamesMarshaler)),
                Cookie = tile ? "simulation-keys" : route ? "route-owners" : pair ? "slot-children" : footprint ? "footprint-names" : string.Empty
            };
            result.HasFieldMarshal = true;
        }

        // Mono cannot exchange these by-reference SAFEARRAYs directly.
        // Keep the managed reference in the original caller, pass a fresh
        // native output pointer and replace the array only on a write.
        private static void AdjustWorldArrayOutputs(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            if (module.Assembly.Name.Name != "ScriptCore" || method.DeclaringType.FullName != "ScriptCore.World"
                || !IsEngineImportModule(import.Module.Name))
                return;
            bool above = import.EntryPoint == "World_FindPointsOnRoofsAbove";
            if (above || import.EntryPoint == "World_FindPointsOnRoofs")
            {
                var parameters = method.Parameters;
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                    || parameters.Count != 3 || parameters[0].ParameterType.MetadataType != MetadataType.UInt64
                    || (!above && parameters[1].ParameterType.MetadataType != MetadataType.UInt32))
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                foreach (var parameter in parameters.Skip(above ? 1 : 2))
                {
                    var array = parameter.MarshalInfo as SafeArrayMarshalInfo;
                    if (parameter.ParameterType.FullName != "System.Single[]&"
                        || array == null || array.ElementType != VariantType.R4)
                        throw new InvalidOperationException("Unexpected roof positions in " + method.FullName + ".");
                }
                if (above)
                {
                    // The seed array is borrowed. Load its value only after
                    // saving the output reference, including when they alias.
                    var seeds = parameters[1];
                    seeds.ParameterType = ((ByReferenceType)seeds.ParameterType).ElementType;
                    seeds.MarshalInfo = new CustomMarshalInfo
                    {
                        UnmanagedType = string.Empty,
                        ManagedType = module.ImportReference(typeof(FloatArrayMarshaler)),
                        Cookie = string.Empty
                    };
                    seeds.HasFieldMarshal = true;
                }
                AdoptArrayOutputs(method, new[] { parameters[2] }, "AdoptRoadValues", readPreviousReference: above);
                return;
            }
            if (import.EntryPoint == "World_FindPlacesToDisembarkOnShoreline")
            {
                var parameters = method.Parameters;
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                    || parameters.Count != 5 || parameters[0].ParameterType.MetadataType != MetadataType.UInt64
                    || parameters[1].ParameterType.FullName != "Sims3.SimIFace.Vector3&"
                    || parameters[2].ParameterType.MetadataType != MetadataType.UInt32)
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                var arrays = parameters.Skip(3).ToArray();
                foreach (var result in arrays)
                {
                    var shape = result.MarshalInfo as SafeArrayMarshalInfo;
                    if (result.ParameterType.FullName != "System.Single[]&"
                        || shape == null || shape.ElementType != VariantType.R4)
                        throw new InvalidOperationException("Unexpected result for " + method.FullName + ".");
                }
                AdoptArrayOutputs(method, arrays, "AdoptRoadValues");
                return;
            }
            if (import.EntryPoint == "World_FindPlacesOnShoreline")
            {
                var parameters = method.Parameters;
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                    || parameters.Count != 6 || parameters[0].ParameterType.MetadataType != MetadataType.UInt64
                    || parameters[1].ParameterType.FullName != "Sims3.SimIFace.Vector3&"
                    || parameters[2].ParameterType.MetadataType != MetadataType.UInt32 || parameters[3].ParameterType.MetadataType != MetadataType.Boolean)
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                var arrays = parameters.Skip(4).ToArray();
                foreach (var result in arrays)
                {
                    var shape = result.MarshalInfo as SafeArrayMarshalInfo;
                    if (result.ParameterType.FullName != "System.Single[]&"
                        || shape == null || shape.ElementType != VariantType.R4)
                        throw new InvalidOperationException("Unexpected result for " + method.FullName + ".");
                }
                AdoptArrayOutputs(method, arrays, "AdoptRoadValues");
                return;
            }
            if (import.EntryPoint == "World_FindPlacesOnRoad")
            {
                var parameters = method.Parameters;
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                    || parameters.Count != 8 || parameters[0].ParameterType.MetadataType != MetadataType.UInt64
                    || parameters[1].ParameterType.FullName != "System.UInt64[]"
                    || parameters[2].ParameterType.FullName != "Sims3.SimIFace.Vector3&"
                    || parameters[3].ParameterType.MetadataType != MetadataType.UInt32
                    || parameters[4].ParameterType.MetadataType != MetadataType.UInt32
                    || parameters[5].ParameterType.MetadataType != MetadataType.Single)
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                var arrays = parameters.Skip(6).ToArray();
                foreach (var result in arrays)
                {
                    var shape = result.MarshalInfo as SafeArrayMarshalInfo;
                    if (result.ParameterType.FullName != "System.Single[]&"
                        || shape == null || shape.ElementType != VariantType.R4)
                        throw new InvalidOperationException("Unexpected result for " + method.FullName + ".");
                }
                AdoptArrayOutputs(method, arrays, "AdoptRoadValues");
                return;
            }
            bool ids = import.EntryPoint == "World_GetAllPondIds";
            if (ids || import.EntryPoint == "World_FindPondRepresentativePositions"
                || import.EntryPoint == "World_GetRainPuddlesOnLotImpl")
            {
                if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                    || method.Parameters.Count != 2 || method.Parameters[0].ParameterType.MetadataType != MetadataType.UInt64)
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                var result = method.Parameters[1];
                var shape = result.MarshalInfo as SafeArrayMarshalInfo;
                if (result.ParameterType.FullName != (ids ? "System.UInt32[]&" : "System.Single[]&")
                    || shape == null || shape.ElementType != (ids ? VariantType.UI4 : VariantType.R4))
                    throw new InvalidOperationException("Unexpected result for " + method.FullName + ".");
                AdoptArrayOutputs(method, new[] { result }, ids ? "AdoptPondIds" : "AdoptPositions");
                return;
            }
            int expected;
            switch (import.EntryPoint)
            {
                case "World_ObjectFootprintContainsPoints": expected = 4; break;
                case "World_TestObjectPlacementPE": expected = 7; break;
                case "World_TestObjectPlacementPQE": expected = 8; break;
                case "World_TestObjectPlacementPQEI": expected = 9; break;
                default: return;
            }
            var args = method.Parameters;
            bool indices = expected == 4;
            int length = indices ? 1 : 2;
            if (!method.IsStatic || method.ReturnType.MetadataType != MetadataType.Boolean
                || args.Count != expected || args[0].ParameterType.MetadataType != MetadataType.UInt64
                || args[1].ParameterType.MetadataType != MetadataType.UInt32
                || ((indices || expected == 9) && args[2].ParameterType.FullName != "System.UInt64[]")
                || (!indices && (args[expected - 4].ParameterType.MetadataType != MetadataType.UInt32
                    || args[expected - 3].ParameterType.FullName != "System.UInt32&")))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            var outputs = args.Skip(expected - length).ToArray();
            foreach (var output in outputs)
            {
                var array = output.MarshalInfo as SafeArrayMarshalInfo;
                if (array == null || array.ElementType != (indices ? VariantType.I4 : VariantType.UI8)
                    || output.ParameterType.FullName != (indices ? "System.Int32[]&" : "System.UInt64[]&"))
                    throw new InvalidOperationException("Unexpected array for " + method.FullName + ".");
            }

            AdoptArrayOutputs(method, outputs, indices ? "AdoptIndices" : "AdoptPlacementValues");
        }

        // These imports interleave ref arrays and ordinary arguments. Spill all
        // arguments once so each call preserves the caller's evaluation order,
        // branch targets, other managed references, and the native return value.
        private static void AdjustContentOutputs(MethodDefinition method, int count, params int[] indices)
        {
            if (!method.IsStatic || method.Parameters.Count != count || indices.Length == 0)
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            var module = method.Module;
            var signatures = method.Parameters.Select(p => p.ParameterType).ToArray();
            var conversions = new Dictionary<int, MethodReference>();
            foreach (var index in indices)
            {
                var type = signatures[index].FullName;
                string consumer;
                if (type == "System.Byte[]&")
                    consumer = "AdoptContentBytes";
                else if (type == "System.UInt64[]&")
                    consumer = "AdoptPlacementValues";
                else
                    throw new InvalidOperationException("Unexpected content array in " + method.FullName + ".");
                conversions.Add(index, module.ImportReference(typeof(SlotNamesMarshaler).GetMethod(consumer)));
            }
            foreach (var wrapper in method.DeclaringType.Methods.Where(m => m.HasBody))
            {
                var body = wrapper.Body;
                var il = body.GetILProcessor();
                var calls = body.Instructions.Where(i => i.OpCode == OpCodes.Call &&
                    ReferenceEquals(i.Operand, method)).ToArray();
                foreach (var call in calls)
                {
                    var locals = signatures.Select(s => new VariableDefinition(s)).ToArray();
                    foreach (var local in locals)
                        body.Variables.Add(local);
                    var blocks = new Dictionary<int, VariableDefinition>();
                    call.OpCode = OpCodes.Stloc;
                    call.Operand = locals[count - 1];
                    var tail = call;
                    Action<Instruction> append = instruction =>
                    {
                        il.InsertAfter(tail, instruction);
                        tail = instruction;
                    };
                    for (int i = count - 2; i >= 0; i--)
                        append(il.Create(OpCodes.Stloc, locals[i]));
                    for (int i = 0; i < count; i++)
                    {
                        if (!conversions.ContainsKey(i))
                        {
                            append(il.Create(OpCodes.Ldloc, locals[i]));
                            continue;
                        }
                        var buffer = new VariableDefinition(module.TypeSystem.IntPtr);
                        blocks.Add(i, buffer);
                        body.Variables.Add(buffer);
                        append(il.Create(OpCodes.Ldc_I4_0));
                        append(il.Create(OpCodes.Conv_I));
                        append(il.Create(OpCodes.Stloc, buffer));
                        append(il.Create(OpCodes.Ldloca, buffer));
                    }
                    append(il.Create(OpCodes.Call, method));
                    foreach (int index in indices)
                    {
                        append(il.Create(OpCodes.Ldloc, locals[index]));
                        append(il.Create(OpCodes.Ldloc, blocks[index]));
                        append(il.Create(OpCodes.Call, conversions[index]));
                    }
                    body.MaxStackSize = Math.Max(body.MaxStackSize, count + 3);
                }
            }
            foreach (int index in indices)
            {
                var output = method.Parameters[index];
                output.ParameterType = new ByReferenceType(module.TypeSystem.IntPtr);
                output.MarshalInfo = null;
                output.HasFieldMarshal = false;
            }
        }

        private static void AdoptArrayOutputs(MethodDefinition method, ParameterDefinition[] outputs, string consumer,
            ParameterDefinition trailing = null, bool readPreviousReference = false)
        {
            var module = method.Module;
            int length = outputs.Length;
            var adopt = module.ImportReference(typeof(SlotNamesMarshaler).GetMethod(consumer));
            foreach (var wrapper in method.DeclaringType.Methods.Where(m => m.HasBody))
            {
                var code = wrapper.Body;
                var calls = code.Instructions.Where(i => i.OpCode == OpCodes.Call
                    && ReferenceEquals(i.Operand, method)).ToArray();
                foreach (var call in calls)
                {
                    var targets = outputs.Select(o => new VariableDefinition(o.ParameterType)).ToArray();
                    var blocks = outputs.Select(o => new VariableDefinition(module.TypeSystem.IntPtr)).ToArray();
                    var il = code.GetILProcessor();
                    VariableDefinition lastArgument = null;
                    if (trailing != null)
                    {
                        lastArgument = new VariableDefinition(trailing.ParameterType);
                        code.Variables.Add(lastArgument);
                        il.InsertBefore(call, il.Create(OpCodes.Stloc, lastArgument));
                    }
                    // Pop reference arguments from right to left. Push pointers in declaration order.
                    for (int i = length - 1; i >= 0; --i)
                    {
                        code.Variables.Add(targets[i]);
                        code.Variables.Add(blocks[i]);
                        il.InsertBefore(call, il.Create(OpCodes.Stloc, targets[i]));
                    }
                    if (readPreviousReference)
                        il.InsertBefore(call, il.Create(OpCodes.Ldind_Ref));
                    foreach (var block in blocks)
                    {
                        il.InsertBefore(call, il.Create(OpCodes.Ldc_I4_0));
                        il.InsertBefore(call, il.Create(OpCodes.Conv_I));
                        il.InsertBefore(call, il.Create(OpCodes.Stloc, block));
                        il.InsertBefore(call, il.Create(OpCodes.Ldloca, block));
                    }
                    if (lastArgument != null)
                        il.InsertBefore(call, il.Create(OpCodes.Ldloc, lastArgument));
                    // Preserve the Boolean result under each adoption call.
                    var last = call;
                    for (int i = 0; i < length; ++i)
                    {
                        var address = il.Create(OpCodes.Ldloc, targets[i]);
                        var buffer = il.Create(OpCodes.Ldloc, blocks[i]);
                        var convert = il.Create(OpCodes.Call, adopt);
                        il.InsertAfter(last, address);
                        il.InsertAfter(address, buffer);
                        il.InsertAfter(buffer, convert);
                        last = convert;
                    }
                }
            }
            foreach (var output in outputs)
            {
                output.ParameterType = new ByReferenceType(module.TypeSystem.IntPtr);
                output.MarshalInfo = null;
                output.HasFieldMarshal = false;
            }
        }

        private static void AdjustWorldArrayReturn(MethodDefinition method, PInvokeInfo import)
        {
            var module = method.Module;
            if (module.Assembly.Name.Name != "ScriptCore"
                || method.DeclaringType.FullName != "ScriptCore.World"
                || !IsEngineImportModule(import.Module.Name))
                return;
            bool door = import.EntryPoint == "World_GetDoorRoomsImpl";
            bool connected = import.EntryPoint == "World_GetConnectedRoomsImpl";
            bool pools = import.EntryPoint == "World_GetPoolRoomsImpl";
            bool tiles = import.EntryPoint == "World_GetTilesWithFloorFeaturesImpl";
            bool tuning = import.EntryPoint == "World_GetGameObjTuningDataImpl";
            if (!door && !connected && !tiles && !pools && !tuning && import.EntryPoint != "World_GetInsideRoomsAtLevelImpl")
                return;
            var result = method.MethodReturnType;
            var array = result.MarshalInfo as SafeArrayMarshalInfo;
            var args = method.Parameters;
            bool matches = tuning
                ? method.ReturnType.FullName == "System.Byte[]" && args.Count == 1
                : tiles
                ? method.ReturnType.FullName == "System.UInt64[]" && args.Count == 4
                    && args[1].ParameterType.FullName == "Sims3.SimIFace.eRoomDefinition"
                    && args[2].ParameterType.FullName == "Sims3.SimIFace.FloorFeatureFlags"
                    && args[3].ParameterType.FullName == "System.UInt16"
                : pools ? method.ReturnType.FullName == "System.Int32[]" && args.Count == 1
                : method.ReturnType.FullName == "System.Int32[]" && args.Count == (door ? 2 : 3)
                    && (door || args[1].ParameterType.FullName == "System.Int32")
                    && args[door ? 1 : 2].ParameterType.FullName
                        == (connected ? "System.Int32" : "Sims3.SimIFace.eRoomDefinition");
            if (!matches || args[0].ParameterType.FullName != "System.UInt64"
                || array == null || array.ElementType != (tuning ? VariantType.UI1 : tiles ? VariantType.UI8 : VariantType.I4))
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
            result.MarshalInfo = new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(SlotNamesMarshaler)),
                Cookie = tuning ? "stream-result" : tiles ? "floor-tiles" : "room-ids"
            };
            result.HasFieldMarshal = true;
        }

        private static void AdjustYieldAnalysis(ModuleDefinition module)
        {
            string[] names = { "Task", "Method", "Call" };
            foreach (var method in BindingMethods(module, "ScriptCore.Simulator"))
            {
                if (method.PInvokeInfo.EntryPoint != "Simulator_EnableYieldAnalysis")
                    continue;
                if (method.Parameters.Count != names.Length)
                    throw new InvalidOperationException("Unexpected yield analysis signature.");
                for (int i = 0; i < names.Length; ++i)
                {
                    var arg = method.Parameters[i];
                    if (arg.ParameterType.FullName != "Sims3.SimIFace.YieldAnalysis" + names[i] + "Handler"
                        || arg.MarshalInfo == null || arg.MarshalInfo.NativeType != NativeType.IntF)
                        throw new InvalidOperationException("Unexpected yield analysis delegate.");
                    arg.MarshalInfo = OpaqueMarshalInfo(module);
                    arg.HasFieldMarshal = true;
                }
            }
        }

        // Pass a boxed context through the existing opaque marshaler. The GC owns the
        // frames and references throughout the call, including a write to an out struct.
        private static void AdjustTaskControl(MethodDefinition method, string entry)
        {
            bool get = entry == "TaskControl_GetTaskContext";
            bool checksum = entry == "TaskControl_GetMethodChecksum";
            if (!get && !checksum && entry != "TaskControl_SetTaskContext")
                return;
            var wrapper = method.DeclaringType.Methods.SingleOrDefault(candidate =>
                candidate.HasBody && candidate.IsStatic && candidate.Name == entry.Substring("TaskControl_".Length)
                && candidate.Body.Instructions.Any(i => i.OpCode == OpCodes.Call && i.Operand == method));
            var module = method.Module;
            int index = checksum ? 0 : (get ? 2 : 1);
            if (wrapper == null || method.Parameters.Count != (get ? 3 : 2)
                || wrapper.Parameters.Count != method.Parameters.Count || !method.IsStatic
                || method.ReturnType.MetadataType != MetadataType.Boolean)
                throw new InvalidOperationException("Unexpected task control adapter " + entry);
            var parameter = method.Parameters[index];
            var code = wrapper.Body.Instructions;
            var call = code.Single(i => i.OpCode == OpCodes.Call && i.Operand == method);
            if (checksum)
            {
                var handle = wrapper.Parameters[0].ParameterType;
                if (parameter.ParameterType.MetadataType != MetadataType.IntPtr
                    || handle.FullName != "System.RuntimeMethodHandle" || code.Count != 5
                    || code[1].OpCode != OpCodes.Call || ((MethodReference)code[1].Operand).Name != "get_Value")
                    throw new InvalidOperationException("Unexpected method handle adapter.");
                // An arbitrary native address is never dereferenced as a Mono method.
                code[0].OpCode = OpCodes.Ldarg_0;
                code[0].Operand = null;
                code[1].OpCode = OpCodes.Box;
                code[1].Operand = handle;
            }
            else
            {
                var reference = parameter.ParameterType as ByReferenceType;
                if (reference == null || reference.ElementType.FullName != "ScriptCore.TaskContext"
                    || wrapper.Parameters[index].ParameterType.FullName != reference.FullName)
                    throw new InvalidOperationException("Unexpected task context argument.");
                var context = reference.ElementType;
                var il = wrapper.Body.GetILProcessor();
                if (get)
                {
                    il.InsertBefore(call, il.Create(OpCodes.Initobj, context));
                    il.InsertBefore(call, il.Create(OpCodes.Ldarg_2));
                }
                il.InsertBefore(call, il.Create(OpCodes.Ldobj, context));
                il.InsertBefore(call, il.Create(OpCodes.Box, context));
                if (get)
                {
                    var box = new VariableDefinition(module.TypeSystem.Object);
                    wrapper.Body.Variables.Add(box);
                    il.InsertBefore(call, il.Create(OpCodes.Dup));
                    il.InsertBefore(call, il.Create(OpCodes.Stloc, box));
                    var next = call.Next;
                    il.InsertBefore(next, il.Create(OpCodes.Ldarg_2));
                    il.InsertBefore(next, il.Create(OpCodes.Ldloc, box));
                    il.InsertBefore(next, il.Create(OpCodes.Unbox_Any, context));
                    il.InsertBefore(next, il.Create(OpCodes.Stobj, context));
                }
            }
            parameter.ParameterType = module.TypeSystem.Object;
            parameter.IsIn = true;
            parameter.IsOut = false;
            parameter.MarshalInfo = OpaqueMarshalInfo(module);
            parameter.HasFieldMarshal = true;
        }

        // The original interpreter can interrupt a suspended call before its
        // caller continues. On Mono this boundary is the return from P/Invoke.
        private static void AdjustSimulatorSleep(ModuleDefinition module, string owner)
        {
            var simulator = module.Assembly.Name.Name == "ScriptCore" ? module.GetType(owner) : null;
            if (simulator == null)
                return;
            var import = simulator.Methods.SingleOrDefault(method => IsBinding(method, "ScriptCore.Simulator")
                && method.PInvokeInfo.EntryPoint == "Simulator_SleepImpl");
            if (import == null)
                return;
            var sleep = simulator.Methods.SingleOrDefault(method => method.HasBody && method.Name == "Sleep"
                && !method.IsStatic && method.ReturnType.MetadataType == MetadataType.Void
                && method.Parameters.Count == 1 && method.Parameters[0].ParameterType.MetadataType == MetadataType.UInt32);
            var code = sleep == null ? null : sleep.Body.Instructions;
            bool connector = owner == "ScriptCore.UTFConnectorSimulator";
            if (!import.IsStatic || import.ReturnType.MetadataType != MetadataType.Boolean
                || !import.MethodReturnType.HasMarshalInfo || import.MethodReturnType.MarshalInfo.NativeType != NativeType.I1
                || import.Parameters.Count != 1 || import.Parameters[0].ParameterType.MetadataType != MetadataType.UInt32
                || code == null || code.Count != (connector ? 6 : 4) || sleep.Body.HasExceptionHandlers
                || code[0].OpCode != OpCodes.Ldarg_1 || code[1].OpCode != OpCodes.Call || code[1].Operand != import)
                throw new InvalidOperationException("Unexpected " + owner + ".Sleep adapter.");

            var interrupt = module.ImportReference(typeof(ManagedTaskBridge).GetMethod("InterruptRemovedSleep"));
            if (connector)
            {
                // The original branch already skips reset on false. Deliver the
                // exact exception tracked by the worker, only on task removal.
                var ctor = code[3].Operand as MethodReference;
                if ((code[2].OpCode != OpCodes.Brfalse_S && code[2].OpCode != OpCodes.Brfalse)
                    || code[2].Operand != code[5] || code[3].OpCode != OpCodes.Newobj
                    || ctor == null || ctor.Name != ".ctor" || ctor.Parameters.Count != 0
                    || ctor.DeclaringType.FullName != "Sims3.SimIFace.ResetException"
                    || code[4].OpCode != OpCodes.Throw || code[5].OpCode != OpCodes.Ret)
                    throw new InvalidOperationException("Unexpected " + owner + ".Sleep reset branch.");
                code[3].OpCode = OpCodes.Ldtoken;
                code[3].Operand = ctor.DeclaringType;
                code[4].OpCode = OpCodes.Call;
                code[4].Operand = interrupt;
                return;
            }
            var facade = module.GetTypeReferences().SingleOrDefault(type => type.FullName == "Sims3.SimIFace.Simulator");
            if (facade == null || code[2].OpCode != OpCodes.Pop || code[3].OpCode != OpCodes.Ret)
                throw new InvalidOperationException("Unexpected " + owner + ".Sleep adapter.");
            var done = code[3];
            code[2].OpCode = OpCodes.Brtrue_S;
            code[2].Operand = done;
            var il = sleep.Body.GetILProcessor();
            il.InsertBefore(done, il.Create(OpCodes.Ldtoken, facade));
            il.InsertBefore(done, il.Create(OpCodes.Call, interrupt));
        }

        private static void AdjustGameUtilsStringReturns(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return;
            var gameUtils = module.GetType("ScriptCore.GameUtils");
            if (gameUtils == null)
                return;

            foreach (var method in gameUtils.Methods)
            {
                var import = method.IsPInvokeImpl ? method.PInvokeInfo : null;
                if (import == null || import.Module == null || !IsEngineImportModule(import.Module.Name))
                    continue;
                bool search = import.EntryPoint == "GameUtils_WorldFileSearchGetCurrentImpl";
                if (!search && import.EntryPoint != "GameUtils_GetCommandLineSwitch")
                    continue;
                var result = method.MethodReturnType;
                var variant = result.MarshalInfo as CustomMarshalInfo;
                var argument = method.Parameters.Count == 1 ? method.Parameters[0] : null;
                bool validArgument = argument != null && (search
                    ? argument.ParameterType.MetadataType == MetadataType.UInt32
                    : argument.ParameterType.MetadataType == MetadataType.String
                        && argument.MarshalInfo != null && argument.MarshalInfo.NativeType == NativeType.LPWStr);
                if (method.ReturnType.MetadataType != MetadataType.String || !validArgument
                    || variant == null || variant.ManagedType == null
                    || variant.ManagedType.FullName != "ScriptCore.StringFromVariantMarshaler")
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

                result.MarshalInfo = new MarshalInfo(NativeType.LPWStr);
                result.HasFieldMarshal = true;
            }
        }

        // The engine fills ProductGeneric's string result through its variant
        // marshaler. OpenHood returns a Mono-owned wide string instead.
        private static void AdjustProductGenericReturn(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return;
            var tools = module.GetType("ScriptCore.UserToolUtils");
            if (tools == null)
                return;

            foreach (var method in tools.Methods)
            {
                var import = method.IsPInvokeImpl ? method.PInvokeInfo : null;
                if (import == null || import.EntryPoint != "UserToolUtils_ProductGenericImpl"
                    || import.Module == null || !IsEngineImportModule(import.Module.Name))
                    continue;
                var result = method.MethodReturnType;
                var variant = result.MarshalInfo as CustomMarshalInfo;
                if (method.ReturnType.MetadataType != MetadataType.String
                    || variant == null || variant.ManagedType == null
                    || variant.ManagedType.FullName != "ScriptCore.StringFromVariantMarshaler")
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

                result.MarshalInfo = new MarshalInfo(NativeType.LPWStr);
                result.HasFieldMarshal = true;
            }
        }

        // UI has its own working VARIANT marshaler. Calling it on the aliases'
        // task-allocated UTF-16 buffers would read and free the wrong object.
        private static void AdjustUiLocalization(MethodDefinition method, PInvokeInfo import)
        {
            if (method.Module.Assembly.Name.Name != "UI"
                || method.DeclaringType.FullName != "Sims3.UI.LocalizedStringService"
                || IsEngineImportModule(import.Module.Name))
                return;
            bool number = import.EntryPoint == "LocalizedStringService_GetLocalizedStringByUInt64";
            bool change = import.EntryPoint == "LocalizedStringService_ChangeLocale";
            if (!number && !change && import.EntryPoint != "LocalizedStringService_GetLocalizedStringByString"
                && import.EntryPoint != "LocalizedStringService_GetLocalizedStringByStringKey")
                return;

            var argument = method.Parameters.Count == 1 ? method.Parameters[0] : null;
            var result = method.MethodReturnType;
            var variant = result.MarshalInfo as CustomMarshalInfo;
            if (!method.IsStatic || argument == null
                || argument.ParameterType.MetadataType != (number ? MetadataType.UInt64 : MetadataType.String)
                || (number ? argument.HasMarshalInfo : argument.MarshalInfo == null
                    || argument.MarshalInfo.NativeType != NativeType.LPWStr)
                || method.ReturnType.MetadataType != (change ? MetadataType.Void : MetadataType.String)
                || variant == null || variant.ManagedType == null
                || variant.ManagedType.FullName != "Sims3.UI.StringFromVariantMarshaler")
                throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

            result.MarshalInfo = change ? null : new MarshalInfo(NativeType.LPWStr);
            result.HasFieldMarshal = !change;
        }

        // ScriptCore's variant marshaler always yields null.
        private static void AdjustLocalizedStringReturns(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return;
            AdjustStringReturns(module, "ScriptCore.LocalizedStringService", 1,
                "LocalizedStringService_GetLocalizedStringByUInt64",
                "LocalizedStringService_GetLocalizedStringByString",
                "LocalizedStringService_GetLocale",
                "LocalizedStringService_GetLocalizedLogoSuffix",
                "LocalizedStringService_GetLocalizedLogoSuffixEP");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 1, "CASUtils_CompoundBlendGetNameImpl",
                "CASUtils_PartDataGetNameImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 3, "CASUtils_TextSearchLookupKeywordResultImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 2, "CASUtils_PartDataGetPresetImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 4, "CASUtils_InjectHairColorsImpl",
                "CASUtils_InjectEyebrowColorImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 2, "CASUtils_DesignPresetReplaceHairColorsImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 3, "CASUtils_InjectTattooColors",
                "CASUtils_InjectTattooOpacity", "CASUtils_InjectTattooDimensions");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 6, "CASUtils_DesignPresetMergeTattooTemplates");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 3, "CASUtils_DesignPresetExtractTattooTemplate");
            AdjustStringReturns(module, "ScriptCore.DownloadContent", 0, "DownloadContent_GetExportBinPackageNamesImpl");
            AdjustStringReturns(module, "ScriptCore.DownloadContent", 1, "DownloadContent_GetExportBinPackageInfoImpl");
            AdjustStringReturns(module, "ScriptCore.EAText", 4,
                "EAText_GetMoneyString",
                "EAText_GetNumberString",
                "EAText_GetTimeString");
            AdjustStringReturns(module, "ScriptCore.UIManager", 2,
                "UIManager_GetStringPropertyImpl", "UIManager_ComboBoxGetValueImpl");
            AdjustStringReturns(module, "ScriptCore.UIManager", 3, "UIManager_GridGetCellTextValueImpl");
            AdjustStringReturns(module, "ScriptCore.UIManager", 3, "UIManager_GetSaveGameMetadataImpl");
            AdjustStringReturns(module, "ScriptCore.UIManager", 6, "UIManager_GetWorldMetadataImpl");
            AdjustStringReturns(module, "ScriptCore.UIManager", 1, "UIManager_GetWorldNameMetadataImpl",
                "UIManager_GetCustomMusicInfoImpl");
            AdjustStringReturns(module, "ScriptCore.World", 0, "World_GetWorldFileName", "World_GetWorldNameKey");
            AdjustStringReturns(module, "ScriptCore.UserToolUtils", 3, "UserToolUtils_GetPresetStringImpl");
            AdjustStringReturns(module, "ScriptCore.UserToolUtils", 0, "UserToolUtils_GetCollectionListImpl");
            AdjustStringReturns(module, "ScriptCore.UserToolUtils", 9, "UserToolUtils_FeaturedItemGenericImpl");
            AdjustStringReturns(module, "ScriptCore.UserToolUtils", 1, "UserToolUtils_CheckDeleteObjectImpl");
            AdjustStringReturns(module, "ScriptCore.Simulator", 1, "Simulator_CreateScriptErrorFileImpl",
                "Simulator_CreateDnPExportFileImpl");
            AdjustStringReturns(module, "ScriptCore.Simulator", 2, "Simulator_CreateExportFileImpl");
            AdjustStringReturns(module, "ScriptCore.GameUtils", 2, "GameUtils_GetConfigStringValue");
            AdjustStringReturns(module, "ScriptCore.SACS", 2, "SACS_GetParamNameImpl",
                "SACS_GetParamStringImpl", "SACS_GetDebugStringImpl");
            AdjustStringReturns(module, "ScriptCore.SACS", 3, "SACS_GetActiveClipInfoImpl");
            AdjustStringReturns(module, "ScriptCore.GameUtils", 1, "GameUtils_GetGenericString",
                "GameUtils_GetNativePath", "GameUtils_GetModFilesName");
            AdjustStringReturns(module, "ScriptCore.LoadSaveManager", 1, "LoadSaveManager_GetLoadSaveFileInfoID_Impl",
                "LoadSaveManager_LoadChallengeData", "LoadSaveManager_LoadPassportData");
            AdjustStringReturns(module, "ScriptCore.GameUtils", 1, "GameUtils_CSVFileGetCurrentImpl",
                "GameUtils_CSVFileGetCurrent_ListImpl", "GameUtils_CSVFileGetLabelsImpl");
            AdjustStringReturns(module, "ScriptCore.World", 1,
                "World_GetLotName", "World_GetLotNameKey", "World_GetLotDescription",
                "World_GetLotDescriptionKey", "World_GetLotAddress", "World_GetLotAddressKey");
            AdjustStringReturns(module, "ScriptCore.World", 2, "World_GetFloorSurfaceTypeImpl");
            AdjustStringReturns(module, "ScriptCore.World", 1, "World_ObjectDesigner_GetDesignPresetImpl",
                "World_ObjectDesigner_GetObjectDesignPresetImpl");
            AdjustStringReturns(module, "ScriptCore.World", 2, "World_ObjectDesigner_GetBuildBuyDesignPresetImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 1, "CASUtils_FacialBlendGetNameImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 5, "CASUtils_SimBuilderGetBoneDeltaImpl");
            AdjustStringReturns(module, "ScriptCore.CASUtils", 2, "CASUtils_SimOutfitGetPartPresetImpl");
        }

        private static void AdjustStringReturns(ModuleDefinition module, string typeName, int maxParameters,
            params string[] entryPoints)
        {
            foreach (var method in BindingMethods(module, typeName))
            {
                if (Array.IndexOf(entryPoints, method.PInvokeInfo.EntryPoint) < 0)
                    continue;
                var result = method.MethodReturnType;
                var variant = result.MarshalInfo as CustomMarshalInfo;
                if (method.ReturnType.MetadataType != MetadataType.String || method.Parameters.Count > maxParameters
                    || variant == null || variant.ManagedType == null
                    || variant.ManagedType.FullName != (typeName == "ScriptCore.DataFactory"
                        ? "ScriptCore.StringFromAnsiPtrMarshaler" : "ScriptCore.StringFromVariantMarshaler"))
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

                result.MarshalInfo = new MarshalInfo(NativeType.LPWStr);
                result.HasFieldMarshal = true;
            }
        }

        // Mono passes a SafeArray float[] argument (element type R4, or unset for
        // Camera_LoadTuning) as a bare data pointer, so
        // the native side would not know how many values the script sent.
        private static void AdjustFloatArrayParameter(ModuleDefinition module, string typeName, string entryPoint,
            int parameterCount, int index)
        {
            AdjustArrayParameter(module, typeName, entryPoint, parameterCount, index,
                "System.Single[]", VariantType.R4, typeof(FloatArrayMarshaler));
        }

        private static void AdjustArrayParameter(ModuleDefinition module, string typeName, string entryPoint,
            int parameterCount, int index, string arrayType, VariantType elementType, Type marshaler,
            string cookie = "")
        {
            foreach (var method in BindingMethods(module, typeName))
            {
                if (method.PInvokeInfo.EntryPoint != entryPoint)
                    continue;
                var values = method.Parameters.Count == parameterCount ? method.Parameters[index] : null;
                var array = values == null ? null : values.MarshalInfo as SafeArrayMarshalInfo;
                if (values == null || values.ParameterType.FullName != arrayType || array == null
                    || (array.ElementType != elementType
                        && !(elementType == VariantType.R4 && array.ElementType == VariantType.None)))
                    throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");

                values.MarshalInfo = new CustomMarshalInfo
                {
                    UnmanagedType = string.Empty,
                    ManagedType = module.ImportReference(marshaler),
                    Cookie = cookie
                };
                values.HasFieldMarshal = true;
            }
        }

        // WeatherControl exchanges its settings as SafeArray float[] values.
        // OpenHood passes both directions as count-prefixed buffers.
        private static void AdjustWeatherSettings(ModuleDefinition module)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                return;
            var weather = module.GetType("ScriptCore.WeatherControl");
            if (weather == null)
                return;

            foreach (var method in weather.Methods)
            {
                var import = method.IsPInvokeImpl ? method.PInvokeInfo : null;
                if (import == null || import.Module == null || !IsEngineImportModule(import.Module.Name))
                    continue;
                var marshal = new CustomMarshalInfo
                {
                    UnmanagedType = string.Empty,
                    ManagedType = module.ImportReference(typeof(FloatArrayMarshaler)),
                    Cookie = import.EntryPoint == "WeatherControl_GetSettings" ? "result" : string.Empty
                };
                if (import.EntryPoint == "WeatherControl_SetSettings")
                {
                    var values = method.Parameters.Count == 1 ? method.Parameters[0] : null;
                    if (values == null || values.ParameterType.FullName != "System.Single[]")
                        throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                    values.MarshalInfo = marshal;
                    values.HasFieldMarshal = true;
                }
                else if (import.EntryPoint == "WeatherControl_GetSettings")
                {
                    if (method.ReturnType.FullName != "System.Single[]" || method.Parameters.Count != 0)
                        throw new InvalidOperationException("Unexpected ABI for " + method.FullName + ".");
                    method.MethodReturnType.MarshalInfo = marshal;
                    method.MethodReturnType.HasFieldMarshal = true;
                }
            }
        }

        private static void AdjustPlacementValidator(ModuleDefinition module)
        {
            var world = module.Assembly.Name.Name == "ScriptCore" ? module.GetType("ScriptCore.World") : null;
            if (world == null)
                return;
            foreach (var method in world.Methods)
            {
                var import = method.IsPInvokeImpl ? method.PInvokeInfo : null;
                if (import == null || (import.EntryPoint != "World_FindGoodLocation"
                    && import.EntryPoint != "World_FindGoodLocationAtCustomDepth")
                    || import.Module == null || !IsEngineImportModule(import.Module.Name))
                    continue;
                int count = import.EntryPoint == "World_FindGoodLocation" ? 15 : 17;
                var check = method.Parameters.Count == count ? method.Parameters[8] : null;
                if (check == null || check.ParameterType.FullName != "System.Delegate"
                    || check.MarshalInfo == null || check.MarshalInfo.NativeType != NativeType.IntF)
                    throw new InvalidOperationException("Unexpected placement validator ABI for " + method.FullName + ".");
                check.MarshalInfo = new CustomMarshalInfo
                {
                    UnmanagedType = string.Empty,
                    ManagedType = module.ImportReference(typeof(PlacementValidator)),
                    Cookie = string.Empty
                };
                check.HasFieldMarshal = true;
            }
        }

        private static int[] ParseOpaquePositions(string field, int row)
        {
            string[] values = field.Split(',');
            var seen = new HashSet<int>();
            var positions = new int[values.Length];
            for (int index = 0; index < values.Length; index++)
            {
                int position;
                if (!int.TryParse(values[index], NumberStyles.None, CultureInfo.InvariantCulture, out position)
                    || !seen.Add(position))
                    throw new FormatException("Invalid opaque reference position on line " + row + ".");
                positions[index] = position;
            }
            return positions;
        }

        private static void ApplyOpaqueMarshal(MethodDefinition method, int position)
        {
            if (position > method.Parameters.Count)
                throw new InvalidOperationException("Opaque reference position is out of range for " + method.FullName + ".");

            if (position == 0)
            {
                var result = method.MethodReturnType;
                RequireBareReference(method, position, method.ReturnType, result.HasMarshalInfo || result.HasFieldMarshal);
                result.MarshalInfo = OpaqueMarshalInfo(method.Module);
                result.HasFieldMarshal = true;
            }
            else
            {
                var parameter = method.Parameters[position - 1];
                RequireBareReference(method, position, parameter.ParameterType, parameter.HasMarshalInfo || parameter.HasFieldMarshal);
                parameter.MarshalInfo = OpaqueMarshalInfo(method.Module);
                parameter.HasFieldMarshal = true;
            }
        }

        private static void RequireBareReference(MethodDefinition method, int position, TypeReference type, bool alreadyMarshaled)
        {
            if (alreadyMarshaled || type.IsValueType || !IsOpaqueReference(type.FullName))
                throw new InvalidOperationException("Expected a bare opaque reference at position "
                    + position.ToString(CultureInfo.InvariantCulture) + " of " + method.FullName + ".");
        }

        private static bool IsOpaqueReference(string type)
        {
            switch (type)
            {
                case "System.Type":
                case "System.Array":
                case "System.Reflection.Assembly":
                case "System.Object":
                case "System.Xml.XmlDocument":
                case "Sims3.SimIFace.ITask":
                    return true;
                default:
                    return false;
            }
        }

        private static MarshalInfo OpaqueMarshalInfo(ModuleDefinition module)
        {
            return new CustomMarshalInfo
            {
                UnmanagedType = string.Empty,
                ManagedType = module.ImportReference(typeof(OpaqueReferenceMarshaler)),
                Cookie = string.Empty
            };
        }

        private static string ConnectorType(string owner)
        {
            if (owner == "ScriptCore.UIManager")
                return "ScriptCore.UTFConnectorUIManager";
            if (owner == "ScriptCore.Simulator")
                return "ScriptCore.UTFConnectorSimulator";
            return null;
        }

        // Match the declaring class and original module before changing the
        // entry point. A similarly named import on any other class is unrelated.
        private static bool IsBinding(MethodDefinition method, string owner)
        {
            var import = method.IsPInvokeImpl ? method.PInvokeInfo : null;
            if (import == null || import.Module == null || method.Module.Assembly.Name.Name != "ScriptCore")
                return false;
            bool common = IsEngineImportModule(import.Module.Name);
            if (method.DeclaringType.FullName == owner)
                return common;
            if (method.DeclaringType.FullName != ConnectorType(owner) || !IsRedirectedModule(import.Module.Name))
                return false;
            if (owner == "ScriptCore.UIManager")
                return !common && import.EntryPoint.StartsWith("UIManager_", StringComparison.Ordinal);
            bool file = import.EntryPoint == "Simulator_CreateDnPExportFileImpl"
                || import.EntryPoint == "Simulator_CreateExportFileImpl";
            return common == file && import.EntryPoint.StartsWith("Simulator_", StringComparison.Ordinal)
                && import.EntryPoint != "Simulator_DoCPPProfile";
        }

        private static IEnumerable<MethodDefinition> BindingMethods(ModuleDefinition module, string owner)
        {
            if (module.Assembly.Name.Name != "ScriptCore")
                yield break;
            for (string name = owner; name != null; name = ConnectorType(name))
            {
                var type = module.GetType(name);
                if (type == null)
                    continue;
                foreach (var method in type.Methods)
                    if (IsBinding(method, owner))
                        yield return method;
            }
        }

        private static bool IsEngineImportModule(string name)
        {
            return string.Equals(name, "Sims3Common", StringComparison.OrdinalIgnoreCase)
                || string.Equals(name, "Sims3Common.dll", StringComparison.OrdinalIgnoreCase);
        }

        private static bool IsRedirectedModule(string name)
        {
            return IsEngineImportModule(name)
                || string.Equals(name, "UTFConnector", StringComparison.OrdinalIgnoreCase)
                || string.Equals(name, "UTFConnector.dll", StringComparison.OrdinalIgnoreCase);
        }

        private static bool IsExportName(string name)
        {
            if (name.Length == 0 || !IsIdentifierStart(name[0]))
                return false;
            for (int i = 1; i < name.Length; i++)
            {
                char value = name[i];
                if (!IsIdentifierStart(value) && (value < '0' || value > '9'))
                    return false;
            }
            return true;
        }

        private static bool IsIdentifierStart(char value)
        {
            return value == '_' || (value >= 'A' && value <= 'Z') || (value >= 'a' && value <= 'z');
        }
    }
}
