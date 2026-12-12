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
