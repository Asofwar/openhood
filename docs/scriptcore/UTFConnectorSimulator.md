# ScriptCore.UTFConnectorSimulator

| Метод | Сигнатура |
| --- | --- |
| Simulator_GetCurrentTaskImpl | uint64() |
| Simulator_GetTickCountImpl | int64() |
| Simulator_CreateObjectImpl | uint64(uint64, uint32, uint32, uint8[]) |
| Simulator_DestroyObjectImpl | void(uint64) |
| Simulator_DisableScriptImpl | void(uint64) |
| Simulator_SleepImpl | bool(uint32) |
| Simulator_SetYieldingDisabledImpl | void(bool) |
| Simulator_WakeImpl | void(uint64, bool) |
| Simulator_GetTaskImpl | Sims3.SimIFace.ITask(uint64, bool) |
| Simulator_CountResources | uint32(uint64, uint32, uint32) |
| Simulator_LoadXmlAsString | string(uint64, uint32, uint32) |
| Simulator_LoadNthXmlAsString | string(uint32, uint64, uint32, uint32) |
| Simulator_LoadXmlAsDocument | System.Xml.XmlDocument(uint64, uint32, uint32) |
| Simulator_LoadNthXmlAsDocument | System.Xml.XmlDocument(uint32, uint64, uint32, uint32) |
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

## Назначение

Альтернативные объявления операций [симулятора](Simulator.md) в ScriptCore.

## Поведение

Два метода экспорта файлов используют `Sims3Common.dll`, остальные 26
методов используют `UTFConnector.dll`. В обёртке сна `true` означает
прерывание. Удаление задачи учитывает тот же экземпляр исключения, что
и основной мост планировщика.

## Статус

[Правила выбора обработчика и границы поддержки](UTFConnector.md).
