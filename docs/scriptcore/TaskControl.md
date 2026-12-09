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

Читатель `TaskStateCollection` проверяет сохранённые контрольные
суммы методов. Прослойка вычисляет сумму из фактического тела
CIL методом, подтверждённым на Steam 1.67.2.024037. Она учитывает
коды инструкций и числовые операнды, пропускает токены метаданных
и сохраняет штатное решение о несовпадении. Метод без тела или с
неподдерживаемым кодом не проходит проверку.

Начальное значение равно `0x050C5D1E`. Для каждого учитываемого
байта сумма умножается на `0x01000193` по модулю 2³² и
складывается с этим байтом через XOR. Хвост из одного байта
при входе в следующий шаг не обрабатывается. Блок переключения
учитывает счётчик и все смещения.

На сохранении совпала 61 из 63 сумм. Штатный читатель отклонил
56 контекстов. Каждый зависит от несовпавшей суммы
`ScriptProxy.Simulate`. Два контекста также ссылаются на метод
делегата без тела CIL. Проверено по таблицам в памяти, без
изменения сохранения.

Отдельная проверка метаданных подтвердила, что сохранённая
сумма `ScriptProxy.Simulate` совпадает с локальной версией
`ScriptCore` из `NRaas_ErrorTrap.package`. Хост загрузил обе сборки
из этого пакета и подтвердил 62 из 63 сумм. Штатный `LoadObjectStack`
передал 52 принятых контекста соответствующим прокси. Проверка требует
того же экземпляра контекста в прокси и очищенного исходного слота.
Штатный загрузчик отклонил четыре контекста и пометил их прокси для сброса. Исполнение стеков после загрузки предстоит
проверить при работающей симуляции.
[Исходники NRaas ErrorTrap](https://github.com/Chain-Reaction/NRaas/blob/master/Sims3/Compiler/ErrorTrap.cs)
