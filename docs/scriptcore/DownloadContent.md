# ScriptCore.DownloadContent

| Метод | Сигнатура |
| --- | --- |
| DownloadContent_ExportContentImpl | bool(Sims3.SimIFace.CustomContent.ExportContentType, uint64, string, uint8[], uint64[], uint8[], uint8[], int64) |
| DownloadContent_CreateHostMySimInvite | bool(int64, int32, uint32, int64, int64, int32, string, string, string, string, uint8[], uint64[], uint8[], uint8[]) |
| DownloadContent_AcceptSendMeYourSimInvite | bool(uint32, int32, uint32, int64, int64, int32, string, uint8[], uint64[], uint8[], uint8[]) |
| DownloadContent_SaveCustomSim | bool(uint8[], uint64[], uint8[], string, Sims3.SimIFace.ResourceKey, int32, uint32) |
| DownloadContent_DeleteCustomSim | bool(Sims3.SimIFace.ResourceKey) |
| DownloadContent_SaveTravelSim | bool(uint8[], uint64[], uint8[], Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey&amp;) |
| DownloadContent_SetSimSaveMode | void(uint16) |
| DownloadContent_SetExportMode | void(uint16) |
| DownloadContent_IsCustomContentImpl | bool(Sims3.SimIFace.ResourceKey) |
| DownloadContent_StoreInventoryImpl | uint64(uint8[], uint64[], uint8[]) |
| DownloadContent_ImportInventoryImpl | bool(uint64, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteInventoryImpl | bool(uint64) |
| DownloadContent_StoreHouseholdContentsImpl | bool(uint64, uint8[], uint64[], uint8[]) |
| DownloadContent_ImportHouseholdContentsImpl | bool(uint64, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteHouseholdContentsImpl | bool(uint64) |
| DownloadContent_GenerateGUIDImpl | uint64() |
| DownloadContent_StoreLotContentsImpl | uint64(uint64, uint8[], uint64[], uint8[], int64) |
| DownloadContent_ImportLotContentsImpl | bool(uint64, uint64, uint16&amp;, uint16&amp;, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteLotContentsImpl | bool(uint64) |
| DownloadContent_ExportLotContentsToExportBinImpl | string(uint64) |
| DownloadContent_ExportLotContentsToTravelBinImpl | void(uint64) |
| DownloadContent_ImportLotContentsFromExportBinImpl | uint64(string, uint64&amp;) |
| DownloadContent_ImportHouseholdContentsFromExportBinImpl | uint64(string) |
| DownloadContent_ImportHouseholdContentsFromTravelBinImpl | uint64() |
| DownloadContent_ImportSimDescriptionImpl | bool(Sims3.SimIFace.ResourceKey, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_GetImportedSimResourceKeys | int32(uint8[]&amp;, bool) |
| DownloadContent_ExportResourceImpl | bool(Sims3.SimIFace.ResourceKey, string, string) |
| DownloadContent_ExportLotImpl | bool(string, uint8[]) |
| DownloadContent_ExportHouseholdImpl | bool(string, uint8[]) |
| DownloadContent_SetPackageEnabledImpl | uint32(Sims3.SimIFace.PackageId, bool) |
| DownloadContent_GetPackageNameImpl | string(Sims3.SimIFace.PackageId) |
| DownloadContent_GetLocalKeyFromSourceKey | bool(Sims3.SimIFace.PackageId, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey&amp;) |
| DownloadContent_GetContentSourceImpl | uint32(Sims3.SimIFace.ResourceKey) |
| DownloadContent_SetSimSavedCallbackImpl | void(ScriptCore.DownloadContent+SimSavedCallback) |
| DownloadContent_IsCustomContentEnabled | bool() |
| DownloadContent_IsDevBuild | bool() |
| DownloadContent_InitImpl | void() |
| DownloadContent_ShutdownImpl | void() |
| DownloadContent_GetImportsFolderImpl | string() |
| DownloadContent_InstallContentImpl | uint32(string) |
| DownloadContent_UnInstallContentImpl | uint32(string) |
| DownloadContent_GetFirstPackageId | bool(Sims3.SimIFace.PackageId&amp;) |
| DownloadContent_GetNextPackageId | bool(Sims3.SimIFace.PackageId&amp;) |
| DownloadContent_GetFirstPackageEnableData | bool(Sims3.SimIFace.PackageId&amp;, bool&amp;) |
| DownloadContent_GetNextPackageEnableData | bool(Sims3.SimIFace.PackageId&amp;, bool&amp;) |
| DownloadContent_GetFirstFilename | string() |
| DownloadContent_GetNextFilename | string() |
| DownloadContent_GetBaseGameId | void(uint64&amp;, uint64&amp;) |
| DownloadContent_LoadNewlyDownloadedChallenges | void() |
| DownloadContent_DownloadChallenges | bool() |
| DownloadContent_GetNumChallengeManifestEntries | uint32() |
| DownloadContent_RefreshChallengeManifest | void() |
| DownloadContent_GetChallengeManifestEntry | bool(uint32, Sims3.SimIFace.CustomContent.UploadedChallengeManifestEntry) |
| DownloadContent_ManifestContainsChallengeGuid | bool(string) |
| DownloadContent_GetExportBinPackageNamesImpl | string() |
| DownloadContent_GetExportBinPackageInfoImpl | string(string) |
| DownloadContent_DeleteExportBinPackageImpl | bool(string) |
| DownloadContent_HideExportBinPackageImpl | bool(string) |
| DownloadContent_UnhideAllExportBinPackagesImpl | bool() |
| DownloadContent_IsAnyExportBinPackageHiddenImpl | bool() |
| DownloadContent_RefreshExportBin | void() |

## Назначение

## Поведение

## Статус

`InstallContentImpl` и `UnInstallContentImpl` возвращают 0 в офлайн-хосте. Оригинальный фасад возвращает тот же код при отсутствии адаптера, а UI отображает ошибку операции. Поведение сверено локально по `SimIFace.dll` и `UI.dll` версии Steam 1.67.2.
