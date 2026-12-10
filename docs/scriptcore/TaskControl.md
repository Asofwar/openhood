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

Импорты `TaskControl` обслуживают снимки и восстановление контекста задачи, ссылки на поля и нативные объекты ожидания. Обычный сон и пробуждение проходят через [Simulator](Simulator.md). Границы подтверждены локальной проверкой метаданных и направлений вызовов `ScriptCore.dll` из Steam-сборки 1.67.2.024037.

## Поведение

- Запрос контекста передаёт `taskId`, флаг `methodsOnly` и выходной параметр `TaskContext&`. Установка передаёт тот же идентификатор и ссылку на контекст. Управляемые адаптеры вызывают соответствующие нативные импорты. Импорты полей отдельно разрешают ссылку и читают либо записывают значение. Для запроса контрольной суммы управляемый адаптер передаёт нативное значение `RuntimeMethodHandle`.
- `LoadNativeYieldObject` принимает сохранённые данные и получает нативный дескриптор. Управляемый адаптер создаёт `NativeYieldingCall` при наличии действительного дескриптора. По этому дескриптору проверяется возможность сохранения и записывается состояние. `Dispose` и финализатор `NativeYieldingCall` освобождают дескриптор через `TaskControl_ReleaseYieldingCall`.
- В одной ветке `ScriptProxy.PreSimulate` ждёт один симуляционный тик перед восстановлением сохранённого контекста. Путь `RestoreSavedTaskContext` запрашивает восстановление через `LoadSaveManager.RequestTaskRestore` и на ветке ожидания вызывает `Simulator.Sleep` со значением `uint32::MAX`.

## Статус

Проверены управляемые переходы, использование дескриптора и точки освобождения. Двоичный формат сохранённого контекста, правила восстановления, значение максимального тайм-аута и время нативного пробуждения требуют отдельной проверки.
