# Проверка нативного профиля запуска

Для ручного подключения сборщика укажи `--script-boot-profile`. Клиент работает в изолированном дочернем процессе и слушает локальный IPv4. Запуск ждёт подключения до 10 секунд. После этапа загрузки дочерний процесс даёт сборщику до 10 секунд на штатное завершение записи. Общий лимит `--script-boot-seconds` включает оба ожидания.

Для [профиля 50 игровых часов](mono-profiling.md#профиль-сохранённой-игры-p01) параметр `--script-boot-tracy-tools` включает Tracy и автоматически запускает сборщик и экспорт. В этом режиме окно записи охватывает работу активной сцены после загрузки.

## Лёгкий профиль нативных вызовов

Для живого окна Tracy не нужен: переменная `OPENHOOD_NATIVE_PROFILE=<путь>` включает встроенный профиль сгенерированных импортов. Сборка обычная, без функции `tracy`, но привязки должны быть сгенерированы текущим `codegen.rs`: каждая заглушка открывает замер на время своего тела. Без переменной заглушка выполняет одну атомарную загрузку (около 1 нс на вызов), с переменной — около 70 нс на вызов в сборке `opt-level=2`.

Для каждой точки входа профиль считает число вызовов, полное время, собственное время и максимум. Собственное время не включает вложенные сгенерированные вызовы того же потока. Управляемый код, в который нативное тело вызывает обратно, остаётся в собственном времени этого тела. Псевдонимы одной точки входа сводятся в одну строку. Время, когда рабочий поток задачи приостановлен в планировщике (`Simulator_SleepImpl`, ожидание кадра и другие точки, где задача отдаёт разрешение), из замера исключается: оно не входит ни в полное и собственное время открытых вызовов этого потока, ни в нативное время кадра. Поэтому такие функции стоят в рейтинге по своей собственной работе, а не по длине ожидания. Работа, которую задача выполняет с отданным разрешением через `tasks::external` (загрузка SACS, сборка модели сима, ресурсы TCC, отрисовка кадра в ожидании кадра и подобное), остаётся нативным временем: исключаются только ожидания разрешения до и после неё.

Живое окно после каждого шага симуляции (`before→after` в `OPENHOOD_LIVE_INTERVALS`) передаёт его длительность в библиотеку. Нативное время кадра — сумма внешних сгенерированных вызовов, завершившихся после предыдущего кадра, на всех потоках, без ожиданий в планировщике. Остаток шага — Mono, управляемые скрипты и ожидания планировщика. Если задачи работают на нескольких потоках одновременно, сумма может превысить длину шага.

Файлы:

- `<путь>` — сводка и рейтинг по собственному времени, столбцы `rank`, `self_ms`, `self_%`, `total_ms`, `calls`, `mean_us`, `max_us`, `class`, `function`. Доли считаются от суммы шагов симуляции. Файл перезаписывается каждые 600 кадров и при закрытии окна через временный `<путь>.tmp` и переименование, поэтому читатель никогда не видит его наполовину записанным, а после аварийного завершения в нём остаётся последний полный срез. Не держите этот файл открытым в программе, которая блокирует его на запись или удаление: переименование тогда не удастся, и в стандартный поток ошибок попадёт `native profile could not write`, а сводка не обновится до следующей попытки.
- `<путь>.frames.csv` — строка на кадр: `frame,simulation_us,native_us,other_us,native_calls`. Строки буферизуются и сбрасываются на диск вместе со сводкой, раз в 600 кадров и при закрытии окна. При аварийном завершении теряется до 599 последних строк.

Профиль измеряет прошедшее время: вытеснение потока и ожидание блокировок внутри тела попадают в замер. Трассы `OPENHOOD_NATIVE_TRACE`, `OPENHOOD_QUERY_TRACE` и `OPENHOOD_ROUTE_TRACE` для замера лучше выключить, иначе их запись войдёт во время вызовов. Режим `OPENHOOD_QUERY_CACHE=check` выполняет каждый запрос диапазона дважды; для замера скорости задайте `on`.

## Сборка и запуск

Windows x64, PowerShell. Сначала выполни [сборку oh-compat и генерацию нативных импортов](../script-host.md#нативные-импорты-и-проверка-s04). Нужны утилиты `tracy-capture.exe` и `tracy-csvexport.exe` из [Tracy 0.15.0](https://github.com/wolfpld/tracy/releases/tag/v0.15.0).

В том же окне PowerShell пересобери только DLL с профилированием:

```powershell
$env:OPENHOOD_NATIVE_STUBS = Join-Path $nativeOut 'native_stubs.rs'
rtk proxy cargo rustc --locked --target-dir $stubTarget -p oh-scriptcore --features tracy --lib --crate-type cdylib -- -A linker_messages
if ($LASTEXITCODE -ne 0) { throw 'Tracy bridge build failed' }
$env:OPENHOOD_NATIVE_LIBRARY = (Resolve-Path -LiteralPath (Join-Path $stubTarget 'debug/oh_scriptcore.dll')).Path
Remove-Item Env:OPENHOOD_NATIVE_STUBS
$exe = rtk proxy cargo build --locked -p openhood --bin openhood --message-format=json | ForEach-Object {
    $message = ConvertFrom-Json -InputObject $_
    if ($message.reason -eq 'compiler-artifact' -and $message.target.name -eq 'openhood') { $message.executable }
}
if ($LASTEXITCODE -ne 0 -or !$exe) { throw 'OpenHood build failed' }
```

Укажи каталог утилит Tracy. Освободи порт 8086 для своего прогона или подставь фактический порт клиента в команду сборщика. Путь `$run` должен быть новым.

```powershell
$tracy = 'D:/Tools/tracy-0.15.0'
$run = Join-Path (Get-Location) ('profile-' + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $run | Out-Null
$bootDir = Join-Path $run 'boot'
$boot = Start-Process -FilePath $exe -PassThru -WindowStyle Hidden -ArgumentList @(
    '--script-boot-trace', '--script-boot-profile', '--script-boot-seconds', '35',
    '--script-boot-world', '"Sunset Valley.world"', '--script-boot-output', ('"' + $bootDir + '"')
)
rtk proxy (Join-Path $tracy 'tracy-capture.exe') -a 127.0.0.1 -p 8086 -s 6 -o (Join-Path $run 'boot.tracy')
if ($LASTEXITCODE -ne 0) { throw 'Tracy capture failed' }
if (!$boot.WaitForExit(35000)) { throw 'OpenHood boot timed out' }
$report = Join-Path $bootDir 'report.md'
if (!(Select-String -LiteralPath $report -SimpleMatch -Quiet 'Child completed.')) { throw "Check $report" }
$export = Join-Path $tracy 'tracy-csvexport.exe'
$csv = Join-Path $run 'cpu.csv'
rtk proxy $export --sep '|' (Join-Path $run 'boot.tracy') | Set-Content -LiteralPath $csv -Encoding UTF8
if ($LASTEXITCODE -ne 0) { throw 'Tracy CSV export failed' }
```

## Содержание трассы

- `oh-scriptcore::` содержит вызовы сгенерированных импортов и точки входа моста.
- `oh-scripthost::worker_permit_wait` измеряет [непрерывное ожидание разрешения](#ожидание-разрешения-рабочим-потоком) рабочим потоком.
- `oh-scripthost::driver_idle_wait` измеряет ожидание возврата разрешения драйвером.
- Признаки полного захвата запуска с выбранным миром: отчёт загрузки содержит `Indexed installed world`, а CSV содержит `oh-scriptcore::oh_world_load_status` и обе зоны ожиданий.

Локальная проверка на Steam 1.67.2.024037 и Mono 6.12.0.206 открыла `Sunset Valley.world` (6 766 записей ресурсов, 92 описания участков). Tracy записал 3 002 события в зонах, в том числе 155 ожиданий рабочих потоков и 16 ожиданий драйвера. Проверка с DLL без Tracy прошла в обычном режиме. Запрос профилирования с этой DLL показал команду пересборки в `report.md`.

С флагом `--script-boot-profile` дочерний процесс пропускает сбор аргументов и запись `native.jsonl`. Для диагностики аргументов запусти отдельный прогон с одним `--script-boot-trace`. Зоны ожиданий с разных потоков могут совпадать во времени.

На Windows рядом с отчётом о запуске появляется `process-memory.json`. Снимки ограничивают вызов `BootTrace.Run`, внутрь которого входят подключение и завершение записи Tracy. [Поля снимка](mono-profiling.md#как-читать-отчёт)

Для базового прогона P01 нужны [профиль Mono](mono-profiling.md), кадры рендера и 50 игровых часов с активной семьёй из сохранения.

## Сводка профилей

В том же окне PowerShell укажи в `$monoOut` каталог [выгрузки Mono](mono-profiling.md#запуск). Для CSV оставь обычный агрегированный экспорт CPU с разделителем `|` и включительным временем.

```powershell
$monoOut = 'D:/Profiles/mono-boot'
$summary = Join-Path $run 'profile-summary.md'
rtk proxy cargo run --locked -p oh-tools --bin s3inspect -- profile-summary --mono (Join-Path $monoOut 'mono-profile.json') --tracy $csv --memory (Join-Path $monoOut 'process-memory.json') | Set-Content -LiteralPath $summary -Encoding UTF8
if ($LASTEXITCODE -ne 0) { throw 'Profile summary failed' }
```

Сводка показывает до 30 методов Mono по собственному времени и до 30 нативных зон по включительному времени. Собственное время Mono исключает записанные вложенные управляемые вызовы и может включать P/Invoke и ожидания. Ожидания планировщика идут отдельно, рядом с паузами GC, снимками памяти и счётчиками качества записи. Для расчёта долей общего времени нужна общая временная шкала с учётом пересечений интервалов. Отчёт из этих команд относится к запуску до индексации мира.

## Управляемые кадры, нативное время и ожидания на одной шкале

Зона `oh-scriptcore::profile_workload` ограничивает выполнение
`RunStartup` на потоке запуска. Она начинается после подключения сборщика
и заканчивается до ожидания отключения. Для анализа пересечений экспортируй
каждую зону с её полной длительностью. Флаг `--self` меняет длительность
родительской зоны и для этого расчёта не подходит.
[Формат событий Tracy 0.15.0](https://github.com/wolfpld/tracy/blob/v0.15.0/csvexport/src/csvexport.cpp#L544-L623)

Чтобы записать управляемые интервалы в тот же захват, добавь к команде
запуска с `--script-boot-profile` флаг `--script-boot-mono-profile`
и используй заново собранную DLL моста. Укажи каталог этого же запуска
в `$monoOut`. Профилировщик отмечает на исходном потоке начало и конец
внешнего инструментированного кадра. Вложенные методы внутри этого
кадра по-прежнему попадают в рейтинги Mono.

```powershell
$timeline = Join-Path $run 'cpu-timeline.csv'
rtk proxy $export --unwrap --sep '|' (Join-Path $run 'boot.tracy') | Set-Content -LiteralPath $timeline -Encoding UTF8
if ($LASTEXITCODE -ne 0) { throw 'Tracy timeline export failed' }
rtk proxy cargo run --locked -p oh-tools --bin s3inspect -- profile-summary --mono (Join-Path $monoOut 'mono-profile.json') --tracy $csv --tracy-timeline $timeline
if ($LASTEXITCODE -ne 0) { throw 'Profile summary failed' }
```

В пределах окна для каждого потока интервалы ожидания учитываются
однократно. Нативное время исключает пересечения с ожиданиями того же
потока. Проценты потока запуска рассчитаны от длины полного окна.
В CSV попадают только завершённые зоны. Если рабочий поток ещё ждёт к
моменту отключения сборщика, это ожидание не попадёт в отчёт. Показанные
длительности рабочих потоков дают нижнюю оценку. Ожидание драйвера
может идти одновременно с работой другого потока.
Из интервала между парными управляемыми метками вычитаются нативные
зоны и ожидания того же потока. Непарные границы и вызовы с нарушенным
порядком учитываются отдельно. Остаток управляемого интервала может
включать JIT, GC, сторонние вызовы и вытеснение потока ОС, поэтому это
прошедшее время в пределах инструментированного кадра. В запуске только
с Tracy управляемых меток нет.

## Ожидание разрешения рабочим потоком

Одна зона `worker_permit_wait` охватывает время от первого засыпания на
условной переменной до получения разрешения или отмены задачи. Уведомления
для других работников будят поток, но после повторной проверки он может
снова заснуть в той же зоне. Если разрешение уже выдано, зоны нет.
При подключении Tracy к уже ожидающему потоку запись начнётся с его
первого повторного засыпания после подключения. Счётчик показывает число
завершённых ожиданий. Время включает повторные проверки условия под мьютексом.

### Оценка объёма для P01

Для пересчёта двух коротких записей Tracy 0.15.0 использован полный
экспорт `--unwrap`. В каждом потоке строки упорядочены по началу зоны,
при равенстве сначала идут более длинные интервалы. Каждая непрерывная
последовательность строк `worker_permit_wait` даёт одну группу. Из числа
строк вычитаем прежние ожидания и прибавляем группы.

| Запись | Строк в CSV | Прежних ожиданий | Групп | Оценка строк после объединения |
| --- | ---: | ---: | ---: | ---: |
| prf22 | 2 655 458 | 2 492 517 | 9 250 | 172 191 |
| prf41 | 1 279 001 | 1 213 830 | 3 467 | 68 638 |

В каждой записи 220 групп заканчивались без следующего события потока.
Некоторые из них могут остаться открытыми в конце захвата. Два разных
ожидания без промежуточной зоны могут попасть в одну группу. Для анализа
времени нужна новая запись, исходный CSV не редактируется.

При нагрузке в 23 961 740 зон за час линейная оценка на 50 часов даёт
1 198 087 000 зон. При долях из таблицы получается 64–78 млн зон.
С учётом средней длины строк вне прежних ожиданий это порядка 6–7 ГиБ
для временной шкалы. Фактическая нагрузка зависит от активности задач.
Лимит 120 секунд в хосте относится к завершению записи `profile.tracy`
после выхода клиента. Оба экспорта выполняются затем отдельно.

Для проверки без игры укажи каталог инструментов в `$tracy`.
Тест запускает сборщик на две секунды. Два ожидающих потока должны дать
по одной зоне при 16 выдачах разрешения третьему потоку.

```powershell
$previousTools = $env:OPENHOOD_TEST_TRACY_TOOLS
$previousPort = $env:TRACY_PORT
try {
    $env:OPENHOOD_TEST_TRACY_TOOLS = $tracy
    $listener = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 0)
    $listener.Start()
    try { $env:TRACY_PORT = $listener.LocalEndpoint.Port.ToString() }
    finally { $listener.Stop() }
    rtk proxy cargo test --locked -p oh-scripthost --features tracy --lib -- --ignored --exact task_runtime::tests::continuous_permit_wait_has_one_zone
    if ($LASTEXITCODE -ne 0) { throw 'Permit wait trace test failed' }
} finally {
    $env:OPENHOOD_TEST_TRACY_TOOLS = $previousTools
    $env:TRACY_PORT = $previousPort
}
```

## Время отправки кадра

Зона `oh-render::scene_frame` охватывает CPU-работу `SceneRenderer::draw` до отправки команд в очередь wgpu. Проходы на GPU измеряются отдельными запросами меток времени wgpu. [Замеры проходов](../lot-spec.md#направленный-свет-и-тени)

Исполняемый файл открывает локальный клиент Tracy по запросу `--render-profile` в сборке с `--features render-tracy`. Рендер и управляемый запуск используют отдельные захваты. Флаг рендера исключает режим `--script-boot-trace`. Дождись завершения записи сборщиком перед закрытием приложения.

Для внеэкранной проверки на установленном объекте сначала собери тест. В окне с трассировкой запусти сборщик Tracy 0.15.0 на порту 8120.

```powershell
rtk proxy cargo test --locked -p oh-tools --features render-tracy --test installed_viewer --no-run
$tracy = 'D:/Tools/tracy-0.15.0'
rtk proxy (Join-Path $tracy 'tracy-capture.exe') -a 127.0.0.1 -p 8120 -s 6 -o 'D:/Profiles/scene-frame.tracy'
```

Во втором окне PowerShell запусти только тест профиля сцены. Он отправляет кадры во внеэкранную текстуру. Сборщик завершится после записи зон.

```powershell
$env:OPENHOOD_GAME_DIR = 'D:/OpenHood/The Sims 3'
$env:TRACY_PORT = '8120'
rtk proxy cargo test --locked -p oh-tools --features render-tracy --test installed_viewer -- --ignored --exact profiles_installed_scene_submission --nocapture
```

Агрегат `total_ns` показывает сумму длительностей зоны. Поля `counts`, `mean_ns` и `max_ns` дают число вызовов, среднее и максимальное время CPU на кадр.

```powershell
$tracy = 'D:/Tools/tracy-0.15.0'
rtk proxy (Join-Path $tracy 'tracy-csvexport.exe') --filter 'oh-render::scene_frame' 'D:/Profiles/scene-frame.tracy'
```

В локальной проверке на RTX 5080 с Vulkan Tracy записал 20 вызовов для текстуры 128 × 128 и сетки из 1 848 треугольников. Среднее время CPU составило 0,380 мс, максимум — 1,151 мс. Это параметры контрольного прогона до отправки команд.
