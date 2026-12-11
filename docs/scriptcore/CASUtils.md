# ScriptCore.CASUtils

| Метод | Сигнатура |
| --- | --- |
| CASUtils_GetColorInfoBytesImpl | uint8[](Sims3.SimIFace.ResourceKey) |
| CASUtils_CreatePartSearchImpl | uint32() |
| CASUtils_PartSearchCompleteImpl | bool(uint32) |
| CASUtils_PartSearchMoveNextImpl | bool(uint32) |
| CASUtils_PartSearchGetCurrentImpl | Sims3.SimIFace.CAS.CASPart(uint32) |
| CASUtils_PartSearchFreeSearchImpl | void(uint32) |
| CASUtils_PartDataIsUserPresetImpl | bool(Sims3.SimIFace.ResourceKey, uint32) |
| CASUtils_PartDataAddDesignPresetImpl | uint32(Sims3.SimIFace.ResourceKey, string) |
| CASUtils_PartDataRemoveDesignPresetImpl | void(Sims3.SimIFace.ResourceKey, uint32) |
| CASUtils_PartDataGetNameImpl | string(Sims3.SimIFace.ResourceKey) |
| CASUtils_PartDataNumPresetsImpl | uint32(Sims3.SimIFace.ResourceKey) |
| CASUtils_PartDataGetPresetImpl | string(Sims3.SimIFace.ResourceKey, uint32) |
| CASUtils_PartDataGetPresetIdImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| CASUtils_CreateKeySearchImpl | uint32(uint32) |
| CASUtils_KeySearchCompleteImpl | bool(uint32) |
| CASUtils_KeySearchMoveNextImpl | bool(uint32) |
| CASUtils_KeySearchGetCurrentImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_KeySearchFreeSearchImpl | void(uint32) |
| CASUtils_SimsVisibleInCASImpl | void(bool) |
| CASUtils_CASCameraModeImpl | void(bool) |
| CASUtils_SetCameraPoseImpl | float32(uint32, uint32, float32, float32, uint32) |
| CASUtils_SetCameraOffsetImpl | void(float32, float32, float32) |
| CASUtils_SimBuilderCreateImpl | uint32() |
| CASUtils_SimBuilderFreeImpl | void(uint32) |
| CASUtils_SimBuilderSetAgeGenderSpeciesImpl | void(uint32, uint32) |
| CASUtils_SimBuilderSetSkinToneImpl | void(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderSetSkinToneIndexImpl | void(uint32, float32) |
| CASUtils_SimBuilderSetSecondaryNormalMapWeightImpl | void(uint32, uint32, float32) |
| CASUtils_SimBuilderClearPartsImpl | void(uint32, bool, System.Delegate) |
| CASUtils_SimBuilderAddPartImpl | bool(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderAddPartImpl | bool(uint32, Sims3.SimIFace.ResourceKey, int32) |
| CASUtils_SimBuilderRemovePartImpl | void(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderSetPartCompositorImpl | void(uint32, Sims3.SimIFace.ResourceKey, uint32, bool, uint32, uint8[], System.Delegate) |
| CASUtils_SimBuilderSetPartPresetImpl | void(uint32, Sims3.SimIFace.ResourceKey, string) |
| CASUtils_SimBuilderGetPatternKeyImpl | Sims3.SimIFace.ResourceKey(uint32, Sims3.SimIFace.ResourceKey, uint32, System.Delegate) |
| CASUtils_SimBuilderBuildModelImpl | void(uint32, int32, System.Delegate) |
| CASUtils_SimBuilderProcessModelImpl | void(uint32, System.Delegate) |
| CASUtils_SimBuilderCachePartImpl | bool(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderUncachePartImpl | void(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderResetAnimationImpl | bool(uint32) |
| CASUtils_SimBuilderGetModelHandleImpl | uint32(uint32) |
| CASUtils_SimBuilderGetTextureSizeImpl | uint32(uint32) |
| CASUtils_SimBuilderSetTextureSizeImpl | void(uint32, uint32) |
| CASUtils_SimBuilderSetMorphWeightAImpl | void(uint32, float32) |
| CASUtils_SimBuilderSetMorphWeightBImpl | void(uint32, float32) |
| CASUtils_SimBuilderSetMorphWeightCImpl | void(uint32, float32) |
| CASUtils_SimBuilderSetMorphWeightDImpl | void(uint32, float32) |
| CASUtils_SimBuilderGetMorphWeightAImpl | float32(uint32) |
| CASUtils_SimBuilderGetMorphWeightBImpl | float32(uint32) |
| CASUtils_SimBuilderGetMorphWeightCImpl | float32(uint32) |
| CASUtils_SimBuilderGetMorphWeightDImpl | float32(uint32) |
| CASUtils_SimBuilderSetNumCurlsImpl | void(uint32, float32) |
| CASUtils_SimBuilderSetFurMapImpl | void(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderSetCurlPixelRadiusImpl | void(uint32, float32) |
| CASUtils_SimBuilderGetNumCurlsImpl | float32(uint32) |
| CASUtils_SimBuilderGetFurMapImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimBuilderGetCurlPixelRadiusImpl | float32(uint32) |
| CASUtils_SimBuilderSaveOutfitImpl | Sims3.SimIFace.ResourceKey(uint32, string, bool, uint64) |
| CASUtils_SimBuilderSaveUserOutfitImpl | Sims3.SimIFace.ResourceKey(uint32, uint64) |
| CASUtils_SimBuilderShareOutfitImpl | bool(uint32, string, string, uint64) |
| CASUtils_SimBuilderSaveSkinTonePresetImpl | Sims3.SimIFace.ResourceKey(uint32, string) |
| CASUtils_GetSkinTonePresetImpl | Sims3.SimIFace.CAS.SkinTonePreset(Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderSaveCompoundBlendImpl | Sims3.SimIFace.ResourceKey(uint32, uint32, string) |
| CASUtils_SimBuilderSavePartPresetImpl | void(uint32, Sims3.SimIFace.ResourceKey, string, string) |
| CASUtils_SimBuilderCacheOutfitImpl | Sims3.SimIFace.ResourceKey(uint32, string, uint64, bool) |
| CASUtils_SimBuilderSetHighlightModeImpl | void(uint32, uint32) |
| CASUtils_SimBuilderSetHighlightIndexImpl | void(uint32, uint32) |
| CASUtils_SimBuilderSetSelectionIndexImpl | void(uint32, uint32) |
| CASUtils_SimBuilderGetBodyTypeAndRegionFromPickDataImpl | void(uint32, int32, int32&amp;, int32&amp;) |
| CASUtils_SimBuilderGetPickDataFromBodyTypeAndRegionImpl | uint32(uint32, int32, int32) |
| CASUtils_SimBuilderGetUseCompressionImpl | bool(uint32) |
| CASUtils_SimBuilderSetUseCompressionImpl | void(uint32, bool) |
| CASUtils_SimBuilderSetCacheAtlasesImpl | void(uint32, bool) |
| CASUtils_SimBuilderGetWaitForTexturesImpl | bool(uint32) |
| CASUtils_SimBuilderSetWaitForTexturesImpl | void(uint32, bool) |
| CASUtils_SimBuilderGetIsDirtyImpl | bool(uint32) |
| CASUtils_SimBuilderGetIsRigDirtyImpl | bool(uint32) |
| CASUtils_SimBuilderGetFacialBlendImpl | float32(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimBuilderSetFacialBlendImpl | bool(uint32, Sims3.SimIFace.ResourceKey, float32) |
| CASUtils_SimBuilderGetNumBonesImpl | uint32(uint32) |
| CASUtils_SimBuilderGetBoneDeltaImpl | string(uint32, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;, Sims3.SimIFace.Vector3&amp;) |
| CASUtils_SimBuilderAttachToSceneObjectImpl | void(uint32, uint64) |
| CASUtils_SimBuilderSetupCASRoomObjectImpl | void(uint32, uint64) |
| CASUtils_SimBuilderApplyBoneDeltasImpl | void(uint32) |
| CASUtils_SimBuilderClearFacialBlendsImpl | void(uint32) |
| CASUtils_SetModelInGameObjectImpl | void(uint32, uint64) |
| CASUtils_SetModelInGameObjectDelayedImpl | void(uint32, uint64, System.Delegate) |
| CASUtils_SetOutfitInGameObjectImpl | void(Sims3.SimIFace.ResourceKey, uint64, System.Delegate) |
| CASUtils_SetOutfitInGameObjectDelayedImpl | void(Sims3.SimIFace.ResourceKey, uint64, System.Delegate, System.Delegate) |
| CASUtils_CompleteDelayedModelSwapImpl | void(uint64) |
| CASUtils_AbortDelayedModelSwapImpl | void(uint64) |
| CASUtils_SetBodyShapeInGameObjectImpl | void(float32, float32, float32, float32, uint64, System.Delegate) |
| CASUtils_GetOutfitInGameObjectImpl | Sims3.SimIFace.ResourceKey(uint64) |
| CASUtils_AddObjectToBabyMakerSceneWindowImpl | void(uint32, uint64, System.Delegate) |
| CASUtils_RemoveObjectFromBabyMakerSceneWindowImpl | void(uint32, uint64, System.Delegate) |
| CASUtils_AddPieMenuTweakEvalNode | void(uint64) |
| CASUtils_SetPieMenuHeadScale | void(float32) |
| CASUtils_IsSceneLoadedImpl | bool(uint32) |
| CASUtils_FrameAllImpl | void(uint32, System.Delegate) |
| CASUtils_FrameBoundImpl | void(uint32, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, System.Delegate) |
| CASUtils_FrameHeadImpl | void(uint32, System.Delegate) |
| CASUtils_SetupSimHeadSceneImpl | void(uint32, float32, float32, System.Delegate) |
| CASUtils_InitSceneImpl | void(uint32, System.Delegate) |
| CASUtils_SetCameraOrientationImpl | void(uint32, float32, float32, float32, float32) |
| CASUtils_CASPartLoadImpl | Sims3.SimIFace.CAS.CASPart(Sims3.SimIFace.ResourceKey) |
| CASUtils_FacialBlendLoadImpl | uint32(Sims3.SimIFace.ResourceKey) |
| CASUtils_FacialBlendGetNameImpl | string(uint32) |
| CASUtils_FacialBlendGetBlendTypeImpl | uint32(uint32) |
| CASUtils_FacialBlendGetRegionFlagsImpl | uint32(uint32) |
| CASUtils_FacialBlendFreeImpl | void(uint32) |
| CASUtils_FacialBlendSupportsAgeGenderSpeciesImpl | bool(uint32, uint32) |
| CASUtils_CompoundBlendLoadImpl | uint32(Sims3.SimIFace.ResourceKey) |
| CASUtils_CompoundBlendGetRegionImpl | uint32(uint32) |
| CASUtils_CompoundBlendGetNumBlendsImpl | uint32(uint32) |
| CASUtils_CompoundBlendGetAgeGenderImpl | uint32(uint32) |
| CASUtils_BlendUnitLoadImpl | uint32(Sims3.SimIFace.ResourceKey) |
| CASUtils_BlendUnitGetLocalizationKeyImpl | uint64(uint32) |
| CASUtils_BlendUnitIsBidirectionalImpl | bool(uint32) |
| CASUtils_BlendUnitGetNumBlendKeysImpl | uint32(uint32) |
| CASUtils_BlendUnitGetBlendKeyAtIndexImpl | Sims3.SimIFace.ResourceKey(uint32, uint32) |
| CASUtils_BlendUnitGetRegionImpl | uint32(uint32) |
| CASUtils_BlendUnitGetCategoryImpl | uint32(uint32) |
| CASUtils_BlendUnitGetSortIndexImpl | int32(uint32) |
| CASUtils_BlendUnitFreeImpl | void(uint32) |
| CASUtils_CompoundBlendGetNameImpl | string(uint32) |
| CASUtils_CompoundBlendGetBlendInfoImpl | Sims3.SimIFace.CAS.CompoundBlend+BlendInfo(uint32, uint32) |
| CASUtils_CompoundBlendFreeImpl | void(uint32) |
| CASUtils_SimOutfitLoadImpl | uint32(Sims3.SimIFace.ResourceKey) |
| CASUtils_SimOutfitUncacheImpl | bool(Sims3.SimIFace.ResourceKey) |
| CASUtils_SimOutfitGetAgeGenderSpeciesImpl | uint32(uint32) |
| CASUtils_SimOutfitGetSkinToneKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimOutfitGetSkinToneIndexImpl | float32(uint32) |
| CASUtils_SimOutfitGetSecondaryNormalMapWeightImpl | float32(uint32, uint32) |
| CASUtils_SimOutfitGetRigKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimOutfitGetMorphWeightAImpl | float32(uint32) |
| CASUtils_SimOutfitGetMorphWeightBImpl | float32(uint32) |
| CASUtils_SimOutfitGetMorphWeightCImpl | float32(uint32) |
| CASUtils_SimOutfitGetMorphWeightDImpl | float32(uint32) |
| CASUtils_SimOutfitSetMorphWeightAImpl | void(uint32, float32) |
| CASUtils_SimOutfitSetMorphWeightBImpl | void(uint32, float32) |
| CASUtils_SimOutfitSetMorphWeightCImpl | void(uint32, float32) |
| CASUtils_SimOutfitSetMorphWeightDImpl | void(uint32, float32) |
| CASUtils_SimOutfitGetNumCurlsImpl | float32(uint32) |
| CASUtils_SimOutfitGetFurMapImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimOutfitGetCurlPixelRadiusImpl | float32(uint32) |
| CASUtils_SimOutfitSetNumCurlsImpl | void(uint32, float32) |
| CASUtils_SimOutfitSetFurMapImpl | void(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimOutfitSetCurlPixelRadiusImpl | void(uint32, float32) |
| CASUtils_SimOutfitGetNumBlendsImpl | uint32(uint32) |
| CASUtils_SimOutfitGetBlendInfoImpl | Sims3.SimIFace.CAS.SimOutfit+BlendInfo(uint32, uint32) |
| CASUtils_SimOutfitGetNumPartsImpl | uint32(uint32) |
| CASUtils_SimOutfitGetPartImpl | Sims3.SimIFace.CAS.CASPart(uint32, uint32) |
| CASUtils_SimOutfitGetPartPresetImpl | string(uint32, Sims3.SimIFace.ResourceKey) |
| CASUtils_SimOutfitSetPartPresetImpl | void(uint32, Sims3.SimIFace.ResourceKey, string) |
| CASUtils_SimOutfitGetHairBaseColorImpl | Sims3.SimIFace.Vector3(uint32) |
| CASUtils_SimOutfitGetHairHaloLowColorImpl | Sims3.SimIFace.Vector3(uint32) |
| CASUtils_SimOutfitGetHairHaloHighColorImpl | Sims3.SimIFace.Vector3(uint32) |
| CASUtils_SimOutfitGetUniformComponentsImpl | uint64(uint32) |
| CASUtils_SimOutfitFreeImpl | void(uint32) |
| CASUtils_SimOutfitFreeUserOutfitImpl | bool(Sims3.SimIFace.ResourceKey) |
| CASUtils_SimOutfitDumpImpl | void(uint32) |
| CASUtils_SimOutfitAddRefImpl | void(Sims3.SimIFace.ResourceKey) |
| CASUtils_GetRigKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimBuilderGetSkinToneRampKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| CASUtils_SimBuilderSetHairBaseColorImpl | void(uint32, Sims3.SimIFace.Vector3) |
| CASUtils_SimBuilderSetHairHaloLowColorImpl | void(uint32, Sims3.SimIFace.Vector3) |
| CASUtils_SimBuilderSetHairHaloHighColorImpl | void(uint32, Sims3.SimIFace.Vector3) |
| CASUtils_TextSearchCreateImpl | uint32() |
| CASUtils_TextSearchFreeImpl | void(uint32) |
| CASUtils_TextSearchAddKeywordImpl | void(uint32, string, Sims3.SimIFace.ResourceKey) |
| CASUtils_TextSearchStartSearchImpl | uint32(uint32, bool, string) |
| CASUtils_TextSearchSearchImpl | bool(uint32, uint32, float32) |
| CASUtils_TextSearchEndSearchImpl | void(uint32, uint32) |
| CASUtils_TextSearchCountResultsImpl | uint32(uint32, uint32) |
| CASUtils_TextSearchCountKeywordResultsImpl | uint32(uint32, uint32) |
| CASUtils_TextSearchLookupResultImpl | Sims3.SimIFace.CAS.CASPart(uint32, uint32, uint32) |
| CASUtils_TextSearchLookupKeywordResultImpl | string(uint32, uint32, uint32) |
| CASUtils_GetNumSkinColorsImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| CASUtils_GetSkinColorGeneticImpl | bool(Sims3.SimIFace.ResourceKey, uint32, uint32) |
| CASUtils_GetSkinColorDominantImpl | bool(Sims3.SimIFace.ResourceKey) |
| CASUtils_GetSkinToneRampKeyImpl | Sims3.SimIFace.ResourceKey(Sims3.SimIFace.ResourceKey) |
| CASUtils_ApplyPresetToPartImpl | bool(uint32, Sims3.SimIFace.CAS.CASPart, string) |
| CASUtils_DesignPresetCompareImpl | bool(string, string) |
| CASUtils_DesignPresetReplaceHairColorsImpl | string(string, uint32[]) |
| CASUtils_DesignPresetMergeTattooTemplates | string(string, string, string, string, string, string) |
| CASUtils_DesignPresetExtractTattooTemplate | string(string, string, uint32) |
| CASUtils_GetTattooTemplateIndex | int32(string, string, bool) |
| CASUtils_InjectTattooColors | string(string, uint32[], uint32) |
| CASUtils_ExtractTattooColors | uint32[](string, uint32) |
| CASUtils_ExtractEnabledLayerIndices | uint32[](string) |
| CASUtils_InjectTattooOpacity | string(string, uint32) |
| CASUtils_ExtractTattooOpacity | uint32(string) |
| CASUtils_InjectTattooDimensions | string(string, float32[]) |
| CASUtils_ExtractTattooDimensions | float32[](string, bool) |
| CASUtils_CompareCompositeTattooPresets | bool(string, string) |
| CASUtils_InjectHairColorsImpl | string(uint32, Sims3.SimIFace.CAS.CASPart, string, uint32[]) |
| CASUtils_InjectEyebrowColorImpl | string(uint32, Sims3.SimIFace.CAS.CASPart, string, uint32) |
| CASUtils_GetCASPartImpl | Sims3.SimIFace.CAS.CASPart(uint32, uint32, uint32, bool) |
| CASUtils_ExtractHairColorImpl | uint32[](string) |
| CASUtils_ExtractEyebrowColorImpl | uint32[](string) |
| CASUtils_FindReplacementPartForCategoryImpl | Sims3.SimIFace.CAS.CASPart(Sims3.SimIFace.ResourceKey, uint32, uint32, uint32) |
| CASUtils_GetDefaultThumbnailCASPartKeyImpl | Sims3.SimIFace.ResourceKey(uint32, uint32, uint32) |
| CASUtils_ResetTextureImpl | void(uint64, bool) |
| CASUtils_BuildSimForTCCImpl | void(uint32) |
| CASUtils_GenerateLowResTexturesFromTCCImpl | void(System.Delegate) |
| CASUtils_SimServiceEnableTimeSlicing | void(bool) |

## Назначение

## Поведение

## Статус

## Наряд объекта в игре (`CASUtils_GetOutfitInGameObjectImpl`)

Метод возвращает ключ ресурса текущего наряда из компонента Sim объекта в раскладке `ResourceKey` (тип, группа, instance). Без компонента Sim возвращается нулевой ключ.

В сохранении компонент Sim занимает 4 байта: два порядковых номера `u16` в таблице ключей объекта. Первый — текущий наряд, второй — ещё один ключ, значение которого не используется этим методом. Пустая запись таблицы даёт нулевой ключ. Для объектов, созданных после загрузки, вызов попадает в счётчик нереализованных.

## Загрузка части CAS (`CASUtils_CASPartLoadImpl`)

Структура `CASPart` занимает 72 байта. В ней последовательно лежат ключ
части, AgeGenderSpecies, BodyType, CategoryFlags, DisplayIndex, ключи
ParentKey и NakedKey и TimeStamp.

В TS3W 1.67.2 вызов (`0x5A86A0` → `0x5A7650`) ищет ключ в каталоге частей
CAS. Каталог строится один раз (`0x5AEDF0`) из ресурсов CASP (`034AEECB`)
и проверяется двумя таблицами: по полному ключу и по ключу с группой,
усечённой до старшего байта (`0x5AEEC0`). Если ключ не найден, в
результате обнуляется только ключ части.

Конструктор `CASLogic` создаёт `new CASPart(ResourceKey.kInvalidResourceKey)`,
то есть передаёт нулевой ключ. Такого ключа в каталоге нет. OpenHood
возвращает для него нулевую структуру. Каталога CASP в OpenHood пока нет,
поэтому остальные ключи записываются как неподдержанные.
При загрузке Aurora Skies `CASLogic` создаётся из `SimDescription.Fixup`
при `OnLoad` надгробия `UrnstoneHuman`.
