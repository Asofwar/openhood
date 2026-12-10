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

`Slots_AttachToSlotWithOffsetImpl` в TS3W.exe Steam 1.67.2.024037
(VA `0x76E590`) создаёт локальное смещение из переноса, оси и угла.
Затем проверяет Transform эффекта и слот родителя. VA `0x951750` ищет
по хешу имени в порядке таблиц SlotComponent. Поиск включает FX-слоты
после маршрутных и containment. При новом прикреплении внешний вызов
возвращает `1`. Повторное прикрепление к тому же слоту обновляет локальное
смещение и возвращает `0`. Вызов для JunkPile передаёт `occupySlot=false`
и `forceBindPose=true`. Второй флаг действует на Animation дочернего
объекта, которого у отдельно созданного эффекта нет.

В Aurora Skies куча `880F00E084405590` использует
`D3044521:18000000:6B7F300EC88C1630`. Третья таблица RSLT содержит
`_FX_0_junk` с хешем `70199320` и ссылкой на одноимённую кость.
OpenHood сохраняет родителя, слот, кость и смещение вместе с эффектом.
Прикрепление к статическому слоту использует его аффинную матрицу.
Для слотов с костью мировая поза требует анимационного состояния,
поэтому этот путь сохраняет привязку без вычисления мировой позы.
Локальный прогон P01 `../verify/junkpile-attachment-clock/boot.txt` прошёл
запуск этих эффектов и дошёл до объекта 226 `AlarmClockCheap`.

`Slots_GetParentIdImpl` возвращает 64-битный GUID непосредственного
родителя из компонента Transform. При отсутствии объекта, Transform
или прикрепления возвращается ноль. Хеш слота, доступность матрицы
скелета и наличие управляемого прокси не участвуют в этом запросе.
Источник — регистрация ScriptCore.dll и локальный анализ TS3W.exe
Steam 1.67.2.024037, RVA `0x36F780`.

`Slots_GetRoutingSlotNamesImpl` возвращает хэши имён из первой таблицы
RSLT в исходном порядке, включая записи с привязкой к костям. При
отсутствии объекта, компонента или записей результат равен `null`.
Источники — локальный анализ ScriptCore и TS3W.exe Steam 1.67.2.024037,
VA `0x76FAE0` и `0x951400`.

`Slots_GetContainmentSlotNamesImpl` возвращает имена второй таблицы RSLT.
Оригинал добавляет к ней слоты, созданные во время работы игры.
Статическая таблица восстанавливается из сохранённого компонента,
для динамического изменения списка нужна отдельная реализация.

Оба импорта имеют результат `SAFEARRAY(VT_UI4)`. Под Mono перенаправление
использует новый управляемый `uint[]`, собранный из 32-битного счётчика
и следующего за ним списка. Прослойка освобождает буфер после копирования.
Запрос использует точный ключ сохранённого компонента Slots. Источником
служит активное сохранение или VFS установленных ресурсов. Ошибка
чтения существующего компонента учитывается строгой проверкой загрузки.
Нулевой ключ сохранённого компонента означает отсутствие таблицы.
Вновь созданный объект с компонентом Slot получает ключ из свойства
`slotKey` в OBJK или из ссылки RSLT в VPXY. Это проверено по локальным
обработчикам прототипа Steam 1.67.2.024037, RVA `0x551580` и `0x537BB0`.

`Slots_GetPositionOfSlotImpl` и `Slots_GetMatrixOfSlotImpl` применяют
мировой Transform владельца к локальной матрице слота. Для статической
маршрутной записи без сохранённой поправки берётся матрица RSLT. Хэш
кости в такой записи не меняет результат. `Matrix44` содержит подряд
четыре вектора: оси X, Y, Z и перенос. При отсутствии объекта,
компонента или нулевом хэше позиции возвращается нулевой вектор, матрица
остаётся единичной. Запрос ненулевого режима расчёта высоты, смещения
слота и неразрешённые категории требуют дальнейшей реализации.
Источники — локальный анализ ScriptCore и TS3W.exe Steam 1.67.2.024037,
VA `0x76F2F0`, `0x76F4B0`, `0x80E060`, `0x8C4110`.

## Статус

У City Hall из сохранения Aurora Skies подтверждены пять маршрутных
слотов в ресурсе `D3044521:00000000:FB8C35D413056E11` из пользовательского
`DCCache/dcdb1.dbc`.
Первый слот (`484BCC3D`) даёт мировые координаты
`(1300,4619, 13,2850, 1565,9326)` и совпадающий перенос в `Matrix44`.

Поддержано чтение прямой ссылки у загруженных объектов сохранения и
запросы для вновь созданных неприкреплённых объектов. Оригинальный
`Slots_DetachFromParentImpl` (RVA `0x36E4A0`) возвращает `false`
для отсутствующего объекта, Transform без родителя и объектов без
Transform. При наличии родителя оригинал сохраняет мировую позу,
освобождает слот, меняет связь и рассылает уведомления. В OpenHood
этот путь остаётся отмечен как неподдержанный.
