# ScriptCore.Objects

| Метод | Сигнатура |
| --- | --- |
| Objects_IsValid | bool(uint64) |
| Objects_GetTransform | Sims3.SimIFace.Matrix44(uint64) |
| Objects_SetTransform | void(uint64, Sims3.SimIFace.Matrix44) |
| Objects_GetBoundingBox | Sims3.SimIFace.BoundingBox(uint64) |
| Objects_GetDisplayPosition | Sims3.SimIFace.Vector3(uint64) |
| Objects_GetPosition | Sims3.SimIFace.Vector3(uint64) |
| Objects_SetPosition | void(uint64, Sims3.SimIFace.Vector3) |
| Objects_SetRotation | void(uint64, float32) |
| Objects_GetForward | Sims3.SimIFace.Vector3(uint64) |
| Objects_SetForward | void(uint64, Sims3.SimIFace.Vector3) |
| Objects_DoPreLeavingValidSpatialConfiguration | void(uint64) |
| Objects_DoPostReachingValidSpatialConfiguration | void(uint64) |
| Objects_GetHeightAboveFloor | float32(uint64) |
| Objects_GetLevel | int32(uint64) |
| Objects_GetRoomId | int32(uint64) |
| Objects_GetLotId | uint64(uint64) |
| Objects_GetLocation | void(uint64, uint64&amp;, int32&amp;, int32&amp;) |
| Objects_EnableDropShadow | void(uint64, bool) |
| Objects_Clone | uint64(uint64) |
| Objects_IsVisibleForLOS | bool(uint64) |
| Objects_SetVisibleForLOS | bool(uint64, bool) |

## Назначение

## Поведение

`Objects_GetLocation` читает из нативного компонента идентификатор
участка, уровень и номер комнаты. При отсутствующем объекте или
компоненте исходная функция оставляет выходные значения без изменения.
В компоненте Location из OBJN версии 3 или 4 записаны флаги (смещение 0,
u32), координаты X и Z (4 и 8, f32) и уровень (12, i32). Номера участка
и комнаты в этих версиях появляются в памяти при размещении.

`Objects_GetPosition` возвращает мировую позицию. При совпадении
исходной рамки OBJN и целевой рамки LDES положение уже в мировых
координатах. При переносе участка применяется разность рамок к
сохранённому смещению от исходного начала. Для дочернего объекта
требуется собственный родительский слот. При отсутствующем объекте
или Transform оригинал возвращает нулевой вектор.

## Статус

Подтверждён случай объекта вне участка. В двух строках питомцев из
локального сохранения стоят нулевые флаги и координаты X/Z и уровень
`INT_MAX`. Нативное состояние до размещения даёт lot 0, level
`INT_MAX` и room −1. Мост возвращает эти значения для проверенного
состояния. Для размещённых объектов запрос отмечается как
неподдержанный до расчёта участка и комнаты. Источники — локальный
анализ TS3W Steam 1.67.2, ScriptCore и записей OBJN.
