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

## Двоичные данные окраски

`CASUtils_GetColorInfoBytesImpl` открывает поток по полному ключу ресурса.
Сначала проверяется активное сохранение, затем установленные пакеты с
учётом пользовательских замен. Если поток не открылся, результат равен
`null`. Успешное чтение возвращает байты потока после распаковки пакета,
включая нули. Поля окраски разбирает вызывающая сторона.

В исходном объявлении массив передаётся через `SAFEARRAY` байтов.
Хост меняет способ передачи только у проверенного импорта с одним
`ResourceKey` и результатом `byte[]`. Нативная функция отдаёт отдельный
блок с длиной и данными, а приёмник в Mono копирует их в новый массив
и освобождает блок. Размер ноль обозначает открытый пустой поток.

В исходной точке входа сохраняется ABI из метаданных ScriptCore.dll
версии 1.67.2. Возвращаемый `SAFEARRAY` одномерный, с нижней границей
ноль и элементами `VT_UI1`. Его получает и освобождает вызывающая сторона.
Пустой поток также имеет собственный дескриптор. В обеих привязках
учитываются изменения `userPresets.package` из рабочей копии профиля.

## Выбор скелета сима

`CASUtils_GetRigKeyImpl` принимает маску персонажа. Пол не участвует
в выборе строки. Отсутствие возраста означает взрослого, отсутствие
вида — человека. В смонтированной таблице описаний видов ищется пара
возраста и вида. Если такой пары нет, поиск повторяется в порядке
«все возрасты этого вида», «этот возраст всех видов», «все возрасты
всех видов» и в конце по нулевому ключу.

Расширение имени скелета отбрасывается. Простое имя даёт группу 0
и экземпляр RIG по FNV-1 64 для строчных байтов ASCII. Если группа
задана, её отделяет от имени символ `!`. Допускаются явно заданные
числовые ключи. Для равноприоритетных конфликтующих строк нет общего
ключа до разрешения порядка источников.

`CASUtils_SimOutfitGetRigKeyImpl` получает дескриптор наряда и читает
выбранный при загрузке ключ. В SIMO поиск повторяется после чтения
вида. При отсутствии строки остаётся выбор, сделанный при чтении
возраста. Оба запроса возвращают 16 байт в порядке «тип, группа,
экземпляр». При отсутствии данных возвращается нулевой ключ.

При создании сима фабрика принимает `simOutfitKey` и `rigKey` как
ресурсы [буфера переопределений](../formats/object-overrides.md).
Наряд с точным ключом ищется сначала в сохранении, затем в VFS.
Анимационный компонент получает явно указанный RIG, а при отсутствии
или нулевом значении — скелет наряда. Фабрика привязывает наряд,
скелет и тело для пространственных запросов к новому GUID до публикации
прокси. Тот же буфер у резервного объекта без компонента Sim не создаёт
у него такого компонента.

Источник сведений — локальные проверки 1.67.2, таблиц описаний видов
и пути создания сима вне экрана в Aurora Skies.

## Отдельная сцена окна

`CASUtils_InitSceneImpl` принимает дескриптор окна и делегат текущей
задачи. Только окно с менеджером сцены создаёт отдельную сцену.
Повторный вызов сохраняет объекты. При инициализации из задачи
симуляции управление возвращается планировщику. После возобновления
делегат получает полный номер задачи, логический результат, признак
логического типа и снятый признак сброса. Для неподходящего окна
отрицательный ответ приходит сразу.

`CASUtils_SetupSimHeadSceneImpl` выбирает показ головы. Горизонтальное
смещение передаётся со сменой знака, вертикальное без изменения.
`CASUtils_AddObjectToBabyMakerSceneWindowImpl` связывает объект по
полному GUID с подготовленной сценой. Удаление обращается к объекту,
поэтому не требует повторного поиска исходного окна. Делегаты этих
трёх операций не получают результат и не удерживаются.
`CASUtils_IsSceneLoadedImpl` у окна без сцены возвращает истину.
Для добавленных симов проверяется, остались ли модели в процессе сборки.

### Голова в меню взаимодействий

`CASUtils_AddPieMenuTweakEvalNode` ищет объект по полному GUID.
В его SACS выбирается первый уже созданный драйвер графа `cas_idle`
по полному ключу ресурса. Приоритет в поиске не участвует.
Сценарий уже передал вход и запрос состояния. Если они ожидают обработки,
драйвер получает обновление сразу, в том числе на паузе. Остальные
драйверы сохраняют место в очереди. Повторная установка узла не создаёт
драйвер, не входит заново в состояние и не перезапускает клип.
Установка флага коррекции позы у компонента Animation независима
от наличия SACS. Отсутствующие компоненты при этом не создаются.

Смещение из `CASUtils_SetupSimHeadSceneImpl` задаёт цель для головы и глаз.
Первая цель устанавливается сразу. Дальнейшие смещения сглаживаются
раздельно по времени сцены, которое продолжает идти на паузе. Доля
перемещения за кадр равна произведению прошедших секунд и скорости
с ограничением от нуля до единицы. Повторная выборка в том же кадре
сохраняет позу. Время самих клипов по-прежнему задаётся контроллером.

В отдельной сцене коррекция применяется после слоёв анимации и костных
изменений наряда. Для человека поворачивается голова, у питомца также
четыре звена шеи. Оба глаза направляются к цели из своих положений
с ограничением угла поворота. Обновлённые матрицы костей используются
в деформации модели. Поза объекта в основном мире от этого не меняется.

`CASUtils_SetPieMenuHeadScale` принимает множитель строго между нулём
и тремя. Остальные значения, включая NaN, возвращают единичный масштаб.
Множитель применяется к радиусу отсечения материала головы. Размеры
костей сохраняются. Границы отсечения выбираются по виду и возрасту,
включая отдельные варианты лошади, кошки, собаки и маленькой собаки.
Материалу эти сведения доступны и без узла коррекции позы.

Коэффициенты движения, ограничения глаз и параметры отсечения читаются
из файла установленной версии как данные. При отсутствии однозначного
набора параметров запрос позы возвращает отсутствие результата.
Цель, сглаженные смещения и масштаб живут до выгрузки мира.
Порядок вызовов проверен по локальной трассе открытия меню, а расчёты
и сопоставление полей по версии 1.67.2.

## Наряд объекта в игре (`CASUtils_GetOutfitInGameObjectImpl`)

Метод возвращает ключ ресурса текущего наряда из компонента Sim объекта в раскладке `ResourceKey` (тип, группа, instance). Без компонента Sim возвращается нулевой ключ.

В поддерживаемой версии OBJN компонент Sim хранит два порядковых номера
`u16` из таблицы ключей объекта. Первый указывает текущий наряд, второй
указывает отложенный. При чтении отложенного ключа пустая запись или
отсутствующий номер оставляет исходный нулевой ключ. Запрос текущего
наряда возвращает только первый ключ, в том числе у созданного в мире Sim.

## Смена наряда в мире

`CASUtils_SetOutfitInGameObjectImpl` принимает ключ SIMO, полный GUID
и делегат. В `CASUtils_SetOutfitInGameObjectDelayedImpl` между GUID
и последним аргументом есть дополнительный делегат готовности. Именно
его наличие определяет режим. Клиент 1.67.2 не использует
последний аргумент для извещения о готовности.

При успешном чтении SIMO обычный вызов записывает текущий ключ.
Отложенный вызов записывает второй ключ, сохраняя первый. В обоих
случаях новая модель собирается из исходного наряда тем же способом,
что и при загрузке мира. До готовности замены в кадре остаётся прежняя
геометрия. На каждом запросе создаётся отдельный приёмник результата.
Сборщик держит слабую ссылку на него. Позднее завершение отменённой
заявки не меняет новую модель даже при совпадении GUID и ключа.

После сборки отложенной модели скрипт получает полный GUID через
`NativeSwapReadyCallback`. Ошибка чтения SIMO также вызывает этот
обработчик, сохраняя оба ключа. При отсутствии узла сцены скрипт
получает уведомление без создания узла. Ссылка на делегат принадлежит
одному запросу. Поток симуляции освобождает её при доставке или отмене.
Во время вызова блокировки читателя и моделей сняты, поэтому обработчик
может сразу завершить замену или отменить её.

`CASUtils_CompleteDelayedModelSwapImpl` переносит второй ключ в первый
и очищает второй. Это происходит и при пустом втором ключе. Сцена
применяет только реально заказанную замену. Если сборка ещё идёт,
результат появится в кадре после её окончания. Назначение модели
сохраняет скелет и дорожки компонента Animation. У готовой геометрии
появляется новый [дескриптор кадра](SimFrame.md).

У `SetModelInGameObjectImpl` и `SetModelInGameObjectDelayedImpl` первый
аргумент принадлежит готовой [модели](SimBuilder.md#сборка-модели).
Первый метод назначает результат сразу, второй удерживает его отдельно
до завершения или отмены замены. Готовность передаётся в потоке симуляции.
Закрытие конструктора после передачи модели не уничтожает геометрию сцены.
У этих сообщений нет ключа SIMO. Нулевой дескриптор не посылает сообщение.
Объекту с собственным узлом модели можно назначить готовую геометрию.

Назначение наряда объекту с моделью без компонента Sim, например манекену,
остаётся за рамками этого пути и отмечается в журнале неподдержанных вызовов.

### Отмена замены модели (`CASUtils_AbortDelayedModelSwapImpl`)

Метод принимает полный 64-битный GUID и ничего не возвращает. У найденного
компонента Sim он освобождает ссылку на ожидающий наряд и обнуляет его
ключ. Затем по тому же GUID в сцену направляется отмена отложенной модели.
Отправка в сцену не зависит от присутствия объекта или компонента Sim.
Отсутствующая замена и повторная отмена оставляют текущий наряд, модель
и остальные объекты без изменений.

Сохранённый второй ключ сам по себе не запускает сборку. При загрузке
назначается текущая модель. Реестр моделей хранит ожидающий результат
отдельно от неё и удаляет его при отмене или уничтожении владельца.
Отмена из старого мира не меняет запись нового мира с тем же GUID.

Источник — локальная проверка клиента 1.67.2, чтения и записи компонента
Sim, обработчика сообщения сцены и журнала вызовов после снятия паузы.
В этом журнале отмена происходит после освобождения драйвера SACS
и до установки новой позы. До неё отложенную замену скрипты не запускали.

## Загрузка части CAS (`CASUtils_CASPartLoadImpl`)

Структура `CASPart` занимает 72 байта. В ней последовательно лежат ключ
части, AgeGenderSpecies, BodyType, CategoryFlags, DisplayIndex, ключи
ParentKey и NakedKey и TimeStamp. Ключи записаны в управляемом порядке:
тип, группа, instance.

В версии 1.67.2 каталог хранит полные ключи CASP (`034AEECB`)
подключённых пакетов. Перед поиском в номере группы ключа запроса
остаётся только старший байт. Если ключ не найден, результат нулевой.
При совпадении в `CASPart` записывается исходный ключ запроса. Значения
остальных полей поступают из каталога.

| Поле `CASPart` | Поле CASP |
| --- | --- |
| AgeGenderSpecies | applicability. Без битов вида (`0xCF00`) добавляется человек `0x100` (версии 9 и новее) |
| BodyType | категория части (Top, Bottom и т. п.) |
| CategoryFlags | флаги одежды (категории нарядов) |
| DisplayIndex | sort priority (`float`) |
| ParentKey | ключ по индексу Parent |
| NakedKey | ключ по индексу Naked |

TimeStamp остаётся нулевым. Общий каталог читается при первом обращении.
Перечисление видит ключи пакетов установки и игрока, в том числе ключи,
для которых нет подходящей части. При заполнении каталога учитываются
победитель по приоритету и установленный продукт из старших пяти битов
группы. Индексы продуктов 0–20 соответствуют битам маски установки.
Остальные индексы проверяются как базовая игра. Файлы DCCache образуют
отдельную таблицу. Старый кэш каталога на диске не требуется.

Часть с битом группы `01000000`, у которой нет модели, текстуры или костной
поправки, в каталог не попадает
([правило](../formats/casp.md#части-пользовательских-пакетов)). Поиск частей
её не перечисляет, `CASPart` остаётся нулевым, оформлений у неё нет.

Конструктор `CASLogic` создаёт `new CASPart(ResourceKey.kInvalidResourceKey)`,
то есть передаёт нулевой ключ. Его нет в каталоге, и результат нулевой.
При загрузке Aurora Skies `CASLogic` создаётся из `SimDescription.Fixup`
при `OnLoad` надгробия `UrnstoneHuman`.

## Оформление части CAS (`CASUtils_PartData*`)

`PartDataGetNameImpl` обращается к службе имён ресурсов. У обычной
сборки 1.67.2 отладочная таблица NMAP при запуске выключена. В этом
режиме имя образуют старшая и младшая половины номера экземпляра
в строчном шестнадцатеричном виде, по восемь цифр с апострофом
между ними. Наличие части, тип и группа на этот результат не влияют.

Запросы оформления читают CASP по полному ключу, включая младшие биты
группы. Сначала идут встроенные варианты материала в порядке записи,
затем пользовательские варианты этой части. `NumPresets` возвращает
общее число. `GetPreset` и `GetPresetId` принимают индекс с нуля.
Первый возвращает текст материала в UTF-16, второй — сохранённый номер
оформления. Вне диапазона и при отсутствии самой части возвращаются
нулевой указатель и нулевой номер соответственно.

`IsUserPreset` принимает сохранённый номер оформления. Для положительного
ответа у номера должен быть выставлен бит `00800000`, и среди оформлений
этой части должна существовать соответствующая пользовательская запись.
По одному лишь номеру позиции в списке принадлежность установить нельзя.

## Замена части для категории (`CASUtils_FindReplacementPartForCategoryImpl`)

Замена использует те же две таблицы и генераторы случайных чисел, что и
случайный подбор. Если тип исходного ключа равен нулю, применяются
обычные правила случайного подбора. Иначе весь ключ должен совпасть
с ключом детали или с её ссылкой `Naked`. Ссылка `Parent` здесь не участвует.
Сравнение сохраняет все биты группы.

С указанным ключом обязательны слот, вид, маски возраста и пола и все
флаги категории, включая допуск к случайному выбору. Послабления для
слоёв окраса и верхней одежды не действуют. При отсутствии совпадений
возвращается пустая структура `CASPart`.

## Часть для миниатюры (`CASUtils_GetDefaultThumbnailCASPartKeyImpl`)

В этом запросе участвует полный набор флагов, включая вид. Служба
сначала сопоставляет шаблон в таблицах миниатюр. Если совпадений нет,
проверяет возраст, пол, вид и слот частей из этих таблиц. Категорию
повторно не подбирает. Возвращает исходный ключ из таблицы с полной
группой или пустой ключ при отсутствии совпадений.

## Подбор части CAS (`CASUtils_GetCASPartImpl`)

При выключенном случайном выборе сначала проверяются таблицы миниатюр
ResourceLookupTable (`0C37A5B5`, версия 1, режим 1; режим 0 задаёт
[замену отсутствующих частей](../formats/character-presets.md#часть-которой-нет-в-установке)). В каждой таблице
остаётся первая запись каждого шаблона. Поиск идёт по запрошенной
категории, затем по повседневной и по нулевой. Для каждого варианта
сначала проверяется шаблон возраста, пола, категории и слота, затем
совместимость указанных таблицей человеческих частей по возрасту, полу
и слоту. Если выбранного ключа нет в каталоге, поиск продолжается ниже.

В обычном поиске к категории добавляется флаг допуска к случайному
выбору (`00200000`) даже при запросе первой подходящей записи. Слот
должен совпадать. Часть должна разрешать все запрошенные биты возраста,
пола и одежды. Маска вида совпадает целиком, нулевой вид обозначает
человека. Для слоёв окраса и базовых слоёв окраса вместо этого
сравниваются вид и подтип слоя (`1E000000`). Допускается общий вид,
обе величины собаки взаимозаменяемы. Полный набор битов подтипа
в запросе допускает любой подтип.

При случайном выборе первая проверяемая таблица определяется по доле
всех её записей в каталоге. Если в ней нет подходящих частей, поиск
повторяется во второй. Внутри таблицы отдельный генератор выбирает
индекс в списке совпадений. При первом несовпадении флагов верхней
одежды поиск аксессуаров в этой таблице переходит на повседневную
категорию с повторной проверкой текущей записи. Одежда целиком, верх,
низ и обувь исключены из перехода. Без случайного выбора проверяется
сначала основной каталог, затем загрузки, берётся первое совпадение.

Порядок элементов определяют корзины хеш-таблицы, хеш равен исключающему
ИЛИ группы и младшего слова instance. Внутри корзины новые записи
добавляются в начало. При отсутствии совпадений все 72 байта равны нулю.

## Наследование цвета кожи и шкала TONE

`GetNumSkinColors` и `GetSkinColorGenetic` используют первую совместимую
группу в порядке обхода таблицы масок. Группа должна содержать все
запрошенные биты возраста и пола. Вид должен совпасть, с отсутствующим
видом как у человека. Внутри группы сохраняется порядок записей ресурса.
Индекс цвета отсчитывается от нуля. При выходе за границы признак
наследования ложный.

`GetSkinColorDominant` берёт общий признак тона. `GetSkinToneRampKey`
возвращает ключ первой шкалы, а `SimBuilderGetSkinToneRampKey` использует
тон выбранного конструктора. Недоступный ресурс даёт пустой ключ,
нулевое число цветов и ложные признаки. См. [TONE](../formats/character-materials.md#tone-0x0354796a).

### Команды сохранения конструктора

В обычной сборке 1.67.2 обработчики `SimBuilderSaveOutfitImpl` и
`SimBuilderSaveCompoundBlendImpl` очищают весь возвращаемый ключ.
`SimBuilderSavePartPresetImpl` после преобразования аргументов
завершается без записи. Эти три вызова не добавляют ресурсы
в каталог и не изменяют наряд. Отдельные команды `CacheOutfit`,
`SaveUserOutfit` и `ShareOutfit` имеют собственные пути обработки.

### Пресет тона кожи

`GetSkinTonePresetImpl` читает ресурс типа `72683C15` версии 1. После
версии записаны положение на шкале и ключ тона в порядке экземпляра,
группы и типа. В выходной структуре первый ключ принадлежит самому
пресету, второй — тону. Цвет при успешном чтении равен `FF00FFFF`.
При ошибке вся структура нулевая.

В сборке 1.67.2 `SimBuilderSaveSkinTonePresetImpl` возвращает пустой
ключ и не создаёт ресурс даже при действующем конструкторе. Это
отдельный путь от чтения готовых пресетов и сохранения наряда.

## Поиск деталей по словам (`CASUtils_TextSearch*`)

Индекс и каждый запрос имеют независимые дескрипторы класса 0x35.
Пока остаётся хотя бы один открытый запрос, индекс не принимает новые
связи. Повтор пары слово–ключ ничего не добавляет. Окончание перебора
само по себе не закрывает запрос.

Слова хранятся в UTF-16. Для приведения к нижнему регистру OpenHood
принимает локаль C для однобайтовых значений, остальные кодовые единицы
сохраняет. Сначала выбирается группа первой буквы, затем группа по хешу
до четырёх начальных единиц. Для полного поиска проверяется вхождение
подстроки, для префиксного только начало строки. Перебор групп использует
тот же порядок корзин и цепочек, что и таблицы симулятора. Внутри одной
группы слова идут в порядке добавления. Отдельный список деталей содержит
уникальные ключи в порядке их первого появления во всём индексе.

Положительный бюджет в миллисекундах проверяется между группами. При его
исчерпании метод возвращает false, а повторный вызов продолжает с той же
группы. Неположительное значение снимает ограничение. Промежуточные
результаты доступны до явного завершения или освобождения индекса.
Ресурс детали читается при обращении по номеру результата.

## Ползунки черт лица (`CASUtils_BlendUnit*`)

`BlendUnitLoadImpl` читает [FBLN](../formats/morphs.md) по полному
ключу ресурса и создаёт дескриптор класса 0x35. Поддержаны версии 1–3.
Область, категория, ключ локализации и признак двустороннего ползунка
принадлежат самому ресурсу. В версии 1 порядок сортировки равен нулю.
Число ссылок от одной до двух, порядок сохраняется. Для индекса 1
возвращается вторая ссылка либо нулевой ключ, если у ползунка только одна
ссылка. Для любого другого индекса возвращается первая ссылка.

У неудачной загрузки дескриптор нулевой. Чтение по недействительному
дескриптору даёт нулевое значение соответствующего типа. Импорты
освобождения ползунка, отдельного морфа и составного набора используют
один обработчик. Остальные дескрипторы загруженного ресурса продолжают
работать независимо.

## Составной набор черт лица (`CASUtils_CompoundBlend*`)

`CompoundBlendLoadImpl` ищет полный ключ типа `0x051DF2DD` сначала в
смонтированном мире, затем в пакетах игрока. Каждый успешный вызов
получает отдельный описатель с типом `0x35`. Неверный тип, отсутствующий
ресурс, неподдерживаемая версия и обрыв данных дают ноль.

Все числа записаны в порядке от младшего байта к старшему. Первые четыре
байта содержат номер версии. В версии 1 имя отсутствует, регион принимается
равным нулю. В версии 2 с позиции 4 идёт длина имени `N` в 16-битных
единицах, с позиции 8 идут `2N` байт UTF-16LE, затем `u32` региона.

Общая часть начинается с позиции 4 для версии 1 и `12 + 2N` для версии 2.
Сначала записана маска возраста и пола `u32`, через четыре байта идёт
число записей `i32`. Неположительное число означает пустой список.
Каждая следующая запись занимает 20 байт.

| Смещение в записи | Размер в байтах | Содержимое |
|---|---|---|
| 0 | 4 | Вес `float32` |
| 4 | 8 | Экземпляр ключа |
| 12 | 4 | Группа |
| 16 | 4 | Тип |

При загрузке исключаются записи с нулевым весом и записи со специальным
номером экземпляра `0xB4F4A465070DFD80` независимо от типа и группы.
Порядок, повторы и отрицательные веса сохраняются.

- `GetRegionImpl` и `GetAgeGenderImpl` возвращают соответствующие поля
  заголовка полностью. `GetNameImpl` возвращает имя в UTF-16 либо `null`
  для пустого имени. Для Mono используется `LPWStr`.
- `GetNumBlendsImpl` даёт количество оставшихся записей.
  `GetBlendInfoImpl` принимает индекс с нуля. В результате размером
  24 байта сначала идёт ключ в порядке тип, группа, экземпляр,
  затем вес и нулевое поле региона. За границей списка все 24 байта нулевые.
- `FreeImpl` освобождает только указанный описатель. Для неизвестного
  или уже освобождённого описателя числовые поля и структура нулевые,
  имя равно `null`. Повторное освобождение безопасно.

Источник — локальный анализ сборок ScriptCore, SimIFace и нативного
читателя версии 1.67.2. На установке проверена версия 2, версия 1
проверена на синтетических данных.

## Наряд `SimOutfit` (`CASUtils_SimOutfitLoadImpl` и части)

При первом обращении к наряду `LoadSimoutfit` вызывает
`SimOutfitLoadImpl(ключ)` один раз и хранит описатель. `IsValid` проверяет,
что описатель не нулевой. `Parts` спрашивает число частей и каждую часть
по индексу. Финализатор освобождает ненулевой описатель через
`SimOutfitFreeImpl`.

- `SimOutfitLoadImpl` запрашивает ресурс по ключу у менеджера
  ресурсов. Ресурс должен оказаться нарядом (интерфейс `0x025ED708`).
  Тогда наряд регистрируется в таблице описателей с типом `0x35`.
  Описатель несёт этот тип в старшем байте. Иначе возвращается 0.
- `SimOutfitGetAgeGenderSpeciesImpl` читает признаки из заголовка
  загруженного SIMO. Неверный тип, неизвестный или уже освобождённый
  описатель дают ноль. Возраст, пол и вид занимают биты маски `0xFF7F`.
  Устаревшее значение вида `0x10000` обозначает человека (`0x100`).
  Явный ноль остаётся нулём. Панель отношений пользуется теми же
  признаками, что и запрос миниатюры. Повторное чтение пакета не требуется.
- `SimOutfitGetNumPartsImpl` и `SimOutfitGetPartImpl` принимают только
  описатели с `0x35` в старшем байте.
  Части лежат в массиве по 104 байта. У части с нулевым типом ключа или с
  индексом за концом массива результат нулевой. Иначе ключ
  части ищется в каталоге CAS тем же способом, что и
  `CASPartLoadImpl`.
- `SimOutfitFreeImpl` снимает только переданный описатель. Другие
  описатели того же наряда остаются пригодными для чтения.

OpenHood читает SIMO сначала из текущего мира, затем из пакетов игрока.
Части берутся в порядке записи SIMO. Нумерация младших битов описателя
собственная. Игра сравнивает описатель только с нулём.

### Параметры загруженного SIMO

Описатель удерживает разобранный снимок наряда. Сохранённые, установленные
и собранные во время игры наряды проходят один путь чтения.

- `GetNumCurls`, `GetCurlPixelRadius` и `GetFurMap` выдают число завитков,
  их радиус в пикселях и ключ карты шерсти. Оба числовых значения
  возвращаются как `float`, включая дробную часть.
- `SetNumCurls`, `SetCurlPixelRadius` и `SetFurMap` изменяют отдельные
  поля загруженного наряда. Значения сохраняют все биты. Ключ с нулями
  снимает карту. Все описатели этой загрузки видят изменения до её
  освобождения. Для построения модели копируются поля доступной версии
  SIMO, начиная с версии 19 для завитков и с версии 20 для карты.
  Данные пакета и следующая загрузка того же ключа остаются прежними.
- `GetSkinToneKey` и `GetSkinToneIndex` возвращают ключ тона кожи и
  положение на шкале. `GetSecondaryNormalMapWeight` читает два
  дополнительных веса по индексам 0 и 1. Четыре `GetMorphWeight`
  сохраняют порядок A, B, C, D.
- Каждый `SetMorphWeight` заменяет одно значение `float` в загруженном
  наряде без нормализации. Нулевой, чужой или освобождённый описатель
  ничего не меняет. Запись не вызывает смену модели.
- В OpenHood открытые описатели одного ресурса видят общие веса.
  При запросе модели движок снимает копию текущих весов. Так отложенная
  сборка сохраняет состояние на момент запроса. В версиях SIMO 7–9
  четвёртое значение доступно у загруженного объекта, а копия для модели
  содержит три поля, как и исходная запись.
- Повторное помещение наряда в кэш с тем же ключом создаёт новый объект.
  Описатели предыдущего объекта остаются действительными до освобождения.
  Изменения не затрагивают файлы установки и сохранения.
- `GetHairBaseColor`, `GetHairHaloLowColor` и `GetHairHaloHighColor`
  переводят упакованные цвета SIMO в три компонента RGB. Каждый байт
  умножается на один и тот же округлённый коэффициент `1 / 255`.
  В старых версиях без этих полей используются цвета конструктора
  наряда из установки игрока. У конструктора наряда и `SimBuilder`
  округление отдельных каналов различается.
- `GetNumBlends` возвращает число связей. У результата `GetBlendInfo`
  первые 16 байт занимает полный ключ, следующие четыре — вес со знаком.
  Заключительное поле нулевое. Связь с нулевым типом или служебным
  идентификатором, исключаемым из `CompoundBlend`, сохраняет свой индекс
  и входит в общее число связей. Такая запись и запрос за границей
  возвращают нулевую структуру.
- `GetUniformComponents` возвращает 64-битную маску. У ранних нарядов
  без неё и у недоступного описателя все биты установлены. В остальных
  перечисленных запросах недоступный описатель даёт нулевой результат.

### Цвета ранних нарядов

Для запроса цвета без значения в SIMO движок читает локальный файл
установки как PE32. Загрузчик проверяет границы и отсутствие перекрытий
секций. Эталонную палитру `SimBuilder` даёт секция данных `.rdata`.
Только для старого наряда дополнительно просматриваются байты `.text`
в обычном файловом буфере. Файл не загружается как программа.

Признак палитры — три непрозрачных цвета ARGB в последовательных
однотипных записях смежных выровненных полей. Каждый канал сверяется
с соответствующим каналом палитры конструктора персонажа. Допустима
разница до единицы включительно. Нужен ровно один подходящий набор.
При отсутствии набора или нескольких совпадениях запрос отмечается как
неподдержанный. Движок запоминает только успешно прочитанные значения.

### Пресет детали наряда

`SimOutfitGetPartPresetImpl` находит первую часть с полным совпадением
типа, группы и номера экземпляра. Номер этой части задаёт позицию в общем
списке текстовых и двоичных пресетов. Для каждого запроса используется
тот снимок наряда, на который указывает описатель. Повторно открывать
каталог частей или пакет мира не требуется.

Текстовый пресет проходит тот же разбор материала, что и дизайн части CAS.
Для двоичного материала индексы ключей отсчитываются от таблицы SIMO
с учётом пустых позиций. При выводе значений сохраняется порядок
двоичного потока, включая повторяющиеся имена свойств.

Если описатель недоступен, подходящей части нет или пресет пуст,
результат равен `null`. Непустой результат передаётся Mono отдельной
строкой UTF-16. Освобождение наряда не затрагивает эту строку.

При `SimOutfitSetPartPresetImpl` запись получает первая часть с данным
полным ключом. Пустая строка очищает её пресет, а `null` сохраняет
прежнее значение. Остальные части с тем же ключом не затрагиваются.
Для модели соответствующий блок заменяется текстом с пересчётом
смещения таблицы ключей. Соседние двоичные материалы сохраняют
исходные индексы. Поддерживаются также встроенные пресеты SIMO 7 и 8.

### Время жизни наряда

Служба симов хранит восстановленные наряды и результат `SimBuilder.CacheOutfit`
под полными ключами SIMO. Новый наряд публикуется целиком в
[формате версии 21](../formats/character-presets.md#создание-simo-при-сборке-наряда).
По этому же ключу работают проверка наличия, поиск ресурсов, чтение частей,
миниатюры и создание модели. Повторная регистрация занятого ключа отклоняется.

`SimOutfitAddRefImpl` увеличивает счётчик ссылок на сохранение у записи службы.
`SimOutfitUncacheImpl` явно снимает запись независимо от этого счётчика.
Результат истинен при удалении и ложен при повторном запросе или при
обращении к наряду из установленного пакета. Выданные описатели хранят
прочитанные данные. Задание сборки модели владеет снимком SIMO с момента
создания объекта, поэтому удаление записи в ожидании сборки безопасно.
Когда мир закрыт, его таблица освобождается. Записи на диск этот путь
не создаёт.

При загрузке Aurora Skies `Sim.OnStartup` вызывает
`SimTemperature.CanSimCurrentOutfitHaveSuntan`. Тот читает
`CurrentOutfit.Parts` у Сима `880F00E084407590`, если категория его наряда
равна 1, 8, 16 или 2048. Затем он ищет части, у которых младшие 20 бит
CategoryFlags пересекаются с маской `2073`.

## Поиск частей CAS (`PartSearch`)

В версии 1.67.2 `CASUtils_CreatePartSearchImpl` создаёт такой же поиск,
как `CASUtils_CreateKeySearchImpl` с типом CASP (`034AEECB`). Список
ключей фиксируется при создании. Порядок и удаление повторов описаны
ниже для `KeySearch`. На этом этапе учитывается только тип ресурса.
Поиск не загружает сами части и не отбирает их по возрасту или категории.

- `CASUtils_PartSearchCompleteImpl` всегда возвращает `true`, в том числе
  для неизвестного дескриптора. Это готовность списка к перебору.
- `CASUtils_PartSearchMoveNextImpl` сдвигает курсор на один ключ и
  сообщает, есть ли текущий элемент. Первый успешный шаг выбирает
  первый ключ. После конца списка дальнейшие вызовы возвращают `false`.
- `CASUtils_PartSearchGetCurrentImpl` загружает текущий ключ через
  тот же каталог, что и `CASUtils_CASPartLoadImpl`, и возвращает
  72-байтовую структуру `CASPart`. Положение курсора при чтении сохраняется.
  Отсутствие записи в каталоге даёт нулевую структуру, следующий ключ
  по-прежнему требует отдельного шага.
- `CASUtils_PartSearchFreeSearchImpl` освобождает список и дескриптор.
  Повторное освобождение безвредно.

До первого шага, после конца и для неизвестного дескриптора чтение даёт
нулевую структуру. Для неизвестного дескриптора шаг возвращает `false`.
Операции обоих видов поиска используют один и тот же курсор дескриптора.

## Поиск ключей ресурсов (`KeySearch`)

`Sims3.SimIFace.CAS.KeySearch` перебирает ключи ресурсов одного типа. Например,
`DreamsAndPromisesManager.ParseDreamTrees` так находит деревья желаний (тип
`0x0604ABDA`). Если поиск ничего не дал, `sMajorWishes` остаётся пустым,
`ChooseRandomLifetimeWish` возвращает 0, и `TryAddLifetimeWish` вызывает себя
без конца, пока не переполнится стек.

`CASUtils_CreateKeySearchImpl(type)` создаёт объект поиска и регистрирует его
в таблице дескрипторов с префиксом `0x35`.
Объект сразу запрашивает у менеджера ресурсов все ключи.
Фильтр сравнивает только тип. Затем ключи
сортируются и повторы удаляются. Нативный ключ
лежит как `{instance, type, group}`. Компаратор сравнивает
беззнаковые слова сначала по младшей половине instance, затем по старшей,
по группе и по типу. Мост берёт ключи из установленных пакетов и, кроме XML, из
смонтированного мира сохранения — те же, что находит `ResourceExists`.

- `CASUtils_KeySearchCompleteImpl` всегда возвращает true, поскольку
  поиск завершается в конструкторе.
- `CASUtils_KeySearchMoveNextImpl` для неизвестного дескриптора
  возвращает false. Первый вызов ставит курсор на первый ключ и возвращает
  false, если ключей нет. Следующие вызовы сдвигают курсор, но не дальше
  конца, и возвращают, остался ли курсор внутри списка.
- `CASUtils_KeySearchGetCurrentImpl` возвращает текущий ключ в
  порядке управляемого `ResourceKey` (тип, группа, instance). До первого шага,
  после конца и для неизвестного дескриптора — нулевой ключ.
- `CASUtils_KeySearchFreeSearchImpl` снимает дескриптор и
  освобождает поиск.

### Общая выдача дескрипторов ресурсов

Компоненты CAS с типом дескриптора `0x35` используют одну таблицу.
Старший байт задаёт тип. Младшие 24 бита берутся из отдельного потока
MT19937, инициализированного счётчиком тактов. Занятое значение
отбрасывается, затем генератор выдаёт следующее. При освобождении
ресурса его номер снова доступен. Выдача номеров не продвигает
последовательность случайных чисел скриптов.

## Морфы лица, тела, мимики и шерсти (`FacialBlend`)

`CASUtils_FacialBlendLoadImpl` принимает полный `ResourceKey` в порядке
тип, группа, экземпляр. Общий интерфейс поддерживают четыре ресурса
из [описания форматов морфов](../formats/morphs.md).

| Тип | Назначение | Версия в пакетах 1.67.2 |
|---|---|---:|
| FACE `0x0358B08A` | Лицо | 8 |
| BBLN `0x062C8204` | Тело | 8 |
| PetBlend `0x0A037DDA` | Мимика | 8 |
| FurBlend `0x93D84841` | Шерсть | 7 |

Сначала проверяется ключ в подключённом мире, затем в пакетах игрока.
При неподходящем типе, отсутствии потока или ошибке разбора загрузка
возвращает ноль. Каждая успешная загрузка выдаёт собственный дескриптор
из общей таблицы CAS. `CASUtils_FacialBlendFreeImpl` освобождает его один
раз. Остальные дескрипторы того же ресурса остаются действительными.

- `CASUtils_FacialBlendGetNameImpl` передаёт имя из ресурса через строку
  UTF-16 для Mono. При пустом имени возвращается `null`.
- `CASUtils_FacialBlendGetBlendTypeImpl` читает поле после имени.
- `CASUtils_FacialBlendGetRegionFlagsImpl` возвращает флаги первой области
  с записью геометрии или кости. Учитываются также записи с нулевым
  коэффициентом или пустой ссылкой. Если записей нет, результат равен нулю.
- `CASUtils_FacialBlendSupportsAgeGenderSpeciesImpl` проверяет в каждой
  области сначала геометрию, затем кости. Одна запись должна содержать все
  запрошенные биты возраста (`0x7F`) и пола (`0x3000`). Вид (`0xCF00`)
  должен совпасть после замены нулевого вида на человека (`0x100`) с обеих
  сторон. Прочие биты в проверке не участвуют.

Для щенка действует ещё одно условие. Если запрошен возраст `0x04` и
по возрасту и полу подошла запись собаки, поиск начинается заново
для возраста `0x20`. На первом проходе запрос и запись могут относиться к разным
размерам собак (`0x400`, `0x500`). На втором проходе требуется исходный
размер из запроса. Одна взрослая запись без подходящей детской поиск
заново не запускает.

Для неизвестного или освобождённого дескриптора методы возвращают
`null` для имени, ноль для чисел и `false` для совместимости.

Проверка через нативные экспорты OpenHood и пакеты Steam 1.67.2
с дополнением «Питомцы» даёт 30 ключей FurBlend. Из них 15 подходят
для взрослой собаки без ограничения по полу (`0x420`).

## Сравнение дизайнов

`DesignPresetCompareImpl` считает два нулевых указателя равными.
Единственный нулевой аргумент либо ошибка разбора дают ложь. Для двух
прочитанных материалов сравниваются упорядоченные идентификаторы
типизированных значений и рекурсивно пары вложенных узоров в порядке
записи. Имена шаблонов и их ключи в сравнении не участвуют. Перестановка
свойств одного уровня допустима, перестановка разных узоров меняет результат.

## Исходные импорты цветов, татуировок и костей

Типы внешних аргументов и результатов следуют метаданным `ScriptCore.dll`.
Во внешних вызовах Win64 используются одномерные массивы Automation.
Входные массивы принадлежат вызывающей стороне и остаются у неё. Массивы,
возвращённые из службы, освобождает получатель через `SafeArrayDestroy`.
Отдельные точки входа Mono сохраняют собственное представление массивов
со счётчиком.

| Метод | Массив в исходной сигнатуре |
| --- | --- |
| ExtractTattooDimensions | Результат `VT_R4` из 4 или 20 координат. |
| InjectTattooDimensions | Аргумент `VT_R4`, не менее четырёх координат. |
| ExtractTattooColors | Результат `VT_UI4` с включёнными каналами или `null`. |
| InjectTattooColors | Аргумент `VT_UI4`, от одного до четырёх каналов. |
| ExtractEnabledLayerIndices | Результат `VT_UI4` с индексами слоёв или `null`. |
| ExtractEyebrowColorImpl | Результат `VT_UI4` с одним цветом. |
| DesignPresetReplaceHairColorsImpl | Первые четыре слова аргумента `VT_UI4`. |
| InjectHairColorsImpl | Первые четыре слова аргумента `VT_UI4` для живого сборщика. |

Совпадения размера элемента недостаточно. Например, `VT_R4` с координатами
нельзя передавать вместо `VT_UI4` с цветами. При отсутствии исходного
материала результат равен `null`. Для записи цветов и координат результатом
служит `VARIANT` с `BSTR`. Получатель вызывает `VariantClear`, затем
освобождает внешний блок через `FreeHGlobal`. В точке входа Mono та же
строка передаётся как `LPWStr`.

У `SimBuilderGetBoneDeltaImpl` [выходные векторы](SimBuilder.md) имеют
одинаковый порядок в обоих вызовах. Исходный символ упаковывает имя
кости в такой же `VARIANT`. Некорректные дескриптор или индекс сохраняют
переданные значения выходных полей.

## Слои татуировки

Свойства читаются в корне материала. `ExtractEnabledLayerIndices`
проверяет пять слоёв с номерами от 1 до 5. Для включённых слоёв
выдаёт индексы от 0 до 4, для пустого списка — `null`.
`ExtractTattooColors` подставляет переданный номер в имя свойства
без сдвига. Каналы идут в порядке R, G, B, A до первого явно
выключенного. Отсутствующий флаг означает включённый канал,
отсутствующий цвет даёт нулевое слово.

`InjectTattooColors` принимает от одного до четырёх слов и заменяет
существующие каналы с начала списка. Пустой массив даёт `null`.
Для массива длиннее четырёх слов OpenHood возвращает `null`, так как
у формата всего четыре имени канала. `ExtractTattooOpacity` и
`InjectTattooOpacity` работают со всем 32-битным множителем цвета
`ColorAlphaMultiply`. Запись сериализует материал с новым порядком
идентификаторов, сохраняя вложенные узоры.

`ExtractTattooDimensions` в основном режиме возвращает четыре координаты
верхнего левого и нижнего правого углов. Без первой пары весь результат
нулевой. В послойном режиме возвращает 20 значений для пяти слоёв,
заполняя отсутствующие пары нулями независимо. `InjectTattooDimensions`
берёт полные четвёрки от начала массива и обновляет существующие
координаты со слоя 1. Меньше четырёх значений дают `null`.

`DesignPresetMergeTattooTemplates` требует основу и первый шаблон.
До первого `null` каждый шаблон отдаёт маску и четыре цвета своего
первого слоя в очередной слой основы. В основе включается этот слой.
`DesignPresetExtractTattooTemplate` копирует маску и цвета указанного
слоя в первый слой основы. Границы и общий множитель цвета сохраняются.
Обе операции заменяют только имеющиеся свойства.

`GetTattooTemplateIndex` ищет совпадение маски первого слоя шаблона
со слоями 1–5 композиции, независимо от включения. При запросе сверки
цветов нужны также все четыре пары цветовых значений. Результат — номер
первого совпадения, −1 при отсутствии или 0 при нулевом аргументе-строке.

`CompareCompositeTattooPresets` требует обе строки и пять пар флагов
включения. Сравнивает общий множитель цвета, а у включённых слоёв
также полные ключи масок и обе пары координат. Допуск по каждой
координате равен 1/512 включительно. В 1.67.2 обе выборки цветов
отдельного слоя идут из первого материала. Поэтому различие только
в этих цветах на результат не влияет. Для отсутствующего общего
множителя OpenHood берёт ноль, как при отдельном чтении непрозрачности.

## Цвета волос

`CASUtils_ExtractHairColorImpl` получает строку UTF-16 с XML пресета.
Нулевой указатель даёт `null`. Для переданной строки результат содержит
четыре `UInt32` в следующем порядке.

| Индекс | Ключ в материале |
| --- | --- |
| 0 | `Diffuse Color` |
| 1 | `Highlight Color` |
| 2 | `Root Color` |
| 3 | `Tip Color` |

Поиск учитывает регистр и использует только свойства основного материала.
Одноимённые свойства вложенных `pattern` пропускаются. При повторах выбирается
первая запись после сортировки по беззнаковому идентификатору значения.
Движок копирует первые четыре байта типизированного значения. Для четвёрки
компонентов RGBA это слово `0xAARRGGBB`. Каждый компонент умножается на
255 и округляется до ближайшего целого, при равенстве — до чётного.
Для числа возвращаются биты `float32`, для ключа ресурса — младшие
32 бита экземпляра.

Если материал не прочитан, ключ отсутствует или значение короче четырёх
байт, в исходной версии 1.67.2 место соответствующего слова остаётся
незаписанным. OpenHood возвращает в таком месте ноль и сохраняет все
прочитанные каналы. Привязка Mono копирует четыре слова из блока со
счётчиком и освобождает его.

По метаданным ScriptCore.dll и локальному разбору клиента 1.67.2,
отдельный экспорт с исходным именем принимает ту же строку LPWStr
и возвращает эти четыре слова в одномерном `SAFEARRAY` типа `VT_UI4`
с нижней границей ноль. Срок жизни этого массива определяет вызывающая
сторона. Обе привязки используют один разбор XML.

### Брови и независимая замена цветов

`ExtractEyebrowColorImpl` читает одно свойство `Tint Color` и возвращает
массив из одного слова. Для отсутствующего значения используется та же
политика, что у волос. `InjectEyebrowColorImpl` требует живой конструктор
и существующее свойство. Совпавший цвет сохраняет исходный текст,
изменённый применяется к переданной части вместе с новым пресетом.

`DesignPresetReplaceHairColorsImpl` работает только со строкой и первыми
четырьмя словами массива. При отсутствии отличий возвращает исходный
текст. Если после первого изменения очередной канал отсутствует, дальнейшие
замены прекращаются, уже изменённые свойства входят в результат. Команда
не применяет материал к части конструктора.

### Перекраска части

`CASUtils_InjectHairColorsImpl` принимает дескриптор активного сборщика,
полную запись части CAS, исходную строку и массив из четырёх или более
слов. При отсутствии строки, недействительном дескрипторе или коротком
массиве результат равен `null`. Учитываются только первые четыре слова
в порядке из таблицы выше.

В метаданных у массива задан `SafeArray` без явного подтипа. Элементы
`System.UInt32[]` задают тип `VT_UI4`. Исходная точка входа заимствует
массив до копирования четырёх цветов, затем снимает блокировку до сборки
материала. Имя для Mono принимает цвета в буфере со счётчиком и возвращает
`LPWStr`. Исходная точка входа возвращает `VARIANT` с `BSTR`.

До первого отличия сравниваются найденные значения основного материала.
Если все найденные цвета совпали, исходная строка возвращается как есть.
При первом отличии заменяются этот канал и все последующие. Для каждой
такой записи должно найтись свойство с тем же именем. При отсутствии
свойства замена прерывается с результатом `null`. Новый цвет получает
собственный идентификатор значения, по которому выбирается место записи
при сериализации XML.

Движок [собирает материал части](ApplyPresetToPart.md) с новыми цветами.
Если сборка не удалась, возвращается `null`. При успехе скрипт получает
строку обновлённого дизайна. Назначение самой строки части остаётся
отдельной операцией сборщика.
