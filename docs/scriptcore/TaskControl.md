# ScriptCore.TaskControl

| Метод | Сигнатура |
| --- | --- |
| TaskControl_GetTaskContext | bool(uint64, bool, ScriptCore.TaskContext&amp;) |
| TaskControl_SetTaskContext | bool(uint64, ScriptCore.TaskContext&amp;) |
| TaskControl_ResolveFieldReference | bool(uint64, ScriptCore.TaskFieldReference&amp;) |
| TaskControl_GetFieldValue | object(uint64, ScriptCore.TaskFieldReference&amp;) |
| TaskControl_SetFieldValue | void(uint64, ScriptCore.TaskFieldReference&amp;, object) |
| TaskControl_SetFieldReference | void(uint64, ScriptCore.TaskFieldReference&amp;, ScriptCore.TaskFieldReference&amp;) |
| TaskControl_GetMethodChecksum | bool(native int, uint32&amp;) |
| TaskControl_LoadNativeYieldObject | uint32(uint32, int32) |
| TaskControl_SaveNativeYieldObject | int32(uint32, uint32) |
| TaskControl_ReleaseYieldingCall | void(uint32) |
| TaskControl_CanSaveYieldingCall | bool(uint32) |

## Назначение

## Поведение

## Статус
