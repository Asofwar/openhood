# ScriptCore.Route

| Метод | Сигнатура |
| --- | --- |
| Route_CreateRoute | uint32(uint64, uint32) |
| Route_CreateRouteWithSameGoal | uint32(uint32) |
| Route_Clone | uint32(uint32) |
| Route_DestroyRoute | void(uint32) |
| Route_ClearRoutePaths | void(uint32) |
| Route_ResetCurrentPath | void(uint32) |
| Route_SetFollower | void(uint32, uint64) |
| Route_IsPointObstructedBySim | uint64(uint32, Sims3.SimIFace.Vector3) |
| Route_AddPointDestination | bool(uint32, uint32, float32, float32[], Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Route_AddLotDestination | bool(uint32, uint32, float32, float32[], uint64) |
| Route_AddRadialRangeDestination | bool(uint32, uint32, float32, float32[], uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint32, float32, float32, float32, float32, float32, float32) |
| Route_AddSlotArrayDestination | bool(uint32, uint32, float32, uint32, bool, float32[], uint64, uint32[], float32[]) |
| Route_ClearDestinationList | void(uint32) |
| Route_SetValidRooms | void(uint32, uint64, int32[], int32) |
| Route_Plan | Sims3.SimIFace.RoutePlanResult(uint32) |
| Route_PlanFromPoint | Sims3.SimIFace.RoutePlanResult(uint32, float32, float32, float32) |
| Route_GetDestinationObstruction | uint64(uint32) |
| Route_GetObstructionAtPoint | uint64(uint32, float32, float32, float32) |
| Route_GetObstructionAtWorldOrLotPoint | uint64(uint32, float32, float32, float32) |
| Route_FindObstaclesForSimAlongRoute | uint64[](uint64, uint32) |
| Route_IsPointRoutable | bool(uint32, Sims3.SimIFace.Vector3) |
| Route_BeginFollowingRouteAnimationSpec | bool(uint32, Sims3.SimIFace.RouteAnimationSpec, uint32) |
| Route_BeginFollowingRouteAnimationSpecMult | bool(uint32, Sims3.SimIFace.RouteAnimationSpec, uint32[], uint64[], bool, uint32) |
| Route_StopFollowingRoute | bool(uint32, int32) |
| Route_IsActive | bool(uint32) |
| Route_SubstitutePathsFromRoute | bool(uint32, uint32) |
| Route_UpdateRouteAnimationSpec | void(uint32, uint64, Sims3.SimIFace.RouteAnimationSpec) |
| Route_UpdateRouteAnimationSpecMult | void(uint32, uint64, Sims3.SimIFace.RouteAnimationSpec, uint32[], uint64[]) |
| Route_Replan | Sims3.SimIFace.RoutePlanResult(uint32) |
| Route_ReplanFromPosition | Sims3.SimIFace.RoutePlanResult(uint32, Sims3.SimIFace.Vector3) |
| Route_GetNumPaths | uint32(uint32) |
| Route_SmoothenSubPathConnections | void(uint32) |
| Route_SubdividePathsWithSelfIntersections | void(uint32) |
| Route_SelfIntersectionTest | bool(uint32) |
| Route_GetPathData | Sims3.SimIFace.PathData(uint32, uint32) |
| Route_SetPathData | void(uint32, Sims3.SimIFace.PathData&amp;) |
| Route_PopPath | void(uint32) |
| Route_InsertRouteSubPathsAtIndex | void(uint32, uint32, uint32) |
| Route_InsertCustomPathAtIndex | bool(uint32, uint32, float32[]&amp;, bool, bool, uint32) |
| Route_GetPathStartPoint | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathEndPoint | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathStartDirection | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathEndDirection | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathLength | float32(uint32, uint32) |
| Route_GetRouteLength | float32(uint32) |
| Route_GetNumNodes | uint32(uint32) |
| Route_GetPointAtDistanceOnPathway | void(uint32, float32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, int32&amp;) |
| Route_GetPointAtDistanceOnRoute | void(uint32, float32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, int32&amp;) |
| Route_SetPathEndOrientation | void(uint32, uint32, Sims3.SimIFace.Matrix44) |
| Route_SetLoopStart | void(uint32, int32) |
| Route_IsLoop | bool(uint32) |
| Route_GetEstimatedTravelTime | float32(uint32, uint32, uint64, Sims3.SimIFace.RouteAnimationSpec) |
| Route_GetOption | bool(uint32, int64, bool) |
| Route_SetOption | bool(uint32, int64, bool, bool) |
| Route_SetRouteActionResult | void(uint32, uint32) |
| Route_GetRouteMetaType | uint32(uint32) |
| Route_SetRouteMetaType | void(uint32, uint32) |
| Route_SetLockKeys | void(uint32, uint64[]) |
| Route_AddObjectToIgnoreForRoute | void(uint32, uint64) |
| Route_RemoveObjectToIgnoreForRoute | void(uint32, uint64) |
| Route_ClearObjectToIgnoreForRoute | void(uint32) |
| Route_GetObjectsToIgnoreForRoute | uint64[](uint32) |
| Route_AddObjectToIgnoreForRouteEndTurn | void(uint32, uint64) |
| Route_RemoveObjectToIgnoreForRouteEndTurn | void(uint32, uint64) |
| Route_ClearObjectToIgnoreForRouteEndTurn | void(uint32) |
| Route_GetObjectsToIgnoreForRouteEndTurn | uint64[](uint32) |
| Route_AddObjectToForbiddenPortalList | void(uint32, uint64) |
| Route_RemoveObjectFromForbiddenPortalList | void(uint32, uint64) |
| Route_ClearForbiddenPortalList | void(uint32) |
| Route_SetPreferredPortal | void(uint32, uint64) |
| Route_GetDestPoint | bool(uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetDistanceRemaining | float32(uint32) |
| Route_GetPathDistanceRemaining | float32(uint32, uint32) |
| Route_PlaceSocialFootprint | bool(uint32, uint32, Sims3.SimIFace.Vector3, uint32, uint64) |
| Route_GetNumSegments | uint32(uint32) |
| Route_GetSegmentIdAtIndex | uint32(uint32, uint32) |
| Route_Split | uint32(uint32, uint32) |
| Route_Append | uint32(uint32, uint32, bool) |
| Route_AppendSegment | uint32(uint32, Sims3.SimIFace.Vector3) |
| Route_Replace | void(uint32, uint32, uint32) |
| Route_Merge | void(uint32, uint32, uint32) |
| Route_Truncate | void(uint32, uint32) |
| Route_Tesselate | void(uint32, float32) |
| Route_GetSegmentAtDistanceBeforeEnd | uint32(uint32, float32, bool) |
| Route_CreateSegmentAtDistanceBeforeEndOfRoute | void(uint32, float32) |
| Route_GetSegmentAtDistanceBeforeSegment | uint32(uint32, uint32, float32, bool) |
| Route_GetSegmentStartPoint | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentEndPoint | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentStartDirection | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentEndDirection | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetDistanceBetweenSegments | float32(uint32, uint32, uint32) |
| Route_GetLastCompletedSegment | uint32(uint32) |
| Route_GetNumInterestPoints | uint32(uint32) |
| Route_GetInterestPointAtIndex | Sims3.SimIFace.RouteInterestPoint(uint32, uint32) |
| Route_InsertPortalSubPathAtIndex | bool(uint32, uint32, Sims3.SimIFace.ObjectGuid) |
| Route_SetAGS | void(uint32, uint32) |

## Назначение

## Поведение

В Steam 1.67.2 фильтр маршрута версии 5 содержит две маски опций,
GUID текущего участника движения, список ключей замков и список
игнорируемых владельцев. Далее записаны предпочтительный портал и
отдельный список игнорирования при завершении поворота. Порядок полей
проверен по сериализатору TS3W по VA `0x81C9F0`.

Штатный `Route_SetLockKeys` (VA `0x74D160`) заменяет весь список.
Порядок элементов, повторы и нули сохраняются. Пустой массив и null
очищают список. В сравнении ключ 0 всегда даёт отрицательный результат.
Ключ, совпавший с ненулевым GUID участника движения, подходит даже при
пустом списке. Для планирования маршрута игра создаёт копию фильтра,
сортирует и удаляет повторы при копировании (VA `0x81D010`).

Фильтр лежит в маршруте по смещению `+0x158`. Сериализатор пишет список
ключей замков из `+0xC`, затем список игнорируемых владельцев из `+0x38`, а
после портала список для завершения поворота из `+0x48`.
`Route_ClearObjectToIgnoreForRoute` (VA `0x754490`) очищает список `+0x38`.
`Route_AddObjectToIgnoreForRoute` (VA `0x762980`) добавляет GUID в конец
списка, только если его там ещё нет. Затем обе функции передают новый фильтр
присоединённым к маршруту объектам из списка `+0xE0`. У маршрутов,
загруженных из сохранения, OpenHood таких объектов не держит. Неизвестный
дескриптор маршрута обе функции молча пропускают. `RabbitHole.OnLoad` так
пересобирает список игнорирования у активных входных маршрутов: очищает его и
добавляет следы всех слотов входа.

Список запрещённых порталов лежит в фильтре по смещению `+0x68`.
Сериализатор фильтра его не пишет, поэтому у загруженного маршрута список
пуст. `Route_ClearForbiddenPortalList` (VA `0x750ED0`) очищает его.
`Route_AddObjectToForbiddenPortalList` (VA `0x762B20`) добавляет GUID в
конец, только если его там ещё нет. Планировщик пешего маршрута OpenHood
порталы не учитывает. Поэтому при непустом списке `Route_Replan`
записывается как неподдержанный.

Метатип маршрута (`+0x1F0`) обнуляют все конструкторы маршрута
(`0x75CDEC`, `0x7601A0`, `0x760370`), и в сохранение он не попадает.
`Route_SetRouteMetaType` (VA `0x74D120`) записывает его,
`Route_GetRouteMetaType` (VA `0x74D0E0`) читает. Для неизвестного
дескриптора чтение возвращает 0, а запись пропускается.

## Статус
