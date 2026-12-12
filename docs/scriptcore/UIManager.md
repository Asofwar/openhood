# ScriptCore.UIManager

| Метод | Сигнатура |
| --- | --- |
| UIManager_InitUIHierarchyImpl | void() |
| UIManager_InitUserToolHelperImpl | void() |
| UIManager_RegisterCustomControlFactoryImpl | void(uint32, bool) |
| UIManager_RegisterCustomControlDelegatesImpl | void(uint32, uint32, uint16, System.Delegate, System.Delegate) |
| UIManager_LoadLayoutImpl | uint32(uint64, uint32, uint32) |
| UIManager_LoadLayoutAndAddToWindowImpl | uint32(uint64, uint32, uint32, uint32) |
| UIManager_LoadLayoutAndAddToWindowByIDImpl | uint32(uint64, uint32, uint32, uint32) |
| UIManager_DestroyLayoutImpl | void(uint32) |
| UIManager_ShutdownLayoutImpl | void(uint32) |
| UIManager_ToggleDebugLayoutNamesVisibleImpl | void() |
| UIManager_DestroyDrawableImpl | void(uint32) |
| UIManager_LoadUIImageImpl | uint32(uint64, uint32, uint32) |
| UIManager_DestroyUIImageImpl | void(uint32) |
| UIManager_LoadUIHitMaskImpl | uint32(uint64, uint32, uint32) |
| UIManager_DestroyUIHitMaskImpl | void(uint32) |
| UIManager_GetThumbnailImageImpl | uint32(Sims3.SimIFace.ResourceKey, uint64, int32, uint32, Sims3.SimIFace.ThumbnailSize, bool, Sims3.SimIFace.ThumbnailCamera, Sims3.SimIFace.ThumbnailTechnique, uint32, uint32, uint32, bool, Sims3.SimIFace.ThumbnailSizeMask) |
| UIManager_GetCASThumbnailImageImpl | uint32(Sims3.SimIFace.ResourceKey, int32, uint32, uint32, Sims3.SimIFace.ThumbnailSize, bool) |
| UIManager_GetClassIDImpl | uint32(uint32) |
| UIManager_GetInstanceIDImpl | uint32(uint32) |
| UIManager_GetCustomControlIDImpl | uint32(uint32) |
| UIManager_IsCustomProxyControlImpl | bool(uint32) |
| UIManager_GetWindowByExportIDImpl | uint32(uint32, int32) |
| UIManager_GetParentWindowImpl | uint32(uint32) |
| UIManager_GetChildByIDImpl | uint32(uint32, uint32, bool) |
| UIManager_GetChildByIndexImpl | uint32(uint32, uint32) |
| UIManager_DestroyWindowImpl | void(uint32) |
| UIManager_AddToTopWindowImpl | void(uint32, uint32) |
| UIManager_RemoveFromTopWindowImpl | void(uint32, uint32) |
| UIManager_GetMainWindowImpl | uint32() |
| UIManager_IsWindowAttachedImpl | bool(uint32) |
| UIManager_AddChildImpl | void(uint32, uint32) |
| UIManager_RemoveChildImpl | void(uint32, uint32) |
| UIManager_DestroyAllChildrenImpl | void(uint32) |
| UIManager_MoveDrawOrderImpl | void(uint32, bool) |
| UIManager_GetFocusImpl | uint32(uint32) |
| UIManager_SetFocusImpl | void(uint32, uint32) |
| UIManager_GetCaptureTargetImpl | uint32(uint32) |
| UIManager_SetCaptureTargetImpl | void(uint32, uint32, bool) |
| UIManager_ReleaseCaptureImpl | void(uint32, uint32) |
| UIManager_GetCursorPositionImpl | void(Sims3.SimIFace.Vector2&amp;) |
| UIManager_SetCursorPositionImpl | void(Sims3.SimIFace.Vector2&amp;) |
| UIManager_FreezeMouseImpl | void(bool) |
| UIManager_GetWindowFromPointImpl | uint32(Sims3.SimIFace.Vector2&amp;) |
| UIManager_WindowScreenTransformImpl | void(uint32, Sims3.SimIFace.Vector2&amp;, Sims3.SimIFace.Vector2&amp;, bool) |
| UIManager_GetPhysicalAreaImpl | void(uint32, Sims3.SimIFace.Rect&amp;) |
| UIManager_InvalidateImpl | void(uint32) |
| UIManager_InvalidateCursorImpl | void(uint32) |
| UIManager_SetOverrideCursorImpl | void(uint32) |
| UIManager_RegisterWindowCursorImpl | void(uint32, uint32, Sims3.SimIFace.Vector2&amp;, bool) |
| UIManager_GetWindowCursorImpl | uint32(uint32) |
| UIManager_BeginModalImpl | bool(uint32) |
| UIManager_EndModalImpl | bool(uint32) |
| UIManager_IsModalImpl | bool(uint32) |
| UIManager_GetModalWindowImpl | uint32() |
| UIManager_SetUICallbacksImpl | void(System.Delegate, System.Delegate, System.Delegate, System.Delegate, System.Delegate, System.Delegate, System.Delegate) |
| UIManager_RegisterEventImpl | void(uint32, uint32) |
| UIManager_DeRegisterEventImpl | void(uint32, uint32) |
| UIManager_DeRegisterAllEventsImpl | void(uint32) |
| UIManager_SetupScrollbarsImpl | void(uint32, uint32, uint32) |
| UIManager_SetUInt32PropertyImpl | void(uint32, uint32, uint32) |
| UIManager_GetUInt32PropertyImpl | uint32(uint32, uint32) |
| UIManager_SetFloatPropertyImpl | void(uint32, uint32, float32) |
| UIManager_GetFloatPropertyImpl | float32(uint32, uint32) |
| UIManager_SetRectFloatPropertyImpl | void(uint32, uint32, Sims3.SimIFace.Rect&amp;) |
| UIManager_GetRectFloatPropertyImpl | void(uint32, uint32, Sims3.SimIFace.Rect&amp;) |
| UIManager_SetVector2FloatPropertyImpl | void(uint32, uint32, Sims3.SimIFace.Vector2&amp;) |
| UIManager_GetVector2FloatPropertyImpl | void(uint32, uint32, Sims3.SimIFace.Vector2&amp;) |
| UIManager_SetStringPropertyImpl | void(uint32, uint32, string) |
| UIManager_GetStringPropertyImpl | string(uint32, uint32) |
| UIManager_SetImagePropertyImpl | void(uint32, uint32, uint32, uint32) |
| UIManager_GetImagePropertyImpl | uint32(uint32, uint32, uint32) |
| UIManager_GetDrawablePropertyImpl | uint32(uint32, uint32, uint32) |
| UIManager_GridGetCellTextValueImpl | string(uint32, int32, int32) |
| UIManager_GridSetCellTextValueImpl | void(uint32, int32, int32, string) |
| UIManager_GridGenericImpl | bool(uint32, uint32, int32&amp;, int32&amp;, uint32&amp;, float32&amp;) |
| UIManager_ComboBoxGenericImpl | int32(uint32, uint32, int32, string) |
| UIManager_ComboBoxGetValueImpl | string(uint32, int32) |
| UIManager_AddTriggerHookImpl | uint32(uint32, string, int32, int32, bool) |
| UIManager_RemoveTriggerHookImpl | bool(uint32) |
| UIManager_ActivateTriggerHookImpl | bool(uint32) |
| UIManager_DeactivateTriggerHookImpl | bool(uint32) |
| UIManager_NewEffectImpl | uint32(uint32) |
| UIManager_DestroyEffectImpl | void(uint32) |
| UIManager_TriggerEffectImpl | void(uint32, bool) |
| UIManager_ResetEffectImpl | void(uint32, bool) |
| UIManager_EffectListGenericImpl | int32(uint32, uint32, int32, uint32) |
| UIManager_FrameDrawableGenericImpl | uint32(uint32, uint32, uint32, uint32) |
| UIManager_ButtonAutoSizeImpl | void(uint32) |
| UIManager_TextAutoSizeImpl | void(uint32, bool) |
| UIManager_GetPickInfoImpl | void(uint32, int32&amp;, int32&amp;, uint64&amp;, uint32&amp;, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, int32&amp;) |
| UIManager_GetMapTagInfoImpl | bool(uint64, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| UIManager_PickPixelImpl | float32[](Sims3.SimIFace.ResourceKey, float32, float32) |
| UIManager_SetResolutionImpl | void(uint32, uint32, uint32, bool) |
| UIManager_UpdateResolutionImpl | void(uint32, uint32, uint32, bool) |
| UIManager_InitMapTagSystemImpl | void(Sims3.SimIFace.Vector2, float32, float32, float32, float32, float32, float32, float32, float32, float32, Sims3.SimIFace.Rect, float32, float32, uint32) |
| UIManager_UpdateMapTagCameraImpl | void() |
| UIManager_CullMapTagByPositionImpl | bool(Sims3.SimIFace.Vector3) |
| UIManager_UpdateMapTagsImpl | void() |
| UIManager_ShutdownMapTagSystemImpl | void() |
| UIManager_GetColorPickerSwatchesImpl | uint32[](uint64) |
| UIManager_AttachCameraFlashWinProcImpl | void(uint32) |
| UIManager_GetSaveGameMetadataImpl | string(string, uint32&amp;, uint32&amp;) |
| UIManager_SetSaveGameMetadataImpl | void(string, string, string, string, uint64, uint64, bool) |
| UIManager_GetWorldMetadataImpl | string(string, uint32&amp;, uint32&amp;, uint64&amp;, uint32&amp;, uint32&amp;) |
| UIManager_GetWorldNameMetadataImpl | string(string) |
| UIManager_GetCustomMusicInfoImpl | string(uint32) |
| UIManager_WinAttachToCycleImpl | void(uint32, float32) |
| UIManager_WinDetachFromCycleImpl | void(uint32) |
| UIManager_SendBrowserCommandImpl | bool(uint32) |
| UIManager_CaptureSceneAsImage | uint32(uint32, uint32, uint32, uint32, uint32, uint32, System.Delegate) |

## Назначение

## Поведение

## Статус

В S07 `UIManager_GetMainWindowImpl() -> u32` возвращает стабильный ненулевой корневой дескриптор headless-хоста. `UIManager_GetClassIDImpl(handle: u32) -> u32` распознаёт корень как `Window` (`0x4EC1B8D8`) по таблице `UIManager.InitInstancePools` из локальной `UI.dll`. Для неизвестных дескрипторов возвращается 0. Оригинальный управляемый код создаёт оболочку окна и хранит делегаты событий. Этот контракт позволяет пройти `OnPostInit` без отрисовки и обработки ввода.

Загрузку макетов описывает раздел «Загрузка макета» ниже. На установленной копии запрос `0x1234` разрешился в макете `025C95B6:00000000:34E7CAF469BDC224` из `UI.package` и позволил оригинальному `BlackBackground` завершить вызов.

### Указатель и окно под курсором

После `World.OnWorldLoadFinished` задача `Sims3.UI.TooltipManager.Simulate`
на каждом шаге читает позицию курсора и ищет окно под ней через
`UIManager.GetWindowFromPoint`. Управляемый `WrapperFromHandle` для
дескриптора 0 вызывает `GetCustomControlID(0)` и `GetClassID(0)`. Класса
0 нет в таблице, поэтому затем вызывается `DestroyWindow(0)` и возвращается
`null`. Задача засыпает до следующего шага.

В TS3W 1.67.2 `UIManager_GetCustomControlIDImpl` (`0x77A660`) возвращает
0 для дескриптора без префикса `0x30000000`, для отсутствующего окна и для
окна, которое не является пользовательским элементом. Для окна фабрики
(интерфейсы `0x56BB768` и `0xEEC58382`) он возвращает его класс, для
прокси макета (интерфейс `0x3F29FC8`) — свойство `CustomControlID`
(раздел «Загрузка макета»).

`UIManager_GetMainWindowImpl` (`0x779540`) и `UIManager_GetChildByIDImpl`
(`0x77A7D0`) перед выдачей дескриптора добавляют окну ссылку (слот 0
таблицы окна) и регистрируют дескриптор с префиксом `0x30`.
`UIManager_DestroyWindowImpl` (`0x779430`) по дескриптору с этим префиксом
находит окно и снимает одну ссылку (слот 1). Окно уничтожается, только если
ссылок не осталось, а родитель свою ссылку держит. Управляемый
`WrapperFromHandle` вызывает `DestroyWindow` после каждого поиска: если
оболочка уже есть в кэше или класса нет в таблице. Так снимается ссылка,
добавленная поиском. Все окна headless-хоста держит родитель (главное окно —
сам хост), поэтому мост ничего не меняет.

`UIManager_GetChildByIDImpl(window, id, recursive)` для дескриптора без
живого окна возвращает 0. Иначе он ищет ребёнка через интерфейс окна
`0xEEEE8218` (слот `0xF4`, функция `0x514100`). Она обходит список детей
по порядку: сравнивает `ControlID` ребёнка (`+0x38`) и при рекурсивном
поиске сразу спускается в его поддерево, прежде чем перейти к следующему.

У главного окна TS3W есть дочерние окна, которых нет ни в одном макете
`UI.package`. Окно сцены `0x034B248B` (`UIManager.GetSceneWindow`) создаёт
нативная оболочка интерфейса. Headless-хост его не создаёт. Это решение
OpenHood: прямой поиск у главного окна его не находит.

Верхнее окно `0x0372D500` (`GetUITopWindow`) и его слои строит
`UIManager_InitUIHierarchyImpl` (`0x77A130`), который вызывает статический
конструктор `Sims3.UI.UIManager`. Функция работает, пока у менеджера окон
есть главное окно, и 19 раз вызывает `0x779FD0(родитель, id, флаг)`:

| Родитель | Окна |
| --- | --- |
| главное окно | `0x0372D500` |
| `0x0372D500` | `0x0372D50C`, `0x0372D511`, `0x0372D502`, `0x0372D50D`, `0x0372D50E`, `0x0372D504`, `0x0372D505`, `0x0372D506`, `0x0372D50A`, `0x0372D50F`, `0x0372D510`, `0x0372D512`, `0x0372D507`, `0x0372D508`, `0x0372D501` |
| `0x0372D502` | `0x0372D503`, затем `0x0372D50B` с флагом |
| `0x0372D501` | `0x0372D509` с флагом |

`0x779FD0` находит родителя: главное окно для 0, иначе рекурсивный поиск от
главного окна. Затем создаёт окно `Window` (`0x515C80`, 0x250 байт, флаги
`+0x70 = 0x2003`) и добавляет его ребёнком (`0x514FA0`). Ребёнок встаёт перед
первым ребёнком без флага `0x40`, так что поздние окна оказываются раньше.
Дальше задаются область родителя, `ControlID` и флаги `0x10`, `0x40` (если
передан флаг) и `0x4000`. Итог: `0x6013` или `0x6053`.

`UIManager_GetUInt32PropertyImpl` (`0x77B3C0`) читает свойство через таблицу
свойств окна: `WindowFlags` `0xEEC1B000` лежит в `+0x70`, `ControlID`
`0xEEC1B001` — в `+0x38` (`0x114E558`–`0x114E580`).
`UIManager_SetUInt32PropertyImpl` (`0x77D570`) для `0xEEC1B000` меняет флаги
по одному биту через `0x5147D0`. Побочные действия этой функции касаются
отрисовки и раскладки. Мост отвечает на оба свойства для окон
иерархии и макетов. Прочие свойства и главное окно по-прежнему считаются
неподдержанными. Дети макетов моделируются, поэтому промах поиска — обычный
ответ 0.

`Sims3.UI.MapTagController` при создании показывает слой `0x0372D50C`:
`GetUITopWindow().GetChildByID(0x0372D50C, true).Visible = true`.
`Visible` — бит `0x1` флагов, он уже установлен.

В Aurora Skies окно сцены запрашивает реакция урны на призрака
(`Urnstone.OnReactToGhost` → `GhostReaction.Test` →
`LiveDragHelperModel.CachedTopDraggedObject`). В TS3W без перетаскивания
окно сцены возвращает `TopDraggedObject = 0`, а `GetObject(0)` даёт null. Без
окна сцены свойство сразу возвращает null, поэтому тест реакции получает тот
же ответ.

Позицию курсора TS3W берёт из менеджера ввода и окон (`0x77ADB0`, объект
по адресу `0x11CD080`), окно под точкой ищет тот же менеджер (`0x779650`).
У headless-хоста нет указателя и показанных окон. Это решение OpenHood, а не
поведение TS3W: курсор стоит в начале экрана (0, 0), и под ним нет окна.
Оконный режим должен заменить его настоящим вводом и проверкой попадания.

## Загрузка макета

`UIManager_LoadLayoutAndAddToWindowByIDImpl(instance, group, type, parentId)`
(`0x77A440`) ищет родителя рекурсивным `GetChildByID` от главного окна и без
него возвращает 0, ничего не читая. `UIManager_LoadLayoutAndAddToWindowImpl`
(`0x77A300`) получает дескриптор родителя и без живого окна тоже возвращает
0. Оба создают объект макета (`0x7E7B30`) и читают ресурс `0x025C95B6`
(`0x7E7B90`) глобальным сериализатором (`0x11CD118`) с XML-читателем
(`0x54BC50`, `0x54BA10`). Нечитаемый или отсутствующий ресурс мост
по-прежнему отдаёт как 0.

Читатель создаёт объекты в порядке документа. Объект с ненулевым `id`
вне диапазона `-0x10000..=-0x8001` попадает в экспорт макета (`0x54B6E0`);
при повторе `id` позднее значение заменяет раннее. Для объекта без `id`
читатель берёт свой счётчик, такой объект не экспортируется. Свойства
читаются по мере появления. Окна — объекты прямо под `graph` и объекты в
свойстве `Children` (`0xEEC1B00B`, список в `+0x210`). Остальные объекты
(рисовальщики, раскладки, эффекты) лежат в свойствах, которые headless-хост
не использует. У окна мост хранит `ControlID`, `WindowFlags` (до свойств
`0x2003`, как в `0x515C80`) и класс из `clsid`.

Класс окна определяет его поведение:

- Класс, для которого скрипт вызвал `UIManager_RegisterCustomControlFactoryImpl(id, true)`
  (`0x7793C0` → `0x7E29B0`), создаёт фабрика `0x7E3BF0` (окно `0x7E3020`).
  `false` снимает фабрику (`0x7E2820`). `UIManager.LoadCustomControls`
  регистрирует так все типы из ресурса `CustomControls`, например
  `TabControl` `0xABE1D879` и `ItemGrid` `0x05820917`. `GetClassID` и
  `GetCustomControlID` такого окна возвращают этот класс (`0x7E2900`).
  Конструктор сразу посылает главному окну `CustomControlPreLoad`
  (`0x036997E5`).
- `Sims3CustomWindow` `0x03AA4128`, `Sims3CustomButton` `0x03AA4138` и
  `Sims3CustomDialog` `0x03AA4148` — прокси. Их пользовательский
  идентификатор — свойство `CustomControlID` (`0x03AA2000`), а слот 6
  (`0x782B30`, `0x782B60`, `0x782B90`) посылает главному окну
  `CustomControlLoad` (`0x036997E6`).
- Остальные классы — стандартные окна.

Конструкторы пользовательских элементов регистрируют свойства скрипта через
`WindowBase.RegisterCustomProperty` → `UIManager_RegisterCustomControlDelegatesImpl`
(`0x77A2A0`). TS3W ищет окно по дескриптору и запрашивает у него интерфейс
пользовательского элемента `0x56BB768`. Отвечает только окно фабрики
(`0x7E28E0`, таблица `0x101B770`). Для другого или неизвестного дескриптора
вызов ничего не делает. Окно фабрики хранит таблицу свойств (`+0x258`):
идентификатор свойства → тип (`u16`), делегаты чтения и записи. `0x7E2FB0`
добавляет запись, только если свойства ещё нет: повторная регистрация того же
идентификатора не меняет первую. Делегаты вызывают раскладка и отрисовка.
Headless-хост их не вызывает, поэтому OpenHood хранит таблицу без вызовов.

Свойство `Children` (`0x5145A0`) обходит список с конца и добавляет каждого
ребёнка через `0x514FA0`. Добавление ставит ребёнка перед первым ребёнком
без флага `0x40`, поэтому итоговый порядок совпадает с документом. После
вставки `0x514FA0` присоединяет ребёнка, если присоединён родитель, и
вызывает его слот 6. У прокси это событие загрузки, у остальных — ничего.
После чтения графа макет (`0x7E92A0`, слот 3 таблицы `0x101C824`) посылает
загрузку для прокси верхнего уровня в порядке документа. Затем `0x54A530`
добавляет каждое окно верхнего уровня к родителю через тот же `0x514FA0`.
Поэтому прокси верхнего уровня получает загрузку дважды: до присоединения и
после. Управляемый `OnCustomControlLoad` во второй раз ничего не делает: к
этому времени `Init` уже вызван.

Присоединение (`0x50D9F0`) отмечает окно присоединённым, посылает изменение
области (`0xF`), присоединяет детей, затем посылает `Attach` (`0x10`) и
сообщение `0xE` с аргументом -1. Обработчик `Attach` окна фабрики
(`0x7E3C30`, слот `0x6C`) посылает `CustomControlLoad`, а если он уже
срабатывал раньше — сначала `CustomControlPreLoad`. Мост снимает список
детей в момент присоединения окна.

События уходят в скрипт через `0x7801E0`: управляемый
`UIManager.ProcessEventCallback(окно, тип, источник, получатель, arg1, arg2,
arg3, 0, 0, 0, 0, false, null)`. Для событий пользовательских элементов
(`0x7E2860`, `0x782A40`) окно — главное, источник — сам элемент,
получатель — 0. TS3W посылает их, только пока есть объект интерфейса
скрипта (`0x11D6988`); мост — после того как `oh-compat` зарегистрировал
`oh_ui_enable_events`. Ошибку скрипта мост пишет в поток ошибок и считает
событие необработанным.

`UIManager_RegisterEventImpl(окно, тип)` (`0x77B150` → `0x742460`)
добавляет тип в оконную процедуру скрипта (`0x742080`), установив её при
первом вызове (`0x515900`). `UIManager_DeRegisterEventImpl` (`0x77B1A0`)
убирает тип. Процедура (`0x742110`) пересылает сообщение окна в скрипт с
окном, источником и получателем, равными самому окну. Мост пересылает
`Attach` и `0xE` для окон, где тип зарегистрирован; скрипт сам отбрасывает
типы без обработчика. Установка процедуры на присоединённое окно сразу
посылает ей `Attach`. До скрипта он не доходит: управляемый `RegisterEvent`
добавляет делегат после нативного вызова. Изменение области несёт
прямоугольник окна (особая ветка `0x7802BA`). Раскладки у headless-хоста
нет, поэтому зарегистрированное `0xF` записывается как неподдержанное.

## Свойства окон

Свойства окна — поля объекта, описанные таблицей класса. Таблица `Window`
(`0x4EC1B8D8`) лежит по адресу `0x114E550`: 17 записей по 20 байт, в каждой
идентификатор (`+8`), а в `+0xC` — смещение поля (старшие 16 бит) и тип
(младшие 12 бит). Например, `WindowFlags` `0xEEC1B000` хранится в `+0x70`,
`ControlID` в `+0x38`, `Area` `0xEEC1B005` (rectf) в `+0x50`, `ShadeColor`
в `+0x1FC`. У кнопки `ButtonStateFlags` `0xEEC1D001` — поле `+0x78`.
Записи с типом 1 вкладывают таблицу базового класса, и поиск `0x5118B0`
спускается в неё.

`UIManager_GetUInt32PropertyImpl` (`0x77B3C0`), `GetFloatPropertyImpl`
(`0x77B5B0`) и `GetRectFloatPropertyImpl` (`0x77B810`) ищут свойство в
таблице и копируют первые 4, 4 или 16 байт поля. Если свойства нет, ответ —
0 (для прямоугольника — без записи). Макет пишет поля при чтении
(`0x54B290`). Мост хранит скалярные поля макета: `uint32`, `int32`,
`float`, `rectf`, `pointf`, `bool`, `string` и структуры `Borders`
(левая, верхняя, правая, нижняя граница — как прямоугольник). Флаги и
`ControlID` известны для всех окон. Другие поля главного окна и окон
иерархии мост не знает, и такой вызов записывается как неподдержанный.
Свойство `Area` — это запрошенная область окна (поле `+0x50`; в таблице
свойств окна у `Area` смещение `0x50`). Действующая область лежит в
`+0x40`. Сдвиг области (`0x514950`) копирует запрошенную область в
действующую и у присоединённого окна посылает процедурам окна (`WinProcs`,
смещение `0x218`) сообщение `0xF` с указателем на действующую область
(`0x50CA50`). Обработчик этого сообщения у раскладок (`0x532CE0`, общий у
`SimpleLayout` и `CenterInParentLayout`) берёт действующую область
родителя, пересчитывает по ней только переданную действующую область и
выравнивает её: правая граница не меньше левой, нижняя не меньше верхней.
Запрошенную область процедуры не меняют, поэтому `GetRectFloatPropertyImpl`
отдаёт для `Area` значение макета или последнего `SetRectFloatPropertyImpl`
и у окна с процедурами.

`UIManager_SetUInt32PropertyImpl` (`0x77D570`) различает свойства:

- `WindowFlags`: изменённые биты ставятся по одному, от младшего, через
  `0x5147D0`. Если окно присоединено, изменение бита 1 посылает самому окну
  сообщение `0x21` (аргумент — бит установлен). Каждое изменение посылает
  `0xE` с аргументами 1, старые флаги и новые флаги. Остальные действия
  `0x5147D0` касаются отрисовки и слотов указателя (фокус, захват). У
  headless-хоста эти слоты пусты.
- `ShadeColor` (`0x513A10`) и `0xEEC1B009` (`0x513BB0`) только сохраняют
  значение и перерисовывают окно.
- `ButtonStateFlags` (`0x77D678`) есть только у кнопки (интерфейс
  `0x8ED27E7A`, `0x779DC0`). Кнопка (`0x518390`) сравнивает состояние с
  полем `+0x78`. Если оно изменилось, `0x5139B0` сохраняет его и посылает
  самому окну сообщение `0x12` (новое состояние, старое). Если байт
  «раскладка устарела» (`+0x254`) сброшен, кнопка ставит его и флаг окна 8
  через `0x5147D0`.
- Остальные свойства проходят общий путь (`0x511950`): значение пишется в
  поле в его собственном типе, затем вызывается обработчик изменения
  (`+0x1C` описателя) того класса, которому принадлежит запись, а не класса
  окна. Поле `Window` у кнопки обновляет окно обработчиком `Window`
  (`0x77EA70` → `0x514340`). У присоединённого окна обновление
  заканчивается сообщением `0xE` (-1). Обработчик `Grid` (`0x539350` →
  `0x5241D0`) ставит байт «раскладка устарела» (`+0x258`) и флаг окна 8,
  если байт сброшен, затем обновляет окно. Мост знает простые поля без
  собственных аксессоров: беззнаковые (тип 9) и знаковые (тип 5) 32-битные
  поля `Window`, `Grid` (у сетки), полосы прокрутки (у неё) и первое поле
  `Text` (у текста). Поля с аксессорами записываются как неподдержанные.
- Полоса прокрутки (`0x8EF37D6D`, обработчик `0x535C10`) сравнивает
  целевое значение (`0xEEC1C00A`, `+0x25C`) с запомненным (`+0x258`). Если
  они различаются, `0x535D30` округляет цель до шага `ArrowDelta`, когда
  в `ScrollbarFlags` стоит бит 2 (половина шага округляется вверх),
  ограничивает её сверху `TopBoundValue - VisibleRange`, затем снизу
  `MinValue`, и запоминает в обоих полях. Цель, отличная от `Value`,
  запускает плавную прокрутку по времени (`+0x260`, `+0x298`). Её мост не
  выполняет и записывает вызов как неподдержанный. Нулевой шаг TS3W делит
  без проверки; мост такой вызов тоже не моделирует. Затем `0x536470`
  ставит байт `+0x28C` и флаг 8, если байт сброшен, и окно обновляется.
  Конструктор (`0x538BD0`) задаёт поля: `Value`, `MinValue` и цель 0,
  `TopBoundValue` 0x100, `VisibleRange` 0x10, `PageOverlap` и `ArrowDelta`
  1, `MinThumbSize` 8, `Orientation` 2, `ScrollbarFlags` 0. Геттеры
  отвечают ими, пока макет или скрипт их не заменят.

Конструкторы кнопки (`0x51A2F0`), сетки (`0x52B7C0`) и полосы прокрутки
ставят байт «раскладка устарела» и флаг окна 8. Флаги из макета потом
переписывают поле целиком. В TS3W байт и флаг 8 сбрасывает проход
отрисовки (у кнопки слот `0x68` → `0x51A450`), и следующее изменение
ставит их снова. Headless-хост ничего не рисует, поэтому байт остаётся
поставленным, и изменения флаг 8 не трогают. В TS3W результат зависит от
того, успел ли пройти кадр; это расхождение мост принимает сознательно.

`UIManager_SetRectFloatPropertyImpl` (`0x77B6A0`) выделяет `Area`. Для
него `0x513A90` сравнивает новую область со старой и, если она
изменилась, сохраняет её и вызывает слот `0x94` интерфейса окна. У
`Window`, `Text`, `TextEdit`, прокси пользовательского окна и окна фабрики
(`0x101B648`) это `0x514950`. Кнопка и прокси пользовательской кнопки
(`0x518050`) сначала ставят байт «раскладка устарела» и флаг 8, если байт
сброшен. Полоса прокрутки (`0x539230`) так же сначала вызывает `0x536470`
(байт `+0x28C` и флаг 8), затем `0x514950`. У `Grid`, `Dialog`, `ComboBox`
и ползунка слот свой, их мост не моделирует.
`0x514950` у неприсоединённого окна только запоминает область. У
присоединённого окна он посылает сообщение `0xF` процедурам и скрипту
(`0x50CA50`) и заново раскладывает детей (`0x513C40`). Раскладки
`SimpleLayout`, `CenterInParent`, `HudLayout` и `ProportionalLayout` мост
выполняет сам (раздел «Действующая область и экранные координаты»).
Поэтому неподдержанным записывается только присоединённое окно, у которого
в поддереве есть другая процедура, пустой список `WinProcs` или обработчик
`0xF`. Другие прямоугольные свойства тоже
остаются неподдержанными.

`UIManager_SetStringPropertyImpl` (`0x77BAE0`) пропускает пустой
указатель. `Caption` (`0xEEC1B00A`) идёт в слот `0x78` интерфейса: у всех
перечисленных классов, кроме `TextEdit` (`0x541F90`), это `0x515810`. Он
сравнивает строку с полем `+0x7C` (у нового окна оно пустое) и, если она
изменилась, сохраняет её. Если окно присоединено, оно получает сообщение
`0xE` (2). `Tooltip` (`0xEEC1B00F`) проходит общий путь и обновление
`Window`.

`UIManager_GetParentWindowImpl` (`0x77A760`) возвращает родителя окна
(`+0x2C`) или 0. `UIManager_AddChildImpl` (`0x77AA80`) вызывает `0x514FA0`
родителя, как и макет: ребёнок связывается, присоединяется вместе с
родителем и получает обработчик загрузки. Ребёнка, у которого уже есть
родитель, `0x514FA0` не отвязывает; мост записывает такой вызов как
неподдержанный. `UIManager_DestroyLayoutImpl` (`0x77A570`) снимает ссылку
макета. Последняя ссылка вызывает деструктор `0x7E8CB0`, и он освобождает
граф. Верхние окна графа без родителя уходят вместе с поддеревом, а окна,
которые скрипт уже вставил в дерево, остаются у родителя. Дескриптор без
макета вызов пропускает.

Сообщения доходят до скрипта через процедуру окна, если окно
зарегистрировало их тип. Скрипт получает первые три аргумента сообщения
(`+0xC`, `+0x10`, `+0x14`), это общая ветка `0x7818D7`.

`UIManager_IsWindowAttachedImpl` (`0x77AA20`) отвечает, присоединено ли
окно к дереву менеджера окон. Главное окно и слои иерархии присоединены
всегда.

## Порядок детей и курсоры

Дети окна лежат в списке с головой по смещению `+0x20C`. Новый ребёнок
встаёт перед первым ребёнком без флага `0x40` (`0x514FA0`). Поэтому
ведущие дети с этим флагом идут первыми в порядке добавления, а остальные
добавляются в начало своей группы.

`UIManager_GetChildByIndexImpl(окно, индекс)` (VA `0x77A850`) идёт от
головы списка столько шагов, сколько задаёт индекс. Индекс читается как
знаковый. Отрицательный индекс или индекс за концом списка дают 0, так же
как неизвестное окно. Для найденного ребёнка возвращается его дескриптор.
У главного окна TS3W есть встроенные дети, которых headless-хост не
создаёт, например окно сцены. Поэтому запрос по индексу к главному окну
OpenHood записывает как неподдержанный.

`UIManager_MoveDrawOrderImpl(окно, вперёд)` (VA `0x77ABF0`) берёт
родителя окна. Окно без родителя остаётся на месте. Перемещение вперёд
(`0x515040`) ставит ведущего ребёнка в голову списка, а обычного — перед
первым ребёнком без флага `0x40`. Перемещение назад (`0x5150B0`) ставит
ведущего ребёнка за последним ведущим, а обычного — в конец списка. Затем
менеджер окон только планирует перерисовку (`0x50AF20`). Перестановка
сохраняет взаимный порядок остальных детей, поэтому у главного окна она
точна и без встроенных детей.

`UIManager_InvalidateCursorImpl(окно)` (VA `0x77AF30`) записывает флаги
окна (`+0x70`) обратно. Менеджер окон обновляет курсор, только если это
окно или его потомок находится под указателем (`0x50AEC0`). Headless-
указатель не лежит ни над одним окном, поэтому вызов ничего не меняет.

`UIManager_RegisterWindowCursorImpl(курсор, окно, точка, регистрация)`
(VA `0x77AF90`) при регистрации для живого окна записывает в таблицу
менеджера курсоров окно и точку захвата. Ключ таблицы — ID курсора.
Координаты точки усекаются к нулю до целых (`cvttss2si`), прежняя запись
заменяется (`0x7F2810`). Снятие регистрации удаляет ID курсора независимо
от окна (`0x7F2770`). OpenHood хранит такую же таблицу. Отображаемый курсор
в headless-хосте не меняется.

## Действующая область и экранные координаты

Действующая область окна (`+0x40`) задаётся в координатах родителя. Её
меняют три пути:

- Присоединение (`0x50D9F0`) вызывает `0x50CA50` до детей: запрошенная
  область копируется в действующую, затем процедуры окна получают
  сообщение `0xF` с указателем на неё.
- Новая запрошенная область (`0x513A90`) вызывает `0x514950`. Тот копирует
  её в действующую, а у присоединённого окна снова посылает `0xF`.
- Если у окна изменился размер, `0x513C40` заново размещает детей с флагом
  окна `0x800` и всё их поддерево.

Остальные дети, а при сдвиге без смены размера все дети, следуют за окном
в зависимости от внутренних полей `+0x1F8` и `+0x1F9`. OpenHood их не
хранит и такие области считает неизвестными. Конструктор окна (`0x515C80`)
обнуляет обе области. Окна иерархии UI (`0x779FD0`) получают область
родителя. Главное окно OpenHood покрывает режим экрана из `Options.ini` от
начала координат, как окно сцены, которое `0xEC1600` растягивает на этот
режим.

Процедуры раскладки из списка `WinProcs` применяются по порядку. Обработчик
`0xF` (`0x532CE0`) берёт действующую область родителя P и вызывает
раскладку (слот `0x14` её интерфейса). После этого правая граница
поднимается до левой, если она меньше, а нижняя — до верхней.

- `SimpleLayout` (`0x532D60`), поле `Anchor` (`0x0F3D0000`, по умолчанию 5).
  Биты: 8 — правый край, 4 — левый, 2 — нижний, 1 — верхний. По каждой оси
  при якоре дальнего края этот край сдвигается на размер P по оси, а без
  якоря ближнего края сдвигается и ближний край. Без обоих якорей оба края
  сдвигаются назад на ближний край P.
- `CenterInParentLayout` (`0x7E9880`), поле `VerticalSpacing` (по умолчанию
  0.5). Если P пустая, область остаётся на месте. Иначе область сдвигается
  на целые единицы (`cvttss2si`): по горизонтали — на половину свободной
  ширины минус левый край, по вертикали — на свободную высоту, умноженную на
  `VerticalSpacing`, минус верхний край.
- `HudLayout` (`0x1C9302DD`, применение `0x7E9600`) хранит `Anchor`
  (`0x0F3D0000`, по умолчанию 5) и `Dimensions` (`0x0F3D0001`, по умолчанию
  1024×768 из конструктора `0x7E9A40`) — размер родителя, под который
  сделан макет. У пустого родителя (`l >= r` или `t >= b`) область не
  меняется. С якорем справа (8) правый край, а без якоря слева (4) и
  левый, сдвигается на ширину родителя минус ширину `Dimensions`. С якорем
  снизу (2) так же сдвигаются нижний край и, без якоря сверху (1), верхний.
- `ProportionalLayout` (`0xAF3DF411`, применение `0x532F30`) хранит
  `Proportions` (`0x0F3D0000`, четыре числа `float` в элементах `value`, по
  умолчанию нули из конструктора `0x5330C0`). К левому и правому краям
  прибавляются ширина родителя, умноженная на первую и третью доли, к
  верхнему и нижнему — высота на вторую и четвёртую. Порядок: левый,
  правый, верхний, нижний. Проверки пустого родителя нет.
- Эффекты `Fade` (`0x6F2B6D2C`), `GlowModulate` (`0xA03BE1DE`), `Modulate`
  (`0x2F8BBB4D`), `Glide` (`0xCF2B2AD4`), `Rotate` (`0xCF2B2AD5`) и
  `Inflate` (`0x4F3DAF02`) разбирают сообщения общим обработчиком
  `0x5172E0`, `StaticRotate` (`0x037D7402`) — обработчиком процедур
  `0x5049B0`. Сообщение `0xF` обоим безразлично, поэтому область эффект не
  меняет и не ограничивает. Сообщение `0x14` (пересчёт матрицы окна)
  вызывает слот `0xA0` эффекта, у `StaticRotate` — `0x53D240`. У `Fade`,
  `GlowModulate` и `Modulate` этот слот пустой (`0x861C50`). Остальные
  четыре меняют матрицу по состоянию анимации, которое OpenHood не
  моделирует. Поэтому перевод координат через окно с таким эффектом
  записывается как неподдержанный.
- Другие процедуры (`Grow`, `BiStateControllerEffect` и прочие) OpenHood не моделирует, и область такого окна неизвестна.

`UIManager_WindowScreenTransformImpl(окно, точка, результат, в экран)`
(VA `0x77ADE0`) для неизвестного дескриптора ничего не пишет, и управляемый
код оставляет (-1, -1). Перевод из окна в экран (`0x514C20`, слот `0xC4`)
идёт от окна вверх до корня. На каждом уровне точка без половины размера
действующей области проходит через матрицу окна (`+0xB0`, `0x511D60`) и
прибавляется к центру области. Матрицу задаёт свойство `0xEEC1B008`, которое
не задаёт ни один макет, и эффекты, меняющие матрицу (см. выше). Без них
матрица единичная. Вычисления повторены в `f32` в порядке TS3W. Если
действующая область какого-либо окна в цепочке неизвестна, вызов
записывается как неподдержанный.

Перевод из экрана в окно (`0x514DB0`, слот `0xCC`) использует матрицу,
которую менеджер окон кэширует в `+0x1A0`. Перед переводом `0x514DB0` ищет
в цепочке родителей самое верхнее окно с флагом `+0x1F8 & 4` и через
`0x50DB00` пересчитывает его кэш (`0x50CB60`) вместе с кэшами всех
потомков. Флаг ставит `0x50B470` при присоединении окна (`0x50D9F0`), при
каждой смене действующей области (`0x514950`) и при повторной раскладке
(`0x513C40`). Поэтому кэш всегда соответствует текущим областям, и OpenHood
считает его заново при каждом вызове.

Матрицы — 4×4 строками, точка — строка, сдвиг — в строке 3. Вид матрицы
лежит в `+0x40`: 0 — единичная, 1 — со сдвигом. `0x50CB60` строит матрицу так:

1. Корень (без родителя) получает сдвиг на минус центр своей области
   (`0x5125E0`). Остальные окна копируют матрицу родителя и прибавляют к
   строке 3 минус центр, умноженный на `w` строки 3 (`0x5126D0`).
2. Матрица умножается на обратную к матрице окна (`0x511C10`). Для
   единичной матрицы (вид 0) это пропускается.
3. К строке 3 тем же способом прибавляется половина размера области.

Центр и половина размера считаются в `f32` как `(r + l) * 0.5` и
`(r - l) * 0.5`, а их `z` равен 0. Перевод умножает `x` на строку 0, `y` на
строку 1, складывает результаты и прибавляет строку 3. Если `z` строки 2 не
лежит в пределах ±`2^-23` (`0x34000000`), из точки вычитается строка 2,
умноженная на `z / z₂`. Если `w` точки лежит в этих пределах, результат
(0, 0). Иначе `x` и `y` умножаются на `1 / w`. Для единичных матриц окон
результат — точка, сдвинутая на сумму `(−центр + половина)` по цепочке от
корня. Неизвестная действующая область в цепочке записывается как
неподдержанная, как и при переводе в экран.

## Изображения и маски попадания

`UIManager_LoadUIImageImpl(instance, group, type)` (VA `0x77F350`) работает
по типу ресурса:

- Тип из таблицы `0x1089780` (24 типа, два младших бита не сравниваются,
  `0xD63980`) читает ресурс своим читателем (`0x7E8390`).
- Тип `0x0CC0EC90` строит изображение без ресурса. OpenHood записывает его
  как неподдержанный.
- Остальные типы уходят в фабрику изображений UI (`0x7E88D0`). Она
  принимает только DDS `0x00B2D882`, PNG `0x2F7D0004`, JPEG `0x2F7D0002` и
  `0x2F7D0006` (`0x7E73D0`), для других типов ответ 0.

Стек замен изображений фабрики (`0x11658CC`) заполняет и очищает чтение
макета (`0x7E8DC0`, `0x7E8CB0`), поэтому при вызове из скрипта он пуст.

`UIManager_LoadUIHitMaskImpl` (VA `0x779470`) идёт к фабрике масок
(`0x548CB0`). Она принимает типы с `0x2F7D0000` по `0x2F7D0031`, для других
типов ответ 0. Тип `0xFFFFFFFF` OpenHood записывает как неподдержанный.

Если ресурса нет в установленных пакетах, ответ 0. Иначе новый объект
регистрируется в таблице дескрипторов менеджера окон (слот `0xC8`, префикс
`0x30`) и получает новый дескриптор. Headless-хост выдаёт его из того же
счётчика, что и дескрипторы окон. Пока поиск ресурсов игры не готов, вызов
записывается как неподдержанный.

`UIManager_DestroyUIImageImpl`, `UIManager_DestroyUIHitMaskImpl` и
`UIManager_DestroyDrawableImpl` в TS3W — та же функция `0x779430`, что и
`DestroyWindowImpl`. По дескриптору с префиксом `0x30` она находит объект и
снимает одну ссылку (слот 1). Изображения и маски использует только
отрисовка, а headless-хост ничего не рисует, поэтому вызов ничего не меняет.
