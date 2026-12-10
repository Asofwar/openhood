# ScriptCore.RouteManager

| Метод | Сигнатура |
| --- | --- |
| RouteManager_SetMinimumDistanceForCarTravel | void(float32) |
| RouteManager_SetMinimumDistanceForBoatTravel | void(float32) |
| RouteManager_SetCarSpeedGlobalMultiplier | void(float32) |
| RouteManager_SetCarSpeed | void(uint64, float32) |
| RouteManager_SetIsPlayerObject | void(uint64, bool) |
| RouteManager_SetFadePriority | void(uint64, uint32) |
| RouteManager_SetCarAcceleration | void(uint64, float32) |
| RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec | float32(uint64, Sims3.SimIFace.RouteAnimationSpec) |
| RouteManager_IsOkToIdleAtCurrentLocation | uint32(uint64, uint64[], float32, uint32) |
| RouteManager_SetDebugIdentifier | void(uint64, string) |
| RouteManager_FootprintSetLockKeys | void(uint64, uint32, uint64[]) |
| RouteManager_FootprintAddLockKey | void(uint64, uint32, uint64) |
| RouteManager_FootprintRemoveLockKey | void(uint64, uint32, uint64) |
| RouteManager_FootprintHasLockKey | bool(uint64, uint32, uint64) |
| RouteManager_FootprintClearLockKeys | void(uint64) |
| RouteManager_IsObjectRouting | bool(uint64, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_IsRouteToObjectUnobstructed | int32(uint64, Sims3.SimIFace.Vector3, uint64, uint64, uint64, uint32) |
| RouteManager_RoutingBlockerCheck2d | int32(Sims3.SimIFace.Vector2, int32, Sims3.SimIFace.Vector2, int32, uint64, uint64, uint64, uint64, uint32) |
| RouteManager_IsSlotUnobstructed | int32(uint64, uint32, bool, uint64, uint64, uint64, uint32, bool) |
| RouteManager_PlaceSocialFootprintObjectImpl | bool(Sims3.SimIFace.Vector3, uint32, Sims3.SimIFace.Vector3, uint32, uint64) |
| RouteManager_PlaceGroupSocialImpl | bool(uint64[], uint64[], float32[]&amp;, float32[]&amp;, float32) |
| RouteManager_PlaceDestinationPointImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_GetPositionAndOrientationForRailPathImpl | void(uint64, int32, int32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_AddDiscourageFootprint | bool(uint64, float32[]&amp;, int32, bool, bool, bool) |
| RouteManager_RemoveDiscourageFootprint | bool(uint64) |
| RouteManager_AddPrivateFootprint | bool(uint64, float32[]&amp;, int32, bool) |
| RouteManager_RemovePrivateFootprint | bool(uint64) |
| RouteManager_GetSteeringObjectRadius | float32(uint64) |
| RouteManager_AddPortal | uint32(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, float32, uint32, int32, uint64) |
| RouteManager_DestroyPortalHandle | void(uint32) |
| RouteManager_AddPortalLocationVariation | bool(uint64, uint32, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint64) |
| RouteManager_AddDivingBoardPortals | bool(uint64) |
| RouteManager_AddWaterSlidePortals | bool(uint64) |
| RouteManager_AddPoolPortals | bool(uint64) |
| RouteManager_AddPlatformPortals | bool(uint64) |
| RouteManager_AddStairPortals | bool(uint64) |
| RouteManager_SetOceanPortalOwner | bool(uint64) |
| RouteManager_RemovePortals | bool(uint64) |
| RouteManager_SetPortalCost | bool(uint64, float32) |
| RouteManager_SetPortalAgeGenderFlags | bool(uint64, uint32) |
| RouteManager_SetPortalLockStatus | bool(uint64, bool) |
| RouteManager_MarkRoomForUpdate | void(uint64, int32) |
| RouteManager_BeginPortalRouting | uint32(uint64, Sims3.SimIFace.PortalRoutingSpec, Sims3.SimIFace.RouteAnimationSpec) |
| RouteManager_CanTransitionWalkstyle | bool(uint32, uint32, uint32) |
| RouteManager_SetRouteSoundSpec | void(uint64, string, string) |
| RouteManager_SetTravellingEventInterval | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldRangeScale | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldSmoothing | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldForSnorkeling | void(uint64) |
| RouteManager_ResetAvoidanceFieldForSnorkeling | void(uint64) |
| RouteManager_SetShouldHandleObstructionsEncountered | void(uint64, bool) |
| RouteManager_SetAvoidanceFieldUseAdvancedAvoidance | void(uint64, bool) |
| RouteManager_ForcePlayWeatherEffectForTerrainType | void(uint64, uint16) |
| RouteManager_SetSteeringOption | void(uint64, uint32, bool) |
| RouteManager_ResetSteering | void(uint64) |
| RouteManager_IsStairObject | bool(uint64) |
| RouteManager_OnExitBuildBuy | void() |
| RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies | Sims3.SimIFace.Rect(uint32) |
| RouteManager_GetFootBoundaryRectForAgeSpecies | Sims3.SimIFace.Rect(uint32) |
| RouteManager_InitShutdownPairedAvoidance | void(uint64, uint64, uint32, bool) |
| RouteManager_SetRoutingDisplayOption | void(uint32, uint32) |
| RouteManager_GetRoutingDisplayOption | uint32(uint32) |

## Назначение

## Поведение

`RouteManager_SetDebugIdentifier` принимает GUID объекта и строку UTF-16
с нулевым терминатором. В установленной Steam 1.67.2.024037 проверены
точка входа `TS3W.exe` по RVA `0x358480` и сигнатура в `ScriptCore.dll`.
Операция заменяет принадлежащую компоненту Steering диагностическую
метку. Узкое представление кодирует каждую единицу UTF-16 отдельно.
Нулевая ссылка на строку задаёт пустую метку. Неизвестный GUID и
отсутствующий компонент оставляют состояние без изменений.

## Статус

Сохранённые объекты получают признак Steering из списка компонентов записи
размещения. OpenHood хранит изменённую метку в сущности объекта до её
удаления или выгрузки мира.
