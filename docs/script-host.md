# Запуск оригинальных сборок игры

## Что проверено на копии 1.67.2 (Steam)

- Игровая логика лежит в 10 ресурсах S3SA (`0x073FAA07`) в `Game/Bin`: `gameplay.package` (4), `scripts.package` (3), `simcore.package` (3).
- Сборки: `mscorlib`, `System`, `System.Xml` (собственные сборки EA для Mono), `ScriptCore`, `SimIFace`, `Sims3Metadata`, `UI`, `Sims3GameplaySystems`, `Sims3GameplayObjects`, `Sims3StoreObjects`. Все с версией метаданных `v2.0.50727`.
- Объём: около 33 тыс. типов и 180 тыс. методов, из них 11 тыс. типов и 76 тыс. методов в `Sims3GameplaySystems`.
- Ресурс S3SA содержит заголовок, таблицу блоков и кодированное тело сборки. `s3inspect assemblies` декодирует эти записи в памяти и читает имя модуля и версию метаданных. [Формат и проверка S01](formats/s3sa.md)
- В `ScriptCore.dll` объявлено 1 930 методов P/Invoke. Из них 1 786 ведут в модуль `Sims3Common` и 144 в `UTFConnector`. [Альтернативные импорты интерфейса и симулятора](scriptcore/UTFConnector.md) используют общие обработчики с учётом различий в сигнатурах. `UI.dll` добавляет 5 вызовов. У `Sims3Common` 1 783 уникальные точки входа.
- Внутренние вызовы среды (`InternalCall`): 329 в `mscorlib` (это API самой Mono 2.x: `System.MonoType`, `Marshal`, `String` и т. д.) и 2 в `ScriptCore`.

Крупнейшие классы нативного API (число методов): World 372, SocialFeatures 210, CASUtils 206, UIManager 110, Route 96, GameUtils 86, UserToolUtils 66, RouteManager 62, DownloadContent 61, CameraController 44, ThumbnailManager 39, OnlineFeatures 39, LookAtTask 32, Simulator 31, SACS 29, StreamHost 27, Audio 25, Animation 22, DeviceConfig 22, Objects 21, VisualEffect 20, LoadSaveManager 17, Slots 16, TaskControl 11. Онлайн-функции (SocialFeatures, OnlineFeatures, DownloadContent, VideoRecorder) можно реализовать заглушками.

## Ключевые вопросы, которые решают первые задачи

1. **Какая Mono.** S03 проверила standalone Mono 6.12.0.206 x64 с её собственным профилем 4.5 и нашей сборкой совместимости. [Аудит базовых ссылок](formats/clr.md#сверка-с-базовыми-библиотеками-mono)
2. **Задачи скриптов.** Планировщик S05 выдаёт по одному разрешению управляемым потокам и возобновляет их по игровому времени. [Проверка S05](#планировщик-задач-и-проверка-s05)
3. **Порядок запуска.** Какие функции и в каком порядке игра вызывает при старте, выясняем трассировкой: всё неизвестное сначала заглушка, которая пишет вызов в журнал (S04, S06). Порядок реализации определяется частотой вызовов в журнале.

## Встраивание Mono и проверка S03

`oh-scripthost` загружает `bin/mono-2.0-sgen.dll` из явно указанной поставки Mono для Windows x64. При компиляции Rust используется `libloading`. Среда нужна при запуске теста или приложения. Домен создаётся в отдельном потоке, куда хост последовательно передаёт FFI-вызовы. Домен и библиотека живут до завершения процесса. Поддержаны статические методы с `bool`, `i32`, `i64`, `byte[]` и результатом `void`. Хост рассчитан на доверенные локальные сборки.

При загрузке legacy-образов хост читает зависимости CLI и упорядочивает прикладные сборки. Три исходные базовые сборки проверяются при чтении ресурсов, а их ссылки разрешаются через `mscorlib`, `System` и `System.Xml` из поставки Mono. `oh-compat` перенаправляет отсутствующий тип очереди в одной прикладной сборке. Mono.Cecil обрабатывает образы в памяти. По завершении хост сверяет реальные идентификаторы `AssemblyRef` и разрешает TypeRef и MemberRef очереди через Mono. Поведение самой очереди оригинала и нативные вызовы требуют отдельных проверок.

Официальная поставка Mono 6.12.0.206 содержит необходимые DLL и профиль 4.5. Среда Mono распространяется по MIT. Библиотеки включают компоненты со своими условиями из дистрибутива. Mono.Cecil 0.11.1 используется по MIT. [Поставка Mono](https://www.mono-project.com/download/stable/#windows) · [Документация встраивания](https://www.mono-project.com/docs/advanced/embedding/) · [Лицензии Mono](https://www.mono-project.com/docs/faq/licensing/) · [Лицензия Mono.Cecil](https://github.com/jbevain/cecil/blob/0.11.1/LICENSE.txt)

Для проверки на Windows x64 укажи корень установленной либо распакованной официальной поставки. Те же команды подходят для Windows runner CI с добавленной поставкой Mono. В обычном workspace CI синтетический тест пропускает выполнение без `OPENHOOD_MONO_DIR`. Тест установки запускается явно, с локальными файлами пользователя.

```powershell
$env:OPENHOOD_MONO_DIR = 'C:/Program Files/Mono'
cargo test --locked -p oh-scripthost --test managed
```

Собери локальную [прослойку совместимости](../compat/oh-compat/README.md). Затем в том же окне PowerShell, где задан `$shimOut`, выполни проверку установки.

```powershell
$env:OPENHOOD_GAME_DIR = 'D:/OpenHood/The Sims 3'
$env:OPENHOOD_MONO_COMPAT = Join-Path $shimOut 'oh-compat.dll'
$env:OPENHOOD_MONO_CECIL = Join-Path $shimOut 'Mono.Cecil.dll'
cargo test --locked -p oh-scripthost --test installed -- --ignored --nocapture
```

На Steam 1.67.2.024037 тест прочитал 10 S3SA из трёх пакетов `Game/Bin`. Mono разрешила 36 ссылок на сборки в семи прикладных образах (одну добавляет запись кадров задач `TaskFrameCapture`) и семь перенаправленных ссылок на тип очереди и его члены. Статический запрос из `Sims3Metadata` вернул значение типа `bool`. Пакеты из каталога профиля не сканировались. Сборки игры не записывались на диск.

## Нативные импорты и проверка S04

`s3inspect native-stubs` сверяет объявления, прочитанные парсером CLI и Mono, затем генерирует исходник Rust и таблицу перенаправлений. DLL собирается локально под Windows x64. У заглушек типы аргументов и результата соответствуют маршалингу Mono. Для одинаковых исходных имён перенаправление по токену MethodDef сохраняет класс и сигнатуру каждого объявления.

Для 25 объявлений штатные метаданные не задают маршалер для управляемых ссылок, которые выбранная Mono сама не передаёт в P/Invoke. Прослойка передаёт их в виде непрозрачных дескрипторов GCHandle. Заглушки возвращают нулевой указатель, который превращается в управляемый `null`. В S07 адаптирован также явный маршалинг результата `VideoRecorder_GetSettings`. [Контракт VideoRecorder](scriptcore/VideoRecorder.md) · [Правила маршалинга Mono 6.12](https://github.com/mono/mono/blob/mono-6.12.0.206/mono/metadata/marshal-ilgen.c) · [Соглашение Windows x64](https://learn.microsoft.com/en-us/cpp/build/x64-calling-convention)

После сборки [oh-compat](../compat/oh-compat/README.md) выполни в том же окне PowerShell:

```powershell
$env:OPENHOOD_GAME_DIR = 'D:/OpenHood/The Sims 3'
$env:OPENHOOD_MONO_COMPAT = Join-Path $shimOut 'oh-compat.dll'
$env:OPENHOOD_MONO_CECIL = Join-Path $shimOut 'Mono.Cecil.dll'
$nativeOut = Join-Path $shimOut 'native'
$stubTarget = Join-Path $shimOut 'stub-target'
cargo run --locked -p oh-tools --bin s3inspect -- native-stubs $env:OPENHOOD_GAME_DIR --cecil $env:OPENHOOD_MONO_CECIL --compat $env:OPENHOOD_MONO_COMPAT --output-dir $nativeOut
if ($LASTEXITCODE -ne 0) { throw 'native stub generation failed' }
$env:OPENHOOD_NATIVE_STUBS = Join-Path $nativeOut 'native_stubs.rs'
$env:OPENHOOD_NATIVE_ALIASES = Join-Path $nativeOut 'native_aliases.tsv'
cargo rustc --locked --target-dir $stubTarget -p oh-scriptcore --lib --crate-type cdylib -- -A linker_messages
if ($LASTEXITCODE -ne 0) { throw 'native stub build failed' }
$env:OPENHOOD_NATIVE_LIBRARY = (Resolve-Path -LiteralPath (Join-Path $stubTarget 'debug/oh_scriptcore.dll')).Path
Remove-Item Env:OPENHOOD_NATIVE_STUBS
cargo test --locked -p oh-tools --test native_stubs -- --ignored --nocapture
```

При загрузке сохранения, для которого нужна сборка из локального пакета модификации, задай `OPENHOOD_SCRIPT_OVERLAY` абсолютным путём к этому `.package`. Передай то же значение при генерации нативных перенаправлений и запуске игры. VFS выбирает ресурсы S3SA из указанного пакета с приоритетом над `Game/Bin`. Без переменной используются штатные сборки. Генерируй `native_aliases.tsv` в новом временном каталоге после смены пакета. При загрузке прослойка сверяет исходные имена модулей и точек входа с выбранными токенами методов.

Для записи трассы задай `OPENHOOD_NATIVE_TRACE` со своим путём к JSONL. Точные фильтры задаются через `OPENHOOD_NATIVE_TRACE_CLASS` и `OPENHOOD_NATIVE_TRACE_FUNCTION`. Команда `s3inspect trace-stats <file>` показывает частоты и первые события. Строки ограничены по длине. Указатели записываются в hex, значения параметров `password`, `token` и `credentials` скрываются. Импорты через `UTFConnector.dll` в JSONL не записываются. Два файловых вызова `UTFConnectorSimulator` через `Sims3Common.dll` сохраняют в журнале исходный класс.

Для проверки длительности нативных вызовов и ожиданий планировщика используй [запись запуска через Tracy](perf/native-profiling.md).

Методы, аллокации и паузы GC при запуске доступны в [профиле Mono](perf/mono-profiling.md).

На той же Steam-установке Mono разрешила 1 934 объявления в DLL-заглушку. Из них 1 786 объявлений покрывают 1 783 точки входа `Sims3Common`, ещё 148 относятся к `UTFConnector`. Четыре контрольных вызова из `ScriptCore` вернули значения по умолчанию и появились в журнале, включая `StreamHost_WriteStringUTF8` со встроенным нулём в BSTR. Контрольный вызов `UTFConnector` в журнал не попал. Разрешение импорта подтверждает адрес функции. Поведение всех маршалеров при вызове и игровые операции проверяются отдельно. [Длина BSTR](https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-sysstringlen)

## Планировщик задач и проверка S05

`oh-scripthost` планирует задачи по паре «тик готовности, порядок постановки». Управляемый поток ждёт разрешения до запуска и в каждом `Sleep`. Выполняется один поток за раз. Поток ОС сохраняет управляемый стек Mono в точке вызова P/Invoke. Драйвер ждёт, пока поток завершится или уступит разрешение. Сразу после загрузки `oh-compat` хост вызывает `HostCulture.Apply`. Встроенная
среда игры разбирает и печатает числа в инвариантной культуре. Mono 6.12
берёт культуру пользователя, и на русской Windows `float.TryParse("0.5")`
не срабатывает: разбор дробных чисел настроек вернул бы значения ошибки.
`Apply` ставит инвариантную культуру и культуру интерфейса потоку хоста и
по умолчанию всем потокам, которые создаются позже. Это потоки задач и
пула.

Медленный проход не считается ошибкой. Длительность каждого прохода
записывается в профиль, а `ManagedTaskBridge.PassProfile()` выдаёт сводку:
число проходов, суммарное и наибольшее время и проходы дольше секунды с их
тиком и числом задач. Загрузочный сценарий выводит сводку этапом
`BOOT_STAGE`. Ограничений два. Первое — бюджет прохода: 120 секунд в
работающей игре (`OPENHOOD_TASK_PASS_MS`). Загрузка мира, инициализация и
активация получают 600 секунд (`OPENHOOD_BOOT_TIMEOUT_MS`). Второе — лимит
зависания: в работающей игре один поток не может держать разрешение дольше
60 секунд (`OPENHOOD_TASK_HANG_MS`). Иначе проход завершается ошибкой
зависания. При загрузке ожидание потока ограничено только бюджетом прохода:
одна задача загрузки мира может идти долго. Сроки сна определяются игровыми тиками.

Проверочный драйвер берёт прошедшее игровое время из `oh-sim::clock::GameClock`, включая долю минуты, и передаёт его в `ScriptHost::advance_managed_tasks`. Пауза останавливает продвижение календаря, быстрая скорость увеличивает его шаг в четыре раза. Хост переводит суммарное время в 0,625 тика скриптов на игровую секунду и округляет вниз. Полноценный цикл загрузки и вызовы движка относятся к S06.

`ScriptCore.Simulator` передаёт регистрацию, сон, пробуждение, текущий ID и счётчик тиков в мост. Управляемый callback получает оригинальный `ITask` из заимствованного указателя COM и удерживает задачу на время работы потока. При регистрации с ID 0 мост выделяет свободный ID и устанавливает его через `ITask.ObjectId`. [Границы Simulator](scriptcore/Simulator.md)

Синтетический `Sleep(0)` ставит задачу в конец очереди текущего тика. Для оригинального адаптера в S07 такой вызов уступает управление до следующего прохода. Реакция оригинального движка на `assertIfNotSleeping` остаётся вне проверенного набора. У нативного `WakeImpl` возвращаемый тип `void`. Остановка оригинального потока через `DestroyObject` и восстановление стека из сохранения остаются отдельными работами. [Simulator](scriptcore/Simulator.md) · [TaskControl](scriptcore/TaskControl.md)

После [сборки DLL-заглушки](#нативные-импорты-и-проверка-s04) запусти тесты в том же окне PowerShell:

```powershell
cargo test --locked -p oh-tools --test native_stubs -- --ignored --nocapture
```

Синтетический тест проверяет три управляемые задачи, порядок при равном сроке, досрочный `Wake`, прохождение `Sleep(0)`, паузу и быструю скорость. Тест установки в отдельном процессе Mono вызывает оригинальный `FinalizerTask.StaticInitialize` из Steam 1.67.2.024037. Трасса фиксирует один `AddObject` и два `Sleep(30)` на одном потоке. Планировщик запускает задачу на тике 0, оставляет в ожидании на тике 29 и возобновляет на тике 30. После повторного сна процесс проверки завершается.
