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

В S07 `UIManager_GetMainWindowImpl() -> u32` возвращает стабильный ненулевой корневой дескриптор headless-хоста. `UIManager_GetClassIDImpl(handle: u32) -> u32` распознаёт корень как `Window` (`0x4EC1B8D8`) по таблице `UIManager.InitInstancePools` из локальной `UI.dll`. Для неизвестных дескрипторов возвращается 0. Оригинальный управляемый код создаёт оболочку окна и хранит делегаты событий. `UIManager_RegisterEventImpl` пока пишет вызовы в трассу. Этот контракт позволяет пройти `OnPostInit` без отрисовки и обработки ввода.

`UIManager_LoadLayoutAndAddToWindowByIDImpl(instance: u64, group: u32, type: u32, parentId: u32) -> u32` открывает ресурс `0x025C95B6` из VFS и читает XML с корнем `graph`. Для экспортов `Window` в непосредственных объектах графа проверяются `cls`, `clsid` и `id`. `UIManager_GetWindowByExportIDImpl(layout: u32, exportId: i32) -> u32` возвращает дескриптор только для подтверждённого экспорта. На установленной копии запрос `0x1234` разрешился в макете `025C95B6:00000000:34E7CAF469BDC224` из `UI.package` и позволил оригинальному `BlackBackground` завершить вызов. Параметры позиции, цвета и привязки родителя не используются в headless-режиме.

### Указатель и окно под курсором

После `World.OnWorldLoadFinished` задача `Sims3.UI.TooltipManager.Simulate`
на каждом шаге читает позицию курсора и ищет окно под ней через
`UIManager.GetWindowFromPoint`. Управляемый `WrapperFromHandle` для
дескриптора 0 вызывает `GetCustomControlID(0)` и `GetClassID(0)`. Класса
0 нет в таблице, поэтому затем вызывается `DestroyWindow(0)` и возвращается
`null`. Задача засыпает до следующего шага.

В TS3W 1.67.2 `UIManager_GetCustomControlIDImpl` (`0x77A660`) возвращает
0 для дескриптора без префикса `0x30000000`, для отсутствующего окна и для
окна, которое не является пользовательским элементом. Все окна
headless-хоста относятся к стандартному классу `Window`, поэтому мост всегда
возвращает 0.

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
отрисовки и раскладки. Мост отвечает на оба свойства только для окон
иерархии. Прочие окна и свойства по-прежнему считаются неподдержанными.
Поиск, который не нашёл окно ниже окна макета или рекурсивно после загрузки
макета, тоже записывается как неподдержанный: дети макетов не моделируются.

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
