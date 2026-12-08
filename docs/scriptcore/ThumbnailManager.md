# ScriptCore.ThumbnailManager

| Метод | Сигнатура |
| --- | --- |
| ThumbnailManager_SetCallbacks | void(ScriptCore.ThumbnailManager+PrepareThumbnailObjectCallback, ScriptCore.ThumbnailManager+StartPregenerationCallback) |
| ThumbnailManager_NotifyPreparationCompleted | void() |
| ThumbnailManager_GetPregenerationStatus | uint64() |
| ThumbnailManager_KeyExistsInDB | bool(Sims3.SimIFace.ResourceKey, uint64, int32, int32, Sims3.SimIFace.ThumbnailCamera, Sims3.SimIFace.ThumbnailTechnique) |
| ThumbnailManager_AddPose | uint64(Sims3.SimIFace.ResourceKey) |
| ThumbnailManager_AddDisplacement | uint64(float32, float32, float32) |
| ThumbnailManager_AddRotation | uint64(float32) |
| ThumbnailManager_AddNameSpace | uint64(uint32) |
| ThumbnailManager_AddOccultState | uint64(uint32) |
| ThumbnailManager_AddRig | uint64(Sims3.SimIFace.ResourceKey) |
| ThumbnailManager_AddModel | uint64(uint32) |
| ThumbnailManager_AddSimBuilder | uint64(uint32) |
| ThumbnailManager_AddBoneDeltaFromBuilder | uint64(uint32) |
| ThumbnailManager_SetSceneObject | uint64(uint64) |
| ThumbnailManager_InvalidateThumbnail | void(bool, Sims3.SimIFace.ResourceKey, uint64, int32, int32, Sims3.SimIFace.ThumbnailCamera, Sims3.SimIFace.ThumbnailTechnique) |
| ThumbnailManager_InvalidateHouseholdThumbnail | void(uint64, uint64, uint32) |
| ThumbnailManager_InvalidateHouseholdSimThumbnail | void(Sims3.SimIFace.ResourceKey, uint64, uint32, uint32) |
| ThumbnailManager_InvalidateLotThumbnails | void(uint64, uint64, uint32) |
| ThumbnailManager_InvalidateLotThumbnailsForGroup | void(uint64, uint64, uint32, uint32) |
| ThumbnailManager_GenerateLotThumbnails | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateLotThumbnailsForGroup | void(uint64, uint64, uint32, uint32, System.Delegate) |
| ThumbnailManager_UpdateDirtyLotThumbnails | void(System.Delegate) |
| ThumbnailManager_GenerateHouseholdThumbnail | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GeneratePromPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateThumbnailForSimsUsingObject | void(uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateHouseholdSimThumbnail | void(Sims3.SimIFace.ResourceKey, uint64, uint32, uint32, uint8, bool, uint32, System.Delegate) |
| ThumbnailManager_GeneratePhotoBoothPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateSelfPhotoPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_StitchPhotoboothPictures | void(Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, uint32, System.Delegate) |
| ThumbnailManager_GenerateTravelSimThumbnail | bool(Sims3.SimIFace.ResourceKey, uint64, uint32, uint8) |
| ThumbnailManager_GenerateSculpture | bool(Sims3.SimIFace.ResourceKey, System.Delegate) |
| ThumbnailManager_GenerateServoBotArenaPicture | bool(uint64, uint32, System.Delegate) |
| ThumbnailManager_CloneObject | uint64(uint64) |
| ThumbnailManager_SetLotView | void(Sims3.SimIFace.Vector3) |
| ThumbnailManager_SetHouseholdCamera | void(uint32) |
| ThumbnailManager_SaveSimFaceThumbnail | bool(Sims3.SimIFace.ResourceKey, uint32, uint32, string, string, string) |
| ThumbnailManager_SetCheatSaveSimFace | void(bool) |
| ThumbnailManager_IsCheatSaveSimFaceEnabled | bool() |
| ThumbnailManager_LookupBBPreviewBound | float32[](uint64) |

## Назначение

## Поведение

## Статус
