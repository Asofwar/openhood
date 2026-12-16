# ScriptCore.UTFConnectorUIManager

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
| UIManager_GetCASThumbnailImageImpl | uint32(Sims3.SimIFace.ResourceKey, int32, uint32, uint32, bool, Sims3.SimIFace.ThumbnailSize) |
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
| UIManager_UpdateResolutionImpl | void(uint32, uint32, uint32, bool) |
| UIManager_SetResolutionImpl | void(uint32, uint32, uint32, bool) |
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

Альтернативные объявления операций [UIManager](UIManager.md) в ScriptCore.

## Поведение

У всех 110 объявлений модуль `UTFConnector.dll`. Для миниатюры CAS
управляемая сторона передаёт флаг перед размером. Палитра использует
свой исходный маршалер. Эти различия учитываются при перенаправлении.

## Статус

[Правила выбора обработчика и границы поддержки](UTFConnector.md).
