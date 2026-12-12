# ScriptCore.World

## Визуальное состояние пикапа

В сохранении Aurora Skies `CarPickup2door` с GUID `880F00E084405650`
привязан к `880F00E0844054F0`. Дочерних объектов у него нет. Установка
разрешает его OBJD `319E4F1D:00000000:0000000000000576`; каталог допускает
снег. Его сохранённый VisualState содержит нулевой хеш геометрии и белый ARGB.
В PostLoad игра вызывает три операции в следующем порядке.

| Операция TS3W Steam 1.67.2 | Действие |
| --- | --- |
| `World_ObjectPropagateFade(guid,1)`, VA `78CD60` | Изменяет бит `400` в VisualState. При изменении событие `1E` переходит в сообщение сцены `07A02860`. По GUID обработчик `6FFEF0` меняет флаг распространения затухания модели. |
| `World_ObjectRemoveVisualOverride(guid,8)`, VA `78D230` | При наличии VisualState возвращает единицу. Событие `24` передаёт селектор слоя и признак удаления. В сцене ветвь `6FF2B9` удаляет свойство `0D646E03` и обновляет привязки материалов. |
| `World_SetObjectSnowImpl(guid,0)`, VA `78A580` | Устанавливает блокирующий бит причины 2. Загрузчик VisualState читает причину 3 из бита 13 вторичных флагов OBJD. Привязка к родителю переносит его итоговый запрет в причину 1. При переходе суммарного запрета сцена Seasons обновляет свойства `7BFEF7DB` и `38DD71A4`. Компоненты Sim и Effect исключены из рассылки. |

OpenHood применяет изменения к состоянию модели, включая выборочное удаление
указанного слоя. Удаление слоя 9 сохраняет диагностику.

Флаг распространения затухания TS3W хранит только в VisualState самого
объекта (VA `0x95F480`). Сообщение сцены (VA `0x95F910`) несёт биты
`200` и `400` этого объекта, а к дочерним привязкам затухание применяет
сцена. Поэтому вызов у объекта с детьми меняет только его флаг.

`World_ObjectSetNeverFade(guid, флаг)` (VA `0x78CD20`) устроен так же. При
наличии VisualState он переключает в нём бит `200` (VA `0x95F4D0`). Событие
`1E` порождает то же сообщение сцены: бит `200` даёт в нём значение 1, бит
`400` значение 2. Обработчик сцены (VA `0x6FFEF0`, `0x6FD430`) хранит у модели
распространение затухания в бите `10`, а запрет затухания в бите `20` байта
`+0x208`. При смене запрета сцена пересчитывает прозрачность модели. Загрузчик
VisualState маской `FFE8991B` сбрасывает оба бита, поэтому после загрузки они
равны нулю. OpenHood хранит флаг в VisualState и состоянии отрисовки модели.
Вызов для объекта без VisualState ничего не меняет.

`World_WallExistsBetweenImpl(участок, LotLocation, LotLocation)` (VA `0x785A60`)
ищет участок по идентификатору (`0xC62D40`). Без участка ответ false. Затем он
проводит отрезок между центрами клеток (x + 0.5, z + 0.5) и проверяет стены
пятого из шести графов стен участка. Загрузчик `0xB4A93E` читает его из
ресурса `312E7545` с группой `2E7B1E`. Проверка `0xC41FD0` учитывает только
стены, у которых первая вершина лежит на уровне первой клетки. Сначала
сравниваются ограничивающие прямоугольники с включёнными границами. Затем
концы стены должны лежать по разные стороны прямой запроса или на ней, а оба
конца запроса строго по разные стороны прямой стены. `StaircaseSpiral` так
выбирает выход для больших собак.

`World_IsObjectOnScreenImpl(guid)` (VA `0x78AAB0`) берёт активный вид сцены
(`0x96B850`). Без вида или без объекта ответ false. Иначе к центру объекта
прибавляется смещение и радиус его ограничивающей сферы (`0x68BBB0`), и сфера
проверяется против плоскостей пирамиды видимости (`0x68D130`). Во время
`InitObjects` камера ещё не поставлена на сохранённую позицию: это делает
`Camera.RestorePersistedState` уже после загрузки объектов. Поэтому OpenHood до
этого вызова отвечает false. Я исхожу из того, что камера до восстановления не
смотрит на сохранённый мир. Пирамида видимости после восстановления камеры не
моделируется, и такой вызов отмечается как нереализованный. На P01 запрос
приходит от Sim `880F00E09466D5A0` (#12599).

Снег дочерним объектам передаётся явно. Если меняется суммарный запрет
(маска `1E0000`), функция VA `0x95FCF0` обходит объекты в слотах и
ставит каждому с VisualState причину 1 по новому суммарному запрету
родителя (VA `0x960E70`). Изменение запрета ребёнка рекурсивно доходит до
его детей. Объекты с компонентом Sim или Effect не рассылают ни сообщений
сцены, ни изменений детям. OpenHood перед передачей восстанавливает у
ребёнка причину 3 из его OBJD. Прогон реального сохранения прошёл пикап и достиг
гаражных ворот (объект №307). Сравнение изображений не проводилось.

## Материал мэрии и очередь сцены

В сохранении Aurora Skies у City Hall `2A9E0050B9D0A980` исходный
материал Model равен `2EA8FB98` (Default), геометрическое состояние
VisualState равно 0, а ARGB равно `FFFFFFFF`. Источник — запись
OBJN `4D1A5589:00000000:AE660050496908D0`, смещение 376.
Загрузчики Steam 1.67.2 читают эти поля по VA `0x94C476`, `0x95F379`
и `0x95F3A4`.

Из PostLoad приходит `World_ObjectSetMaterial(guid,"Default",0,true)`.
Обработчик `0x78CA60` проверяет Model, обновляет VisualState, затем
сравнивает хеш имени с Model. Для этого объекта повторный выбор MATD
не требуется. Флаг true запускает переход даже при совпадающем хеше.
Имя хешируется FNV-1 32 по UTF-16 после `towlower`. OpenHood проверяет
ASCII-имена, а прочие оставляет в отчёте неподдержанных операций.

Обработчик Model переводит событие `0x1B` в сообщение сцены
`5E7CA288`. Функция `0x593E60` копирует его в очередь производителя.
Обновление сцены `0x6E3620` сначала вызывает обработку сообщений
(`0x5937B0`, обмен двух буферов и обход FIFO), затем обновление переходов
(`0x701270`). Для reset-перехода начальный вес равен нулю, минимальная
длительность равна 0,01 с. Доля времени ограничена диапазоном [0,1].
При доле от 0,98 применяется целевой вес. Обновление объекта `0x6FCBB0`
записывает вес и ставит привязанные элементы сцены в очередь обновления.
В OpenHood обработчик FIFO обновляет вес модели и ревизию состояния для
перерисовки по полному GUID. Сравнение кадров и привязка текущего
отдельного lot viewer к живому ScriptCore остаются открытыми.

`World_ObjectSetGeometryVisibilityState` пропускает null, нулевой хеш
и уже выбранное состояние. Для изменения именованной геометрии и выбора
другого MATD требуется применение к drawable. Эти случаи сохраняют
диагностику InitObjects.

`World_ObjectSetOpacity(id, opacity, duration)` (`0x78CC60`) находит объект
и его VisualState и вызывает `0x95F580(opacity, duration, 0.0, false)`.
Прозрачность квантуется в старший байт ARGB, RGB сохраняется. Если ARGB не
изменился и флаг принуждения снят, ничего не происходит. Иначе VisualState
записывает новый ARGB и рассылает компонентам объекта событие `0x1A`
(`0x936C90`). Событие принимают только три компонента: Model (`0x94A620`),
Sim (`0x950910`) и Tree (`0x95B9A0`), регистрация в `0x936BC0`. Все три лишь
передают его в `0x960870`. Тот ставит в очередь сцены сообщение `048A2325`
с GUID модели и 16 байтами данных: длительность, флаг принуждения, начальный
ARGB (RGB с альфой третьего аргумента, здесь 0) и целевой ARGB. На
симуляцию прозрачность не влияет. OpenHood кладёт это сообщение в ту же
очередь сцены, а обработчик FIFO сохраняет его в состоянии модели для
отрисовки. Как сцена интерполирует прозрачность, пока не восстановлено.

| Метод | Сигнатура |
| --- | --- |
| World_RegisterCallbackMethodImpl | void(uint32, string, string) |
| World_RegisterCallbackDelegateImpl | void(uint32, System.Delegate) |
| World_GetTerrainHeightImpl | float32(float32, float32, bool) |
| World_LotSetTerrainHeightImpl | void(uint64, float32, float32, float32) |
| World_GetSeaLevelImpl | float32() |
| World_GetPondLevelImpl | bool(float32, float32, float32&amp;) |
| World_GetLevelHeightImpl | float32(float32, float32, int32) |
| World_ResourceExistsImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_GetTerrainTypeImpl | int32(float32, float32, int32) |
| World_GetTerrainSurfaceTypeImpl | int32(float32, float32, int32) |
| World_AddObjectToObjectManagerImpl | void(uint64) |
| World_AddObjectToObjectManagersImpl | bool(uint64, uint64, Sims3.SimIFace.Vector3, int32, Sims3.SimIFace.Vector3, uint32) |
| World_RemoveObjectFromObjectManagerImpl | void(uint64) |
| World_MoveObjectToObjectManager | void(uint64, uint64) |
| World_AddObjectToSceneImpl | void(uint64) |
| World_GetManagerIdForObject | uint64(uint64) |
| World_GetGlobalObjectManagerId | uint64() |
| World_GetTerrainExtentsImpl | Sims3.SimIFace.Rect() |
| World_GetObjectScreenSpacePosImpl | bool(uint64, float32, float32, float32, Sims3.SimIFace.Vector2&amp;) |
| World_GetScreenSpacePosImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2&amp;) |
| World_LightSetDimmerImpl | void(uint64, float32) |
| World_LightGetDimmerImpl | float32(uint64) |
| World_LightSetColorImpl | void(uint64, float32, float32, float32) |
| World_BurninateWindowImpl | void(uint64) |
| World_ScratchObjectImpl | void(uint64, bool) |
| World_SetObjectSnowImpl | void(uint64, bool) |
| World_HasObjectSnowImpl | bool(uint64, bool) |
| World_LotChangeDisplayLevelImpl | void(uint64, bool) |
| World_LotSetDisplayLevelImpl | void(uint64, int32) |
| World_LotSetVisibilityImpl | void(uint64, bool, bool) |
| World_LotUpdateVisibilityImpl | void(uint64) |
| World_LotShowRoofImpl | void(uint64, bool) |
| World_LotRoofVisibleImpl | bool(uint64) |
| World_LotRoofUpImpl | void(uint64) |
| World_LotDoAutoRoofImpl | void(uint64) |
| World_LotSetAutoRoofStyleImpl | void(uint64, Sims3.SimIFace.ResourceKey) |
| World_LotGetAutoRoofStyleImpl | Sims3.SimIFace.ResourceKey(uint64) |
| World_LotRemoveAllRoofsImpl | void(uint64) |
| World_LotIsEmptyImpl | bool(uint64) |
| World_LotSetForceDoorVisibilityCheckImpl | void(uint64, bool) |
| World_DoesFoundationExistOnLotImpl | bool(uint64) |
| World_IsDeckFoundationAtLotLocImpl | bool(uint64, float32, float32, int32) |
| World_LotSetHighlightColorImpl | void(uint64, float32, float32, float32) |
| World_AreHolidayHouseLightsEnabledImpl | bool(uint64) |
| World_LotSetHolidayHouseLightsImpl | void(uint64, bool, bool, uint16, float32, float32, float32) |
| World_LotGetDefaultAutoRoofStyleImpl | Sims3.SimIFace.ResourceKey(uint64) |
| World_LotGetIsAutoRoofEnabledImpl | bool(uint64) |
| World_LotAreRoofChangesAllowedImpl | bool(uint64) |
| World_TreesWithinRadialRangeImpl | uint32(uint64, Sims3.SimIFace.Vector3, float32) |
| World_LotClusterTreesImpl | void(uint64, bool) |
| World_BulldozeLotImpl | void(uint64, bool, bool) |
| World_ChimneyCapObjectFromFireplaceObjectImpl | uint64(uint64, uint64) |
| World_FireplaceObjectFromChimneyObjectImpl | uint64(uint64, uint64) |
| World_LotGetDisplayLevelInfoImpl | Sims3.SimIFace.LotDisplayLevelInfo(uint64) |
| World_LotGetCornersImpl | Sims3.SimIFace.LotCorners(uint64) |
| World_LotGetWorldToLotTransformImpl | Sims3.SimIFace.Matrix44(uint64) |
| World_LotGetPtInsideImpl | Sims3.SimIFace.Vector3(uint64) |
| World_SetActiveLotImpl | void(uint64) |
| World_SetFocusLotImpl | void(uint64) |
| World_SetWallCutawayFocusPosImpl | void(Sims3.SimIFace.Vector3) |
| World_GetUpdateLightRigsImpl | bool() |
| World_SetUpdateLightRigsImpl | void(bool) |
| World_EnableCustomLightRiggingImpl | void(bool) |
| World_SetStartTime | void(int64) |
| World_SetAdvancedTime | void(int64) |
| World_IsObjectOnScreenImpl | bool(uint64) |
| World_EnableInGameAdsImpl | void(bool) |
| World_SetTestingCheatsEnabledImpl | void(bool) |
| World_EnableBuyDebugModeImpl | void(bool) |
| World_RestrictBuildBuyInBuildingsImpl | void(bool) |
| World_LoadHeightMapRelatedDataImpl | void(bool) |
| World_UnloadHeightMapRelatedDataImpl | void(bool) |
| World_BuildRoutingDataImpl | void() |
| World_HasAnyRoofAtPosImpl | bool(Sims3.SimIFace.Vector3) |
| World_HasAnyRoofOrFloorAbovePosImpl | bool(Sims3.SimIFace.Vector3) |
| World_HasAnyRoofImpl | bool(uint64) |
| World_HasAnyRoofWithAdjustableSlopeImpl | bool(uint64) |
| World_CanSeeSkyFromPosImpl | bool(Sims3.SimIFace.Vector3) |
| World_IsPosInsideGreenhouseImpl | bool(Sims3.SimIFace.Vector3) |
| World_GetObjectTombRoomIdImpl | int16(uint64) |
| World_GetRoomIdAtPosImpl | int16(Sims3.SimIFace.Vector3, int32) |
| World_GetRoomIdAtPosOnLotImpl | int16(uint64, Sims3.SimIFace.Vector3, int32) |
| World_SetImposterMode | void(bool) |
| World_SetMapViewActiveLotMode | void(bool) |
| World_RegenImposter | void(uint64) |
| World_LotSnowUpdate | void(uint64) |
| World_TestIfObjectsIntersect | bool(uint64, uint64, Sims3.SimIFace.Matrix44&amp;) |
| World_TestObjectPlacementP | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;) |
| World_TestObjectPlacementPE | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_TestObjectPlacementPQ | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_TestObjectPlacementPQI | bool(uint64, uint32, uint64[], Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_TestObjectPlacementPQE | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_TestObjectPlacementPQEI | bool(uint64, uint32, uint64[], Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_FindGoodLocation | bool(uint64, Sims3.SimIFace.Vector3, int32, int32, uint32, uint32, int32, int32, System.Delegate, uint64[], Sims3.SimIFace.Vector3&amp;, float32&amp;, bool, int32, float32) |
| World_FindGoodLocationAtCustomDepth | bool(uint64, Sims3.SimIFace.Vector3, int32, int32, uint32, uint32, int32, int32, System.Delegate, uint64[], float32, float32, Sims3.SimIFace.Vector3&amp;, float32&amp;, bool, int32, float32) |
| World_FindPlaceOnRoad | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_FindPlacesOnRoad | bool(uint64, uint64[], Sims3.SimIFace.Vector3&amp;, uint32, uint32, float32, float32[]&amp;, float32[]&amp;) |
| World_FindPlaceOnRoadOffScreen | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, float32, float32[]&amp;, float32[]&amp;) |
| World_FindPointsOnRoofs | bool(uint64, uint32, float32[]&amp;) |
| World_FindPointsOnRoofsAbove | bool(uint64, float32[]&amp;, float32[]&amp;) |
| World_FindPondRepresentativePositions | bool(uint64, float32[]&amp;) |
| World_GetAllPondIds | bool(uint64, uint32[]&amp;) |
| World_GetPondInfo | bool(uint32, uint64, Sims3.SimIFace.PondInfo&amp;) |
| World_GetPondAtPoint | uint32(uint64, Sims3.SimIFace.Vector3) |
| World_GetNumPonds | uint32(uint64) |
| World_FindPlaceOutsideLot | bool(uint64, uint32&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_IsSimNearShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;) |
| World_FindPlacesOnShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, bool, float32[]&amp;, float32[]&amp;) |
| World_FindPlacesToDisembarkOnShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, float32[]&amp;, float32[]&amp;) |
| World_FindGoodLocationForSpecialLotObject | bool(uint64, uint64, uint64, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_PickWallAtWindowPoint | bool(int32, int32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_PickFloorAtWindowPoint | bool(int32, int32, Sims3.SimIFace.Vector3&amp;) |
| World_ArePointsConnectedByLand | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| World_ArePointsInSameBodyOfWater | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| World_GetLotLocationImpl | uint64(Sims3.SimIFace.Vector3, Sims3.SimIFace.LotLocation&amp;, Sims3.SimIFace.eRoomDefinition) |
| World_GetLotLocationAtFloorImpl | uint64(Sims3.SimIFace.Vector3, Sims3.SimIFace.LotLocation&amp;, Sims3.SimIFace.eRoomDefinition) |
| World_IsPositionOutsideImpl | bool(Sims3.SimIFace.Vector3) |
| World_IsOnRoofImpl | bool(uint64) |
| World_GetRoomIdImpl | int16(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.eRoomDefinition) |
| World_GetWorldPositionImpl | void(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.Vector3&amp;) |
| World_GetObjectsImpl | uint64[](uint64, Sims3.SimIFace.LotLocation) |
| World_GetObjectCountImpl | uint32(uint64, Sims3.SimIFace.LotLocation) |
| World_ObjectGetProductKey | Sims3.SimIFace.ResourceKey(uint64) |
| World_ObjectSetModel | void(uint64, string, uint32) |
| World_ObjectSetModelKey | void(uint64, Sims3.SimIFace.ResourceKey) |
| World_ObjectPreloadMaterial | void(uint64, string) |
| World_ObjectSetMaterial | void(uint64, string, float32, bool) |
| World_ObjectSetGeometryVisibilityState | void(uint64, string) |
| World_ObjectSetCustomLightRig | void(uint64, string) |
| World_ObjectSetOpacity | void(uint64, float32, float32) |
| World_ObjectSetOpacityTransition | void(uint64, float32, float32, float32) |
| World_ObjectSetNeverFade | void(uint64, bool) |
| World_ObjectPropagateFade | void(uint64, bool) |
| World_ObjectSetDoNotDrawModel | void(uint64, bool) |
| World_ObjectSetColorTint | void(uint64, float32, float32, float32, float32) |
| World_ObjectSetColorTintTransition | void(uint64, float32, float32, float32, float32, float32, float32, float32) |
| World_ObjectSetGhostState | void(uint64, uint32, uint32) |
| World_ObjectSetSculptureType | void(uint64, uint32) |
| World_ObjectSetVisualOverride | bool(uint64, uint32, float32[]) |
| World_ObjectRemoveVisualOverride | bool(uint64, uint32) |
| World_ObjectSetCurrentLotFlag | void(uint64, bool) |
| World_ObjectDetachAutoDestroyEffects | void(uint64, bool) |
| World_ObjectSetElevationOffset | void(uint64, float32) |
| World_ObjectGetElevationOffset | float32(uint64) |
| World_ObjectSetHiddenFlags | void(uint64, uint32) |
| World_ObjectSetHiddenFlagsWithWorldFootprint | void(uint64, uint32) |
| World_ObjectGetHiddenFlags | uint32(uint64) |
| World_ObjectResetParentVisibilityFlags | void(uint64) |
| World_ObjectResetBindPoseWithRotation | void(uint64) |
| World_ObjectResetBindPose | void(uint64) |
| World_ObjectEnableFootprint | bool(uint64, uint32, bool) |
| World_ObjectIsFootprintEnabled | bool(uint64, uint32) |
| World_ObjectResetFootprintState | bool(uint64) |
| World_ObjectGetFootprintExtents | bool(uint64, uint32, Sims3.SimIFace.Vector2&amp;, Sims3.SimIFace.Vector2&amp;, int8&amp;) |
| World_ObjectFootprintContainsPoint | bool(uint64, uint32, Sims3.SimIFace.Vector3) |
| World_ObjectFootprintContainsPoints | bool(uint64, uint32, uint64[], int32[]&amp;) |
| World_ObjectGetFootprintNameHashes | uint32[](uint64) |
| World_ObjectSetPosition | void(uint64, Sims3.SimIFace.Vector3, int32) |
| World_ObjectSetPlacementMode | void(uint64, uint32) |
| World_ObjectGetPlacementMode | uint32(uint64) |
| World_ObjectCanBeMovedUpAndDownOnWall | bool(uint64) |
| World_ObjectSetFogAreaEffect | void(uint64, float32, float32, float32, float32, float32, float32) |
| World_ObjectPlayVideo | uint32(uint64, string, bool, uint32) |
| World_ObjectPlayVideoFromKey | uint32(uint64, Sims3.SimIFace.ResourceKey, bool) |
| World_ObjectStopVideo | void(uint64) |
| World_ObjectSetPainting | void(uint64, Sims3.SimIFace.ResourceKey, uint32) |
| World_StairsGetProductInformation | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.ResourceKey&amp;, Sims3.SimIFace.ResourceKey&amp;) |
| World_SetRoomMarkerSeed | void(uint64, uint32) |
| World_ClearRoomMarkerSeed | void(uint64, uint32) |
| World_SetRoomStrobeDelay | void(uint64, int32, float32) |
| World_StairsGetFloorCoverExtents | void(Sims3.SimIFace.ObjectGuid, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_FogOfExplorationSetFadeTime | void(float32) |
| World_CapturePhoto | void(uint32, Sims3.SimIFace.ObjectGuid[], System.Delegate) |
| World_CaptureSceneForMemoryOrPicture | void(uint32, uint32, uint32, uint32, uint32, uint32, bool, System.Delegate) |
| World_SetIsPaintingTextureInUse | void(Sims3.SimIFace.ResourceKey, bool, bool) |
| World_CaptureMeshForSculpture | void(uint64, System.Delegate) |
| World_DeleteSculptureMesh | void(Sims3.SimIFace.ResourceKey) |
| World_DeleteTravelDBResource | bool(Sims3.SimIFace.ResourceKey) |
| World_GetSunriseTime | float32() |
| World_GetSunsetTime | float32() |
| World_HandToolAttach | bool(uint64, bool) |
| World_HandToolDetach | uint64() |
| World_HandToolGetObjectHeld | uint64() |
| World_HandToolHide | bool() |
| World_HandToolShow | bool() |
| World_ObjectDesigner_SetObjectImpl | bool(uint64) |
| World_ObjectDesigner_SetCASPartImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_SetPatternImpl | bool(Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_SetBuildBuyProductImpl | bool(uint32, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_IsProcessingImpl | bool() |
| World_ObjectDesigner_SetNewCompositorImpl | void(uint32, uint8[]) |
| World_ObjectDesigner_GetCompositorPreviewImageImpl | uint32(uint32) |
| World_ObjectDesigner_GetPatternKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| World_ObjectDesigner_SetNewPatternImpl | void(uint32, uint8[]) |
| World_ObjectDesigner_UpdateTextureImpl | void(uint32) |
| World_ObjectDesigner_SetThumbnailCompositorImpl | void(uint64, uint8[], uint8[]) |
| World_ObjectDesigner_SetHairSwatchCompositorImpl | void(uint8[]) |
| World_ObjectDesigner_IsHairSwatchCompositorValidImpl | bool() |
| World_ObjectDesigner_AreSharedCompositorsValidImpl | bool() |
| World_ObjectDesigner_ClearLargePatternThumbnailImpl | void() |
| World_ObjectDesigner_CreateLargePatternThumbnailImpl | void(uint64, uint64, uint8[]) |
| World_ObjectDesigner_GetPatternThumbnailImpl | uint32(uint64, uint64, uint8[]) |
| World_ObjectDesigner_GetHairSwatchThumbnailImpl | uint32(uint64, uint32, uint32, uint32, uint32) |
| World_ObjectDesigner_EndDesigningImpl | void(bool, string) |
| World_ObjectDesigner_GetCurrentObjectImpl | uint64() |
| World_ObjectDesigner_GetOriginalObjectImpl | uint64() |
| World_ObjectDesigner_GetCurrentPatternImpl | Sims3.SimIFace.ResourceKey() |
| World_ObjectDesigner_GetCurrentPatternTypeImpl | int32() |
| World_ObjectDesigner_GetDesignPresetCountImpl | uint32() |
| World_ObjectDesigner_GetDefaultPresetIdImpl | uint32() |
| World_ObjectDesigner_GetDesignPresetImpl | string(uint32) |
| World_ObjectDesigner_GetDesignPresetSubsortImpl | uint32(uint32) |
| World_ObjectDesigner_GetDesignPresetIndexFromIdImpl | uint32(uint32) |
| World_ObjectDesigner_GetDesignPresetIndexFromKeyAndIdImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| World_ObjectDesigner_GetDesignPresetIdFromIndexImpl | uint32(uint32) |
| World_ObjectDesigner_SetDesignPresetCompositorImpl | void(uint8[]) |
| World_ObjectDesigner_CreateDesignPresetThumbnailImpl | void(uint32, uint8[], uint8[]) |
| World_ObjectDesigner_GetDesignPresetThumbnailImpl | uint32(uint32) |
| World_ObjectDesigner_AddDesignPresetImpl | uint32(string, uint32) |
| World_ObjectDesigner_ShareDesignPresetImpl | bool(string, string, string, uint32, uint32) |
| World_ObjectDesigner_SaveCurrentPresetAsXmlImpl | bool(string, string) |
| World_ObjectDesigner_BuildExportImagesImpl | void() |
| World_ObjectDesigner_RemoveDesignPresetByIdImpl | bool(uint32) |
| World_ObjectDesigner_IsUserDesignPresetImpl | bool(uint32) |
| World_ObjectDesigner_GetPresetContentCategoryImpl | uint32(uint32) |
| World_ObjectDesigner_GetPresetContentCategoryFromKeyImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| World_WinAttachToObjImpl | void(uint32, uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2, bool, bool, bool) |
| World_ObjectDesigner_AddColorInfoPresetImpl | void(Sims3.SimIFace.ResourceKey, uint8[]) |
| World_ObjectDesigner_RemoveColorInfoPresetImpl | void(Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_IsUserColorInfoPresetImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_WinDetachFromObjImpl | void(uint32, bool, bool) |
| World_WinAttachToWorldPositionImpl | void(uint32, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2, bool, bool, bool, bool) |
| World_WinDetachFromWorldPositionImpl | void(uint32, bool, bool) |
| World_SetMapTagStickToScreenBoundsImpl | void(uint32, bool) |
| World_ForceMaptagTickImpl | void(uint32) |
| World_ObjectDesigner_GetObjectDesignPresetImpl | string(uint64) |
| World_ObjectDesigner_GetBuildBuyDesignPresetImpl | string(uint32, Sims3.SimIFace.Vector3) |
| World_ObjectDesigner_ClearObjectDesignPresetImpl | void(uint64) |
| World_ObjectDesigner_SetPresetInfoImpl | void(uint64, string) |
| World_GetInformationAboutRoomImpl | Sims3.SimIFace.RoomInfo(uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetPercentageOfWallsCoveredImpl | float32(uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetLotType | int32(uint64) |
| World_SetLotType | void(uint64, int32) |
| World_GetResidentialLotSubType | uint32(uint64) |
| World_SetResidentialLotSubType | void(uint64, uint32) |
| World_GetCommercialLotSubType | uint32(uint64) |
| World_SetCommercialLotSubType | void(uint64, uint32) |
| World_GetLotAdditionalPropertyValue | float32(uint64) |
| World_GetLotBeautifulVistaBuf | float32(uint64) |
| World_GetHighestPointOnLot | float32(uint64) |
| World_GetLotIsPartiallyInSea | bool(uint64) |
| World_GetLotBuildBuyEnabledFlag | bool(uint64) |
| World_SetLotBuildBuyEnabledFlag | void(uint64, bool) |
| World_SetUnchartedLot | void(uint64, float32) |
| World_MarkLotWorthDirty | void(uint64) |
| World_GetLotWorth | int32(uint64) |
| World_GetUnfurnishedLotWorth | int32(uint64) |
| World_GetEmptyLotWorth | int32(uint64) |
| World_GetWorldNameKey | string() |
| World_GetWorldFileName | string() |
| World_GetLotName | string(uint64) |
| World_GetLotNameKey | string(uint64) |
| World_GetLotDescription | string(uint64) |
| World_GetLotDescriptionKey | string(uint64) |
| World_GetLotAddress | string(uint64) |
| World_GetLotAddressKey | string(uint64) |
| World_SetLotName | void(uint64, string) |
| World_SetLotDescription | void(uint64, string) |
| World_GetLotSaveFileName | native int(uint64) |
| World_GetObjectScreenCoverageData | uint64[]() |
| World_EnableObjectScreenCoverage | void(uint32) |
| World_ForceVisibilityForPicture | void(bool) |
| World_GetGameObjTuningDataImpl | uint8[](uint64) |
| World_SetGameObjTuningDataImpl | void(uint64, uint8[]) |
| World_GetDoorRoomsImpl | int32[](uint64, Sims3.SimIFace.eRoomDefinition) |
| World_DropLeavesFromTreesImpl | void(uint64, float32) |
| World_DecayLeavesImpl | void(uint64, float32) |
| World_SetFloorFeaturesImpl | void(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags, bool, uint16) |
| World_GetFloorFeatureMaskImpl | uint16(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags) |
| World_HasFloorFeaturesImpl | bool(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_HasFloorFeaturesWorldPosImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_GetTilesWithFloorFeaturesImpl | uint64[](uint64, Sims3.SimIFace.eRoomDefinition, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_HasSolidFloorImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_GetFloorSurfaceTypeImpl | string(uint64, Sims3.SimIFace.Vector3) |
| World_ChangeStairStateImpl | void(uint64, uint64, bool) |
| World_HasBasementImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_HasPoolImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_HasDiagonalWallImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_WallExistsBetweenImpl | bool(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.LotLocation) |
| World_WallExistsBetweenPointsImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, int32) |
| World_IsLiveDraggingEnabledImpl | bool(uint64) |
| World_StaysAfterEvictImpl | bool(uint64) |
| World_CanSeeObjectImpl | bool(Sims3.SimIFace.Vector3, uint64, bool) |
| World_CanSeePointImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint64) |
| World_IsEditInGameFromWBModeImpl | bool() |
| World_ExportInfoImpl | void() |
| World_GetCatalogRefundRateImpl | float32() |
| World_DesignModeSwap_CreateImpl | uint32() |
| World_DesignModeSwap_ReleaseImpl | void(uint32) |
| World_DesignModeSwap_GetPatternKeyImpl | Sims3.SimIFace.ResourceKey(uint32, uint32) |
| World_DesignModeSwap_SetSourceObjectImpl | bool(uint32, uint64) |
| World_DesignModeSwap_SetFloodImpl | bool(uint32, bool) |
| World_DesignModeSwap_SetSourceBuildBuyImpl | bool(uint32, uint32, Sims3.SimIFace.Vector3) |
| World_DesignModeSwap_ClearOldCompositorsImpl | void(uint32) |
| World_DesignModeSwap_SetNewCompositorImpl | bool(uint32, uint32, uint8[]) |
| World_DesignModeSwap_SetNewPatternImpl | bool(uint32, uint32, uint8[]) |
| World_DesignModeSwap_SetSubsortImpl | void(uint32, uint32) |
| World_DesignModeSwap_StartMaterialBuildImpl | bool(uint32, string) |
| World_DesignModeSwap_IsMaterialBuiltImpl | bool(uint32) |
| World_DesignModeSwap_ApplyToObjectImpl | void(uint32) |
| World_DesignModeSwap_DisableSubmitOfUndoableImpl | void(uint32, bool) |
| World_ReplaceUndoableObjectImpl | void(uint64, uint64) |
| World_IsSimRoutableImpl | bool(float32, float32) |
| World_IsCameraRoutableImpl | bool(float32, float32) |
| World_LotWasRefreshedImpl | bool(uint64) |
| World_SetObjectHighlightImpl | void(uint64, bool) |
| World_SetWallCutoutStateForObjectImpl | void(uint64, bool) |
| World_SetFloorCutoutStateForObjectImpl | void(uint64, bool) |
| World_DoorLockStateChangedImpl | void(uint64, bool) |
| World_WaitForDetailedLots | void(System.Delegate, uint64, uint32) |
| World_SetPagodaRoofCurveChoiceImpl | void(uint32) |
| World_GetPagodaRoofCurveChoiceImpl | uint32() |
| World_SetRoofSlopeAngleImpl | void(uint32) |
| World_GetRoofSlopeAngleImpl | uint32() |
| World_HasRoofsWhoseSlopesCantBeChangedImpl | bool() |
| World_HasPagodaRoofsImpl | bool() |
| World_RebuildLotCompositorsImpl | void(uint64) |
| World_GetLotMainEntranceLocationImpl | bool(uint64, Sims3.SimIFace.Vector3&amp;) |
| World_GetLotFrontDoorImpl | uint64(uint64, uint32) |
| World_SetLotFrontDoorImpl | bool(uint64, uint64, uint32) |
| World_LotSetEntranceByTargetPointImpl | void(uint64, bool, Sims3.SimIFace.Vector3) |
| World_LotIsEntranceFromTargetPointImpl | bool(uint64) |
| World_LotGetEntraceTargetPointImpl | Sims3.SimIFace.Vector3(uint64) |
| World_GetConnectedRoomsImpl | int32[](uint64, int32, int32) |
| World_GetInsideRoomsAtLevelImpl | int32[](uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetPoolRoomsImpl | int32[](uint64) |
| World_IsInPoolImpl | bool(Sims3.SimIFace.Vector3) |
| World_GetPoolObjectIdForPoolBelowPositionImpl | uint64(Sims3.SimIFace.Vector3) |
| World_IsOnPlatformImpl | bool(Sims3.SimIFace.Vector3) |
| World_LotSetDetailPriority | void(uint64, Sims3.SimIFace.LotDetailPriority) |
| World_IsSimOnHill | bool(uint64) |
| World_SetIsSimInPool | void(uint64, bool, float32) |
| World_GetNearestSwimmingPoint | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_FindNearbyPointToSwimTo | bool(Sims3.SimIFace.Vector3, float32, float32, Sims3.SimIFace.Vector3&amp;) |
| World_UpdateMoodStateImpl | void(uint32, bool, float32, float32, float32, int32) |
| World_SetDarkLotRendering | void(uint64, bool) |
| World_IsDarkLotRenderingEnabled | bool(uint64) |
| World_RandomizeCloudinessImmediately | void(float32) |
| World_SetMoonCycleImpl | void(int32) |
| World_SetMoonPhaseImpl | void(int32) |
| World_ForceMoonCycleImpl | void(int32) |
| World_ForceMoonPhaseImpl | void(int32) |
| World_GetMoonCycleImpl | int32() |
| World_GetMoonPhaseImpl | int32() |
| World_GetNumDaysUntilFullMoonImpl | int32() |
| World_SetLightingValuesImpl | void(int32) |
| World_HasAnySnowAtPoint | bool(Sims3.SimIFace.Vector3) |
| World_SetVisualOverrideImpl | void(uint32) |
| World_LoadTickImpl | void() |
| World_GetRainPuddlesOnLotImpl | bool(uint64, float32[]&amp;) |
| World_HasAnyValidRainPuddlesOnLotImpl | bool(uint64) |
| World_CreateHouseboatLotImpl | uint64(uint32, uint32, uint32, uint32) |
| World_DeleteHouseboatLotImpl | bool(uint64) |
| World_IsHouseboatLotImpl | bool(uint64) |
| World_ParentLotToHouseboatImpl | void(uint64, uint64) |
| World_GetHouseboatParentImpl | Sims3.SimIFace.ObjectGuid(uint64) |
| World_GetWorldToHouseboatDisplayPositionImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| World_GetHouseboatDisplayToWorldPositionImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| World_GetWorldToHouseboatDisplayPositionAndForwardImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_GetHouseboatDisplayToWorldPositionAndForwardImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_GetNumSpeedTreesImpl | uint32(uint64) |
| World_IsWallVertexACornerImpl | bool(uint64, Sims3.SimIFace.LotLocation) |

## Назначение

`World_ResourceExistsImpl(ResourceKey) -> I1` проверяет наличие ресурса по полному ключу. `ResourceKey` занимает 16 байт и передаёт `TypeId` по смещению 0, `GroupId` по смещению 4 и `InstanceId` по смещению 8. Поля читаются в порядке little-endian.

## Поведение

`World_AddObjectToObjectManagersImpl` регистрирует новый объект в менеджере мира.
TS3W 1.67.2 передаёт вызов из `0x784DD0` в `0x798A20`. При ID менеджера 0
движок ищет участок по мировым X/Z (`0xC68990`), сравнивает локальные координаты
с номинальными размерами участка и использует глобальный менеджер при промахе.
При наличии компонента Transform вызов ставит объект по переданной позиции и
ориентирует локальную ось Z вдоль переданного направления, используя +Y как
вертикаль. Параметры этажа и скрытия в этой ветке не читаются.

OpenHood сохраняет выбранный менеджер и мировую позу нового объекта в состоянии
загрузки. Для автоматического выбора нужны однозначные сохранённые границы
участков. Компонент Transform подтверждается списком компонентов из OBJK,
в том числе для `RabbitHoleDoorJig` City Hall (`319E4F1D:00000000:0000000000001171`).
Нативный вызов также уведомляет компоненты о регистрации событием `0x0B`, включая
подключение Model к сцене. Соответствующие обработчики сцены, аудио и эффектов
для новых объектов требуют реализации.

`World_RemoveObjectFromObjectManagerImpl` выводит объект из его менеджера.
TS3W 1.67.2 передаёт вызов из `0x784E30` в `0x798D40`. Функция ищет объект
по GUID (`0x939560`), читает менеджер из поля объекта `+0x30` (`0x68EC50`)
и вызывает его слот `+0x3C`. Затем она рассылает событие `0x0C` и всегда
возвращает успех, в том числе для неизвестного GUID и объекта без менеджера.
У участка (таблица `0x1065268`, вид 1) слот `+0x3C` (`0xACE060`) сначала
рассылает событие `0x0A`, затем убирает объект из сетки клеток участка
(`0xACD7B0`) и снимает его с менеджера (`0xC70150`). Менеджер вида 2
(таблица `0x10641B0`, слот `0xAA8FF0`) рассылает то же событие без сетки.
Событие `0x0A` обрабатывает только Footprint (`0x946F70`): менеджер маршрутов
(`0x8292D0`) убирает формы владельца из навигационных пространств участка
(`0x82D280` → `0x82C120` → `0x82B450` → `0x635700`). Событие `0x0C` получают
Audio (`0x9439F0`, остановка звуков), Effect (`0x9451A0`), Model (`0x94A580`,
отключение от сцены) и Tree (`0x95B900`).

Штатный `ScriptObject.Destroy` вызывает этот импорт и сразу после него
`Simulator.DestroyObject` без промежуточного управляемого кода. OpenHood
помечает объект как выведенный из менеджера: `World_GetManagerIdForObject`
возвращает для него 0. Формы маршрутизации владельца на участке исключаются
из проверки препятствий. Владелец порталов или лестницы, а также формы
объекта вне менеджера участка пока не поддерживаются. Если объект остаётся
выведенным из менеджера до границы кадра, хост отмечает импорт
неподдержанным: остановка звуков, отключение модели от сцены и исключение
из запросов для живого объекта ещё не воспроизведены.

`World_AddObjectToSceneImpl(guid)` (VA `0x7894E0`) находит объект и
рассылает событие `0x0B` (`0x936C90`), то же, что менеджер при приёме
объекта (`0x798A20`). Его обрабатывают Audio (`0x944AE0` → `0x9449E0`),
Effect (`0x945170` → `0x944E10`), Model (`0x94A530` → `0x949EA0`) и Tree
(`0x95B8D0` → `0x95B790`). Audio при уже поднятом флаге `+0x4C` ничего не
делает. Effect заново отправляет сцене сообщение `0xCBC7FF16`, если у него
не стоит бит `0x20`. Model и Tree снова передают сцене модель (сообщение
`0xF33E398B`). Менеджер объекта вызов не меняет. Неизвестный GUID
пропускается. `GameObject.UnParent` вызывает его для Сима, снятого со слота.

OpenHood пропускает вызов для сохранённого объекта, который не покидал свой
менеджер и не имеет компонентов Effect, Model и Tree. Его Audio активен с
загрузки, а другие обработчики у него отсутствуют.

Другой объект мост запоминает как переданный сцене. Если он уничтожен до
следующей границы кадра, от передачи ничего не остаётся. Снятие с менеджера
(событие `0x0C`) у Model (`0x94A580`) снова вызывает `0x949EA0`, но без
сцены, а событие 6 (`0x94A500` → `0x949FD0`) убирает модель совсем.
Состояние сцены скрипты между этими вызовами прочитать не могут. Так
`Inventory.RemoveInternal` с `addToScene` возвращает предмет в сцену прямо
перед `ScriptObject.Destroy`: при загрузке Aurora Skies так проходят 21
предмет. Объект, который на границе кадра ещё жив, записывается как
неподдержанный вызов, по одному разу.

`Simulator_DestroyObjectImpl` (`0x76D120`) берёт менеджер объектов
симулятора (слот `+0x17C`) и вызывает его слот `+0x0C` (`0xD70B80`).
Общий менеджер (`0x939420`) рассылает событие `0x05`, снимает объект
с менеджера, удаляет его из таблицы GUID (`0x938CA0`), ставит флаг
`0x400000`, помещает объект в список отложенного удаления (`0x938D00`)
и рассылает событие `0x06`. После публикации PendingAdds OpenHood удаляет
сохранённый листовой объект из мира и из опубликованного реестра прокси,
отменяя его задачу. Удаление по-прежнему отклоняется для маркеров комнат,
прикреплённых детей и оставшихся форм маршрутизации.

Событие `0x06` получает и компонент SACS (`0x94EA70` → `0x94E8D0`,
регистрация с приоритетом 1). Для каждого драйвера из списка компонента
`+0x8..+0xC` он снимает анимации драйвера с участников (`0x800400` →
`0x805C20`) и отпускает ссылку компонента. Если на драйвер ещё ссылается
таблица дескрипторов, `vt+0xD4` с тегом `0x20` снимает его дескриптор,
и вторая `Release` отпускает ссылку таблицы. Затем список очищается.
В список попадают драйверы, полученные через `SACS_AcquireDriverNoYieldImpl`
на этом объекте (`0x7672E0` → `0x94EB60`), и сохранённые драйверы, которые
перечислил загрузчик компонента (`0x94EBC0`). OpenHood помнит владельца
каждого полученного драйвера и индексы NOBJ из сохранённого компонента.
При удалении владельца он снимает дескрипторы этих драйверов, поэтому
дескрипторы в руках управляемого кода больше не разрешаются. Клипы,
запущенные драйвером, хранятся только в нём и уходят вместе с ним.

## Статус

### Готовность детальных участков

В TS3W 1.67.2 `World_LotSetDetailPriority` (`0x788600`, `0xAB1880`) записывает
приоритет в `Lot+0xC4`. При обновлении мира `0xC6C593` выбирает кандидатов
с учётом активного участка, позиции камеры и бюджета. При включении выбранного
детального участка `0xAC2103` записывает `Lot+0xC1`. Сначала импорт ищет
участок по идентификатору (`0xC62D40`). Если менеджера участков нет или в нём
нет такого участка, вызов ничего не меняет. Скрипты Aurora Skies при
активации передают идентификатор `0xFFFFFFFFFFFFFFFF` с приоритетом 0.
OpenHood так же пропускает идентификаторы, которых нет среди участков мира.

На этапах `0x12`–`0x14` детальный загрузчик ждёт завершения обхода живых
объектов участка, подготовки геометрии стен и готовности комнатных расчётов
освещения. `0xACB130` просматривает этажи участка, обновляет вырезы стен и
флаги отрисовки, отправляет событие `0x068F4078`. Обработчик в `0xAE9A59`
записывает состояние загрузчика в `LotRenderer+0x30`. `0xC4D990` проверяет
флаги готовности блоков стен, `0xADBBA0` проверяет состояние задач
`LotLightingManager`. На этапе `0x15` `LotRenderer` вызывает `0xAE1A90` и отправляет событие
`0xB5AF4D60` с GUID участка и новым состоянием. Получатель сверяет GUID и
пишет `Lot+0xC2` в `0xAC824E`. При выгрузке детальной сцены исходный код
отправляет то же событие с нулём (`0xAE4C8D`). Для селектора 0 монитор
`0x792FB0` ждёт, пока у всех участков с выставленным `+0xC1` появится
`+0xC2`. Другие селекторы учитывают очередь ресурсов.

#### Освещение комнат участка (этап `0x14`)

`LotLightingManager` (`0xADD2C0`, объект `0xD8` байт) создаётся на этапе 1
детального загрузчика (`0xAEA8A5`), если у мирового менеджера выставлен байт
`+0x151`. Конструктор мирового менеджера (`0xC673E8`) выставляет его вместе
с `+0x148`. Менеджер хранится в `LotRenderer+0x23C`. Инициализация `0xADC300`
проходит этажи участка от `Lot+0x17C` до `Lot+0x17C + Lot+0x184 - 1`.
Для каждого этажа она создаёт `LightingSolver` (`0x6E97B0` → `0x6AF750`).
Решатель настраивается `0xADB5A0` по описанию участка `Lot+0x364` и номеру
этажа, затем попадает в очередь менеджера `+0x1C`. Внутри `0x6A8620` решатель
запоминает этаж в `+0x88` и размеры участка `+0x264` и `+0x268`. Ещё он
заводит три слоя `+0x160` с шагом `0x40` (`0x6A9160`). Поле `+0x4C`
менеджера отмечает активный участок мира (`0xC5FB00`, `0xC62D40`).
`0xADB850` передаёт этот признак всем решателям (`0x6A5EF0`).

Этап `0x14` вызывает `0xADBBA0`. Этап завершён, если каждый решатель
очереди готов по `0x6A5B50`:

- выключенный решатель (`+0x81 == 0`) готов сразу;
- решателю неотрицательного этажа (`+0x88 >= 0`) нужны ненулевые `+0x2FC`
  и `+0x2A4`;
- каждая комната из таблицы `+0x230` проверяется `0x69F540(0)`.

Комната (`Lighting/LightingRoom`) не готова, пока её состояние `+0x104`
равно 4. Исключения: этаж решателя выше порога `+0x284` либо выставлен
флаг комнаты `+0x18` при отрицательном этаже. После готовности этап
сбрасывает `+0x4F` менеджера.

Порог решателя `+0x284` задаёт `0xADB780` (через `0x6A5F60`) значением
`LotRenderer+0x29C` — текущим показываемым этажом участка. Новый рендерер
ставит его в 0 (`0xAE6F0A`). `0xAE4D80` принимает этаж только в пределах
от `Lot+0x68` до `Lot+0x6C + 1`; `0xAE7A60` зажимает поле в эти пределы.
Поэтому без расчёта готовы комнаты этажей выше показываемого. Также готовы
солнечные комнаты подвальных этажей и обычные комнаты этажей ниже
показываемого. Расчёт нужен комнатам показываемого этажа и солнечным
комнатам этажей от 0 до показываемого.

Флаги комнаты задаёт `0x6A65B0`. Флаг `+0x18` (`0x6A6320`) истинен у
комнаты 0 и у комнат из набора `mSunnyRoomIDs` менеджера (`+0x54`, слот
`+0x28` поставщика `0xADC270`). Флаг `+0x19` — членство в `mFoggyRoomIDs`
(`+0x70`, `0xADC2A0`). Набор `mBlackLitRoomIDs` — `+0x8C` (`0xADC2D0`).
Этап `0x10` детального загрузчика (`0xAEAE7A`) заполняет наборы из
данных комнат участка (`Lot+0x298`). Солнечные комнаты — первый список
индекса комнат `05512255:005122C9` (`+0xA8`, `0xB4FAC0` → `0xAE75A0` →
`0xADC810`). Туманные — вычисляемый список `+0xD0` (`0xB4FB00` →
`0xAE93B0` → `0xADC8C0`).

Плитки решателя (`LightTile`, `0xD0` байт) лежат в сетке `+0x260`
размером `+0x264 × +0x268`. `0x6A4300` создаёт плитку по клетке и ставит
решателю `+0x81`. `0xADB2E0` после настройки решателя обходит все клетки
участка (`Lot+0x174 × Lot+0x178`) и четыре четверти каждой. Номер комнаты
четверти он берёт у менеджера комнат (`0xB485B0`, `0xC05430`) и передаёт
в `0x6A86F0`. Тот создаёт плитку и записывает комнату четверти
(`0x6A96F0`, поля `+0x7C`, `+0x90`, `+0xA4`, `+0xB8`). При смене номера
комнаты запись таблицы `+0x230` переносится (`0x6A79E0`). Сам объект
`LightingRoom` при этом не создаётся. Его создаёт только поиск комнаты
по точке `0x6A7B10` → `0x6A7A60`. Запись таблицы без объекта комнаты
этап `0x14` не держит.

Уровень детализации плитки (`+0x08` описания уровня, 0–2) выбирает
значения из таблиц:

| Уровень | `0xFF36AC` текселей на клетку | `0xFF36A0` | `0xFF36A4` | `0xFF36B8` | `0xFF36F4` |
|---|---|---|---|---|---|
| 0 | 1 | 0 | 0 | 1 | 2.0 |
| 1 | 2 | 0 | 0 | 1 | 2.0 |
| 2 | 4 | 1 | 1 | 2 | 1.0 |

`0x6A8E50` умножает `0xFF36F4` на `0.0117647` (3/255). `0x6A8D60` считает
размер световой карты. Для фиксированного размера ширина равна
`(0xFF36A0 ? 2 : 1) × тексели × 64`, а высота — `тексели × 64`. Иначе
ширина и высота равны тем же множителям, умноженным на ширину и высоту
участка в клетках. Затем `0x6A8C40` округляет их вверх до степени двойки
от 16 до 2048. Флаги проходов `0x6A8CE0(k)` и `0x6A8D00(k)` берутся
из байтов `0xFF36C4` и `0xFF36D0` по индексу `уровень + 3k`.

Конструктор комнаты `0x6A20D0` ставит её состояниям `+0x104` и `+0x100`
значение 4: комната ещё не рассчитана. Целевой уровень расчёта `0x69E710`
равен 2 выше порога `+0x284`. Для комнаты с флагом `+0x18` на отрицательном
этаже он тоже 2. Ниже порога без этого флага он равен 1, иначе 0. Активный
решатель (`+0x288 == 1`) при нулевом уровне берёт глобальный уровень
`0x1158B00`. `0x69EA70` переносит текущий уровень `+0xF4` в `+0x100` и выбирает
следующий шаг `+0xF0`. Шаг 3 запускает расчёт через `0x6A6170`, другие шаги —
через `0x6A5AD0`. Применение результата `0x69F5F0` копирует `+0x100`
в `+0x104`. С этого момента комната перестаёт держать этап `0x14`.

Сам расчёт комнаты выполняет пошаговый автомат `0x6A3C90` по полю `+0xEC`.
Время каждого кадра автомат ограничивает таймером `0x4F33C0`.

| Шаг | Вызов | Переход |
|---|---|---|
| 0 | `0x6A18B0`, подготовка комнаты | 1 |
| 1 | `0x69FA40` | 2 |
| 2 | `0x6A3A30` | 3 |
| 3 | `0x6A3B80` над `+0x180` | 4 |
| 4 | `0x6A3B80` над `+0x270` | 5, с флагом `+0x18` — 6 |
| 5 | `0x6A3B80` над `+0x360` | 7 |
| 6 | `0x6A3B80` над `+0x450` | 7 |
| 7 | `0x6A3B80` над `+0x540` | 8 |
| 8 | `0x6A0E00`: итог и следующий уровень (`0x69EA70`) | 9 |

Шаг 1 (`0x69FA40`) один раз за расчёт (`+0xE8`) блокирует текстуры
уровня `+0xF4` (`0x618DF0`). Описание блокировки (10 слов: адрес, шаг
строки, …) копируется в `+0x680` — текстура пула стен (`0x6A8FC0(3)`), в
`+0x1C4`, `+0x2B4` — текстуры 0 и 1, в `+0x3A4` — текстура 2 при
`+0x449`, в `+0x584` и далее с шагом `0x28` — текстуры набора `0x1158AF0`
при `+0x629`. Пустой адрес любой из них возвращает `false`, и шаг
повторяется в следующем кадре. В OpenHood текстуры — массивы в памяти, им
блокировка не нужна.

Шаг 2 (`0x6A3A30`) освещает стены. Для каждой части списка `+0xD8`
(номер в `+0x630`) и каждого её куска (`+0x634`, всего `0x6AB0D0`)
строятся точки выборки `0x6AC070(кусок, уровень)`. Затем `0x6A31D0`
считает их с атласом `+0x680`, флагами `0x6A8CE0(3)` и `0x6A8D00(3)`,
проходом `+0x640` и последним аргументом 0, то есть без цвета прохода.
После каждого куска проверяется бюджет кадра (`0x69E8A0`). Когда части
кончились, выполняется сглаживание `0x69F650`. Освещаются все части
списка, в том числе те, которым пул не выдал места: их прямоугольник
остаётся нулевым.

Хвост `0x6A31D0` пишет тексель каждой точки: адрес — база блокировки +
`v · шаг + 4u` (`+0x22`, `+0x20` точки), значение — `0x60CD10` от цвета
после `0x69EC40`. Флаг `+0x18` комнаты, масштаб `+0x160` и высотный
множитель прохода (`0x6AB210`) описаны выше. Цвет прохода
(`0x963DD0`) прибавляется, только если последний аргумент не ноль.

Шаг 0 (`0x6A18B0`) готовит проходы. Каждый проход — запись `0xF0` байт,
её заполняет `0x6AA120`:

- `+0x00` — вид поверхности;
- `+0x10` — вектор;
- `+0x34..+0x40` — прямоугольник плиток комнаты из `+0x1C..+0x28`;
- `+0xE4` — источник окружающего света;
- `+0x08` и `+0x2C` — параметры;
- `+0xE9 = 1` включает проход, `+0xEA = 0`.

Вектор — это глобальные векторы `0x11D0390` и `0x11D03A0`, повёрнутые
матрицей комнаты `+0xF8`. Окружающий свет комнаты считают два вызова
`0x6AB110` с яркостью решателя `+0x98`: в `+0x640` (для обычной комнаты —
по цвету `0x6A0F50`, поле `+0x110`) и в `+0x660`.

| Проход | Вид | Вектор | Особенности |
|---|---|---|---|
| `+0x180` | 9 | `0x11D0390` | для комнаты без `+0x18` флаги из `0x6A8D00(0)`, `0x6A8CE0(0)` |
| `+0x270` | 10 | `0x11D03A0` | `+0x290 = 3.0`, `+0x358 = 1`; флаги уровня 1 |
| `+0x360` | 9 | `0x11D0390` | `+0x364 = 1`: плитка проверяется `0x6A9610`; флаги уровня 2 |
| `+0x450` | — | — | здесь не настраивается и пропускается шагом 6 |
| `+0x540` | 9 | `0x11D0390` | только у активного решателя (`+0x288`), параметры `1` и `0x40`, `+0x62A = 1` |

Шаг 0 по порядку (`0x6A18B0`): `0x6A9440` и при активном решателе
`0x6A93E0` над наборами текстур; `0x6A0430` — метки плиток у
источников (ниже); порог комнаты `+0x63C = 0x6A8E50()`; цвет окружения
`+0x110` из `0x6A0F50` для обычной комнаты (у солнечной — ноль). Запись
окружения (`0x6AB110`) — 32 байта: `float` — яркость решателя `+0x98`,
с `+0x10` — цвет. `+0x640` получает цвет комнаты, `+0x660` — ноль.
Мягкие стены `+0x639 = 0x6A8CB0()` (`0xFF36A4`), тексели `t =
0x6A8D20()`. Запись прохода `0x6AA120(вид, вектор, рамка, окружение,
p8, p2C)` пишет `+0 = вид`, `+0x10 = вектор`, `+0x34..+0x40 = рамка`
(`+0x1C`, `+0x24`, `+0x20`, `+0x28` комнаты: x₀, z₀, x₁, z₁), `+0xE4 =
окружение`, `+0x08`, `+0x2C`, `+0xE9 = 1`, `+0xEA = 0`. Поле `+0x20` —
добавка к высоте плитки: у прохода `+0x270` оно 3.0 (`0xFF32C4`), у
остальных 0. Флаг `+0xE8` (цвет окружения в `0x6A31D0`) ставят не здесь.

*Метки у заслонок* (плитка `+0xCC`). Сначала у всех плиток
рамки комнаты, принадлежащих ей, метка снимается. Группы
`+0x40..+0x44` — это не группы источников, а кластеры заслонок объектов
комнаты (по одному на объект, члены в `+0x30..+0x34`). Каждая заслонка
кластера даёт прямоугольник клеток по своим точкам: координаты точек
отбрасывают дробную часть, а границы сравниваются как беззнаковые
числа от начальных `(80, 80, 0, 0)`. Прямоугольник расширяется на 1 во
все стороны (минимум не ниже 0, максимум не выше `+0x20`, `+0x28`), и
плитки комнаты внутри получают метку. Точки прямоугольной заслонки —
её угол и угол, сдвинутый на единичные оси по одной и по обеим (метки
покрывают квадрат 1 × 1 м от угла при любом размере), у пластины ещё те
же четыре точки, сдвинутые на толщину по нормали. Точки диска — четыре
точки обода по двум направлениям, построенным из нормали; если нормаль
одинаково далека от осей x и z (например, смотрит вверх), направления
в игре не определены, OpenHood берёт ось x.

*Обход прохода* (`0x6A3B80`): `x` от `+0x34` до `+0x3C`, внутри `z` от
`+0x38` до `+0x40`, обе границы включительно. Для каждой клетки:
`+0xEA` → `0x6A09F0`; иначе у обычной комнаты `0x6A3500`, у комнаты с
флагом `+0x18` — `0x6A36B0` при `+4 == 2` и `0x6A37F0` в остальных
случаях. После каждой клетки проверяется бюджет кадра.

*Клетка обычной комнаты* (`0x6A3500(проход, x, z)`):

1. плитка `(x, z)` решателя должна быть, и в одной из семи масок
   `+0x48` должен стоять бит вида прохода (`0x6A96A0`: 9 — пол, 10 —
   потолок);
2. при `+4 == 1` нужна метка у заслонок `+0xCC`;
3. описатели: при детализации с `0xFF36A0` (уровень 2) и `+4 ≠ 1` —
   по треугольникам (`0x6AA9D0`, ниже), иначе, если плитка в комнате, —
   один описатель `0x6AA960(t)`: начало текселей `(x·t, z·t)` клетки
   (`+0x40`, `+0x44`), сдвиги нулевые;
4. для каждого описателя `0x6AABE0` строит точки выборки со стартом
   `(x, h + проход.+0x20, z)` (`h` — `+0x78` плитки) и матрицей комнаты
   `+0xF8`, затем `0x6A31D0(точки, +0x44 прохода, флаги +0x30, окружение
   +0xE4, +0xE8)`.

*Клетка солнечной комнаты* (`0x6A37F0`): если плитка есть и ни у одного
её треугольника нет флага `+0x8E` (флаг `+0x18` комнаты треугольника,
`0x6A9810(0xF)`), клетка пропускается. Проход вида 10 требует плитку с
битом 10. Без плитки — один описатель с началом `(t·x − +0x24, t·z −
+0x28)` прохода, нулевыми сдвигами и стартом `(x, 0, z)`. С плиткой —
как у обычной комнаты, шаг 3–4. `0x6A36B0` (`+4 == 2`) обрабатывает
только клетки на границе рамки (строго внутренние пропускаются) и всегда
берёт один описатель с началом `(t·x − +0x24, t·z − +0x28)` и стартом
`(x, 0, z)`.

*Описатели по треугольникам* (`0x6AA9D0(комната)`). Треугольники плитки
— 4 записи по `0x14` байт с `+0x7C`: комната u32, `+0x84 = 0xA0A0A0A0`,
`+0x8A`, `+0x8C` — тексель u16, `+0x8E` — флаг `+0x18` комнаты. Каждый
ещё не взятый треугольник `q` своей комнаты открывает группу: в неё
входят все треугольники `q..3` с тем же текселем, и каждый добавляет к
сдвигам `0.05·(a, b)` (`0x1158B70`). Направления строятся из таблиц
`A = (0, 1, 0, −1)` и `B = (−1, 0, 1, 0)`: главный сдвиг `(A ≠ 0 ? A :
−B, B ≠ 0 ? B : −A)`, второй `(A ≠ 0 ? A : B, B ≠ 0 ? B : A)`. По `q`
это `(1, −1)`, `(1, −1)`, `(−1, 1)`, `(−1, 1)` и `(−1, −1)`, `(1, 1)`,
`(1, 1)`, `(−1, −1)`. Начало описателя — тексель треугольника
`q`.

*Тексели треугольников* пишет перестройка решателя `0x6A7CF0`. Для
каждой плитки она копирует семь масок клетки в `+0x48..+0x55`, собирает
комнаты (`0x6AA790`) и вызывает `0x6AA480(курсор, раздельно, 4)`.
Курсор — поле `+0x20` записи уровня с `+0x1E0`. «Раздельно» даёт
`0x6A4FA0(x, z)`: у первой маски соседа стоит бит 4 у `(x−1, z)` или
`(x, z−1)`, либо бит 6 у `(x+1, z)` или `(x, z−1)`.

`0x6AA480` смотрит только первую маску плитки. Группы треугольников
сначала все равны `f` («раздельно» ? 1 : 0), шаг `n = 1`. Бит 4: группы
1 и 2 становятся `f + 1`, `n = 2`. Бит 6: к группе 2 прибавляется `n`,
группа 3 становится `f + n`. Группа 0 получает тексель сетки `(x·4, z·4)`
(u16). Каждая другая группа один раз берёт блок курсора `(u, v)`, и её
треугольники получают `(u + 1, v + 1)`. Блок берётся заново, пока его `u`
равен 0. Кэш блоков рассчитан на четыре группы. Группа 4 (раздельно и
оба бита) читает за его концом: столбец — адрес возврата `0x6A7E73`,
строка — пустой столбец группы 0. Её тексель всегда `(0x7E74, 1)`, и
OpenHood повторяет это.

Курсор `0x6A8F30(уровень)`: `t` — тексели уровня, правая граница
`X = 0x6A8C40(ширина·(двойная ? 2 : 1)·t)`, левая `X −
0x6A8C40(ширина·t)` (правая половина двойной карты), низ
`0x6A8C40(высота·t)`, шаг блока `t + 2`. `0x6A8E70` выдаёт блоки по
строкам. Блок, не влезающий справа, переносится на следующую строку,
а не влезающий снизу — в начало карты.

*Биты пола и потолка.* `0x6A86F0` (метка комнаты в треугольник) ставит
во всех семи масках биты `0x600` (9 и 10), если комната метки не
солнечная (`0x6A6320`: метка 0 или комната из `mSunnyRoomIDs`); для
солнечной ничего не меняет. Ещё он пишет `+0x8E` треугольников метки
(`0x6A97D0`). `0x6A6420` при смене солнечности комнаты переписывает биты
её клеток так же.

Проход без `+0xE9` шаг автомата завершает сразу (`0x6A3B80`).

Ветку `+0xEA` (`0x6A09F0`) включает только проход `+0x540`: шаг 0
пишет `+0x62A = 1` (это его `+0xEA`). Поле `+4` прохода пишется только у
`+0x360` (`+0x364 = 1`), поэтому `0x6A36B0` (`+4 == 2`) в этой сборке не
вызывается. Сдвиг `+0x24`, `+0x28` всегда нулевой: его пишет только
конструктор `0x6AA0C0`.

Аргументы `0x6AA120` в шаге 0: `p8 = t` (тексели уровня), `p2C` —
ширина карты из `0x6A8D60`; у `+0x540` — `1` и `0x40`. Проход `+0x360`
включён (`+0x449`, его `+0xE9`), только если у комнаты есть группы
источников (`+0x40 ≠ +0x44`) и решатель активен (`+0x288`). Для
солнечной комнаты шаг 0 после `+0x270` заканчивается: флаги `+0x180` и
`+0x270` остаются от конструктора (нули), `+0x360` и `+0x540` не
настраиваются. Включённый
проход обходит плитки прямоугольника по строкам. Каждую плитку обрабатывает
`0x6A09F0` при `+0xEA`, иначе `0x6A3500` для обычной комнаты. Для комнаты
с флагом `+0x18` вызывается `0x6A36B0` при `+0x04 == 2`, иначе `0x6A37F0`.
`0x6A3500` берёт плитку решателя (`0x6A42D0`) и строит точки выборки
(`0x6AA9D0` или `0x6AA960`, по 48 байт в `0x1158AB8`). Для каждой точки
`0x6AABE0` собирает освещённость от источников (`0x1158AC8`), а `0x6A31D0`
накапливает её в плитке. Бюджет кадра проверяет `0x69E8A0`.

`0x6AABE0` не считает свет: он раскладывает плитку на точки выборки.
Сетка — `N × N`, где `N` — тексели на клетку из описания уровня. Каждая
точка (48 байт) хранит положение, нормаль и номер текселя (`+0x20`,
`+0x22`); переводит её матрица плитки `M` (строки `r0`, `r1`, `r2`,
перенос `+0x30`). Порядок вычислений:

- `inv = 1 / N` (x87, сохраняется как `float`), `h = inv · 0.5`;
- шаг строки `(0·r0 + 0·r1) + inv·r2`, шаг столбца `(inv·r0 + 0·r1) + 0·r2`;
- начало `p₀ = (h + s.x, s.y, h + s.z)`, где `s` — начальный сдвиг;
  первая точка `((p₀.x·r0 + перенос) + p₀.y·r1) + p₀.z·r2`;
- строки `i` (внешний цикл) и столбцы `j` (внутренний) идут
  накопленными суммами шагов;
- на диагоналях к точке прибавляется сдвиг: при `j = i` —
  `(0·r1 + a.x·r0) + a.y·r2` из вектора `+0x10` первого аргумента, при
  `j = N − 1 − i` — то же для `+0x20`. Это отводит точки от углов;
- нормаль — `+0x10` описания плитки с `w = 0` (без «заворота»), тексель —
  `(u + j, v + i)`.

В OpenHood это `FloorTile::samples`. Свет в точке считает `0x6A31D0`:

1. `0x69FD60` суммирует вклад источников комнаты (`+0xC8..+0xCC`). Для
   каждого источника виртуальный метод `+0x4C` даёт цвет в точке по её
   положению и нормали. Источник с суммой каналов ниже порога комнаты
   `+0x63C` пропускается; порог берётся из `0x6A8E50` при подготовке
   комнаты. Затем проверяется видимость: при первом флаге прохода —
   `0x69FC40` по отрезку из метода `+0x24`, при втором — `0x69FCE0`.
   Видимый вклад умножается на найденный коэффициент и прибавляется.
   Таблицы видимости строят `0x69F1E0`, `0x6A30B0` и `0x6A3140`
   в `0x11D0368` и `0x11D0358`, если в плитке не меньше четырёх точек.
2. Для «солнечной» комнаты (`+0x18`) цвет — сама сумма с альфой 0.
   Для обычной:
   - `S = сумма × +0x160`;
   - `0x69EC40` сжимает яркость: `l = (S.x + S.y + S.z) · ⅓`; при
     `l ≥ 0.01` `R = S · (2 / (1 + e^(−l)) − 1) / l` (вычисление через
     x87 `f2xm1`/`fscale`), иначе `R = S`;
   - `t = clamp((R.x + R.y + R.z) · 0x11D0BA0, 0, 1)`, настройка `+0x2D0`
     равна 1.0;
   - высотный множитель `0x6AB210`: `f = 2 · s · (p.y − h) · ⅓ + (1 − s)`,
     где `s = 0x11D0B98` (`+0x2C8`, 0.16), `h` — первое поле прохода;
   - альфа `f · (1 − t)`; при флаге прохода к `R` добавляется
     `альфа × (проход + 0x10)` (`0x963DD0`).
3. Каналы `(R, альфа)` ограничиваются сверху единицей и упаковываются
   `0x60CD10` в `ARGB8`: `v · 255` округляется к ближайшему чётному
   (прибавление `1.5 · 2²³`), байты идут как `A R G B` от старшего.

Настройки освещения — глобальный объект `0x11D08D0`. Его строит
статический инициализатор `0xF81D50` конструктором `0x6C2B80`, затем
ставит `0x11D08C0 = 1` и `0x11D08C1 = 0`. Начиная с `+0x190` идут пары
«`float`, обработчик изменения» (`0x6C2250`, `0x6C2270`, `0x6C28C0`).
Методы источников читают их через тривиальный доступ `0xF626F0`.
Значения по умолчанию:

| Адрес | Смещение | Значение |
|---|---|---|
| `0x11D0A60` | `+0x190` | 1.0 |
| `0x11D0A68` | `+0x198` | 0.075 |
| `0x11D0A70` | `+0x1A0` | 0.2 |
| `0x11D0A78` | `+0x1A8` | 0.1 |
| `0x11D0A80` | `+0x1B0` | 1.0 |
| `0x11D0A88` | `+0x1B8` | 5.0 |
| `0x11D0A90` | `+0x1C0` | 15.0 |
| `0x11D0A98` | `+0x1C8` | 15.0 |
| `0x11D0AA0` | `+0x1D0` | 1.5 |
| `0x11D0AA8` | `+0x1D8` | 1.0 |
| `0x11D0AB0` | `+0x1E0` | 64.0 |
| `0x11D0AC0` | `+0x1F0` | (0.2, 0.25, 0.2, 0.2) |
| `0x11D0AE0` | `+0x210` | 1.0 |
| `0x11D0AE8` | `+0x218` | 0.5 |
| `0x11D0AF0` | `+0x220` | 0.35 |
| `0x11D0AF8` | `+0x228` | 0.75 |
| `0x11D0B00` | `+0x230` | 0.2 |
| `0x11D0B08` | `+0x238` | 0.3 |
| `0x11D0B10` | `+0x240` | 0.125 |
| `0x11D0B18` | `+0x248` | 1.0 |

Остальные поля `+0x250`..`+0x3A0` заполняются там же. Перезапись этих
значений из ресурсов пока не проверена.

Точечный источник (`BareBulb`, метод `+0x4C` = `0x6BDE90`; `0x6BE020`
у вида 11) считает вклад в точке `p` с нормалью `n`:

- `d = P − p`, где `P` — положение источника (`+0x120`); `d² = |d|²`;
- обратный корень `r = rsqrtps(d²)` уточняется одним шагом Ньютона:
  `r' = r + 0.5·r·(1 − d²·r²)`;
- затухание `a = rcpps(k·d²)` с шагом Ньютона `a' = a·(2 − k·d²·a)`,
  где `k` — `0x11D0A60`;
- косинус `c = dot(d·r', n)` по трём каналам, затем
  `c' = max(0, c·(1 − n.w) + n.w)`;
- скаляр `яркость (+0x130) × (+0x10).x × c' × a' × 0x11D0A68`,
  ограниченный сверху `0x11D1160.x` (2.0, `0xF81E70`);
- результат — скаляр, умноженный на цвет `+0xE0`.

Положение и направление источника в мире задаёт `0x6BD940` (и
одноимённые методы других видов): матрица 4×4 копируется в `+0x30`,
`+0x120 = M · (+0x110)` с переносом, `+0x170 = M₃ₓ₃ · (+0x160)`.
Затем вызываются виртуальные `+0x50` и `+0x44`. Локальное направление
`Spot` (`0x6BD870`) — `0 − LITE.направление`, нормированное двумя шагами
Ньютона.

`Spot` (`0x6BFFB0`) и `ShadedLamp` (`0x6BE1C0`) повторяют формулу
`BareBulb` до скаляра. Вместо постоянного цвета `+0xE0` они берут цвет
от направления `v = −d·r'` (от источника к точке):

- `Spot`, `0x6BDA10`: `t = clamp((dot(+0x170, v) − +0x158) · +0x154, 0, 1)`,
  цвет `t · +0xE0`. Это мягкий край конуса шириной 12°.
- `ShadedLamp`, `0x6BC940(v, s = 1)`: `a = (dot(+0x1A0, v) − +0x174) · 5`,
  `b = (dot(+0x190, v) − +0x170) · 5` (`5` — `0x11D11A0`, `0xF81EF0`).
  Здесь `+0x1A0 = M₃ₓ₃ · (+0x180)`, `+0x190 = −(+0x1A0)`. Если `a ≥ 1`
  или `b ≥ 1` — цвет `+0xE0`. Если `a ≤ 0` и `b ≤ 0` — цвет
  `+0xE0 · +0x150 · s` (цвет абажура). Иначе `m = a` при `a > 0`, иначе
  `m = b`, и цвет `+0xE0 · (+0x150 · s · (1 − m) + m)`.

`Tube` (`0x6BFA70`) берёт отрезок `A = +0x120`, `B = +0x170`
(`e = B − A`, `w = p − A`, `t = dot(e, w)`). Ближайший вектор `0x6BD100`:

- `t < 0` — `u = p − A`;
- `t > (+0x1A0)²` — `u = p − B`;
- иначе `u = w − e · t / |e|²` (деление `divps`).

`u` нормируется обратным корнем с двумя шагами Ньютона. Длина равна
`r · |u|²`, а при `|u|² = 0` — нулю. Затухание и скаляр считаются как у
`BareBulb`, но без косинуса, и умножаются на цвет `+0xE0`. Косинус
применяет сам `0x6BFA70`: `max(0, dot(−u_норм, n)·(1 − n.w) + n.w)`.

Площадные источники не смотрят на нормаль точки. Они переводят
`v = P − p` в оси источника: `q = (dot(+0x170, v), dot(+0x190, v),
dot(+0x180, v))`. Ближайшая точка `c` лежит в плоскости `z = 0`:

- `RectArea` (`0x6BFBA0`): `c = (clamp(q.x, ±h.x), clamp(q.y, ±h.y), 0)`,
  где `h = +0x1A0`;
- `DiscArea` (`0x6BFDC0`, `0x6BD7C0`): `c = (q.x, q.y, 0)`. Если
  `|c|² > +0x1A0`, то `c` масштабируется до радиуса `+0x1A4` через
  `rcpps(√|c|²)` с шагом Ньютона.

Расстояние `√|q − c|²` (точный `sqrtps`), затухание `rcpps` с шагом Ньютона,
скаляр `яркость × (+0x10).x × затухание × 0x11D0A68` с ограничением 2.
Цвет `0x6BFAF0`: `clamp(норм(q − c).z, 0, 1) × +0xE0`, нормирование с двумя
шагами Ньютона.

Оконные источники (`RectWindow` `0x6BEFD0`, `CircleWindow` `0x6BF880`)
без бита `+0x100 & 0x20` дают ноль. Иначе `RectWindow` переводит
`v = P − p` в оси окна: `q = (dot(+0x190, v), dot(+0x1B0, v),
dot(+0x1A0, v))`. Дальше путь выбирает виртуальный `+0x1C` (`0x6C1DD0`)
с режимом 1. Он истинен, если у окна нет объекта (`+0xC0`/`+0xC4` равны
нулю) или если объект окна найден (`0xC62D40`) и `0x6C1D90` его принимает.

- Истина: цвет `0x6BEEC0(q)`. При `q.z ≤ 0` он нулевой. Иначе
  `a = rcp(|q|² + 1)` с шагом Ньютона, `s = 0x11D0A80` (1.0). При
  `s > q.z` множитель `a · q.z · rcp(s)`, иначе `a`. Цвет — `+0x150 ×`
  множитель. Затем он умножается на 1.2 (`0xFC1308`) и на косинус
  `0x6BDBA0(n, норм(v))` = `max(0, dot(n, u)·(1 − n.w) + n.w)`;
  нормирование с двумя шагами Ньютона.
- Ложь: виртуальный `+0x54` (`0x6BEBF0`) и `0x6BE440` дают два цвета,
  каждый со своим косинусом `0x6BDBA0`. Их сумма умножается на `+0x10`.
  Здесь участвуют настройки `0x11D0AB0`, `0x11D0AC0`, `0x11D0A80`–`0x11D0AA8`
  и `0x11D0AE8`.

Состояние солнца окна обновляет виртуальный `+0x38` (`0x6BE900`). Он
берёт окружение рендерера (`0x6E97B0`, глобальный `0x11D1860`, заполняет
`0x6E9AC0`): направление солнца `+0x140` копируется в `+0x1D0`, цвет
солнца `+0x130` — в `+0x1F0`. Затем:

- `+0x180 = (dot(+0x190, s), dot(+0x1B0, s), dot(+0x1A0, s))`, где
  `s = +0x1D0`;
- `+0x1F0 ×= +0x1C0` (пропускание окна);
- `+0x1E0` сначала `(0.1, 0.3, 1.0, 0.1)`; при наличии `WorldManager` его
  заменяет цвет из `WorldManager+0x74` (`0x580430` → `0xC175E0`) с ключом
  3, если `+0x180.z ≥ 0`, иначе 2. Затем `+0x1E0 ×= +0x1C0`;
- `+0x200` (солнце видно) — истина при `+0x180.z ≥ 0`;
- `+0x180 = (0 − +0x180) · 8`. Если после этого `+0x180.y > 0`, то
  `+0x200` сбрасывается и `+0x1F0 = 0`.

Солнечный луч через окно `0x6BEBF0(q)` складывает свой цвет в общий
и отдаёт направление и покрытие:

- при яркости окна `+0x220 < 0.0001`, `q.z ≤ 0` или сброшенном `+0x200`
  вклада нет;
- `z = +0x180.z`; при `|z| < 10⁻⁶` вклада нет. `t = −q.z · rcp(z)`
  с двумя шагами Ньютона; при `t < 0` или `t > 1` вклада нет;
- точка входа `h = +0x180 · t + q`, края `c = clamp(1 − (|h| − +0x210 + 1)
  · 0.66, 0, 1)` по осям, край `c.x · c.y`;
- наклон `g = clamp(3 · |dot(+0x1A0, +0x1D0)| − 1, 0, 1)`;
- покрытие `k = g · c.x · c.y`. При `k > 0` цвет
  `+0x1F0 · 0x11D0AB0 (64) · k`, направление `+0x1D0`.

Свет неба через окно `0x6BE440(q)`:

- при `q.z ≤ 0` вклада нет;
- `u = норм(q)` с двумя шагами Ньютона, `в = (u.y + 1) · 0.5`;
- `R = 0x11D0A90` (15), `f = (R − √|q|²) · rcp(R)` с шагом Ньютона; при
  `f ≤ 0` вклада нет, `f` не больше 1. При `0x11D0A80 (1) > q.z`
  `f ← f · q.z · rcp(1)`;
- цвет неба `C = +0x1E0`, яркость `l = 0.21·C.x + 0.67·C.y + 0.12·C.z`,
  ослабленный цвет `C' = (C − l) · 0x11D0AE8 (0.5) + l`;
- цвет `C' · в + (1 − в) · 0x11D0AC0`, где `0x11D0AC0` — цвет земли
  `(0.2, 0.25, 0.2)`;
- множитель `0x11D0AA8` (1.0) при видимом солнце `+0x200`, иначе
  `0x11D0AA0` (1.5);
- затем `× +0x208 (площадь окна) × 0x11D0A88 (5) × f`.

Цвет окна `+0x150` конструктор `0x6C0870` ставит равным 0.7. Круглое окно
(`CircleWindow`, `0x6BF880`) отличается от прямоугольного:

- при истинном `+0x1C(1)` или сброшенном бите `+0x100 & 0x20` вклад
  нулевой — слагаемого соседней комнаты нет;
- иначе сумма солнечного луча `0x6BF540` и того же неба `0x6BE440`
  с косинусами `0x6BDBA0`, умноженная на `+0x10`;
- обновление солнца `0x6BF320` масштабирует `+0x180` на 64 (`0xFF8688`),
  а не на 8, и не гасит солнце при `+0x180.y > 0`;
- луч `0x6BF540` не проверяет `+0x220`, края считает как
  `clamp(1 − (|h| − +0x210 + 0.25) · 2, 0, 1)` и не умножает на наклон.

Конструктор `0x6C0E60` берёт `+0x20` в `+0x170`, `+0x2C` в `+0x160`, квадрат
`+0x38` в `+0x220` и ставит цвет 0.7. Поля `+0x208` и `+0x210` он не
задаёт; их источник для круглого окна ещё не найден. Обновляет его
`0x6BE390`: новый цвет принимается, если сумма `|новый − старый|` по трём
каналам больше 0.01. Новый цвет даёт `0x6C7790` → `0x6C6890`. Тот ищет
связь окна с соседней комнатой по объекту и уровню и берёт её цвет
`+0x200` (`0x6C7AB0`). Для «солнечной» соседней комнаты (`0x6A6320`)
цвет нулевой. Так окно переносит свет из соседней комнаты.

`rsqrtps` и `rcpps` дают приближённый результат, зависящий от процессора.
Поэтому побитовое совпадение возможно только с тем же приближением;
формула с шагом Ньютона воспроизводится точно. Радиус действия точечного
источника `0x6BDDF0`: `√(яркость / (k · 0x11D1180))`, где `0x11D1180` — 0.03921568766236305 (`0xF81EB0`); от положения
источника откладывается `±радиус` в `+0x134..+0x140`.

Шаг 1 (`0x69FA40`) выделяет комнате места в атласе световой карты уровня
(`0x6A8FC0` → `0x618DF0`) и копирует описания блоков по 10 слов:
поверхность 3 — в `+0x680`, 0 — в `+0x1C4`, 1 — в `+0x2B4`; при `+0x449`
поверхность 2 — в `+0x3A4`; при `+0x629` — ещё блоки с `+0x584`. Пустой
блок означает неудачу. Признак `+0xE8` ставится после первого успеха, и
повторный вызов сразу возвращает успех. Шаг 2 (`0x6A3A30`) проходит части
комнаты из списка `+0xD8..+0xDC`. Для каждой части `0x6AC070` строит точки
выборки, `0x6A31D0` пишет свет в блок `+0x680`, а `0x69E8A0` проверяет
бюджет кадра. Флаги шага берутся из `0x6A8D00(3)` и `0x6A8CE0(3)`. После
всех частей `0x69F650` сглаживает результат (ниже).

Часть комнаты на шаге 2 — стена. Описание детали `d` у части лежит в
`+0x28 + 16·d`: ширина и высота стены в текселях (`W`, `H`), затем
`w` (`+0x30`) и `h` (`+0x34`). Стена режется на `3 × (+0x24)` кусков
(`0x6AB0D0`). Кусок `i` (`0x6AC070`) — столбец `i mod 3`, строка `i / 3`.
Внешний цикл идёт по `b = 0..h`, внутренний — по `a = 0..w`. Последний
столбец (2) берёт на одно `a` больше, последняя строка (`+0x24 − 1`) — на
одно `b` больше. `0x6ABDD0` получает вдоль стены `x = h·(i / 3) + b`, а по
высоте `y = w·(i mod 3) + a`. Столбцы идут вверх по стене (три по метру
этажа), строки — вдоль неё (по клетке). Точка выборки `0x6ABDD0` для
`(x, y)`:

- положение `+0x110 + +0xF0 · (x + 0.5) / W + (0, 3 · y / H, 0)` — начало
  стены, её направление и высота этажа 3; по высоте без сдвига на
  половину текселя;
- нормаль `+0x150`;
- тексель атласа `0x6AC1C0`: `(u₀ + x, v₀ + H − y − 1)`, где `(u₀, v₀)` —
  16-битные поля `+0` и `+4` блока `+0x58 + 32·d`.

**Части-стены комнаты** заводит `0x6A26C0`. Сначала `0x6A0D20(1)` удаляет
старые части. В клетках комнаты он снимает отметки `+0x58[k]` для видов,
которые смотрят в эту комнату (`0x6AA440`). Затем `0x6A2490(dx, dy, k)`
вызывается для видов 0, 1, 3, 2, 6, 7, 4, 5 с шагами `(1, 0)`, `(1, 0)`,
`(0, 1)`, `(0, 1)`, `(1, 1)`, `(1, 1)`, `(1, −1)`, `(1, −1)`.

Клетка сетки решателя (`+0x260`, ряд `+0x264`, `0x6A42D0`) делится на
четыре треугольника. Комнаты треугольников лежат в `+0x7C`, `+0x90`,
`+0xA4` и `+0xB8`. Клетка в комнате (`0x6A9760`), если ей принадлежит
любой треугольник. Стена вида `k` смотрит в комнату (`0x6A9890`), если в
неё смотрят:

| Вид | Треугольники |
|---|---|
| 0 | `+0x7C` |
| 1 | `+0xA4` |
| 2 | `+0x90` |
| 3 | `+0xB8` |
| 4 | `+0x7C` и `+0xB8` |
| 5 | `+0xA4` и `+0x90` |
| 6 | `+0x7C` и `+0x90` |
| 7 | `+0xA4` и `+0xB8` |

В `+0x48` у клетки семь 16-битных масок слоёв; бит `k` значит «стена вида
`k` в этом слое».

`0x6A2490` обходит комнату (угол `+0x1C`, `+0x24`, размер `+0xC0 × +0xC4`).
Строки идут снизу вверх при `dy > 0`, иначе сверху вниз (для видов 0 и 1
тоже). Столбцы идут слева направо. Клетка в комнате, у которой бит `k`
есть хоть в одном слое (`0x6A94D0`), начинает отрезок. Отрезок растёт
шагом `(dx, dy)`, пока клетка:

- в пределах комнаты и в ней;
- стартовая клетка ещё не отмечена (`+0x58[k] == 0`);
- в каждом слое бит `k` такой же, как у стартовой (`0x6A95B0`);
- смотрит в комнату (`0x6A9890`).

Отрезок из `n > 0` клеток даёт часть `0x6A23F0(x, y, n, k, слои)`, где
слои — семь признаков бита `k` у стартовой клетки (`0x6AA1C0`). Затем
обход идёт к следующему столбцу, а не через `n`.

Часть (`0x6AB280`, 0x160 байт): `+0x14`, `+0x18` — клетка участка,
`+0x24 = n`, `+8 = k`, слои в `+0xC..+0x12`. `0x6AAFD0` отмечает её в `n`
клетках по шагу вида (`+0x58[k]`, `+0x20[k]` — номер клетки в части).
Высота пола — `уровень·3` (`+0x88` решателя) для улицы (`+0x18`), иначе
`+0x78` стартовой клетки комнаты (0 вне комнаты). Начало `+0x100` и
направление `+0xE0` по виду, где `X`, `Z` — клетка, а `x87` складывает
целое со сдвигом и округляет один раз:

| Вид | Начало | Направление | Поворот |
|---|---|---|---|
| 0 | `(X, h, Z + 0.05)` | `(n, 0, 0)` | нет |
| 1 | `(X, h, Z + 0.95)` | `(n, 0, 0)` | да |
| 2 | `(X + 0.95, h, Z)` | `(0, 0, n)` | нет |
| 3 | `(X + 0.05, h, Z)` | `(0, 0, n)` | да |
| 4 | `(X, h, Z + 0.9647)` | `(n, 0, −0 − n)` | да |
| 5 | `(X + 0.0353, h, Z + 1)` | `(n, 0, −0 − n)` | нет |
| 6 | `(X + 0.0353, h, Z)` | `(n, 0, n)` | да |
| 7 | `(X, h, Z + 0.0353)` | `(n, 0, n)` | нет |

Сдвиги 0.95 и 0.9647 лежат в `0x1158B90`, `0x1158B94`. `+0x120` = начало +
направление. Мировые `+0x110`, `+0x130` получаются матрицей `+0xF8`, а
`+0xF0` — её поворотом. Нормаль `+0x150`: `v = norm(+0xF0)` (два шага
Ньютона), `u = (0, 1, 0)`. С поворотом берётся `(v.z·u.y − v.y·u.z,
v.x·u.z − v.z·u.x, v.y·u.x − v.x·u.y)`, без него — обратная разность. `w`
нормали — 1, если стоит слой 6 (`0x6A9480(6)`), иначе 0. Детали
(`0x6A8D20/30/40`, таблица `t` в `0xFF36AC`: 1, 2, 4): `w = t`, `h = t + 1`
при длине клетки `|+0xE0| / n > 1` (диагональ), иначе `t`; `W = n·h + 1`,
`H = 3t + 1`. Последним идёт `0x6AAFD0(0)`.

**Подготовка комнаты** (`0x6A2740`). Улица (номер комнаты `+0xC` равен
`0x5BFB90()`) занимает всю сетку: угол `(0, 0)`, размер `+0xC0`, `+0xC4`
— ширина `+0x264` и глубина `+0x268` решателя. Иначе `0x69F0D0` берёт
рамку клеток комнаты (`+0xB0..+0xB4`, у клетки `+0x40`, `+0x44`): начало
минимумов 100, максимумов 0, размер — разность плюс 1. Затем идут
части-стены (`0x6A26C0`), для комнаты 0 — `0x6A4260`, разметка частей
(`0x6A1DE0`), регистрация у владельца (`0x6A42F0` → `0x6C4870`),
`0x69E950(0)` и `0x6A5AD0(номер)`. В конце `+0xF0 = 1`, `+0x168 = 5`,
`+0xF4 = 0`.

**Разметка частей** (`0x6A1DE0`). Общий набор ключей рёбер (`0x11D0334`)
очищается, потом каждая часть списка `+0xD8` проходит `0x6AC000`, а её
заслонка (`+4`, если есть) уходит в трассировщик `+0x30` (`0x69DF60`).
Последним вызывается `0x69D720`. `0x6AC000` для части:

1. если стоит слой 2 у комнаты с флагом `+0x18` (`0x69E620`) или слой 1
   у прочих (`0x6A94A0`), каждая деталь `d` получает место в пуле
   текселей (`0x6AB0E0` → `0x69E660` → `0x6AC480`): ширина — `W` детали
   (`+0x28 + 16d`), прямоугольник пишется в `+0x58 + 32d`;
2. при слое 3 (`0x6A94C0`) и флаге `+0x18` — второе место размера `+0x48`
   в `+0xB8`, из пула, который возвращает `0x6889A0` участка
   (`+0x290`); этот пул ещё не разобран;
3. при слое 0 строится заслонка `0x6ABD10(часть, пропуск)`, где пропуск —
   `0x6ABF10` с отрицанием.

*Пул текселей стен* (`Lighting/WallTexelPool`, `0x6A90E0`, `0x6AC4F0`) —
один на детализацию у записи детали уровня (`+0x1C`, шаг записей
`0x40`), общий для всех комнат. Размер — 256 × 128, 512 × 256 и
1024 × 512 (`0xFF36DC`, `0xFF36E8`). Пул режется на полосы высотой
`S = 3t + 1`, их `⌊H / S⌋`: 32, 36 и 39. Для каждой полосы хранится
свободная ширина, сначала `W` пула. Место ширины `w` (`0x6AC3E0`) даёт
первая полоса `i`, где свободно не меньше `w`. Прямоугольник —
`(W − свободно, S·i)` … `(W − свободно + w − 1, S·i + S − 1)`, свободная
ширина полосы уменьшается на `w`. Если места нет, пул начинается заново
(все полосы свободны, список выданных мест пуст) и пробует ещё раз. При
второй неудаче возвращается нулевой прямоугольник.

*Ключ ребра* (`0x6AB1B0(x₀, z₀, x₁, z₁, k)`) строится по клеткам комнаты.
Конец части — `(x + dx·n, z + dz·n)`, шаг вида `(dx, dz)` берётся из
`0xFF3788` и `0xFF37A8`: `(1, 0)` для 0 и 1, `(0, 1)` для 2 и 3,
`(1, −1)` для 4 и 5, `(1, 1)` для 6 и 7. Из координат берутся минимумы и
максимумы. Вид 1 прибавляет 1 к обоим `z`, вид 2 — к обоим `x`, поэтому
две стороны одной стены дают один ключ. Байты от младшего: меньший `x`,
меньший `z`, больший `x`, больший `z`.

*Пропуск заслонки* (`0x6ABF10`). Если ключ уже есть в наборе, часть
пропускаемая: эту стену уже добавила её другая сторона. Иначе ключ
добавляется. Часть пропускаемая и тогда, когда оба её конца лежат вне
внутренних клеток комнаты: `1 ≤ x ≤ ширина − 1` и `1 ≤ z ≤ глубина − 1`,
сравнение знаковое. Пропускаемые стены луч не учитывает в проходе с
битом `+0xEC & 1`.

**Откуда сетка.** У каждого уровня свой решатель (`0xADBCC0(уровень)`).
Клетку создаёт `0x6A4300` при первой записи (`0x6AA2E0`: `+0x40`, `+0x44` —
клетка, высота 0, части пусты). Пишут в сетку три источника.

- *Комнаты* (`0xADB2E0`). Для каждой клетки участка (`+0x174 × +0x178`) и
  каждого треугольника `q = 0..3` вызывается `0xC05430({x, z, уровень,
  1 << q})`. Он берёт метку `q` из четырёх меток сетки комнат
  (`0xAA2160`). Затем `0x6A86F0(x, z, 1 << q, метка)` пишет метку со
  знаковым расширением из `i16` в треугольник: биты 1, 2, 4, 8 —
  `+0x7C`, `+0x90`, `+0xA4`, `+0xB8` (`0x6A96F0`).
- *Высота пола* — `0x6A4A00(x, z, h)` пишет `+0x78`. Её вызывает
  `0xA880C0` — запись высоты вершины `(x, z)` сетки пола этажа
  (`0xA862E0`): если у этажа есть сетка освещения (`+0x238`) и она
  включена (`+0x234`), та же высота уходит и в клетку. Все правки пола
  проходят через `0xA9CCC0` (заливка этажа `0xAA3E00`, лепка
  `0xAA42B0`, `0xAA5270`). Значит, `+0x78` клетки `(x, z)` — высота
  вершины `(x, z)` этажа из сетки высот пола `B125533A:0093D6D4`
  (`oh_formats::lot::HeightGrid::vertex`).
- *Стены* — `0xC58B50` в менеджере стен. Концы стены — шесть знаковых
  байтов `(x₀, z₀, l₀, x₁, z₁, l₁)`. `0xC46EF0` выбирает клетку и тип
  стороны:

  | Условие | Клетка | Тип |
  |---|---|---|
  | `z₁ > z₀`, `x₁ > x₀` | `(x₀, z₀)` | `0x21` |
  | `z₁ > z₀`, `x₀ > x₁` | `(x₁, z₀)` | `0x12` |
  | `z₁ > z₀`, `x₀ = x₁` | `(x₀ − 1, z₀)` | 4 |
  | `z₀ > z₁`, `x₀ > x₁` | `(x₁, z₁)` | `0x23` |
  | `z₀ > z₁`, `x₁ > x₀` | `(x₀, z₁)` | `0x14` |
  | `z₀ > z₁`, `x₀ = x₁` | `(x₁, z₁)` | 1 |
  | `z₀ = z₁`, `x₁ > x₀` | `(x₀, z₀)` | 2 |
  | иначе | `(x₁, z₁ − 1)` | 8 |

  Тип — сумма стороны `+4` (1, 2, 4, 8, `0x10`, `0x20`) и номера `+8`.
  `0xC4B770` даёт ту же стену из соседней клетки. Сторона 1 сдвигает
  `x − 1`, 2 — `z − 1`, 4 — `x + 1`, 8 — `z + 1`. Сторона меняется на
  противоположную (`0xB48480`: 1↔4, 2↔8; `0x10` и `0x20` остаются).
  Номер меняется так: 1→3, 2→4, 3→1, 4→2. Обе стороны получают
  `0x6A4910(x, z, тип, …, слои)`. Вид `k` типа (`0x6A43B0`):

  | Тип | 1 | 2 | 4 | 8 | `0x12` | `0x14` | `0x21` | `0x23` |
  |---|---|---|---|---|---|---|---|---|
  | Вид | 3 | 0 | 2 | 1 | 4 | 5 | 7 | 6 |

  `0x6A4910` ставит или снимает бит `k` в каждом из семи слоёв
  (`0x6A9500`) и копирует маски в `+0x48` клетки. Удаление стены
  (`0xC567E0`) передаёт слои без единого признака и снимает бит.

Слои стены задаёт её каталожная запись (`9151E6BC`):

- 0–3 — флаги `+0x90 & 0x400`, `0x2000`, `0x4000`, `0x8000`
  (`0x10781DC`). Слой 0 снимается, если у стены категории 2 любой конец
  не лежит под крышей своего этажа. Проверка `0xBE8880` идёт по
  менеджеру крыш участка (`+0x240`, `LotRenderer/RoofRenderManager`):
  берёт список крыш этажа (`+0x2C`, записи по `0x24` байта) и для
  каждой крыши вызывает грубую проверку `+0x48(x, z)`, затем точную
  `0xC04450`. Категорию 2 имеет только стена `Attic` (тип 2,
  `C8FBCFC530F5246A`);
- 4 — категория `0xC4B460` равна 2. Категория — 4 для `Platform`, иначе
  по типу `+0x88`: 2→2, 4→1, 7→6, 9→4, 10→3, 11→5, прочие 0;
- 5 — `+0x94 == 7`;
- 6 — стена `Pool` или `Fountain` (`0xC5BE80(…, 1)`; ключи — FNV-имена
  этих слов с типом `9151E6BC`, `0xF8E3E0`, `0xF8E410`).

Видимость источника для точки проверяет трассировщик комнаты `+0x30`.
Луч идёт от точки источника (его виртуальный метод `+0x24`) к точке
выборки. Множитель источника `k` начинается с 1.

**Стены** (`0x69FC40`, первый флаг прохода) — `0x69D4C0` со списком стен
источника, мягким режимом при `+0x639` комнаты и пропуском стен с битом
`+0xEC & 1`. Если луч задел хоть одну стену, `k` умножается на найденную
видимость; при `k < 0.01` (`0x106D6CC`) источник скрыт.

Заслонку стены строит `0x69ACE0` (вызов из `0x6ABD10` для части-стены):
вид `+0x10`, клетка `(x, z)` (`+0x14`, `+0x18`), длина в клетках `n`
(`+0x1C`), высота — `y` поля `+0x100` стены, матрица участка, нормаль
`+0x150` стены в `+0xD0`, бит `+0xEC & 1` из аргумента, бит `+0xEC & 2` из
байта `+0x11` стены. Концы по виду (`0x69A460`):

| Вид | Начало | Конец |
|---|---|---|
| 0 | `(x, z)` | `(x + n, z)` |
| 1 | `(x, z + 1)` | `(x + n, z + 1)` |
| 2 | `(x + 1, z)` | `(x + 1, z + n)` |
| 3 | `(x, z)` | `(x, z + n)` |
| 4, 5 | `(x, z + 1)` | `(x + n, z + 1 − n)` |
| 6, 7 | `(x, z)` | `(x + n, z + n)` |

Сумма целых считается на x87 и один раз округляется до `float`. Точка
переводится как `((x·r0 + r3) + h·r1) + z·r2`. Отрезок `A` (`+0x40`) —
`B` (`+0x50`), `A − B` в `+0x60`, длина `L = √|A − B|²` в `+0xE0`. Ещё два
отрезка продлены за концы: на 0.5 (`+0x70`..`+0x90`) и на 0.7072
(`+0xA0`..`+0xC0`), как `A + (A − B)/L·c` и `B − (A − B)/L·c`.

`0x69AA90` пересекает луч `p0 → p1` с отрезком в плоскости XZ (мягкий
режим берёт отрезок, продлённый на 0.5): `d = p1 − p0`, `o = p0 − A`,
`E = A − B`, `det = E.x·d.z − E.z·d.x`; при `det = 0` попадания нет.
`r = rcp(det)` с одним шагом Ньютона, `s = r·(E.z·o.x − E.x·o.z)` — доля
луча, `u = r·(o.z·d.x − o.x·d.z)` — доля стены. Попадание — когда у
`s + 0`, `u + 0`, `1 − s`, `1 − u` нет знакового бита. В мягком режиме у
стены с битом `+0xEC & 2` есть проверка высоты: `o'` — это `o` с `y = 1`
(`0x1158A50`), `t = rcp(N·d)·(0 − N·o')`, попадание — если
`(t·d.y + p0.y) − A.y < 1`.

Пропускание мягкого попадания (`0x69A8C0`): `x = (0.5 − |u − 0.5|)·L / 0.5`,
`k = 1 − min(x, 1)`; в жёстком режиме `k = 0`.

`0x69D720` считает стыки: для каждого конца стены сумма по всем стенам
(включая её саму) — 1, если конец ближе к их концу, чем `√0.1` в
плоскости XZ (`0x69A940`), иначе 100, если `|P − A| + |P − B| < L + 0.1`
(`0x69A9F0`). Итог — в `+0xE4` (начало) и `+0xE8` (конец).

`0x69D4C0` для освещения: видимость `v = 1`. Для каждой стены списка с
попаданием: при `k > 0.01` растёт число пройденных стен, а наибольший
стык берётся из `+0xE4` при `u < 0.5`, иначе из `+0xE8`. Затем
`v = min(v, k)`; при `k < 0.01` проход сразу заканчивается. Если после
всех стен наибольший стык больше числа пройденных стен, `v = 0` — так
закрываются углы.

**Объекты** (`0x69FCE0`, второй флаг) — `0x69D910` со списком групп
источника. `k` умножается на результат всегда; при `k < 0.01` источник
скрыт. `inv = d / (d·d)`. Группа (64 байта в `+0x10` трассировщика) —
центр `c`, квадрат радиуса `+0x10`, члены `+0x30`..`+0x34`. Её члены
проверяются, если `|(c − p0)·d · inv − (c − p0)|² − r² < 0` (прямая, а
не отрезок). Каждый член даёт пропускание через свой метод `+0x14`
`(p0, p1)`, видимость умножается на него. При видимости `≤ 0.01`
(`0xFF31AC`) проход заканчивается. Кэш последнего заслонившего
(`0x69D7E0`) обе обёртки сбрасывают перед вызовом, поэтому для света он
не работает.

Членов два вида: `Lighting/Lighting3DOccluderRect` (таблица `0xFF3118`,
метод `0x69BEA0`) и `Lighting/3DDiscOccluder` (`0xFF3C24`, `0x69C1A0`).
У обоих одна плоскость, а при `+0x10 ≠ 0` — две параллельные (пластина).
Пересечение отрезка `p0 → p1` с плоскостями (`0x69B590` для одной,
`0x69B650` для двух):

- `d = p1 − p0`, `dn = N·d`; при `max(−dn, dn) < 0.0001` (`0x11D0240`
  из `0xF988E8`) пересечения нет; `r = rcp(dn)` с шагом Ньютона;
- для каждой плоскости через точку `P` (`0x69B4C0`):
  `t = (0 − (p0 − P)·N)·r`; при `t < 0` промах. Иначе `H = d·t + p0` и в
  выход пишется `H − P` — даже если затем `(p1 − H)·d < 0` и это промах;
- нужен хотя бы один удачный ответ; для промахнувшейся плоскости остаётся
  значение по умолчанию из полей заслонки.

Без пересечения пропускание равно 1.

Прямоугольник: точки `+0x70`, `+0x80`, нормаль `+0x90`, оси `U` `+0xA0` и
`V` `+0xB0`, полуразмеры `+0xD0` (дорожки 0–1 для первой плоскости, 2–3
для второй), запасные смещения `+0xE0`, `+0xF0`. Для смещения `h`
плоскости `q = (U·h, V·h)`, `f = min(max(1 − ((|q| − s) + 0.15)·2, 0), 1)`
по дорожкам. Плоскость даёт `1 − f₁·f₀`; у пластины результат
`(1 − f₃·f₂)·(1 − f₁·f₀)`.

Диск: точки `+0x20`, `+0x30`, нормаль `+0x40`, квадрат радиуса `+0x70`,
запасные `+0x80`, `+0x90`. `g = ((|h|² − r²) + 0.0625)·4`, ограниченное
`[0, 1]`. У пластины результат `g_B·g_A`.

`maxps`/`minps` повторены с порядком операндов TS3W. Он важен только для
NaN.

Заслонки объектов берутся из записей `LITE` (`0x6B1190`, см.
[lights.md](../formats/lights.md)). В мир их переводит виртуальный метод
`+0x18` с матрицей участка. Обозначения: `rot(v) = (x·r0 + y·r1) + z·r2`,
точка `((x·r0 + r3) + y·r1) + z·r2`, `norm(v) = v·rsqrt(v·v)` с двумя
шагами Ньютона `r + (1 − (r·r)·x)·(0.5·r)`.

Прямоугольник (`0x69AD80`):

- `N = norm(rot(n))` (`+0x90`);
- `c₀ = rcp(√(u·u))` и `c₁ = rcp(√(v·v))` (`+0xC0`, `+0xC4`) — `rcpps`
  с двумя шагами;
- оси `U = rot(norm(u))`, `V = rot(norm(v))`;
- первая точка — образ `((0.5·c₀)·norm(u) + угол) + (0.5·c₁)·norm(v)`
  (`+0x70`), образ угла — в `+0x60`;
- полуразмеры `(0.5·c₀, 0.5·c₁, 0.5·c₀, 0.5·c₁)`, вторая точка
  `толщина·N + P₁`;
- запасные `(P − (c₀·U)·2) − (c₁·V)·2` для каждой точки. Это абсолютная
  точка, но пропускание считает её смещением, как TS3W.

Диск (`0x69BA30`):

- центр — образ точки (`+0x20`), `N = norm(rot(n))` (`+0x40`), вторая
  точка `толщина·N + C`;
- вспомогательная ось `a` — орт наименьшей (со знаком, строго) компоненты
  `N`: `(1, 0, 0)`, `(0, 1, 0)` или `(0, 0, 1)`. Если строгого минимума
  нет (например, `N = (0, 1, 0)`), TS3W берёт неинициализированные байты
  стека, а OpenHood — нулевой вектор;
- `c = (a.z·N.y − a.y·N.z, a.x·N.z − a.z·N.x, a.y·N.x − a.x·N.y)`,
  `s = r²·5` (`0xFBD498`);
- запасные `C + c·s` и `c·s + P₂`.

**Группы и списки.** Трассировщик комнаты (`+0x30`) хранит стены
(`+0`), группы (`+0x10`, по 64 байта) и списки по умолчанию: все стены
(`+0x48`) и все группы (`+0x58`). Группу заводит `0x69E310` для каждого
объекта со своими заслонками (вызов `0x69E5E0` из `0x6C7085`). Он
собирает рамку из точек метода `+0x20` заслонок (`0x68BAC0`:
`min = minps(p, min)`, `max = maxps(p, max)`, начало `±16777216`):

- прямоугольник (`0x69B1D0`) — образ угла `K` (`+0x60`), `c₀·U + K`,
  `c₁·V + K`, `(c₀·U + K) + c₁·V`;
- диск (`0x69B830`) — центр мира `C`, `r = √(+0x70)` (x87), вспомогательный
  `a = (n.y, n.x, n.z)` из нормали записи `n` (`+0x60`, не мировой),
  `u = norm(n.z·a.y − n.y·a.z, n.x·a.z − n.z·a.x, n.y·a.x − n.x·a.y)`,
  `v = r·(n.z·u.y − n.y·u.z, n.x·u.z − n.z·u.x, n.y·u.x − n.x·u.y)`; точки
  `r·u + C`, `C − r·u`, `v + C`, `C − v`.

Сфера группы: центр `(max + min)·0.5`, радиус `R = √|max − min|²·0.5`,
`+0x10 = R²`, `+0x20 = (R + 0.8)²` (`0xFF31B4`).

**Списки на кусок.** `0x6A31D0` при флаге прохода и не меньше чем
4 точках куска строит списки для каждого источника. Центр куска
(`0x69F1E0`) — сумма положений `p + acc` от нуля, делённая на число точек.
Точка источника — его метод `+0x24` (`0x9691E0`, у всех видов —
положение `+0x120`).

- Стены (`0x6A30B0` → `0x69DFF0`): все стены трассировщика по порядку,
  у которых `0x69AA90` с отрезком 2 (продлённым на 0.7072) находит
  пересечение луча «центр → источник». Отрезок 2 тоже проходит проверку
  высоты; бит пропуска здесь не смотрится.
- Группы (`0x6A3140` → `0x69E070`): `d = источник − центр`,
  `inv = d / (d·d)`. Группа берётся, если `|(w·d)·inv − w|² − (+0x20) < 0`
  при `w = C − центр`. Ещё нужно (`0x69D880`), чтобы `+0x20 > |источник −
  C|²` или `(C − источник)·d < 0`.

Списки лежат в статических `0x11D0368` (стены) и `0x11D0358` (группы).
Если кусок их не строил (меньше 4 точек), трассировщик берёт списки по
умолчанию.

**Сумма на кусок.** `0x6A31D0` проходит точки куска (по 0x30 байт) и для
каждой вызывает `0x69FD60(сумма, стены, группы, флаги, точка)`. Список
одного источника — 16-байтная запись `i` в списке куска. Нулевой указатель
(флаг прохода снят или точек меньше 4) значит «список по умолчанию».
Внутри для источника `i`:

1. `c = +0x4C(точка, нормаль)`; при `+0x63C > (c.z + c.y) + c.x`
   источник пропускается;
2. `k = 1`. При первом флаге `0x69FC40(список, L, точка, &k)`, где
   `L` — метод `+0x24`. Он сбрасывает кэш, вызывает `0x69D4C0(список, L,
   точка, +0x639, 1, 0)`. Если стена задета (`+0x9C`), то `k *= +0xA0`, а
   при `0.01 > k` (`0x106D6CC`) источник скрыт;
3. при втором флаге `0x69FCE0(…)`: `0x69D910`, затем `k *= +0xA0` всегда и
   та же проверка;
4. `сумма += k·c`.

Тексель точки — `атлас + y·шаг + 4·x` по `+0x20`/`+0x22`. Цвет из суммы
даёт вторая половина `0x6A31D0` (ниже), упаковка — `0x60CD10`.

**Наполнение комнаты** (`0x6C7010`, метод менеджера освещения участка).
Менеджер хранит хэш объектов со светом (`+0xDC`/`+0xE0` и `+0x98`/`+0x9C`).
У каждого объекта есть список записей (`+8`): номер комнаты `+0x1C`,
владелец `+0x20`, источник `+0x24`. Для комнаты с номером `+0xC`:

1. `0x69E600` сбрасывает группы трассировщика (`0x69DED0`).
2. `0x6C6A20` собирает записи этой комнаты, у владельцев которых есть
   флаг `+0x90 & 1` (`0x6C8240`). Для каждой `0x69E5E0` заводит группу.
3. `0x6C6AB0` очищает список источников `+0xC8` (`0x6A18A0`), затем
   `0x6C6990(…, 1)` проходит все записи через `0x6C7820`. Запись даёт
   источник, если:
   - её комната совпадает;
   - у владельца есть флаг `+0x90 & 2`;
   - источник светит (`+0x100 & 0x20`);
   - сумма каналов цвета `(c.z + c.y) + c.x` не меньше 0.003
     (`0x6BC520`, `0x10459E4`);
   - вид `+0xB0 ≥ 3`; при флаге владельца `+0x90 & 4` подходит только
     `BareBulb` (вид 11).

   Источник добавляется `0x6A2060` и получает номер комнаты
   (`0x6BDC00`, бит `+0x100 & 4`). Для улицы (комната 0) добавляются ещё
   источники соседнего менеджера (`+4 → +0x6A0`, если `+0x1A0 == 0`) и
   источники из пространственного запроса `0x6B66B0` вокруг центра
   комнаты.
4. `0x6C6800` вызывает метод `+0xC` у каждой записи комнаты, затем
   `0x6A2E20` завершает настройку.

В OpenHood это `ObjectOccluder::rect`, `ObjectOccluder::disc`,
`ObjectOccluder::transmission`, `ObjectOccluder::bound_points`,
`OccluderCluster::new`, `sample_centroid`, `chunk_walls`,
`chunk_clusters`, `light_chunk` (сумма на кусок) и `room_takes_light`.
Части-стены — `wall_runs` (`0x6A26C0`), `WallPart::new` (`0x6AB280`),
`WallPart::occluder`, `WallPart::skippable` и `wall_edge_key`
(`0x6ABF10`, `0x6AB1B0`), `WallPart::takes_texels` и `WallPart::place`
с `WallTexelPool` (`0x6AC000`, `0x6AC480`); клетки — `LightingCell` и
`RoomCells`. Источник комнаты с методами `+0x24` и `+0x4C` — `RoomLight`
(`LightShape` выбирает вид), запись текселей — `write_chunk`, шаг 2 —
`light_walls` с описанием комнаты `RoomPass`. Сетку
наполняют `cell_rooms`, `wall_sides`, `wall_kind`, `LightingCell::set_wall`
и `CatalogWall::layers`. Поля `+0x88`, `+0x90`, `+0x94` каталожной стены
читает `oh_formats::catalog_wall` (формат — `docs/formats/catalog-wall.md`). Шаги Ньютона у `rsqrt` в модуле теперь
идут в порядке TS3W, `(r·r)·x`.

В OpenHood это `WallOccluder`, `count_junctions`, `trace_walls`,
`trace_objects` и `light_visibility`.

Шаг 1 при неудаче сразу переходит к шагу 8.

Расчёт комнат ограничен временем кадра, а не числом точек. Каждый кадр
`0xADB8F0` проходит решатели этажей. Он ничего не делает при сброшенном
`+0x18` или установленном `+0x4E` менеджера. Бюджет кадра в миллисекундах
даёт `0xADB120`:

| Условие | Бюджет |
|---|---|
| `WorldManager` (`0x11ECBC4`) есть и его режим `+0x1B4 = 0` | 1000 |
| объект участка (`0x6FDE10` → `0x6FDC80`) активен, `+0x4F` | 30 |
| объект участка активен, без `+0x4F` | 15 |
| иначе, `+0x4F` | 10 |
| иначе | 5 |

Режим `WorldManager` равен 0 в обычной игре (конструктор `0xC671E0`).
Значения 1–3 ставит запуск редактора мира (`0xC6D970`; 3 — `saveInGameMode`,
2 — `editInGameMode`). Поэтому в обычной игре на освещение уходит до секунды
за кадр. `0xADB8F0` переходит к следующему решателю, пока не истёк бюджет.
Решатель `0x6A8BA0` обновляет две свои поверхности, затем `0x6A4800` и
`0x6A88B0`. Тот собирает комнаты, которым нужен опрос, и для каждой в шаге 3
вызывает `0x6A3F80` → `0x6A3C90`.

`0x6A3C90` ничего не делает, пока глобальный признак `0x11CECC8 + 0x8D`
установлен. Иначе он гоняет автомат шагов, пока не истёк бюджет. Внутри
расчёта точек `0x69E8A0` считает точки (`+0x170`) и через каждые `+0x16C`
(сначала 10, `0x6A2309`) сверяет время. При превышении он ставит
`+0x16C = 1 + trunc(0.2 · бюджет · точки / время)` и прерывает шаг; шаг
продолжится в следующем кадре с того же места (`+0x630`, `+0x634`).
Признак `+0x164` (ставит конструктор `0x6A20D0`) включает этот учёт.
Синхронный расчёт `0x6A3EC0` снимает его, ставит шаг 0, состояние 3 и
крутит автомат с бюджетом 60000 до выхода из состояния 3. Его вызывает
только `0xADBAD0` (все решатели) из `0xAEB3F0`. Это путь съёмки участка
(`0xADAE50`, `0xAD9E30`), а не загрузки.

Значит, число кадров до готовности этапа `0x14` в TS3W зависит от
скорости процессора. Воспроизводимы конечное состояние комнат и порядок
работы, а не номер кадра.

Шаг 8 (`0x6A0E00`) завершает уровень комнаты:

1. При флаге уровня `0xFF36A0` (только уровень 2) `0x69EFC0` обрабатывает
   блоки поверхностей 0 (`+0x1C4`) и 1 (`+0x2B4`).
2. `0x69E950(1)` (только при `+0xE8`) передаёт блоки атласа `0x619160`
   в порядке поверхностей 0, 1, 3, 2, затем до четырёх блоков `+0x584`
   (через `0x1158AF0`). Затем помечает текстуры уровня (`0x6A8FD0`) и при
   `+0x629` общую `0x1158AF0`, вызывает `0x6A4660(0)` и сбрасывает `+0xE8`.
3. `0x6A08E0` для комнаты с объектом (`+0x10`/`+0x14` не ноль) шлёт через
   шину `0x44C470` сообщения `0x03FE5DFD` (объект, этаж решателя `+0x88`,
   номер комнаты `+0xC`, индекс решателя `0x6A44F0`, поля `+0x1C`, `+0x24`,
   `+0x20`, `+0x28`), `0x03FE8BA9` для обычной комнаты (без `+0x18`) и
   `0x05482A81` (объект, этаж, комната, уровень `+0xF4`). Их принимают только
   рендереры: `0x03FE5DFD` — менеджер стен `LotRenderer/WallRenderManager`
   (`0xC52AA0`, `0xC58F70`), `0x03FE8BA9` — `FloorRenderManager`
   (`0xAA5270`, `0xAA5D30`), `0x05482A81` — облака погоды (`0xA508C0`).
   Скриптам они не видны.
4. `+0xEC = 9`; владелец решателя получает `0x6C4870(комната)`; `0x69EA70`
   планирует следующий уровень.

Применяет результат (`0x69F5F0`, после него комната отпускает этап
`0x14`) только получатель `0x03FE5DFD`. Обработчик `WallRenderManager`
`0xC4F3C0` (вызовы из `0xC5005B` и `0xC5A03A`) находит решатель по
объекту участка (`0xADBCC0`). Если решателя нет, он ничего не делает.
Иначе он при необходимости обновляет куски стен всех семи слоёв и в
любом случае вызывает `0x6A8870(номер комнаты)`. Тот находит комнату
решателя, вызывает `0x69F5F0` и копирует её запись `+0x100` в карту
решателя. Комната без объекта (`+0x10`/`+0x14` равны нулю) сообщения не
шлёт и этап не отпускает. Значит, для готовности каждой нужной комнате
достаточно одного полного прохода автомата (шаги 0–8) и доставки
сообщения.

**Сглаживание** (`0x69F650`). Работает только на уровне `+0xF4 == 2`.
Делает `0x1158B1C = 2` прохода, в каждом — все части комнаты
(`+0xD8..+0xDC`). Область части — включающий прямоугольник
`[x0, y0, x1, y1]` из блока `+0x58 + 32·d` (`0x6AB0C0`). Атлас — `+0x680`,
шаг строки в байтах — `+0x684`. Среднее двух текселей считается побайтно с
округлением вверх: `(a | b) − ((a ^ b) >> 1 & 0x7F7F7F7F)`, далее `avg`.

По умолчанию (`0x11D02E4 == 0`, записей в него нет) фильтр `[1, 2, 1]`
идёт на месте:

- по строкам, `y0..=y1`: `prev = p(x0)`; для `x < x1` значение
  `p(x) ← avg(p(x), avg(p(x+1), prev))`, где `prev` — исходное `p(x−1)`;
  на конце `p(x1) ← avg(avg(p(x1), prev), p(x1))`;
- по столбцам: верхняя строка копируется в буфер (два буфера по
  2048 текселей). Для `y < y1` текущая строка копируется до изменения, а
  `p(x, y) ← avg(avg(верх, p(x, y+1)), p(x, y))`. В последней строке
  `p ← avg(avg(верх, p), p)`. Для `y0` «верх» — сама строка `y0`.

При `0x11D02E4 ≠ 0` работает другая ветка: усреднение квадрата 2×2
вправо-вниз. Последний столбец там усредняется только с нижним соседом. В
последней строке TS3W `x1 − x0` раз усредняет тексель **столбца 0
атласа** с его правым соседом. Эта ветка не используется.

В OpenHood это `smooth_lightmap` и `smooth_region` (только ветка по
умолчанию).

Комнаты решатель заводит лениво, по номеру комнаты (`0x6A7A60`). Последний
запрошенный номер и комната кэшируются в `+0x3D0` и `+0x3D4`. Запись таблицы
`+0x230` получает два флага от поставщика комнат `+0x3B8`: `+0x71` из слота
`+0x2C` и `+0x70` из слота `+0x28`. Сама `LightingRoom` строится в `0x6A65B0`
и настраивается `0x6A1BC0`. Номер комнаты по точке ищет `0x6A7B10`: точка
переводится матрицей решателя `+0xE0`–`+0x110` в клетки участка и
проверяется по размерам `+0x264` и `+0x268`.

Источники света приходят от компонента Lighting объекта
(`Objects/LightingComponent`). Ресурс LITE компонент получает по ссылке из
OBJN (версия 2: двухбайтовый номер ключа и яркость). При подключении
к сцене `0x949450` вызывает `0x949220`. Тот отправляет сообщение
`1361A133` с GUID владельца и ключом LITE. Затем, если яркость не равна 1,
уходит `B361CC42`, а если все три канала цвета неотрицательны — `966EC80A`.
Отключение отправляет `5361C4C5`. Обработчик `0x6B1850` (`Renderer/
LightObjectMap`) разбирает сообщения. Для `1361A133` `0x6B1430` загружает
блок LITE (формат — в `docs/formats/lights.md`) и кэширует его по ключу
(`0x6B0E10`). Затем строит заслонки (`0x6B1190`) и источники решателя
(`0x6B0EF0`). Обработчик принимает ещё `09714EE4` и `3361F6C9`.

В OpenHood модуль `oh_world::lot_lighting` воспроизводит правила
готовности: `room_ready` (`0x69F540(0)`), `target_detail` (`0x69E710`),
`Solver::ready` (`0x6A5B50`), `accepts_shown_level` (`0xAE4D80`), таблицы
детализации и размер световой карты. `Light::bare_bulb`, `Light::spot`,
`Light::shaded_lamp`, `Light::tube` и `Light::area` считают вклад
источников по формулам выше. `WindowSun::new` повторяет `0x6BE900`, а
`Window::evaluate` — прямоугольное (три слагаемых) и круглое окно; признак
`open` (виртуальный `+0x1C(1)`), цвет соседней комнаты и состояние солнца
подаёт вызывающий. `WallPart::chunk_samples` и `WallPart::sample` строят точки выборки
стены (`0x6AC070`, `0x6ABDD0`) в том же порядке операций. `sum_lights` повторяет сумму `0x69FD60` (видимость подаёт вызывающий),
`compress`, `shade_texel` и `pack_argb` — `0x69EC40`,
вторую половину `0x6A31D0` и `0x60CD10`. Экспоненту `compress` считает
в `f64`. TS3W считает её на x87, точность которого задаёт режим FPU
процесса (Direct3D 9 без `FPU_PRESERVE` ставит 24 бита); младшие биты
могут разойтись. Затравка обратного корня и обратной величины там точная, а не
`rsqrtps`/`rcpps`; шаги Ньютона те же. Расчёта света, который переводит
комнату из состояния 4, ещё нет. Поэтому `lot_lighting_readiness`
просмотрщика по-прежнему сообщает неизвестное состояние.

В OpenHood сохранённая сцена начинает с активного участка. Дальнейшие запросы
учитывают приоритеты и проверенные пары LDES/LOT_LOCATION выбранного NHD.
Перед публикацией готовности рендерер проверяет GPU и состояния трёх
подсистем. Геометрия стен учитывает полноту чтения и подготовки; частично
загруженный набор сохраняет неизвестное состояние. Менеджер стен
`0xC5ABD0` через `0xB49550` и `0xB49500` выбирает основной граф
`312E7545:002E7B1E` и его атрибуты `B1422971:002FDACF`. Знаковый этаж
переводится в индекс плоскости высот вычитанием нижнего этажа LDES.
Каждый конец стены получает собственные нижнюю и верхнюю высоты.
Рёбра дополнительного графа `312E7545:002E7B01` рисуются как стены
категории 4 с подъёмом 0,1875 м над полом своего этажа (см. «Графы стен»
в `docs/formats/lot.md`). Этап `0x12` (`0xACB130`) обходит сетку клеток участка по всем его этажам
(`0xAC9460`) без повторов. Сетку заполняет добавление объекта на участок
(`0xACD140`): объект менеджера участка с компонентом Location попадает
в клетки своего прямоугольника на каждом этаже от нижнего этажа LDES.
Прямоугольник берётся из границ модели, а без модели это одна клетка
позиции (`0xABA470`), поэтому он не бывает пустым. Каждому посещённому объекту
Location обновляет вырезы стен по записи каталога (`0xB105B0`), а
VisualState получает бит `0x40` «на активном участке» (`0x960F90`).
Участок активен, если его ID совпадает с полем мирового менеджера
`+0x170`, которое пишет `World_SetActiveLotImpl` (`0x786B90` → `0xC63040`).
При смене бита VisualState заново отправляет сцене состояние видимости
(`0x9601D0`). В конце этап отправляет рендереру событие `0x068F4078`.
`World_SetActiveLotImpl` для загруженного участка (вид 1) выполняет
тот же обход без вырезов (`0xACBBA0`): снимает бит у прежнего участка
и ставит его новому. Загрузчик VisualState сбрасывает бит маской `FFE8991B`.

OpenHood выполняет обход при запросе готовности этапа `0x12`. Он отбирает
объекты, менеджер которых — этот участок, с Location на этаже не ниже
нижнего этажа LDES, и записывает им бит `0x40` по активному участку.
Смена бита обновляет ревизию состояния отрисовки модели. Вырезы стен
строит рендерер участка при загрузке. Без LDES этап остаётся неизвестным.
`World_SetActiveLotImpl` при смене участка выполняет тот же отбор:
прежний участок снимает бит, новый ставит. Ветвь `0xACF0C0` для прежнего
участка в состояниях мира `0xC9`, `0xCA` и `0xCC` (`+0x154`) не воспроизведена.
Асинхронная очередь пропов и текстур остаётся частью визуальной загрузки
и не определяет ответ селектора 0. Ошибки чтения, подготовки и проверки GPU
возвращаются монитору. Выгрузка снимает прежнюю готовность, а результат устаревшего кадра
не завершает новый запрос. Камерный отбор дополнительных участков и селекторы,
отличные от 0, требуют отдельной реализации.

В S07 проверка ищет точный ключ в смонтированной VFS и возвращает 0 или 1. Нативная обёртка Steam 1.67.2 передаёт весь ключ менеджеру ресурсов. Иное значение группы или экземпляра требует точного совпадения в текущем хосте.

##### Сборка расчёта комнат в OpenHood

`oh_world::lot_lighting_job` собирает этап `0x14` из воспроизведённых
частей. Для каждого этажа участка строится решатель (`LevelInput`).
Плитка заводится у каждой клетки сетки комнат, четыре четверти дают
комнаты треугольников (`cell_rooms`), а высота берётся из вершины
клетки. Биты стен ставит граф стен участка, а не отрисованные стены
(подробнее ниже). Комнаты решателя — все номера четвертей этажа. Клетка, где
есть несолнечная комната, получает биты `0x600` во всех слоях
(`0x6A86F0`). Тексели треугольников раздаёт курсор `+0x1E0`
(`0x6A7CF0`).

**Стены в сетке освещения.** Очередь строится из рёбер графа стен
(`312E7545:002E7B1E`) в порядке их хранения, затем идут все рёбра графа
платформ (`312E7545:002E7B01`). Ребро основного графа находит свою
запись в таблице атрибутов рёбер (`B1422971:002FDACF`). Поле
`WallEdgeAttributes::metadata` — порядковый номер ключа в таблице ключей
участка (`LOT_KEYS`). Этот ключ и есть каталожная стена ребра. У рёбер
платформ ключ всегда `Platform`. Ребро без записи или без ключа не
освещается.

Ключ разрешается так. Ключ не типа `9151E6BC` стены не даёт. Исключение —
набор забора (`0418FE2A`): в игре он может подставить свою стену, но этот
формат мы ещё не читаем, и такие рёбра пропускаются с сообщением.
Каталожная стена ищется сначала в пакете участка (сохранения несут свои
копии), затем в установленном каталоге (`oh-vfs`). Если стены нет, игра
берёт какую-то другую загруженную, но какую именно, не установлено.
OpenHood такое ребро пропускает и сообщает о нём. В очередь попадает
стена с нулевым полем `field_8c` и флагом `0x800`. Признаки `Platform`,
`Pool` и `Fountain` берутся из разрешённого ключа. Номер `PLATFORM_WALL_ID`
отрисовки для этого не нужен.

Ребро пишет в решатель уровня своей первой вершины. Обе стороны клетки
получают слои `CatalogWall::layers` (`write_wall_edge`). Рёбра с разными
уровнями концов, без верхней кромки или с нулевой высотой тоже
освещаются: отрисовка их отбрасывает, очередь нет. Если у стены нет ни
одного из флагов `0xE400` (`0x400`, `0x2000`, `0x4000`, `0x8000`), клетки
не меняются вовсе: биты прежних стен остаются. Иначе запись затирает все
семь слоёв бита. Значит, на общей стороне побеждает последняя стена.
Платформы идут после основного графа, поэтому на общих сторонах остаются
слои `Platform` (флаги `0xE849`: слой 0 снят, слои 1–3 стоят). Уровни
решаются раздельно, так что порядок обхода уровней на результат не
влияет.

Проверка крыши у `Attic` (категория 2). Если первый конец стены не лежит
на крыше своего уровня, стена «снаружи» и слой 0 снимается. Если лежит,
то же решает второй конец. Конец на отрицательном уровне не покрыт.
Крыша — это `RoofPiece` участка: углы `start` и `end`, уровень —
`floors[0]`, тип — `RoofStyle::kind` стиля крыши (`LightingRoof`; что
это те же поля, что читает игра, вероятно, но не доказано). Проверка
воспроизведена для прямоугольных типов 0–5 и 17–20 (`LightingRoof::coarse`,
`LightingRoof::exact`). Грубая проверка — попадание в прямоугольник углов.
Точная требует точного равенства координат конца и края крыши. Для
типов 1, 2, 18, 19 при коньке вдоль `x` годятся торцы по `x`. При коньке
вдоль `z` годятся ближний край по `z` и дальний, округлённый вниз. Типы 3
и 20 добавляют ещё дальний край по направлению от первого угла ко
второму. Типы 0, 4, 5 и 17 точную проверку не проходят. Конёк идёт вдоль
более длинной стороны. При равных сторонах игра читает настройку
участка, которая не установлена; такая крыша считается непроверяемой.
Для диагональных крыш готовы вспомогательные функции порядка углов и
четырёх диагональных линий (`roof_order`, `roof_diagonal`), но их грубая
проверка не установлена. Типы 6, 7 (круг), 21 (восьмиугольник),
диагональные и 14, 15 считаются непроверяемыми. Если покрытие решает
непроверяемая крыша или крыши участка не прочитаны, стена освещается как
покрытая (слой 0 остаётся). Число таких стен попадает в сообщения
просмотрщика (`RoomLighting::finish`), готовность этапа от этого не
меняется.

Каждая комната после подготовки ждёт 5 опросов (`+0x168`, `0x69EB00`).
Затем она за один опрос проходит автомат на уровне `+0xF4`:

- подготовку (рамку, части-стены, места в пуле, заслонки стен);
- шаг 2 — стены;
- проходы `+0x180`, `+0x270` и, у несолнечной комнаты активного
  решателя с кластерами заслонок объектов, `+0x360` (его включают
  кластеры, а не источники).

Сообщение `0x03FE5DFD` доставляется в следующем кадре и применяет
уровень (`+0x104`). Уровень растёт до `target_detail`. Бюджет кадра —
1000 мс, как у `0xADB120` в обычной игре, и проверяется между комнатами.
TS3W проверяет его и внутри шага. Готовность — `Solver::ready` с
`room_ready` по комнатам. Текстуры решателя считаются созданными.
Просмотрщик вызывает кадр задания перед отрисовкой сохранённого участка
(`OpenLot::advance_lot_lighting`). На Aurora Skies этап завершается на
седьмом кадре, расчёт занимает около 11 мс.

Для отрисовки задание отдаёт раскладку своих карт только для чтения:
`texture(level, detail, k)` — сами карты, `texels_per_cell(detail)` —
1, 2 или 4 текселя на сторону клетки, `applied_detail(level, room)` и
`level_detail(level)` — уровень, последний применённый к комнате или
наибольший на этаже (готовность этапа наступает раньше, чем комнаты
доходят до уровня 2), `floor_texels(level, x, z)` — начала текселей
четырёх треугольников клетки при четырёх текселях на клетку (у
обычной клетки все четыре равны `[4x, 4z]`, у разделённой стенами —
блоки в правой половине карты пола двойной ширины), `wall_parts(level,
detail)` — части стен с текселями в пуле стен этого уровня и их
комнаты: начало, направление, вид, клетка, длина и блок в пуле
(`details[detail].rect`, размер пула — `POOL_SIZES[detail]`). Каждый
расчёт комнаты заново раскладывает её части в пуле, а заполненный пул
начинается с первой полосы, поэтому блок части верен для последнего
расчёта комнаты на этом уровне.

##### Источники комнат из LITE

Список комнаты `+0xC8` строится из ресурсов LITE (`03B4C61D`), которые
называет компонент Lighting объекта (ссылка на ключ участка, яркость и
цвет в OBJN). Модуль `oh_world::lot_lighting_lights` и
`installed/room_lights.rs` делают так:

- Записи LITE проходят по порядку. Вид 3 и 11 — голая лампа, 4 —
  прожектор, 5 — лампа с абажуром, 6 — трубка, 7 и 8 — прямоугольное и
  круглое окно, 9 и 10 — площадные, остальные виды пропускаются.
- Окно даёт две копии: наружную и внутреннюю. У внутренней нормаль и
  ось меняют знак, а точка сдвигается на 0.1 по оси z записи до
  перевода в мир. Внутренняя копия прямоугольного окна получает
  признак «внутри», у круглого признак не ставится.
- Положение в мире: кватернион объекта, умноженный на √2, даёт строки
  поворота, к ним добавляется перенос; масштаба нет. Цвет записи у окон
  идёт в пропускание, их собственный цвет белый; у остальных цвет записи
  — исходный цвет, а рабочий цвет равен исходному, умноженному на
  яркость, пока источник светит. Яркость, отличающаяся от 1 не больше
  чем на 0.01, не применяется. Сохранённый цвет заменяет цвет записей,
  если все три канала не меньше нуля.
- Обычный источник светит, пока объект показан (бит 0 VisualState).
  Окно включается по правилу: днём (6:00–18:00) светит копия в
  несолнечной комнате, ночью — копия в солнечной комнате на этаже 0 и
  ниже; в обоих случаях копия-партнёр должна стоять в комнате другого
  рода. Партнёры назначаются, если у объекта есть окно и есть и
  внутренние, и прочие копии: все прочие получают первую внутреннюю, все
  внутренние — первую прочую. Копия без партнёра считает его солнечным.
- Комната источника — треугольник клетки под его точкой `(x, z)` в
  решателе этажа объекта (высота не важна). Вне решателя источник
  остаётся в комнате 0.
- В список комнаты попадают источники показанного объекта, которые
  светят, сумма цвета которых не меньше 0.003 и вид не меньше 3. Если у
  объекта есть запись вида 11, берутся только такие записи. На этаже 0
  улица (комната 0) собирает источники второй раз с того же этажа,
  поэтому каждый её источник входит в список дважды.
- Заслонки объекта образуют кластер комнаты под началом объекта, если
  объект показан. Кластеры включают проход `+0x360` и метки `+0xCC`.

Методы источника для следующих шагов: `RoomLight::nominal_intensity`
(номинальная яркость для масштаба комнаты: точечные — скаляр на
единичном расстоянии без косинуса, не больше 2, на средний цвет;
трубка и площадные — 1; окна — по цвету солнца, прямоугольное без
солнечного луча — 3) и `RoomLight::basis_color` (цвет для направленных
карт: без нормали, порога и заслонок; у точечных и площадных без
ограничения 2, с множителями 4.2 и 0.05; голая лампа берёт цвет до
яркости).

Что приближено:

- порядок источников — порядок объектов в потоке участка, а в игре —
  обход хэша по номеру объекта (число корзин не установлено);
- сетка мировых фонарей вида 11 для улицы не заполняется: как её
  заполняет игра, не установлено;
- объект в слоте другого объекта получает позу через родителя: мировая
  поза родителя, затем статическая матрица слота из его таблицы RSLT,
  затем сохранённая поза самого объекта. Если связь просит слот на кости
  рига (второй байт связи не ноль), объект не освещается и учитывается
  отдельно; так же учитываются объекты, у которых не нашлись родитель,
  таблица слотов, слот или у слота есть поправка, которой нет в таблице;
- ресурс LITE ищется по точному ключу: сначала в пакете участка, затем в
  установке. Если ключа нет ни в одном пакете и у группы нет ни одного из
  четырёх старших битов, ключ один раз пробуется с переключённым битом 27
  группы (номер не меняется). Объекты, чьих ресурсов нет совсем, — это
  содержимое, которого нет в установке (например, загрузки магазина в
  папке пользователя, которую OpenHood не читает); они только считаются;
- площадные источники пропускаются: раскладка их записи не разобрана;
- у круглого окна полуразмер для солнечного луча в игре не задаётся,
  OpenHood подставляет радиус;
- признак «открыто» у окон всегда «нет», цвет соседней комнаты — 0.7
  (их источники в игре не установлены);
- солнце окон — заглушка полудня (солнце сверху, небо по умолчанию);
- уровни решателя: этаж объекта берётся из Location, без него — 0;
- углы прожектора и абажура переводятся в радианы множителем 0.017459,
  край конуса — 12°, конец трубки — точка плюс нормированная ось,
  умноженная на длину.

#### Окружающий свет комнаты и масштаб яркости

Солнечная комната окружения не считает: в записи окружения проходов у неё
нулевой цвет, масштаб суммы источников остаётся 1. У остальных комнат на
каждом уровне детализации, до проходов, считаются цвет окружения, второй
цвет (для зондов объектов и симов) и масштаб (`lot_lighting_ambient.rs`).

- **Без источников.** Цвет и второй цвет — базовый цвет
  `(0.15, 0.15, 0.3)`, у участка с тёмной отрисовкой — `0.01` по всем
  каналам. Масштаб 1.
- **С источниками.** Берётся каждая вторая клетка рамки комнаты (столбцы
  снаружи, строки внутри), если хоть один её треугольник принадлежит
  комнате. В двух точках клетки, на полу с нормалью вверх и на 4 м выше с
  нормалью вниз, считается обычная сумма источников с порогом уровня, без
  заслонок. Суммы складываются, по каналам берётся наибольшая. Вес клетки —
  четверть числа её треугольников в комнате; к весу прибавляется тройная
  длина каждой части стены комнаты.
- **Масштаб.** Наибольшая номинальная интенсивность источников
  сравнивается с `0.2 ×` суммой каналов наибольшей выборки; берётся
  большее `m`. Масштаб равен `1/m` при `m < 1`, `3/m` при `m > 3`, иначе 1.
  Номинальная интенсивность: у ламп, прожекторов и абажуров — среднее
  каналов цвета, умноженное на `0.075 × яркость × усиление` (не больше 2);
  у трубок и площадных — 1; у окон — среднее цвета солнца окна
  `× 64 × 0.1`; прямоугольное окно без солнечного луча даёт 3.
- **Цвет.** Среднее (сумма делится на вес) умножается на масштаб. Для
  цвета окружения оно сжимается: при яркости `L` (сумма каналов) цвет
  умножается на `(0.1·L)^0.75 / L`. Оба цвета затем дотягиваются до
  минимальной яркости `0.35 ×` базового цвета: недостающая яркость
  добавляется долей базового цвета. Если `L < 0.0005`, цвет сразу
  становится этим минимумом. Цвет окружения ограничивается `[0, 0.35]`
  по каналу, второй цвет — `[0, 0.5]`.
- **Туман исследования.** У комнаты с туманом масштаб и оба цвета
  умножаются на 0.015. Набор таких комнат приходит от маркеров комнат
  (гробницы); пока маркеры не моделируются, он пуст
  (`LotLightingJob::with_ambient_state`).
- **Тёмная отрисовка участка** включается скриптом во время игры; пока
  флаг всегда выключен.

Цвет окружения попадает в запись окружения проходов; его прибавляет
только потолочный проход. Масштаб умножает суммы источников стен и полов.
Высота в той же записи — нижний пол решателя, поиск начинается со
`100000`.

#### Направленные карты освещения

У активного решателя есть свои четыре карты 64 × 64 (ARGB, по текселю на
клетку участка), они создаются при первом расчёте комнаты активного
решателя и сохраняются между комнатами (`LotLightingJob::basis_maps`).
Несолнечная комната активного решателя включает свой проход карт; раз
включённый, он остаётся включённым. Проход идёт по рамке комнаты
(столбцы снаружи) и пишет каждую клетку, хоть один треугольник которой
принадлежит комнате. Точка — центр пола клетки, поднятый на 0.5 м.

Для каждого источника берётся направление от точки к его положению и
веса на четыре мировые оси, наклонённые вверх: `(±0.8944, 0.4472, 0)` и
`(0, 0.4472, ±0.8944)`; вес — скалярное произведение, зажатое в
`[0, 1]`. Если сумма весов не больше `2^-23` по модулю, источник
пропускается (он ниже всех осей). Иначе его цвет без нормали делится
между картами в долях весов. Каналы зажимаются в `[0, 1]`, альфа равна 1.
Комната без источников пишет непрозрачный чёрный. Клетки вне карты
64 × 64 пропускаются.

Цвет источника для этих карт — отдельный метод модели источника, без
нормали и косинуса (`RoomLight::basis_color`, см. выше).

#### Активный решатель, уровни и показываемый этаж

Решатели создаются активными; активным остаётся решатель активного
участка (и всех участков на время снимка миниатюры). Просмотрщик
считает показанный участок активным. Целевой уровень комнаты выше 0
бывает только у активного решателя: комнаты показываемого этажа и
солнечные комнаты от этажа 0 до показываемого получают глобальный
уровень игры, остальные — 0. Глобальный уровень равен 2: настройка,
которая понизила бы его до 1, нигде не записывается. Показываемый
этаж при загрузке — сохранённый этаж показа участка, как он записан.
Смена активного участка (сброс расписания комнат и освобождение карт)
не моделируется.

Пока не воспроизведено, значения текселей от этого зависят:

1. источники комнат: список `+0xC8` строится из LITE (см. выше), но с
   приближениями: порядок, улица без мировых фонарей, площадные
   источники, объекты в слотах на костях рига и содержимое вне установки,
   состояние окон;
2. часть стен графа: рёбра с наборами заборов и с отсутствующей
   каталожной стеной пропускаются, а `Attic` под непроверяемыми крышами
   считаются покрытыми (см. выше). Ячейка отделки стороны в клетке не
   хранится: её смысл не установлен;
3. туман исследования и тёмная отрисовка участка (входы есть, источников
   данных нет).

## Визуальные наложения (`World_ObjectSetVisualOverride`)

Вызов (VA `0x78D180`) отклоняет массив длиннее девяти значений и
неизвестный объект. Иначе он отправляет сцене сообщение `0x24`: вид
наложения, до девяти значений и признак снятия, равный нулю
(`0x95FEA0` → `0x95F8B0`). Ответ `true` не зависит от того, что сделает
сцена. Сцена разбирает вид в `0x6FF190` по таблице переходов `0x6FF83C`:

| Вид | Ветвь | Действие |
| --- | --- | --- |
| 6 | `0x6FF5D8` | включает эффект `Renderer/AlienFixupLOD` (`0x0CD37D4A`), при первом вызове создаёт его; значения не читаются |
| 7, 10 | `0x6FF641` | только при девяти значениях: заменяет эффект `Renderer/TanFixupLOD` (`0x2463AE7D`) новым с этими значениями; вид 10 задаёт женскую окраску |
| 8 | `0x6FF6C4` | матовое стекло (`FrostedGlass`): только без значений (null или пустой массив) заменяет свойство `0x0D646E03` новым |
| 9 | — | скорость струи фонтана (`ParticleJetRate`); OpenHood принимает только исходное значение `[1, 1]` |

OpenHood записывает эффекты видов 6, 7 и 10 в состояние модели
(`ModelDrawState`): значения и для загара признак женской окраски.
Отрисовка эти записи пока не читает. Вид 7 или 10 с другим числом значений
сцену не меняет. При загрузке Aurora Skies `SimTemperature` задаёт так
окраску кожи Сима `880F00E084407590` (вид 10, девять значений).

Вид 8 без значений OpenHood тоже записывает в состояние модели, как
свойство `0x0D646E03`. Тот же ключ снимает `World_ObjectRemoveVisualOverride`
с видом 8. Вид 8 со значениями сцену не меняет. Матовое стекло включает
`Vehicle.EnableFogSnow`; при загрузке Aurora Skies так вызываются 18 машин.

## Теплица

`World_IsPosInsideGreenhouseImpl(Vector3) -> bool` (VA `0x786D30`) ищет
участок под точкой (`0xC68990`). Вне участков ответ `false`. На участке
точка переводится в его локальные X/Z (`0xAB8540`), и вызов спрашивает
участок (`0xAB5290`). Ответ `true`, только если у участка есть теплица
(`Lot+0x31C`) и точка лежит строго внутри её круга (`0xAFEFB0`).

Теплицу участок строит при добавлении объекта (`0xACD140`). Нужны два
условия: установлен Seasons (`0xC88D80`, продукт `0x8000`) и у записи
каталога объекта выставлен бит 17 по `+0x9C` (`0xB01FC0`). Это вторичные
флаги OBJD: загрузчик каталога читает их начиная с версии `0x1A`
(`0xC98AC3`), как и бит 13 запрета снега. Участок запоминает последний
такой объект (`Lot+0x318`) и строит круг радиуса 23 вокруг его положения
(`0xB0AC80`).

OpenHood читает OBJD всех объектов участка. Если ни у одного нет бита 17,
он отвечает `false`. Иначе ответ требует порядка добавления объектов, и
вызов записывается как неподдержанный. На участке `AE66005049690620`
Aurora Skies таких объектов нет. Там `HarvestPlant.OnStartup` через
`UpdateSeasonalState` получил `false`.

## Своя настройка освещения

`World_EnableCustomLightRiggingImpl(bool)` (VA `0x786C70` → `0x6AFDA0`)
записывает флаг в менеджер освещения (`+0xDD`). После этого `0x6AFC70`
перечитывает `CustomLightRigging.ini` из каталога базовой игры и каталогов
дополнений 5–21. Флаг и прочитанные настройки использует только
отрисовка. OpenHood хранит флаг; отрисовки освещения в headless-загрузке
нет. Вызов делает `CASLogic.Init` при создании `CASLogic`.

## Смена модели объекта

`World_ObjectSetModel(u64, string, u32)` (VA `0x78C810`) строит ключ MODL
(`01661233`) из имени модели и группы продукта. Группу передаёт
`GameObject.SetModel`: `ResourceUtils.ProductVersionToGroupId` даёт
`(ProductID − 1) << 27`, у базовой игры это 0.

- Имя хешируется функцией `0x7CFDD0`: FNV-1 (32 бита) по символам UTF-16
  после `towlower`. Результат сворачивается в 24 бита:
  `(h & 0xFFFFFF) ^ (h >> 24)`. Пустой указатель даёт 0.
- Ключ равен `{instance: hash ^ group, group: 1 ^ group}`.
- Для группы 0 функция `0x7D80E0` проверяет, есть ли такой ресурс. Если его
  нет, она пробует ключ первого дополнения: `0x7D7580` для MODL меняет бит
  `0x08000000` и в группе, и в экземпляре. Этот ключ берётся, только если
  такой ресурс есть.
- Затем вызов сравнивает ключ с текущим ключом компонента Model по `+8`
  (`0x949D30`). Совпавший ключ ничего не меняет.
- Новый ключ обнуляет ключи `+0x18` и `+0x28` (`0x94C6F0`), загружает модель
  (`0x94AD20` → `0x94A7E0`) и ставит бит 0 в `+0x81`.

Компонент Model созданного объекта берёт начальный ключ из свойства OBJK
`modelKey` (`0x94AC4F`). У загруженного объекта это сохранённый ключ модели.
Перезагрузка модели (`0x94A7E0`) записывает новый ключ. Затем она ищет VPXY
с той же группой и экземпляром (`736884F1`, `0x93CF30`) и, если находит,
кладёт его габариты в `+0x60`. Не найденный VPXY оставляет прежние габариты.
После этого сцена получает сообщения `0x73477A1C` (модель) и `0x70F3BE97`
(габариты).

OpenHood сравнивает ключ с текущим ключом модели объекта. Новый ключ он
записывает и запоминает найденный VPXY как источник габаритов. Луч видимости
и `Query_GetObjectsInRange` берут коробку модели из этого VPXY, а без него —
из визуального прокси объекта. Материалы новой модели OpenHood привязывает
заново, а ревизию состояния модели увеличивает для перерисовки. Ключи `+0x18`
и `+0x28` (`0x94C6F0`) OpenHood у модели не хранит.

При загрузке Aurora Skies `Ingredient.PostConfiguration` у
`880F00E0843FFA70` получил ключ `01661233:00000001:0000000000BE547B`. Это
и есть сохранённый ключ, поэтому вызов ничего не изменил. Четырнадцать
ингредиентов, созданных при загрузке (GUID `F000…`), получили модели по
своим именам (`egg`, `apple`, `bananaEP6` с группой `0x58000000` и другие).
VPXY нашёлся для каждого вызова.

## Регулятор яркости

В TS3W 1.67.2 `World_LightGetDimmerImpl` (VA `0x78A600`) находит объект по GUID и возвращает поле +0x18 компонента Lighting. Для отсутствующего объекта или компонента результат равен нулю. Новый компонент получает 1.0 (VA `0x949670`). В OBJN версия 2 сохраняет яркость как `f32` после двухбайтовой ссылки на ресурс освещения (VA `0x949180`). У потолочного светильника `AE6600504B914040` в Aurora Skies сохранено 1.5.

`World_LightSetDimmerImpl` (VA `0x78A3A0`) записывает значение без ограничения диапазона и отправляет сообщение `B361CC42` с GUID и новым значением, включая повторные записи. OpenHood восстанавливает поле на сущности и синхронно уведомляет подписчиков мира. В headless P01 у мира нет подключённой сцены освещения.

В оригинальной визуальной сцене VA `0x6B0AB0` находит все зарегистрированные источники света данного владельца. VA `0x6BDD10` обновляет отдельный источник при абсолютном изменении множителя более 0.01. Для включённого источника обновлённый цвет равен базовому цвету, умноженному на яркость, для выключенного — нулю. Изменение хотя бы одного источника уведомляет сцену. Отрисовка и визуальная сверка этого светильника не входили в headless-проверку.

`World_LightSetColorImpl` (VA `0x78A410`) находит компонент Lighting и
вызывает `0x9496C0` с тремя каналами цвета. Цвет хранится в полях
+0x1C..+0x24 и не сохраняется в OBJN: запись `0x949180` содержит только
ссылку на ресурс и яркость. Новый компонент получает −1 во всех каналах
(`0x949670`). Если все три текущих канала неотрицательны и каждый отличается
от нового не больше чем на 2⁻¹⁶, вызов ничего не меняет. Иначе цвет
записывается и отправляется сообщение `966EC80A`. OpenHood хранит цвет на
сущности объекта с компонентом Lighting. Сцене освещения он пока не
передаётся.

## Глобальная группа при загрузке сохранения

`World_GetGlobalObjectManagerId` возвращает 64-битный ключ группы
из смонтированного графа сохранения. При обычном запуске, до
монтирования и после завершения диагностической попытки мост
возвращает 0.

В сохранении Aurora Skies каждый из 84 описанных участков
имеет одно вложение `Sims3.Gameplay.Core.Lot+SavedData`.
Среди 12 групп без дескриптора LDES такое вложение есть в одной
группе. Её ключ используется для штатного поиска глобального
`Lot.SavedData`. Индекс `OBJS` хранит одноосновные ссылки
на `ScriptObjectGroupData.mObjects`, список `System.Object`.
Читатель проверяет класс списка, тип массива, длину и границы
всех ссылок.

Ключ группы используется в нативном поиске. Значение
`UInt64.MaxValue` обозначает глобальный участок в управляемом
`LotManager`. [Жизненный цикл загрузки](LoadSaveManager.md)

`World_GetManagerIdForObject` читает текущий менеджер объекта (`0x784E90`).
OpenHood восстанавливает его для описанных участков и глобальной группы.
`World_MoveObjectToObjectManager` (`0x789420`) сравнивает текущий и запрошенный
менеджеры. При совпадении исходный вызов завершает работу. При различии он
снимает объект с прежнего менеджера и добавляет к новому.

Десять книг шкафа `AE6600504B9140C0` в Aurora Skies сохранены в глобальном
OBJN `EB58004F9F9FE770`. Их GUID лежат в диапазоне
`880F00E0843FA910`–`880F00E0843FA9A0`. `Inventory.MoveItemsToManager`
переносит их в `AE660050496908F0`, менеджер участка шкафа. Их Transform
содержит позицию за пределами мира и не привязан к родителю. Участок
регистрирует объект в `0xACDFC0`. В этой ветке `0xC8AE39` обновляет ID
участка в Location, сохраняя уровень и комнату. OpenHood обновляет оба ID,
сохраняя исходную координатную группу OBJN и мировую позу. Обработчики
уведомлений о смене менеджера и другие пространственные переходы
требуют реализации.

## Состояние лестницы

`World_ChangeStairStateImpl(lotId, stairId, state)` в TS3W 1.67.2 (VA `0x785840`) сначала ищет участок по первому аргументу. Нулевой ID даёт пустой результат. Остальные значения движок сравнивает с полным GUID узла в пространственной иерархии, затем проверяет тип найденного узла (VA `0xC60D30`, `0xC5FA60`, `0xC62D40`). Отсутствующий участок завершает вызов. У найденного участка движок получает менеджер лестниц (+0x2B4), по второму аргументу находит запись лестницы и передаёт её внутренний ID и флаг процедуре VA `0xB1F830`.

В Aurora Skies вызов для лестницы `59E7005090AFC0C0` передал ID участка `FFFFFFFFFFFFFFFF`. В нативном каталоге загруженных участков такого GUID нет. Фактический участок лестницы — `AE66005049690A80`. Для обычного участка VA `0xACA73D` вызывает чтение менеджера из ресурса `04A09283`. После таблицы лестниц следует таблица состояния с внутренними ID. VA `0xB1F830` при включении завершает работу, если найденное значение уже истинно, а при выключении — если записи нет. OpenHood проверяет эти условия по сохранению. Изменения, затрагивающие Build/Buy и геометрию лестницы, остаются в отчёте неподдержанных операций. Порталы этой же лестницы обрабатывает отдельный вызов RouteManager.

## Маркеры комнат

`World_SetRoomMarkerSeed` и `World_ClearRoomMarkerSeed` разрешают GUID
объекта, компонент Location и менеджер участка. Установка определяет
комнату по X/Z и этажу компонента Location. Очистка удаляет запись по GUID
в карте выбранного типа маркера. При загрузке участка движок создаёт карту
пустой и строит её вызовами установки.

У типа 2 карта хранит комнату для каждого GUID. Список отмеченных комнат
содержит уникальные ненулевые номера в знаковом порядке. Обновление
публикуется только при изменении списка, включая удаление последней комнаты.
OpenHood восстанавливает карту для самостоятельных объектов с подтверждённым
Location. Изменение списка отмечается отдельно, пока отсутствует доставка
события `0x0A02739F` сцене.

Тип 3 (`PublicRoom`) ведётся так же, но в отдельной карте менеджера
участка: `0xB547B0` выбирает её для типа 3 и общую карту для остальных
типов, а `0xB54740` после изменения вызывает обработчик типа. Обработчик
типа 3 (`0xB51E30`) берёт тот же отсортированный список ненулевых комнат и
при совпадении с сохранённым ничего не делает. Иначе он сохраняет список,
пересчитывает режим показа участка (`0xAB55F0`: значение 2 при непустом
списке вместо 3, флаги перерисовки) и ставит в очередь сообщение
`0x0A69558C` подсистеме вида участка (`0xB08AC0`, обработка около
`0xAA5F1F`); для изменённых комнат обновляются их наложения. Все читатели
режима (`0xAB2370` и вызовы из диапазона `0xA5FEA3`–`0xA657FE`) относятся
к отрисовке участка, управляемый код список не читает. OpenHood хранит
список типа 3 по участку, а изменение не считает неподдержанным: в
безэкранной загрузке нет вида участка, которому нужно сообщение.

Маркер уровня `LevelSkipMarker` наследует `RoomMarker`, и его `OnStartup`
вне режима строительства ставит семя типа 3 через `SetFlagsAndSeed`.
В P01 это объект `880F00E084405D00`.

При загрузке P01 светильник `AE6600504B914040` на участке `AE660050496908F0`,
этаж 1, комната 4, дважды очищает маркер типа 2 до первой установки.
Пустой список в обоих случаях сохраняется. Источник —
локальный анализ TS3W Steam 1.67.2, VA `0x78D6E0`, `0x78D7A0`, `0xC07000`,
`0xC07200`, `0xC05720`, `0xC08680` и `0xB54470`.

## Время восхода и заката

`World_GetSunriseTime` и `World_GetSunsetTime` возвращают десятичные часы
из полей нативного мира. При его инициализации значения копируются из
параметров неба `[MiscSkyParams]` в `SkyCommon.ini`. Точный ключ INI
`1F886EAD:00000000:5E20253AF53E517F` получен из имени `skycommon` без
расширения. Геттеры читают сохранённые поля мира без пересчёта по сезону,
игровому дню или текущему часу. Если параметр отсутствует в прочитанной
INI, нативный загрузчик использует 6,0 для восхода или 18,0 для заката.
При отсутствии активного мира оба геттера возвращают 6,0.

Для P01 значения прочитаны из установленной `Aurora Skies.world`
и равны 6,0 и 18,1. Управляемый `PostLoad` City Hall
`2A9E0050B9D0A980` запрашивает оба значения. Мост сохраняет их в состоянии
смонтированного мира. Случаи с собственной копией INI в `.nhd`, без
проверенного установленного INI или с другим порядком переопределений
пока требуют подтверждения. Источник — локальные `Aurora Skies.world` и
TS3W Steam 1.67.2, VA `0x784E50`, `0x784E70`, `0xC6248B`,
`0xC10CD0`, `0xC128C0` и `0x7D00F0`.

## Книги из каталога при загрузке книжного шкафа

При `BookshelfTallLibrary.PostLoad` на участке P01 фабрика создаёт семь книг по OBJD с экземплярами `03A6`, `03D3` и `09AF`. В их OBJK указан Model. Предикат фабрики VisualState (`TS3W.exe` Steam 1.67.2, VA `0x95F200`) проверяет маску Effect, Model и Script. Конструктор `0x95FBF0` устанавливает непрозрачный белый цвет, нулевой хеш геометрии и вес материала 1. Все 1 305 ранее сохранённых книг этих трёх видов в NHD имеют оба компонента. Фактический вызов непрозрачности с аргументами 1 и 0 оставляет цвет прежним.

Для этих книг три каталожные ссылки приводят к одному VPXY `736884F1:00000001:00000000008E0FC4` и MODL `01661233:00000001:00000000008E0FC4`. Мост открывает ресурсы в порядке приоритетов игрока. Выбор одного из четырёх именованных состояний геометрии извлекает соответствующие треугольники из IBUF для каждой группы MLOD. В том числе сохраняются группы с нулевым числом треугольников. Выбор одного из семи именованных состояний материала разрешает запись MTST в конкретный MATD с его текстурами. Очередь сцены сохраняет порядок изменения геометрии, сброса веса и назначения материала. Получатель обновляет данные отрисовки экземпляра по GUID. Нативные обработчики сообщений задокументированы по VA `0x6FFF50` и `0x7002B0`.

Проверка установочных ресурсов и пакетов состояния подтверждает треугольники и привязку шейдера. Отображение этого состояния на экране остаётся отдельным этапом. Диагностика сохраняет неподдержанные изменения цвета и материалы либо геометрию, для которых отсутствует проверенная привязка.

У сохранённого `BookshelfTallLibrary` с GUID `AE6600504B9140E0` нативное чтение первого индекса компонента Model (`0x94C0BB..0x94C0D6`) разрешает по таблице ключей непосредственно MODL `01661233:00000001:000000000031CA4D`. На основном и упрощённом LOD доступны состояния `HalfFull` и `Full`. У `BookshelfModern` с GUID `2A9E0050D2C45850` сохранённое состояние — `HalfFull`, а вызов запрашивает `Full`. В его MODL `01661233:00000001:00000000000E4AB1` ни одна группа такого имени не содержит. Поиск `0x68E8F0` возвращает первую совпадающую запись для ненулевого хеша. При отсутствии совпадения отрисовка `0x68F623` выбирает базовый диапазон индексов группы. Совпадение с нулевым числом примитивов пропускает отрисовку группы (`0x68FDB4`). Состояние экземпляра учитывает основной, упрощённый и теневые LOD по точным TGI. Обе полки прошли штатный `PostLoad` в прогоне сохранения.
## Проверка положения снаружи (`World_IsPositionOutsideImpl`)

Steam 1.67.2, `0x7850B0` → `0xB046C0`. Без загруженного мира или без участка в X/Z запрос возвращает `true`. Для обычного загруженного участка движок переводит точку в систему координат LDES и ищет геометрический этаж сверху вниз. В режиме `0xADD800` высота пола сравнивается с `Y + 0.075`, а положительные этажи также требуют `Y` выше поверхности земли плюс `0.075`. Дополнительная проверка наличия покрытия пола применяется в другом режиме выбора этажа.

На выбранном уровне попадание в объём крыши даёт `false`. Затем запрос читает сектор основной сетки комнат. Ненулевой ID проверяется по первому отсортированному списку из `05512255:005122C9:<lot>` (`0xB536D0`, `0xB51010`, `0xB4DA60`). При нулевом ID запрос читает сектор второй сетки. Ненулевое значение продолжает поиск этажом выше, нулевое завершает проверку результатом `true`. Загрузчик `0xB539EF` читает сетки `B125533A:002E7B0E:<lot>` и `B125533A:002E7CF1:<lot>` в этом порядке.

В Aurora Skies P01 на участке `AE66005049690AF0` тест проверяет наружную точку уровня 0 и внутренние точки уровней 1 и 2. Отдельно для 12 неподвешенных объектов выбранный этаж совпал с сохранённым Location. Ветви с неподдерживаемой геометрией крыши, неоднозначным участком или отсутствующими ресурсами, влияющими на результат, остаются строгими ошибками совместимости.
## Состояние призрака (`World_ObjectSetGhostState`)

Метод получает GUID, тип призрака и возраст, пол и вид Сима
(`AgeGenderSpecies`). Оригинал (`0x78D0F0` -> `0x95F6E0`) находит у объекта
компонент VisualState. Без объекта или компонента вызов ничего не делает.
Тип больше нуля ставит флаг `0x10000` в поле флагов VisualState (`+8`),
тип 0 его снимает. Затем оба значения уходят сообщением `0x22` объекту, и
сцена меняет вид модели.

`Sim.OnStartup` вызывает метод для призрака: тип равен его `DeathStyle`,
для робота EP11 тип равен 23. Для гостя голографической проекции тип 26.

OpenHood хранит тип и `AgeGenderSpecies` в VisualState объекта. Вид
призрака в сцене пока не рисуется.

## Место у дороги (`World_FindPlaceOnRoad`)

Метод получает идентификатор объекта, точку, вид места и выходные
`Vector3` и `Quaternion`. TS3W (`0x78B330`) ищет объект по GUID
(`0x939560`). Если точки нет, ответ `false`. Затем `0xC7A570` работает с
дорожной сетью мира (`World+0x5C`, формат в
`docs/formats/world-roads-network.md`):

1. Ближайшая дорога (`0xB7C930`). В список сети (`+0x30`) входят только
   дороги в порядке файла; тротуары лежат в другом списке (`+0x54`).
   Ключ дороги — расстояние от точки (X, Z) до её рамки (контрольные
   точки ± 6 м) по Z плюс по X; внутри рамки ключ 0. При пяти дорогах и
   меньше список сортируется вставками (устойчиво). При большем числе
   вызывается `std::partial_sort` до четвёртого элемента (`0xB7AF00`, куча
   `0xB79FF0`/`0xB78F40`), а просматриваются пять первых. Пятый — то, что
   оставила куча: прежняя вершина или исходный пятый элемент, а не
   пятый по ключу. Для каждой из них `0xB77770` проверяет рамку,
   расширенную на лучшее расстояние, берёт ближайший параметр t (как в
   проверках точек), зажимает его в [0, 1] и считает расстояние до кривой
   `√(dz² + dx²)`. Дорога лучше, если расстояние строго меньше.
   Вид 3 разрешает только тротуары, поэтому дорог не находит.
2. У дороги должен быть сосед хотя бы на одном конце (`vt+0x2C`):
   последняя ссылка этого конца указывает на объект сети. Иначе попытка
   повторяется с той же точкой 20 раз, и ответ `false`.
3. Смещение от оси по виду (ширина дороги 6, тротуара 1, `0x1184464`,
   `0x1184468`): 0 — (6 − 2)·0,5; 1 — (6 − 2)·0,75; 2 — 6 − 0,5;
   3 — 0,5; 4 — 0,5 на тротуаре, иначе 6 − 0,5; 5 — 6 − 2 − 0,4;
   остальные — 6.
4. Точка P и касательная T кривой в t считаются по степенной форме без
   подмены концов. Если `T.z² + T.x² ≤ 10⁻⁶`, ответ `false`. Направление
   `N = T · rsqrt` с двумя шагами Ньютона, боковой сдвиг
   `s = смещение · (N.z, 0 − N.x)`. Кандидаты `A = s + P` и `B = P − s`.
   Выбирается более близкий к исходной точке, при равенстве B.
5. Высота места — `0xC6A250` на уровне 0 с участками и без объектов, как
   у `World_GetTerrainHeightImpl`. Точка впереди — `A + N` или `B − N`, у
   неё своя высота. Вектор назад `D = норм(0 − (впереди − место))`,
   вправо `R = норм(вверх × D)` при вверх = (0, 1, 0), вверх
   `U = D × R`. Нормировка — `(z² + y²) + x²` и два шага Ньютона.
   Поворот — кватернион матрицы со столбцами R, U, D по ветвям
   `0xC7AC8C`: след `m22 + (m00 + m11) > 0`, иначе наибольший из
   `m00`, `m11`, `m22`; `s = √(1 + …)`, множитель `0,5 / s`.
6. Без объекта ответ `true`, место и поворот пишутся в выходы, если они
   есть. С объектом TS3W ещё проверяет его постановку (`0xC79BB0`) и при
   неудаче сдвигает точку.

OpenHood повторяет путь без объекта. Начальная оценка `rsqrtps` берётся
точной, поэтому последние биты могут отличаться. В счётчик
нереализованных попадают вызов с объектом, мир без дорожной сети и точки,
где OpenHood не может дать высоту пола участка. При загрузке Aurora Skies
все 340 вызовов идут без объекта и с видом 4.

## Места вдоль дорог (`World_FindPlacesOnRoad`)

Метод получает объект, список игнорируемых объектов, точку, вид места,
число мест и шаг, а возвращает массивы позиций (x, y, z) и поворотов
(x, y, z, w). Список игнорируемых объектов на ответ не влияет. При одном
месте игра идёт путём `World_FindPlaceOnRoad`. При нескольких местах
объект в поиске не участвует:

1. Дороги сети сортируются по тому же ключу рамки, что и в поиске одного
   места, но интроспективной сортировкой: медиана трёх (первый, средний,
   последний), разбиение Хоара, отрезки до 28 элементов, предел глубины
   2·⌊log₂ n⌋ с переходом на сортировку кучей и в конце один проход
   вставками. Порядок равных ключей задаёт сам алгоритм.
2. Дорога без соседей на обоих концах пропускается. Тротуаров в списке
   нет, поэтому вид места дорогу не отсеивает.
3. Начало — точка кривой при t = 0, сдвинутая внутрь вдоль единичной
   касательной на шаг, если на этом конце есть сосед и он не уличный
   перекрёсток (первый список перекрёстков сети), иначе на половину шага.
   Конец — так же от t = 1. Параметры начала и конца — ближайшие точки
   кривой, зажатые в [0, 1].
4. Пока параметр меньше конечного: направление — касательная, делённая
   на свою длину; место ставится сбоку, как в поиске одного места, но для
   вида 5 смещение 6 м. Квадрат расстояния от места до исходной точки
   считается в трёх измерениях. Подходящее место запоминается. Затем точка
   сдвигается на шаг вдоль направления, и берётся ближайший параметр.
   Откат больше чем на 10⁻⁴ заканчивает дорогу. Сдвиг меньше 10⁻⁴
   заменяется на шаг, делённый на длину касательной.
5. После дороги с номером больше 3 (считая пропущенные) поиск
   останавливается, если мест уже не меньше нужного.
6. Места сортируются по расстоянию той же сортировкой. Ответ `true`, если
   мест не меньше нужного. Возвращаются первые из них, но не больше
   нужного числа.

Место подходит, если по нему может пройти маршрут. На участке это решает
проверка следов участка в круге 1 см. В помещении на этом всё, снаружи
дальше идёт проверка мира. Вне участка проверки идут по порядку:

- Полоса у дальнего по Z края рельефа: место подходит.
- Мост в точке: если высота настила отличается от высоты места меньше
  чем на 0,1 м, место подходит.
- Карта ограничений мира (`05DA8AF6`) в целых метрах точки: вес 0,5 и
  больше закрывает место. Точка вне прямоугольника рельефа тоже не
  подходит.
- Рельеф не выше уровня моря (без воды −100): место не подходит.
- Пруд мира в точке: место не подходит.
- Препятствия тайлов маршрутов (`05CD4BB3`) в тайле точки и в соседних по
  X. Контур начинается в вершине вида 14 (младшие пять битов поля usage)
  и идёт по первой ссылке до возврата к началу. Вершины того же тайла
  считаются занятыми этим контуром. Точка внутри контура по правилу
  чётности (ребро берётся полуоткрытым по Z) или ближе 0,001337 м к ребру
  закрывает место.

OpenHood повторяет поиск без объекта и записывает вызов в нереализованные,
если место попадает на участок, к мосту, в полосу у дальнего края, если
у мира нет прямоугольника рельефа или он не начинается в нуле. При
загрузке Aurora Skies все 84 вызова идут без объекта, с видом 0, пятью
местами и шагом 16.

## Место для особого объекта участка (`World_FindGoodLocationForSpecialLotObject`)

Метод получает объект, объект-ориентир, участок и выходные `Vector3` и
`Quaternion`. Скрипт `Lot.EnsureLotObjects` ставит им почтовый ящик и
уличный мусорный бак жилого участка. Бак получает ящик как ориентир, и
ящик к этому моменту уже в мире. Если объекта или участка нет, ответ
`false`.

Позиции считаются в тайлах участка. Отступ e равен 1 на плавучем доме и
0 на остальных участках. Середины краёв: край 0 — (W/2, e), 1 — (W − e,
D/2), 2 — (W/2, D − e), 3 — (e, D/2), деление целочисленное. Объект
смотрит наружу: поворот в восьмых долях оборота равен 2, 0, 6 и 4 для
краёв 0–3.

Проход по краю k от середины M идёт по двум рядам: внешнему, затем на
тайл глубже. Длина L равна W − 2e для краёв 0 и 2 и D − 2e для краёв 1
и 3. Для i = 1…L сдвиг o равен 0, +1, −1, +2, −2, … Координата вдоль
края равна `fmod(M + o − e − 0,5, L − 1) + e + 0,5`, со знаком делимого.
Поперёк края берётся центр ряда.

Кольца начинаются с прямоугольника от e + 2 до W − e − 2 и D − e − 2.
Стороны обходятся по порядку: низ (поворот 2), правый край (0), верх (6),
левый край (4), по центрам тайлов. Затем прямоугольник сужается на тайл
с каждой стороны.

Порядок этапов, первый успех — ответ:

1. Если ориентир есть, проход по краю, чья середина в мире (с Y участка)
   ближе всего к позиции ориентира в трёх измерениях. При равенстве
   берётся меньший номер.
2. Четыре прохода по краям, начиная с уличного края s. Это край, чья
   середина ближе всех (X, Z) к своей ближайшей дороге, как в поиске
   места у дороги. Середина, у которой касательная дороги не длиннее
   √10⁻⁵, не участвует. Без сети дорог s = 0.
3. Кольца.
4. Четыре прохода в смягчённом режиме. Край берётся (s + j) mod 4, а
   середина — края j. Игра делает именно так.
5. Кольца в смягчённом режиме, затем кольца без проверки объектов
   участка.
6. Случайные места. Генератор засевается счётчиком тактов процессора,
   поэтому этот этап не воспроизводится.

Тест места: точка лежит в [0, W] × [0, D] и уровень 0 входит в диапазон
уровней участка. Для почтового ящика и уличного бака дальше нужно одно:
пока проверка объектов участка включена, номер комнаты в определении
комнат 1 в четверти тайла под точкой на уровне 0 должен быть нулём.
У этих объектов нет компонента следа, нет размещения на стене и вырезов.
Флаги каталога не запускают остальные проверки теста размещения на
участке.

Ответ — точка участка на высоте пола уровня 0, переведённая в мир
поворотом участка вокруг Y и его позицией. Поворот объекта —
кватернион вокруг Y на угол участка плюс поворот места, где восьмая доля
оборота равна float `0x3F490FDA`. Угол участка больше 6,28319 при
загрузке уменьшается на целое число оборотов.

OpenHood повторяет поиск для объектов, у которых тест размещения сводится
к этим проверкам. Это видно по полям каталога: нет следа, нет размещения
на стене и вырезов, сброшены флаги, запускающие другие проверки. Вызов
записывается в нереализованные, если объект другой, если это сим и если
поиск дошёл до случайного этапа.

## Высота рельефа в точке (`World_GetTerrainHeightImpl`)

Метод получает X, Z и флаг учёта объектов. TS3W (`0x786200`) вызывает общую функцию высоты `0xC6A250` для уровня 0 с проверкой участков:

1. Точка вне мира даёт `-100`.
2. Для каждого участка, в ячейку сетки которого попадает точка, берётся пол уровня 0 (`0xAB8EE0`) и подъём фонтана `0.1875` (`0xB06A10`). Первая высота, отличная от `-100` больше чем на `2^-16`, становится ответом.
3. С флагом объектов TS3W дополнительно сравнивает высоту объектов (`0xB793F0`, `0xB745A0`) с картой высот.
4. Если высоты ещё нет, ответом становится карта высот мира (`0xC2A570`).

OpenHood находит участок под точкой так же, как для типа поверхности. Высота пола описана в следующем разделе. Вызов попадает в счётчик нереализованных, если точка попадает на два участка. В этих случаях возвращается `-100`.

### Высота с объектами

Из объектов в расчёт входят только дорожные мосты, и только если пол участка высоты не дал. Мосты перебираются с конца списка. Мост держит точку, если она лежит в рамке его сплайна, а ближайшая точка сплайна находится не дальше 6 м; за концами сплайна решает след объекта моста. Тогда высота настила моста сравнивается с картой высот, и ответом становится бо́льшая из двух.

Сплайн моста меняет его настройка. Она читает три маршрутных слота объекта моста. Если у сплайна не выставлен признак сохранения формы (поле `flag_b` сплайна в `oh_formats::world_roads`), настройка заменяет сплайн прямой от первого слота к последнему. Объект без трёх маршрутных слотов не настраивается, и такой мост точку не держит. Мосты настраиваются при перестройке кусков дороги в обновлении мира. Успевает ли она пройти до запросов скриптов при загрузке сохранения, не проверено.

OpenHood не воспроизводит высоту настила и момент настройки. Поэтому вызов с флагом объектов получает ответ только там, где точку не может держать ни один мост: ни по сплайну из файла, ни по прямой между слотами. Прямая проверяется с запасом 1 см. Там ответ совпадает с ответом без флага. Мост, у которого нет известного сплайна, или объект моста, чьи слоты и позу OpenHood не прочитал, оставляют вызов нереализованным. До версии 13 мост хранит собственную запись сплайна, и OpenHood её сохраняет.

### Фонтан под точкой (`0xB06A10`)

`0xB06A10` переводит точку в координаты участка (`0xAB8540`) и вызывает `0xB066E0` на уровне 0. Фонтан ищется в слое фундаментов участка `B125533A:0093D6D6` (`Lot/DeckFoundationLayer`, `Lot+0x2A4`, формат в `docs/formats/lot.md`). В каждой клетке слоя четыре продукта по секторам. Продукт — младшие 32 бита экземпляра каталожного фундамента `316C78F2` (`docs/formats/catalog-foundation.md`). Фонтан — фундамент вида 5.

Дробные части X и Z считаются от `floor`. Близкой к нулю считается часть с модулем не больше `2^-16`.

1. Обе части близки к нулю: точка в вершине. Вершина — X и Z, округлённые к ближайшему чётному (`fistp`), младший байт каждого. Опрашиваются четыре клетки вокруг: (x−1, z−1) с секторами +x и +z, (x, z−1) с −z и +x, (x, z) с −z и −x, (x−1, z) с +z и −x (таблица `0x1069DC0`). Достаточно одной.
2. Близка к нулю одна часть: точка на ребре. Для части X ребро идёт из (`floor(x + 0,5)`, `floor(z)`) в ту же X и Z + 1. Для части Z ребро идёт из (`floor(x)`, `floor(z + 0,5)`) в X + 1 и ту же Z (`0x784A10`). Сначала опрашивается сектор слева от ребра (`0xC47310`), потом слева от обратного ребра (`0xC473A0`). Это правило совпадает с поиском комнат по сторонам двери ниже.
3. Обе части равны 0,5 с тем же допуском: центр клетки `floor`, все четыре сектора, режим «любой».
4. Иначе клетка `floor` и сектор, в котором лежит точка (`0xAF9580`). При dx > dz: сектор −z, если 1 − dx > dz, иначе +x. При dx ≤ dz: −x, если 1 − dx > dz, иначе +z.

Клетка опрашивается в `0xB00720`. Клетка вне участка или уровень вне диапазона LDES дают «нет». `0xAB7ED0` идёт по выбранным секторам по порядку −z, +x, +z, −x. Пустой сектор (`-1`) даёт «нет». Продукт, отличный от найденного ранее, допустим, только если оба есть в каталоге и их вид одинаков (`0xB04190`). Иначе ответ «нет». В режиме «любой» пустой или несовместимый сектор останавливает перебор, и остаётся найденный продукт. Фонтан есть, если итоговый продукт есть в каталоге и его вид равен 5.

Каталог фундаментов (`0x11ED034`, поле `+0xAC`) TS3W заполняет при загрузке из всех ресурсов `316C78F2` по экземпляру (`0xC92400`). Поиск `0xC8BC40` идёт по возрастанию экземпляра и сравнивает младшие 32 бита. OpenHood берёт победившие ресурсы VFS этого типа в том же порядке. Если один экземпляр встречается в нескольких группах, вызов записывается как нереализованный. Если у участка нет слоя фундаментов, TS3W создаёт пустой слой (`0xAC9B61`), и фонтанов на участке нет.

В сохранении P01 слой есть у всех 84 участков. Фонтанные продукты `137CE4C0` и `9E892AC4` (вид 5) лежат на 18 участках.

## Тип поверхности в точке (`World_GetTerrainTypeImpl`)

Метод возвращает флаги `TerrainType`. Оригинал (`0x789890`) проверяет
точку по порядку. Сначала идут проверки только для уровня 0. Если высота
рельефа ниже уровня моря, это море (`2`). Если точка попадает в пруд мира
(`0xC60E70`), это пруд (`8`). Затем, если точка на участке, он различает бассейн
(`0x40`), пруд участка (`0x80`), пол (`0x20`) и землю участка (`0x10`).
Вне участка остаются дорога (`4`) и обычная земля мира (`1`).

Высоту рельефа вне участков даёт карта высот мира. За пределами мира она
равна `-100`. Уровень моря хранится в ресурсе воды мира
(`docs/formats/world-water.md`). В Aurora Skies он равен `10.1`.

На участке высоту для уровня 0 даёт пол уровня 0 (`0xAB8EE0`): высота сетки
`B125533A:0093D6D4` в точке плюс Y начала участка. Сначала `0xAB8EE0`
переводит точку в координаты участка и сдвигает её на `0.01` внутрь по каждой
оси, где она вышла за край: отрицательную координату увеличивает, большую
ширины или глубины участка уменьшает. Если точка и после сдвига вне
`[0, ширина] × [0, глубина]`, ответ — `-100`, и `0xC6A250` считает, что пола
нет. В Aurora Skies так отвечают 74 точки у краёв участков: маршрутизация
относит их к участку, а сетка пола их не покрывает. Если комната у точки —
фонтан (тип 5), `0xB06A10` поднимает высоту на `0.1875`. Вода пруда мира
(`docs/formats/world-pond.md`) должна стоять выше этой же высоты.

Проверка самого участка идёт всегда на уровне 0, даже если вызов передал
другой уровень: клетка точки получает уровень 0 и зажимается в границы
участка (`0x784AD0`). Порядок такой:

1. Бассейн (`0x40`): комната типа 3 или 6 в клетке на уровне 0 или −1
   (`0xAD1C00`, `0xAD1B90`).
2. Пруд участка (`0x80`): у сектора клетки, где лежит точка, обе вершины
   его внешнего ребра залиты водой участка (`0xAB19F0`). Вода участка описана
   в `docs/formats/lot.md`.
3. Пол (`0x20`): в клетке есть ненулевой идентификатор узора пола (`0xA8FA60`).
4. Иначе земля участка (`0x10`).

OpenHood воспроизводит море вне участков и весь путь на обычных участках.
Типы комнат пока не моделируются. Комната 0 считается улицей, то есть не
бассейном и не фонтаном. Вызов записывается как неподдержанный, если ответ
зависит от другой комнаты, от области пруда мира, внутри границ которого
лежит точка, или от узора пола. Так же записываются дороги, обычная земля
мира и другие уровни вне участков.

Рыболовное место `FishingSpawner12` (#7308 при загрузке P01) стоит на
участке `AE66005049690C10` в выкопанном пруду. Пол уровня 0 под ним лежит
на высоте около `9.93`, ниже моря `10.1004`. Вокруг только улица, поэтому
подъёма нет, и TS3W отвечает «море» (`2`). Пруд участка эта точка тоже
прошла бы, но проверка моря идёт раньше.

## Комната точки и комнаты по сторонам двери

`World_GetRoomIdAtPosImpl` в Steam 1.67.2 выбирает участок по X/Z (`0x78ADF0`) и читает выбранную `eRoomDefinition` (`0x786F40`). При отсутствии участка или менеджера ответ `-1`. Значение определения вне 0–3 выбирает сетку 2. Для обычного участка `0xADD740` и `0xAB74C0` сравнивают Y с интерполированными высотами, затем используют середину между соседними этажами. Граница уровня 0 учитывает высоту поверхности воды участка `05FF6BA4:00FF2067` (`0xAEC0A0`) и допуск `0.075`. Без воды эта поверхность на 1 ниже пола уровня 0. Для специальных подводных участков и участков с затопленной границей требуется отдельная ветвь этого запроса.

`World_GetRoomIdImpl(lot: u64, location: LotLocation, definition: i32) -> i16`
(`0x785210`) ищет участок (`0xC62D40`) и его менеджер комнат (`+0x298`).
Без них ответ `-1`. `LotLocation` передаётся по значению, 12 байт:
`mX: i32`, `mZ: i32`, `mLevel: i8` (смещение 8), `mRoom: i16` (смещение 10).
Точка `(mX, mZ)` берётся как `f32` без сдвига к центру плитки. Вместе с
этажом и флагом 1 она уходит в `0xB499D0`. Тот берёт сетку
`definition` без проверки границ. OpenHood для значений вне 0–3 записывает
вызов как неподдержанный. `0xAF9770` округляет X и Z вниз и хранит младший
байт каждого. `0xC05430` читает эти байты со знаком: `mX = 257` даёт плитку
1, а `mX = 255` — плитку `-1`. Сектор выбирает `0xAF9580`: в углу плитки это
код 8, то есть четвёртый сектор (`dx ≤ dz`, `1 − dx > dz`). Слой равен этажу
минус нижний этаж участка. Плитка или слой вне сетки при флаге 1 дают
`-1`.

`World_GetDoorRoomsImpl` (`0x7981F0`) использует направленные стеновые вырезы каталога OBJD и положение объекта на участке. Нативный загрузчик `0xC98BA0` читает 24 байта на запись. Первые 16 байт дают две пары `f32` X/Z, следующие `u32` задают режим и индекс ключа маски. Обычные вырезы идут парами. Запрос поворачивает и размещает первую запись каждой пары, округляет вершины, находит сектор с каждой стороны и возвращает обе комнаты в порядке направления (`0xC46B40`, `0xC47310`, `0xB487F0`). Знаки, повторяющиеся комнаты и порядок сохраняются при переносе `SAFEARRAY(I4)` через мост Mono. Поддержаны вырезы режима 0.

Поворот берётся из Location (`0xC899D0`): угол делится на π/4 и округляется до ближайшего с чётным при равенстве (`0xAFD6C0`), остаток по модулю 8 даёт восьмую часть оборота. `0xC46B40` поворачивает отрезок A→B выреза по этому значению. Чётные значения — обычный поворот на 0°, 90°, 180° и 270°: (x, z) → (x, z), (z, −x), (−x, −z), (−z, x). Нечётные устроены иначе. Признак «B.x > A.x не совпадает с A.z > 0» выбирает, у какого конца менять знак координаты, а к ней прибавляется номер пары `t`, который вызывающий код передаёт четвёртым аргументом (`0x7983F2`):

- 1: X = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`; Z = (−A.x, −B.x);
- 3: X = (−A.z, B.z) при признаке, иначе (A.z, −B.z), минус `t`; Z = (−A.x, −B.x);
- 5: X = (−A.x, −B.x); Z = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`;
- 7: X = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`; Z = (A.x, B.x).

После сдвига на X/Z из Location и округления до байта (`0xC46AA0`, `0x784A10`) `0xC46EF0` выбирает клетку стороны отрезка и `0xC47040` маску секторов. Для прямого отрезка это один сектор: B выше по Z — клетка (A.x − 1, A.z), сектор 1; ниже — (B.x, B.z), сектор 3; правее по X — (A.x, A.z), сектор 0; иначе (B.x, A.z − 1), сектор 2. Диагональ закрывает два сектора: вверх-вправо — (A.x, A.z), секторы 2 и 3; вверх-влево — (B.x, A.z), 0 и 3; вниз-влево — (B.x, B.z), 0 и 1; вниз-вправо — (A.x, B.z), 1 и 2. Поиск комнаты (`0xC05430`) берёт младший сектор маски. Клетка вне сетки комнат даёт 0: запрос передаёт нулевой признак, и `neg`/`sbb` в ветке выхода за границы возвращает 0.

На участке `AE66005049690AF0` сохранения P01 запрос комнаты вернул 0 у наружной точки и 26 у точки уровня 1. У `880F00E085F2AC20` из установленного OBJD `319E4F1D:00000000:0000000000000CC3` четыре пары сторон дают `[0,5,0,5,0,5,0,5]` на основной сетке и нули на сетке 3.

## Следы объектов

`World_ObjectEnableFootprint` (TS3W 1.67.2, VA `0x78D520`), `World_ObjectIsFootprintEnabled` (`0x78D570`) и `World_ObjectResetFootprintState` (`0x78D5B0`) находят объект по GUID и его компонент Footprint. Без объекта или компонента все три возвращают `false`. Enable и Reset при найденном компоненте возвращают `true` независимо от того, нашлась ли область с таким именем.

Компонент держит два ресурса FTPT (формат в `docs/formats/footprint.md`) и два массива текущих флагов, по слову на многоугольник. Первый массив соответствует списку областей размещения первого ресурса, второй — списку областей слотов второго. Бит `0x4` означает, что область включена.

Загрузчик компонента (`0x947B20`) читает ключи и массивы флагов, а указатели на ресурсы (`+0x28` и `+0x30`) остаются нулевыми, если ресурса нет ни в одном пакете. `0x947160` пропускает список с нулевым указателем, поэтому сохранённые флаги такого списка не читаются. В Aurora Skies у восьми объектов из магазинного набора (каталог `D653E65070B6FD32` из `StoreFix_Fixes.package`) нет ресурса `D382BF57:00000000:D653E65070B6FD32`. OpenHood строит для такого списка пустой набор областей и не сравнивает его сохранённые флаги.

У объекта, созданного скриптом, компонент Footprint есть, если он указан в списке компонентов OBJK (`0xC807312A`). Ключи ресурсов компонент берёт из свойств OBJK (`0x945E90`), которые ищутся по хешу FNV-1 32 имени в нижнем регистре. Свойство `footprintKey` (`0xFF0F8907`) даёт ресурс областей размещения, `0x389CED06` — ресурс областей слотов. Во всех OBJK базовой игры встречается только `footprintKey`. Ресурсы читает `0x948E20` (события 1 и 2, регистрация `0x949040`). Если число слов в массиве не совпадает с числом областей, массив размещения получает размер списка и копию заданных в ресурсе флагов, а массив слотов только меняет размер. У нового компонента оба массива пусты, поэтому флаги размещения равны флагам ресурса, а слова слотов равны 0. Без ресурса массив очищается. OpenHood строит такое же состояние при первом запросе к созданному объекту. Объект без компонента Footprint в OBJK отвечает `false`, как и в оригинале.

Если Enable или Reset у созданного объекта меняет хотя бы одно слово, оригинал передаёт объект в маршрутизацию (`0x833560`), а этот путь OpenHood для созданных объектов не моделирует. Такой вызов остаётся неподдержанным, и флаги не меняются. Вызов без изменения поддержан.

- Enable (VA `0x947160`) сначала ищет имя в первом списке. Если там есть хотя бы одна область с этим именем, у всех таких областей бит `0x4` ставится или снимается, а второй список не просматривается. Иначе то же выполняется во втором списке.
- IsEnabled (VA `0x946520`) возвращает бит `0x4` первой найденной области в том же порядке поиска; неизвестное имя даёт `false`.
- Reset (VA `0x947360`) возвращает всем областям авторские флаги из ресурсов.

Если хотя бы одно слово изменилось и сцена маршрутизации активна, движок заново регистрирует формы владельца в маршрутизации (VA `0x833560`). Enable после изменения дополнительно отправляет событие мира 46 (VA `0x790D60`) с GUID, хешем имени и новым значением. Диспетчер вызывает его синхронно, и управляемый `Sims3.SimIFace.World.OnFootprintChanged(ulong, uint, bool)` передаёт его подписчикам: `LotManager` вызывает `OnFootprintChanged` у игрового объекта, а `PathAdaptor` по этому вызову перепланирует маршруты. Reset событие не отправляет.

### В OpenHood

- Сохранённые флаги и ключи ресурсов читаются из компонента `C807312A` версии 3 в OBJN. Ресурсы FTPT читаются при первом обращении к объекту: сначала из смонтированного сохранения, затем из пакетов игрока.
- Динамические объекты, отсутствующий ресурс и несовпадение числа флагов с числом областей записываются как неподдержанный вызов. Enable и Reset в этом случае возвращают `true`, IsEnabled — `false`.
- Мост `FootprintBridge` в oh-compat заменяет вызов импорта в `ScriptCore.World.ObjectEnableFootprint`. Он вызывает экспорт `oh_world_enable_footprint` (0 — компонента нет, 1 — без изменений, 2 — изменено) и при ответе 2 вызывает `World.OnFootprintChanged`. Если вызов прошёл в обход моста, изменение записывается как неподдержанное событие `World.OnFootprintChanged`.
- Сохранённые формы типа 4 построены по флагам из сохранения. Первая группа контуров такой формы — это области размещения первого ресурса, у которых установлены биты `0x2` и `0x4`, переведённые из координат объекта в мировые (поворот вокруг вертикальной оси и сдвиг) и затем в координаты участка. На P01 это совпадает для всех 6 050 владельцев с одной формой с точностью до 0,02 м; расхождения порядка 0,005 м объясняются квантованием сохранённых вершин.
- После изменения флагов OpenHood перестраивает эту группу. Условия: у владельца ровно одна форма типа 4, его поза задана без родителя и без наклона, а контуры, построенные по сохранённым флагам, совпадают с кэшированной группой как наборы многоугольников с допуском 0,02 м. Тогда `RouteManager_RoutingBlockerCheck2d` проверяет отрезок по многоугольникам из текущих флагов с рамкой, расширенной на тот же допуск; пустой набор не загораживает. Если условие не выполнено (общие формы нескольких объектов, наклон, расхождение с кэшем), ответ для владельца остаётся неразрешённым до возврата к сохранённым флагам.

Синтетические тесты проверяют порядок поиска по спискам, изменение всех областей с одним именем, возврат авторских флагов, отказ при несовпадении списков, чтение компонента OBJN и перенаправление импорта в мост.

## Режим правки из World Builder (`World_IsEditInGameFromWBModeImpl`)

Метод сообщает, запущена ли игра из World Builder в режиме правки мира. OpenHood так не запускается, поэтому ответ всегда ложь.

## Положение на участке (`World_GetLotLocationImpl`)

Метод находит участок под мировой точкой и возвращает его идентификатор. В `LotLocation` (12 байт: `int32 x`, `int32 z`, `int8` уровень, `int16` комната по смещению 10) записываются клетка участка, уровень и комната.

Вне участка возвращается 0, в `LotLocation` пишутся `x = z = -1` и уровень 0, поле комнаты не меняется. На участке координаты точки переводятся в систему участка и округляются вниз, уровень выбирается так же, как при поиске комнаты точки (`World_GetRoomIdAtPosImpl`), а комната берётся из сетки комнат выбранного определения `eRoomDefinition`. Если OpenHood не может вычислить уровень или сетку, вызов попадает в счётчик нереализованных и возвращает значения как вне участка.

## Положение на полу участка (`World_GetLotLocationAtFloorImpl`)

TS3W (`0x7850F0`) работает как `World_GetLotLocationImpl`, но выбирает уровень по-другому: `0xADD860` вызывает `0xAB78B0` с включённой проверкой пола. Комната записывается, только если у участка есть менеджер комнат (`Lot+0x298`).

Уровни перебираются сверху вниз. Уровень подходит, если точка выше его пола минус 0,075 (пол — треугольная интерполяция сетки высот этажей). Выше уровня 0 точка должна быть ещё и выше границы воды: высота сетки поверхности воды `05FF6BA4:00FF2067` плюс 0,075. Если сетки нет или точка лежит вне `[0, ширина] × [0, глубина]`, граница равна −10000 (`0xFC1478`). Для подводного участка (класс 1, подтип `0x50`) граница тоже −10000, а уровни до 1 принимаются без проверки пола.

Для остальных уровней `0xA8FBE0` проверяет пол на клетке. Номер клетки — координаты, усечённые `cvttss2si` до знакового байта.

- Уровень 0: клетка вне сетки участка подходит всегда; иначе нужен ненулевой бит секторов маски пола `B125533A:0093D6A5`. У плавучего дома отдельная ветвь `0x807B30`; OpenHood её не моделирует и записывает вызов в нереализованные.
- Уровни выше 0: клетка должна быть в сетке, и на ней нужны ненулевой узор хотя бы одного сектора `B125533A:0093DEB7` и ненулевой бит маски.

Если пол есть, `0xAD0A50` проверяет изогнутый бассейн под точкой: объект клетки типа 3 или 6 и попадание в эллипс записи `Lot/CurvedPoolManager` (`Lot+0x2C4`, `0xA56B90` → `0xA557F0`). При попадании поиск продолжается уровнем ниже. Менеджер при загрузке заполняется только из ресурса `0611B0E7` участка (`0xAD5082` → `0xACE4A0` → `0xAC79E0` → `0xA5A3A0`). Если такого ресурса нет, проверка всегда ложна. В P01 его нет ни в `.nhd`, ни в `Aurora Skies.world`. Для участка с этим ресурсом OpenHood записывает вызов в нереализованные. Если ни один уровень не подошёл, берётся нижний уровень участка.

Главный вызывающий — `GameObject.GetRoomIdOfSlot`: он берёт комнату точки слота.

## Границы мира (`World_GetTerrainExtentsImpl`)

TS3W (`0x7862D0`) обнуляет `Rect` и, если менеджер мира есть, копирует в него `World+0xB4`, `+0xB8`, `+0xBC`, `+0xC0`: минимальные X и Z, затем максимальные X и Z.

Минимумы читает `0xC65E00` из потока описания мира `90624C1B:00000000:1` установленного `.world`. Поток начинается с версии `u16`; у версий 2–12 за ней пропускается `u32`. Дальше идут начало мира X и Z (`f32`) и размеры по X и Z (`u32`, поля `+0xCC` и `+0xD0`). Максимумы дописывает `0xC62684`: размер, умноженный на целый шаг отсчётов рельефа (`+0x38` объекта рельефа), переводится в число с плавающей точкой (как беззнаковое), прибавляется к минимуму в точности x87 и сохраняется как `f32`.

OpenHood берёт шаг из карты высот мира и принимает только шаг 1: при нём размер совпадает с числом ячеек карты высот (у Aurora Skies `2048`, карта `2049 × 2049`). Иначе, а также без потока описания вызов попадает в счётчик нереализованных и возвращает нули. У Aurora Skies (версия 14) ответ `(0, 0, 2048, 2048)`.

## Главный вход участка (`World_GetLotMainEntranceLocationImpl`)

TS3W (`0x78E2A0`) берёт менеджер маршрутов мира (`0x8292D0`). Если его навигационный мир загружен (`+0x974`), берётся объект `+0x95C` и вызывается `0x631720`:

1. `0x628A90` отбрасывает идентификаторы `0` и `0xFFFFFFFFFFFFFFFF`, глобальную группу мира (`World+0xB0`, её `+0x48`) и участки без записи маршрутизации.
2. Запись маршрутизации участка хранит в `+0x14` номер портала главного входа. Читатель `0x623812` берёт его из LOT_LOCATION по абсолютному смещению 40 (смещение 24 в секции размещения). Значение `-1` означает, что входа нет, и ответ `false`.
3. GUID владельца портала собирает `0x7CFA30(2, 0x12, номер)`: `номер << 16 | 0x1205`. Это один из порталов границы участка: у каждого такого портала свой номер.
4. `0x62F760` выбирает порталы участка с этим владельцем. Если их нет, ответ `false`. Иначе `0x62F3B0` берёт начальную точку первого портала (`+0x14`). Локальные X и Z с Y = 0 переводятся в мир матрицей «из участка в мир» (`0x62EB40`, LOT_LOCATION смещение 123). Отрицательный уровень поднимается до 0. Высота — `0xC6A250` на этом уровне с участками и без объектов, к ней прибавляется 0.
5. В `Vector3` записывается мировая точка, ответ `true`. При `false` выходной вектор не меняется.

OpenHood читает номер из LOT_LOCATION сохранения и ищет портал в живом списке порталов участка; этот же список меняют `RouteManager_AddPortal` и `RouteManager_RemovePortals`. Высота берётся тем же расчётом, что у `World_GetTerrainHeightImpl`. Для входа выше уровня 0 и для точки, где высоту пола OpenHood не воспроизводит, вызов попадает в счётчик нереализованных и возвращает `false`. В P01 номер входа записан у участков `…05D0` (`0x18`) и `…0670` (`0x25`), у `…0680` он равен `-1`.

## Комната гробницы объекта (`World_GetObjectTombRoomIdImpl`)

Метод нужен объекту с компонентами Location и Transform; иначе возвращается -1. Точка берётся в мировой позиции объекта, опущенной на высоту над полом из компонента Location. Вне участка ответ -1, на участке — номер комнаты определения 0 в этой точке.

## Имя и адрес участка (`World_GetLotName`, `World_GetLotNameKey`, `World_GetLotAddressKey`)

Описание участка (LDES) хранит три ключа локализации после диапазона уровней: имя, описание и адрес. Для неизвестного участка все три метода возвращают `null`.

- `GetLotNameKey` и `GetLotAddressKey` возвращают ключ как есть, например `DOT08_World/Occupied/LotName:Lot12`.
- `GetLotName` возвращает строку из таблиц STBL языка игры. Ключ таблицы — 64-битный FNV-1 по кодовым единицам UTF-16 ключа в нижнем регистре. Если строки нет, возвращается сам ключ; пустой ключ даёт пустую строку.

Язык игры записан установщиком в `HKLM\SOFTWARE\Sims(Steam)\The Sims 3`, значение `Locale` (32-битное представление реестра). OpenHood читает его, переменная `OPENHOOD_LOCALE` его заменяет, без обоих используется `en-US`. Строки берутся из установленных пакетов и пользовательского контента, поскольку названия участков мира из магазина лежат там.

## Класс и флаги участка

`World_GetResidentialLotSubType`, `World_GetCommercialLotSubType`, `World_GetLotBuildBuyEnabledFlag` и `World_IsHouseboatLotImpl` получают ID участка. TS3W (`0x785500`, `0x785580`, `0x7880E0`, `0x788880`) находит участок у менеджера участков и читает поля, загруженные из LDES ([формат](../formats/lot.md#ldes-0xd063545b)):

- подтип жилого участка возвращается только для участка класса 0, подтип общественного — только для класса 1, иначе 0;
- флаг строительства и покупки — как записан в LDES;
- флаг плавучего дома — как записан в LDES или выведен для старых версий.

Для неизвестного участка подтипы и флаг плавучего дома равны 0, а флаг строительства — истине. OpenHood читает LDES участка из сохранения. Если сохранение не открыто или LDES не читается, вызов попадает в счётчик нереализованных. Сеттеры этих полей пока не реализованы.

## Углы и преобразование участка (`World_LotGetCornersImpl`, `World_LotGetWorldToLotTransformImpl`)

`LotGetCornersImpl` (`0x78A7A0`) возвращает `LotCorners` — четыре `Vector3`. X и Z — мировые углы, которые участок вычисляет при размещении (`0xAB4680`, поля `+0x134…+0x150`) из локальных точек (0, 0), (0, глубина), (ширина, глубина), (ширина, 0). Ширина и глубина берутся из размеров LDES. Перевод в мир (`0xAB2FD0`) округляет синус и косинус поворота до `f32` и даёт `X = X0 + (c·x + s·z)`, `Z = Z0 + (c·z − s·x)`. Y каждого угла — высота рельефа в этой точке (`0xC6A250` с участками и без объектов, см. ниже). Для неизвестного участка все поля равны 0.

`LotGetWorldToLotTransformImpl` (`0x786A90`) возвращает `Matrix44`, обратную повороту участка вокруг Y на его угол и переносу в его начало. Матрица в построчной записи: строки осей `(c, 0, s, 0)`, `(0, 1, 0, 0)`, `(−s, 0, c, 0)`, строка переноса `(−(c·X0 − s·Z0), −Y0, −(s·X0 + c·Z0), 1)`. TS3W строит её через кватернион половинного угла и его обращение с `rcpps` (`0xAB2C50`, `0xAB2D30`, `0xAB2F00`). Последний бит результата `rcpps` зависит от процессора, поэтому OpenHood вычисляет ту же матрицу напрямую из синуса и косинуса угла. Для неизвестного участка возвращается единичная матрица.

Если LDES известного участка не читается, оба метода попадают в счётчик нереализованных.

## Имя файла участка (`World_GetLotSaveFileName`)

TS3W (`0x789620`) возвращает указатель на часть пути `SaveFilePath` участка (`ObjectGroup+0x60`, распределитель `Objects/SaveFilePath`) после последней обратной косой черты. Если черты нет, возвращается весь путь. Для неизвестного участка возвращается `null`, и управляемая обёртка отдаёт пустую строку. Строка принадлежит нативной стороне и не освобождается.

Путь записывается при чтении описания участка (`0xACF6A4`): `0xC713C0` ищет пакеты менеджера ресурсов с ключом участка и берёт первый, а путь — имя файла этого пакета (`vt+0x28`). Для участка сохранения это `.nhd` активного мира, например `Aurora Skies_0x0de07c8b.nhd`. OpenHood отдаёт имя файла смонтированного `.nhd` для каждого известного участка. В P01 LDES 84 участков есть и в `.nhd`, и в `Aurora Skies.world`. Порядок пакетов в списке `vt+0x48` менеджера ресурсов не проверен: если первым окажется `.world`, TS3W вернёт его имя. Значение попадает только в `Lot.mFileName`, которое читают отладочная подсказка `Lot.ToTooltipString` и команда `OnBuildBuyEnabledForLot`.

## Обновлённый участок (`World_LotWasRefreshedImpl`)

Метод получает ID участка и возвращает флаг участка «объекты обновлены при загрузке». Для неизвестного участка возвращается `false`. `Sim.OnLoad` по этому флагу отправляет Сима на сброс (`SetObjectToReset`).

Флаг ставится при чтении объектов участка, то есть OBJN `4D1A5589` с instance, равным ID участка (Steam 1.67, функция `0xC70320`). Участок без такого ресурса флаг не получает. Флаг ставится в любом из случаев:

1. Версия контейнера объектов участка меньше 16.
2. В таблицах зависимостей контейнера (сначала OBJK `02DC343F`, затем VPXY `736884F1`) есть строка, чей instance не найден в установленных картах подписей `94C5D14A` нужного типа, найден с подписью 0 или найден с подписью, которая плюс один не равна сохранённой. Проверяются все строки, включая повторы.
3. Хотя бы один объект участка загружен через запасной каталог (ветка `0x939EC9`, та же, что увеличивает счётчик подстановок OBJN).
4. Игра запущена с ключом `forceRefresh`.

Обновление объекта через основной каталог флаг не ставит.

### В OpenHood

При разборе сохранения хост хранит строки таблиц зависимостей каждой группы и для каждого объекта запоминает, через какой каталог он загружается. Подписи сверяются с картами из установленных пакетов и пользовательского контента. Контейнеры версии ниже 20 OpenHood не читает, ключ `forceRefresh` не передаётся. Если результат зависит от карт с разными подписями для одного instance или каталог объекта не определён, а других причин для флага нет, вызов записывается как нереализованный и возвращает `false`.

## Пруды (`World_GetNumPonds`, `World_GetAllPondIds`, `World_GetPondAtPoint`, `World_GetPondInfo`, `World_GetPondLevelImpl`, `World_FindPondRepresentativePositions`)

Первый аргумент `ulong` — полный id объекта участка; 0 означает пруды мира. Форматы — в `docs/formats/world-pond.md`.

- **Мир (0):** `GetNumPonds` — число прудов N, `GetAllPondIds` — 1…N. `GetPondAtPoint` — номер первого пруда с водой в точке плюс один (вода под мостом не считается), иначе 0. `GetPondInfo(id)` для id 1…N пишет четыре угла рамки на высоте воды — (max X − 1, max Z − 1), (max X − 1, min Z), (min X, min Z), (min X, max Z − 1) — уровень воды и id; позицию-представитель, лучший прямоугольник и id объекта не трогает. `GetPondLevelImpl(x, z, out level)` — уровень того же пруда или −100 и `false`; видит только пруды мира. `FindPondRepresentativePositions` для мира отвечает `false`.
- **Участок:** `GetNumPonds` — число записей участка (0 для неизвестного участка), `GetAllPondIds` — их id в порядке файла (для участка без прудов `true` и пустой массив, для неизвестного — `false`). `GetPondAtPoint` переводит точку в координаты участка (нужно 0 ≤ x ≤ ширина и так же по Z), берёт ближайшую вершину `floor(x + 0,5)`, `floor(z + 0,5)` и возвращает положительное значение сетки прудов, иначе 0. `GetPondInfo` ищет первую запись, чей id совпадает как знаковое 16-битное число, и заполняет все поля: позицию из записи, углы рамки A и прямоугольника B (дальние края − 0,9, ближние − 0,1, в том же порядке, повёрнутые и сдвинутые как участок, на высоте воды), уровень, id (не меньше 0) и id объекта. `FindPondRepresentativePositions` — x, y, z позиции каждой записи; без прудов `false`.

Раскладка `PondInfo` (0x80 байт): позиция `+0x00`, углы рамки `+0x0C…+0x30`, углы лучшего прямоугольника `+0x3C…+0x60`, высота воды `+0x6C`, id `+0x70`, id объекта `+0x78`. При `false` структура и массивы не меняются. Массивы для `GetAllPondIds` и `FindPondRepresentativePositions` подменяет слой совместимости (`PondBridge`): вызов обёртки уходит в `oh_world_pond_ids` и `oh_world_pond_positions`.

## Уровень отображения участка (`World_LotSetDisplayLevelImpl`, `World_LotChangeDisplayLevelImpl`, `World_LotRoofUpImpl`, `World_LotGetDisplayLevelInfoImpl`, `World_SetActiveLotImpl`)

У каждого участка своё состояние: показанный уровень, уровень при
загрузке, нижний и верхний уровень.

- **Загрузка.** Показанный уровень берётся из описания участка (LDES):
  это третье слово после диапазона уровней, перед ним два float. Значение
  кладётся как есть, без зажима, и становится уровнем при загрузке.
  Диапазон — диапазон уровней из того же описания. При сохранении игра
  пишет туда текущий уровень.
- **Set** зажимает уровень в диапазон. Сверху можно подняться на один
  уровень выше верхнего («показать всё»), но только если на верхнем
  уровне начинается хотя бы одна крыша участка: деталь ресурса крыш,
  первый этаж которой равен верхнему уровню. Если уровень не изменился,
  Set ничего не делает.
- **Change** — шаг ровно на один уровень вверх или вниз с тем же зажимом.
  Пустые этажи пропускает скрипт, вызывая Change несколько раз.
- **RoofUp** (`0x786480` → `0xAC2190`) повторяет Set (`0xAC0570`) для уровня на один выше верхнего: при крыше на верхнем уровне показывается всё, иначе верхний уровень. Неизвестный участок не меняется.
- **LotDisplayLevelInfo** — шесть int: текущий, нижний, верхний, число
  уровней (верх − низ + 1), уровень при загрузке и наибольший доступный
  (верх + 1 при крыше на верхнем уровне, иначе верх).
- **SetActiveLot** запоминает активный участок.

Потребители. Физика включает этажи участка от нижнего до показанного:
луч фокуса звука видит у каждого участка только их. Проба `outside`
звука смотрит на активный участок: если он показывает уровень ниже 0,
вход равен 0. Ещё уровень влияет на рендер стен и выреза и рассылает
событие смены уровня; это пока не подключено.

### В OpenHood

Состояние лежит в `display_levels` и заполняется лениво из сохранения при
первом обращении к участку. При монтировании мира оно сбрасывается.
Неизвестный участок отдаёт нули.

## Сим на крыше (`World_IsOnRoofImpl`)

`World_IsOnRoofImpl(id: u64) -> bool` (`0x7850C0`) находит объект и его
компонент Location (`0x11ECF08`) и возвращает бит `0x20` флагов `+0x2C`.
Без объекта или Location ответ false. Загрузчик Location копирует
сохранённые флаги и только добавляет `0x2` и `0x10` (`0xC898DF`). Бит `0x20`
меняет лишь `0xC89620`. Его вызывают нативная маршрутизация `0xD04290` и
`0xB020B0` из `0xD06120`, а OpenHood их не воспроизводит. Поэтому мост
читает бит из сохранённых флагов Location в состоянии мира.

## Прямая видимость (`World_CanSeeObjectImpl`)

`World_CanSeeObjectImpl(eye: Vector3, target: u64, passThrough: bool) -> bool`
(`0x78F090`) вызывает `0x789DD0` с пустым списком пропускаемых GUID.
В пробе Aurora Skies после загрузки его вызывает
`ReactionBroadcaster.GetInRadiusSims`: глаза сима-источника (≈1,69 м над
позицией) смотрят на сима из результата запроса радиуса, в том числе на
самого себя.

Порядок проверки в TS3W 1.67.2:

1. Цель ищется по GUID. Нужны её физическое тело с формой и компонент
   положения с участком (`0xC62D40`). Иначе ответ — false.
2. Если видимый этаж участка (`+0x39C`) ниже этажа цели, `0xAC0570`
   временно поднимает его, а после проверки возвращает.
3. Луч идёт от глаз к центру формы цели (`0x686FD0`) с видом `0x10`.
   `0x686B40` превращает вид в маску `0x8FFFF`, к которой добавляется
   `0x10000`. Запись учитывается, если в её флагах и флагах её групп есть
   `0x10000`, `0x80000` (VisibleForLOS) и хотя бы один бит вида. Ближайшее
   попадание засчитывается только при доле пути меньше 1.
4. Если попадание — сама цель, ответ true. Если ничего не попало, ответ
   false. Попавшая запись из списка пропуска, а при `passThrough` ещё и
   двери (бит `0x4`), окна (бит `0x10`) и записи типа `0x65BAD16` с битом
   `0x2` сдвигают начало луча за точку попадания, и поиск повторяется.
   Любое другое попадание делает ответ false и возвращает GUID преградившей
   записи.

### Отрезок и цикл видимости

`0x686FD0` строит отрезок от глаз до центра цели. Если все три разности
по модулю не больше `FLT_EPSILON`, попадания нет. Направление
нормируется через `rsqrtps` с двумя шагами Ньютона; OpenHood берёт
точную обратную величину корня, результаты расходятся в последних
битах. Попадание принимается, только если `t / длина < 1`. Точка
попадания равна `глаза + направление · t`.

Цикл `0x789DD0`:

- нет попадания — false (цель должна попасть в луч сама, поэтому луч
  из глаз сима к центру его же капсулы, идущий изнутри, даёт false);
- попадание в цель — true;
- запись из списка пропуска (`World_CanSeeObjectImpl` передаёт пустой
  список) и открытый пол (бит `0x2`, тип формы `0x065BAD16`, проверка
  плитки `0x789A80`): если от точки попадания до центра цели меньше
  `0,05` (`0x106C770`), ответ true, иначе глаза переносятся на `0,04`
  (`0xFF2A58`) за точку попадания к цели;
- при `passThrough` стена с дверью (бит `0x4`) и запись окна (бит
  `0x10`) дают новые глаза за проёмом (`0x784B50`), иначе false;
- любое другое попадание — false.

У TS3W нет предела числа проходов. OpenHood прерывает цикл после 4096
проходов и записывает вызов как неподдержанный. Проходы через двери,
окна и пол ещё не восстановлены: функции мира, которые их проверяют,
пока отвечают «не поддержано».

### Ответ OpenHood

`sight::can_see_object` строит точно только капсулы симов-людей. Для
остальных источников записей индекса проверяется, что ни одна их запись
не может оказаться на отрезке от глаз до центра капсулы цели. Если это
не доказано, вызов записывается как неподдержанный и возвращает false.

- Цель должна быть человеком. У человека без положения нет тела, ответ
  false, как в TS3W.
- Каждый объект с компонентом Physics даёт тело. Капсулы других людей
  попадают в перебор. Тело сима на участке лежит в группе этажа. Если
  луч первым находит такого сима, ответ не поддержан: скрытие этажей
  OpenHood не повторяет.
- Модель с прокси VPXY даёт коробку (раздел «Физические тела объектов»).
  Если эта коробка пересекает отрезок, ответ не поддержан: группа записи
  и флаги видимого состояния не восстановлены. Сохранённый ключ модели
  указывает группу 0, а прокси в пакетах лежат в группе 1. Поэтому без
  точного совпадения берётся прокси того же экземпляра, если все его
  копии имеют один ключ. Нулевой ключ оставляет границы, с которыми
  компонент Model создаётся (`0x94AA60`): от `(-0,5; 0; -0,5)` до
  `(0,5; 1; 0,5)`.
- Питомцы, симы без формы и модели без прочитанного прокси делают ответ
  неподдержанным, если их позиция ближе 50 м к отрезку.
- Рельеф. Ячейки карты высот имеют шаг 1 м. Поверхность между
  отсчётами не выше наибольшего из них. Отрезок считается свободным,
  если его нижняя точка выше всех отсчётов в прямоугольнике ячеек под
  ним. Иначе ответ не поддержан.
- Постройки участка: полы, стены, заборы и лестницы стоят на плитках
  участка. Стена — коробка толщиной `0,075` по обе стороны ребра плитки
  (`0xFF2ABC` в `0xB51290`). Отрезок, подходящий по горизонтали к
  расширенным границам участка ближе 1 м, делает ответ неподдержанным.
  Для участка с непустым списком крыш этот запас равен 10 м, с учётом
  свеса.

Проходы через двери, окна и пол ответ OpenHood не воспроизводит: такие
попадания требуют непостроенных записей и уже отсечены правилами выше.

В Aurora Skies четыре вызова после загрузки дают false, true, false,
false. Это ответы, которые даёт разобранный цикл TS3W: луч сима к себе
идёт изнутри своей капсулы, рядом с лучами нет объектов, рельеф ниже,
а ближайший участок (1,05 м от одного луча) без крыш.

### Лучи по формам

Индекс переводит луч в систему координат записи (поворот `+0x20`,
центр `+0x10`) и отбрасывает запись, если прямая луча проходит от центра
не ближе ограничивающего радиуса. Затем вызывается метод формы (слот 4
таблицы). Он возвращает расстояние до точки входа. Индекс принимает
только расстояние больше нуля и меньше текущего лучшего.

- Капсула (`0x6776C0`) вытянута по локальной Y: радиус в `+0x60`,
  половина высоты в `+0x64`. Наклонный луч пересекается с бесконечным
  цилиндром, берётся меньший корень. Если точка входа выше или ниже
  половины высоты, решает сфера на этом конце (`0x676D50`). Вертикальный
  луч внутри радиуса проверяет сферу в сторону движения. Поэтому луч вниз
  из глаз сима попадает в нижнюю сферу его же капсулы, а слегка наклонный
  луч из той же точки свою капсулу не находит.
- Коробка (`0x677A10`) задана половинами сторон в `+0x60`. Её
  ограничивающий радиус — длина этого вектора (`0x682B90`). Слои
  отсекаются по X, Y и Z. Слой X задаёт обе границы, следующие сужают
  их. Луч, параллельный оси, промахивается, если начало вне слоя. Луч из
  точки внутри коробки её не находит.

Узел индекса перебирается в `0x680F80`. Запись пропускается, если её
группа (`+0x50`) или любая родительская группа (`+0x10` группы) не
проходит маску по флагам `+0x2C`. Так же пропускается запись, чьи флаги
`+0x34` не проходят маску. Проверка маски: `flags & mask` должно быть
больше `mask & 0xFFFF0000`. Затем запись пропускается, если квадрат
расстояния от её центра до прямой луча не меньше `+0x30`. Начало и
направление поворачиваются в систему записи сопряжённым кватернионом
`+0x20` (порядок `x, y, z, w`, поворот из локальной системы в мировую).
Новое попадание принимается, только если оно строго ближе лучшего и
строго дальше нуля.

OpenHood повторяет перебор в `saved_native_reader::line_of_sight`.
Тест сверяет его с оригинальным перебором на 15 наборах записей с
настоящими таблицами капсулы и коробки, выполненным в эмуляторе.

Источники записей и их вид (младшее слово `+0x34`, старшее остаётся
`0x9` от `0x9FFFF`, то есть все видны лучу):

| Источник | Вид |
| --- | --- |
| Пол участка, `Lot/FloorManager/LotFloorCollisionShape` (`0xA93B00`) | `0x2` или `0x3` |
| Стена, `LotRenderer/WallGeometry/BoxShape` (`0xB51290`) | `0x4` |
| Крыша, `LotRenderer/RoofCollisionShape` (`0xB98430`) | `0x8` |
| Физика объекта (`0x94DEA0`, `0x94DF50`) | `0x40` и другие |
| Забор, `LotRenderer/FenceGeometry/ShearedBoxShape` (`0xB4FBC0`) | `0x100` |
| Модульная лестница, `Lot/ModularStairsGeometry/ShearedBoxShape` (`0xB1B1F0`) | `0x200` |
| Перегородки участка (`0xB54B60`), рельеф (`0xC83200`, `0xC84090`) и другие | ещё не разобраны |

### Физические тела объектов

`0x94E120` строит тело объекта с компонентом Physics по его компонентам:

- у человека с компонентом Sim — капсула радиуса `0,35` и полувысоты
  `0,9`, центр на `0,9` выше позиции, квадрат ограничивающего радиуса
  `(0,35 + 0,9)²`, вид `0x40`; у питомцев — коробка по размерам вида
  (не восстановлено);
- с компонентом Model — коробка по габаритам VPXY: размер — разность
  углов, смещение центра — их полусумма. Если все три размера по модулю
  не больше `FLT_EPSILON`, тела нет. Квадрат ограничивающего радиуса —
  квадрат длины половины размера (`0x682B90`). Вид `0x20` при компоненте
  Steering, иначе `0x10`. Для модели вида `0x40000000` (байт OBJK `2`)
  тело дополнительно зависит от проверки рельефа `0x80F950` и имени
  объекта (`hill`, `terrain`) — не восстановлено;
- с компонентом Effect — куб постоянного размера, с компонентом Tree —
  набор форм `Physics/ShapeDataVector` (не восстановлено).

`0x94DBA0` ставит центр в позицию объекта плюс повёрнутое кватернионом
смещение и берёт поворот объекта. `0x94DD80` выставляет бит `0x80000`
по флагу VisibleForLOS компонента Physics и бит `0x10000` по биту 0
флагов VisualState (без VisualState бит стоит). Биты `0x20000` и
`0x40000` (`0x94DB30`) отмечают вложенность в другой объект и в маску
луча не входят. OpenHood строит эти записи в
`saved_native_reader::physics_bodies`.

OpenHood повторяет обе функции в `saved_native_reader::shape_rays`.
Синтетические тесты сверяют их с результатами оригинальных функций на
68 лучах. Оригинальный код для этого выполнялся в эмуляторе x86.

Формы в индекс добавляют около двенадцати подсистем. Среди них физика
объектов (капсула `0x94DEA0` и коробки по габаритам модели `0x94DF50`)
и постройки участка. Вызовы добавления (`0x686F50`, `0x686ED0`) идут из
`0x94D…`–`0x94E…`, `0xA8E…`–`0xA94…`, `0xB1A…`–`0xB1C…`, `0xB49…`–`0xB54…`,
`0xB97…`–`0xB9A…` и `0xC7E…`–`0xC85…`. Пока не восстановлены все
источники, которые могут пересечь луч, мост записывает вызов как
неподдержанный.
