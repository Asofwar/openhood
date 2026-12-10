# Прослойка для Mono

Сборка `oh-compat.dll` предоставляет открытый тип с шестью членами, которых нет в современной библиотеке `System`. Сигнатуры взяты из локального аудита метаданных. Очередь написана независимо. Она сортирует значения по возрастанию ключа и сохраняет порядок вставки при равных ключах. Поведение очереди оригинала пока не проверено.

`OpenHood.Compat.AssemblyRewriter.Rewrite(byte[])` перенаправляет ссылку `[System]Sims3.Collections.PriorityQueue` на `oh-compat`. Остальные ссылки на `System` сохраняются. Метод работает с потоками в памяти и возвращает исходные байты, если целевой ссылки нет. Загружайте `Mono.Cecil.dll` и `oh-compat.dll` до обработки зависимых сборок. `RegisterDependency(byte[])` передаёт Cecil метаданные зависимостей из памяти. После обработки `ClearDependencies()` освобождает временные метаданные. `VerifyDependencies(byte[])` принимает простое имя в UTF-8 и проверяет разрешение ссылок уже загруженной сборки. `VerifyRewrite(byte[])` проверяет, в какие типы и члены разрешились перенаправленные токены.

Для S04 `PInvokeManifest` читает объявления импортов из загруженных сборок. `PInvokeRedirect` разводит конфликты имён по токенам MethodDef и подключает явный маршалер для ссылок, которые Mono без него не передаёт в нативную функцию. [Генерация и проверка](../../docs/script-host.md#нативные-импорты-и-проверка-s04)

## Сборка и синтетическая проверка в Windows

В PowerShell из корня репозитория укажите локальную папку Mono через `OPENHOOD_MONO_DIR` и путь к `Mono.Cecil.dll` через `OPENHOOD_CECIL_DLL`. Для Cecil подходит библиотека из поставки Mono или сборка `lib/net40` из пакета 0.11.1. [Пакет Mono.Cecil](https://www.nuget.org/packages/Mono.Cecil/0.11.1) · [Лицензия MIT](https://github.com/jbevain/cecil/blob/0.11.1/LICENSE.txt)

```powershell
$monoRoot = $env:OPENHOOD_MONO_DIR
$cecil = $env:OPENHOOD_CECIL_DLL
$mono = Join-Path $monoRoot 'bin\mono.exe'
$mcs = Join-Path $monoRoot 'lib\mono\4.5\mcs.exe'
$shimOut = Join-Path $env:TEMP ('openhood-oh-compat-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $shimOut | Out-Null
$shim = Join-Path $shimOut 'oh-compat.dll'
$test = Join-Path $shimOut 'oh-compat-tests.exe'
$sources = @(
    'AssemblyRewriter.cs', 'MemoryAssemblyResolver.cs', 'PriorityQueue.cs',
    'PInvokeManifest.cs', 'PInvokeRedirect.cs', 'OpaqueReferenceMarshaler.cs', 'NativeProbe.cs',
    'ManagedTaskBridge.cs', 'TaskProbe.cs', 'BootTrace.cs', 'ResourceBridge.cs',
    'SavedTaskResume.cs', 'SavedTaskRewrite.cs', 'SavedProfileClock.cs', 'SavedProfileSpeed.cs',
    'SavedProfileFrameDriver.cs',
    'RouteLockBridge.cs',
    'VideoSettingsMarshaler.cs', 'SlotNamesMarshaler.cs', 'WorldReadyBarrier.cs'
) | ForEach-Object { (Resolve-Path -LiteralPath (Join-Path 'compat\oh-compat' $_)).Path }

rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror -target:library "-r:$cecil" "-out:$shim" @sources
if ($LASTEXITCODE -ne 0) { throw 'oh-compat build failed' }

Copy-Item -LiteralPath $cecil -Destination (Join-Path $shimOut 'Mono.Cecil.dll')
foreach ($fixture in @('Tests.cs', 'PInvokeManifest.Tests.cs', 'PInvokeRedirect.Tests.cs', 'BootTrace.Tests.cs', 'SavedProfileClock.Tests.cs')) {
    $testSource = (Resolve-Path -LiteralPath (Join-Path 'compat\oh-compat' $fixture)).Path
    rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror "-r:$cecil" "-r:$shim" "-out:$test" $testSource
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test compilation failed for $fixture" }
    rtk proxy $mono $test
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test failed for $fixture" }
}
```

Результаты сборки лежат в `$shimOut`. В репозиторий входят только исходники и синтетические тесты.

## Время сохранённой сцены

Для кадра активной семьи мост читает `SimClock.CurrentTicks` после прохода планировщика. Этот getter включает стартовое время мира, счётчик симулятора и поправку календаря. В TS3W 1.67.2 обработчик `0xC6371D`–`0xC63763` берёт целый остаток от деления на 54 000 и умножает его на 1,6 для получения секунд игровых суток.

Раннее ожидание кадра при загрузке использует вызов без календарного времени до появления `SimClockUtils.sSingleton`. Для кадра активного мира требуется инициализированный календарь. В оригинальной сборке `SimClockUtils.Read` читает сохранённые тики и вычитает текущее значение `Simulator.TicksElapsed()`. Обработчик завершения загрузки может создать календарь со стартовым временем игры, если сохранённый объект отсутствует. Поэтому показания часов характеризуют состояние работающей симуляции. Проверка восстановления времени из конкретного слота требует сверки с записанным в нём значением.
