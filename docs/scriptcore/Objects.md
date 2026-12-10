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

При обновлении Location прикреплённого объекта TS3W проходит цепочку
родителей Transform до корня. Из Location корня берутся участок, этаж и
комната. Смещение слота участвует в расчёте координат дочернего объекта.
Изменение участка, этажа и комнаты отмечается масками `0x4`, `0x8` и `0x10`
соответственно.

`Objects_GetPosition` возвращает мировую позицию. При совпадении
исходной рамки OBJN и целевой рамки LDES положение уже в мировых
координатах. При переносе участка применяется разность рамок к
сохранённому смещению от исходного начала. Для дочернего объекта
требуется собственный родительский слот. При отсутствующем объекте
или Transform оригинал возвращает нулевой вектор.

## Статус

У объектов обычного участка с флагом Location `0x80` загрузчик сохраняет
этаж. Для определения комнаты TS3W преобразует мировую позицию Transform
в рамку найденного участка и выбирает сектор клетки этого этажа. Поворот
самого объекта в выборе сектора не участвует. Проверено по Steam 1.67.2
(VA 0xC8AA1F, 0xC8AB1F и 0xAF9580) и на первом окне очереди Aurora
Skies. У него флаги `0x82`, этаж 3, клетка (14, 29) и комната 0.

Для самостоятельного сима из глобальной группы участок восстанавливается
по единственной границе LDES, если преобразование мировой позиции даёт
сохранённые X/Z компонента Location. Уровень берётся из Location, комната
из сохранённой сетки участка. Загрузчик Location в TS3W после чтения флагов
устанавливает бит 1, поэтому сохранённые значения `0` и `2` дают один режим
загрузки. В сохранении P01 у 23 симов с флагами `0` подтверждены совпадение
координат и комната. Для прикреплённого сима со связью OBJN `[1, 0]` мост
использует восстановленные участок, этаж и комнату корневого сима из
глобальной группы.

Для проверенного состояния вне участка мост возвращает lot 0, level
`INT_MAX` и room −1. Оно встречается в двух записях питомцев с нулевыми
флагами и координатами X/Z. Источники — локальный анализ TS3W Steam 1.67.2,
ScriptCore и записей OBJN.
