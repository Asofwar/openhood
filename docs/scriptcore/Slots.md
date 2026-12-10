# ScriptCore.Slots

| Метод | Сигнатура |
| --- | --- |
| Slots_EnableSlotImpl | bool(uint64, uint32, bool) |
| Slots_IsSlotEnabledImpl | bool(uint64, uint32) |
| Slots_GetPositionOfSlotImpl | Sims3.SimIFace.Vector3(uint64, uint32, uint32, bool) |
| Slots_GetMatrixOfSlotImpl | Sims3.SimIFace.Matrix44(uint64, uint32) |
| Slots_GetContainmentSlotNamesImpl | uint32[](uint64) |
| Slots_AttachToSlotImpl | int32(uint64, uint64, uint32, bool, bool) |
| Slots_AttachToSlotWithOffsetImpl | int32(uint64, uint64, uint32, bool, bool, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, float32) |
| Slots_AttachToBoneWithOffsetImpl | int32(uint64, uint64, uint32, bool, bool, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, float32) |
| Slots_CanAttachToSlotImpl | int32(uint64, uint64, uint32, bool, bool) |
| Slots_CanAttachToSlotWithOffsetImpl | int32(uint64, uint64, uint32, bool, bool, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, float32) |
| Slots_DetachFromParentImpl | bool(uint64) |
| Slots_GetParentIdImpl | uint64(uint64) |
| Slots_GetContainedObjectImpl | uint64(uint64, uint32) |
| Slots_GetParentSlotImpl | uint32(uint64, bool&amp;) |
| Slots_GetRoutingSlotNamesImpl | uint32[](uint64) |
| Slots_GetChildrenImpl | uint64[](uint64, uint32) |

## Назначение

## Поведение

`Slots_GetParentIdImpl` возвращает 64-битный GUID непосредственного
родителя из компонента Transform. При отсутствии объекта, Transform
или прикрепления возвращается ноль. Хеш слота, доступность матрицы
скелета и наличие управляемого прокси не участвуют в этом запросе.
Источник — регистрация ScriptCore.dll и локальный анализ TS3W.exe
Steam 1.67.2.024037, RVA `0x36F780`.

## Статус

Поддержано чтение прямой ссылки у загруженных объектов сохранения и
запросы для вновь созданных неприкреплённых объектов. Изменение
прикреплений через AttachToSlot и DetachFromParent требует отдельной
реализации.
