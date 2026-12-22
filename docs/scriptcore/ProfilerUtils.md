# ScriptCore.ProfilerUtils

| Метод | Сигнатура |
| --- | --- |
| ProfilerUtils_BeginEventImpl | void(string) |
| ProfilerUtils_EndEventImpl | void() |
| ProfilerUtils_MarkerImpl | void(string) |
| ProfilerUtils_CounterImpl | void(string, int32) |
| ProfilerUtils_DeltaImpl | void(string, int32) |
| ProfilerUtils_BeginLoadEventImpl | void(string) |
| ProfilerUtils_EndLoadEventImpl | void() |

## Поведение в Steam 1.67.2

В стандартной сборке пять зарегистрированных методов для начала и конца
события, маркера, счётчика и приращения немедленно возвращают управление.
Записи состояния и вызова обратного обработчика нет. Для двух методов
`BeginLoadEventImpl` и `EndLoadEventImpl` в этой группе не найдена
регистрация по имени. Поведение одноимённых событий GameUtils на них
не распространяется без дополнительного подтверждения.

Конструктор закрытый. TS3W вызывает его без проверки видимости, и прослойка
делает так же. Обёртка `EAProfiler` проверяет ссылку, поэтому отсутствие
службы на игру не влияло.

## Соседние точки входа с постоянным ответом

Локальный анализ Steam 1.67.2 показал несколько общих обработчиков
с разными сигнатурами. В таблице приведён результат непосредственного
вызова без учёта трассировки самого хоста.

| Функции | Результат |
| --- | --- |
| `GameUtils_DumpProfilerScopeAverages`, `GameUtils_ResetProfilerPeaks`, `GameUtils_ResetLoadEvents` | Возврат без изменения состояния |
| `Animation_SetMissingAnimationCallback`, `StreamHost_Flush`, `DownloadContent_ShutdownImpl` | Возврат без сохранения указателей или записи |
| `GameUtils_AddOrConfigureProfiler`, `GameUtils_AddOrConfigureLogReporter` | Истина |
| `GameUtils_IsCallstackProfilingEnabled`, `World_ObjectDesigner_SaveCurrentPresetAsXmlImpl` | Ложь |
| `GameUtils_GetFrameNumber` | Ноль как беззнаковое целое |
| `RouteManager_GetSteeringObjectRadius` | Ноль с плавающей точкой |

Хост отдельно сверяет типы результата и аргументов каждого импорта.
Для другой сигнатуры этот контракт неприменим. Эти результаты не
описывают радиус физической фигуры, работу файлового потока или счётчик
кадров в других интерфейсах.
