# ScriptCore.RouteManager

| Метод | Сигнатура |
| --- | --- |
| RouteManager_SetMinimumDistanceForCarTravel | void(float32) |
| RouteManager_SetMinimumDistanceForBoatTravel | void(float32) |
| RouteManager_SetCarSpeedGlobalMultiplier | void(float32) |
| RouteManager_SetCarSpeed | void(uint64, float32) |
| RouteManager_SetIsPlayerObject | void(uint64, bool) |
| RouteManager_SetFadePriority | void(uint64, uint32) |
| RouteManager_SetCarAcceleration | void(uint64, float32) |
| RouteManager_CalculateMinimumDistanceForLocomotionAnimSpec | float32(uint64, Sims3.SimIFace.RouteAnimationSpec) |
| RouteManager_IsOkToIdleAtCurrentLocation | uint32(uint64, uint64[], float32, uint32) |
| RouteManager_SetDebugIdentifier | void(uint64, string) |
| RouteManager_FootprintSetLockKeys | void(uint64, uint32, uint64[]) |
| RouteManager_FootprintAddLockKey | void(uint64, uint32, uint64) |
| RouteManager_FootprintRemoveLockKey | void(uint64, uint32, uint64) |
| RouteManager_FootprintHasLockKey | bool(uint64, uint32, uint64) |
| RouteManager_FootprintClearLockKeys | void(uint64) |
| RouteManager_IsObjectRouting | bool(uint64, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_IsRouteToObjectUnobstructed | int32(uint64, Sims3.SimIFace.Vector3, uint64, uint64, uint64, uint32) |
| RouteManager_RoutingBlockerCheck2d | int32(Sims3.SimIFace.Vector2, int32, Sims3.SimIFace.Vector2, int32, uint64, uint64, uint64, uint64, uint32) |
| RouteManager_IsSlotUnobstructed | int32(uint64, uint32, bool, uint64, uint64, uint64, uint32, bool) |
| RouteManager_PlaceSocialFootprintObjectImpl | bool(Sims3.SimIFace.Vector3, uint32, Sims3.SimIFace.Vector3, uint32, uint64) |
| RouteManager_PlaceGroupSocialImpl | bool(uint64[], uint64[], float32[]&amp;, float32[]&amp;, float32) |
| RouteManager_PlaceDestinationPointImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_GetPositionAndOrientationForRailPathImpl | void(uint64, int32, int32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| RouteManager_AddDiscourageFootprint | bool(uint64, float32[]&amp;, int32, bool, bool, bool) |
| RouteManager_RemoveDiscourageFootprint | bool(uint64) |
| RouteManager_AddPrivateFootprint | bool(uint64, float32[]&amp;, int32, bool) |
| RouteManager_RemovePrivateFootprint | bool(uint64) |
| RouteManager_GetSteeringObjectRadius | float32(uint64) |
| RouteManager_AddPortal | uint32(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, float32, uint32, int32, uint64) |
| RouteManager_DestroyPortalHandle | void(uint32) |
| RouteManager_AddPortalLocationVariation | bool(uint64, uint32, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint64) |
| RouteManager_AddDivingBoardPortals | bool(uint64) |
| RouteManager_AddWaterSlidePortals | bool(uint64) |
| RouteManager_AddPoolPortals | bool(uint64) |
| RouteManager_AddPlatformPortals | bool(uint64) |
| RouteManager_AddStairPortals | bool(uint64) |
| RouteManager_SetOceanPortalOwner | bool(uint64) |
| RouteManager_RemovePortals | bool(uint64) |
| RouteManager_SetPortalCost | bool(uint64, float32) |
| RouteManager_SetPortalAgeGenderFlags | bool(uint64, uint32) |
| RouteManager_SetPortalLockStatus | bool(uint64, bool) |
| RouteManager_MarkRoomForUpdate | void(uint64, int32) |
| RouteManager_BeginPortalRouting | uint32(uint64, Sims3.SimIFace.PortalRoutingSpec, Sims3.SimIFace.RouteAnimationSpec) |
| RouteManager_CanTransitionWalkstyle | bool(uint32, uint32, uint32) |
| RouteManager_SetRouteSoundSpec | void(uint64, string, string) |
| RouteManager_SetTravellingEventInterval | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldRangeScale | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldSmoothing | void(uint64, float32) |
| RouteManager_SetAvoidanceFieldForSnorkeling | void(uint64) |
| RouteManager_ResetAvoidanceFieldForSnorkeling | void(uint64) |
| RouteManager_SetShouldHandleObstructionsEncountered | void(uint64, bool) |
| RouteManager_SetAvoidanceFieldUseAdvancedAvoidance | void(uint64, bool) |
| RouteManager_ForcePlayWeatherEffectForTerrainType | void(uint64, uint16) |
| RouteManager_SetSteeringOption | void(uint64, uint32, bool) |
| RouteManager_ResetSteering | void(uint64) |
| RouteManager_IsStairObject | bool(uint64) |
| RouteManager_OnExitBuildBuy | void() |
| RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies | Sims3.SimIFace.Rect(uint32) |
| RouteManager_GetFootBoundaryRectForAgeSpecies | Sims3.SimIFace.Rect(uint32) |
| RouteManager_InitShutdownPairedAvoidance | void(uint64, uint64, uint32, bool) |
| RouteManager_SetRoutingDisplayOption | void(uint32, uint32) |
| RouteManager_GetRoutingDisplayOption | uint32(uint32) |

## Динамические препятствия маршрутизации

Контракт `RouteManager_AddDiscourageFootprint` и
`RouteManager_RemoveDiscourageFootprint` сверён с локальными
`ScriptCore.dll` и `TS3W.exe` Steam 1.67.2.024037. Точки входа
исполняемого файла имеют RVA `0x35DB50` и `0x354580` соответственно.

- Добавление принимает GUID владельца и переданный по ссылке
  `SAFEARRAY(VT_R4)`. Число вершин задаётся отдельно. Массив содержит
  координаты XYZ подряд, по три значения на вершину. Три логических
  аргумента и результат имеют тип `I1`. Имена аргументов в метаданных
  `bHighImpassable`, `bAllowPlacementInWorld` и `bPlacementFootprint`.
- Оригинал проверяет наличие работающей службы маршрутизации, действительного
  объекта с компонентом Footprint и не менее трёх вершин. Геометрию из
  мировых координат переводит в локальную систему Transform владельца и
  хранит как контур XZ. Служба размещения определяет участок по владельцу
  и учитывает высоту пола. `bAllowPlacementInWorld` разрешает размещение
  вне участка, когда поиск участка не даёт пригодного результата.
- Добавление обновляет активные данные Footprint владельца и регистрацию
  его геометрии в службе маршрутизации. Удаление очищает активную геометрию
  и обновляет регистрацию. Для действительного владельца с Footprint оно
  может вернуть `true`, даже когда его динамическая область уже удалена.
  При отсутствии службы, владельца или Footprint оно возвращает `false`.

В трассе OpenHood на P01 зафиксировано 52 добавления с четырьмя вершинами
и флагами `true, false, false`, а также 50 удалений. Оригинальный код
вызывает эти операции, в частности, из `DynamicSimFootprint`, при посадке
на поверхности и при проверке полосы портала.

Для поддержки этого контракта нужны компоновка геометрии Footprint
владельца с поверхностью нужного участка и этажа, обновление при смене
трансформа или удалении владельца и учёт обоих режимов проходимости и
ограничения размещения в запросах. Текущий диагностический планировщик
`saved_world_routing/walk.rs` ищет путь по внешней статической сетке и
отбрасывает сегменты, пересекающие границы участков. Он не обрабатывает
динамические контуры участка и проверки полос порталов. Оба вызова
сохраняют отметку неподдержанных операций.

## Назначение

## Поведение

`RouteManager_SetDebugIdentifier` принимает GUID объекта и строку UTF-16
с нулевым терминатором. В установленной Steam 1.67.2.024037 проверены
точка входа `TS3W.exe` по RVA `0x358480` и сигнатура в `ScriptCore.dll`.
Операция заменяет принадлежащую компоненту Steering диагностическую
метку. Узкое представление кодирует каждую единицу UTF-16 отдельно.
Нулевая ссылка на строку задаёт пустую метку. Неизвестный GUID и
отсутствующий компонент оставляют состояние без изменений.

## Статус

Сохранённые объекты получают признак Steering из списка компонентов записи
размещения. OpenHood хранит изменённую метку в сущности объекта до её
удаления или выгрузки мира.

## Ключи замка Footprint

В TS3W 1.67.2 методы Add (VA `0x74B5C0`), Remove (`0x74B600`), Has (`0x74B640`) и Clear (`0x74B680`) находят по GUID компонент Footprint владельца. Отсутствие компонента даёт пустой результат. Первые Add или Set создают замок до проверки типа ключа. Тип 0 выбирает массив обязательных ключей, тип 1 — массив запрещённых. Add поддерживает упорядоченность массива и пропускает совпадение. Set копирует 64-битные значения в переданном порядке с дубликатами. Последующие Has, Add и Remove используют тот же двоичный поиск нижней границы (VA `0x626AA0`) даже на несортированном входе. Remove удаляет одно найденное значение. Clear очищает оба массива и сохраняет сам замок.

OpenHood читает наличие Footprint из OBJN (тип `C807312A`) и хранит оба массива на сущности владельца. В оригинале при создании замка активная сцена подключает его к зарегистрированной геометрии маршрутизации участка (VA `0x82B30C–0x82B3B8`). Последующие изменения видны через ту же ссылку. Для динамических объектов состав Footprint ещё неизвестен.

При загрузке участка VA `0x62CB20` читает индекс и тип каждой формы. Тип 4 получает vtable `0xFEB848`. VA `0x80C4D0` восстанавливает форму, включая GUID участка и владельца. Затем VA `0x666F90` разбирает пространство конкретного уровня. Каждая запись разрешает сохранённый индекс через VA `0x628C50`, связывает пространство с формой и в VA `0x6671A6` помещает ссылку в реестр +0x24 под GUID владельца. Для свежего пространства счётчик отложенных изменений и признак изменённой геометрии обнулены (VA `0x6646C0`). При активных изменениях таблицы +0x3C и +0x30 имеют приоритет.

Проверка самого замка (VA `0x946E90`) требует наличия каждого обязательного и отсутствия каждого запрещённого ключа маршрута. VA `0x81CEF0` отвергает ноль, затем проверяет отдельный ключ маршрута и выполняет двоичный поиск в массиве дополнительных ключей. Для базовой формы VA `0x807090` сначала учитывает список игнорируемых владельцев. Она возвращает исходный тип препятствия для пустого замка или отсутствующего запроса, 6 при отклонении и 0 при допуске. Формы типа 4 используют собственный метод VA `0x80C300`. В запросе препятствий VA `0x82E99E` категория 1 отдельно проверяет замок (отсутствующий замок препятствует проходу). У двери P01 поле типа препятствия равно 0, а категория равна 9. Для категории 9 этот конкретный запрос регистрирует причину 6 с GUID владельца (VA `0x82EAA6`).

В сохранении P01 старт DoorSingleSimple вызвал Add с типом 0 и одинаковыми GUID владельца и ключа `880F00E0946410B0`. В LOT_LOCATION участка `AE66005049690AF0` GUID встречается в секции порталов по смещению 20426 и в секции геометрии по смещению 555337. Запись геометрии начинается со смещения 555325 и содержит тип 4, GUID участка, затем GUID двери. Проверка наличия портала обслуживает другой запрос: SetPortalCost перебирает массив по смещению +0x44 в данных участка.

Для замка при активной маршрутизации функция VA `0x62F600` перебирает навигационные пространства из массива участка по смещению +0x74. В каждом пространстве VA `0x6649C0` сверяет GUID и принадлежность пространству. Совпадение в таблице +0x3C исключает форму из результата этого поиска. Таблица +0x30 даёт прямую ссылку, а +0x24 — ссылку через промежуточный объект. При пустом результате движок дополнительно ищет владельца в реестре ожидающих форм RouteManager (+0x8B8). Если форма найдена, VA `0x807110` записывает в неё ссылку на общий замок. И при последующей привязке самой формы к объекту VA `0x80C8C0` получает этот же замок из Footprint. Одиночная запись типа 4 подтверждает сохранённый контур двери. Чтобы установить результат его проверки при проходе, нужны восстановленные реестры форм по пространствам и проверка набора ключей маршрута.

При загрузке Aurora Skies все три записи двери на этаже 1 указывают на
одну форму 955. OpenHood разрешает её через реестр пространства этажа и
при первом создании замка связывает форму с ключами ECS-владельца.
Первый `Add` на этой двери завершился в штатном `PostLoad`. Если разные
формы одного пространства возвращают одинаковый GUID, порядок выбора
внутри хеш-таблицы ещё требует проверки. Изменения таких замков остаются
в диагностике.

## Проверка текущего места ожидания

`RouteManager_IsOkToIdleAtCurrentLocation` в Steam 1.67.2.024037
зарегистрирована по RVA `0x3556B0` в TS3W.exe. По метаданным ScriptCore.dll
параметры представляют GUID сима, SafeArray исключаемых GUID, радиус и
возрастно-видовые флаги CAS. В SimIFace.dll результат объявлен как
`RouteIsOkToIdleFlags`. Значение `0` означает `Ok`.

Если владелец не найден или у него отсутствует компонент Steering, функция
возвращает `Ok` до чтения массива исключений. Это поведение воспроизводится
в загруженном мире OpenHood. Ненулевое состояние движения в Steering имеет
приоритет над геометрическими проверками и соответствует `SimIsMoving` (2).
Далее оригинал проверяет дорогу (`InRoad`, 128), близость сима с учётом
исключений (`TooCloseToSim`, 4), дверной проём (`InDoorWay`, 64) и
препятствия в месте ожидания. Среди результатов поиска препятствий —
`TooCloseToWall` (8), `TooCloseToObject` (16) и `InSocialFootprint` (32).

В сохранении P01 реальный вызов для GUID `880F00E084407590` использует
радиус 0,5 и флаги `0x2110`. Его запись размещения в группе
`EB58004F9F9FE770` содержит Steering. Для такого владельца OpenHood
регистрирует незавершённую проверку и сохраняет барьер загрузки, пока нет
состояния движения и активной геометрии маршрутов.

## Проверка препятствий на отрезке участка

`RouteManager_RoutingBlockerCheck2d` зарегистрирована в Steam 1.67.2.024037
по VA `0x74E110`. Две пары `Vector2` передают мировые координаты X/Z
концов отрезка. Игра находит участок по началу, выбирает пространство по
начальному этажу и переводит обе точки в координаты этого участка.
Для проверки `0x82E340` сначала собирает кандидатов по маскам узлов
квадродерева, затем проверяет исключённых владельцев, активность формы
и пересечение. `0x829250` сохраняет максимальный числовой код препятствия.
У выключенного бита `0x4` первого слова опций поздняя проверка по
`0x82EB53` пропускается.

У формы типа 4 `0x80F080` проверяет контуры группы 0. Если её кэш
не инициализирован, игра пересобирает контуры из текущего Footprint
владельца. Бит `0x02000000` включает запас расстояния из поля формы по
смещению `0x30`. У селектора 1 проверка замка через `0x946E90` может
дать код 3. У сохранённой двери 955 селектор 9, и пересечение в этой
проверке даёт код 6 без обращения к замку.

OpenHood возвращает 0 для конечных координат внутри номинальной
границы единственного участка, одинакового этажа обеих точек, двух
нулевых слов опций и отсутствия подходящих ссылок в сохранённом
дереве. Для форм типа 4 с готовыми контурами можно также исключить
кандидата, если отрезок лежит за пределами границ с учётом запаса.
При неизвестной форме, возможном пересечении или неподтверждённых
условиях вызов учитывается как неподдержанный и возвращает код
недоступности 8 из исходной точки входа. В сохранении P01 найден 41
этаж с пустыми списками ссылок.

## Динамический прямоугольник обхода

`RouteManager_GetDynamicAvoidanceFootprintRectForAgeSpecies` принимает флаги
возраста и вида. В Steam 1.67.2.024037 точка входа в `TS3W.exe` находится по
RVA `0x34ECF0`. Поиск в CAS по RVA `0x1F3BC0` сохраняет маски возраста
`0x007F` и вида `0xCF00`. Если соответствующие биты отсутствуют, поиск
подставляет Adult (`0x0020`) и Human (`0x0100`). При отсутствии точного
ключа проверяются маска всех возрастов, маска всех видов, обе маски и ключ 0.

В ресурсах Species Definitions версии 7 размеры записаны как три
последовательных `f32` по смещениям 40, 44 и 48 от начала числовой
части строки. Это продольный размер вперёд, отрицательный продольный
размер назад и поперечный размер. Нативный код возвращает
`Rect` размером 16 байт с парами `(width, forward)` и
`(width, -backward)`. При отсутствии подходящей строки функции CAS
по RVA `0x1F3E40`, `0x1F3E60` и `0x1F3E80` возвращают соответственно
`0.30`, `-1.20` и `0.125` из констант исполняемого файла. Поэтому
результат в этом случае равен `[0.125, 0.30, 0.125, 1.20]`.

Установленный ресурс Pets `095576E0:48000000:8357D53E3E79F60F` в
`EP5/GameData/Shared/Packages/FullBuild0_p10.package` содержит точную
строку `0x0120` с результатом `[0.125, 0.30, 0.125, 1.20]`.
Дополнительный ресурс Island Paradise
`095576E0:90000000:8357D53E3E79F60F` в
`EP10/GameData/Shared/Packages/FullBuild_p19.package` содержит
строки морских видов. Фильтр нативного загрузчика по RVA `0x1EB990`
сравнивает тип и instance без группы. OpenHood применяет этот фильтр к
ресурсам VFS, включая пользовательскую замену по тому же ключу.
Игра сохраняет первую строку при совпадении ключа между ресурсами и
обходит ресурсы в порядке регистрации поставщиков. Если разные группы
содержат разные размеры для одной выбранной строки, OpenHood регистрирует
этот вызов как неподдержанный. Нечитаемый ресурс пропускается.
Таблица, которую удалось прочитать, но не удалось разобрать как версию 7,
регистрируется как ошибка подготовки данных CAS.

## Восстановление переходов модульной лестницы

В сборке TS3W 1.67.2 вызов `RouteManager_AddStairPortals` (VA `0x74B440`) передаёт вид 3 процедуре согласования `0x82D2E0`. Build/Buy формирует пары слотов из записи модульной лестницы в ресурсе `04A09283` (VA `0xB201A0`), используя ширину лестницы (`0xB165B0`) и смещения площадок (`0xB16D60`). Одна пара соответствует одной полосе ширины. При поиске в LOT_LOCATION (`0x82A2B0`) сравниваются уровни и обе координаты с допуском строго менее 0,005. Каждое совпадение исключается из дальнейшей выборки. Если найдены все пары и не осталось старых порталов, число изменений равно нулю и метод возвращает `false`.

На участке `AE66005049690A80` сохранения P01 лестнице `59E7005090AFC0C0` соответствуют две полосы на уровне 0. Ресурс Build/Buy задаёт границы `(14,34)` и `(14.25,32)`; расчёт даёт пары между X=14,876 и X=13,794 при Z=32,5 и 33,5. Эти пары совпадают с сохранёнными порталами 99 и 100. OpenHood распознаёт такое состояние для четырёх штатных ориентаций. Запрос, для которого требуется создать или удалить переходы, остаётся в диагностике до реализации изменения навигационной геометрии.

## Стоимость порталов сохранённого объекта

В TS3W 1.67.2 `RouteManager_SetPortalCost` (VA `0x758110`) находит менеджер участка объекта через интерфейс `0x90566B0E`. Поиск по GUID в списке порталов этого участка (VA `0x62F760`) возвращает все совпадения. Метод записывает переданный `float` в поле стоимости каждого совпадения и возвращает `true`, даже если значение уже совпадало. Пустая выборка или отсутствующий объект дают `false`. OpenHood восстанавливает список из секции порталов LOT_LOCATION. Живой вызов P01 при загрузке DoorSingleSimple передаёт GUID `880F00E0946410B0` и стоимость `1.0`.

## Настройки Steering для автомобиля

В TS3W 1.67.2 четыре вызова обновляют установленный компонент `Steering` (VA `0x74E290`, `0x74E350`, `0x74E310` и `0x758320` для скорости, ускорения, приоритета затухания и звука соответственно). Отсутствующий объект или компонент оставляет мир без изменений. Конструктор `0x957000` задаёт скорость и ускорение 5.0, приоритет 0 и пустую пару звуковых событий. Поток Steering v6 эти параметры не хранит. При загрузке P01 оригинальные `Vehicle.OnStartup` и `Car.OnStartup` передают для `CarPickup2door` скорость 35.0, ускорение 9.0, приоритет 10 и события `veh_start_loop_pickup` и `veh_stop_pickup`.

OpenHood сохраняет параметры на время жизни компонента. `SetRouteSoundSpec` копирует обе строки UTF-16, считая нулевой указатель пустым именем. Регистрация имён сама по себе не запускает воспроизведение. В оригинале автомобильный тип Steering создаёт отдельные `CarBody` (`0xF4DBA07F`) и `CarBrain` (`0x06386DBA`). При создании `CarBody` получает текущие скорость и ускорение в `0x956B01` и звуки в `0x956E10`. Оригинальный `CarRoutingComponent.CreateRoute` устанавливает маску `0x2000F0`. Её флаг `DisablePlanningAsPedestrian` запрещает пешеходное планирование. Автомобильное планирование и исполнение маршрута требуют реализации этих компонентов.
