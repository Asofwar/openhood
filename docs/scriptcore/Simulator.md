# ScriptCore.Simulator

| Метод | Сигнатура |
| --- | --- |
| Simulator_GetCurrentTaskImpl | uint64() |
| Simulator_GetTickCountImpl | int64() |
| Simulator_CreateObjectImpl | uint64(uint64, uint32, uint32, uint8[]) |
| Simulator_DestroyObjectImpl | void(uint64) |
| Simulator_DisableScriptImpl | void(uint64) |
| Simulator_SleepImpl | bool(uint32) |
| Simulator_WakeImpl | void(uint64, bool) |
| Simulator_SetYieldingDisabledImpl | void(bool) |
| Simulator_GetTaskImpl | Sims3.SimIFace.ITask(uint64, bool) |
| Simulator_CountResources | uint32(uint64, uint32, uint32) |
| Simulator_LoadXmlAsString | string(uint64, uint32, uint32) |
| Simulator_LoadNthXmlAsString | string(uint32, uint64, uint32, uint32) |
| Simulator_LoadXmlAsDocument | System.Xml.XmlDocument(uint64, uint32, uint32) |
| Simulator_LoadNthXmlAsDocument | System.Xml.XmlDocument(uint32, uint64, uint32, uint32) |
| MonoScriptHost_GetEnumSimpleName | string(System.Type, uint64) |
| MonoScriptHost_GetEnumSimpleHash | uint32(System.Type, uint64) |
| Simulator_CreateDnPExportFileImpl | string(uint32&amp;) |
| Simulator_CreateExportFileImpl | string(uint32&amp;, string) |
| Simulator_CreateScriptErrorFileImpl | string(uint32&amp;) |
| Simulator_AppendToScriptErrorFileImpl | bool(uint32, char[]) |
| Simulator_CloseScriptErrorFileImpl | bool(uint32) |
| Simulator_AddObjectImpl | void(object, uint64) |
| Simulator_GetUsedBytesImpl | int64() |
| Simulator_IsInitDoneImpl | bool(uint64) |
| Simulator_GetAllSimulationObjectKeysImpl | uint64[]() |
| Simulator_GetSimulationObjectNameImpl | string(Sims3.SimIFace.ResourceKey) |
| Simulator_EnableYieldAnalysis | void(Sims3.SimIFace.YieldAnalysisTaskHandler, Sims3.SimIFace.YieldAnalysisMethodHandler, Sims3.SimIFace.YieldAnalysisCallHandler) |
| Simulator_DisableYieldAnalysis | void() |
| Simulator_DidSecuritySystemFailImpl | bool() |
| Simulator_ClearReflectionCache | void() |
| Simulator_DoCPPProfile | int32(uint32, uint32) |

## Назначение

Управляемый фасад `Sims3.SimIFace.Simulator` вызывает реализацию `ISimulator`. В Steam-сборке 1.67.2.024037 фасад получает реализацию из данных домена, куда её регистрирует `ScriptCore.Simulator`. Локальная проверка метаданных и направлений вызовов выполнена на `SimIFace.dll`, `ScriptCore.dll` и `Sims3GameplaySystems.dll`.

## Поведение

- `AddObject` передаёт объект задачи и идентификатор в `Simulator_AddObjectImpl`. Для скриптовой логики управляемый адаптер создаёт `ScriptProxy` и связывает его с логикой перед регистрацией. Параметр `proxy` помечен `MarshalAs(IUnknown)`. Дескриптор COM требует своей передачи владения на границе хоста. `ScriptProxy.Simulate` вызывает `IScriptLogic.Simulate`, а `Stop` передаёт остановку логике. `DestroyObject` и `DisableScript` передают идентификатор соответствующим нативным импортам.
- `ITask` предоставляет `ObjectId`, `ClassName`, `Simulate`, `ExecuteType` и `Stop`. Идентификатор текущей задачи читает `Simulator_GetCurrentTaskImpl`. В метаданных перечисления `ScriptExecuteType` записаны `InitFailed=0`, `None=1`, `OneShot=2`, `Threaded=3`, `Task=4`. Эти значения фиксируют контракт передачи. Правила планирования каждого режима требуют проверки в запущенной среде.
- Перед `Sleep` фасад проверяет контекст задачи и разрешение уступать управление. Нативный `Simulator_SleepImpl` принимает `uint32 simTicks` и возвращает `bool` в формате `I1`. Управляемый адаптер отбрасывает результат импорта. `Wake` передаёт числовой идентификатор задачи и `I1`-параметр `assertIfNotSleeping`. Вариант `Wake` с одним аргументом передаёт `true`.
- Управляемый `SimClock.ConvertToTicks` использует 0,625 тика на игровую секунду, 37,5 на минуту, 2 250 на час, 54 000 на сутки, 378 000 на неделю и 19 656 000 на год. Вызовы из управляемых сборок передают результат такого пересчёта в `Sleep`. Это шкала игрового времени.

## Статус

В установленной сборке `FinalizerTask.StaticInitialize` создаёт задачу и вызывает публичный `Simulator.AddObject`. Вызов передаёт ID 0, затем управляемый адаптер читает `ITask.ObjectId` у зарегистрированного объекта. В проверке S05 мост назначил ID, запустил задачу и наблюдал два входа в `Sleep(30)` на одном потоке. Основной адаптер `ScriptCore.Simulator` игнорирует признак из `SleepImpl` и этим путём не доставляет отмену. Отдельный `UTFConnectorSimulator` выбрасывает `ResetException` при результате `true` у своего импорта сна. [Проверка S05](../script-host.md#планировщик-задач-и-проверка-s05)

Нативные правила для `Sleep(0)`, `Sleep(uint32::MAX)`, досрочного пробуждения и отмены требуют сверки с работающим оригиналом. Путь сохранения и восстановления контекста описан в [TaskControl](TaskControl.md).
