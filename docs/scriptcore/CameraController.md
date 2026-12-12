# ScriptCore.CameraController

| Метод | Сигнатура |
| --- | --- |
| Camera_RegisterCallbackMethod | void(uint32, string, string) |
| Camera_GetControllerType | uint32() |
| Camera_SetControllerType | bool(uint32) |
| Camera_GetPosition | Sims3.SimIFace.Vector3() |
| Camera_GetTarget | Sims3.SimIFace.Vector3() |
| Camera_GetLODInterestPosition | Sims3.SimIFace.Vector3() |
| Camera_SetPositionAndTarget | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Camera_GetZoom | float32() |
| Camera_GetRegularZoomLimits | void(float32&amp;, float32&amp;) |
| Camera_GetPitchDegrees | float32() |
| Camera_GetYawDegrees | float32() |
| Camera_LoadTuning | void(uint32, float32[], bool) |
| Camera_Shake | void(float32, float32[], float32[], float32[], float32[]) |
| Camera_RequestLerpToTarget | void(Sims3.SimIFace.Vector3, float32, bool) |
| Camera_RequestLerpToPositionAndTarget | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, float32, bool) |
| Camera_RequestLerpToZoomAndRotation | void(float32, float32, float32, float32) |
| Camera_FocusOnLot | void(uint64, float32, float32, float32) |
| Camera_FocusOnLotForBuildBuy | void(uint64, float32, float32, float32, float32) |
| Camera_SetOnStairs | void(bool) |
| Camera_EnableObjectFollow | void(uint64, Sims3.SimIFace.Vector3) |
| Camera_DisableObjectFollow | void() |
| Camera_GetObjectFollowId | uint64() |
| Camera_GetDistanceFromTargetToObject | float32(uint64) |
| Camera_TetherToLot | void(uint64, bool) |
| Camera_FinishTimeLerp | void() |
| Camera_TetherToObject | void(uint64) |
| Camera_Untether | void() |
| Camera_Lock | void(uint64, Sims3.SimIFace.Vector3, float32, float32, float32, float32) |
| Camera_Unlock | void() |
| Camera_SetMotion | void(uint32, bool) |
| Camera_SetRotating | void(bool) |
| Camera_EnableMapViewMode | void(float32) |
| Camera_DisableMapViewMode | void(float32, float32, float32) |
| Camera_IsMapViewModeEnabled | bool() |
| Camera_EnableNHoodPlopMode | void() |
| Camera_DisableNHoodPlopMode | void() |
| Camera_IsHorizontalRotationInverted | bool() |
| Camera_IsVerticalRotationInverted | bool() |
| Camera_SetGameEntryMode | bool(bool) |
| Camera_SetTutorialMode | bool(bool) |
| Camera_ActivatePhotographMode | void(uint64, bool, float32, float32, uint32) |
| Camera_StartFlyThrough | void(uint32, bool) |
| Camera_GetCustomFlyThroughIndex | uint32() |
| Camera_EnableHouseboatFollow | void(uint64) |

## Назначение

## Поведение

При сохранении `Camera.OnObjectGroupSaving` помещает `Camera+PersistedData`
в список объектов глобальной группы. Поля `mPosition` и `mTarget`
содержат две позиции в координатах мира. При загрузке
`ToInWorldState.OnWorldLoadFinished` сначала вызывает
`Camera.RestorePersistedState`, затем ставит в очередь `SceneReadyTask`.
Событие `OnWorldLoadFinished` следует за барьером стартовых объектов
`PendingAdds`. Ранние вызовы `Swarm_StartVisualEffect` из `InitObjects`
могут предшествовать применению позиции из сохранения.

`Camera.RestorePersistedState` передаёт обе позиции штатному
`Camera_SetPositionAndTarget` при наличии сохранённой камеры и отсутствии
параметров запуска `campos` и `camtarget`. В Steam 1.67.2 импорт
принимает два `Vector3` по 12 байт (`TS3W.exe`, VA `0x73D550`).

## Статус

Мост передаёт принятые координаты активному миру, игровой сцене через
`openhood_get_saved_camera_v1` и Swarm через направление `target - eye`.
До вызова штатного сеттера и после освобождения мира запрос возвращает 0.

### Настройки режимов камеры

`Sims3.Gameplay.Core.Camera.LoadCameraVars` при загрузке мира четыре раза
вызывает `CameraController.LoadTuning(type, vars, b)` с массивами
настроечных величин режимов камеры. Импорт `Camera_LoadTuning`
(`TS3W.exe`, VA `0x73D5B0`) получает данные и длину массива и передаёт их
менеджеру камер `0x96B580` вместе с флагом. Менеджер выбирает контроллер
по типу: тип 0 идёт в контроллер `+0x94`, тип 1 в `+0x98`, тип 2 в оба
контроллера `+0x9C` и `+0xA0`, тип 3 в `+0xB0`. Контроллер получает
значения через свой метод `+0x28`. Другие типы менеджер пропускает. Для
типа 0 менеджер также обновляет зависимый контроллер `+0xA8`.

В ScriptCore параметр объявлен как SafeArray без типа элемента. Слой
совместимости передаёт его как буфер с числом значений, как для
`World_ObjectSetVisualOverride`. Мост хранит последние значения и флаг
каждого типа 0–3 в активном мире. Пустая ссылка на массив даёт ноль
значений. Модель контроллеров камеры пока не читает эти настройки.
