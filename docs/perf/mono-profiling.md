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
```

## Как читать отчёт

- Время измеряется между событиями входа и выхода. Из собственного времени вычитаются только вложенные вызовы, которые тоже инструментировались. Ожидания, нативная работа и вызовы вне выбранных сборок входят в этот замер. Суммарное время методов и классов может учитывать одни и те же интервалы.
- Аллокации учитываются по размеру объекта Mono до выравнивания аллокатором. Они относятся к активному профилируемому вызову на том же потоке либо к `unattributed_allocations`.
- Пауза GC измеряется от окончания остановки потоков до начала их возобновления. Отчёт группирует паузы по поколению.
- Отдельный поток сводит события из ограниченной очереди. Секция `capture` показывает потерянные события и незавершённые вызовы. Времена по незавершённым вызовам исключаются из сводки.

В локальном прогоне с `Sunset Valley.world` отчёт содержал 3 669 методов, 3,8 млн завершённых вызовов, 1,8 млн аллокаций и 36 полностью остановленных интервалов GC. Очередь обработала 9,4 млн событий без потерь. На границе загрузки оставались незавершённые вызовы, их время исключено из сводки.

Базовый замер P01 требует отдельного прогона на сохранении с активной семьёй, отключённого журнала аргументов и проверки полноты записи за 50 игровых часов.
