# Проверка профиля Mono при запуске

Профилировщик подключается до инициализации Mono, когда указан флаг `--script-boot-mono-profile`. Запись начинается после подготовки сборок, перед выполнением управляемого запуска. Профиль содержит вызовы методов прикладных образов из установки, аллокации Mono и фазы остановки потоков при сборке мусора. API проверен на Mono 6.12.0.206 x64. [Интерфейс профилировщика Mono](https://github.com/mono/mono/blob/mono-6.12.0.206/mono/metadata/profiler.h)

## Запуск

Windows x64, PowerShell. В том же окне, где собраны [oh-compat и DLL нативного моста](../script-host.md#нативные-импорты-и-проверка-s04), запусти:

```powershell
$out = Join-Path (Get-Location) ('mono-boot-' + [Guid]::NewGuid().ToString('N'))
rtk proxy cargo run --locked -p openhood --bin openhood -- --script-boot-trace --script-boot-mono-profile --script-boot-world 'Sunset Valley.world' --script-boot-output $out
if ($LASTEXITCODE -ne 0) { throw 'OpenHood boot failed' }
$report = Join-Path $out 'report.md'
if (!(Select-String -LiteralPath $report -SimpleMatch -Quiet 'Child completed.')) { throw "Check $report" }
$profile = Get-Content -Raw -LiteralPath (Join-Path $out 'mono-profile.json') | ConvertFrom-Json
$profile.capture
$profile.methods | Select-Object -First 30 assembly, signature, completed_calls, inclusive_elapsed_ns, exclusive_elapsed_ns
$profile.allocations
$profile.gc_by_generation
$memory = Get-Content -Raw -LiteralPath (Join-Path $out 'process-memory.json') | ConvertFrom-Json
[long]$memory.after_managed_return.private_commit_bytes - [long]$memory.before_managed_entry.private_commit_bytes
```

## Как читать отчёт

- Время измеряется между событиями входа и выхода. Из собственного времени вычитаются только вложенные вызовы, которые тоже инструментировались. Ожидания, нативная работа и вызовы вне выбранных сборок входят в этот замер. Суммарное время методов и классов может учитывать одни и те же интервалы.
- Аллокации учитываются по размеру объекта Mono до выравнивания аллокатором. Они относятся к активному профилируемому вызову на том же потоке либо к `unattributed_allocations`.
- Пауза GC измеряется от окончания остановки потоков до начала их возобновления. Отчёт группирует закрытые интервалы по поколению, которое SGen указывает при возобновлении потоков. [Границы сбора в Mono 6.12](https://github.com/mono/mono/blob/mono-6.12.0.206/mono/sgen/sgen-gc.c#L2349-L2425)
- Отдельный поток сводит события из ограниченной очереди. Секция `capture` показывает потерянные события и незавершённые вызовы. Времена по незавершённым вызовам исключаются из сводки. Очередь вмещает 4 194 304 события, около 170 МБ. Размер задаёт `OPENHOOD_PROFILE_EVENT_CAPACITY` от 1 до 67 108 864. В прогоне P01 очередь на 1 048 576 событий потеряла около 1,16 млн событий при загрузке сохранения.
- `process-memory.json` содержит два снимка дочернего процесса на Windows вокруг вызова `BootTrace.Run`. Снимки снимаются после подготовки сборок и до записи отчётов. `private_commit_bytes` показывает текущую частную закоммиченную память, `working_set_bytes` — текущую резидентную память, `peak_working_set_bytes` — пик за жизнь процесса к моменту снимка. Разность текущих значений может быть отрицательной. [Определения счётчиков Windows](https://learn.microsoft.com/en-us/windows/win32/api/psapi/ns-psapi-process_memory_counters_ex)

В локальном прогоне с `Sunset Valley.world` отчёт содержал 3 669 методов, 3,8 млн завершённых вызовов и 1,8 млн аллокаций. Очередь обработала 9,4 млн событий без потерь. На границе загрузки оставались незавершённые вызовы, их время исключено из сводки.

С флагом `--script-boot-mono-profile` дочерний процесс пропускает сбор аргументов и запись `native.jsonl`. Базовый замер P01 требует прогона на сохранении с активной семьёй и проверки полноты записи за 50 игровых часов.

## Профиль сохранённой игры P01

После настройки локальной Mono, нативного моста и установки игры, как для
контрольного запуска выше, передай абсолютный путь к выбранному
каталогу `.sims3`. Используй один и тот же слот и зерно для каждого прогона.
Команда PowerShell создаёт новый каталог отчёта.

```powershell
$slot = 'D:\OpenHood\P01-Saves\Family.sims3' # Абсолютный путь к эталонному слоту
$out = Join-Path $PWD ('p01-profile-' + [guid]::NewGuid().ToString('N'))
rtk proxy cargo run --locked -p openhood --bin openhood -- --script-boot-trace --script-boot-save $slot --script-boot-saved-profile --script-boot-seed 1 --script-boot-output $out
```

По умолчанию на загрузку и замер вместе отводится час реального времени.
Лимит можно изменить через `--script-boot-seconds`.
Параметр [`--script-boot-live`](../scriptcore/LiveSession.md) открывает окно участка.
Без него тот же драйвер рисует кадры во внеэкранную текстуру.
Замер начинается после успешной загрузки и регистрации
цикла живой сцены. До регистрации движок должен дождаться завершения
`SceneReadyTask` и проверить, что штатный `Household.ActiveHousehold`
ссылается на семью выбранного сохранения. Ускорение запрашивается у этого
же цикла, а его завершённые кадры дают отсчёты `SimClock.CurrentTicks`.
После достижения 50 часов хост сохраняет `saved-profile.json` с длительностью,
показателями памяти, числом завершённых кадров `frames` и числом запусков задач
`task_dispatches`, а также `mono-profile.json` с результатом Mono.
В `live-stages.log` видны этапы загрузки и продвижение игрового времени.

Для совместного замера Mono и Tracy используй
[DLL с функцией tracy](native-profiling.md#сборка-и-запуск)
и каталог с `tracy-capture.exe` и `tracy-csvexport.exe` из
[Tracy 0.15.0](https://github.com/wolfpld/tracy/releases/tag/v0.15.0).
Обе выгрузки и профиль Mono должны относиться к одному запуску.

```powershell
$tracy = 'D:/Tools/tracy-0.15.0'
$slot = 'D:/OpenHood/P01-Saves/Family.sims3'
$out = Join-Path $PWD ('p01-profile-' + [guid]::NewGuid().ToString('N'))
rtk proxy cargo run --locked -p openhood --bin openhood -- --script-boot-trace --script-boot-save $slot --script-boot-saved-profile --script-boot-seed 1 --script-boot-tracy-tools $tracy --script-boot-output $out
if ($LASTEXITCODE -ne 0) { throw "Проверь $out/report.md и $out/tracy.log" }
$csv = Join-Path $out 'cpu.csv'
$timeline = Join-Path $out 'cpu-timeline.csv'
rtk proxy cargo run --locked -p oh-tools --bin s3inspect -- profile-summary --mono (Join-Path $out 'mono-profile.json') --tracy $csv --tracy-timeline $timeline --saved-window (Join-Path $out 'saved-profile.json') | Set-Content -LiteralPath (Join-Path $out 'profile-summary.md') -Encoding UTF8
if ($LASTEXITCODE -ne 0) { throw 'Не удалось построить сводку' }
```

Хост выбирает локальный порт и запускает сборщик, когда клиент Tracy готов
после активации сохранения. Только подключение сборщика разрешает начало замера.
Параметр [`-s` сборщика](https://github.com/wolfpld/tracy/blob/v0.15.0/capture/src/capture.cpp)
не задаётся. Сборщик сохраняет `profile.tracy` при выходе дочернего процесса.
Хост запускает экспорт и проверяет в агрегате одну завершённую зону
`oh-scriptcore::profile_workload` и как минимум одну отправку
`oh-scriptcore::saved_lot_submission` на каждый завершённый кадр.
Зона отправки охватывает работу CPU до ожидания GPU на потоке рендера.
Она использует тот же клиент и часы Tracy, что и нативные вызовы и границы
управляемых кадров. Если сборщик или экспорт завершился с ошибкой, запуск
возвращает ненулевой код.

Сводка проверяет, что отсчитан весь заданный интервал, и показывает
изменение памяти между началом и концом живого замера. Доли первых
5 и 10 методов считаются от наблюдаемого собственного времени Mono,
суммированного по потокам. При потерях событий сводка предупреждает,
что рейтинг может измениться.

Если во время замера процесс симуляции завершился с ошибкой или истекло
время ожидания, хост даёт запущенному сборщику до 120 секунд на сохранение
`profile.tracy`. При успешном экспорте сводка зон за неполный интервал
попадает в `partial-cpu.csv`. Этот файл помогает найти дорогие операции
до сбоя. Он не подходит для сравнения полных прогонов. В `report.md`
остаются причина остановки и результат экспорта, код выхода ненулевой.
До запуска сборщика файлы Tracy не создаются.

При ошибке активации команда сохраняет диагностику в `report.md` и завершает
работу без профиля. Для полного замера требуются весь интервал игровых часов,
завершённые кадры и хотя бы одно исполнение задачи в живой сцене.

[Проверка пользовательских сохранений и границы текущего прогона](baseline.md#доступность-сохранения).
