# Прослойка для Mono

Сборка `oh-compat.dll` предоставляет открытый тип с шестью членами, которых нет в современной библиотеке `System`. Сигнатуры взяты из локального аудита метаданных. Очередь написана независимо. Она сортирует значения по возрастанию ключа и сохраняет порядок вставки при равных ключах. Поведение очереди оригинала пока не проверено.

`OpenHood.Compat.AssemblyRewriter.Rewrite(byte[])` перенаправляет ссылку `[System]Sims3.Collections.PriorityQueue` на `oh-compat`. Остальные ссылки на `System` сохраняются. Метод работает с потоками в памяти и возвращает исходные байты, если целевой ссылки нет. Загружайте `Mono.Cecil.dll` и `oh-compat.dll` до обработки зависимых сборок. `RegisterDependency(byte[])` передаёт Cecil метаданные зависимостей из памяти. После обработки `ClearDependencies()` освобождает временные метаданные. `VerifyDependencies(byte[])` принимает простое имя в UTF-8 и проверяет разрешение ссылок уже загруженной сборки. `VerifyRewrite(byte[])` проверяет, в какие типы и члены разрешились перенаправленные токены.

`EnumSimpleHash` получает через отражение имя константы для `ScriptCore.Simulator.GetEnumSimpleName` и считает по нему хэш для `GetEnumSimpleHash`. [Правило поиска](../../docs/scriptcore/Simulator.md#имя-и-хэш-значения-перечисления)

В `SimIFace` переписывание защищает `FinalizerQueue`: финализаторы Mono идут в своём потоке и пополняют очередь, пока задача её обходит. [Правило](../../docs/scriptcore/Simulator.md#очередь-финализаторов)

`FinalizerGate` собирает финализаторы сборок игры и исполняет их в потоке симуляции после прохода задач. Вызов вставляет `AssemblyRewriter`. [Правило](../../docs/scriptcore/Simulator.md#очередь-финализаторов). Тест: `FinalizerGate.Tests.cs`.

`MintLayout` по телу CIL вычисляет позиции слов, которые транслятор Steam 1.67.2 присваивает инструкциям, и позицию возврата из каждого вызова. По ним сохранённый `mIPOffset` сопоставляется с вызовом CIL. [Правила](../../docs/scriptcore/TaskFrame.md#модель-позиций-слов-mint)

`SavedTaskStack` продолжает сохранённый стек задачи в копиях методов кадров, собранных при загрузке через `DynamicMethod`. `SavedTaskLayout` хранит исходные образы, включая фреймворк оригинала, для поиска позиций. `SavedTaskResume` переводит контекст ScriptCore в такой стек и передаёт воркер планировщику. [Правила](../../docs/scriptcore/TaskFrame.md#продолжение-сохранённого-стека)

Для S04 `PInvokeManifest` читает объявления импортов из загруженных сборок. `PInvokeRedirect` разводит конфликты имён по токенам MethodDef и подключает явный маршалер для ссылок, которые Mono без него не передаёт в нативную функцию. [Генерация и проверка](../../docs/script-host.md#нативные-импорты-и-проверка-s04)

Для P03 `MethodReplacement` переписывает в памяти выбранные методы игры: исходное тело уходит в закрытый метод `Имя$oh_original`, а сам метод по режиму из `ReplacementGate` вызывает оригинал, замену из `oh-compat` или обе с проверкой. `ReplacementReplay` и `ReplacementBench` повторяют записанные вызовы для дифференциальной проверки и замера. [Подмена горячих методов](../../docs/perf/replacements/README.md)

Для `RouteManager_IsOkToIdleAtCurrentLocation` адаптер `PInvokeRedirect`
назначает второму аргументу `SlotNamesMarshaler` в режиме `object-ids`.
У входного массива `UInt64[]` первые четыре байта задают количество GUID.
Затем подряд идут восьмибайтовые GUID без выравнивания. Порядок, повторы
и старший бит сохраняются. Пустой массив передаётся с нулевым счётчиком,
`null` даёт нулевой указатель. Rust читает массив по запросу обработчика
до возврата в Mono. После вызова адаптер освобождает выделенный буфер.

`SavedObjectRows` раздаёт объектам сохранения их записи в графе скриптов. Объект без скрипта или с ошибкой скрипта сохранение не срывает. [Правила](../../docs/scriptcore/LoadSaveManager.md#запись-слота-и-мира)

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
    'PInvokeManifest.cs', 'PInvokeRedirect.cs', 'OpaqueReferenceMarshaler.cs', 'SerializerBridge.cs', 'WorldEventBridge.cs', 'NativeProbe.cs',
    'ManagedTaskBridge.cs', 'TaskProbe.cs', 'BootTrace.cs', 'ResourceBridge.cs', 'UiEventBridge.cs',
    'CameraFollowBridge.cs', 'PhotoBridge.cs', 'SacsEventBridge.cs', 'AnimationPlaybackBridge.cs', 'CasModelBridge.cs',
    'SavedTaskResume.cs', 'SavedTaskRewrite.cs', 'TaskControlBridge.cs', 'OriginalScriptImports.cs', 'TaskFrameCapture.cs', 'SavedProfileClock.cs', 'SavedProfileSpeed.cs',
    'SavedProfileFrameDriver.cs', 'LiveWeather.cs', 'LiveDeath.cs', 'LiveSave.cs', 'LiveRefusals.cs', 'LiveSims.cs', 'LiveCamera.cs',
    'LiveEvents.cs', 'LiveEventGame.cs', 'LiveEventSteps.cs', 'LiveEventTable.cs', 'LiveEventWorld.cs', 'LiveEventHousehold.cs',
    'RouteLockBridge.cs', 'RouteQueryBridge.cs', 'FootprintBridge.cs', 'PuddleBridge.cs', 'PondBridge.cs', 'RoadPlacesBridge.cs', 'AudioCallbackBridge.cs', 'AudioModifierBridge.cs', 'SoundArrayBridge.cs',
    'VideoSettingsMarshaler.cs', 'SlotNamesMarshaler.cs', 'StreamBufferMarshaler.cs', 'FloatArrayMarshaler.cs', 'RouteRoomMarshaler.cs', 'PlacementValidator.cs', 'WorldReadyBarrier.cs',
    'TaskPassBudget.cs', 'ScriptFailures.cs', 'ScriptRestarts.cs', 'LiveState.cs', 'HostCulture.cs', 'EnumSimpleHash.cs', 'FinalizerGate.cs', 'MintLayout.cs',
    'SavedTaskStack.cs', 'SavedTaskLayout.cs', 'SavedObjectRows.cs', 'MethodReplacement.cs', 'ReplacementGate.cs',
    'ReplacementValues.cs', 'ReplacementCatalog.cs', 'ReplacementBench.cs', 'ParserReplacements.cs',
    'ScoringFunctionsReplacement.cs', 'ReplacementCache.cs', 'MarkedMethods.cs', 'ScriptServices.cs', 'RewriteState.cs'
) | ForEach-Object { (Resolve-Path -LiteralPath (Join-Path 'compat\oh-compat' $_)).Path }

rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror -target:library "-r:$cecil" "-out:$shim" @sources
if ($LASTEXITCODE -ne 0) { throw 'oh-compat build failed' }

$encoder = Join-Path $shimOut 'oh-vp6.exe'
$encoderSource = (Resolve-Path -LiteralPath 'compat\oh-vp6\VideoEncoder.cs').Path
rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror -platform:x86 -target:exe "-out:$encoder" $encoderSource
if ($LASTEXITCODE -ne 0) { throw 'oh-vp6 build failed' }

Copy-Item -LiteralPath $cecil -Destination (Join-Path $shimOut 'Mono.Cecil.dll')
foreach ($fixture in @('Tests.cs', 'PInvokeManifest.Tests.cs', 'PInvokeRedirect.Tests.cs', 'PhotoBridge.Tests.cs', 'SacsEventBridge.Tests.cs', 'AnimationPlaybackBridge.Tests.cs', 'CasModelBridge.Tests.cs', 'SavedProfileClock.Tests.cs', 'LiveWeather.Tests.cs', 'LiveSave.Tests.cs', 'LiveRefusals.Tests.cs', 'SavedObjectRows.Tests.cs', 'LiveCamera.Tests.cs', 'LiveEvents.Tests.cs', 'TaskPassBudget.Tests.cs', 'LiveState.Tests.cs', 'HostCulture.Tests.cs', 'EnumSimpleHash.Tests.cs', 'FinalizerQueue.Tests.cs', 'FinalizerGate.Tests.cs', 'MintLayout.Tests.cs', 'SavedTaskStack.Tests.cs', 'TaskFrameCapture.Tests.cs', 'MethodReplacement.Tests.cs', 'Replacements.Tests.cs')) {
    $testSource = (Resolve-Path -LiteralPath (Join-Path 'compat\oh-compat' $fixture)).Path
    rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror "-r:$cecil" "-r:$shim" "-out:$test" $testSource
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test compilation failed for $fixture" }
    rtk proxy $mono $test
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test failed for $fixture" }
}
```

Те же проверки запускает `cargo test -p oh-scripthost --test compat`. Нужны `OPENHOOD_MONO_DIR` и
`OPENHOOD_MONO_CECIL`; без них тест пропускается. Фикстуры с нативной библиотекой из следующего раздела
запускает тот же файл с `-- --ignored` и `OPENHOOD_NATIVE_LIBRARY`. Новая фикстура попадает в набор сама.

`SavedProfileClock.Tests.cs` с одним аргументом, папкой извлечённых сборок игры
(`Sims3GameplaySystems.dll` и другие), вместо обычных проверок ищет в них все
члены, которые трасса смерти находит по имени, и сами вызовы `Sim.Kill` и
`Meteor.TriggerMeteorEvent`. В той же сессии PowerShell:

```powershell
$assemblies = 'D:\scripts-extracted'  # ScriptCore, SimIFace, UI, Sims3GameplayObjects, Sims3GameplaySystems
$testSource = (Resolve-Path -LiteralPath 'compat\oh-compat\SavedProfileClock.Tests.cs').Path
rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror "-r:$cecil" "-r:$shim" "-out:$test" $testSource
rtk proxy $mono $test $assemblies
if ($LASTEXITCODE -ne 0) { throw 'the death trace does not match the installed assemblies' }
```

`LiveEvents.Tests.cs` с тем же аргументом ищет все члены, типы и значения перечислений, которые нужны
событиям `OPENHOOD_LIVE_EVENT`. Запускайте его после каждой правки `LiveEventTable.cs`: опечатка в имени
члена иначе видна только в игре, строкой `EVENT_FAILED`. В папке должна лежать и `Sims3Metadata.dll`: сборки
загружаются обработанными, как в игре.

Результаты сборки лежат в `$shimOut`. В репозиторий входят только исходники и синтетические тесты.

### Восстановление и повторное выполнение задач с нативным планировщиком

Для десяти проверок из команды ниже требуется [библиотека с нативными привязками](../../docs/script-host.md#нативные-импорты-и-проверка-s04).
После её сборки продолжите в той же сессии PowerShell. Mono ищет библиотеку
по имени импорта `OpenHoodTaskBridge` рядом с тестовой сборкой.

```powershell
if (-not $env:OPENHOOD_NATIVE_LIBRARY -or -not (Test-Path -LiteralPath $env:OPENHOOD_NATIVE_LIBRARY -PathType Leaf)) {
    throw 'Set OPENHOOD_NATIVE_LIBRARY to the built oh_scriptcore.dll'
}
Copy-Item -LiteralPath $env:OPENHOOD_NATIVE_LIBRARY -Destination (Join-Path $shimOut 'OpenHoodTaskBridge.dll')
foreach ($fixture in @('SavedTaskResume.Tests.cs', 'LegacyTask.Tests.cs', 'OriginalScriptImports.Tests.cs', 'BootTrace.Tests.cs', 'LiveSims.Tests.cs', 'PlacementValidator.Tests.cs', 'RouteLockBridge.Tests.cs', 'RouteQueryBridge.Tests.cs', 'UiEventBridge.Tests.cs', 'WorldEventBridge.Tests.cs')) {
    $testSource = (Resolve-Path -LiteralPath (Join-Path 'compat\oh-compat' $fixture)).Path
    rtk proxy $mono $mcs -sdk:4.5 -langversion:5 -warnaserror "-r:$cecil" "-r:$shim" "-out:$test" $testSource
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test compilation failed for $fixture" }
    rtk proxy $mono $test
    if ($LASTEXITCODE -ne 0) { throw "oh-compat test failed for $fixture" }
}
```

## Время сохранённой сцены

Перед запуском задачи `ManagedTaskBridge` передаёт исходный тик планировщика
в `ScriptCore.Simulator` и в `Sims3.Gameplay.Utilities.SimClock`.
Первый счётчик нужен для ожиданий скриптов. Только второй участвует в
расчёте календарной даты. `LegacyTask.Tests.cs` проверяет время на входе
в задачу, на пустом интервале, сразу после пробуждения и за пределами
32-битного диапазона.

Для кадра активной семьи мост читает `SimClock.CurrentTicks` после прохода планировщика. Этот getter включает стартовое время мира, счётчик симулятора и поправку календаря. Обработчик времени суток в 1.67.2 берёт целый остаток от деления на 54 000 и умножает его на 1,6 для получения секунд игровых суток.

Раннее ожидание кадра при загрузке использует вызов без календарного времени до появления `SimClockUtils.sSingleton`. Для кадра активного мира требуется инициализированный календарь. В оригинальной сборке `SimClockUtils.Read` читает сохранённые тики и вычитает текущее значение `Simulator.TicksElapsed()`. Обработчик завершения загрузки может создать календарь со стартовым временем игры, если сохранённый объект отсутствует. Поэтому показания часов характеризуют состояние работающей симуляции. Проверка восстановления времени из конкретного слота требует сверки с записанным в нём значением.
