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
Источники — локальный анализ SimIFace.dll, ScriptCore.dll и TS3W.exe.
Проверены точка входа `GameUtils_GetWorldName`, чтение описания мира
и выбор имени.

`GameUtils_GetWorldType()` возвращает `Sims3.SimIFace.WorldType` с базовым типом
`Int32`. В TS3W.exe 1.67.2 без активного мира запрос возвращает −1.
При активном мире из его описания читается второй `i32` по смещению 6.
Если он равен −1, игра выводит тип из `WorldName`. Результат равен 1 для
`0859DB48`, `0859DB4C`, `0859DB50`, `0C086272`, 2 для `09FFE3D7`–`09FFE3D9`
и 0 для остальных имён.
При загрузке P01 из установленного мира Aurora Skies получается тип 0.
Этот запрос используется в `ObjectSpawner.ShouldDoFuturePreSpawning` при запуске
`InsectSpawner5`.

`GameUtils_IsWorldInstalled(u32) -> bool` отвечает, установлен ли мир с этим
`WorldName`. В TS3W.exe 1.67.2 поиск установленного мира начинается с
двух кешей — найденных и не найденных миров. Без ответа в кеше игра
перебирает файлы `*.world` в папках миров. У каждого она берёт имя так же,
как `GetWorldName`. Используется записанный идентификатор или старое имя,
определённое по имени файла. Совпадение заносится в кеш найденных и даёт `true`, иначе имя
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

## Перечисление миров и сохранений

`GameUtils_CreateWorldFileSearchImpl` синхронно собирает список имён.
Два поиска имеют независимые позиции. Изменение содержимого каталогов
после создания видно только при новом поиске. Дескриптор имеет старший
байт `0x40`. OpenHood выдаёт ненулевой номер в младших 24 битах и при
переполнении пропускает все занятые номера.

| Режим | Источник имён в OpenHood |
|---|---|
| `0` | Файлы `*.world` из `GameData/Shared/NonPackaged/Worlds` базы и дополнений в порядке `ProductVersion`, затем файлы из `InstalledWorlds` подключённого профиля |
| `1` и выше | Сначала файлы `*.sims3`, затем каталоги `*.sims3` в `Saves` подключённого профиля |

Корни задаются через `OPENHOOD_GAME_DIR` и `OPENHOOD_USER_DIR` по
[схеме установки](../formats/install-layout.md). Поиск читает только
верхний уровень каждого каталога. Расширение проверяется без учёта
регистра, сохраняются исходное имя, расширение и порядок обхода файловой
системы. Разделители пути в имя не входят. Совпадающие имена разных
продуктов остаются в списке. Предел одной выборки равен 1 048 576 именам.
Отсутствие каталога даёт пустую выборку. При ошибке чтения каталогов
OpenHood возвращает нулевой дескриптор и регистрирует сбой.

| Импорт с префиксом `GameUtils_WorldFileSearch` | Поведение |
|---|---|
| `CompleteImpl` | Сразу возвращает истину, в том числе для неизвестного дескриптора |
| `MoveNextImpl` | При первом вызове выбирает первое имя. После последнего имени, для пустого списка и после освобождения возвращает ложь |
| `GetCurrentImpl` | Возвращает выбранное имя без сдвига. До первого шага в режиме сохранений возвращает `null`. В остальных случаях без выбранного имени возвращает пустую строку |
| `FreeSearchImpl` | Освобождает список и его позицию. Повторное освобождение безопасно |

Управляемый `Sims3.SimIFace.WorldFileSearch` освобождает дескриптор при
`Reset` и финализации. Для `GetCurrentImpl(uint)` мост проверяет исходную
сигнатуру и заменяет `StringFromVariantMarshaler` на `LPWStr` в памяти.
Каждый вызов выделяет отдельную строку UTF-16 для Mono через `CoTaskMemAlloc`.

В TS3W 1.67.2 менеджер загружаемого контента проверяет регистрацию
и доступность каждого пользовательского мира. Он участвует и в исключении
сохранений, связанных с недоступными мирами. OpenHood считает доступными
все файлы миров подключённого профиля и перечисляет имена сохранений без
чтения содержимого слотов. Если менеджер отключил мир, списки могут
отличаться. Проверка на установленной копии без профиля охватила 14 миров
и два одновременных поиска. Режим сохранений проверен на временных файлах
и каталогах.

## Переходы запуска

- `GameUtils_StartupComplete()` и `GameUtils_TransitionToNotInWorldImpl()` ставят уведомления хосту. После освобождения разрешения хост вызывает оригинальный `World.OnStartupApp()` или `World.OnEnterNotInWorld()`. Оригинальный `StartupYield(Delegate)` отправляет сигнал о прогрессе через нативный сервис. На проверенном пути он не вызывает переданный делегат. В OpenHood импорт пишет трассу.
- `GameUtils_GetCommandLineSwitch(LPWStr) -> string` по имени `worldFile` возвращает явно выбранный аргумент хоста. Точечное перенаправление результата со `StringFromVariantMarshaler` на `LPWStr` применяется в памяти и использует буфер Mono. Иные флаги возвращают `null`.
- `GameUtils_TransitionToLoadWorldImpl(LPWStr)` получает запрос от оригинального `ToInWorldState`. Хост ищет имя или точный абсолютный путь среди обнаруженных пакетов установки, проверяет принадлежность пути к установке, открывает индекс DBPF и проверяет дескрипторы `LDES`. При неоднозначном имени сообщает ошибку. Диагностический режим завершает проверку после открытия пакета.
- `GameUtils_BeginLoadEvent(string)` и `GameUtils_EndLoadEvent()` в TS3W 1.67 связаны с одной пустой функцией, которая сразу возвращает управление. Оригинальный `ToInWorldState` вызывает их вокруг этапов загрузки. В OpenHood оба импорта тоже ничего не делают.

## Отладочная информация и профилировщик

`GameUtils_ResetProfilerScopeAverages` в TS3W привязан к той же пустой
функции, что и `GameUtils_BeginLoadEvent` с `GameUtils_EndLoadEvent`.
Вызов ничего не делает.

`GameUtils_ToggleDebugInfo(on)` переключает отладочный вывод. Обработчик
хранит режим и переключатель. Их начальные значения равны 2 и 1
соответственно. В режиме 1 просьба выключить вывод ничего не меняет.
В остальных случаях режим становится 2 при включении и 0 при выключении.
При включении переключатель меняет 1 на 0, а любое другое значение на 1.
Затем флаг `+0x26F` объекта вида получает `on`, если такой объект есть.
Значения читает только отрисовка. OpenHood повторяет это поведение в
`travel_settings.rs`.

### Радиус локальной автономии

`Sims3.Gameplay.Autonomy.Autonomy` передаёт в
`GameUtils_UpdateLocalAutonomyRadiusDisplay(float32)` максимальную дистанцию
локальной автономии при включённом `kShowLocalAutonomyRadius` и ноль при
выключенном. В розничной версии 1.67.2 нативный обработчик сразу возвращает
управление для любого аргумента. Эта же реализация обслуживает
`GameUtils_ResetProfilerScopeAverages` и
`RouteManager_SetCarSpeedGlobalMultiplier`. Вызов регистрируется в трассе.
Он не меняет дистанцию самой автономии и не рисует окружность.

## Показ сцены

`GameUtils_EnableSceneDraw` ставит команду с логическим значением в
очередь отрисовки. Изначально показ разрешён. Начатый кадр заканчивается
с прежним значением. На границе кадров действует последняя команда.
При выключении остаются фон и интерфейс. Загрузка ресурсов, подготовка
моделей и проверка готовности участка продолжаются независимо от показа.

При включении оригинал также уведомляет две подсистемы мира.

* После загрузки система маршрутов начинает учитывать последующие правки
  стен и полов при обновлении препятствий. Само уведомление не перестраивает
  маршруты. Редактирование стен и полов в живом окне пока не реализовано.
* При следующем обновлении рельефа система один раз проверяет отсутствующие
  текстуры блоков `WorldLeafTexture`, для которых и текущий, и запрошенный
  уровень детализации равны 4. Когда все текстуры есть в мире, создавать
  дополнительные ресурсы не нужно. Эта проверка не задерживает показ.

## Окно сцены

`GameUtils_InitSceneWindowImpl` создаёт окно сцены и присоединяет его
к главному окну.

1. Фабрика компонентов через слот `0x20` создаёт экземпляр класса
   `SceneWindow` по идентификатору `0x34B248B`. Он наследует прокси
   пользовательского окна. Его `GetClassID` возвращает `0x3AA4128`. Конструктор
   записывает в `+0x254` пользовательский идентификатор `0x4236C67`.
2. Слот `0xDC` главного окна добавляет окно сцены как дочернее. Главное
   окно уже присоединено, поэтому окно сцены тоже присоединяется.
   Унаследованный от прокси обработчик посылает скрипту главного окна
   событие загрузки пользовательского элемента.
3. Слот `0xF0` поднимает окно наверх. Обычное дочернее окно перемещается
   в конец списка, ведущее (флаг `0x40`) — перед первым обычным.
4. Ширина и высота берутся из полей `+0x2C` и `+0x30` режима экрана.
   При настройке режима используются ширина, высота и частота из
   конфигурации устройства (`+0x15A8..+0x15B0`). Им соответствует
   `resolution` в `Options.ini`. Область (0, 0, ширина, высота)
   задаётся по правилам [`SetRectFloatPropertyImpl`](UIManager.md#свойства-окон).
5. Слот `0x54` записывает идентификатор окна `0x34B248B` без
   сообщения.
6. Если менеджер сцены есть, слот `0x108`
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

В TS3W обработчик запроса готовности сцены через объект вида
регистрирует ожидание в рендерере. Аргументы регистрации — маска,
флаг дополнительной проверки `0` и срок в секундах `60`. Рендерер
отсчитывает время по `QueryPerformanceCounter` и снимает ожидание через
60 секунд. До этой правки OpenHood считал каждый восстановленный объект
`Sims3.Gameplay.Actors.Sim` узлом с
незавершённой сборкой, потому что модели Sim не собирались. В
сохранении 54 таких объекта, поэтому ожидание всегда заканчивалось по
сроку. Это добавляло к загрузке минуту простоя.

### Что ждёт TS3W

Проверка готовности перебирает узлы менеджера сцены `Renderer/SceneManager`.
Узел подходит, если его тип `+0x44` пересекается с маской (−1 означает
любой тип) и в флагах `+0x40` стоит бит `2`. При втором аргументе,
отличном от нуля, проверяется ещё бит `0x40`. При регистрации ожидания
для `GameUtils_WaitForSceneReadiness` передаётся ноль, поэтому
учитывается только бит `2`.

Тип узла модели объекта получает бит Sim так:

1. Метод компонента Sim (слот 5 таблицы методов) запрашивает у менеджера
   ресурсов через слот `+0x34` асинхронную загрузку модели по ключу наряда.
   Тот же ключ возвращает `CASUtils_GetOutfitInGameObjectImpl`. Затем
   компонент Sim записывает тип сцены `0x00200000` в поле `+0x50`
   компонента Model.
2. При обновлении типа сцены рендереру отправляется сообщение `0x4878BC4`
   с маской `0x7FFFFC00` и этим значением. Обработчик сообщения находит
   узел по идентификатору объекта и вызывает слот узла `+0x34`.
   У узла модели объекта этот метод передаёт параметры в обработчик
   изменения типа. Новый тип равен `(тип & ~маска) | (значение & маска)`.

При проверке изменённого узла движок сбрасывает прежние признаки
ожидания и вычисляет их заново. Отложенный экземпляр без активного
запроса сам по себе не ставит бит `0x2`. Для активного экземпляра
достаточно одного из трёх условий.

- Основной дескриптор ещё помечен как загружаемый (метка `1` или `3`).
- Есть дескриптор замены модели.
- Основной ресурс получен, но дескриптор дополнительного ресурса ещё
  пуст, помечен или ресурс не достиг состояния `3`.

Пустой основной дескриптор и отказ ресурса (метка `2`) без замены
снимают ожидание экземпляра. Отдельный запрос ресурсов узла может
самостоятельно удерживать бит `0x2`. Бит `0x40` отражает расхождение
установленного и запрошенного уровней детализации. Его учитывает
[WaitForLot](World.md#ожидание-узлов-выбранного-участка).

Модель назначается после окончания асинхронной загрузки наряда.
При обратном вызове ресурса обработчик события типа 4 отправляет сообщение
`0xD07EF517` с загруженным ресурсом наряда. По контексту это событие
завершения загрузки. Обработчик сообщения применяет к наряду смещения
костей CAS. Затем он находит узел по идентификатору объекта и назначает
ему модель.
При пустом ключе наряда компонент Sim не выдаёт запрос. Отсутствие
назначенной модели не означает, что активный запрос завершился отказом.
Для проверки узла важно, осталась ли работа.

У компонента Model есть собственное поле флагов `+0x40`. Его бит `2`
отмечает отложенную регистрацию объекта на участке. Один обработчик
компонента устанавливает этот бит, два других снимают. Готовность модели
определяется по полю узла сцены. В прежнем описании
[LoadSaveManager](LoadSaveManager.md#поведение) ожидание сцены ошибочно
связывалось с полем компонента.

### Что делает OpenHood

После разбора сохранённого мира хост находит все размещения с
компонентом Sim (`0x22706EFA`). Каждое из них регистрируется как узел
типа Sim. Наличие ключа наряда запускает сборку. Пустой ключ сразу отмечается как
ошибка, без ожидания запуска сборщика. Подготовка мира идёт до монтирования.
Хост ищет ключ наряда из компонента Sim в [потоке службы Sim](../formats/save-sim-outfits.md)
и затем среди отдельных ресурсов SIMO в пакете мира слота. Если байтов
в слоте нет, сборщик ищет тот же полный ключ в VFS игрока. Совпадения
только по номеру экземпляра недостаточно. Ошибка разбора полученных
байтов не вызывает повторного поиска в другом пакете.

В P01 все 54 наряда нашлись в потоке службы Sim. Смонтированная область отдаёт те же наряды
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

При пустом ключе, неверном типе, отсутствии наряда, ошибке чтения или
отсутствии пригодной сетки сборка завершается с ошибкой. Состояние
`Failed` остаётся в диагностике кадра. Активного запроса больше нет,
поэтому оба ожидания освобождаются для этого узла. Удаление объекта
из мира убирает его узел. Выгрузка читателя сохранения снимает все узлы.

`oh_task_wait_scene_readiness(mask)` получает маску вызова. На каждом
проходе после регистрации ожидание заново считает собирающиеся узлы.
Для маски с битом Sim и для −1 учитываются узлы Sim. Для других масок
OpenHood узлов не моделирует, и счётчик равен нулю. Ожидание
заканчивается, когда счётчик становится нулём или проходят 60 секунд.
В обоих случаях задача получает `true`.

Ожидаемый результат загрузки P01: `54 built, 0 failed, 0 without rig`.
Готовность сцены для маски `00200000` должна наступить раньше срока
с `0 nodes building`, а строк `Sim model … assembly failed` быть не должно.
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
композиция текстур в TS3W. Отсутствие RIG учитывается только в журнале.
OpenHood получает модель вместе с готовой геометрией. Отдельные
обратные вызовы загрузчика дополнительных ресурсов пока не воспроизводятся.
Общее ожидание сцены учитывает только симов. При ожидании конкретного
участка проверяются также предметы и смена их уровня детализации.
