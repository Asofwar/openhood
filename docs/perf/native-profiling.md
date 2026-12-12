# Проверка нативного профиля запуска

Для ручного подключения сборщика укажи `--script-boot-profile`. Клиент работает в изолированном дочернем процессе и слушает локальный IPv4. Запуск ждёт подключения до 10 секунд. После этапа загрузки дочерний процесс даёт сборщику до 10 секунд на штатное завершение записи. Общий лимит `--script-boot-seconds` включает оба ожидания.

Для [профиля 50 игровых часов](mono-profiling.md#профиль-сохранённой-игры-p01) параметр `--script-boot-tracy-tools` включает Tracy и автоматически запускает сборщик и экспорт. В этом режиме окно записи охватывает работу активной сцены после загрузки.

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
- `oh-scripthost::worker_permit_wait` измеряет ожидание разрешения рабочим потоком.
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
