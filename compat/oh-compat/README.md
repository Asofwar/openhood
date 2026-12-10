# Прослойка для Mono

Сборка `oh-compat.dll` предоставляет открытый тип с шестью членами, которых нет в современной библиотеке `System`. Сигнатуры взяты из локального аудита метаданных. Очередь написана независимо. Она сортирует значения по возрастанию ключа и сохраняет порядок вставки при равных ключах. Поведение очереди оригинала пока не проверено.

`OpenHood.Compat.AssemblyRewriter.Rewrite(byte[])` перенаправляет ссылку `[System]Sims3.Collections.PriorityQueue` на `oh-compat`. Остальные ссылки на `System` сохраняются. Метод работает с потоками в памяти и возвращает исходные байты, если целевой ссылки нет. Загружайте `Mono.Cecil.dll` и `oh-compat.dll` до обработки зависимых сборок. `RegisterDependency(byte[])` передаёт Cecil метаданные зависимостей из памяти. После обработки `ClearDependencies()` освобождает временные метаданные. `VerifyDependencies(byte[])` принимает простое имя в UTF-8 и проверяет разрешение ссылок уже загруженной сборки. `VerifyRewrite(byte[])` проверяет, в какие типы и члены разрешились перенаправленные токены.

## Сборка и синтетическая проверка в Windows

В PowerShell из корня репозитория укажите локальную папку Mono через `OPENHOOD_MONO_DIR` и путь к `Mono.Cecil.dll` через `OPENHOOD_CECIL_DLL`. Для Cecil подходит библиотека из поставки Mono или сборка `lib/net40` из пакета 0.11.1. [Пакет Mono.Cecil](https://www.nuget.org/packages/Mono.Cecil/0.11.1) · [Лицензия MIT](https://github.com/jbevain/cecil/blob/0.11.1/LICENSE.txt)

```powershell
$monoRoot = $env:OPENHOOD_MONO_DIR
$cecil = $env:OPENHOOD_CECIL_DLL
$compiler = Join-Path $env:SystemRoot 'Microsoft.NET\Framework64\v4.0.30319\csc.exe'
$mono = Join-Path $monoRoot 'bin\mono.exe'
$core = Join-Path $monoRoot 'lib\mono\4.5\mscorlib.dll'
$shimOut = Join-Path $env:TEMP ('openhood-oh-compat-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $shimOut | Out-Null
$shim = Join-Path $shimOut 'oh-compat.dll'
$test = Join-Path $shimOut 'oh-compat-tests.exe'
$rewriterSource = (Resolve-Path -LiteralPath 'compat\oh-compat\AssemblyRewriter.cs').Path
$resolverSource = (Resolve-Path -LiteralPath 'compat\oh-compat\MemoryAssemblyResolver.cs').Path
$queueSource = (Resolve-Path -LiteralPath 'compat\oh-compat\PriorityQueue.cs').Path
$testSource = (Resolve-Path -LiteralPath 'compat\oh-compat\Tests.cs').Path

rtk proxy $compiler /nologo /noconfig /nostdlib+ /target:library "/reference:$core" "/reference:$cecil" "/out:$shim" $rewriterSource $resolverSource $queueSource
if ($LASTEXITCODE -ne 0) { throw 'oh-compat build failed' }

rtk proxy $compiler /nologo /noconfig /nostdlib+ /target:exe "/reference:$core" "/reference:$cecil" "/reference:$shim" "/out:$test" $testSource
if ($LASTEXITCODE -ne 0) { throw 'oh-compat tests failed to compile' }

Copy-Item -LiteralPath $cecil -Destination (Join-Path $shimOut 'Mono.Cecil.dll')
rtk proxy $mono $test
if ($LASTEXITCODE -ne 0) { throw 'oh-compat tests failed' }
```

Результаты сборки лежат в `$shimOut`. В репозиторий входят только исходники и синтетические тесты.
