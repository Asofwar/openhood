# ScriptCore.Simulator

## Создание объекта из каталога

На диагностическом пути загрузки сохранения хост принимает точный
ключ OBJD и буфер переопределений с длиной исходного массива.
Штатная обёртка сохраняет формирование параметров, выбор запасного
объекта и вызовы ErrorTrap. Два проверенных вызова нативной фабрики
перенаправляются на эту границу по идентификатору сборки и форме
метода. [Формат буфера](../formats/object-overrides.md)

Из OBJK берутся класс скрипта и ссылка на модель. Нативная запись
получает уникальный GUID до вызова исходного `ScriptProxy.CreateLogic`.
На время `Init(false)` прокси доступен через штатный поиск до
инициализации. После проверки идентичности `IGameObject` и прокси
обычный поиск возвращает тот же экземпляр. Поддержан запуск
объектов с `ExecuteType.None`. Отказ инициализации освобождает
временную запись. Отсутствующий каталог возвращает 0 и оставляет
решение о запасном объекте штатному коду.

Проверенный объект создаётся вне мира. Начальная позиция равна
`(-20000, -20000, -20000)`, участок равен 0, уровень `Location` равен
`i32::MAX`, а комната равна `−1`. Глобальный менеджер подключается
отдельным вызовом обёртки. Скрытие сохраняет регистрацию в менеджере.
Размещение на участке, обновление каталожного объекта при замене
ресурса и запуск задач создаваемых скриптов требуют отдельных сервисов.

Источники — установленные `ScriptCore`, `SimIFace`, `Sims3GameplaySystems`,
`TS3W.exe` Steam 1.67.2, OBJD и OBJK из базовой игры и EP9.

## Нативные импорты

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

В локальной Steam-сборке 1.67.2.024037 хост записывает 64-битный
счётчик планировщика в `SimClock.sSimTickCnt`. OpenHood публикует
тик выбранной задачи до выдачи разрешения потоку. Если задач до
границы нет, публикуется достигнутый тик самого планировщика.
При отказе публикации состояние очереди и разрешения не меняются.
Контрольный запуск сверяет поле после каждого шага. Для приёмки
P01 нужны активная семья из сохранения, выполненные задачи и
изменение штатного `SimClock.CurrentTicks` на 112 500 тиков.

### Окно профилирования сохранённого мира

Локальная сверка `Sims3GameplaySystems.dll` из Steam 1.67.2.024037
показала, что `CurrentTicks` складывает тик симуляции, начальную
дату (`StartTicks`) и календарную поправку (`TicksAdvanced`).
`SimClock.ConvertToTicks(50f, TimeUnit.Hours)` даёт 112 500 тиков.
`Gameflow.SetGameSpeed` передаёт уровень скорости через
`GameUtils.SetGameTimeSpeedLevel`, а пауза использует нативный
интерфейс `GameUtils`. Скорость и пауза меняют ход часов до
наблюдения. У повторного отсчёта тех же тиков прирост равен нулю.

`SavedProfileClock` читает штатный `CurrentTicks` на границах
завершившихся шагов симуляции. Он принимает сигнал готовности сцены
и проверяет точную ссылку `Household.ActiveHousehold` при открытии и
на каждом шаге. Смена семьи, потеря готовности, изменение календарной
поправки, начальной даты или обратный ход закрывают окно. Тест проверяет
готовность, паузу, смену семьи, скачки и отсчёты вокруг 50 часов.
Подключать измеритель следует к обычному циклу активного сохранённого
мира. Диагностика загрузки может публиковать тик до готовности сцены и
сама по себе ещё не запускает это окно.

## Статус

В установленной сборке `FinalizerTask.StaticInitialize` создаёт задачу и вызывает публичный `Simulator.AddObject`. Вызов передаёт ID 0, затем управляемый адаптер читает `ITask.ObjectId` у зарегистрированного объекта. В проверке S05 мост назначил ID, запустил задачу и наблюдал два входа в `Sleep(30)` на одном потоке. Основной адаптер `ScriptCore.Simulator` игнорирует признак из `SleepImpl` и этим путём не доставляет отмену. Отдельный `UTFConnectorSimulator` выбрасывает `ResetException` при результате `true` у своего импорта сна. [Проверка S05](../script-host.md#планировщик-задач-и-проверка-s05)

Нативный адаптер Steam 1.67.2 ограничивает положительную задержку
значением `0xFFFFFC17`. Проход планировщика пропускает уменьшение этого
значения, поэтому такой сон ждёт явного пробуждения. Возобновление
сохранённого ожидания ставит того же воркера в очередь на текущий тик
плюс сохранённый остаток. Вызов с нулём уступает диспетчеру без записи
в очередь таймеров. В S07 такая задача становится готовой на следующем проходе планировщика. Начало прохода само по себе не меняет игровой тик. Точные приоритеты между проходами оригинала и правила отмены требуют отдельной проверки. Путь сохранения и восстановления контекста описан в [TaskControl](TaskControl.md).

## Чтение XML

`Simulator_LoadXmlAsDocument(instanceId: u64, groupId: u32, typeId: u32) -> XmlDocument` разрешает ключ `_XML` в VFS установленной игры. Если ключ отсутствует, возвращается `null`. При наличии ключа Mono читает исходные байты с учётом метки и объявления кодировки. Разбор выполняется без внешних сущностей. Управляемый документ передаётся результатом через одноразовый непрозрачный дескриптор.

На Steam 1.67.2.024037 подтверждены два запроса во время запуска: `0333406C:00000000:0126694D510D8EE2` в `Game/Bin/UI/UI.package` и `0333406C:00000000:11643901F5C1C1C2` в `Game/Bin/Gameplay/GameplayData.package`. Оригинальный UI зарегистрировал 158 фабрик контролов, а оригинальный `StartupState` получил список инициализаторов из второго ресурса.

`Simulator_LoadXmlAsString(instanceId: u64, groupId: u32, typeId: u32) -> LPStr` ищет тот же тип ресурса и передаёт текст в UTF-8 в буфере, который освобождает Windows Mono. Из проверенной трассы все 108 найденных ключей имеют тип `_XML` и содержат текст XML. Для `CountResources` проверенная ветка `XmlDbData.ReadData` отбрасывает результат. Других вызовов в установленных сборках нет.

`Simulator_CountResources(instanceId: u64, groupId: u32, typeId: u32) -> u32` в Steam 1.67.2 (VA `0x76D770`) просит менеджер ресурсов собрать список всех подключённых записей с этим ключом и возвращает длину списка. При отсутствии записей результат 0. OpenHood возвращает 1, если ключ есть в VFS установки, и 0 иначе; затенённые копии одного ключа не считаются, потому что единственный вызывающий код значение не использует. В P01 этот вызов делает PostLoad объекта № 447 `Dumpster` (`A0650050D2A55420`) с ключом типа `0x1A3201CD`.

Таблица регистрации внутренних вызовов в TS3W хранит пары «функция, имя»: адрес функции записан перед указателем на имя.

## Хэш значения перечисления (`MonoScriptHost_GetEnumSimpleHash`)

Метод получает тип перечисления и значение (знаковое значение передаётся расширенным до 64 бит). Он ищет константу перечисления, равную значению в ширине базового типа, и хэширует её имя. Если такой константы нет, хэшируется значение, записанное шестнадцатеричными цифрами в нижнем регистре без ведущих нулей (полные 64 бита).

Хэш — 32-битный FNV-1: смещение `0x811C9DC5`, множитель `0x01000193`, сначала умножение, затем исключающее «или» с байтом, приведённым к нижнему регистру. Так `SetParameter` передаёт в SACS имя возраста или вида сима.

Если несколько констант имеют одно значение, OpenHood берёт первую в порядке объявления; выбор оригинала в этом случае не проверен.

В OpenHood нужное отражение доступно только в управляемом коде, поэтому `oh-compat` заменяет вызов импорта в обёртке `ScriptCore.Simulator.GetEnumSimpleHash` вызовом `EnumSimpleHash.Hash`.
