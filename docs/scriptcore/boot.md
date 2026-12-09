# Управляемый запуск и трассировка S06

## Точки входа

Данные проверены на Steam 1.67.2.024037. Управляемые образы читаются из пакетов базы в `Game/Bin` и загружаются в Mono из памяти. У семи прикладных сборок отсутствует CLI EntryPoint. Запуском управлял нативный `TS3W.exe`.

1. Хост создаёт оригинальные адаптеры `Simulator`, `NameGuidMapService`, `GameUtils`, `CameraController`, `LoadSaveManager`, `OnlineFeatures`, `SocialFeatures`, `UIManager` и `World`. Каждый публикует свой интерфейс в AppDomain. `LoadSaveManager` при создании регистрирует свою задачу через `Simulator`. Статический конструктор `ScriptCore.StopWatch` отдельно публикует фабрику секундомеров, которую читает `SimIFace.StopWatch`. Это набор адаптеров проверочного хоста для наблюдаемого пути.
2. Нативный код выбирает тип по ключу `gameflow`. Для проверенной версии встроенный тип по умолчанию — `Sims3.Gameplay.Gameflow,Sims3GameplaySystems`. В `TS3W.exe` ссылки на ключ и имя типа находятся по RVA `0xAC63D6` и `0xAC63E0`. Конструктор выполняет инициализацию игровых служб и подписывает обработчики событий `PostInit` и `StartupApp`. В `Sims3GameplaySystems.dll` конструктор имеет токен MethodDef `0x06001CA9`.
3. Нативный диспетчер вызывает `Sims3.SimIFace.Simulator.OnPostInit()`. В `TS3W.exe` ссылки на имя метода и типа видны по RVA `0x36AEC4` и `0x36AEC9`, а сам вызов по `0x36AED5`. В `SimIFace.dll` токен метода `0x06000E3D`. Управляемый метод уведомляет подписчиков, среди которых после успешного конструктора находится `GameflowOnPostInit`.
4. Нативный диспетчер событий мира вызывает обработчик с индексом 0 и без аргументов. В `TS3W.exe` вызов диспетчера находится по RVA `0x39865E`. В управляемой трассе зарегистрирован `Sims3.SimIFace.World.OnStartupApp()` с токеном `0x06001084` в `SimIFace.dll`. Подписанный обработчик `Gameflow` выбирает следующее состояние машины запуска. Его обновление выполняется на потоке задачи, когда планировщик выдаёт первое разрешение.

## Запуск проверки

Собери [oh-compat](../../compat/oh-compat/README.md) и [нативную DLL](../script-host.md#нативные-импорты-и-проверка-s04). В том же окне PowerShell запусти команду:

```powershell
$bootOutput = Join-Path $env:TEMP ('openhood-script-boot-' + [guid]::NewGuid().ToString('N'))
rtk proxy cargo run --locked -p openhood -- --script-boot-trace --script-boot-output $bootOutput
Get-Content -LiteralPath (Join-Path $bootOutput 'report.md') -Encoding UTF8
```

Точка входа запускает дочерний процесс OpenHood без игрового окна. В `native.jsonl` сохраняется последовательность вызовов, а в `report.md` появляются последняя стадия, причина остановки, до 50 горячих функций и первые 200 вызовов. Дедлайн по умолчанию составляет 30 секунд и задаётся через `--script-boot-seconds`.

## Результат S06

На Mono 6.12.0.206 x64 хост прочитал 10 S3SA из трёх пакетов `Game/Bin`. `Gameflow`, `OnPostInit` и `OnStartupApp` вернули управление. На первом тике оригинальные потоки 63 раза вызвали `Simulator_SleepImpl(0)`, а один поток вызвал `Sleep(uint32::MAX)`. Планировщик S05 снова ставит задачи после `Sleep(0)` в очередь текущего тика. Трассировка остановилась на лимите 64 разрешений на тике 0. До главного меню и загрузки мира выполнение пока не дошло.

Два прогона дали 394 вызова, 31 уникальную функцию и одинаковый порядок пар «класс, функция». Самые частые вызовы — `World_RegisterCallbackMethodImpl` (73), `Simulator_GetCurrentTaskImpl` (64) и `Simulator_SleepImpl` (64). Среди вызовов первой порции задач есть `GameUtils_BeginLoadEvent`, `GameUtils_EndLoadEvent` и `GameUtils_GetProductFlags`. Сводка и полный JSONL генерируются локально.

Для S07 нужно проверить выдачу разрешений после `Sleep(0)` между симуляционными шагами и загрузку `GameplayInitializers` через `Simulator_LoadXmlAsDocument`. Оригинальный `StartupState` использует этот ресурс для запуска инициализаторов. По мере продвижения следует заново собрать список необходимых импортов. Регистрация колбэков мира даёт высокий счётчик даже при остановке до загрузки.
