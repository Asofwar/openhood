# ScriptCore.Route

| Метод | Сигнатура |
| --- | --- |
| Route_CreateRoute | uint32(uint64, uint32) |
| Route_CreateRouteWithSameGoal | uint32(uint32) |
| Route_Clone | uint32(uint32) |
| Route_DestroyRoute | void(uint32) |
| Route_ClearRoutePaths | void(uint32) |
| Route_ResetCurrentPath | void(uint32) |
| Route_SetFollower | void(uint32, uint64) |
| Route_IsPointObstructedBySim | uint64(uint32, Sims3.SimIFace.Vector3) |
| Route_AddPointDestination | bool(uint32, uint32, float32, float32[], Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Route_AddLotDestination | bool(uint32, uint32, float32, float32[], uint64) |
| Route_AddRadialRangeDestination | bool(uint32, uint32, float32, float32[], uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint32, float32, float32, float32, float32, float32, float32) |
| Route_AddSlotArrayDestination | bool(uint32, uint32, float32, uint32, bool, float32[], uint64, uint32[], float32[]) |
| Route_ClearDestinationList | void(uint32) |
| Route_SetValidRooms | void(uint32, uint64, int32[], int32) |
| Route_Plan | Sims3.SimIFace.RoutePlanResult(uint32) |
| Route_PlanFromPoint | Sims3.SimIFace.RoutePlanResult(uint32, float32, float32, float32) |
| Route_GetDestinationObstruction | uint64(uint32) |
| Route_GetObstructionAtPoint | uint64(uint32, float32, float32, float32) |
| Route_GetObstructionAtWorldOrLotPoint | uint64(uint32, float32, float32, float32) |
| Route_FindObstaclesForSimAlongRoute | uint64[](uint64, uint32) |
| Route_IsPointRoutable | bool(uint32, Sims3.SimIFace.Vector3) |
| Route_BeginFollowingRouteAnimationSpec | bool(uint32, Sims3.SimIFace.RouteAnimationSpec, uint32) |
| Route_BeginFollowingRouteAnimationSpecMult | bool(uint32, Sims3.SimIFace.RouteAnimationSpec, uint32[], uint64[], bool, uint32) |
| Route_StopFollowingRoute | bool(uint32, int32) |
| Route_IsActive | bool(uint32) |
| Route_SubstitutePathsFromRoute | bool(uint32, uint32) |
| Route_UpdateRouteAnimationSpec | void(uint32, uint64, Sims3.SimIFace.RouteAnimationSpec) |
| Route_UpdateRouteAnimationSpecMult | void(uint32, uint64, Sims3.SimIFace.RouteAnimationSpec, uint32[], uint64[]) |
| Route_Replan | Sims3.SimIFace.RoutePlanResult(uint32) |
| Route_ReplanFromPosition | Sims3.SimIFace.RoutePlanResult(uint32, Sims3.SimIFace.Vector3) |
| Route_GetNumPaths | uint32(uint32) |
| Route_SmoothenSubPathConnections | void(uint32) |
| Route_SubdividePathsWithSelfIntersections | void(uint32) |
| Route_SelfIntersectionTest | bool(uint32) |
| Route_GetPathData | Sims3.SimIFace.PathData(uint32, uint32) |
| Route_SetPathData | void(uint32, Sims3.SimIFace.PathData&amp;) |
| Route_PopPath | void(uint32) |
| Route_InsertRouteSubPathsAtIndex | void(uint32, uint32, uint32) |
| Route_InsertCustomPathAtIndex | bool(uint32, uint32, float32[]&amp;, bool, bool, uint32) |
| Route_GetPathStartPoint | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathEndPoint | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathStartDirection | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathEndDirection | void(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetPathLength | float32(uint32, uint32) |
| Route_GetRouteLength | float32(uint32) |
| Route_GetNumNodes | uint32(uint32) |
| Route_GetPointAtDistanceOnPathway | void(uint32, float32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, int32&amp;) |
| Route_GetPointAtDistanceOnRoute | void(uint32, float32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, int32&amp;) |
| Route_SetPathEndOrientation | void(uint32, uint32, Sims3.SimIFace.Matrix44) |
| Route_SetLoopStart | void(uint32, int32) |
| Route_IsLoop | bool(uint32) |
| Route_GetEstimatedTravelTime | float32(uint32, uint32, uint64, Sims3.SimIFace.RouteAnimationSpec) |
| Route_GetOption | bool(uint32, int64, bool) |
| Route_SetOption | bool(uint32, int64, bool, bool) |
| Route_SetRouteActionResult | void(uint32, uint32) |
| Route_GetRouteMetaType | uint32(uint32) |
| Route_SetRouteMetaType | void(uint32, uint32) |
| Route_SetLockKeys | void(uint32, uint64[]) |
| Route_AddObjectToIgnoreForRoute | void(uint32, uint64) |
| Route_RemoveObjectToIgnoreForRoute | void(uint32, uint64) |
| Route_ClearObjectToIgnoreForRoute | void(uint32) |
| Route_GetObjectsToIgnoreForRoute | uint64[](uint32) |
| Route_AddObjectToIgnoreForRouteEndTurn | void(uint32, uint64) |
| Route_RemoveObjectToIgnoreForRouteEndTurn | void(uint32, uint64) |
| Route_ClearObjectToIgnoreForRouteEndTurn | void(uint32) |
| Route_GetObjectsToIgnoreForRouteEndTurn | uint64[](uint32) |
| Route_AddObjectToForbiddenPortalList | void(uint32, uint64) |
| Route_RemoveObjectFromForbiddenPortalList | void(uint32, uint64) |
| Route_ClearForbiddenPortalList | void(uint32) |
| Route_SetPreferredPortal | void(uint32, uint64) |
| Route_GetDestPoint | bool(uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetDistanceRemaining | float32(uint32) |
| Route_GetPathDistanceRemaining | float32(uint32, uint32) |
| Route_PlaceSocialFootprint | bool(uint32, uint32, Sims3.SimIFace.Vector3, uint32, uint64) |
| Route_GetNumSegments | uint32(uint32) |
| Route_GetSegmentIdAtIndex | uint32(uint32, uint32) |
| Route_Split | uint32(uint32, uint32) |
| Route_Append | uint32(uint32, uint32, bool) |
| Route_AppendSegment | uint32(uint32, Sims3.SimIFace.Vector3) |
| Route_Replace | void(uint32, uint32, uint32) |
| Route_Merge | void(uint32, uint32, uint32) |
| Route_Truncate | void(uint32, uint32) |
| Route_Tesselate | void(uint32, float32) |
| Route_GetSegmentAtDistanceBeforeEnd | uint32(uint32, float32, bool) |
| Route_CreateSegmentAtDistanceBeforeEndOfRoute | void(uint32, float32) |
| Route_GetSegmentAtDistanceBeforeSegment | uint32(uint32, uint32, float32, bool) |
| Route_GetSegmentStartPoint | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentEndPoint | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentStartDirection | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetSegmentEndDirection | bool(uint32, uint32, Sims3.SimIFace.Vector3&amp;) |
| Route_GetDistanceBetweenSegments | float32(uint32, uint32, uint32) |
| Route_GetLastCompletedSegment | uint32(uint32) |
| Route_GetNumInterestPoints | uint32(uint32) |
| Route_GetInterestPointAtIndex | Sims3.SimIFace.RouteInterestPoint(uint32, uint32) |
| Route_InsertPortalSubPathAtIndex | bool(uint32, uint32, Sims3.SimIFace.ObjectGuid) |
| Route_SetAGS | void(uint32, uint32) |

## Назначение

## Поведение

В Steam 1.67.2 фильтр маршрута версии 5 содержит две маски опций,
GUID текущего участника движения, список ключей замков и список
игнорируемых владельцев. Далее записаны предпочтительный портал и
отдельный список игнорирования при завершении поворота. Порядок полей
проверен по сериализатору фильтра в TS3W.

`Route_SetFollower` за одну операцию заменяет GUID участника движения
в маршруте и его фильтре. Служба принимает все 64 бита, включая ноль,
без поиска объекта в мире. Если служба маршрутов недоступна или дескриптор
неизвестен, вызов ничего не меняет. Второй объект маршрута, текущий путь,
его тип, маски опций и списки фильтра сохраняются.

При создании маршрута оба поля получают исходный GUID. Первое изменение
целей берёт GUID участника на этот момент. Если список целей уже существует,
смена участника оставляет в нём прежний GUID, в том числе у общего списка.

Штатный `Route_SetLockKeys` заменяет весь список.
Порядок элементов, повторы и нули сохраняются. Пустой массив и null
очищают список. В сравнении ключ 0 всегда даёт отрицательный результат.
Ключ, совпавший с ненулевым GUID участника движения, подходит даже при
пустом списке. Для планирования маршрута игра создаёт копию фильтра,
сортирует ключи и удаляет повторы при копировании.

Фильтр лежит в маршруте по смещению `+0x158`. Сериализатор пишет список
ключей замков из `+0xC`, затем список игнорируемых владельцев из `+0x38`, а
после портала список для завершения поворота из `+0x48`.
`Route_ClearObjectToIgnoreForRoute` очищает список `+0x38`.
`Route_AddObjectToIgnoreForRoute` добавляет GUID в конец
списка, только если его там ещё нет. Затем обе функции передают новый фильтр
присоединённым к маршруту объектам из списка `+0xE0`. У маршрутов,
загруженных из сохранения, OpenHood таких объектов не держит. Неизвестный
дескриптор маршрута обе функции молча пропускают. `RabbitHole.OnLoad` так
пересобирает список игнорирования у активных входных маршрутов: очищает его и
добавляет следы всех слотов входа.

Список запрещённых порталов лежит в фильтре по смещению `+0x68`.
Сериализатор фильтра его не пишет, поэтому у загруженного маршрута список
пуст. `Route_ClearForbiddenPortalList` очищает его.
`Route_AddObjectToForbiddenPortalList` добавляет GUID в
конец, только если его там ещё нет. Список передаётся поиску (см. «Планировщик: интерфейс
поиска»). Поиск получает свой экземпляр фильтра. Изменения списка между
перепланированиями видны при следующем вызове, порядок исходного списка
при этом сохраняется.

Все три конструктора маршрута обнуляют метатип (`+0x1F0`).
В сохранение он не попадает.
`Route_SetRouteMetaType` записывает его,
`Route_GetRouteMetaType` читает. Для неизвестного
дескриптора чтение возвращает 0, а запись пропускается.

## Создание маршрута и списка целей

Поведение проверено статически по объявлениям ScriptCore и обработчикам
маршрутов в локальной Steam 1.67.2. При нулевом GUID участника движения
`Route_CreateRoute` возвращает ноль. Иначе служба запоминает GUID и
записывает переданные флаги возраста, пола и вида в тип пути. Объект
можно разрешить по GUID позже. Новый маршрут неактивен, маски опций
равны нулю, пути и список целей пока отсутствуют.

Первое изменение целей, включая `Route_ClearDestinationList`, создаёт
список с GUID участника движения, нулевым участком, пустым набором комнат
и режимом проверки 2. Поэтому отсутствие списка и пустой список дают
разные входные данные для планирования. Очистка удаляет только назначения.
Если маршруты из сохранения ссылаются на один список, изменения видны всем
его владельцам.

`Route_AddLotDestination` добавляет GUID участка, а
`Route_AddPointDestination` сохраняет точку и заданное направление.
`Route_AddRadialRangeDestination` принимает объект, центр и ось конуса,
предпочтение поворота, угол, шаг, минимальный, максимальный и
предпочтительный радиусы, смещение проверки по высоте. Когда известна
поза объекта, служба переводит центр и ось в его локальную систему.
Для центра она отдельно поворачивает мировую точку и начало координат
объекта, затем вычитает второе из первого. Для оси достаточно обратного
поворота. Без позы сохраняются исходные значения.

`Route_AddSlotArrayDestination` добавляет одно назначение со списком
хешей слотов объекта. При `null` или пустом списке хешей метод возвращает
`false` до создания списка целей. В остальных случаях сохраняются GUID
текущего участника движения, GUID владельца слотов, маска возраста, пола
и вида для привязки к порталу и флаг самой привязки. GUID участника
берётся из маршрута в момент добавления. Он может отличаться от GUID
в общем списке целей.

Каждый хеш сохраняет исходное место, включая нулевые значения и повторы.
При равной длине массивов каждому хешу соответствует вес из той же позиции.
Если массив весов слотов отсутствует или имеет другую длину, все слоты
получают вес 1. Отдельный массив весов функций оценки относится ко всему
назначению. Адаптер Mono передаёт все три массива с длиной перед данными
и сохраняет все 32 бита каждого хеша.

Все четыре операции добавляют назначения в порядке вызовов, сохраняя
повторы, метку и общий вес. В семь каналов оценки попадают первые семь
значений массива, недостающие значения равны нулю. При неизвестном
дескрипторе операция возвращает `false`.

`Route_SetValidRooms` заменяет участок и список знаковых номеров комнат.
При непустом массиве последний аргумент задаёт режим проверки. Пустой
массив и `null` снимают ограничение по комнатам, сохраняя прежний режим.
Адаптер Mono передаёт длину каждого массива перед его содержимым.

В OpenHood свежий маршрут получает дескриптор из общего реестра с
восстановленными маршрутами. Слоты для новых маршрутов находятся за
пределами таблицы сохранения. Удаление освобождает слот и связанные с
ним ограничения поиска. Следующий маршрут получает новый дескриптор.

## Перепланирование

`Route_Plan(дескриптор)`, `Route_PlanFromPoint(дескриптор, x, y, z)`,
`Route_ReplanFromPosition(дескриптор, точка)` и `Route_Replan(дескриптор)`
ищут маршрут по дескриптору. При отсутствии менеджера или маршрута
OpenHood возвращает код 2 и обнуляет остальные поля. Штатный код в таком
ответе оставляет поле `mDestinationTag` незаполненным. Неизвестный
дескриптор OpenHood дополнительно записывает как неподдержанный вызов,
поскольку маршрут мог остаться невосстановленным. На время поиска игра
блокирует найденный маршрут.

`Route_Plan` и `Route_PlanFromPoint` оставляют счётчик перепланирований без
изменений. `Route_Replan` и `Route_ReplanFromPosition` увеличивают его на 1
ещё до проверки начальной точки.

Стартовая запись занимает 64 байта: позиция `+0x00`, желаемое направление
`+0x10` (ноль — без предпочтения), вес `+0x20` (всегда 1.0), уровень `+0x24`,
хеш стартового слота `+0x28` (0 у точечного старта) и нули до конца.

`Route_PlanFromPoint` получает три отдельные координаты `float32`.
Он сохраняет X и Z, а Y заменяет [высотой маршрута](RouteHeight.md).
Вне участка запрос берёт уровень 0 и учитывает мосты и воду. На участке
исходная высота определяет [ближайший этаж с проверкой пола](RouteSearch.md#мир-поиска).
Отрицательный этаж сохраняется в подвале или бассейне. В остальных
случаях отрицательный этаж заменяется нулевым. В подвале и на исходном
нулевом этаже участка для ныряния запрос берёт высоту пола. Во всех
остальных случаях он берёт высоту поверхности с учётом мостов и воды.

`Route_ReplanFromPosition` получает точку без изменения Y. Для обоих вызовов
с явным стартом уровень маршрута определяется по итоговой точке. Вне
участка он равен 0, в бассейне берётся уровень пола, на остальной части
участка выбирается ближайший уровень без проверки плитки.

Если в дополнительном наборе настроек стоит `UseFollowerStartOrientation` (`0x200`) или
`UseOppositeOfFollowerStartOrientation` (`0x400`), игра ищет
следующий за маршрутом объект по GUID `+0x40`. Если его нет, внутренний
запрос направления возвращает 5. Планирование с явной точкой всё равно
продолжается, начальное направление остаётся нулевым. Иначе берётся
мировая позиция объекта и ось Z его матрицы. При
`0x200` как есть, при `0x400` с обратным знаком (`0x200` проверяется
первым). Направление попадает в старт, только если каждая из координат X, Y и
Z итоговой точки отличается от позиции объекта не больше чем на 2⁻¹⁶.
NaN в разнице снимает совпадение.

`Route_Plan` и `Route_Replan` берут старт у самого объекта. При его отсутствии возвращается
код 5, ядро не вызывается и прежний путь сохраняется. Иначе берутся позиция
и уровень объекта, а также направление по тем же настройкам без проверки
совпадения координат.

При любом исходе ядро поиска сначала сбрасывает состояние. Оно
освобождает подпути списка, снимает текущий подпуть и размыкает цикл,
обнуляет длину `+0xA4`, поле `+0xA8`, флаги конца `+0x140`/`+0x141` и второе
64-битное поле объекта `+0x48` (второй элемент `object_fields` сохранения).
Затем результат получает код 2. Нет цели `+0x144` — ответ 2. Пустой список
назначений цели — код 10, поиск не вызывается.

Настройки переводятся так. `BlockedByPeople` (`4`) записывается в байт цели
`+0x48`. Тип пути `+0x3C` берётся из первой подходящей строки: основные
`RouteAsFlier` → `0x800`, `RouteAsSimWalkingDog` → `0x900`,
`RouteAsSimWalkingLittleDog` → `0xA00`, `RouteAsSimLeadingHorse` → `0xB00`,
дополнительная `RouteAsShark` (`0x20`) → `0x4400`. Если ни одна не стоит,
тип остаётся прежним. У загруженного маршрута он изначально равен нулю,
у созданного через `Route_CreateRoute` его задают переданные флаги
возраста, пола и вида.

После поиска целей (см. ниже) ядро проверяет ответ. Отказ подготовки старта
возвращается своим кодом. Когда ни одно назначение не дало принятой точки,
а записанный при проверке блокирующий объект имеет мировую трансформацию,
сразу возвращается код 16, GUID этого объекта, тип 3 и его мировая позиция.
Счётчики и длина остаются нулевыми. Пустой список после фильтра даёт код 18
(`FailedBecauseDestinationPortalLocked`), если первый отклонённый кандидат
помечен закрытым порталом (`+0x30 == 1`), иначе код 10. Кандидат, у которого
X и Z равны нулю с допуском 2⁻¹⁶, даёт код 10. В этих случаях счётчики
результата остаются нулевыми.

Иначе в результат записываются число сгенерированных точек, длина списка
принятых и длина списка отклонённых (смещения 56, 60, 64), и вызывается
построение пути. Новые подпути занимают список `+0xE0` при любом исходе.
Успех без запасного старта даёт код 1. Хеш слота выбранного старта идёт в
смещение 4, тег кандидата `+0x2C` — в 8, хеш слота кандидата `+0x28` — в 12,
позиция кандидата — в 16..28, длина пути `+0xA4` — в 28. Конец маршрута
`+0x100..+0x13F` получает позицию кандидата. Если направление кандидата не
нулевое, его Y обнуляется, вектор нормируется и становится осью вперёд,
`+0x140` и `+0x141` получают 1. При нулевом направлении ставится только
`+0x141`.

В маршруте сохраняется полная длина. Для исполнителя с известной позицией
остаток рассчитывается сразу после планирования. Из полной длины вычитается
расстояние до проекции позиции исполнителя на первый подпуть. Если он стоит
на первом узле, остаётся вся длина. Последующие уведомления записывают
обновлённое значение в то же поле, которое читает `Route_GetDistanceRemaining`.

Неуспех или успех от запасного старта оставляет код 2. Если подпути есть,
обработчик неудачи заменяет код и поля блокирующего объекта (смещения 32..56) по
состоянию первого подпути.

## Подпути, цикл и результат действия

`Route_GetNumPaths` считает все подпути, включая пустые и пройденные.
`Route_SetLoopStart` принимает знаковый индекс от нуля. Если подпуть
с таким индексом существует, последний подпуть замыкается на него и
`Route_IsLoop` возвращает `true`. Отрицательный индекс или выход за конец
списка размыкает цикл. Само движение по пути цикла не создаёт.

`Route_SetRouteActionResult` сохраняет переданное 32-битное значение
у конкретного маршрута. Оно изначально равно нулю и хранится отдельно
от метатипа и результата поиска. Для отсутствующего маршрута обе операции
записи пропускаются, число подпутей равно нулю, признак цикла равен `false`.

## Конечная точка и остановка

`Route_GetDestPoint(дескриптор, ref точка)`
для неизвестного маршрута отвечает false и не пишет точку. Иначе берёт
текущий подпуть для цикла или первый подпуть для обычного маршрута.
Пока подпуть действителен (vslot `0x128`), в выход пишется его конечная
точка, и обход переходит к следующему (vslot `0x7C`). Ответ — true, если
записан хотя бы один подпуть. После неудачного планирования без подпутей и у
маршрута, который ни разу не планировался, ответ false. OpenHood считает
подпуть действительным, если у него есть точки.

`Route_StopFollowingRoute(дескриптор, режим)`
для неизвестного маршрута отвечает false. Иначе ищет объект `+0x40` и его
компонент маршрутизации. Если компонент сейчас ведёт маршрут, он
ставит запрос на остановку и отвечает true. Из нескольких запросов
до обработки сохраняется режим с меньшим знаковым значением. У нового
состояния это 2, у запроса 0 аварийная остановка, 1 жёсткая, 2 мягкая.
Сам запрос сохраняет активность и текущий подпуть до обработки движения.
Во всех остальных случаях флаг активности `+0x60` (`Route_IsActive`)
сбрасывается и ответ false. Восстановленный маршрут и успешный план сами
по себе не запускают движение. Сведения о режиме и явном старте проверены
локальным анализом нативного API Steam 1.67.2.

## Планировщик: интерфейс поиска

Рамка находится в `crates/scriptcore/src/route_plan/mod.rs`. Поиск
реализует трейт `RouteSearch`:

```rust
pub(crate) trait RouteSearch {
    fn start_level(&mut self, follower: Option<u64>, position: [f32; 3])
        -> Result<i32, Unsupported>;
    fn find_goals(&mut self, request: &SearchRequest<'_>) -> Result<GoalSearch, Unsupported>;
    fn plan_path(&mut self, request: &SearchRequest<'_>, accepted: &[GoalCandidate])
        -> Result<PathPlan, Unsupported>;
}
```

`start_level` определяет уровень точки (`follower == None`) или объекта.
`find_goals` собирает кандидатов, выставляет флаги по составу целей
и [фильтрует кандидатов](RouteSearch.md). Запрос `SearchRequest` содержит GUID объекта, стартовые записи,
цель, тип пути, оба набора настроек, байт `BlockedByPeople`, фильтр
маршрута и список запрещённых порталов. Ответ `GoalSearch::Rejected` несёт
код отказа подготовки старта (при коде 2 без запасного списка поиск сам
отвечает 10). `GoalSearch::Found` несёт число сгенерированных точек, принятых
кандидатов (позиция, направление, хеш слота, тег), отклонённых кандидатов
(признак закрытого портала) и признак запасного старта. Признак ставится,
когда подготовка вернула 2 и непустой запасной список.

`plan_path` строит путь и вызывается только с непустым списком
принятых кандидатов. Ответ `PathPlan` содержит итог планировщика, индексы
выбранных старта и кандидата, подпути в мировых точках, длину пути и
необязательные данные неудачи по статусу подпути (код, GUID и тип блокирующего
объекта, его позиция). `Err(Unsupported)` означает, что поиск не может
ответить как TS3W. Тогда натив записывается как неподдержанный и
возвращает код 2.

Все три входа используют `TsRouteSearch` и состояние мира активного читателя.
Неизменяемые данные участков, порталов и сеток читаются из пакета один
раз на читателя. Объекты и фильтр берутся на момент запроса. У каждого
вызова своё состояние ошибки. Ошибка запроса без явного результата
проверяется после генерации, фильтра и построения пути. Отсутствующий
подпуть при заявленном успехе считается неподдержанным ответом.
`Route_GetPathStartPoint` принимает индекс любого опубликованного подпути.

### Управляемая проверка порталов

Обработчик события блокировки портала может сам запросить сведения
у читателя сохранения. Поэтому перед обращением к нему поиск сохраняет
аргументы и освобождает читателя. После ответа поиск проходит те же шаги
с исходным состоянием маршрута, генератора и таймера задания. Для уже
пройденной части он использует последовательность полученных ответов.
Направление перехода и начальная блокировка входят в каждый запрос.
Если последовательность изменилась либо скрипты успели запустить другой
план, частичный путь не публикуется. При недоступном обработчике вызов
попадает в счётчик неподдержанных. Успешный ответ вне диапазона 1–3
отключает повторные проверки участка до следующей установки флага.

## Диагностика сохранённых маршрутов

С `OPENHOOD_ROUTE_TRACE=1` в stderr попадают записи `ROUTE_CALL` о поиске
пути и сводка `ROUTE_SLOT` по каждому сохранённому маршруту,
включая слоты, у которых не было вызовов. Номер слота — индекс в NOBJ.
Штатный код 2 и неподдержанный вызов с тем же результатом различает
поле `unsupported`. При ошибке поле `stage` называет этап поиска.
У каждого слота указаны обе маски настроек, исходный и вычисленный
типы пути. В списке `destinations` после вида цели стоят идентификатор
участка или объекта, угол конуса либо хэши слотов. Число после косой
черты обозначает длину вектора весов оценки.

Для незапрошенных слотов режим `OPENHOOD_ROUTE_TRACE=probe` дополнительно
проверяет старт от объекта и выводит отдельные строки `ROUTE_PROBE`.
В такой проверке свой экземпляр состояния плана и генератора. Её ответ
не передаётся скриптам и не влияет на счётчики. Обращения к управляемым
обработчикам в этом режиме разрешены только настоящим вызовам игры.
По умолчанию диагностика выключена.

Связь с графом мира, подготовка участков, разбиение пути и проверка
отказов описаны в [планировщике сохранённого маршрута](SavedRoutePlanner.md).
