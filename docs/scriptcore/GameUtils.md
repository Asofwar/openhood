# ScriptCore.GameUtils

`GameUtils_GetWorldName()` возвращает `Sims3.SimIFace.WorldName` с базовым типом
`Int32`. В TS3W.exe 1.67.2 при отсутствии активного мира результат равен
`Undefined` (−1). При наличии мира функция читает идентификатор его описания.
Ресурс `296A6258:00000000:0000000000000001` содержит версию `u16`, затем два
little-endian `i32` — WorldName и отдельный WorldType. В загрузчике проверка
принимает версии 0 и 1. При отсутствии явного идентификатора розничная версия
распознаёт четыре старых мира по имени файла и использует `UserCreated` (0)
для остальных.

В сохранении Aurora Skies этой записи нет. В соответствующем установленном
мире значение по смещению 2 равно `0x0DE07C8B`, то есть `WorldName.DOT08`.
OpenHood хранит идентификатор вместе с активным монтированием сохранения.
После выхода из загрузки, включая ошибку, запрос снова возвращает −1.
Источники — локальные SimIFace.dll, ScriptCore.dll и TS3W.exe: `0xEC1030`
(точка входа), `0x5A258C` (чтение описания мира) и `0x5A2110` (выбор имени).

`GameUtils_GetWorldType()` возвращает `Sims3.SimIFace.WorldType` с базовым типом
`Int32`. В TS3W.exe 1.67.2 точка входа `0xEC1050` возвращает −1 без мира.
При активном мире функция `0x5A22A0` читает второй `i32` записи по смещению 6.
Если он равен −1, игра выводит тип из `WorldName`. Результат равен 1 для
`0859DB48`, `0859DB4C`, `0859DB50`, `0C086272`, 2 для `09FFE3D7`–`09FFE3D9`
и 0 для остальных имён.
При загрузке P01 из установленного мира Aurora Skies получается тип 0.
Этот запрос используется в `ObjectSpawner.ShouldDoFuturePreSpawning` при запуске
`InsectSpawner5`.

`GameUtils_IsWorldInstalled(u32) -> bool` отвечает, установлен ли мир с этим
`WorldName`. TS3W.exe 1.67.2 (`0xEC1000` → `0xAAFDA0`) сначала ищет имя в
двух кешах — найденных и не найденных миров. Без ответа в кеше игра
перебирает файлы `*.world` в папках миров. У каждого она берёт имя так же,
как `GetWorldName` (`0x5A2110`): записанный идентификатор или старое имя по
имени файла. Совпадение заносится в кеш найденных и даёт `true`, иначе имя
попадает в кеш не найденных. Набор миров за сеанс не меняется, поэтому
OpenHood один раз читает имена всех установленных `.world` из каталога
игры и из `InstalledWorlds`. `MiniSimDescription.Find` по этому запросу
отбрасывает Симов из неустановленных миров.

| Метод | Сигнатура |
| --- | --- |
| GameUtils_CreateWorldFileSearchImpl | uint32(uint32) |
| GameUtils_WorldFileSearchCompleteImpl | bool(uint32) |
| GameUtils_WorldFileSearchMoveNextImpl | bool(uint32) |
| GameUtils_WorldFileSearchGetCurrentImpl | string(uint32) |
| GameUtils_WorldFileSearchFreeSearchImpl | void(uint32) |
| GameUtils_CreateCSVFileImpl | uint32(string) |
| GameUtils_CSVFileMoveNextImpl | bool(uint32) |
| GameUtils_CSVFileSetToBeginImpl | bool(uint32) |
| GameUtils_CSVFileGetCurrentImpl | string(uint32) |
| GameUtils_CSVFileGetLabelsImpl | string(uint32) |
| GameUtils_DeleteCSVFileImpl | void(uint32) |
| GameUtils_CreateCSVFile_ListImpl | uint32(string) |
| GameUtils_CSVFileMoveNext_ListImpl | bool(uint32) |
| GameUtils_CSVFileSetToBegin_ListImpl | bool(uint32) |
| GameUtils_CSVFileGetCurrent_ListImpl | string(uint32) |
| GameUtils_DeleteCSVFile_ListImpl | void(uint32) |
| GameUtils_TransitionToLoadWorldImpl | void(string) |
| GameUtils_TransitionToNotInWorldImpl | void() |
| GameUtils_TransitionToQuitImpl | void() |
| GameUtils_StartLauncherImpl | void() |
| GameUtils_InitSceneWindowImpl | void() |
| GameUtils_DestroySceneWindowImpl | void() |
| GameUtils_PauseImpl | void() |
| GameUtils_UnpauseImpl | void() |
| GameUtils_IsPausedImpl | bool() |
| GameUtils_SetGameTimeScaleImpl | void(float32) |
| GameUtils_GetGameTimeScaleImpl | float32() |
| GameUtils_SetGameTimeSpeedLevel | void(int32) |
| GameUtils_GetGameTimeSpeedLevel | int32() |
| GameUtils_IsValidFilename | bool(string) |
| GameUtils_SetScreenPostProcessOverride | void(int32) |
| GameUtils_SetWeatherOverride | void(float32, float32) |
| GameUtils_HasValidFilenameChars | bool(string) |
| GameUtils_GetNativePath | string(string) |
| GameUtils_DeleteSaveFileImpl | bool(string) |
| GameUtils_RenameSaveFileImpl | bool(string, string) |
| GameUtils_CopySaveFileImpl | bool(string, string) |
| GameUtils_HasSaveFileImpl | bool(string, string) |
| GameUtils_UpdateLocalAutonomyRadiusDisplay | void(float32) |
| GameUtils_GetGenericString | string(uint32) |
| GameUtils_SetGenericString | bool(uint32, string) |
| GameUtils_GetCommandLineSwitch | string(string) |
| GameUtils_GetConfigValue | bool(string, uint32&amp;) |
| GameUtils_GetConfigStringValue | string(string, string) |
| GameUtils_ToggleDebugInfo | void(bool) |
| GameUtils_DumpResourceCacheSummary | void() |
| GameUtils_DumpProfilerScopeAverages | void() |
| GameUtils_ResetProfilerScopeAverages | void() |
| GameUtils_ResetProfilerPeaks | void() |
| GameUtils_DumpProfilerReport | void(uint32, System.Delegate) |
| GameUtils_AddOrConfigureProfiler | bool(string, string) |
| GameUtils_AddOrConfigureLogReporter | bool(string, string) |
| GameUtils_SetDebugOption | bool(string, string) |
| GameUtils_IsSingleThreadedMode | bool() |
| GameUtils_IsCallstackProfilingEnabled | bool() |
| GameUtils_SetMemoryTrackingMode | void(uint32) |
| GameUtils_DumpMemoryReport | void(uint32, System.Delegate) |
| GameUtils_GetFrameNumber | uint32() |
| GameUtils_GetCurrentFps | float32() |
| GameUtils_GetCurrentMemoryUsage | float32() |
| GameUtils_BeginLoadEvent | void(string) |
| GameUtils_EndLoadEvent | void() |
| GameUtils_ResetLoadEvents | void() |
| GameUtils_RegisterCheats | void() |
| GameUtils_UnregisterCheats | void() |
| GameUtils_GetProductFlags | uint32() |
| GameUtils_GetModFilesCount | uint32() |
| GameUtils_GetModFilesName | string(uint32) |
| GameUtils_EnableSceneDraw | void(bool) |
| GameUtils_FreezeLotLODs | void(bool) |
| GameUtils_WaitForSceneReadiness | void(uint32, System.Delegate) |
| GameUtils_WaitForFrameEvaluation | void(System.Delegate) |
| GameUtils_StartupYield | void(System.Delegate) |
| GameUtils_StartupComplete | void() |
| GameUtils_RemoveStartupScreen | void() |
| GameUtils_SwapLoadScreen | void(System.Delegate) |
| GameUtils_WaitForTextureCompositor | void(System.Delegate) |
| GameUtils_WaitForSimService | void(System.Delegate) |
| GameUtils_IsValidInstallation | bool() |
| GameUtils_IsPreExistingInstallation | bool() |
| GameUtils_GetWorldName | Sims3.SimIFace.WorldName() |
| GameUtils_GetWorldType | Sims3.SimIFace.WorldType() |
| GameUtils_IsValidSavegame | bool(string) |
| GameUtils_IsSaveGameCorruptedByEP1 | bool(string) |
| GameUtils_FixSaveGameCorruptedByEP1 | bool(string) |
| GameUtils_IsWorldInstalled | bool(uint32) |

## Назначение

`GameUtils_GetProductFlags() -> u32` сообщает, какие продукты доступны на установленной копии.

## Поведение

Бит 0 установлен при найденном каталоге `GameData` базы. Последующие биты соответствуют `ProductVersion` из `SimIFace.dll`. Для каждого дополнения проверяется его собственный каталог `GameData`. Порядок битов отличается от приоритета пакетов VFS. Псевдозначение `Store` не занимает отдельный бит.

## Статус

Подключён в хосте запуска S07. На проверенной установке присутствуют база и все 20 дополнений. `GetProductFlags` вернул `0x001FFFFF` и оригинальный код прошёл 158 областей инициализации `GameInit/<тип>`. Отдельный тест проверяет маску базы и установку с пропусками.

## Переходы запуска

- `GameUtils_StartupComplete()` и `GameUtils_TransitionToNotInWorldImpl()` ставят уведомления хосту. После освобождения разрешения хост вызывает оригинальный `World.OnStartupApp()` или `World.OnEnterNotInWorld()`. Оригинальный `StartupYield(Delegate)` отправляет сигнал о прогрессе через нативный сервис. На проверенном пути он не вызывает переданный делегат. В OpenHood импорт пишет трассу.
- `GameUtils_GetCommandLineSwitch(LPWStr) -> string` по имени `worldFile` возвращает явно выбранный аргумент хоста. Точечное перенаправление результата со `StringFromVariantMarshaler` на `LPWStr` применяется в памяти и использует буфер Mono. Иные флаги возвращают `null`.
- `GameUtils_TransitionToLoadWorldImpl(LPWStr)` получает запрос от оригинального `ToInWorldState`. Хост ищет имя или точный абсолютный путь среди обнаруженных пакетов установки, проверяет принадлежность пути к установке, открывает индекс DBPF и проверяет дескрипторы `LDES`. При неоднозначном имени сообщает ошибку. Диагностический режим завершает проверку после открытия пакета.
- `GameUtils_BeginLoadEvent(string)` и `GameUtils_EndLoadEvent()` в TS3W 1.67 связаны с пустой функцией `0xC0FD60` (одна инструкция `ret`). Оригинальный `ToInWorldState` вызывает их вокруг этапов загрузки. В OpenHood оба импорта тоже ничего не делают.

## Отладочная информация и профилировщик

`GameUtils_ResetProfilerScopeAverages` в TS3W привязан к пустой функции
`0xC0FD60` (`ret`) и ничего не делает.

`GameUtils_ToggleDebugInfo(on)` (`0xEC14C0`) переключает отладочный вывод.
`0xEC0060` хранит режим (`0x1195F98`, вначале 2) и переключатель
(`0x1195FA4`, вначале 1). В режиме 1 просьба выключить вывод ничего не
меняет. Иначе режим становится 2 при включении и 0 при выключении, а при
включении переключатель меняется: 1 становится 0, всё остальное — 1. Затем
флаг `+0x26F` объекта вида (`0x6E8330`) получает `on`, если такой объект
есть. Читает эти значения только отрисовка. OpenHood повторяет то же
состояние в `travel_settings.rs`.

## Окно сцены

`GameUtils_InitSceneWindowImpl` (`0xEC1600`) создаёт окно сцены и вешает его
на главное окно:

1. Фабрика компонентов (`0x4D8C80`, слот `0x20`) создаёт класс `0x34B248B`.
   Это `SceneWindow` (`0x7EC0F0`): наследник прокси пользовательского окна
   (`0x7EBFB0`), его `GetClassID` отвечает `0x3AA4128`. Конструктор
   записывает в `+0x254` пользовательский идентификатор `0x4236C67`.
2. Слот `0xDC` главного окна (`0x514FA0`) добавляет его как ребёнка.
   Главное окно присоединено, поэтому окно сцены присоединяется, а его
   обработчик загрузки (`0x7EBDD0`, как у прокси) посылает скрипту главного
   окна событие загрузки пользовательского элемента.
3. Слот `0xF0` (`0x5150B0`) поднимает окно наверх: обычный ребёнок уходит в
   конец списка, ведущий (флаг `0x40`) — перед первым обычным.
4. Размер берётся из режима экрана (`0x60E2C0`, `0x60E6A0`, поля `+0x2C` и
   `+0x30`). Эти поля заполняет `0x60E550` из настроек устройства:
   ширина, высота и частота (`+0x15A8..+0x15B0`), то есть из
   `resolution` в `Options.ini`. Область (0, 0, ширина, высота)
   ставится через `0x513A90` по правилам `SetRectFloatPropertyImpl`
   (`UIManager.md`).
5. Слот `0x54` (`0x513680`) пишет идентификатор окна `0x34B248B` без
   сообщения.
6. Если менеджер сцены (`0x7EFE00`) есть, слот `0x108` (`0x515900`)
   связывает окно с его объектом отрисовки. Скрипт этой связи не видит, а
   headless-хост ничего не рисует, поэтому OpenHood её не хранит.

OpenHood читает `resolution` из `Options.ini` в `OPENHOOD_USER_DIR`. Если
записи нет, она повторяется или ширину и высоту нельзя разобрать, вызов
записывается как неподдержанный. Неподдержанным он будет и тогда, когда
перемещение окна сцены задевает процедуры окна или обработчик `0xF`.

## Сборка моделей Sim и готовность сцены

`GameUtils_WaitForSceneReadiness(mask, delegate)` ждёт узлы сцены
указанных типов, у которых ещё строится модель. Регистрация и опрос
описаны в [LoadSaveManager](LoadSaveManager.md#поведение). В загрузке
P01 единственный вызывающий — `ToInWorldState.SceneReadyTask` с маской
`SceneMaskFlags.Sim = 0x00200000`. Перечисление `SceneMaskFlags` в
SimIFace содержит `Visible = 1`, `Sim = 0x00200000` и
`Object = 0x01000000`.

### Почему загрузка ждала 60 секунд

Срок ожидания задан в TS3W: `0xEC1860` регистрирует ожидание через
`0x6E8330` → `0x6EEC60(маска, 0, 60)`, и рендерер снимает его по
`QueryPerformanceCounter` через 60 секунд. До этой правки OpenHood
считал каждый восстановленный объект `Sims3.Gameplay.Actors.Sim` узлом с
незавершённой сборкой, потому что модели Sim не собирались. В
сохранении 54 таких объекта, поэтому ожидание всегда заканчивалось по
сроку. Это добавляло к загрузке минуту простоя.

### Что ждёт TS3W

Предикат `0x6F3DC0` перебирает узлы менеджера сцены `Renderer/SceneManager`.
Узел подходит, если его тип `+0x44` пересекается с маской (−1 означает
любой тип) и в флагах `+0x40` стоит бит `2`. При втором аргументе,
отличном от нуля, проверяется ещё бит `0x40`. `0x6EEC60` передаёт ноль,
поэтому учитывается только бит `2`.

Тип узла модели объекта получает бит Sim так:

1. Компонент Sim (`0x9509D0`, вызов через слот 5 таблицы `0x104405C`)
   запрашивает у менеджера
   ресурсов (`[0x11D3C84]`, слот `+0x34`) асинхронную загрузку модели по
   ключу наряда. Ключ наряда — это тот же ключ, который возвращает
   `CASUtils_GetOutfitInGameObjectImpl`. Затем компонент записывает
   тип сцены `0x00200000` в поле `+0x50` компонента Model (`0x94A2B0`).
2. `0x94A030` отправляет рендереру сообщение `0x4878BC4` с маской
   `0x7FFFFC00` и этим значением (`0x692F70`). Обработчик (`0x703D64` →
   `0x6FFBC0`) находит узел по идентификатору объекта и вызывает слот
   узла `+0x34`. Для узла модели объекта (класс с таблицей `0xFF97F8`,
   конструктор `0x6F5B40`) это `0x6F4AB0`, затем `0x6FD230`. Новое
   значение типа: `(тип & ~маска) | (значение & маска)`.

Бит `2` выставляет проверка узла. Менеджер сцены вызывает её для
изменённых узлов (`0x6E4130`, слот `+0x48`). У базового узла
(`0xFF9D00`) этот слот пуст. У узла модели объекта проверка
`0x6F7B40` сначала снимает биты `0x5A`. Затем она ставит бит `2`, если
экземпляр модели по `+0x210` не готов (`0x6DB830`) или в байте `+0x29C`
стоит бит `8`. Экземпляр не готов в трёх случаях:

- модель ему не назначена: байт `+0x5E` равен нулю;
- основной дескриптор модели пуст или ещё помечен как загружаемый:
  младшие биты `1` или `3`;
- дополнительный ресурс находится в состоянии `3`.

Пока бит стоит, узел остаётся в очереди проверки (`0x6FAC70`).

Модель назначается после окончания асинхронной загрузки наряда.
Обратный вызов ресурса с событием типа 4 (`0x950DA0` → `0x950AE0`;
по контексту это окончание загрузки) отправляет сообщение
`0xD07EF517` с загруженным ресурсом наряда. Его обработчик (`0x950DD0`)
применяет к нему смещения костей CAS (`0x941FC0`). Затем он находит узел
по идентификатору объекта и назначает модель (`0x6F4FE0` → `0x6F4910`).
Следующая проверка узла снимает бит `2`. Пока модель не назначена, узел
остаётся в сборке. Такой исход дают пустой ключ наряда, при котором
`0x9509D0` ничего не запрашивает, и неудачная загрузка. Ожидание тогда
заканчивается только по сроку.

Флаг `+0x40` компонента Model (`0x93A06C` ставит бит `2`, `0x946160` и
`0x9470B0` снимают его) — это другое поле. Оно отмечает отложенную
регистрацию объекта на участке, а не сборку модели. Прежнее описание
в LoadSaveManager связывало его с ожиданием сцены ошибочно.

### Что делает OpenHood

После разбора сохранённого мира хост находит все размещения с
компонентом Sim (`0x22706EFA`). Каждое из них регистрируется как узел
типа Sim со сборкой в процессе. Байты наряда читаются по ключу
компонента Sim: сначала из смонтированного сохранения, затем из пакетов
игрока. Отдельного ресурса SIMO в сохранении нет. Смонтированный мир
отдаёт наряд из потока службы Sim, как это делает регистрация нарядов в
TS3W. Подробности в [нарядах Sim в сохранении](../formats/save-sim-outfits.md).
Наряды узлов читаются при подготовке мира, а она идёт раньше
монтирования. Поэтому хост берёт их прямо из пакета мира слота, а не из
смонтированной области. Смонтированная область отдаёт те же наряды
позже, для `CASUtils_SimOutfitLoad` и проверки наличия ресурса. Первая
версия читала только ресурсы пакета, и загрузка P01 дала
`0 built, 54 failed`: у всех 54 узлов наряд считался отсутствующим.
Вторая читала поток через смонтированную область, но вызывалась до
монтирования и дала тот же результат. Игнорируемый тест
`staged_sims_find_their_outfits_before_the_mount` в `save_handles.rs`
повторяет путь загрузки на сохранении P01 (`OPENHOOD_BOOT_SAVE`): мир
не смонтирован, и все 54 наряда находятся. Отдельный поток собирает модели на своём пуле из трёх
загрузчиков ресурсов:

1. Разбирает SIMO.
2. Для каждого слота берёт CASP с той же подстановкой стоковой семьи
   частей, что и средство просмотра персонажей.
3. Ставит в очередь геометрию частей: GEOM напрямую или через VPXY.
4. Узел становится собранным, когда все части разрешены и хотя бы одна
   сетка пригодна для отрисовки.

Пустой ключ, ключ не типа SIMO, отсутствующий или нечитаемый наряд и
наряд без пригодной сетки оставляют узел в сборке, как неназначенная
модель в TS3W. Удаление объекта из мира убирает его узел. Выгрузка
читателя сохранения снимает все узлы.

`oh_task_wait_scene_readiness(mask)` получает маску вызова. На каждом
проходе после регистрации ожидание заново считает собирающиеся узлы.
Для маски с битом Sim и для −1 учитываются узлы Sim. Для других масок
OpenHood узлов не моделирует, и счётчик равен нулю. Ожидание
заканчивается, когда счётчик становится нулём или проходят 60 секунд.
В обоих случаях задача получает `true`.

Ожидаемый результат загрузки P01: `54 built, 0 failed, 0 without rig`.
Готовность сцены для маски `00200000` должна наступить раньше срока
с `0 nodes building`, а строк `Sim model … stays building` быть не должно.
Игнорируемый тест `crates/assets/tests/saved_sim_models.rs` проверяет
это на данных P01 без запуска игры. На установке он проходит примерно
за четыре секунды.

В журнал загрузки пишутся две строки:

- `BOOT_STAGE<TAB>Assembled saved Sim models (N built, M failed, K without rig) in T ms`;
- `BOOT_STAGE<TAB>Scene readiness for mask 00200000 after T ms (B nodes building)`.

### Что остаётся

Точно повторены условие готовности, видимое скриптам, срок, маска и
результат ожидания. Признак сборки строится из сохранённого наряда и
установленной геометрии. OpenHood не повторяет остальную часть сборки
модели TS3W:

- композитинг текстур CAS: кожа, одежда, макияж;
- деформацию по смещениям костей и BGEO;
- загрузку на GPU.

Поэтому ожидание может закончиться раньше, чем закончилась бы
композиция текстур в TS3W. Скелет проверяется только для журнала: модель
без найденного RIG считается собранной. Условия отдельного ресурса
`+0x08` экземпляра модели (состояние `3`) и бита `8` в `+0x29C` не
установлены. Узлы других типов (`Object`) не моделируются.
