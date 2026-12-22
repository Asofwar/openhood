# ScriptCore.World

Выбор [точек выхода к берегу](WorldShoreline.md) учитывает водоём, маршрут и уровни участка.

Выбор входной двери, соседние комнаты, список комнат этажа и состав сведений о комнате описаны в [запросах о комнатах](WorldRooms.md).

Для размещения объекта доступны [проверка заданной точки и поворота](WorldPlacementPQI.md)
и [поиск подходящего места](WorldPlacement.md).

[Стоимость участка и изменения в редакторе](WorldLotWorth.md) описывают
расчёт с мебелью и без неё, плавучие участки и передачу данных объектов.

## Подсветка настроения

В версии PC 1.67.2 `MoodManager` передаёт в `World_UpdateMoodStateImpl`
номер игрока, видимость индикатора, цвет RGB и настроение. Получатель
один для всех игроков. Он управляет подсветкой совместимых устройств Mad Catz.
Цвет модели над персонажем и цвет её эффекта задаются отдельными вызовами.

Отрицательный красный компонент оставляет текущий режим и яркость.
При обычном цвете первым проверяется синий компонент. Если он превышает
90 % среднего красного и зелёного, зелёная лампа горит на полной мощности.
Иначе выбор зависит от соотношения двух каналов.

| Условие | Режим и яркость |
| --- | --- |
| Красный больше удвоенного зелёного | Красный, от 128 при настроении −70 до 255 при −100 |
| Зелёный больше удвоенного красного | Зелёный, от 128 при настроении −30 до 255 при 100 |
| Остальные цвета | Оба канала, 128 |

Внутри диапазона яркость линейно растёт от половины до полной мощности.
Дробная часть отбрасывается. За границами остаётся ближайшее крайнее значение.
Скрытие через `PlumbBob` обнуляет яркость после выбора режима. Последующее
появление без нового цвета сохраняет нулевую яркость.

При подключении окна мира начальное состояние зелёного канала погашено.
Повтор той же пары режима и яркости не создаёт новой команды. Если устройства
нет, состояние сохраняется. При подключении устройства следующий кадр передаёт
актуальную пару всем доступным получателям. Закрытие окна возвращает управление
подсветкой устройствам и снимает подписку на изменения их состава.

## Фотография для воспоминания

`World_CapturePhoto` принимает стиль, последовательность `ObjectGuid` для
кадра и делегат, результат которого читает текущая задача. В сохранённой игре
`LifeEventManager` вызывает этот метод для воспоминания на активном участке.
Проверенный путь использует обычный стиль (0). Остальные стили требуют
отдельных фильтров и не подменяются обычным кадром.

Мост проверяет тип входного массива. Каждый объект передаётся целиком,
включая старшие 32 бита. Порядок, повторы и пустой список сохраняются.
Пока рендерер готовит [отдельный кадр](WorldPhotoView.md), вызывающий
работник уступает исполнение. Он сохраняет исходный стек вызова Mono.
Графический поток не обращается к делегату. Буфер RGBA8 принадлежит
вызывающей стороне и перестаёт быть доступен рендереру после возврата.

После повторного получения разрешения та же задача публикует
[ресурс снимка](PhotoResource.md) в своём мире. Делегат получает номер
задачи, упакованное значение `ResourceKey`, признак типа 135 и выключенный
флаг сброса. Ключ передаётся через конструктор в порядке `instance`,
`type`, `group`. Отмена во время рендера исключает публикацию от имени
уже снятой задачи. Если получить снимок не удалось, задача получает
нулевой ключ, а диагностика сохраняет причину ошибки.

TS3W ставит запрос в очередь съёмки и останавливает задачу до результата.
Участка в запросе нет: каждый идентификатор ищется среди объектов всего мира,
а в кадр попадает весь мир. Если запрос поставить не удалось или кадр не был
снят, задача получает пустой ключ, и событие остаётся без снимка. Это
собственный ответ игры «снимка нет».

`LifeEventManager` просит снимок, только когда сим находится на активном
участке. Активный участок скрипты выбирают по точке, на которую смотрит
камера, поэтому он не обязан совпадать со стартовым участком окна. Мир вне
участков активным не бывает, и такой съёмки скрипты не просят. OpenHood
запоминает активный участок в момент запроса и снимает его. Если активного
участка нет или его нет в сохранённом мире, вызов отказывает и называет участок.

Модель сима, только что пришедшего на участок, появляется на одном
из следующих кадров. Запрос без единой модели участников ждёт её не дольше
300 отрисованных живых кадров. Задача всё это время остаётся приостановленной,
остальные задачи идут. Срок — запас OpenHood, а не величина TS3W: наблюдалась
задержка в один кадр, а при ускоренной игре 300 кадров могут занять десятки
игровых минут. Запрос с другим стилем или без участников не ждёт: кадры ему
не помогут.

Участок, которого нет в окне, рисуется вне экрана перед живым кадром, не
больше одного такого участка за кадр. Съёмка идёт, когда модели участка
загружены, но не позже 16-го кадра с появившимся участником: TS3W тоже после
16 попыток снимает то, что успело загрузиться. Пока участок грузится, а
участника ещё нет, ожидание длится до 1800 кадров; если всё загружено, а
участника нет, — 16 кадров. На проверенном сохранении участок открывается за
0,3–13,5 с (медиана 2,3 с), и игра в это время стоит. Лишний кадр обычно
занимает 0,5–16 мс, самый долгий — до 0,1 с. Участок на 200–300 предметов
грузится дольше 12 с, а за первые 16 кадров получает 4–36 предметов, поэтому
первый снимок на таком участке выходит полупустым. После последнего снимка
участок остаётся открытым ещё 3600 кадров, чтобы следующее воспоминание на нём
не открывало его заново. Так хранится не больше одного участка. Участок,
подробную модель которого просили скрипты, выгружают они сами. Ошибка или
паника при рисовании такого участка отказывает его снимкам и не затрагивает
окно.

Общественные участки так открываются только ради снимка. Подробную модель и
миниатюру такого участка рендерер отказывается строить: их открытие тоже
останавливало бы игру.

Когда участник так и не появился, причину определяет состояние мира, и она
попадает в строку журнала:

- **Скрипты скрыли или удалили участников.** Задача получает пустой ключ, вызов
  нереализованным не считается, печатается `PHOTO_NONE` с проверкой `hidden`.
  Число таких снимков стоит в последней строке сеанса и в поле
  `photos_without_picture` файла замера. TS3W скрытого сима всё же снял бы: он
  наводит камеру по габаритам и не проверяет видимость. OpenHood такого кадра
  не строит, и это его замена готовому ответу игры «снимка нет».
- **Участник ушёл с участка**, пока снимок ждал: в другое место или за пределы участков.
  Ответ тот же, проверка в строке `PHOTO_NONE` — `left_lot`, счётчик общий со скрытыми.
- **Участник видим, но модели нет**: она ещё собирается, не собралась, не
  загрузилась или не попала на снимаемый участок. Это недоработка OpenHood.
  Задача тоже получает пустой ключ, и обычный сеанс идёт дальше даже без
  `OPENHOOD_LIVE_CONTINUE`, но печатается отказ `PHOTO_FAIL` с проверкой
  `wait_expired`. У таких отказов свой счётчик: он стоит в последней строке
  сеанса и в поле `photos_missed` файла замера. Замер P01 с ненулевым
  счётчиком недействителен: файлы записываются, причина стоит в поле `invalid`.
  Сюда же относится объект, которого в мире OpenHood не было уже в момент запроса. Так же отказывает запрос об одном участке.

Другой исход — кадры прекратились: кадр не удалось отрисовать либо сцена
отключается. Ответ нельзя откладывать, потому что ожидающая задача держит
регистрацию съёмки, которой дожидается отключение сцены. После начала
отключения запросы больше не ждут. Задача получает нулевой ключ, а вызов
считается нереализованным.

Если модель есть только у части участников, снимок делается сразу без
остальных, а в stderr печатается строка `Photo frames … of … subjects`.
Идентификатор участка модели не имеет никогда, поэтому ждать всех нельзя,
а признака «участник — сим» у сцены нет.

Скрипт при отказе получает пустой ключ, поэтому каждый отказ всегда печатает
в stderr строку `PHOTO_FAIL` (для `hidden` — `PHOTO_NONE`) с проверкой,
стилем и идентификаторами участников:
`subject_array` (массив не `ObjectGuid[]`), `result_sink` (мост результата
не подключён), `null_callback`, `no_task` (вызов вне задачи), `wait_expired`
и `wait_aborted` (ожидание модели), `render` (остальные ошибки сцены),
`store` с текстом ошибки, `deliver` с кодом моста. Причину отказа сцены
называет предшествующая строка `Photo capture failed`: для ожидания в ней
снимаемый участок и каждый участник без модели с объяснением (участок не
загружен, модели нет, актёр не нарисован). Если луч камеры не смог учесть
тело постороннего сима, строка `Cannot trace photo rays` называет его
идентификатор и флаги внешности.

## Видимость объекта и его дочерних привязок

`World_ObjectResetParentVisibilityFlags` проверяет VisualState и Transform
указанного объекта. Если одного из них нет, вызов ничего не меняет.
Без родителя или без VisualState у родителя объекту разрешено отображение
со стороны родителя. Иначе проверяется непосредственный родитель. Для
разрешения у него должны быть установлены все биты маски `0x39`.

Вызов обновляет только бит `0x10` у дочернего объекта. Если он уже верен,
повторной рассылки нет. Изменение передаёт через Slots новое общее
разрешение всем прямым привязкам, включая привязки к костям. У каждой из
них действуют те же правила. При смене родителя меняется источник флага,
при отсоединении разрешение восстанавливается. Собственное скрытие ребёнка
сохраняется в обоих случаях.

Для модели и эффекта сцена дополнительно проверяет бит `0x800` самого объекта.
На видимость дочерних объектов этот бит не влияет. Загрузчик VisualState
версии 8 сохраняет биты `0x1`, `0x10` и `0x800`, устанавливает `0x8` и
`0x20`. В новом компоненте все пять установлены. Изменение поступает
в очередь сцены. Скрытый эффект Swarm продолжает обновлять эмиттеры.
Его спрайты и модели частиц не попадают в кадр. Когда родитель снова
виден, ещё живые частицы появляются без повторного запуска эффекта.
Пространственные запросы учитывают собственный бит `0x1`.

`World_ObjectSetHiddenFlags` управляет двумя независимыми компонентами.
Биты аргумента `0x1` и `0x4` скрывают объект через VisualState. Бит
`0x2` снимает регистрацию Footprint. Снятый контур исключается из
проверок зарегистрированных препятствий. Повторная регистрация возвращает
сохранённые контуры. Если объект несёт сим, его контур остаётся исключённым.
`World_ObjectGetHiddenFlags` возвращает `0x1` за собственное скрытие и
`0x2` за снятую регистрацию. Отсутствующий компонент даёт ноль для своего
бита. Скрытие родителем в результат не входит.

## Царапины на модели

`World_ScratchObjectImpl(guid, enabled)` принимает 64-битный идентификатор
объекта и однобайтовый флаг. Если у объекта есть VisualState, событие
`0x29` передаёт в очередь сцены GUID и признак ненулевого флага.
При отсутствии объекта или VisualState вызов ничего не меняет.
Сообщение без модели-получателя также не имеет эффекта.

При обработке сообщения сцена включает единственный слой
`ScratchFixupLOD` (`0x0BD673A6`) или снимает его. Каждый вызов обновляет
привязки модели, включая повторное включение и повторное снятие.
Дочерние объекты и выбор материала MTST сохраняют своё состояние.
Сброс обычных визуальных эффектов через `World_ObjectSetVisualOverride`
оставляет царапины на месте.

Слой задаёт одну пару текстур для всех уровней детализации. Он добавляет
отсутствующий параметр и заменяет существующую текстуру при совпадении
типа ресурса. Снятие слоя возвращает исходные параметры материала.

| Параметр | Ключ DDS из установленного каталога |
| --- | --- |
| `DirtOverlay` (`48372E62`) | `00B2D882:00000000:338F4F11DED11442` |
| `OverlaySpec` (`31FD8F0A`) | `00B2D882:00000000:338F4F11DED11455` |

`oh_saved_visit_object_overlays_v1` передаёт полный снимок после
доставки сообщений. Один GUID встречается в двух видах записей.
Запись с нулевым типом LOD содержит обе ссылки активного слоя царапин.
Её отсутствие снимает слой. Записи с ненулевым типом LOD дают исходные
наложения выбранного варианта MTST каждой группы. Нулевой тип текстуры
означает, что у варианта такого наложения нет. Если для группы вообще
нет записи, она использует основной MATD. Так при снятии царапин
восстанавливается материал, действующий на момент снятия.

## Визуальное состояние пикапа

В сохранении Aurora Skies `CarPickup2door` с GUID `880F00E084405650`
привязан к `880F00E0844054F0`. Дочерних объектов у него нет. Установка
разрешает его OBJD `319E4F1D:00000000:0000000000000576`; каталог допускает
снег. Его сохранённый VisualState содержит нулевой хеш геометрии и белый ARGB.
В PostLoad игра вызывает три операции в следующем порядке.

| Операция TS3W Steam 1.67.2 | Действие |
| --- | --- |
| `World_ObjectPropagateFade(guid,1)` | Изменяет бит `400` в VisualState. При изменении событие `1E` переходит в сообщение сцены `07A02860`. Обработчик сообщения находит модель по GUID и меняет флаг распространения затухания. |
| `World_ObjectRemoveVisualOverride(guid,8)` | При наличии VisualState возвращает единицу. Событие `24` передаёт селектор слоя и признак удаления. Обработчик удаления слоя в сцене удаляет свойство `0D646E03` и обновляет привязки материалов. |
| `World_SetObjectSnowImpl(guid,0)` | Устанавливает блокирующий бит причины 2. Загрузчик VisualState читает причину 3 из бита 13 вторичных флагов OBJD. У объекта без OBJD (эффект, OBJK, нет ключа каталога) этого бита нет, и причина 3 остаётся загруженной. Привязка к родителю переносит его итоговый запрет в причину 1. При переходе суммарного запрета сцена Seasons обновляет свойства `7BFEF7DB` и `38DD71A4`. Компоненты Sim и Effect исключены из рассылки. |

OpenHood применяет изменения к состоянию модели, включая выборочное удаление
указанного слоя. Удаление слоя 9 сохраняет диагностику.

Флаг распространения затухания TS3W хранит только в VisualState самого
объекта. Сообщение сцены несёт биты
`200` и `400` этого объекта, а к дочерним привязкам затухание применяет
сцена. Поэтому вызов у объекта с детьми меняет только его флаг.

`World_ObjectSetNeverFade(guid, флаг)` устроен так же. При
наличии VisualState он переключает в нём бит `200`. Событие
`1E` порождает то же сообщение сцены: бит `200` даёт в нём значение 1, бит
`400` значение 2. Обработчик сцены хранит у модели
распространение затухания в бите `10`, а запрет затухания в бите `20` байта
`+0x208`. При смене запрета сцена пересчитывает прозрачность модели. Загрузчик
VisualState маской `FFE8991B` сбрасывает оба бита, поэтому после загрузки они
равны нулю. OpenHood хранит флаг в VisualState и состоянии отрисовки модели.
Вызов для объекта без VisualState ничего не меняет.

`World_ObjectSetCurrentLotFlag` обновляет признак текущего участка
отдельного объекта. Смена бита повторно отправляет состояние видимости в
сцену. `World_ObjectSetDoNotDrawModel` меняет собственный флаг отрисовки
модели. В обоих случаях логическое значение задаёт младший байт аргумента.
Запрет отрисовки действует после обработки очереди, сохраняет доступность
для запросов и не распространяется на присоединённые эффекты и модели.
Для уже загруженной геометрии список исключений передаётся в основной вид
участка и в вид внешнего освещения при каждом кадре.

`World_WallExistsBetweenImpl(участок, LotLocation, LotLocation)`
ищет участок по идентификатору. Без участка ответ false. Затем он
проводит отрезок между центрами клеток (x + 0.5, z + 0.5) и проверяет стены
пятого из шести графов стен участка. Загрузчик читает его из
ресурса `312E7545` с группой `2E7B1E`. Проверка пересечения учитывает только
стены, у которых первая вершина лежит на уровне первой клетки. Сначала
сравниваются ограничивающие прямоугольники с включёнными границами. Затем
концы стены должны лежать по разные стороны прямой запроса или на ней, а оба
конца запроса строго по разные стороны прямой стены. `StaircaseSpiral` так
выбирает выход для больших собак.

### Видимость объекта и выбор тела при движении

По результатам локальной проверки TS3W версии 1.67.2
`World_IsObjectOnScreenImpl(guid)` возвращает false, если нет активного
вида, объекта или компонента Transform. Во время `InitObjects` камера ещё
не установлена. Положение применяет `Camera.RestorePersistedState` после
загрузки объектов. В P01 ранний запрос приходит от Sim `880F00E09466D5A0`
(#12599).

Без компонента Model у объекта единичная сфера в мировой позиции Transform.
С Model к позиции прибавляется середина ограничивающего параллелепипеда
модели. Радиус равен длине вектора полуразмеров, отрицательные полуразмеры
обнуляются по каждой оси. Для Model с пустым ключом действуют исходные
границы компонента. Если заданный ресурс недоступен или цепочка размещения
не разрешена, запрос отмечается как неподдержанный. Для каждой из шести
нормированных плоскостей к скалярному произведению внутренней нормали
и центра прибавляется радиус. Касание плоскости считается пересечением.
Преграды между камерой и объектом здесь не проверяются.

При выборе тела для движения радиус умножается на три. Флаг Location
`0x1000` требует перед вычислением центра перевести позицию из системы
координат участка в мировую. Сфера исключается при радиусе меньше 0,01
или при отношении расстояния от глаза до центра к радиусу больше 100.
Остальные сферы проходят ту же проверку плоскостей. Этот расчёт использует
камеру симуляции даже при ручном управлении окном.

OpenHood использует положение и цель активного контроллера, горизонтальный
угол обзора 45°, разрешение из `Options.ini` и настройку `DrawDistance`
из профиля игрока или стандартных параметров `DeviceConfig.log`. Расстояния
отсечения обычного вида интерполируются по приближению камеры согласно
`GraphicsRules.sgr`. В режиме карты используется отдельная пара
`ClipPlaneMapViewDistances`. Если требуемый профиль не читается, результат
проверки плоскостей остаётся неподдержанным. В текущем хосте зарегистрирована
одна камера симуляции. Дополнительных видов других контроллеров у него нет.

В интерактивном окне при ручном движении камеры или слежении клавишей F
проверки видимости на экране используют шесть плоскостей отображаемого
кадра. Окно переводит их из координат участка в мировые с учётом поворота
и начала координат, затем передаёт вместе с позой видимой камеры через
`openhood_set_manual_camera_v2`. Поза определяет [ответы о текущей
камере](CameraController.md#текущая-цель). Основной контроллер сохраняет
собственное положение, цель и режим карты. Ранний интерфейс
`openhood_set_manual_camera_v1` принимает только плоскости.
При возврате клавишей Home, потере цели слежения или закрытии окна
проверки снова используют текущий вид контроллера. При профильном запуске
с заданным числом тактов передача ручного вида отключена.

Снег дочерним объектам передаётся явно. Если меняется суммарный запрет
(маска `1E0000`), обработчик снега обходит объекты в слотах и
ставит каждому с VisualState причину 1 по новому суммарному запрету
родителя. Изменение запрета ребёнка рекурсивно доходит до
его детей. Объекты с компонентом Sim или Effect не рассылают ни сообщений
сцены, ни изменений детям. OpenHood перед передачей восстанавливает у
ребёнка причину 3 из его OBJD. Прогон реального сохранения прошёл пикап и достиг
гаражных ворот (объект №307). Сравнение изображений не проводилось.

## События о месте объекта

`GameObject.LotCurrent`, этаж и комнату скрипты узнают только из двух событий.
Нативные запросы (`Objects_GetLocation`, `Objects_GetLotId`) их не обновляют.

`OnObjectLotUpdate` (17) передаёт объект, участок, этаж и комнату в тех же
значениях, что `Objects_GetLocation`. Вне участков номер участка равен нулю.

- Событие уходит синхронно, внутри нативного вызова, один раз при смене
  участка, этажа или комнаты. Повтор прежнего состояния и сдвиг внутри комнаты
  событий не дают.
- Адресат должен иметь компонент Script.
- Место пересчитывается при каждом изменении положения, то есть на каждом шаге
  маршрута, а не только в его конце, а также при входе в менеджер.
- Точка вне сетки комнат относится к комнате 0. Если комнату не удалось
  прочитать, событие всё равно уходит с комнатой 0, а отказ записывается как
  `OnObjectLotUpdate`.
- Объект в слоте берёт место верхнего родителя и получает событие после него.
- После перестройки комнат и сноса здания место пересчитывают объекты участка,
  у которых изменились этаж или комната.

`OnObjectPendingDestruction` (19) передаёт объект и его последний участок до
удаления. Обработчик ещё находит объект по номеру. Скрипты убирают его с
участка, а сима ещё и из `LotManager.Actors`. Снос участка и перестройка
групп деревьев сначала извещают обо всех удаляемых объектах без замка, затем
заново проверяют участок и удаляют. Объект, который обработчик за это время
перенёс на участок, остаётся. Об удалении, в котором заведомо будет
отказано, скрипты не узнают. Если отказ случился позже, оставшийся объект
получает событие 17 со своим участком.

В OpenHood изменения копит `Locations` (`saved_native_reader/location_events.rs`),
а отправляет возврат из сгенерированной точки входа, когда замки уже отпущены.
Маршруты отправляют их после каждого шага, остальное добирает кадр симуляции.
Значения читаются прямо перед отправкой, поэтому обработчик может двигать и
удалять объекты. Отчёт начинается с `PendingAdds`: при загрузке скрипты читают
место сами. Предмет, убранный инструментом строительства, до отмены числится
вне участков.

## Фокус участка

`LotManager.FocusLot` вызывает `World_SetFocusLotImpl(uint64)`. Мир сравнивает
обе половины идентификатора с сохранённым фокусом, изначально равным нулю.
При изменении он сначала запоминает новое значение, затем уведомляет сцену
и маршрутизацию сообщением `0x9286833A`. Ноль сбрасывает выбор. Если участка
с таким идентификатором нет, значение всё равно сохраняется. Без мира
вызов ничего не делает. Повторная установка того же идентификатора не
вызывает обработчики. Фокус не меняет активный участок, бит `0x40`
VisualState, уровень показа и точку среза стен.

### Видимость моделей

Сцена получает активный участок и фокус раздельно. До первого уведомления
фильтр выключен. При `ObjectHiding = 0` узел участка в фокусе получает
видимость, если он загружен. В остальных случаях приоритет остаётся у
активного участка. Оба участка могут показываться одновременно, если один
из них — плавучий дом. Выбор относится к этажам от −4 до 5 включительно.
В сохранении в эту группу попадают модели с битом `0x4` VisualState и без
бита `0x1000`. В первом отражено положение объекта или его родителя, во
втором — запрет `allowObjectHiding`. В OpenHood фильтр применяется при
подготовке кадра и пробы наружного освещения вместе с выбором этажа и
скрытием настенных объектов.

### Маршрутизация

Обработчику нужен загруженный обычный участок с нулевым уровнем.
Исключения — плавучий дом и сочетание класса 1 с подтипом `0x50`.
В `LOT_LOCATION` версий 10 и 11 последнее слово секции размещения отмечает
этажи с уже построенными контурами материалов категории 22. Номер бита
отсчитывается от нижнего уровня. При установленном бите нулевого уровня
сохраняется исходная геометрия. Это условие выполнено для всех 84 участков
проверенного сохранения Aurora Skies, в том числе для первого участка
в фокусе с нижним уровнем −1 и маской `0x3F`.

Если контуры нужно построить заново, исходный движок вычисляет поле
материалов и обводит области разных стоимостей прохода. В OpenHood этот
путь пока не реализован. Такой участок помечает вызов неподдержанным,
сохраняя новое значение фокуса и уведомление сцены.

## Материал мэрии и очередь сцены

В сохранении Aurora Skies у City Hall `2A9E0050B9D0A980` исходный
материал Model равен `2EA8FB98` (Default), геометрическое состояние
VisualState равно 0, а ARGB равно `FFFFFFFF`. Источник — запись
OBJN `4D1A5589:00000000:AE660050496908D0`, смещение 376.
В Steam 1.67.2 эти поля читают загрузчики Model и VisualState.

Из PostLoad приходит `World_ObjectSetMaterial(guid,"Default",0,true)`.
Обработчик материала проверяет Model, обновляет VisualState, затем
сравнивает хеш имени с Model. Для этого объекта повторный выбор MATD
не требуется. Флаг true запускает переход даже при совпадающем хеше.
Имя хешируется FNV-1 32 по UTF-16 после `towlower`. OpenHood проверяет
ASCII-имена, а прочие оставляет в отчёте неподдержанных операций.

Обработчик Model переводит событие `0x1B` в сообщение сцены
`5E7CA288`. Диспетчер копирует его в очередь производителя.
При обновлении сцены сначала меняются местами два буфера и сообщения
обрабатываются в порядке FIFO. Затем обновляются переходы.
Для reset-перехода начальный вес равен нулю, минимальная
длительность равна 0,01 с. Доля времени ограничена диапазоном [0,1].
При доле от 0,98 применяется целевой вес. Обработчик перехода
записывает вес и ставит привязанные элементы сцены в очередь обновления.
В OpenHood обработчик FIFO обновляет вес модели и ревизию состояния для
перерисовки по полному GUID.

Для каждого уровня детализации и каждой группы меша таблица MTST
проверяется в порядке записей. Берётся первая запись с нужным именем.
При нулевом имени или отсутствии совпадения группа использует исходный
материал. У группы с прямой ссылкой на MATD выборов нет. В состоянии
отрисовки хранятся только замены, каждый запрос формирует полный новый
набор. Поэтому смена имени снимает прежнюю замену и на тех частях,
для которых в таблице нет нового имени.

Выбор замены по MTST не зависит от флага перехода: вызов с false меняет
материал так же, как с true, только без запуска reset-перехода.
Если модель не прочитана или текстура выбранной замены недоступна,
проверка сохраняет диагностику. Отдельно проверяется вывод в окне.
Начальный вес перехода без reset (смена цели с 1 на 0 вызовом с false)
в TS3W не проверен, поэтому такой вызов пока учитывается как неподдержанный.

`World_ObjectSetGeometryVisibilityState` пропускает null, нулевой хеш
и уже выбранное состояние. При смене имени группа без соответствующей
геометрии возвращается к исходным индексам треугольников. Модель без
групп меша поэтому принимает любое имя без изменений.

### Оттенок и прозрачность модели

На PC 1.67.2 `World_ObjectSetColorTint` принимает идентификатор объекта,
красный, зелёный и синий каналы и длительность перехода в секундах.
Без объекта или его визуального компонента вызов завершается без изменений.
Компонент переводит каналы в байты с тем же округлением, что и прозрачность.
Альфа остаётся прежней. Сравниваются упакованные цвета. Повтор того же
цвета сохраняет текущий переход, даже если передана другая длительность.

При изменении RGB компонент сразу сохраняет целевой ARGB. Сцена получает
сообщение через очередь конкретного экземпляра объекта. Начальный RGB
обычного вызова в сообщении нулевой, переход начинается с текущего образца
модели. У `World_ObjectSetColorTintTransition` в проверенной сборке есть
особенность. Обе тройки каналов в сообщении берутся из первых трёх чисел,
четвёртое число задаёт длительность, остальные три не читаются. При этом
сцена получает флаг явного начального цвета. Проверка на совпадение цели
остаётся в силе.

`World_ObjectSetOpacity(id, opacity, duration)` находит объект
и передаёт его VisualState параметры перехода `(opacity, duration, 0.0, false)`.
Прозрачность квантуется в старший байт ARGB, RGB сохраняется. Если ARGB не
изменился и флаг принуждения снят, ничего не происходит. Иначе VisualState
записывает новый ARGB и рассылает компонентам объекта событие `0x1A`.
На него подписаны только Model, Sim и Tree. Все три передают событие
общему обработчику, который ставит в очередь сцены сообщение `048A2325`
с GUID модели и 16 байтами данных: длительность, флаг принуждения, начальный
ARGB (RGB с альфой третьего аргумента, здесь 0) и целевой ARGB. На
симуляцию прозрачность не влияет. OpenHood кладёт это сообщение в ту же
очередь сцены. Каналы RGB и альфа имеют раздельные таймеры. При
длительности меньше 0,01 с целевое значение применяется сразу. Иначе
сцена линейно смешивает начало и цель, ограничивая прошедшее время
длительностью каждого канала. Когда сумма четырёх долей достигает 3,99,
сцена применяет конечный цвет и снимает переход. Если сумма нормированных
каналов RGB достигает 2,99, модель отключает оттенок и использует белый.
Для модели на слоте, включая индикатор над активным персонажем, в кадр
передаётся текущий образец. Сохраняется формат ARGB8 интерфейса кадра.

`World_ObjectSetOpacityTransition(id, start, duration, target)` задаёт
обе границы прозрачности. Начальная и конечная альфа квантуются отдельно,
цвет RGB берётся из VisualState. Сразу сохраняется конечный ARGB.
В очередь сцены всегда попадает сообщение с явным началом, даже при
совпадении цели. Повторный вызов тем самым перезапускает переход.

Источник сведений об оттенке и переходах — локальный анализ интерфейса
`ScriptCore.World` и обработчиков визуального компонента и сцены в
установленной версии PC 1.67.2. На сохранении Aurora Skies повторная
установка зелёного цвета индикатора обнаружена на первом участке
симуляции. Переходы с ненулевым временем проверены синтетическими тестами.

| Метод | Сигнатура |
| --- | --- |
| World_RegisterCallbackMethodImpl | void(uint32, string, string) |
| World_RegisterCallbackDelegateImpl | void(uint32, System.Delegate) |
| World_GetTerrainHeightImpl | float32(float32, float32, bool) |
| World_LotSetTerrainHeightImpl | void(uint64, float32, float32, float32) |
| World_GetSeaLevelImpl | float32() |
| World_GetPondLevelImpl | bool(float32, float32, float32&amp;) |
| World_GetLevelHeightImpl | float32(float32, float32, int32) |
| World_ResourceExistsImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_GetTerrainTypeImpl | int32(float32, float32, int32) |
| World_GetTerrainSurfaceTypeImpl | int32(float32, float32, int32) |
| World_AddObjectToObjectManagerImpl | void(uint64) |
| World_AddObjectToObjectManagersImpl | bool(uint64, uint64, Sims3.SimIFace.Vector3, int32, Sims3.SimIFace.Vector3, uint32) |
| World_RemoveObjectFromObjectManagerImpl | void(uint64) |
| World_MoveObjectToObjectManager | void(uint64, uint64) |
| World_AddObjectToSceneImpl | void(uint64) |
| World_GetManagerIdForObject | uint64(uint64) |
| World_GetGlobalObjectManagerId | uint64() |
| World_GetTerrainExtentsImpl | Sims3.SimIFace.Rect() |
| World_GetObjectScreenSpacePosImpl | bool(uint64, float32, float32, float32, Sims3.SimIFace.Vector2&amp;) |
| World_GetScreenSpacePosImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2&amp;) |
| World_LightSetDimmerImpl | void(uint64, float32) |
| World_LightGetDimmerImpl | float32(uint64) |
| World_LightSetColorImpl | void(uint64, float32, float32, float32) |
| World_BurninateWindowImpl | void(uint64) |
| World_ScratchObjectImpl | void(uint64, bool) |
| World_SetObjectSnowImpl | void(uint64, bool) |
| World_HasObjectSnowImpl | bool(uint64, bool) |
| World_LotChangeDisplayLevelImpl | void(uint64, bool) |
| World_LotSetDisplayLevelImpl | void(uint64, int32) |
| World_LotSetVisibilityImpl | void(uint64, bool, bool) |
| World_LotUpdateVisibilityImpl | void(uint64) |
| World_LotShowRoofImpl | void(uint64, bool) |
| World_LotRoofVisibleImpl | bool(uint64) |
| World_LotRoofUpImpl | void(uint64) |
| World_LotDoAutoRoofImpl | void(uint64) |
| World_LotSetAutoRoofStyleImpl | void(uint64, Sims3.SimIFace.ResourceKey) |
| World_LotGetAutoRoofStyleImpl | Sims3.SimIFace.ResourceKey(uint64) |
| World_LotRemoveAllRoofsImpl | void(uint64) |
| World_LotIsEmptyImpl | bool(uint64) |
| World_LotSetForceDoorVisibilityCheckImpl | void(uint64, bool) |
| World_DoesFoundationExistOnLotImpl | bool(uint64) |
| World_IsDeckFoundationAtLotLocImpl | bool(uint64, float32, float32, int32) |
| World_LotSetHighlightColorImpl | void(uint64, float32, float32, float32) |
| World_AreHolidayHouseLightsEnabledImpl | bool(uint64) |
| World_LotSetHolidayHouseLightsImpl | void(uint64, bool, bool, uint16, float32, float32, float32) |
| World_LotGetDefaultAutoRoofStyleImpl | Sims3.SimIFace.ResourceKey(uint64) |
| World_LotGetIsAutoRoofEnabledImpl | bool(uint64) |
| World_LotAreRoofChangesAllowedImpl | bool(uint64) |
| World_TreesWithinRadialRangeImpl | uint32(uint64, Sims3.SimIFace.Vector3, float32) |
| World_LotClusterTreesImpl | void(uint64, bool) |
| World_BulldozeLotImpl | void(uint64, bool, bool) |
| World_ChimneyCapObjectFromFireplaceObjectImpl | uint64(uint64, uint64) |
| World_FireplaceObjectFromChimneyObjectImpl | uint64(uint64, uint64) |
| World_LotGetDisplayLevelInfoImpl | Sims3.SimIFace.LotDisplayLevelInfo(uint64) |
| World_LotGetCornersImpl | Sims3.SimIFace.LotCorners(uint64) |
| World_LotGetWorldToLotTransformImpl | Sims3.SimIFace.Matrix44(uint64) |
| World_LotGetPtInsideImpl | Sims3.SimIFace.Vector3(uint64) |
| World_SetActiveLotImpl | void(uint64) |
| World_SetFocusLotImpl | void(uint64) |
| World_SetWallCutawayFocusPosImpl | void(Sims3.SimIFace.Vector3) |
| World_GetUpdateLightRigsImpl | bool() |
| World_SetUpdateLightRigsImpl | void(bool) |
| World_EnableCustomLightRiggingImpl | void(bool) |
| World_SetStartTime | void(int64) |
| World_SetAdvancedTime | void(int64) |
| World_IsObjectOnScreenImpl | bool(uint64) |
| World_EnableInGameAdsImpl | void(bool) |
| World_SetTestingCheatsEnabledImpl | void(bool) |
| World_EnableBuyDebugModeImpl | void(bool) |
| World_RestrictBuildBuyInBuildingsImpl | void(bool) |
| World_LoadHeightMapRelatedDataImpl | void(bool) |
| World_UnloadHeightMapRelatedDataImpl | void(bool) |
| World_BuildRoutingDataImpl | void() |
| World_HasAnyRoofAtPosImpl | bool(Sims3.SimIFace.Vector3) |
| World_HasAnyRoofOrFloorAbovePosImpl | bool(Sims3.SimIFace.Vector3) |
| World_HasAnyRoofImpl | bool(uint64) |
| World_HasAnyRoofWithAdjustableSlopeImpl | bool(uint64) |
| World_CanSeeSkyFromPosImpl | bool(Sims3.SimIFace.Vector3) |
| World_IsPosInsideGreenhouseImpl | bool(Sims3.SimIFace.Vector3) |
| World_GetObjectTombRoomIdImpl | int16(uint64) |
| World_GetRoomIdAtPosImpl | int16(Sims3.SimIFace.Vector3, int32) |
| World_GetRoomIdAtPosOnLotImpl | int16(uint64, Sims3.SimIFace.Vector3, int32) |
| World_SetImposterMode | void(bool) |
| World_SetMapViewActiveLotMode | void(bool) |
| World_RegenImposter | void(uint64) |
| World_LotSnowUpdate | void(uint64) |
| World_TestIfObjectsIntersect | bool(uint64, uint64, Sims3.SimIFace.Matrix44&amp;) |
| World_TestObjectPlacementP | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;) |
| World_TestObjectPlacementPE | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_TestObjectPlacementPQ | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_TestObjectPlacementPQI | bool(uint64, uint32, uint64[], Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_TestObjectPlacementPQE | bool(uint64, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_TestObjectPlacementPQEI | bool(uint64, uint32, uint64[], Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;, uint32, uint32&amp;, uint64[]&amp;, uint64[]&amp;) |
| World_FindGoodLocation | bool(uint64, Sims3.SimIFace.Vector3, int32, int32, uint32, uint32, int32, int32, System.Delegate, uint64[], Sims3.SimIFace.Vector3&amp;, float32&amp;, bool, int32, float32) |
| World_FindGoodLocationAtCustomDepth | bool(uint64, Sims3.SimIFace.Vector3, int32, int32, uint32, uint32, int32, int32, System.Delegate, uint64[], float32, float32, Sims3.SimIFace.Vector3&amp;, float32&amp;, bool, int32, float32) |
| World_FindPlaceOnRoad | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_FindPlacesOnRoad | bool(uint64, uint64[], Sims3.SimIFace.Vector3&amp;, uint32, uint32, float32, float32[]&amp;, float32[]&amp;) |
| World_FindPlaceOnRoadOffScreen | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, float32, float32[]&amp;, float32[]&amp;) |
| World_FindPointsOnRoofs | bool(uint64, uint32, float32[]&amp;) |
| World_FindPointsOnRoofsAbove | bool(uint64, float32[]&amp;, float32[]&amp;) |
| World_FindPondRepresentativePositions | bool(uint64, float32[]&amp;) |
| World_GetAllPondIds | bool(uint64, uint32[]&amp;) |
| World_GetPondInfo | bool(uint32, uint64, Sims3.SimIFace.PondInfo&amp;) |
| World_GetPondAtPoint | uint32(uint64, Sims3.SimIFace.Vector3) |
| World_GetNumPonds | uint32(uint64) |
| World_FindPlaceOutsideLot | bool(uint64, uint32&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_IsSimNearShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;) |
| World_FindPlacesOnShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, bool, float32[]&amp;, float32[]&amp;) |
| World_FindPlacesToDisembarkOnShoreline | bool(uint64, Sims3.SimIFace.Vector3&amp;, uint32, float32[]&amp;, float32[]&amp;) |
| World_FindGoodLocationForSpecialLotObject | bool(uint64, uint64, uint64, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Quaternion&amp;) |
| World_PickWallAtWindowPoint | bool(int32, int32, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_PickFloorAtWindowPoint | bool(int32, int32, Sims3.SimIFace.Vector3&amp;) |
| World_ArePointsConnectedByLand | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| World_ArePointsInSameBodyOfWater | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| World_GetLotLocationImpl | uint64(Sims3.SimIFace.Vector3, Sims3.SimIFace.LotLocation&amp;, Sims3.SimIFace.eRoomDefinition) |
| World_GetLotLocationAtFloorImpl | uint64(Sims3.SimIFace.Vector3, Sims3.SimIFace.LotLocation&amp;, Sims3.SimIFace.eRoomDefinition) |
| World_IsPositionOutsideImpl | bool(Sims3.SimIFace.Vector3) |
| World_IsOnRoofImpl | bool(uint64) |
| World_GetRoomIdImpl | int16(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.eRoomDefinition) |
| World_GetWorldPositionImpl | void(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.Vector3&amp;) |
| World_GetObjectsImpl | uint64[](uint64, Sims3.SimIFace.LotLocation) |
| World_GetObjectCountImpl | uint32(uint64, Sims3.SimIFace.LotLocation) |
| World_ObjectGetProductKey | Sims3.SimIFace.ResourceKey(uint64) |
| World_ObjectSetModel | void(uint64, string, uint32) |
| World_ObjectSetModelKey | void(uint64, Sims3.SimIFace.ResourceKey) |
| World_ObjectPreloadMaterial | void(uint64, string) |
| World_ObjectSetMaterial | void(uint64, string, float32, bool) |
| World_ObjectSetGeometryVisibilityState | void(uint64, string) |
| World_ObjectSetCustomLightRig | void(uint64, string) |
| World_ObjectSetOpacity | void(uint64, float32, float32) |
| World_ObjectSetOpacityTransition | void(uint64, float32, float32, float32) |
| World_ObjectSetNeverFade | void(uint64, bool) |
| World_ObjectPropagateFade | void(uint64, bool) |
| World_ObjectSetDoNotDrawModel | void(uint64, bool) |
| World_ObjectSetColorTint | void(uint64, float32, float32, float32, float32) |
| World_ObjectSetColorTintTransition | void(uint64, float32, float32, float32, float32, float32, float32, float32) |
| World_ObjectSetGhostState | void(uint64, uint32, uint32) |
| World_ObjectSetSculptureType | void(uint64, uint32) |
| World_ObjectSetVisualOverride | bool(uint64, uint32, float32[]) |
| World_ObjectRemoveVisualOverride | bool(uint64, uint32) |
| World_ObjectSetCurrentLotFlag | void(uint64, bool) |
| World_ObjectDetachAutoDestroyEffects | void(uint64, bool) |
| World_ObjectSetElevationOffset | void(uint64, float32) |
| World_ObjectGetElevationOffset | float32(uint64) |
| World_ObjectSetHiddenFlags | void(uint64, uint32) |
| World_ObjectSetHiddenFlagsWithWorldFootprint | void(uint64, uint32) |
| World_ObjectGetHiddenFlags | uint32(uint64) |
| World_ObjectResetParentVisibilityFlags | void(uint64) |
| World_ObjectResetBindPoseWithRotation | void(uint64) |
| World_ObjectResetBindPose | void(uint64) |
| World_ObjectEnableFootprint | bool(uint64, uint32, bool) |
| World_ObjectIsFootprintEnabled | bool(uint64, uint32) |
| World_ObjectResetFootprintState | bool(uint64) |
| World_ObjectGetFootprintExtents | bool(uint64, uint32, Sims3.SimIFace.Vector2&amp;, Sims3.SimIFace.Vector2&amp;, int8&amp;) |
| World_ObjectFootprintContainsPoint | bool(uint64, uint32, Sims3.SimIFace.Vector3) |
| World_ObjectFootprintContainsPoints | bool(uint64, uint32, uint64[], int32[]&amp;) |
| World_ObjectGetFootprintNameHashes | uint32[](uint64) |
| World_ObjectSetPosition | void(uint64, Sims3.SimIFace.Vector3, int32) |
| World_ObjectSetPlacementMode | void(uint64, uint32) |
| World_ObjectGetPlacementMode | uint32(uint64) |
| World_ObjectCanBeMovedUpAndDownOnWall | bool(uint64) |
| World_ObjectSetFogAreaEffect | void(uint64, float32, float32, float32, float32, float32, float32) |
| World_ObjectPlayVideo | uint32(uint64, string, bool, uint32) |
| World_ObjectPlayVideoFromKey | uint32(uint64, Sims3.SimIFace.ResourceKey, bool) |
| World_ObjectStopVideo | void(uint64) |
| World_ObjectSetPainting | void(uint64, Sims3.SimIFace.ResourceKey, uint32) |
| World_StairsGetProductInformation | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.ResourceKey&amp;, Sims3.SimIFace.ResourceKey&amp;) |
| World_SetRoomMarkerSeed | void(uint64, uint32) |
| World_ClearRoomMarkerSeed | void(uint64, uint32) |
| World_SetRoomStrobeDelay | void(uint64, int32, float32) |
| World_StairsGetFloorCoverExtents | void(Sims3.SimIFace.ObjectGuid, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_FogOfExplorationSetFadeTime | void(float32) |
| World_CapturePhoto | void(uint32, Sims3.SimIFace.ObjectGuid[], System.Delegate) |
| World_CaptureSceneForMemoryOrPicture | void(uint32, uint32, uint32, uint32, uint32, uint32, bool, System.Delegate) |
| World_SetIsPaintingTextureInUse | void(Sims3.SimIFace.ResourceKey, bool, bool) |
| World_CaptureMeshForSculpture | void(uint64, System.Delegate) |
| World_DeleteSculptureMesh | void(Sims3.SimIFace.ResourceKey) |
| World_DeleteTravelDBResource | bool(Sims3.SimIFace.ResourceKey) |
| World_GetSunriseTime | float32() |
| World_GetSunsetTime | float32() |
| World_HandToolAttach | bool(uint64, bool) |
| World_HandToolDetach | uint64() |
| World_HandToolGetObjectHeld | uint64() |
| World_HandToolHide | bool() |
| World_HandToolShow | bool() |
| World_ObjectDesigner_SetObjectImpl | bool(uint64) |
| World_ObjectDesigner_SetCASPartImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_SetPatternImpl | bool(Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_SetBuildBuyProductImpl | bool(uint32, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_IsProcessingImpl | bool() |
| World_ObjectDesigner_SetNewCompositorImpl | void(uint32, uint8[]) |
| World_ObjectDesigner_GetCompositorPreviewImageImpl | uint32(uint32) |
| World_ObjectDesigner_GetPatternKeyImpl | Sims3.SimIFace.ResourceKey(uint32) |
| World_ObjectDesigner_SetNewPatternImpl | void(uint32, uint8[]) |
| World_ObjectDesigner_UpdateTextureImpl | void(uint32) |
| World_ObjectDesigner_SetThumbnailCompositorImpl | void(uint64, uint8[], uint8[]) |
| World_ObjectDesigner_SetHairSwatchCompositorImpl | void(uint8[]) |
| World_ObjectDesigner_IsHairSwatchCompositorValidImpl | bool() |
| World_ObjectDesigner_AreSharedCompositorsValidImpl | bool() |
| World_ObjectDesigner_ClearLargePatternThumbnailImpl | void() |
| World_ObjectDesigner_CreateLargePatternThumbnailImpl | void(uint64, uint64, uint8[]) |
| World_ObjectDesigner_GetPatternThumbnailImpl | uint32(uint64, uint64, uint8[]) |
| World_ObjectDesigner_GetHairSwatchThumbnailImpl | uint32(uint64, uint32, uint32, uint32, uint32) |
| World_ObjectDesigner_EndDesigningImpl | void(bool, string) |
| World_ObjectDesigner_GetCurrentObjectImpl | uint64() |
| World_ObjectDesigner_GetOriginalObjectImpl | uint64() |
| World_ObjectDesigner_GetCurrentPatternImpl | Sims3.SimIFace.ResourceKey() |
| World_ObjectDesigner_GetCurrentPatternTypeImpl | int32() |
| World_ObjectDesigner_GetDesignPresetCountImpl | uint32() |
| World_ObjectDesigner_GetDefaultPresetIdImpl | uint32() |
| World_ObjectDesigner_GetDesignPresetImpl | string(uint32) |
| World_ObjectDesigner_GetDesignPresetSubsortImpl | uint32(uint32) |
| World_ObjectDesigner_GetDesignPresetIndexFromIdImpl | uint32(uint32) |
| World_ObjectDesigner_GetDesignPresetIndexFromKeyAndIdImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| World_ObjectDesigner_GetDesignPresetIdFromIndexImpl | uint32(uint32) |
| World_ObjectDesigner_SetDesignPresetCompositorImpl | void(uint8[]) |
| World_ObjectDesigner_CreateDesignPresetThumbnailImpl | void(uint32, uint8[], uint8[]) |
| World_ObjectDesigner_GetDesignPresetThumbnailImpl | uint32(uint32) |
| World_ObjectDesigner_AddDesignPresetImpl | uint32(string, uint32) |
| World_ObjectDesigner_ShareDesignPresetImpl | bool(string, string, string, uint32, uint32) |
| World_ObjectDesigner_SaveCurrentPresetAsXmlImpl | bool(string, string) |
| World_ObjectDesigner_BuildExportImagesImpl | void() |
| World_ObjectDesigner_RemoveDesignPresetByIdImpl | bool(uint32) |
| World_ObjectDesigner_IsUserDesignPresetImpl | bool(uint32) |
| World_ObjectDesigner_GetPresetContentCategoryImpl | uint32(uint32) |
| World_ObjectDesigner_GetPresetContentCategoryFromKeyImpl | uint32(Sims3.SimIFace.ResourceKey, uint32) |
| World_WinAttachToObjImpl | void(uint32, uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2, bool, bool, bool) |
| World_ObjectDesigner_AddColorInfoPresetImpl | void(Sims3.SimIFace.ResourceKey, uint8[]) |
| World_ObjectDesigner_RemoveColorInfoPresetImpl | void(Sims3.SimIFace.ResourceKey) |
| World_ObjectDesigner_IsUserColorInfoPresetImpl | bool(Sims3.SimIFace.ResourceKey) |
| World_WinDetachFromObjImpl | void(uint32, bool, bool) |
| World_WinAttachToWorldPositionImpl | void(uint32, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector2, bool, bool, bool, bool) |
| World_WinDetachFromWorldPositionImpl | void(uint32, bool, bool) |
| World_SetMapTagStickToScreenBoundsImpl | void(uint32, bool) |
| World_ForceMaptagTickImpl | void(uint32) |
| World_ObjectDesigner_GetObjectDesignPresetImpl | string(uint64) |
| World_ObjectDesigner_GetBuildBuyDesignPresetImpl | string(uint32, Sims3.SimIFace.Vector3) |
| World_ObjectDesigner_ClearObjectDesignPresetImpl | void(uint64) |
| World_ObjectDesigner_SetPresetInfoImpl | void(uint64, string) |
| World_GetInformationAboutRoomImpl | Sims3.SimIFace.RoomInfo(uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetPercentageOfWallsCoveredImpl | float32(uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetLotType | int32(uint64) |
| World_SetLotType | void(uint64, int32) |
| World_GetResidentialLotSubType | uint32(uint64) |
| World_SetResidentialLotSubType | void(uint64, uint32) |
| World_GetCommercialLotSubType | uint32(uint64) |
| World_SetCommercialLotSubType | void(uint64, uint32) |
| World_GetLotAdditionalPropertyValue | float32(uint64) |
| World_GetLotBeautifulVistaBuf | float32(uint64) |
| World_GetHighestPointOnLot | float32(uint64) |
| World_GetLotIsPartiallyInSea | bool(uint64) |
| World_GetLotBuildBuyEnabledFlag | bool(uint64) |
| World_SetLotBuildBuyEnabledFlag | void(uint64, bool) |
| World_SetUnchartedLot | void(uint64, float32) |
| World_MarkLotWorthDirty | void(uint64) |
| World_GetLotWorth | int32(uint64) |
| World_GetUnfurnishedLotWorth | int32(uint64) |
| World_GetEmptyLotWorth | int32(uint64) |
| World_GetWorldNameKey | string() |
| World_GetWorldFileName | string() |
| World_GetLotName | string(uint64) |
| World_GetLotNameKey | string(uint64) |
| World_GetLotDescription | string(uint64) |
| World_GetLotDescriptionKey | string(uint64) |
| World_GetLotAddress | string(uint64) |
| World_GetLotAddressKey | string(uint64) |
| World_SetLotName | void(uint64, string) |
| World_SetLotDescription | void(uint64, string) |
| World_GetLotSaveFileName | native int(uint64) |
| World_GetObjectScreenCoverageData | uint64[]() |
| World_EnableObjectScreenCoverage | void(uint32) |
| World_ForceVisibilityForPicture | void(bool) |
| World_GetGameObjTuningDataImpl | uint8[](uint64) |
| World_SetGameObjTuningDataImpl | void(uint64, uint8[]) |
| World_GetDoorRoomsImpl | int32[](uint64, Sims3.SimIFace.eRoomDefinition) |
| World_DropLeavesFromTreesImpl | void(uint64, float32) |
| World_DecayLeavesImpl | void(uint64, float32) |
| World_SetFloorFeaturesImpl | void(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags, bool, uint16) |
| World_GetFloorFeatureMaskImpl | uint16(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags) |
| World_HasFloorFeaturesImpl | bool(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_HasFloorFeaturesWorldPosImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_GetTilesWithFloorFeaturesImpl | uint64[](uint64, Sims3.SimIFace.eRoomDefinition, Sims3.SimIFace.FloorFeatureFlags, uint16) |
| World_HasSolidFloorImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_GetFloorSurfaceTypeImpl | string(uint64, Sims3.SimIFace.Vector3) |
| World_ChangeStairStateImpl | void(uint64, uint64, bool) |
| World_HasBasementImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_HasPoolImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_HasDiagonalWallImpl | bool(uint64, Sims3.SimIFace.LotLocation) |
| World_WallExistsBetweenImpl | bool(uint64, Sims3.SimIFace.LotLocation, Sims3.SimIFace.LotLocation) |
| World_WallExistsBetweenPointsImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, int32) |
| World_IsLiveDraggingEnabledImpl | bool(uint64) |
| World_StaysAfterEvictImpl | bool(uint64) |
| World_CanSeeObjectImpl | bool(Sims3.SimIFace.Vector3, uint64, bool) |
| World_CanSeePointImpl | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, uint64) |
| World_IsEditInGameFromWBModeImpl | bool() |
| World_ExportInfoImpl | void() |
| World_GetCatalogRefundRateImpl | float32() |
| World_DesignModeSwap_CreateImpl | uint32() |
| World_DesignModeSwap_ReleaseImpl | void(uint32) |
| World_DesignModeSwap_GetPatternKeyImpl | Sims3.SimIFace.ResourceKey(uint32, uint32) |
| World_DesignModeSwap_SetSourceObjectImpl | bool(uint32, uint64) |
| World_DesignModeSwap_SetFloodImpl | bool(uint32, bool) |
| World_DesignModeSwap_SetSourceBuildBuyImpl | bool(uint32, uint32, Sims3.SimIFace.Vector3) |
| World_DesignModeSwap_ClearOldCompositorsImpl | void(uint32) |
| World_DesignModeSwap_SetNewCompositorImpl | bool(uint32, uint32, uint8[]) |
| World_DesignModeSwap_SetNewPatternImpl | bool(uint32, uint32, uint8[]) |
| World_DesignModeSwap_SetSubsortImpl | void(uint32, uint32) |
| World_DesignModeSwap_StartMaterialBuildImpl | bool(uint32, string) |
| World_DesignModeSwap_IsMaterialBuiltImpl | bool(uint32) |
| World_DesignModeSwap_ApplyToObjectImpl | void(uint32) |
| World_DesignModeSwap_DisableSubmitOfUndoableImpl | void(uint32, bool) |
| World_ReplaceUndoableObjectImpl | void(uint64, uint64) |
| World_IsSimRoutableImpl | bool(float32, float32) |
| World_IsCameraRoutableImpl | bool(float32, float32) |
| World_LotWasRefreshedImpl | bool(uint64) |
| World_SetObjectHighlightImpl | void(uint64, bool) |
| World_SetWallCutoutStateForObjectImpl | void(uint64, bool) |
| World_SetFloorCutoutStateForObjectImpl | void(uint64, bool) |
| World_DoorLockStateChangedImpl | void(uint64, bool) |
| World_WaitForDetailedLots | void(System.Delegate, uint64, uint32) |
| World_SetPagodaRoofCurveChoiceImpl | void(uint32) |
| World_GetPagodaRoofCurveChoiceImpl | uint32() |
| World_SetRoofSlopeAngleImpl | void(uint32) |
| World_GetRoofSlopeAngleImpl | uint32() |
| World_HasRoofsWhoseSlopesCantBeChangedImpl | bool() |
| World_HasPagodaRoofsImpl | bool() |
| World_RebuildLotCompositorsImpl | void(uint64) |
| World_GetLotMainEntranceLocationImpl | bool(uint64, Sims3.SimIFace.Vector3&amp;) |
| World_GetLotFrontDoorImpl | uint64(uint64, uint32) |
| World_SetLotFrontDoorImpl | bool(uint64, uint64, uint32) |
| World_LotSetEntranceByTargetPointImpl | void(uint64, bool, Sims3.SimIFace.Vector3) |
| World_LotIsEntranceFromTargetPointImpl | bool(uint64) |
| World_LotGetEntraceTargetPointImpl | Sims3.SimIFace.Vector3(uint64) |
| World_GetConnectedRoomsImpl | int32[](uint64, int32, int32) |
| World_GetInsideRoomsAtLevelImpl | int32[](uint64, int32, Sims3.SimIFace.eRoomDefinition) |
| World_GetPoolRoomsImpl | int32[](uint64) |
| World_IsInPoolImpl | bool(Sims3.SimIFace.Vector3) |
| World_GetPoolObjectIdForPoolBelowPositionImpl | uint64(Sims3.SimIFace.Vector3) |
| World_IsOnPlatformImpl | bool(Sims3.SimIFace.Vector3) |
| World_LotSetDetailPriority | void(uint64, Sims3.SimIFace.LotDetailPriority) |
| World_IsSimOnHill | bool(uint64) |
| World_SetIsSimInPool | void(uint64, bool, float32) |
| World_GetNearestSwimmingPoint | bool(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_FindNearbyPointToSwimTo | bool(Sims3.SimIFace.Vector3, float32, float32, Sims3.SimIFace.Vector3&amp;) |
| World_UpdateMoodStateImpl | void(uint32, bool, float32, float32, float32, int32) |
| World_SetDarkLotRendering | void(uint64, bool) |
| World_IsDarkLotRenderingEnabled | bool(uint64) |
| World_RandomizeCloudinessImmediately | void(float32) |
| World_SetMoonCycleImpl | void(int32) |
| World_SetMoonPhaseImpl | void(int32) |
| World_ForceMoonCycleImpl | void(int32) |
| World_ForceMoonPhaseImpl | void(int32) |
| World_GetMoonCycleImpl | int32() |
| World_GetMoonPhaseImpl | int32() |
| World_GetNumDaysUntilFullMoonImpl | int32() |
| World_SetLightingValuesImpl | void(int32) |
| World_HasAnySnowAtPoint | bool(Sims3.SimIFace.Vector3) |
| World_SetVisualOverrideImpl | void(uint32) |
| World_LoadTickImpl | void() |
| World_GetRainPuddlesOnLotImpl | bool(uint64, float32[]&amp;) |
| World_HasAnyValidRainPuddlesOnLotImpl | bool(uint64) |
| World_CreateHouseboatLotImpl | uint64(uint32, uint32, uint32, uint32) |
| World_DeleteHouseboatLotImpl | bool(uint64) |
| World_IsHouseboatLotImpl | bool(uint64) |
| World_ParentLotToHouseboatImpl | void(uint64, uint64) |
| World_GetHouseboatParentImpl | Sims3.SimIFace.ObjectGuid(uint64) |
| World_GetWorldToHouseboatDisplayPositionImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| World_GetHouseboatDisplayToWorldPositionImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;) |
| World_GetWorldToHouseboatDisplayPositionAndForwardImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_GetHouseboatDisplayToWorldPositionAndForwardImpl | bool(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3&amp;, Sims3.SimIFace.Vector3&amp;) |
| World_GetNumSpeedTreesImpl | uint32(uint64) |
| World_IsWallVertexACornerImpl | bool(uint64, Sims3.SimIFace.LotLocation) |

## Назначение

`World_ResourceExistsImpl(ResourceKey) -> I1` проверяет наличие ресурса по полному ключу. `ResourceKey` занимает 16 байт и передаёт `TypeId` по смещению 0, `GroupId` по смещению 4 и `InstanceId` по смещению 8. Поля читаются в порядке little-endian.

## Поведение

`World_AddObjectToObjectManagerImpl(guid)` добавляет объект в глобальный
менеджер. В версии 1.67.2 при отсутствии объекта или глобального менеджера
вызов ничего не меняет. Если объект уже состоит в любом менеджере, он
сохраняет своё место в списке и повторного входа в сцену нет. Свободный
объект попадает в конец списка глобального менеджера. Сначала компоненты
получают событие регистрации `0x15`, при котором Physics добавляет тело
в пространственный индекс. Затем событие `0x0B` вводит объект в сцену.

Выбор участка по координатам здесь не выполняется. Позиция, ориентация,
родитель и Location сохраняются. Например, при создании портрета Сим
сначала попадает в глобальный менеджер с позой вне мира. Последующий
`Objects_SetPosition` переносит его в начало координат и обновляет индекс
по [общим правилам перемещения](Objects.md). Если ранее снятый объект
возвращается в менеджер, он получает новое место в списке. Для повторного
входа в сцену действуют те же ограничения, что у `World_AddObjectToSceneImpl`.

`World_AddObjectToObjectManagersImpl` регистрирует новый объект в менеджере мира.
В TS3W 1.67.2 импорт передаёт вызов процедуре регистрации. При ID менеджера 0
движок ищет участок по мировым X/Z, сравнивает локальные координаты
с номинальными размерами участка и использует глобальный менеджер при промахе.
При наличии компонента Transform вызов ставит объект по переданной позиции и
ориентирует локальную ось Z вдоль переданного направления, используя +Y как
вертикаль. Параметры этажа и скрытия в этой ветке не читаются.

OpenHood сохраняет выбранный менеджер и мировую позу нового объекта в состоянии
загрузки. Для автоматического выбора нужны однозначные сохранённые границы
участков. Компонент Transform подтверждается списком компонентов из OBJK,
в том числе для `RabbitHoleDoorJig` City Hall (`319E4F1D:00000000:0000000000001171`).
После успешного размещения OpenHood уведомляет компоненты о регистрации
событием `0x0B`. Подключение Model к сцене описано ниже.

`World_RemoveObjectFromObjectManagerImpl` выводит объект из его менеджера.
В TS3W 1.67.2 импорт передаёт вызов процедуре снятия. Она ищет объект
по GUID, читает менеджер из поля объекта `+0x30`
и вызывает его слот `+0x3C`. Затем она рассылает событие `0x0C` и всегда
возвращает успех, в том числе для неизвестного GUID и объекта без менеджера.
У менеджера участка (вид 1) слот `+0x3C` сначала рассылает событие `0x0A`,
затем убирает объект из сетки клеток участка и снимает его с менеджера.
У глобального менеджера (вид 2) этот слот рассылает то же событие без работы с сеткой.
Событие `0x0A` обрабатывает только Footprint. Через менеджер маршрутов
он убирает формы владельца из навигационных пространств участка.
Событие `0x0C` получают Audio (остановка звуков), Effect, Model
(отключение от сцены) и Tree.

Штатный `ScriptObject.Destroy` вызывает этот импорт и сразу после него
`Simulator.DestroyObject` без промежуточного управляемого кода. OpenHood
помечает объект как выведенный из менеджера: `World_GetManagerIdForObject`
возвращает для него 0. Объект из глобального менеджера может владеть
формами маршрутизации на участке. При выходе из любого из этих двух
менеджеров OpenHood снимает формы по идентификатору владельца во всех
пространствах и убирает его препятствия с карты мира. Например, если
контур перекрывал подход к воде, проход снова доступен до уничтожения
самого объекта. Владельцы порталов и лестниц требуют отдельного снятия.
Для форм в других менеджерах вызов остаётся неподдержанным. Если объект остаётся
выведенным из менеджера до границы кадра, хост отмечает импорт
неподдержанным. Исключение живого объекта из запросов и снятие всех
компонентов сохранённого объекта со сцены ещё не воспроизведены.

`World_AddObjectToSceneImpl(guid)` находит объект и
рассылает событие `0x0B`, то же, что менеджер при приёме
объекта. Его обрабатывают Audio, Effect, Model и Tree.
Audio при уже поднятом флаге `+0x4C` ничего не
делает. Effect заново отправляет сцене сообщение `0xCBC7FF16`, если у него
не стоит бит `0x20`. Model и Tree снова передают сцене модель (сообщение
`0xF33E398B`). Менеджер объекта вызов не меняет. Неизвестный GUID
пропускается. `GameObject.UnParent` вызывает его для Сима, снятого со слота.

В версии 1.67.2 при явном добавлении Model выбирает основную сцену.
Обработчик находит существующий узел по GUID, снимает прежнюю привязку
к сцене, регистрирует узел в целевой сцене и ставит его в очередь
проверки. Повторная передача сохраняет саму модель, позу и наряд.

OpenHood определяет получателей события по компонентам OBJK ещё до
вызова конструктора. Приём в менеджер и явное добавление в сцену ставят
в очередь одну и ту же команду для Model. Снятие с менеджера передаёт
модель без сцены. Очередь сохраняет порядок команд для конкретного
экземпляра. Уничтожение объекта или отмена создания лишают его команды
силы даже при повторном использовании GUID.

Созданная модель попадает в кадр после публикации объекта и обработки
регистрации в основной сцене. Эти условия могут выполняться в любом
порядке. Пока действует скрытие, модель в кадр не передаётся. Для выбора
участка и этажа используется Location объекта или корня привязки. При
регистрации до первой установки Location можно определить этаж и комнату
по данным участка. Эта оценка действует только для исходной позиции и
не меняет Location.

Симы передаются через [кадр персонажей](SimFrame.md). Для остальных
созданных моделей `oh_saved_visit_model_frame_v1` передаёт GUID,
дескриптор, ключ модели, мировую позу, этаж, комнату и разрешение скрытия.
Список упорядочен по GUID. Просмотр участка обновляет только созданные
экземпляры в основной сцене и её отражении. Как и для сохранённых
предметов, поддерживается поворот вокруг вертикальной оси.

У сохранённого объекта в своём менеджере Audio уже активен. У предмета
из каталога при наличии Transform создаётся и Audio. Вход в сцену
активирует [звук](Audio.md) и запускает ранее сохранённые запросы.

Проверка остальных обработчиков не мешает передаче известной модели.
Для Effect, Tree, невосстановленного узла Model или повторного входа
сохранённого объекта с Audio после снятия с менеджера мост оставляет
диагностику до границы кадра. Это не мешает передаче доступной
модели. Для живого объекта хост отмечает каждый такой импорт один раз.
Если `Inventory.RemoveInternal` с `addToScene` возвращает предмет в сцену
перед `ScriptObject.Destroy`, уничтожение снимает отложенную диагностику.

`Simulator_DestroyObjectImpl` берёт менеджер объектов
симулятора (слот `+0x17C`) и вызывает его слот `+0x0C`.
Общий менеджер рассылает событие `0x05`, снимает объект
с менеджера, ставит флаг `0x400000`, удаляет его из таблицы GUID,
рассылает событие `0x06` и освобождает свою ссылку на объект. Если она
последняя, объект и его компоненты разрушаются сразу, до возврата из
вызова; иначе — когда ссылку отдаст последний держатель. Откладывается
только снятие задачи скрипта: оно ждёт очереди `PendingAdds`.
После публикации PendingAdds OpenHood удаляет
сохранённый объект из мира и из опубликованного реестра прокси,
отменяя его задачу. Маркеры комнат и оставшиеся формы маршрутизации
по-прежнему блокируют удаление.

В Steam 1.67.2 событие удаления у Transform сначала собирает прямых
детей в порядке прикрепления, затем разрывает каждую связь и в конце
освобождает привязку самого удаляемого объекта. В список попадают также
привязки без занятия слота и связи с костями. У детей сохраняются
собственные GUID, локальные позиции и повороты. После снятия связи эти
координаты становятся мировыми. Явный вызов
[`Slots_DetachFromParentImpl`](Slots.md) дополнительно запоминает и
восстанавливает прежнюю мировую позу. При уничтожении этот шаг отсутствует,
поэтому матрица предыдущего слота или кости для разрыва связи не требуется.

У каждого отделившегося объекта освобождается занятый слот, прекращается
наследование видимости, положения на участке и состояния снега от
удалённого родителя. Вложенные связи продолжают действовать от нового корня.
Эффект Swarm освобождает привязку к скелету и сохраняет состояние запуска
до собственного вызова остановки или удаления. Это покрывает случай удара
метеорита, при котором сохранённый и динамический объекты одновременно
прикреплены к одному слоту без его занятия.

На событие `0x06` с приоритетом 1 подписан и компонент SACS.
Для каждого драйвера из списка компонента `+0x8..+0xC` он снимает
анимации драйвера с участников и отпускает ссылку компонента.
Если на драйвер ещё ссылается
таблица дескрипторов, `vt+0xD4` с тегом `0x20` снимает его дескриптор,
и вторая `Release` отпускает ссылку таблицы. Затем список очищается.
В список попадают драйверы, полученные через `SACS_AcquireDriverNoYieldImpl`
на этом объекте, и сохранённые драйверы, которые
перечислил загрузчик компонента. OpenHood помнит владельца
каждого полученного драйвера и индексы NOBJ из сохранённого компонента.
При удалении владельца он снимает дескрипторы этих драйверов, поэтому
дескрипторы в руках управляемого кода больше не разрешаются. Клипы,
запущенные драйвером, хранятся только в нём и уходят вместе с ним.

## Статус

### Готовность детальных участков

В TS3W 1.67.2 `World_LotSetDetailPriority` ищет участок по идентификатору.
Если менеджера участков нет или участок не найден, вызов ничего не меняет.
Иначе он записывает приоритет в `Lot+0xC4`. При обновлении мира движок
выбирает кандидатов с учётом активного участка, позиции камеры и бюджета.
При включении детального представления он записывает `Lot+0xC1` выбранного
участка. Скрипты Aurora Skies при
активации передают идентификатор `0xFFFFFFFFFFFFFFFF` с приоритетом 0.
OpenHood так же пропускает идентификаторы, которых нет среди участков мира.

На этапах `0x12`–`0x14` детальный загрузчик ждёт завершения обхода живых
объектов участка, подготовки геометрии стен и готовности комнатных расчётов
освещения. Обработчик геометрии просматривает этажи участка, обновляет
вырезы стен и флаги отрисовки, отправляет событие `0x068F4078`.
Получатель записывает состояние загрузчика в `LotRenderer+0x30`.
Проверка стен читает флаги готовности блоков, проверка освещения —
состояние задач `LotLightingManager`. На этапе `0x15` `LotRenderer`
отправляет событие `0xB5AF4D60` с GUID участка и новым состоянием.
Получатель сверяет GUID и записывает состояние в `Lot+0xC2`.
При выгрузке детальной сцены отправляется то же событие с нулём.
Для селектора 0 монитор загрузки ждёт, пока у всех запрошенных участков
появится подтверждение готовности. При ненулевом идентификаторе проверяется
только этот участок.

#### Ожидание узлов выбранного участка

Управляемый `World.WaitForLot` объединяет `Sim = 0x00200000` и
`Object = 0x01000000` согласно двум переданным флагам. Маска проверяется
после готовности детального представления. Отсутствие менеджера возвращает
ложь. Если менеджер есть, а участка нет, задача получает истину.

Для существующего участка и ненулевой маски движок отдельно регистрирует
запрос в очереди сцены. Первый опрос приостанавливает задачу даже при
пустом наборе узлов. После обновления моделей проверяются поддеревья
обычных этажей, от нулевого до первого пропуска. В кадр камеры узлу попадать
необязательно. Достаточно пересечения типа узла с маской и любого из двух
признаков ожидания — сборки модели (`0x2`) или незавершённого перехода
на другой уровень детализации (`0x40`). В сумме проверяется маска
`0x42`. [Общее ожидание сцены](GameUtils.md#сборка-моделей-sim-и-готовность-сцены)
проверяет только `0x2`. Отказ первичного ресурса без замены снимает ожидание
этого ресурса. Сам отказ остаётся в диагностике кадра. Число запросов
текстур всего мира в проверку не входит.

В OpenHood каждый ожидающий скрипт сохраняет номер первого подходящего
обновления. Рендерер отмечает и отдельные маски, и их объединение. Два
обновления, в которых поочерёдно заняты симы и предметы, не завершают
совмещённый запрос. После одновременного освобождения всех выбранных
узлов результат сохраняется до возобновления задачи. Следующий запрос
снова требует свежего наблюдения. Для активного окна учитывается его
собственный ракурс. Для остальных загруженных участков обновление
выполняет тот же поток рендера вне окна. Тайм-аут общего ожидания
`GameUtils` здесь не применяется.

Источник — локальный анализ `ScriptCore.World` и обработчиков сцены
версии 1.67.2.

#### Освещение комнат участка (этап `0x14`)

`LotLightingManager` (объект `0xD8` байт) создаётся на этапе 1
детального загрузчика, если у мирового менеджера выставлен байт
`+0x151`. Конструктор мирового менеджера выставляет его вместе
с `+0x148`. Менеджер хранится в `LotRenderer+0x23C`. Инициализация
проходит этажи участка от `Lot+0x17C` до `Lot+0x17C + Lot+0x184 - 1`.
Для каждого этажа она создаёт `LightingSolver`.
Решатель настраивается по описанию участка `Lot+0x364` и номеру
этажа, затем попадает в очередь менеджера `+0x1C`. При настройке решатель
запоминает этаж в `+0x88` и размеры участка `+0x264` и `+0x268`. Ещё он
заводит три слоя `+0x160` с шагом `0x40`. Поле `+0x4C`
менеджера отмечает активный участок мира.
Менеджер передаёт этот признак всем решателям.

Этап `0x14` ждёт готовности всех решателей в очереди. Для каждого
решателя действуют следующие условия.

- выключенный решатель (`+0x81 == 0`) готов сразу;
- решателю неотрицательного этажа (`+0x88 >= 0`) нужны ненулевые `+0x2FC`
  и `+0x2A4`;
- у каждой комнаты из таблицы `+0x230` запрашивается готовность с аргументом 0.

Комната (`Lighting/LightingRoom`) не готова, пока её состояние `+0x104`
равно 4. Исключения: этаж решателя выше порога `+0x284` либо выставлен
флаг комнаты `+0x18` при отрицательном этаже. После готовности этап
сбрасывает `+0x4F` менеджера.

Менеджер передаёт решателю в качестве порога `+0x284` значение
`LotRenderer+0x29C` — текущий показываемый этаж участка. Новый рендерер
ставит его в 0. Установка этажа принимает значения от `Lot+0x68` до
`Lot+0x6C + 1`. При обновлении рендерер ограничивает поле этим диапазоном.
Поэтому без расчёта готовы комнаты этажей выше показываемого. Также готовы
солнечные комнаты подвальных этажей и обычные комнаты этажей ниже
показываемого. Расчёт нужен комнатам показываемого этажа и солнечным
комнатам этажей от 0 до показываемого.

Флаги комнаты задаёт решатель. Флаг `+0x18` истинен у
комнаты 0 и у комнат из набора `mSunnyRoomIDs` менеджера (`+0x54`, слот
`+0x28` поставщика комнат). Флаг `+0x19` — членство в `mFoggyRoomIDs`
(`+0x70`). Набор `mBlackLitRoomIDs` — `+0x8C`.
Этап `0x10` детального загрузчика заполняет наборы из
данных комнат участка (`Lot+0x298`). Солнечные комнаты — первый список
индекса комнат `05512255:005122C9` (`+0xA8`). Туманные берутся из
вычисляемого списка `+0xD0`. В обоих случаях данные поступают через
рендерер участка в менеджер освещения.

Плитки решателя (`LightTile`, `0xD0` байт) лежат в сетке `+0x260`
размером `+0x264 × +0x268`. Создание плитки по клетке ставит решателю
флаг `+0x81`. После настройки решателя менеджер обходит все клетки
участка (`Lot+0x174 × Lot+0x178`) и четыре четверти каждой. Для каждой
четверти он передаёт решателю номер комнаты из менеджера комнат.
Решатель создаёт плитку и записывает номер в соответствующее поле
(`+0x7C`, `+0x90`, `+0xA4`, `+0xB8`). При смене номера комнаты запись
таблицы `+0x230` переносится. Сам объект `LightingRoom` создаёт только
поиск комнаты по точке. Запись таблицы без объекта комнаты
этап `0x14` не держит.

Уровень детализации плитки (`+0x08` описания уровня, 0–2) выбирает
значения из таблиц:

| Уровень | Тексели на клетку | Двойная ширина | Мягкие стены | Поле `b8` структуры `Detail` | База порога |
|---|---|---|---|---|---|
| 0 | 1 | 0 | 0 | 1 | 2.0 |
| 1 | 2 | 0 | 0 | 1 | 2.0 |
| 2 | 4 | 1 | 1 | 2 | 1.0 |

Порог света комнаты равен базе порога, умноженной на `0.0117647` (3/255).
У световой карты фиксированного размера ширина равна
`(двойная ширина ? 2 : 1) × тексели × 64`, а высота — `тексели × 64`.
Для переменного размера вместо 64 используются ширина и высота участка
в клетках. Обе величины округляются вверх до степени двойки от 16 до
2048 (в OpenHood это `texture_extent`). Первый флаг прохода проверяет
видимость через стены, второй — через объекты. Их читают из двух таблиц
байтов (`PASS_FLAGS` в OpenHood) по индексу `уровень + 3k`, где `k` — номер прохода.

Конструктор комнаты ставит её состояниям `+0x104` и `+0x100`
значение 4: комната ещё не рассчитана. Целевой класс комнаты
равен 2 выше порога `+0x284`. Для комнаты с флагом `+0x18` на отрицательном
этаже он тоже 2. Ниже порога без этого флага он равен 1, иначе 0. Активный
решатель (`+0x288 == 1`) для класса 0 берёт глобальную детализацию
`GLOBAL_DETAIL`, в остальных случаях расчёт ограничен детализацией 0.
При переходе к следующему уровню текущий уровень `+0xF4` переносится
в `+0x100` и выбирается следующий шаг `+0xF0`. Для шага 3 предусмотрен
отдельный запуск расчёта, для остальных — общий. Применение результата
копирует `+0x100` в `+0x104`. С этого момента комната перестаёт задерживать
этап `0x14`.

Сам расчёт комнаты выполняет пошаговый автомат по полю `+0xEC`.
Время каждого кадра автомат ограничивает таймером.

| Шаг | Операция | Переход |
|---|---|---|
| 0 | Подготовка комнаты | 1 |
| 1 | Блокировка текстур | 2 |
| 2 | Освещение стен | 3 |
| 3 | Обход прохода `+0x180` | 4 |
| 4 | Обход прохода `+0x270` | 5, с флагом `+0x18` — 6 |
| 5 | Обход прохода `+0x360` | 7 |
| 6 | Обход прохода `+0x450` | 7 |
| 7 | Обход прохода `+0x540` | 8 |
| 8 | Завершение расчёта и выбор следующего уровня | 9 |

Шаг 1 один раз за расчёт (`+0xE8`) блокирует текстуры уровня `+0xF4`.
Описание блокировки занимает 10 слов и содержит указатель на данные,
шаг строки и другие параметры. Оно копируется в `+0x680` для текстуры
пула стен (индекс 3), в `+0x1C4` и `+0x2B4` для текстур 0 и 1, в `+0x3A4`
для текстуры 2 при `+0x449`. При `+0x629` описания текстур общего набора
записываются начиная с `+0x584` с шагом `0x28`. Нулевой указатель любой
из текстур даёт `false`. Далее есть два расходящихся наблюдения. По
описанию блокировки шаг повторяется в следующем кадре, по описанию
переходов автомат сразу переходит к шагу 8. Это расхождение не проверено.
В OpenHood текстуры — массивы в памяти, которым блокировка не нужна.

Шаг 2 освещает стены. Номер текущей части списка `+0xD8` хранится в
`+0x630`, индекс куска этой части — в `+0x634`. Для каждой части стены
определяется число кусков. По куску и уровню строятся точки выборки.
Затем рассчитывается их освещение с атласом `+0x680`, обоими флагами
прохода 3, окружением `+0x640` и последним аргументом 0 (без цвета прохода).
После каждого куска проверяется бюджет кадра. Когда части
кончились, выполняется сглаживание. Освещаются все части
списка, в том числе те, которым пул не выдал места: их прямоугольник
остаётся нулевым.

Расчёт каждой точки завершается записью текселя в заблокированную текстуру.
Смещение от её начала равно `v · шаг + 4u` (`+0x22`, `+0x20` точки).
После сжатия яркости цвет упаковывается в `ARGB8`. На него влияют флаг
`+0x18` комнаты, масштаб `+0x160` и высотный множитель прохода. Цвет
прохода прибавляется, только если последний аргумент ненулевой.

Шаг 0 готовит проходы. Каждый проход занимает `0xF0` байт и содержит следующие поля.

- `+0x00` — вид поверхности;
- `+0x10` — вектор;
- `+0x34..+0x40` — прямоугольник плиток комнаты из `+0x1C..+0x28`;
- `+0xE4` — источник окружающего света;
- `+0x08` и `+0x2C` — параметры;
- `+0xE9 = 1` включает проход, `+0xEA = 0`.

Исходные векторы пола `(0, 1, 0)` и потолка `(0, −1, 0)` поворачиваются
матрицей комнаты `+0xF8`. Две записи окружающего света в `+0x640` и
`+0x660` получают яркость решателя `+0x98`. Для обычной комнаты первая
запись берёт цвет из `+0x110`.

| Проход | Вид | Вектор | Особенности |
|---|---|---|---|
| `+0x180` | 9 | вверх | у комнаты без `+0x18` флаги прохода 0 для объектов и стен |
| `+0x270` | 10 | вниз | `+0x290 = 3.0`, `+0x358 = 1`, флаги прохода 1 |
| `+0x360` | 9 | вверх | `+0x364 = 1` требует метку плитки у заслонки, флаги прохода 2 |
| `+0x450` | — | — | здесь не настраивается и пропускается шагом 6 |
| `+0x540` | 9 | вверх | только у активного решателя (`+0x288`), параметры `1` и `0x40`, `+0x62A = 1` |

В начале шага 0 подготавливаются наборы текстур, при активном решателе
также дополнительный набор. Затем расставляются метки плиток у заслонок
(см. ниже), записывается порог комнаты `+0x63C` и рассчитывается цвет
окружения `+0x110` обычной комнаты (у солнечной — ноль). Запись окружения
занимает 32 байта. В начале лежит яркость решателя `+0x98` (`float`),
с `+0x10` — цвет. Запись `+0x640` получает цвет комнаты, `+0x660` — ноль.
Флаг мягких стен `+0x639` и число текселей `t` берутся из таблицы уровня.
При инициализации передаются вид, вектор, рамка, окружение и параметры
`p8`, `p2C` для полей `+0x08` и `+0x2C`. Границы рамки `x₀, z₀, x₁, z₁` берутся
из полей комнаты `+0x1C`, `+0x24`, `+0x20`, `+0x28`. Прибавка к высоте
плитки `+0x20` равна 3.0 у прохода `+0x270` и 0 у остальных. Флаг `+0xE8`,
который добавляет цвет окружения при расчёте света, ставят отдельно.

*Метки у заслонок* (плитка `+0xCC`). Сначала у всех плиток
рамки комнаты, принадлежащих ей, метка снимается. Группы
`+0x40..+0x44` — это не группы источников, а кластеры заслонок объектов
комнаты (по одному на объект, члены в `+0x30..+0x34`). Каждая заслонка
кластера даёт прямоугольник клеток по своим точкам: координаты точек
отбрасывают дробную часть, а границы сравниваются как беззнаковые
числа от начальных `(80, 80, 0, 0)`. Прямоугольник расширяется на 1 во
все стороны (минимум не ниже 0, максимум не выше `+0x20`, `+0x28`), и
плитки комнаты внутри получают метку. Точки прямоугольной заслонки —
её угол и угол, сдвинутый на единичные оси по одной и по обеим (метки
покрывают квадрат 1 × 1 м от угла при любом размере), у пластины ещё те
же четыре точки, сдвинутые на толщину по нормали. Точки диска — четыре
точки обода по двум направлениям, построенным из нормали; если нормаль
одинаково далека от осей x и z (например, смотрит вверх), направления
в игре не определены, OpenHood берёт ось x.

*Обход прохода.* Сначала меняется `z` от `+0x38` до `+0x40`, во внешнем
цикле — `x` от `+0x34` до `+0x3C`. Обе границы включены. При флаге `+0xEA`
клетка обрабатывается в проходе направленных карт. В остальных случаях
вид расчёта зависит от флага солнечной комнаты `+0x18`. При этом флаге
и `+0x04 == 2` обрабатывается только граница рамки.
После каждой клетки проверяется бюджет кадра.

*Клетка обычной комнаты.* Для заданных прохода и координат `(x, z)` выполняются четыре шага.

1. У решателя должна быть плитка `(x, z)`, а в одной из семи масок
   `+0x48` должен стоять бит вида прохода (9 — пол, 10 — потолок).
2. При `+4 == 1` нужна метка у заслонок `+0xCC`.
3. При двойной ширине карты (уровень 2) и `+4 ≠ 1` строятся описатели
   по треугольникам (ниже). Иначе для плитки в комнате строится один
   описатель с началом текселей `(x·t, z·t)` клетки (`+0x40`, `+0x44`)
   и нулевыми сдвигами, где `t` — тексели уровня.
4. Для каждого описателя строятся точки выборки со стартом
   `(x, h + проход.+0x20, z)` (`h` — `+0x78` плитки) и матрицей комнаты
   `+0xF8`. Расчёт света получает точки, текстуру `+0x44` прохода, флаги
   `+0x30`, окружение `+0xE4` и флаг `+0xE8`.

*Клетка солнечной комнаты*: если плитка есть и ни у одного
её треугольника нет флага `+0x8E` (флаг `+0x18` комнаты треугольника,
маска `0xF`), клетка пропускается. Проход вида 10 требует плитку с
битом 10. Без плитки — один описатель с началом `(t·x − +0x24, t·z −
+0x28)` прохода, нулевыми сдвигами и стартом `(x, 0, z)`. С плиткой —
как у обычной комнаты, шаги 3–4. Расчёт границы рамки (`+4 == 2`) обрабатывает
только клетки на границе рамки (строго внутренние пропускаются) и всегда
берёт один описатель с началом `(t·x − +0x24, t·z − +0x28)` и стартом
`(x, 0, z)`.

*Описатели по треугольникам*. Треугольники плитки
— 4 записи по `0x14` байт с `+0x7C`: комната u32, `+0x84 = 0xA0A0A0A0`,
`+0x8A`, `+0x8C` — тексель u16, `+0x8E` — флаг `+0x18` комнаты. Каждый
ещё не взятый треугольник `q` своей комнаты открывает группу: в неё
входят все треугольники `q..3` с тем же текселем, и каждый добавляет к
сдвигам `0.05·(a, b)`. Направления строятся из таблиц
`A = (0, 1, 0, −1)` и `B = (−1, 0, 1, 0)`: главный сдвиг `(A ≠ 0 ? A :
−B, B ≠ 0 ? B : −A)`, второй `(A ≠ 0 ? A : B, B ≠ 0 ? B : A)`. По `q`
это `(1, −1)`, `(1, −1)`, `(−1, 1)`, `(−1, 1)` и `(−1, −1)`, `(1, 1)`,
`(1, 1)`, `(−1, −1)`. Начало описателя — тексель треугольника
`q`.

*Тексели треугольников.* При перестройке решатель для каждой плитки
копирует семь масок клетки в `+0x48..+0x55`, собирает комнаты и
размещает тексели с параметрами `(курсор, раздельно, 4)`.
Курсор — поле `+0x20` записи уровня с `+0x1E0`. Признак «раздельно»
зависит от соседей. У первой маски соседа стоит бит 4 у `(x−1, z)` или
`(x, z−1)`, либо бит 6 у `(x+1, z)` или `(x, z−1)`.

Размещение учитывает только первую маску плитки. Группы треугольников
сначала все равны `f` («раздельно» ? 1 : 0), шаг `n = 1`. Бит 4: группы
1 и 2 становятся `f + 1`, `n = 2`. Бит 6: к группе 2 прибавляется `n`,
группа 3 становится `f + n`. Группа 0 получает тексель сетки `(x·4, z·4)`
(u16). Каждая другая группа один раз берёт блок курсора `(u, v)`, и её
треугольники получают `(u + 1, v + 1)`. Блок берётся заново, пока его `u`
равен 0. Кэш блоков рассчитан на четыре группы. Группа 4 (раздельно и
оба бита) читает за его концом: столбец — значение из сохранённой точки возврата,
строка — пустой столбец группы 0. Её тексель всегда `(0x7E74, 1)`, и
OpenHood повторяет это.

Курсор уровня использует число текселей `t` и округление `texture_extent`
из расчёта размера карты. Правая граница равна
`X = texture_extent(ширина·(двойная ? 2 : 1)·t)`, левая —
`X − texture_extent(ширина·t)` (правая половина двойной карты),
низ — `texture_extent(высота·t)`, шаг блока — `t + 2`. Курсор выдаёт блоки по
строкам. Блок, не влезающий справа, переносится на следующую строку,
а не влезающий снизу — в начало карты.

*Биты пола и потолка.* При записи метки комнаты в треугольник решатель
ставит во всех семи масках биты `0x600` (9 и 10), если комната обычная.
У солнечных комнат (метка 0 или комната из `mSunnyRoomIDs`) маски
остаются прежними. В треугольники метки записывается также `+0x8E`.
При смене солнечности комнаты решатель обновляет биты её клеток по тем же правилам.

Проход без `+0xE9` шаг автомата завершает сразу.

Ветку направленных карт `+0xEA` включает только проход `+0x540`. На шаге 0
записывается `+0x62A = 1` (его `+0xEA`). Поле `+4` прохода пишется только
у `+0x360` (`+0x364 = 1`), поэтому расчёт границы рамки (`+4 == 2`) в этой
сборке не вызывается. Сдвиг `+0x24`, `+0x28` всегда нулевой, его записывает
только конструктор прохода.

При подготовке прохода на шаге 0 `p8 = t` (тексели уровня), `p2C` —
расчётная ширина карты; у `+0x540` — `1` и `0x40`. Проход `+0x360`
включён (`+0x449`, его `+0xE9`), только если у комнаты есть группы
заслонок (`+0x40 ≠ +0x44`) и решатель активен (`+0x288`). Для
солнечной комнаты шаг 0 завершается после `+0x270`. Флаги `+0x180` и
`+0x270` остаются от конструктора (нули), `+0x360` и `+0x540` не
настраиваются. При обходе включённого прохода для плитки обычной
комнаты решатель берёт описатели треугольников или общий описатель
плитки. Для точек и вкладов источников предусмотрены раздельные буферы.
После построения точек рассчитывается и записывается освещение плитки,
затем проверяется бюджет кадра.

Построение выборки раскладывает плитку на точки до расчёта света.
Сетка — `N × N`, где `N` — тексели на клетку из описания уровня. Каждая
точка (48 байт) хранит положение, нормаль и номер текселя (`+0x20`,
`+0x22`); переводит её матрица плитки `M` (строки `r0`, `r1`, `r2`,
перенос `+0x30`). Порядок вычислений:

- `inv = 1 / N` (x87, сохраняется как `float`), `h = inv · 0.5`;
- шаг строки `(0·r0 + 0·r1) + inv·r2`, шаг столбца `(inv·r0 + 0·r1) + 0·r2`;
- начало `p₀ = (h + s.x, s.y, h + s.z)`, где `s` — начальный сдвиг;
  первая точка `((p₀.x·r0 + перенос) + p₀.y·r1) + p₀.z·r2`;
- строки `i` (внешний цикл) и столбцы `j` (внутренний) идут
  накопленными суммами шагов;
- на диагоналях к точке прибавляется сдвиг: при `j = i` —
  `(0·r1 + a.x·r0) + a.y·r2` из вектора `+0x10` первого аргумента, при
  `j = N − 1 − i` — то же для `+0x20`. Это отводит точки от углов;
- нормаль — `+0x10` описания плитки с `w = 0` (без «заворота»), тексель —
  `(u + j, v + i)`.

В OpenHood точки строит `FloorTile::samples`. Свет каждой точки рассчитывается в три этапа.

1. Решатель суммирует вклад источников комнаты (`+0xC8..+0xCC`). Для
   каждого источника виртуальный метод `+0x4C` даёт цвет в точке по её
   положению и нормали. Источник с суммой каналов ниже порога комнаты
   `+0x63C` пропускается. Порог рассчитывается при подготовке комнаты.
   Первый флаг прохода включает проверку стен по отрезку из метода
   `+0x24`, второй — проверку объектов. Видимый вклад умножается
   на найденный коэффициент и прибавляется. Если в плитке не меньше
   четырёх точек, решатель вычисляет их центр и строит две таблицы
   видимости для стен и групп заслонок.
2. Для «солнечной» комнаты (`+0x18`) цвет — сама сумма с альфой 0.
   Для обычной:
   - `S = сумма × +0x160`;
   - при сжатии яркости (`compress`) берётся среднее `l = (S.x + S.y + S.z) · ⅓`. При
     `l ≥ 0.01` `R = S · (2 / (1 + e^(−l)) − 1) / l` (вычисление через
     x87 `f2xm1`/`fscale`), иначе `R = S`;
   - `t = clamp((R.x + R.y + R.z) · ALPHA_SCALE, 0, 1)`, настройка `+0x2D0`
     равна 1.0.
   - высотный множитель равен `f = 2 · s · (p.y − h) · ⅓ + (1 − s)`,
     где `s = HEIGHT_WEIGHT` (`+0x2C8`, 0.16), `h` — первое поле прохода.
   - альфа `f · (1 − t)`; при флаге прохода к `R` добавляется
     `альфа × (проход + 0x10)`.
3. Каналы `(R, альфа)` ограничиваются сверху единицей и упаковываются
   в `ARGB8` (`pack_argb`). Произведение `v · 255` округляется к ближайшему чётному
   (прибавление `1.5 · 2²³`), байты идут как `A R G B` от старшего.

Глобальный объект настроек освещения создаётся при статической
инициализации. После конструктора два соседних флага получают 1 и 0
соответственно. С `+0x190` идут пары «`float`, обработчик изменения».
Методы источников читают значения без преобразований. В таблице
приведены значения по умолчанию и соответствующие константы OpenHood.
Прочерк означает, что назначение поля здесь не установлено.

| Параметр | Смещение | Значение |
|---|---|---|
| `ATTENUATION` — затухание | `+0x190` | 1.0 |
| `LIGHT_SCALE` — масштаб света | `+0x198` | 0.075 |
| — | `+0x1A0` | 0.2 |
| — | `+0x1A8` | 0.1 |
| `WINDOW_SOFTEN` — смягчение у окна | `+0x1B0` | 1.0 |
| `WINDOW_SKY_SCALE` — яркость света неба | `+0x1B8` | 5.0 |
| `WINDOW_RANGE` — дальность окна | `+0x1C0` | 15.0 |
| — | `+0x1C8` | 15.0 |
| `WINDOW_SKY_HIDDEN_SUN` — солнце скрыто | `+0x1D0` | 1.5 |
| `WINDOW_SKY_VISIBLE_SUN` — солнце видно | `+0x1D8` | 1.0 |
| `SUN_SHAFT_SCALE` — масштаб луча | `+0x1E0` | 64.0 |
| `WINDOW_GROUND` — цвет земли | `+0x1F0` | (0.2, 0.25, 0.2, 0.2) |
| — | `+0x210` | 1.0 |
| `WINDOW_SATURATION` — насыщенность неба | `+0x218` | 0.5 |
| — | `+0x220` | 0.35 |
| — | `+0x228` | 0.75 |
| — | `+0x230` | 0.2 |
| — | `+0x238` | 0.3 |
| — | `+0x240` | 0.125 |
| — | `+0x248` | 1.0 |

Остальные поля `+0x250`..`+0x3A0` заполняются там же. Перезапись этих
значений из ресурсов пока не проверена.

Точечный источник `BareBulb` рассчитывает вклад в точке `p` с нормалью `n`
через метод `+0x4C`. У вида 11 своя реализация этого метода.

- `d = P − p`, где `P` — положение источника (`+0x120`); `d² = |d|²`;
- обратный корень `r = rsqrtps(d²)` уточняется одним шагом Ньютона:
  `r' = r + 0.5·r·(1 − d²·r²)`;
- затухание `a = rcpps(k·d²)` с шагом Ньютона `a' = a·(2 − k·d²·a)`,
  где `k` — `ATTENUATION`;
- косинус `c = dot(d·r', n)` по трём каналам, затем
  `c' = max(0, c·(1 − n.w) + n.w)`;
- скаляр `яркость (+0x130) × (+0x10).x × c' × a' × LIGHT_SCALE`,
  ограниченный сверху `LIGHT_LIMIT` (2.0).
- результат — скаляр, умноженный на цвет `+0xE0`.

Положение и направление в мире задаёт метод преобразования источника
с реализацией для каждого вида. Матрица 4×4 копируется в `+0x30`,
`+0x120 = M · (+0x110)` с переносом, `+0x170 = M₃ₓ₃ · (+0x160)`.
Затем вызываются виртуальные `+0x50` и `+0x44`. Локальное направление
`Spot` — `0 − LITE.направление`, нормированное двумя шагами
Ньютона.

`Spot` и `ShadedLamp` повторяют формулу
`BareBulb` до скаляра. Вместо постоянного цвета `+0xE0` они берут цвет
от направления `v = −d·r'` (от источника к точке):

- для `Spot` `t = clamp((dot(+0x170, v) − +0x158) · +0x154, 0, 1)`,
  цвет `t · +0xE0`. Это мягкий край конуса шириной 12°.
- для `ShadedLamp` при аргументах `(v, s = 1)` `a = (dot(+0x1A0, v) − +0x174) · 5`,
  `b = (dot(+0x190, v) − +0x170) · 5` (`5` — `SHADE_SLOPE`).
  Здесь `+0x1A0 = M₃ₓ₃ · (+0x180)`, `+0x190 = −(+0x1A0)`. Если `a ≥ 1`
  или `b ≥ 1` — цвет `+0xE0`. Если `a ≤ 0` и `b ≤ 0` — цвет
  `+0xE0 · +0x150 · s` (цвет абажура). Иначе `m = a` при `a > 0`, иначе
  `m = b`, и цвет `+0xE0 · (+0x150 · s · (1 − m) + m)`.

`Tube` берёт отрезок `A = +0x120`, `B = +0x170`
(`e = B − A`, `w = p − A`, `t = dot(e, w)`). Вектор от ближайшей точки отрезка определяется положением проекции.

- `t < 0` — `u = p − A`;
- `t > (+0x1A0)²` — `u = p − B`;
- иначе `u = w − e · t / |e|²` (деление `divps`).

`u` нормируется обратным корнем с двумя шагами Ньютона. Длина равна
`r · |u|²`, а при `|u|² = 0` — нулю. Затухание и скаляр считаются как у
`BareBulb`, но без косинуса, и умножаются на цвет `+0xE0`. Косинус
обработчик `Tube` применяет в конце по формуле `max(0, dot(−u_норм, n)·(1 − n.w) + n.w)`.

Площадные источники не смотрят на нормаль точки. Они переводят
`v = P − p` в оси источника: `q = (dot(+0x170, v), dot(+0x190, v),
dot(+0x180, v))`. Ближайшая точка `c` лежит в плоскости `z = 0`:

- `RectArea`: `c = (clamp(q.x, ±h.x), clamp(q.y, ±h.y), 0)`,
  где `h = +0x1A0`;
- `DiscArea`: `c = (q.x, q.y, 0)`. Если
  `|c|² > +0x1A0`, то `c` масштабируется до радиуса `+0x1A4` через
  `rcpps(√|c|²)` с шагом Ньютона.

Расстояние `√|q − c|²` (точный `sqrtps`), затухание `rcpps` с шагом Ньютона,
скаляр `яркость × (+0x10).x × затухание × LIGHT_SCALE` с ограничением 2.
Цвет равен `clamp(норм(q − c).z, 0, 1) × +0xE0`, нормирование с двумя
шагами Ньютона.

Оконные источники (`RectWindow`, `CircleWindow`)
без бита `+0x100 & 0x20` дают ноль. Иначе `RectWindow` переводит
`v = P − p` в оси окна: `q = (dot(+0x190, v), dot(+0x1B0, v),
dot(+0x1A0, v))`. Дальше путь выбирает виртуальный `+0x1C`
с режимом 1. Он истинен, если у окна нет объекта (`+0xC0`/`+0xC4` равны
нулю) или если объект окна найден и проходит проверку окна в менеджере.

- При истинном результате берётся свет соседней комнаты в точке `q`. При `q.z ≤ 0` он нулевой. Иначе
  `a = rcp(|q|² + 1)` с шагом Ньютона, `s = WINDOW_SOFTEN` (1.0). При
  `s > q.z` множитель `a · q.z · rcp(s)`, иначе `a`. Цвет — `+0x150 ×`
  множитель. Затем он умножается на 1.2 и на косинус
  `max(0, dot(n, u)·(1 − n.w) + n.w)`, где `u = норм(v)` с двумя шагами Ньютона.
- При ложном результате виртуальный метод `+0x54` даёт цвет солнечного луча,
  к которому добавляется свет неба. У каждого слагаемого свой косинус
  по той же формуле. Их сумма умножается на `+0x10`. В расчёте участвуют
  настройки `+0x1E0`, `+0x1F0`, `+0x1B0`–`+0x1D8` и `+0x218`.

Состояние солнца окна обновляет виртуальный `+0x38`. Он
берёт глобальное окружение рендерера и копирует направление солнца
из `+0x140` в `+0x1D0`, а цвет солнца из `+0x130` в `+0x1F0`. Следующие
операции переводят эти значения в систему координат окна.

- `+0x180 = (dot(+0x190, s), dot(+0x1B0, s), dot(+0x1A0, s))`, где
  `s = +0x1D0`;
- `+0x1F0 ×= +0x1C0` (пропускание окна);
- `+0x1E0` сначала `(0.1, 0.3, 1.0, 0.1)`; при наличии `WorldManager` его
  заменяет цвет из `WorldManager+0x74` с ключом
  3, если `+0x180.z ≥ 0`, иначе 2. Затем `+0x1E0 ×= +0x1C0`;
- `+0x200` (солнце видно) — истина при `+0x180.z ≥ 0`;
- `+0x180 = (0 − +0x180) · 8`. Если после этого `+0x180.y > 0`, то
  `+0x200` сбрасывается и `+0x1F0 = 0`.

Солнечный луч через окно в точке `q` складывает свой цвет в общий
и отдаёт направление и покрытие:

- при яркости окна `+0x220 < 0.0001`, `q.z ≤ 0` или сброшенном `+0x200`
  вклада нет;
- `z = +0x180.z`; при `|z| < 10⁻⁶` вклада нет. `t = −q.z · rcp(z)`
  с двумя шагами Ньютона; при `t < 0` или `t > 1` вклада нет;
- точка входа `h = +0x180 · t + q`, края `c = clamp(1 − (|h| − +0x210 + 1)
  · 0.66, 0, 1)` по осям, край `c.x · c.y`;
- наклон `g = clamp(3 · |dot(+0x1A0, +0x1D0)| − 1, 0, 1)`;
- покрытие `k = g · c.x · c.y`. При `k > 0` цвет
  `+0x1F0 · SUN_SHAFT_SCALE (64) · k`, направление `+0x1D0`.

Свет неба через окно рассчитывается в точке `q`.

- при `q.z ≤ 0` вклада нет;
- `u = норм(q)` с двумя шагами Ньютона, `в = (u.y + 1) · 0.5`;
- `R = WINDOW_RANGE` (15), `f = (R − √|q|²) · rcp(R)` с шагом Ньютона; при
  `f ≤ 0` вклада нет, `f` не больше 1. При `WINDOW_SOFTEN (1) > q.z`
  `f ← f · q.z · rcp(1)`;
- цвет неба `C = +0x1E0`, яркость `l = 0.21·C.x + 0.67·C.y + 0.12·C.z`,
  ослабленный цвет `C' = (C − l) · WINDOW_SATURATION (0.5) + l`;
- цвет `C' · в + (1 − в) · WINDOW_GROUND`, где `WINDOW_GROUND` — цвет земли
  `(0.2, 0.25, 0.2)`;
- множитель `WINDOW_SKY_VISIBLE_SUN` (1.0) при видимом солнце `+0x200`, иначе
  `WINDOW_SKY_HIDDEN_SUN` (1.5);
- затем `× +0x208 (площадь окна) × WINDOW_SKY_SCALE (5) × f`.

Конструктор прямоугольного окна задаёт цвет `+0x150` равным 0.7.
У круглого окна (`CircleWindow`) есть несколько отличий.

- при истинном `+0x1C(1)` или сброшенном бите `+0x100 & 0x20` вклад
  нулевой — слагаемого соседней комнаты нет;
- иначе сумма солнечного луча и того же света неба с их косинусами
  умножается на `+0x10`,
- обновление солнца масштабирует `+0x180` на 64 и сохраняет солнечный свет
  при `+0x180.y > 0`,
- луч не проверяет `+0x220`, края считает как
  `clamp(1 − (|h| − +0x210 + 0.25) · 2, 0, 1)` и не умножает на наклон.

Конструктор круглого окна берёт `+0x20` в `+0x170`, `+0x2C` в `+0x160`, квадрат
`+0x38` в `+0x220` и ставит цвет 0.7. Поля `+0x208` и `+0x210` он не
задаёт. Источник этих полей для круглого окна ещё не найден. При обновлении
новый цвет принимается, если сумма `|новый − старый|` по трём каналам
больше 0.01. Для этого менеджер выбирает по объекту и уровню связь окна
с соседней комнатой и берёт её цвет `+0x200`. Для солнечной соседней
комнаты цвет нулевой. Так окно переносит свет из соседней комнаты.

`rsqrtps` и `rcpps` дают приближённый результат, зависящий от процессора.
Поэтому побитовое совпадение возможно только с тем же приближением;
формула с шагом Ньютона воспроизводится точно. Радиус действия точечного
источника равен `√(яркость / (k · 0.03921568766236305))`. От положения
источника откладывается `±радиус` в `+0x134..+0x140`.

Шаг 1 выделяет комнате места в атласе световой карты уровня
и копирует описания блоков по 10 слов.
поверхность 3 — в `+0x680`, 0 — в `+0x1C4`, 1 — в `+0x2B4`; при `+0x449`
поверхность 2 — в `+0x3A4`; при `+0x629` — ещё блоки с `+0x584`. Пустой
блок означает неудачу. Признак `+0xE8` ставится после первого успеха, и
повторный вызов сразу возвращает успех. Шаг 2 проходит части
комнаты из списка `+0xD8..+0xDC`. Для каждой части строятся точки
выборки, освещение записывается в блок `+0x680`, проверяется бюджет
кадра. Шаг использует флаги объектов и стен прохода 3.
После всех частей результат сглаживается (ниже).

Часть комнаты на шаге 2 — стена. Описание детали `d` у части лежит в
`+0x28 + 16·d`: ширина и высота стены в текселях (`W`, `H`), затем
`w` (`+0x30`) и `h` (`+0x34`). Стена режется на `3 × (+0x24)` кусков.
Кусок `i` — столбец `i mod 3`, строка `i / 3`.
Внешний цикл идёт по `b = 0..h`, внутренний — по `a = 0..w`. Последний
столбец (2) берёт на одно `a` больше, последняя строка (`+0x24 − 1`) — на
одно `b` больше. Построитель точек получает вдоль стены `x = h·(i / 3) + b`, а по
высоте `y = w·(i mod 3) + a`. Столбцы идут вверх по стене (три по метру
этажа), строки — вдоль неё (по клетке). Точка выборки для `(x, y)`
содержит положение, нормаль и координаты на атласе.

- положение `+0x110 + +0xF0 · (x + 0.5) / W + (0, 3 · y / H, 0)` — начало
  стены, её направление и высота этажа 3; по высоте без сдвига на
  половину текселя;
- нормаль `+0x150`;
- тексель атласа `(u₀ + x, v₀ + H − y − 1)`, где `(u₀, v₀)` —
  16-битные поля `+0` и `+4` блока `+0x58 + 32·d`.

**Части стен комнаты.** При перестройке старые части удаляются с параметром 1.
В клетках комнаты снимаются отметки `+0x58[k]` для видов, обращённых в эту
комнату. Затем построитель отрезков принимает параметры `(dx, dy, k)`
для видов 0, 1, 3, 2, 6, 7, 4, 5 с шагами `(1, 0)`, `(1, 0)`,
`(0, 1)`, `(0, 1)`, `(1, 1)`, `(1, 1)`, `(1, −1)`, `(1, −1)`.

Клетка сетки решателя (`+0x260`, ряд `+0x264`) делится на
четыре треугольника. Комнаты треугольников лежат в `+0x7C`, `+0x90`,
`+0xA4` и `+0xB8`. Клетка в комнате, если ей принадлежит
любой треугольник. Стена вида `k` смотрит в комнату, если в
неё смотрят:

| Вид | Треугольники |
|---|---|
| 0 | `+0x7C` |
| 1 | `+0xA4` |
| 2 | `+0x90` |
| 3 | `+0xB8` |
| 4 | `+0x7C` и `+0xB8` |
| 5 | `+0xA4` и `+0x90` |
| 6 | `+0x7C` и `+0x90` |
| 7 | `+0xA4` и `+0xB8` |

В `+0x48` у клетки семь 16-битных масок слоёв; бит `k` значит «стена вида
`k` в этом слое».

Построитель отрезков обходит комнату (угол `+0x1C`, `+0x24`, размер `+0xC0 × +0xC4`).
Строки идут снизу вверх при `dy > 0`, иначе сверху вниз (для видов 0 и 1
тоже). Столбцы идут слева направо. Клетка в комнате, у которой бит `k`
есть хоть в одном слое, начинает отрезок. Отрезок растёт
шагом `(dx, dy)`, пока клетка:

- в пределах комнаты и в ней;
- стартовая клетка ещё не отмечена (`+0x58[k] == 0`);
- в каждом слое бит `k` такой же, как у стартовой;
- смотрит в комнату.

Отрезок из `n > 0` клеток даёт часть с параметрами `(x, y, n, k, слои)`, где
слои — семь признаков бита `k` у стартовой клетки. Затем
обход идёт к следующему столбцу, а не через `n`.

Запись части занимает `0x160` байт. Поля `+0x14`, `+0x18` задают клетку
участка, `+0x24 = n`, `+8 = k`, признаки слоёв хранятся в `+0xC..+0x12`.
Разметка отмечает часть в `n` клетках по шагу вида (`+0x58[k]`, а `+0x20[k]` — номер клетки в части).
Высота пола — `уровень·3` (`+0x88` решателя) для улицы (`+0x18`), иначе
`+0x78` стартовой клетки комнаты (0 вне комнаты). Начало `+0x100` и
направление `+0xE0` по виду, где `X`, `Z` — клетка, а `x87` складывает
целое со сдвигом и округляет один раз:

| Вид | Начало | Направление | Поворот |
|---|---|---|---|
| 0 | `(X, h, Z + 0.05)` | `(n, 0, 0)` | нет |
| 1 | `(X, h, Z + 0.95)` | `(n, 0, 0)` | да |
| 2 | `(X + 0.95, h, Z)` | `(0, 0, n)` | нет |
| 3 | `(X + 0.05, h, Z)` | `(0, 0, n)` | да |
| 4 | `(X, h, Z + 0.9647)` | `(n, 0, −0 − n)` | да |
| 5 | `(X + 0.0353, h, Z + 1)` | `(n, 0, −0 − n)` | нет |
| 6 | `(X + 0.0353, h, Z)` | `(n, 0, n)` | да |
| 7 | `(X, h, Z + 0.0353)` | `(n, 0, n)` | нет |

Для видов 1 и 4 используются постоянные сдвиги 0.95 и 0.9647. `+0x120` = начало +
направление. Мировые `+0x110`, `+0x130` получаются матрицей `+0xF8`, а
`+0xF0` — её поворотом. Нормаль `+0x150`: `v = norm(+0xF0)` (два шага
Ньютона), `u = (0, 1, 0)`. С поворотом берётся `(v.z·u.y − v.y·u.z,
v.x·u.z − v.z·u.x, v.y·u.x − v.x·u.y)`, без него — обратная разность. `w`
нормали равна 1, если стоит слой 6, иначе 0. Число текселей `t` по уровням
детализации равно 1, 2, 4. Размеры детали вычисляются так. Ширина куска
`w = t`, высота `h = t + 1` при длине клетки `|+0xE0| / n > 1` (диагональ),
иначе `h = t`. Размеры стены равны `W = n·h + 1`, `H = 3t + 1`.
В конце вызывается разметка клеток части с аргументом 0.

**Подготовка комнаты.** Улица (номер внешней комнаты в `+0xC`) занимает
всю сетку. Угол равен `(0, 0)`, размеры `+0xC0`, `+0xC4` равны ширине
`+0x264` и глубине `+0x268` решателя. Для прочих комнат берётся рамка
клеток (`+0xB0..+0xB4`, у клетки `+0x40`, `+0x44`). Поиск минимумов
начинается со 100, максимумов — с 0. Размер равен разности плюс 1.
Затем строятся части стен и выполняется дополнительная подготовка для
комнаты 0. После разметки частей комната регистрируется у владельца.
Вызываются обработчик разблокировки текстур с аргументом 0 и общий запуск
расчёта с номером комнаты. В конце `+0xF0 = 1`, `+0x168 = 5`, `+0xF4 = 0`.

**Разметка частей.** Сначала очищается общий набор ключей рёбер. Затем
размечается каждая часть списка `+0xD8`, а её заслонка (`+4`, если есть)
передаётся трассировщику `+0x30`. После обхода подсчитываются стыки.
Для каждой части выполняются три проверки.

1. Если стоит слой 2 у комнаты с флагом `+0x18` или слой 1 у прочих,
   каждая деталь `d` получает место в пуле текселей. Ширина равна `W`
   детали (`+0x28 + 16d`), прямоугольник записывается в `+0x58 + 32d`.
2. При слое 3 и флаге `+0x18` выделяется второе место размера `+0x48`
   в `+0xB8` из отдельного пула участка (`+0x290`). Устройство этого пула
   пока не установлено.
3. При слое 0 строится заслонка стены. Она получает часть и флаг пропуска,
   равный отрицанию результата проверки ребра (ниже).

*Пул текселей стен* (`Lighting/WallTexelPool`) —
один на детализацию у записи детали уровня (`+0x1C`, шаг записей
`0x40`), общий для всех комнат. Размер — 256 × 128, 512 × 256 и
1024 × 512. Пул режется на полосы высотой
`S = 3t + 1`, их `⌊H / S⌋`: 32, 36 и 39. Для каждой полосы хранится
свободная ширина, сначала `W` пула. Место ширины `w` даёт
первая полоса `i`, где свободно не меньше `w`. Прямоугольник —
`(W − свободно, S·i)` … `(W − свободно + w − 1, S·i + S − 1)`, свободная
ширина полосы уменьшается на `w`. Если места нет, пул начинается заново
(все полосы свободны, список выданных мест пуст) и пробует ещё раз. При
второй неудаче возвращается нулевой прямоугольник.

*Ключ ребра* строится по двум клеткам комнаты и виду стены `(x₀, z₀, x₁, z₁, k)`.
Конец части — `(x + dx·n, z + dz·n)`, шаг вида `(dx, dz)` берётся из
таблиц смещений по X и Z (в OpenHood `PART_STEPS`). Шаг равен `(1, 0)` для 0 и 1, `(0, 1)` для 2 и 3,
`(1, −1)` для 4 и 5, `(1, 1)` для 6 и 7. Из координат берутся минимумы и
максимумы. Вид 1 прибавляет 1 к обоим `z`, вид 2 — к обоим `x`, поэтому
две стороны одной стены дают один ключ. Байты от младшего: меньший `x`,
меньший `z`, больший `x`, больший `z`.

*Пропуск заслонки*. Если ключ уже есть в наборе, часть
пропускаемая: эту стену уже добавила её другая сторона. Иначе ключ
добавляется. Часть пропускаемая и тогда, когда оба её конца лежат вне
внутренних клеток комнаты: `1 ≤ x ≤ ширина − 1` и `1 ≤ z ≤ глубина − 1`,
сравнение знаковое. Пропускаемые стены луч не учитывает в проходе с
битом `+0xEC & 1`.

**Откуда сетка.** Каждому уровню соответствует свой решатель. При первой
записи в клетку он сохраняет координаты в `+0x40`, `+0x44`, задаёт высоту
0 и оставляет части пустыми. В сетку пишут три источника.

- *Комнаты*. Для каждой клетки участка (`+0x174 × +0x178`) и
  каждого треугольника `q = 0..3` запрос сетки комнат получает
  `(x, z, уровень, 1 << q)` и выбирает метку `q` из четырёх. Затем решатель
  по аргументам `(x, z, 1 << q, метка)` записывает её со знаковым расширением
  из `i16` в треугольник. Битам 1, 2, 4, 8 соответствуют поля
  `+0x7C`, `+0x90`, `+0xA4`, `+0xB8`.
- *Высота пола.* Когда меняется высота `h` вершины `(x, z)` сетки пола
  этажа, она записывается в `+0x78` соответствующей клетки, если у этажа
  есть сетка освещения (`+0x238`) и она включена (`+0x234`). Все правки,
  включая заливку этажа и лепку, проходят через общий обработчик высоты.
  Таким образом, `+0x78` клетки `(x, z)` — высота
  вершины `(x, z)` этажа из сетки высот пола `B125533A:0093D6D4`
  (`oh_formats::lot::HeightGrid::vertex`).
- *Стены.* В менеджере стен концы стены представлены шестью знаковыми
  байтами `(x₀, z₀, l₀, x₁, z₁, l₁)`. Клетка и тип стороны зависят
  от направления стены.

  | Условие | Клетка | Тип |
  |---|---|---|
  | `z₁ > z₀`, `x₁ > x₀` | `(x₀, z₀)` | `0x21` |
  | `z₁ > z₀`, `x₀ > x₁` | `(x₁, z₀)` | `0x12` |
  | `z₁ > z₀`, `x₀ = x₁` | `(x₀ − 1, z₀)` | 4 |
  | `z₀ > z₁`, `x₀ > x₁` | `(x₁, z₁)` | `0x23` |
  | `z₀ > z₁`, `x₁ > x₀` | `(x₀, z₁)` | `0x14` |
  | `z₀ > z₁`, `x₀ = x₁` | `(x₁, z₁)` | 1 |
  | `z₀ = z₁`, `x₁ > x₀` | `(x₀, z₀)` | 2 |
  | иначе | `(x₁, z₁ − 1)` | 8 |

  Тип — сумма стороны `+4` (1, 2, 4, 8, `0x10`, `0x20`) и номера `+8`.
  Обратный обход даёт ту же стену из соседней клетки. Сторона 1 сдвигает
  `x − 1`, 2 — `z − 1`, 4 — `x + 1`, 8 — `z + 1`. Сторона меняется на
  противоположную (1↔4, 2↔8, `0x10` и `0x20` остаются).
  Номер меняется по правилу 1→3, 2→4, 3→1, 4→2. Для обеих сторон
  решатель получает `(x, z, тип, …, слои)` и выбирает вид `k` по типу.

  | Тип | 1 | 2 | 4 | 8 | `0x12` | `0x14` | `0x21` | `0x23` |
  |---|---|---|---|---|---|---|---|---|
  | Вид | 3 | 0 | 2 | 1 | 4 | 5 | 7 | 6 |

  Решатель ставит или снимает бит `k` в каждом из семи слоёв
  и копирует маски в `+0x48` клетки. Удаление стены
  передаёт слои без единого признака и снимает бит.

Слои стены задаёт её каталожная запись (`9151E6BC`):

- 0–3 — флаги `+0x90 & 0x400`, `0x2000`, `0x4000`, `0x8000`.
  Слой 0 снимается, если у стены категории 2 любой конец не лежит под
  крышей своего этажа. Для проверки покрытия менеджер крыш участка
  (`+0x240`, `LotRenderer/RoofRenderManager`)
  берёт список крыш этажа (`+0x2C`, записи по `0x24` байта) и для
  каждой крыши вызывает грубую проверку `+0x48(x, z)`, затем точную
  проверку покрытия. Категорию 2 имеет только стена `Attic` (тип 2,
  `C8FBCFC530F5246A`);
- 4 — категория стены равна 2. Категория — 4 для `Platform`, иначе
  по типу `+0x88`: 2→2, 4→1, 7→6, 9→4, 10→3, 11→5, прочие 0;
- 5 — `+0x94 == 7`;
- 6 — стена `Pool` или `Fountain`. Проверка использует последний аргумент 1
  и ключи, полученные из FNV-хешей этих имён и типа `9151E6BC`.

Видимость источника для точки проверяет трассировщик комнаты `+0x30`.
Луч идёт от точки источника (его виртуальный метод `+0x24`) к точке
выборки. Множитель источника `k` начинается с 1.

**Стены.** При первом флаге прохода трассировщик проверяет список стен
источника в мягком режиме при `+0x639` комнаты и пропускает стены с битом
`+0xEC & 1`. Если луч задел хоть одну стену, `k` умножается на найденную
видимость; при `k < 0.01` источник скрыт.

Заслонка создаётся при разметке части стены и получает следующие данные.
вид `+0x10`, клетка `(x, z)` (`+0x14`, `+0x18`), длина в клетках `n`
(`+0x1C`), высота — `y` поля `+0x100` стены, матрица участка, нормаль
`+0x150` стены в `+0xD0`, бит `+0xEC & 1` из аргумента, бит `+0xEC & 2` из
байта `+0x11` стены. Концы по виду:

| Вид | Начало | Конец |
|---|---|---|
| 0 | `(x, z)` | `(x + n, z)` |
| 1 | `(x, z + 1)` | `(x + n, z + 1)` |
| 2 | `(x + 1, z)` | `(x + 1, z + n)` |
| 3 | `(x, z)` | `(x, z + n)` |
| 4, 5 | `(x, z + 1)` | `(x + n, z + 1 − n)` |
| 6, 7 | `(x, z)` | `(x + n, z + n)` |

Сумма целых считается на x87 и один раз округляется до `float`. Точка
переводится как `((x·r0 + r3) + h·r1) + z·r2`. Отрезок `A` (`+0x40`) —
`B` (`+0x50`), `A − B` в `+0x60`, длина `L = √|A − B|²` в `+0xE0`. Ещё два
отрезка продлены за концы: на 0.5 (`+0x70`..`+0x90`) и на 0.7072
(`+0xA0`..`+0xC0`), как `A + (A − B)/L·c` и `B − (A − B)/L·c`.

Трассировщик пересекает луч `p0 → p1` с отрезком в плоскости XZ (мягкий
режим берёт отрезок, продлённый на 0.5): `d = p1 − p0`, `o = p0 − A`,
`E = A − B`, `det = E.x·d.z − E.z·d.x`; при `det = 0` попадания нет.
`r = rcp(det)` с одним шагом Ньютона, `s = r·(E.z·o.x − E.x·o.z)` — доля
луча, `u = r·(o.z·d.x − o.x·d.z)` — доля стены. Попадание — когда у
`s + 0`, `u + 0`, `1 − s`, `1 − u` нет знакового бита. В мягком режиме у
стены с битом `+0xEC & 2` дополнительно проверяется высота. Для `o'` берётся
`o` с `y = 1`, затем `t = rcp(N·d)·(0 − N·o')`. Попадание засчитывается,
если `(t·d.y + p0.y) − A.y < 1`.

Пропускание мягкого попадания: `x = (0.5 − |u − 0.5|)·L / 0.5`,
`k = 1 − min(x, 1)`; в жёстком режиме `k = 0`.

При подсчёте стыков для каждого конца стены суммируется вклад всех стен
(включая её саму) — 1, если конец ближе к их концу, чем `√0.1` в
плоскости XZ, иначе 100, если `|P − A| + |P − B| < L + 0.1`.
Итог сохраняется в `+0xE4` (начало) и `+0xE8` (конец).

Трассировка стен для освещения начинается с видимости `v = 1`. Для каждой стены списка с
попаданием: при `k > 0.01` растёт число пройденных стен, а наибольший
стык берётся из `+0xE4` при `u < 0.5`, иначе из `+0xE8`. Затем
`v = min(v, k)`; при `k < 0.01` проход сразу заканчивается. Если после
всех стен наибольший стык больше числа пройденных стен, `v = 0` — так
закрываются углы.

**Объекты.** При втором флаге прохода трассировщик проверяет список групп
источника. Значение `k` всегда умножается на результат. При `k < 0.01` источник
скрыт. `inv = d / (d·d)`. Группа (64 байта в `+0x10` трассировщика) —
центр `c`, квадрат радиуса `+0x10`, члены `+0x30`..`+0x34`. Её члены
проверяются, если `|(c − p0)·d · inv − (c − p0)|² − r² < 0` (прямая, а
не отрезок). Каждый член даёт пропускание через свой метод `+0x14`
`(p0, p1)`, видимость умножается на него. При видимости `≤ 0.01`
проход заканчивается. Перед вызовом обработчики стен и объектов сбрасывают
кэш последней заслонки, поэтому при освещении он не используется.

Для прямоугольников `Lighting/Lighting3DOccluderRect` и дисков
`Lighting/3DDiscOccluder` предусмотрены свои методы расчёта пропускания.
У обеих одна плоскость, а при `+0x10 ≠ 0` — две параллельные (пластина).
Для пересечения отрезка `p0 → p1` есть отдельные проверки одной и двух плоскостей.

- `d = p1 − p0`, `dn = N·d`. При `max(−dn, dn) < 0.0001` (`PLANE_PARALLEL`)
  пересечения нет. Иначе `r = rcp(dn)` с шагом Ньютона.
- для каждой плоскости через точку `P`:
  `t = (0 − (p0 − P)·N)·r`; при `t < 0` промах. Иначе `H = d·t + p0` и в
  выход пишется `H − P` — даже если затем `(p1 − H)·d < 0` и это промах;
- нужен хотя бы один удачный ответ; для промахнувшейся плоскости остаётся
  значение по умолчанию из полей заслонки.

Без пересечения пропускание равно 1.

Прямоугольник: точки `+0x70`, `+0x80`, нормаль `+0x90`, оси `U` `+0xA0` и
`V` `+0xB0`, полуразмеры `+0xD0` (дорожки 0–1 для первой плоскости, 2–3
для второй), запасные смещения `+0xE0`, `+0xF0`. Для смещения `h`
плоскости `q = (U·h, V·h)`, `f = min(max(1 − ((|q| − s) + 0.15)·2, 0), 1)`
по дорожкам. Плоскость даёт `1 − f₁·f₀`; у пластины результат
`(1 − f₃·f₂)·(1 − f₁·f₀)`.

Диск: точки `+0x20`, `+0x30`, нормаль `+0x40`, квадрат радиуса `+0x70`,
запасные `+0x80`, `+0x90`. `g = ((|h|² − r²) + 0.0625)·4`, ограниченное
`[0, 1]`. У пластины результат `g_B·g_A`.

`maxps`/`minps` повторены с порядком операндов TS3W. Он важен только для
NaN.

Заслонки объектов берутся из записей `LITE` (см.
[lights.md](../formats/lights.md)). В мир их переводит виртуальный метод
`+0x18` с матрицей участка. Обозначения: `rot(v) = (x·r0 + y·r1) + z·r2`,
точка `((x·r0 + r3) + y·r1) + z·r2`, `norm(v) = v·rsqrt(v·v)` с двумя
шагами Ньютона `r + (1 − (r·r)·x)·(0.5·r)`.

Прямоугольник:

- `N = norm(rot(n))` (`+0x90`);
- `c₀ = rcp(√(u·u))` и `c₁ = rcp(√(v·v))` (`+0xC0`, `+0xC4`) — `rcpps`
  с двумя шагами;
- оси `U = rot(norm(u))`, `V = rot(norm(v))`;
- первая точка — образ `((0.5·c₀)·norm(u) + угол) + (0.5·c₁)·norm(v)`
  (`+0x70`), образ угла — в `+0x60`;
- полуразмеры `(0.5·c₀, 0.5·c₁, 0.5·c₀, 0.5·c₁)`, вторая точка
  `толщина·N + P₁`;
- запасные `(P − (c₀·U)·2) − (c₁·V)·2` для каждой точки. Это абсолютная
  точка, но пропускание считает её смещением, как TS3W.

Диск:

- центр — образ точки (`+0x20`), `N = norm(rot(n))` (`+0x40`), вторая
  точка `толщина·N + C`;
- вспомогательная ось `a` — орт наименьшей (со знаком, строго) компоненты
  `N`: `(1, 0, 0)`, `(0, 1, 0)` или `(0, 0, 1)`. Если строгого минимума
  нет (например, `N = (0, 1, 0)`), TS3W берёт неинициализированные байты
  стека, а OpenHood — нулевой вектор;
- `c = (a.z·N.y − a.y·N.z, a.x·N.z − a.z·N.x, a.y·N.x − a.x·N.y)`,
  `s = r²·5`;
- запасные `C + c·s` и `c·s + P₂`.

**Группы и списки.** Трассировщик комнаты (`+0x30`) хранит стены
(`+0`), группы (`+0x10`, по 64 байта) и списки по умолчанию: все стены
(`+0x48`) и все группы (`+0x58`). При наполнении комнаты трассировщик
создаёт отдельную группу для каждого объекта с заслонками. Он собирает
рамку из точек метода `+0x20` этих заслонок. Границы обновляются как
`min = minps(p, min)`, `max = maxps(p, max)`, начало `±16777216`.

- прямоугольник — образ угла `K` (`+0x60`), `c₀·U + K`,
  `c₁·V + K`, `(c₀·U + K) + c₁·V`;
- диск — центр мира `C`, `r = √(+0x70)` (x87), вспомогательный
  `a = (n.y, n.x, n.z)` из нормали записи `n` (`+0x60`, не мировой),
  `u = norm(n.z·a.y − n.y·a.z, n.x·a.z − n.z·a.x, n.y·a.x − n.x·a.y)`,
  `v = r·(n.z·u.y − n.y·u.z, n.x·u.z − n.z·u.x, n.y·u.x − n.x·u.y)`; точки
  `r·u + C`, `C − r·u`, `v + C`, `C − v`.

Сфера группы: центр `(max + min)·0.5`, радиус `R = √|max − min|²·0.5`,
`+0x10 = R²`, `+0x20 = (R + 0.8)²`.

**Списки на кусок.** При установленном флаге прохода и не менее чем четырёх
точках куска решатель строит списки для каждого источника. Центр куска
равен сумме положений `p + acc` от нуля, делённой на число точек.
Метод `+0x24` для всех видов источников даёт положение `+0x120`.

- Стены: все стены трассировщика по порядку,
  для которых проверка с отрезком 2 (продлённым на 0.7072) находит
  пересечение луча «центр → источник». Отрезок 2 тоже проходит проверку
  высоты; бит пропуска здесь не смотрится.
- Группы: `d = источник − центр`,
  `inv = d / (d·d)`. Группа берётся, если `|(w·d)·inv − w|² − (+0x20) < 0`
  при `w = C − центр`. Ещё нужно, чтобы `+0x20 > |источник −
  C|²` или `(C − источник)·d < 0`.

Для списков стен и групп выделены отдельные статические буферы.
Если кусок их не строил (меньше 4 точек), трассировщик берёт списки по
умолчанию.

**Сумма на кусок.** Решатель обходит точки куска (по `0x30` байт). Для
каждой он передаёт в расчёт вклада `(сумма, стены, группы, флаги, точка)`. Список
одного источника — 16-байтная запись `i` в списке куска. Нулевой указатель
(флаг прохода снят или точек меньше 4) значит «список по умолчанию».
Внутри для источника `i`:

1. `c = +0x4C(точка, нормаль)`; при `+0x63C > (c.z + c.y) + c.x`
   источник пропускается;
2. `k = 1`. При первом флаге проверка стен получает `(список, L, точка, &k)`,
   где `L` даёт метод `+0x24`. Проверка сбрасывает кэш и запускает трассировку
   с аргументами `(список, L, точка, +0x639, 1, 0)`. Если задета стена (`+0x9C`),
   применяется `k *= +0xA0`, а при `0.01 > k` источник скрыт.
3. При втором флаге после трассировки групп объектов применяется
   `k *= +0xA0` независимо от попадания и выполняется та же проверка.
4. `сумма += k·c`.

Тексель точки — `атлас + y·шаг + 4·x` по `+0x20`/`+0x22`. Цвет из суммы
получается при расчёте освещения (`shade_texel`), упаковку выполняет `pack_argb`.

**Наполнение комнаты менеджером освещения участка.**
Менеджер хранит хэш объектов со светом (`+0xDC`/`+0xE0` и `+0x98`/`+0x9C`).
У каждого объекта есть список записей (`+8`): номер комнаты `+0x1C`,
владелец `+0x20`, источник `+0x24`. Для комнаты с номером `+0xC`:

1. Менеджер сбрасывает группы трассировщика.
2. Собирает записи этой комнаты, у владельцев которых есть флаг `+0x90 & 1`.
   Для каждой записи создаёт группу.
3. Очищает список источников `+0xC8`, затем с последним аргументом 1
   проверяет все записи. Запись даёт источник при выполнении всех условий.
   - её комната совпадает;
   - у владельца есть флаг `+0x90 & 2`;
   - источник светит (`+0x100 & 0x20`);
   - сумма каналов цвета `(c.z + c.y) + c.x` не меньше 0.003,
   - вид `+0xB0 ≥ 3`; при флаге владельца `+0x90 & 4` подходит только
     `BareBulb` (вид 11).

   Источник добавляется в список и получает номер комнаты
   (бит `+0x100 & 4`). Для улицы (комната 0) добавляются ещё
   источники соседнего менеджера (`+4 → +0x6A0`, если `+0x1A0 == 0`) и
   источники из пространственного запроса вокруг центра
   комнаты.
4. Вызывает метод `+0xC` у каждой записи комнаты и завершает настройку.

В OpenHood это `ObjectOccluder::rect`, `ObjectOccluder::disc`,
`ObjectOccluder::transmission`, `ObjectOccluder::bound_points`,
`OccluderCluster::new`, `sample_centroid`, `chunk_walls`,
`chunk_clusters`, `light_chunk` (сумма на кусок) и `room_takes_light`.
Части-стены — `wall_runs`, `WallPart::new`,
`WallPart::occluder`, `WallPart::skippable`, `wall_edge_key`,
`WallPart::takes_texels` и `WallPart::place` с `WallTexelPool`.
Клетки описывают `LightingCell` и
`RoomCells`. Источник комнаты с методами `+0x24` и `+0x4C` — `RoomLight`
(`LightShape` выбирает вид), запись текселей — `write_chunk`, шаг 2 —
`light_walls` с описанием комнаты `RoomPass`. Сетку
наполняют `cell_rooms`, `wall_sides`, `wall_kind`, `LightingCell::set_wall`
и `CatalogWall::layers`. Поля `+0x88`, `+0x90`, `+0x94` каталожной стены
читает `oh_formats::catalog_wall` (формат — `docs/formats/catalog-wall.md`). Шаги Ньютона у `rsqrt` в модуле теперь
идут в порядке TS3W, `(r·r)·x`.

В OpenHood это `WallOccluder`, `count_junctions`, `trace_walls`,
`trace_objects` и `light_visibility`.

Расчёт комнат ограничен временем кадра. В каждом кадре менеджер обходит
решатели этажей. При сброшенном `+0x18` или установленном `+0x4E`
менеджера обход пропускается. Бюджет зависит от режима мира и состояния
участка. Значения приведены в миллисекундах.

| Условие | Бюджет |
|---|---|
| `WorldManager` есть и его режим `+0x1B4 = 0` | 1000 |
| объект участка активен, `+0x4F` | 30 |
| объект участка активен, без `+0x4F` | 15 |
| иначе, `+0x4F` | 10 |
| иначе | 5 |

Конструктор `WorldManager` задаёт режим 0 для обычной игры. При запуске
редактора мира устанавливается значение 1–3 (3 — `saveInGameMode`,
2 — `editInGameMode`). Поэтому в обычной игре на освещение уходит до секунды
за кадр. Менеджер переходит к следующему решателю, пока не истёк бюджет.
Решатель обновляет две свои поверхности. Затем следуют два вызова,
второй из них собирает комнаты, которым нужен опрос. Для каждой комнаты
на шаге 3 обработчик опроса запускает пошаговый расчёт.

Установленный глобальный признак приостановки (поле `+0x8D`) блокирует
работу автомата. Иначе он выполняет шаги в пределах бюджета. Проверка
времени ведёт счётчик точек `+0x170` и сверяет часы через каждые
`+0x16C` точек (начальное значение 10). При превышении бюджета она
записывает `+0x16C = 1 + trunc(0.2 · бюджет · точки / время)` и прерывает
шаг. Он продолжится в следующем кадре с того же места (`+0x630`, `+0x634`).
Учёт включает признак `+0x164`, установленный конструктором комнаты.
Синхронный расчёт снимает его, ставит шаг 0, состояние 3 и запускает
автомат с бюджетом 60000 до выхода из состояния 3. Вызов для всех
решателей выполняется только при съёмке участка. Загрузка идёт обычным путём.

Значит, число кадров до готовности этапа `0x14` в TS3W зависит от
скорости процессора. Воспроизводимы конечное состояние комнат и порядок
работы, а не номер кадра.

Шаг 8 завершает уровень комнаты:

1. При двойной ширине карты (только уровень 2) обрабатываются блоки
   поверхностей 0 (`+0x1C4`) и 1 (`+0x2B4`).
2. Только при `+0xE8` обработчик разблокировки с аргументом 1 передаёт
   блоки атласа в порядке поверхностей 0, 1, 3, 2, затем до четырёх блоков
   `+0x584` из общего набора. Далее он помечает текстуры уровня и при
   `+0x629` общую текстуру, вызывает обработчик решателя с аргументом 0
   и сбрасывает `+0xE8`.
3. Для комнаты с объектом (`+0x10`/`+0x14` не ноль) рассылаются три
   сообщения через шину рендереров. Скриптам они не видны.
   - `0x03FE5DFD` получает менеджер стен `LotRenderer/WallRenderManager`.
     Данные включают объект, этаж решателя `+0x88`, номер комнаты `+0xC`,
     индекс решателя и поля `+0x1C`, `+0x24`, `+0x20`, `+0x28`.
   - `0x03FE8BA9` получает `FloorRenderManager` только для обычной комнаты
     (без `+0x18`).
   - `0x05482A81` получают облака погоды. Передаются объект, этаж, комната
     и уровень `+0xF4`.
4. Устанавливается `+0xEC = 9`, владелец решателя получает уведомление
   о комнате, затем планируется следующий уровень.

Результат применяет только получатель `0x03FE5DFD`. После этого комната
перестаёт задерживать этап `0x14`. Оба пути обработки в `WallRenderManager`
находят решатель по объекту участка. Если решателя нет, обработка заканчивается.
Иначе менеджер при необходимости обновляет куски стен всех семи слоёв
и в любом случае передаёт номер комнаты решателю. Тот находит комнату,
применяет её результат и копирует запись `+0x100` в свою карту.
Комната без объекта (`+0x10`/`+0x14` равны нулю) сообщения не
шлёт и этап не отпускает. Значит, для готовности каждой нужной комнате
достаточно одного полного прохода автомата (шаги 0–8) и доставки
сообщения.

**Сглаживание**. Работает только на уровне `+0xF4 == 2`.
Делает `LIGHTMAP_SMOOTH_PASSES = 2` прохода, в каждом — все части комнаты
(`+0xD8..+0xDC`). Область части — включающий прямоугольник
`[x0, y0, x1, y1]` из блока `+0x58 + 32·d`. Атлас — `+0x680`,
шаг строки в байтах — `+0x684`. Среднее двух текселей считается побайтно с
округлением вверх: `(a | b) − ((a ^ b) >> 1 & 0x7F7F7F7F)`, далее `avg`.

По умолчанию флаг альтернативного сглаживания равен 0. Записей в него
не найдено. Фильтр `[1, 2, 1]` меняет тексели прямо в атласе.

- по строкам, `y0..=y1`: `prev = p(x0)`; для `x < x1` значение
  `p(x) ← avg(p(x), avg(p(x+1), prev))`, где `prev` — исходное `p(x−1)`;
  на конце `p(x1) ← avg(avg(p(x1), prev), p(x1))`;
- по столбцам: верхняя строка копируется в буфер (два буфера по
  2048 текселей). Для `y < y1` текущая строка копируется до изменения, а
  `p(x, y) ← avg(avg(верх, p(x, y+1)), p(x, y))`. В последней строке
  `p ← avg(avg(верх, p), p)`. Для `y0` «верх» — сама строка `y0`.

При ненулевом флаге альтернативная ветка усредняет квадрат 2×2
вправо-вниз. Последний столбец там усредняется только с нижним соседом. В
последней строке TS3W `x1 − x0` раз усредняет тексель **столбца 0
атласа** с его правым соседом. Эта ветка не используется.

В OpenHood это `smooth_lightmap` и `smooth_region` (только ветка по
умолчанию).

Комнаты решатель заводит лениво, по номеру комнаты. Последний
запрошенный номер и комната кэшируются в `+0x3D0` и `+0x3D4`. Запись таблицы
`+0x230` получает два флага от поставщика комнат `+0x3B8`: `+0x71` из слота
`+0x2C` и `+0x70` из слота `+0x28`. Решатель создаёт `LightingRoom` и
отдельно настраивает её. Для поиска номера комнаты по точке позиция
переводится матрицей решателя `+0xE0`–`+0x110` в клетки участка и
проверяется по размерам `+0x264` и `+0x268`.

Источники света приходят от компонента Lighting объекта
(`Objects/LightingComponent`). Ресурс LITE компонент получает по ссылке из
OBJN (версия 2: двухбайтовый номер ключа и яркость). При подключении
к сцене обработчик Lighting запускает регистрацию и отправляет сообщение
`1361A133` с GUID владельца и ключом LITE. Затем, если яркость не равна 1,
уходит `B361CC42`, а если все три канала цвета неотрицательны — `966EC80A`.
При отключении отправляется `5361C4C5`. Сообщения разбирает
`Renderer/LightObjectMap`. Для `1361A133` он загружает блок LITE
(формат в `docs/formats/lights.md`), кэширует его по ключу, затем строит
заслонки и источники решателя. Обработчик принимает ещё `09714EE4` и `3361F6C9`.

В OpenHood модуль `oh_world::lot_lighting` воспроизводит правила
готовности: `room_ready` (проверка с аргументом 0), `target_detail`,
`Solver::ready`, `accepts_shown_level`, таблицы
детализации и размер световой карты. `Light::bare_bulb`, `Light::spot`,
`Light::shaded_lamp`, `Light::tube` и `Light::area` считают вклад
источников по формулам выше. `WindowSun::new` обновляет состояние солнца окна, а
`Window::evaluate` — прямоугольное (три слагаемых) и круглое окно; признак
`open` (виртуальный `+0x1C(1)`), цвет соседней комнаты и состояние солнца
подаёт вызывающий. `WallPart::chunk_samples` и `WallPart::sample` строят точки выборки
стены в том же порядке операций. `sum_lights` суммирует вклад источников
(видимость подаёт вызывающий), `compress` сжимает яркость, `shade_texel`
рассчитывает цвет текселя, `pack_argb` упаковывает каналы. Экспоненту
`compress` считает в `f64`. TS3W считает её на x87, точность которого задаёт режим FPU
процесса (Direct3D 9 без `FPU_PRESERVE` ставит 24 бита); младшие биты
могут разойтись. В OpenHood начальные приближения обратного корня и
обратной величины вычисляются точно. TS3W использует `rsqrtps`/`rcpps`.
Шаги Ньютона те же. До сборки задания освещения у этих функций не было
расчёта, который переводит комнату из состояния 4, поэтому
`lot_lighting_readiness` просмотрщика сообщал неизвестное состояние.
Работа задания описана в разделе «Сборка расчёта комнат в OpenHood» ниже.

В OpenHood сохранённая сцена начинает с активного участка. Дальнейшие запросы
учитывают приоритеты и проверенные пары LDES/LOT_LOCATION выбранного NHD.
Перед публикацией готовности рендерер проверяет GPU и состояния трёх
подсистем. Геометрия стен учитывает полноту чтения и подготовки; частично
загруженный набор сохраняет неизвестное состояние. Менеджер стен
через два запроса к данным участка выбирает основной граф
`312E7545:002E7B1E` и его атрибуты `B1422971:002FDACF`. Знаковый этаж
переводится в индекс плоскости высот вычитанием нижнего этажа LDES.
Каждый конец стены получает собственные нижнюю и верхнюю высоты.
Рёбра дополнительного графа `312E7545:002E7B01` рисуются как стены
категории 4 с подъёмом 0,1875 м над полом своего этажа (см. «Графы стен»
в `docs/formats/lot.md`). Этап `0x12` обходит сетку клеток участка по всем
этажам без повторов. Сетка заполняется при добавлении объекта на участок.
Объект менеджера участка с компонентом Location попадает в клетки своего
прямоугольника на каждом этаже от нижнего этажа LDES.
Прямоугольник берётся из границ модели, а без модели это одна клетка
позиции, поэтому он не бывает пустым. Каждому посещённому объекту
Location обновляет вырезы стен по записи каталога, а
VisualState получает бит `0x40` «на активном участке».
Участок активен, если его ID совпадает с полем мирового менеджера
`+0x170`, которое пишет `World_SetActiveLotImpl`.
При смене бита VisualState заново отправляет сцене состояние видимости.
В конце этап отправляет рендереру событие `0x068F4078`.
`World_SetActiveLotImpl` для загруженного участка (вид 1) выполняет
тот же обход без вырезов: снимает бит у прежнего участка
и ставит его новому. Загрузчик VisualState сбрасывает бит маской `FFE8991B`.

OpenHood выполняет обход при запросе готовности этапа `0x12`. Он отбирает
объекты, менеджер которых — этот участок, с Location на этаже не ниже
нижнего этажа LDES, и записывает им бит `0x40` по активному участку.
Смена бита обновляет ревизию состояния отрисовки модели. Вырезы стен
строит рендерер участка при загрузке. Без LDES этап остаётся неизвестным.
`World_SetActiveLotImpl` при смене участка выполняет тот же отбор:
прежний участок снимает бит, новый ставит. Отдельная ветвь для прежнего
участка в состояниях мира `0xC9`, `0xCA` и `0xCC` (`+0x154`) не воспроизведена.
Асинхронная очередь пропов и текстур остаётся частью визуальной загрузки
и не определяет ответ селектора 0. Ошибки чтения, подготовки и проверки GPU
возвращаются монитору. Выгрузка снимает прежнюю готовность, а результат устаревшего кадра
не завершает новый запрос. Камерный отбор дополнительных участков
и глобальная проверка ненулевой маски требуют отдельной реализации.

В S07 проверка ищет точный ключ в смонтированной VFS и возвращает 0 или 1. Нативная обёртка Steam 1.67.2 передаёт весь ключ менеджеру ресурсов. Иное значение группы или экземпляра требует точного совпадения в текущем хосте.

##### Сборка расчёта комнат в OpenHood

`oh_world::lot_lighting_job` собирает этап `0x14` из воспроизведённых
частей. Для каждого этажа участка строится решатель (`LevelInput`).
Плитка заводится у каждой клетки сетки комнат, четыре четверти дают
комнаты треугольников (`cell_rooms`), а высота берётся из вершины
клетки. Биты стен ставит граф стен участка, а не отрисованные стены
(подробнее ниже). Комнаты решателя — все номера четвертей этажа. Клетка, где
есть несолнечная комната, получает биты `0x600` во всех слоях.
Тексели треугольников раздаёт курсор `+0x1E0`.

**Стены в сетке освещения.** Очередь строится из рёбер графа стен
(`312E7545:002E7B1E`) в порядке их хранения, затем идут все рёбра графа
платформ (`312E7545:002E7B01`). Ребро основного графа находит свою
запись в таблице атрибутов рёбер (`B1422971:002FDACF`). Поле
`WallEdgeAttributes::metadata` — порядковый номер ключа в таблице ключей
участка (`LOT_KEYS`). Этот ключ и есть каталожная стена ребра. У рёбер
платформ ключ всегда `Platform`. Ребро без записи или без ключа не
освещается.

Ключ разрешается так. Ключ не типа `9151E6BC` стены не даёт. Исключение —
набор забора (`0418FE2A`): в игре он может подставить свою стену, но этот
формат мы ещё не читаем, и такие рёбра пропускаются с сообщением.
Каталожная стена ищется сначала в пакете участка (сохранения несут свои
копии), затем в установленном каталоге (`oh-vfs`). Если стены нет, игра
берёт какую-то другую загруженную, но какую именно, не установлено.
OpenHood такое ребро пропускает и сообщает о нём. В очередь попадает
стена с нулевым полем `field_8c` и флагом `0x800`. Признаки `Platform`,
`Pool` и `Fountain` берутся из разрешённого ключа. Номер `PLATFORM_WALL_ID`
отрисовки для этого не нужен.

Ребро пишет в решатель уровня своей первой вершины. Обе стороны клетки
получают слои `CatalogWall::layers` (`write_wall_edge`). Рёбра с разными
уровнями концов, без верхней кромки или с нулевой высотой тоже
освещаются: отрисовка их отбрасывает, очередь нет. Если у стены нет ни
одного из флагов `0xE400` (`0x400`, `0x2000`, `0x4000`, `0x8000`), клетки
не меняются вовсе: биты прежних стен остаются. Иначе запись затирает все
семь слоёв бита. Значит, на общей стороне побеждает последняя стена.
Платформы идут после основного графа, поэтому на общих сторонах остаются
слои `Platform` (флаги `0xE849`: слой 0 снят, слои 1–3 стоят). Уровни
решаются раздельно, так что порядок обхода уровней на результат не
влияет.

Проверка крыши у `Attic` (категория 2). Если первый конец стены не лежит
на крыше своего уровня, стена «снаружи» и слой 0 снимается. Если лежит,
то же решает второй конец. Конец на отрицательном уровне не покрыт.
Крыша — это `RoofPiece` участка: углы `start` и `end`, уровень —
`floors[0]`, тип — `RoofStyle::kind` стиля крыши (`LightingRoof`; что
это те же поля, что читает игра, вероятно, но не доказано). Проверка
воспроизведена для прямоугольных типов 0–5 и 17–20 (`LightingRoof::coarse`,
`LightingRoof::exact`). Грубая проверка — попадание в прямоугольник углов.
Точная требует точного равенства координат конца и края крыши. Для
типов 1, 2, 18, 19 при коньке вдоль `x` годятся торцы по `x`. При коньке
вдоль `z` годятся ближний край по `z` и дальний, округлённый вниз. Типы 3
и 20 добавляют ещё дальний край по направлению от первого угла ко
второму. Типы 0, 4, 5 и 17 точную проверку не проходят. Конёк идёт вдоль
более длинной стороны. При равных сторонах игра читает настройку
участка, которая не установлена; такая крыша считается непроверяемой.
Для диагональных крыш готовы вспомогательные функции порядка углов и
четырёх диагональных линий (`roof_order`, `roof_diagonal`), но их грубая
проверка не установлена. Типы 6, 7 (круг), 21 (восьмиугольник),
диагональные и 14, 15 считаются непроверяемыми. Если покрытие решает
непроверяемая крыша или крыши участка не прочитаны, стена освещается как
покрытая (слой 0 остаётся). Число таких стен попадает в сообщения
просмотрщика (`RoomLighting::finish`), готовность этапа от этого не
меняется.

Каждая комната после подготовки ждёт 5 опросов (`+0x168`).
Затем она за один опрос проходит автомат на уровне `+0xF4`:

- подготовку (рамку, части-стены, места в пуле, заслонки стен);
- шаг 2 — стены;
- проходы `+0x180`, `+0x270` и, у несолнечной комнаты активного
  решателя с кластерами заслонок объектов, `+0x360` (его включают
  кластеры, а не источники).

Сообщение `0x03FE5DFD` доставляется в следующем кадре и применяет
уровень (`+0x104`). Уровень растёт до `target_detail`. Бюджет кадра —
1000 мс, как у менеджера освещения в обычной игре, и проверяется между комнатами.
TS3W проверяет его и внутри шага. Готовность — `Solver::ready` с
`room_ready` по комнатам. Текстуры решателя считаются созданными.
Просмотрщик вызывает кадр задания перед отрисовкой сохранённого участка
(`OpenLot::advance_lot_lighting`). На Aurora Skies этап завершается на
седьмом кадре, расчёт занимает около 11 мс.

Для отрисовки задание отдаёт раскладку своих карт только для чтения:
`texture(level, detail, k)` — сами карты, `texels_per_cell(detail)` —
1, 2 или 4 текселя на сторону клетки, `applied_detail(level, room)` и
`level_detail(level)` — уровень, последний применённый к комнате или
наибольший на этаже (готовность этапа наступает раньше, чем комнаты
доходят до уровня 2), `floor_texels(level, x, z)` — начала текселей
четырёх треугольников клетки при четырёх текселях на клетку (у
обычной клетки все четыре равны `[4x, 4z]`, у разделённой стенами —
блоки в правой половине карты пола двойной ширины), `wall_parts(level,
detail)` — части стен с текселями в пуле стен этого уровня и их
комнаты: начало, направление, вид, клетка, длина и блок в пуле
(`details[detail].rect`, размер пула — `POOL_SIZES[detail]`). Каждый
расчёт комнаты заново раскладывает её части в пуле, а заполненный пул
начинается с первой полосы, поэтому блок части верен для последнего
расчёта комнаты на этом уровне.

##### Источники комнат из LITE

Список комнаты `+0xC8` строится из ресурсов LITE (`03B4C61D`), которые
называет компонент Lighting объекта (ссылка на ключ участка, яркость и
цвет в OBJN). Модуль `oh_world::lot_lighting_lights` и
`installed/room_lights.rs` делают так:

- Записи LITE проходят по порядку. Вид 3 и 11 — голая лампа, 4 —
  прожектор, 5 — лампа с абажуром, 6 — трубка, 7 и 8 — прямоугольное и
  круглое окно, 9 и 10 — площадные, остальные виды пропускаются.
- Окно даёт две копии: наружную и внутреннюю. У внутренней нормаль и
  ось меняют знак, а точка сдвигается на 0.1 по оси z записи до
  перевода в мир. Внутренняя копия прямоугольного окна получает
  признак «внутри», у круглого признак не ставится.
- Положение в мире: кватернион объекта, умноженный на √2, даёт строки
  поворота, к ним добавляется перенос; масштаба нет. Цвет записи у окон
  идёт в пропускание, их собственный цвет белый; у остальных цвет записи
  — исходный цвет, а рабочий цвет равен исходному, умноженному на
  яркость, пока источник светит. Яркость, отличающаяся от 1 не больше
  чем на 0.01, не применяется. Сохранённый цвет заменяет цвет записей,
  если все три канала не меньше нуля.
- Обычный источник светит, пока объект показан (бит 0 VisualState).
  Окно включается по правилу: днём (6:00–18:00) светит копия в
  несолнечной комнате, ночью — копия в солнечной комнате на этаже 0 и
  ниже; в обоих случаях копия-партнёр должна стоять в комнате другого
  рода. Партнёры назначаются, если у объекта есть окно и есть и
  внутренние, и прочие копии: все прочие получают первую внутреннюю, все
  внутренние — первую прочую. Копия без партнёра считает его солнечным.
- Комната источника — треугольник клетки под его точкой `(x, z)` в
  решателе этажа объекта (высота не важна). Вне решателя источник
  остаётся в комнате 0.
- В список комнаты попадают источники показанного объекта, которые
  светят, сумма цвета которых не меньше 0.003 и вид не меньше 3. Если у
  объекта есть запись вида 11, берутся только такие записи. На этаже 0
  улица (комната 0) собирает источники второй раз с того же этажа,
  поэтому каждый её источник входит в список дважды.
- Заслонки объекта образуют кластер комнаты под началом объекта, если
  объект показан. Кластеры включают проход `+0x360` и метки `+0xCC`.

Методы источника для следующих шагов: `RoomLight::nominal_intensity`
(номинальная яркость для масштаба комнаты: точечные — скаляр на
единичном расстоянии без косинуса, не больше 2, на средний цвет;
трубка и площадные — 1; окна — по цвету солнца, прямоугольное без
солнечного луча — 3) и `RoomLight::basis_color` (цвет для направленных
карт: без нормали, порога и заслонок; у точечных и площадных без
ограничения 2, с множителями 4.2 и 0.05; голая лампа берёт цвет до
яркости).

Что приближено:

- порядок источников — порядок объектов в потоке участка, а в игре —
  обход хэша по номеру объекта (число корзин не установлено);
- сетка мировых фонарей вида 11 для улицы не заполняется: как её
  заполняет игра, не установлено;
- объект в слоте другого объекта получает позу через родителя: мировая
  поза родителя, затем статическая матрица слота из его таблицы RSLT,
  затем сохранённая поза самого объекта. Если связь просит слот на кости
  рига (второй байт связи не ноль), объект не освещается и учитывается
  отдельно; так же учитываются объекты, у которых не нашлись родитель,
  таблица слотов, слот или у слота есть поправка, которой нет в таблице;
- ресурс LITE ищется по точному ключу: сначала в пакете участка, затем в
  установке. Если ключа нет ни в одном пакете и у группы нет ни одного из
  четырёх старших битов, ключ один раз пробуется с переключённым битом 27
  группы (номер не меняется). Объекты, чьих ресурсов нет совсем, — это
  содержимое, которого нет в установке (например, загрузки магазина в
  папке пользователя, которую OpenHood не читает); они только считаются;
- площадные источники пропускаются: раскладка их записи не разобрана;
- у круглого окна полуразмер для солнечного луча в игре не задаётся,
  OpenHood подставляет радиус;
- признак «открыто» у окон всегда «нет», цвет соседней комнаты — 0.7
  (их источники в игре не установлены);
- солнце окон — заглушка полудня (солнце сверху, небо по умолчанию);
- уровни решателя: этаж объекта берётся из Location, без него — 0;
- углы прожектора и абажура переводятся в радианы множителем 0.017459,
  край конуса — 12°, конец трубки — точка плюс нормированная ось,
  умноженная на длину.

#### Окружающий свет комнаты и масштаб яркости

`World_SetDarkLotRendering` меняет режим конкретного загруженного участка.
`World_IsDarkLotRenderingEnabled` читает тот же флаг и даёт false для
отсутствующего участка. Рендерер считывает его перед расчётом освещения.
Смена режима повторяет расчёт комнат без прямого солнечного света на текущем
уровне детализации. До применения результата остаются видны прежние карты.

Солнечная комната окружения не считает: в записи окружения проходов у неё
нулевой цвет, масштаб суммы источников остаётся 1. У остальных комнат на
каждом уровне детализации, до проходов, считаются цвет окружения, второй
цвет (для зондов объектов и симов) и масштаб (`lot_lighting_ambient.rs`).

- **Без источников.** Цвет и второй цвет — базовый цвет
  `(0.15, 0.15, 0.3)`, у участка с тёмной отрисовкой — `0.01` по всем
  каналам. Масштаб 1.
- **С источниками.** Берётся каждая вторая клетка рамки комнаты (столбцы
  снаружи, строки внутри), если хоть один её треугольник принадлежит
  комнате. В двух точках клетки, на полу с нормалью вверх и на 4 м выше с
  нормалью вниз, считается обычная сумма источников с порогом уровня, без
  заслонок. Суммы складываются, по каналам берётся наибольшая. Вес клетки —
  четверть числа её треугольников в комнате; к весу прибавляется тройная
  длина каждой части стены комнаты.
- **Масштаб.** Наибольшая номинальная интенсивность источников
  сравнивается с `0.2 ×` суммой каналов наибольшей выборки; берётся
  большее `m`. Масштаб равен `1/m` при `m < 1`, `3/m` при `m > 3`, иначе 1.
  Номинальная интенсивность: у ламп, прожекторов и абажуров — среднее
  каналов цвета, умноженное на `0.075 × яркость × усиление` (не больше 2);
  у трубок и площадных — 1; у окон — среднее цвета солнца окна
  `× 64 × 0.1`; прямоугольное окно без солнечного луча даёт 3.
- **Цвет.** Среднее (сумма делится на вес) умножается на масштаб. Для
  цвета окружения оно сжимается: при яркости `L` (сумма каналов) цвет
  умножается на `(0.1·L)^0.75 / L`. Оба цвета затем дотягиваются до
  минимальной яркости `0.35 ×` базового цвета: недостающая яркость
  добавляется долей базового цвета. Если `L < 0.0005`, цвет сразу
  становится этим минимумом. Цвет окружения ограничивается `[0, 0.35]`
  по каналу, второй цвет — `[0, 0.5]`.
- **Туман исследования.** У комнаты с туманом масштаб и оба цвета
  умножаются на 0.015. Набор таких комнат приходит от маркеров комнат
  (гробницы); пока маркеры не моделируются, он пуст
  (`LotLightingJob::with_ambient_state`).
- **Тёмная отрисовка участка** включается скриптом во время игры; пока
  флаг всегда выключен.

Цвет окружения попадает в запись окружения проходов; его прибавляет
только потолочный проход. Масштаб умножает суммы источников стен и полов.
Высота в той же записи — нижний пол решателя, поиск начинается со
`100000`.

#### Направленные карты освещения

У активного решателя есть свои четыре карты 64 × 64 (ARGB, по текселю на
клетку участка), они создаются при первом расчёте комнаты активного
решателя и сохраняются между комнатами (`LotLightingJob::basis_maps`).
Несолнечная комната активного решателя включает свой проход карт; раз
включённый, он остаётся включённым. Проход идёт по рамке комнаты
(столбцы снаружи) и пишет каждую клетку, хоть один треугольник которой
принадлежит комнате. Точка — центр пола клетки, поднятый на 0.5 м.

Для каждого источника берётся направление от точки к его положению и
веса на четыре мировые оси, наклонённые вверх: `(±0.8944, 0.4472, 0)` и
`(0, 0.4472, ±0.8944)`; вес — скалярное произведение, зажатое в
`[0, 1]`. Если сумма весов не больше `2^-23` по модулю, источник
пропускается (он ниже всех осей). Иначе его цвет без нормали делится
между картами в долях весов. Каналы зажимаются в `[0, 1]`, альфа равна 1.
Комната без источников пишет непрозрачный чёрный. Клетки вне карты
64 × 64 пропускаются.

Цвет источника для этих карт — отдельный метод модели источника, без
нормали и косинуса (`RoomLight::basis_color`, см. выше).

#### Активный решатель, уровни и показываемый этаж

Решатели создаются активными; активным остаётся решатель активного
участка (и всех участков на время снимка миниатюры). Просмотрщик
считает показанный участок активным. Целевой уровень комнаты выше 0
бывает только у активного решателя: комнаты показываемого этажа и
солнечные комнаты от этажа 0 до показываемого получают глобальный
уровень игры, остальные — 0. Глобальный уровень равен 2: настройка,
которая понизила бы его до 1, нигде не записывается. Показываемый
этаж при загрузке — сохранённый этаж показа участка, как он записан.
Смена активного участка (сброс расписания комнат и освобождение карт)
не моделируется.

Пока не воспроизведено, значения текселей от этого зависят:

1. источники комнат: список `+0xC8` строится из LITE (см. выше), но с
   приближениями: порядок, улица без мировых фонарей, площадные
   источники, объекты в слотах на костях рига и содержимое вне установки,
   состояние окон;
2. часть стен графа: рёбра с наборами заборов и с отсутствующей
   каталожной стеной пропускаются, а `Attic` под непроверяемыми крышами
   считаются покрытыми (см. выше). Ячейка отделки стороны в клетке не
   хранится: её смысл не установлен;
3. туман исследования и тёмная отрисовка участка (входы есть, источников
   данных нет).

## Визуальные наложения (`World_ObjectSetVisualOverride`)

Вызов отклоняет массив длиннее девяти значений и неизвестный объект.
Иначе он отправляет сцене сообщение `0x24` с видом наложения, максимум
девятью значениями и нулевым признаком снятия. Ответ `true` не зависит
от того, что сделает сцена. Обработчик выбирает действие по виду наложения
с помощью таблицы переходов.

| Вид | Наложение | Действие |
| --- | --- | --- |
| 0 | Сброс (`None`) | Убирает тень метеорита, окраску загара, матовое стекло и настройку струи. Отключает уже созданные эффекты видов от 2 до 6. |
| 1 | Тень метеорита (`MeteorShadow`) | Принимает первые шесть значений, заменяет свойство `0x09549326`. При меньшем числе значений сохраняет прежнее состояние. |
| 2–6 | Вампир, тепловое зрение, джинн, оборотень и пришелец | Включает соответствующий эффект. Повторный запрос включает уже существующий экземпляр. Данные массива не используются. |
| 7, 10 | `Renderer/TanFixupLOD` | Только при девяти значениях заменяет эффект `0x2463AE7D` новым с этими значениями. Вид 10 задаёт женскую окраску. |
| 8 | Матовое стекло (`FrostedGlass`) | Только без значений (null или пустой массив) заменяет свойство `0x0D646E03` новым. |
| 9 | Скорость струи фонтана (`ParticleJetRate`) | Ровно два значения задают целевую частоту и длительность перехода в секундах. Повторная установка начинает переход с текущей частоты. См. [Струи в моделях](../formats/particle-jet.md). |

Тень метеорита задаётся до присоединения объекта к участку. Первую группу параметров составляют непрерывное время игровой сцены на момент назначения, длительность, начало и конечный масштаб. Вторую составляют ускорение, вращение и доля скорости. Время меняется с игровой скоростью и останавливается на паузе. Снятие вида 1 удаляет это свойство. Снимок созданных моделей версии 2 передаёт обе группы, признак наличия и текущие часы шейдера. Версия 1 сохраняет прежний формат. Подробности отрисовки описаны в [Тени метеорита](MeteorShadow.md).

При падении метеорита скрипт вызывает установку вида 0 у объекта тени.
Она отличается от удаления вида 0, которое ничего не меняет.
Для видов 2–6 модель хранит раздельно действующие и выключенные фильтры.
Удаление видов 2, 3, 4 и 6 убирает фильтр в обоих состояниях. Для вида 5
отдельное удаление не действует. Сброс не затрагивает свойства остальных
материалов и других объектов. Тень исчезает из следующего снимка для рендера.

В состоянии модели (`ModelDrawState`) хранятся эффекты видов 2–7 и 10.
Для загара сохраняются девять значений и признак женской окраски.
Отрисовка эти записи пока не читает. Вид 7 или 10 с другим числом значений
сцену не меняет. При загрузке Aurora Skies `SimTemperature` задаёт так
окраску кожи Сима `880F00E084407590` (вид 10, девять значений).

Вид 8 без значений OpenHood тоже записывает в состояние модели, как
свойство `0x0D646E03`. Тот же ключ снимает `World_ObjectRemoveVisualOverride`
с видом 8. Вид 8 со значениями сцену не меняет. Матовое стекло включает
`Vehicle.EnableFogSnow`; при загрузке Aurora Skies так вызываются 18 машин.

## Перекрытие над точкой

`World_HasAnyRoofOrFloorAbovePosImpl(Vector3) -> bool` ищет участок по
мировым X/Z. Вне участка ответ `false`. Высота точки в локальных координатах
определяет ближайший этаж. На середине между этажами выбирается нижний.
Ниже первого подвала ответ всегда `true`. За пределами сетки ответ зависит
от знака этажа, укрытым считается подземный уровень.

Две диагонали плитки задают сектор под точкой. На текущем этаже проверяется
крыша над центром этого сектора. Затем на каждом этаже выше проверяется
сначала пол в том же секторе, затем крыша со свесами. Для обычного уровня
земли достаточно бита маски пола. На остальных этажах нужны и бит маски,
и покрытие сектора. У плавучего дома исключаются внешние плитки палубы.

Форма ската определяется через таблицу ключей участка и запись стиля крыши.
На текущем этаже для прямоугольных и диагональных скатов свесы исключаются.
Круглые и восьмиугольные крыши проверяются по своему контуру на обоих
этапах. Если перекрытия нет, при установленном Seasons проверяется теплица.
Здесь берётся сама точка, и расстояние по горизонтали до центра теплицы
должно быть строго меньше 23. Положение центра берётся из той же записи
объекта, что и при проверке снега.

Скрипты задают этот вопрос о каждом персонаже, кандидате действия и растении,
поэтому между запросами хранятся разобранная крыша участка, виды скатов,
признак теплицы у записей каталога и сам объект-теплица участка
(`roof_above/cache.rs`). Полы берутся из видов участков, у которых свой сброс.
Всё хранимое привязано к снимку пакета мира. Любая правка участка ставит новый
снимок, и хранимое отбрасывается. Объект-теплица ищется заново, когда любой
объект вошёл в менеджер (`manager_adds`), сменил группу
(`NativeObjects::regroupings`) или сама теплица ушла с участка. Положение
теплицы читается при каждом запросе. На сохранении P01 ответы с хранением и без
него совпали (367 680 точек, из них 9 968 проверены повторно). Средний запрос в
отладочной сборке сократился с 326 до 9 мкс, на самом медленном участке с
2,1 мс до 11 мкс.

## Теплица

`World_IsPosInsideGreenhouseImpl(Vector3) -> bool` ищет
участок под точкой. Вне участков ответ `false`. На участке
точка переводится в его локальные X/Z, и вызов спрашивает
участок. Ответ `true`, только если у участка есть теплица
(`Lot+0x31C`) и точка лежит строго внутри её круга.

Теплица появляется на участке при добавлении объекта, если выполнены два условия.
Должен быть установлен Seasons (продукт `0x8000`), а у записи каталога
объекта выставлен бит 17 по `+0x9C`. Он относится к вторичным флагам OBJD,
которые загрузчик каталога читает начиная с версии `0x1A`, как и бит 13
запрета снега. Участок запоминает последний такой объект (`Lot+0x318`)
и строит круг радиуса 23 вокруг его положения.

OpenHood читает OBJD всех объектов участка. Если ни у одного нет бита 17,
он отвечает `false`. Иначе ответ требует порядка добавления объектов, и
вызов записывается как неподдержанный. На участке `AE66005049690620`
Aurora Skies таких объектов нет. Там `HarvestPlant.OnStartup` через
`UpdateSeasonalState` получил `false`.

## Своя настройка освещения

`World_EnableCustomLightRiggingImpl(bool)`
записывает флаг в менеджер освещения (`+0xDD`). После этого менеджер
перечитывает `CustomLightRigging.ini` из каталога базовой игры и каталогов
дополнений 5–21. Флаг и прочитанные настройки использует только
отрисовка. OpenHood хранит флаг; отрисовки освещения в headless-загрузке
нет. Вызов делает `CASLogic.Init` при создании `CASLogic`.

`World_ObjectSetCustomLightRig` выбирает профиль для компонента VisualState.
Ключ строится из кодовых единиц UTF-16 по FNV-1 с приведением к нижнему
регистру. Пустая строка даёт начальное значение хеша. Нулевой указатель
снимает назначение, а нулевой хеш непустого имени оставляет прежний ключ.
Смена модели сохраняет выбор. При присоединении персонажа в CAS применяется
профиль `CAS`. Приватная камера получает банки света по ключу из VFS для
каждой модели. При отсутствии секции она сохраняет освещение меню.
Обычная сцена участка пока использует свои источники света.

`World_GetUpdateLightRigsImpl` и `World_SetUpdateLightRigsImpl` читают
и меняют независимый флаг автоматического обновления в текущей сцене.
Без сцены чтение даёт true, запись не переносится в следующую сцену.
Обновление освещения движущихся объектов участка этим флагом ещё не управляется.

## Высота и режим размещения настенного предмета

У `World_ObjectGetElevationOffset` и `World_ObjectSetElevationOffset`
свой скаляр в Location. В OBJN версий 3 и 4 это float сразу за
уровнем. Следующий float в версии 4 задаёт поворот. Чтение без Location
даёт ноль. Запись высоты сама по себе не переносит предмет.

Режим размещения доступен, если у продукта установлены бит 14 маски
стены и бит 24 первого слова свойств объекта. Он занимает бит 6
в Location. Любое ненулевое значение `World_ObjectSetPlacementMode`
включает его. При отсутствии режима запрос возвращает ноль.

Для вертикального перемещения необходим бит 14 маски стены.
Биты 17 и 18 выбирают правило. Если установлен лишь 17, перемещение
доступно вне активного режима размещения. Если установлен лишь 18,
оно запрещено. При одинаковых битах решение задаёт бит 30 первой
маски подкатегорий покупки. Проверка в `World_ObjectCanBeMovedUpAndDownOnWall`
учитывает текущий режим объекта. Запись высоты проверяет только продукт.

## Смена модели объекта

`World_ObjectGetProductKey` и `ScriptProxy_GetResourceKeyImpl` используют
общий запрос ключа продукта. Оба возвращают тип, группу и 64-битный
идентификатор каталожной записи. При отсутствии записи все поля нулевые.

`World_ObjectSetModelKey` принимает готовый ключ модели с полным
идентификатором. Ключ продукта при этом сохраняется. Совпадающие
ключи модели не вызывают повторную загрузку. При изменении ключа
обновляются источник габаритов и привязки материалов по тому же пути,
что и при выборе модели по имени. Поиск замены в первом дополнении
относится только к выбору по имени.

`World_ObjectSetModel(u64, string, u32)` строит ключ MODL
(`01661233`) из имени модели и группы продукта. Группу передаёт
`GameObject.SetModel`: `ResourceUtils.ProductVersionToGroupId` даёт
`(ProductID − 1) << 27`, у базовой игры это 0.

- Имя хешируется по алгоритму FNV-1 (32 бита) по символам UTF-16
  после `towlower`. Результат сворачивается в 24 бита:
  `(h & 0xFFFFFF) ^ (h >> 24)`. Пустой указатель даёт 0. Пустая строка
  даёт свёрнутое начальное значение. В локали C меняются только буквы
  A–Z. Остальные 16-битные значения, включая половины суррогатной пары,
  участвуют в хеше по отдельности без изменений.
- Ключ равен `{instance: hash ^ group, group: 1 ^ group}`.
- Для группы 0 обработчик ключа проверяет, есть ли такой ресурс. Если его
  нет, он пробует ключ первого дополнения. Для MODL обработчик меняет бит
  `0x08000000` и в группе, и в экземпляре. Этот ключ берётся, только если
  такой ресурс есть.
- Затем вызов сравнивает ключ с текущим ключом компонента Model по `+8`.
  Совпавший ключ ничего не меняет.
- Новый ключ обнуляет ключи `+0x18` и `+0x28`, загружает модель
  и ставит бит 0 в `+0x81`.

Компонент Model созданного объекта берёт начальный ключ из свойства OBJK
`modelKey`. У загруженного объекта это сохранённый ключ модели.
Перезагрузка модели записывает новый ключ. Затем она ищет VPXY
с той же группой и экземпляром (`736884F1`) и, если находит,
кладёт его габариты в `+0x60`. Не найденный VPXY оставляет прежние габариты.
После этого сцена получает сообщения `0x73477A1C` (модель) и `0x70F3BE97`
(габариты).

OpenHood проверяет ключи в сохранении и VFS игрока. При совпадении с
текущим ключом Model повторного чтения модели и габаритов нет. Новый ключ
он записывает и запоминает VPXY как источник габаритов только после
успешного разбора его коробки. Отсутствие VPXY допустимо. Ошибка чтения
или разбора имеющегося VPXY либо невозможность привязать новую модель
отмечается один раз на вызов в отчёте неподдержанных операций. Луч видимости
и `Query_GetObjectsInRange` берут коробку модели из этого VPXY, а без него —
из визуального прокси объекта. При смене ключа OpenHood снимает таблицы
вариантов, привязанные материалы и геометрию прежней модели. Они не
применимы к LOD новой модели, даже если её загрузка не удалась. Параметры
объекта, в том числе прозрачность, сохраняются. Материалы новой модели
OpenHood привязывает заново и увеличивает ревизию отрисовки. Ключи `+0x18`
и `+0x28` OpenHood у модели не хранит.

При загрузке Aurora Skies `Ingredient.PostConfiguration` у
`880F00E0843FFA70` получил ключ `01661233:00000001:0000000000BE547B`. Это
и есть сохранённый ключ, поэтому вызов ничего не изменил. Четырнадцать
ингредиентов, созданных при загрузке (GUID `F000…`), получили модели по
своим именам (`egg`, `apple`, `bananaEP6` с группой `0x58000000` и другие).
В трассе от 12 декабря 2026 года у 238 вызовов оказалось 18 разных
ключей. Для всех 18 на установке без профиля разобраны модели, их
таблицы вариантов и габариты VPXY.

Источник уточнений для добавления в сцену и смены модели — локальный
анализ TS3W.exe 1.67.2, трасса OpenHood и пакеты установки.

## Регулятор яркости

В TS3W 1.67.2 `World_LightGetDimmerImpl` находит объект по GUID и возвращает поле +0x18 компонента Lighting. Для отсутствующего объекта или компонента результат равен нулю. Новый компонент получает 1.0. В OBJN версия 2 сохраняет яркость как `f32` после двухбайтовой ссылки на ресурс освещения. У потолочного светильника `AE6600504B914040` в Aurora Skies сохранено 1.5.

`World_LightSetDimmerImpl` записывает значение без ограничения диапазона и отправляет сообщение `B361CC42` с GUID и новым значением, включая повторные записи. OpenHood восстанавливает поле на сущности и синхронно уведомляет подписчиков мира. В headless P01 у мира нет подключённой сцены освещения.

В оригинале обработчик яркости в сцене находит все зарегистрированные источники света данного владельца. Метод источника обновляет отдельный источник при абсолютном изменении множителя более 0.01. Для включённого источника обновлённый цвет равен базовому цвету, умноженному на яркость, для выключенного — нулю. Изменение хотя бы одного источника уведомляет сцену. Отрисовка и визуальная сверка этого светильника не входили в headless-проверку.

`World_LightSetColorImpl` находит компонент Lighting и передаёт ему
три канала цвета. Цвет хранится в полях `+0x1C..+0x24` и не сохраняется
в OBJN. Запись компонента содержит только ссылку на ресурс и яркость.
Новый компонент получает −1 во всех каналах. Если все три текущих
канала неотрицательны и каждый отличается
от нового не больше чем на 2⁻¹⁶, вызов ничего не меняет. Иначе цвет
записывается и отправляется сообщение `966EC80A`. OpenHood хранит цвет на
сущности объекта с компонентом Lighting. Сцене освещения он пока не
передаётся.

Все три функции молча ничего не делают, если у объекта нет компонента
Lighting; чтение тогда даёт ноль. Состав компонентов объекта задаётся
один раз при создании. У нового предмета из каталога Lighting появляется
в двух случаях. Первый: OBJK перечисляет Lighting (`DA6C50FD`, FNV-1 строки
`lighting`). В установке 1.67.2 так не делает ни один из 6 432 OBJK.
Второй: ресурс, на который ссылается свойство OBJK, ссылается на ресурс
LITE (`03B4C61D`). На практике это VPXY из `modelKey`. Так же из VPXY
берутся риг и таблица слотов. Описатель Lighting не содержит условия
«нужен другим компонентам», какое есть у Audio (Transform → Audio).
Новый компонент получает яркость 1.0 и цвет −1 во всех каналах.
Обработчики Lighting свойства OBJK не читают.

Правило установлено разбором функции, которая собирает маску компонентов
при создании, и заполнения набора свойств из OBJK и связанных ресурсов.
Другие пути добавления компонента после создания не найдены: место под
компоненты выделяется вместе с объектом по итоговой маске. Свойства OBJK
со ссылкой на другие ресурсы (`footprintKey`, `slotKey`) OpenHood на ссылки
LITE не проверяет. Есть ли в установке такие ссылки, не проверялось.

Проверка по установке: среди классов, чей управляемый код вызывает
`World.LightSetDimmer`, `LightSetColor` или `LightGetDimmer` (сами классы и
их наследники; 398 типов в сборках игры), найдено 415 OBJK. У 396 из них
VPXY модели ссылается на LITE. У 19 VPXY модели нет в установленных пакетах.

OpenHood создаёт Lighting по тем же правилам. Если VPXY модели нельзя
прочитать или модель не VPXY, состав считается неизвестным. Так же
неизвестен состав у копий, предпросмотра дизайна, симов и предметов,
импортированных из загружаемого содержимого (свойства Lighting из их потока
OpenHood не читает). Для таких объектов все три вызова по-прежнему
считаются неподдержанными. При `OPENHOOD_QUERY_TRACE` каждый такой вызов
печатает строку `LIGHT_FAIL` с точкой входа, проверкой
`check=created_components`, GUID объекта и аргументами (`value=` или
`color=`).

Источник: локальный анализ TS3W.exe 1.67.2 (функции ScriptCore для яркости
и цвета, описатель компонента Lighting, его конструктор и обработчики,
сборка маски компонентов при создании), сборок S3SA и пакетов установки.

## Глобальная группа при загрузке сохранения

`World_GetGlobalObjectManagerId` возвращает 64-битный ключ группы
из смонтированного графа сохранения. При обычном запуске, до
монтирования и после завершения диагностической попытки мост
возвращает 0.

В сохранении Aurora Skies каждый из 84 описанных участков
имеет одно вложение `Sims3.Gameplay.Core.Lot+SavedData`.
Среди 12 групп без дескриптора LDES такое вложение есть в одной
группе. Её ключ используется для штатного поиска глобального
`Lot.SavedData`. Индекс `OBJS` хранит одноосновные ссылки
на `ScriptObjectGroupData.mObjects`, список `System.Object`.
Читатель проверяет класс списка, тип массива, длину и границы
всех ссылок.

Ключ группы используется в нативном поиске. Значение
`UInt64.MaxValue` обозначает глобальный участок в управляемом
`LotManager`. [Жизненный цикл загрузки](LoadSaveManager.md)

`World_GetManagerIdForObject` читает текущий менеджер объекта.
OpenHood восстанавливает его для описанных участков и глобальной группы.
`World_MoveObjectToObjectManager` сравнивает текущий и запрошенный
менеджеры. При совпадении исходный вызов завершает работу. При различии он
снимает объект с прежнего менеджера и добавляет к новому. Если прежнего
менеджера нет, остаётся только добавление. OpenHood выполняет это для
предметов вне мира, сохранённых и созданных, в том числе при переходе
с участка на участок. Дети в слотах переходят вместе с предметом.
Для объекта в мире вызов пока отклоняется.

Десять книг шкафа `AE6600504B9140C0` в Aurora Skies сохранены в глобальном
OBJN `EB58004F9F9FE770`. Их GUID лежат в диапазоне
`880F00E0843FA910`–`880F00E0843FA9A0`. `Inventory.MoveItemsToManager`
переносит их в `AE660050496908F0`, менеджер участка шкафа. Их Transform
содержит позицию за пределами мира и не привязан к родителю. Участок
регистрирует объект. В этой ветке обработчик регистрации обновляет ID
участка в Location, сохраняя уровень и комнату. OpenHood обновляет оба ID,
сохраняя исходную координатную группу OBJN и мировую позу. Обработчики
уведомлений о смене менеджера и другие пространственные переходы
требуют реализации.

## Состояние лестницы

`World_ChangeStairStateImpl(lotId, stairId, state)` в TS3W 1.67.2 сначала ищет участок по первому аргументу. Нулевой ID даёт пустой результат. Остальные значения движок сравнивает с полным GUID узла в пространственной иерархии, затем проверяет тип найденного узла. Отсутствующий участок завершает вызов. У найденного участка движок получает менеджер лестниц (+0x2B4), по второму аргументу находит запись лестницы и передаёт её внутренний ID и флаг обработчику изменения состояния.

Вызывает её один метод скрипта, `Stairs.SetHiddenState`; флаг означает «лестница скрыта» (лестницы гробниц). Он выполняется при запуске скрипта лестницы, при импорте участка и при чтении данных редактора мира, а также когда лестницу прячут или открывают: отладочным взаимодействием Hide/Unhide или срабатыванием гробницы. Обычная лестница не скрыта, и вызов для неё ничего не меняет. Проход сима по лестнице этот метод не вызывает. Отказ OpenHood возможен только при настоящей смене состояния.

В Aurora Skies вызов для лестницы `59E7005090AFC0C0` передал ID участка `FFFFFFFFFFFFFFFF`. В нативном каталоге загруженных участков такого GUID нет. Фактический участок лестницы — `AE66005049690A80`. Для обычного участка загрузчик читает менеджер лестниц из ресурса `04A09283`. После таблицы лестниц следует таблица состояния с внутренними ID. Обработчик изменения состояния при включении завершает работу, если найденное значение уже истинно, а при выключении — если записи нет. OpenHood проверяет эти условия по сохранению. Изменения, затрагивающие Build/Buy и геометрию лестницы, остаются в отчёте неподдержанных операций. Порталы этой же лестницы обрабатывает отдельный вызов RouteManager.

## Маркеры комнат

`World_SetRoomMarkerSeed` и `World_ClearRoomMarkerSeed` разрешают GUID
объекта, компонент Location и менеджер участка. Установка определяет
комнату по X/Z и этажу компонента Location. Очистка удаляет запись по GUID
в карте выбранного типа маркера. При загрузке участка движок создаёт карту
пустой и строит её вызовами установки.

У типа 2 карта хранит комнату для каждого GUID. Список отмеченных комнат
содержит уникальные ненулевые номера в знаковом порядке. Обновление
публикуется только при изменении списка, включая удаление последней комнаты.
OpenHood учитывает собственный Location или размещение родителя.
Список передаётся сцене в [снимке участка](WorldWeather.md). При удалении
или переносе источника прежняя комната определяется по его GUID.

Для типа 3 (`PublicRoom`) менеджер участка использует отдельную карту,
для остальных типов — общую. После изменения менеджер вызывает обработчик
типа. Для типа 3 он получает тот же отсортированный список ненулевых
комнат и при совпадении с сохранённым ничего не делает. Иначе он сохраняет
список, пересчитывает режим показа участка (при непустом списке значение
2 вместо 3 и флаги перерисовки) и ставит в очередь сообщение `0x0A69558C`.
Подсистема вида участка обновляет наложения изменённых комнат. Режим
используется только при отрисовке участка. Управляемый код список не читает.
OpenHood хранит список типа 3 по участку. В режиме редактирования
он участвует в выборе секторов строительной сетки. Подробности о
совместной работе маркеров описаны в [модели освещения](WorldWeather.md).

Маркер уровня `LevelSkipMarker` наследует `RoomMarker`, и его `OnStartup`
вне режима строительства ставит семя типа 3 через `SetFlagsAndSeed`.
В P01 это объект `880F00E084405D00`.

При загрузке P01 светильник `AE6600504B914040` на участке `AE660050496908F0`,
этаж 1, комната 4, дважды очищает маркер типа 2 до первой установки.
Пустой список в обоих случаях сохраняется. Источник —
локальный анализ TS3W Steam 1.67.2, включая операции маркеров и обработчики комнат.

## Время восхода и заката

`World_GetSunriseTime` и `World_GetSunsetTime` возвращают десятичные часы
из полей нативного мира. При его инициализации значения копируются из
параметров неба `[MiscSkyParams]` в `SkyCommon.ini`. Точный ключ INI
`1F886EAD:00000000:5E20253AF53E517F` получен из имени `skycommon` без
расширения. Геттеры читают сохранённые поля мира без пересчёта по сезону,
игровому дню или текущему часу. Если параметр отсутствует в прочитанной
INI, нативный загрузчик использует 6,0 для восхода или 18,0 для заката.
При отсутствии активного мира оба геттера возвращают 6,0.

Для P01 значения прочитаны из установленной `Aurora Skies.world`
и равны 6,0 и 18,1. Управляемый `PostLoad` City Hall
`2A9E0050B9D0A980` запрашивает оба значения. Мост сохраняет их в состоянии
смонтированного мира. Случаи с собственной копией INI в `.nhd`, без
проверенного установленного INI или с другим порядком переопределений
пока требуют подтверждения. Источник — локальные `Aurora Skies.world` и
TS3W Steam 1.67.2.

## Книги из каталога при загрузке книжного шкафа

При `BookshelfTallLibrary.PostLoad` на участке P01 фабрика создаёт семь книг по OBJD с экземплярами `03A6`, `03D3` и `09AF`. В их OBJK указан Model. Предикат фабрики VisualState (`TS3W.exe` Steam 1.67.2) проверяет маску Effect, Model и Script. Конструктор VisualState устанавливает непрозрачный белый цвет, нулевой хеш геометрии и вес материала 1. Все 1 305 ранее сохранённых книг этих трёх видов в NHD имеют оба компонента. Фактический вызов непрозрачности с аргументами 1 и 0 оставляет цвет прежним.

Для этих книг три каталожные ссылки приводят к одному VPXY `736884F1:00000001:00000000008E0FC4` и MODL `01661233:00000001:00000000008E0FC4`. Мост открывает ресурсы в порядке приоритетов игрока. Выбор одного из четырёх именованных состояний геометрии извлекает соответствующие треугольники из IBUF для каждой группы MLOD. В том числе сохраняются группы с нулевым числом треугольников. Выбор одного из семи именованных состояний материала разрешает запись MTST в конкретный MATD с его текстурами. Очередь сцены сохраняет порядок изменения геометрии, сброса веса и назначения материала. Получатель обновляет данные отрисовки экземпляра по GUID. Последовательность проверена по нативным обработчикам сообщений геометрии и материала.

Проверка установочных ресурсов и пакетов состояния подтверждает треугольники и привязку шейдера. Отображение этого состояния на экране остаётся отдельным этапом. Диагностика сохраняет неподдержанные изменения цвета и материалы либо геометрию, для которых отсутствует проверенная привязка.

У сохранённого `BookshelfTallLibrary` с GUID `AE6600504B9140E0` нативное чтение первого индекса компонента Model разрешает по таблице ключей непосредственно MODL `01661233:00000001:000000000031CA4D`. На основном и упрощённом LOD доступны состояния `HalfFull` и `Full`. У `BookshelfModern` с GUID `2A9E0050D2C45850` сохранённое состояние — `HalfFull`, а вызов запрашивает `Full`. В его MODL `01661233:00000001:00000000000E4AB1` ни одна группа такого имени не содержит. Поиск состояния геометрии возвращает первую совпадающую запись для ненулевого хеша. При отсутствии совпадения рендерер выбирает базовый диапазон индексов группы. Совпадение с нулевым числом примитивов пропускает отрисовку группы. Состояние экземпляра учитывает основной, упрощённый и теневые LOD по точным TGI. Обе полки прошли штатный `PostLoad` в прогоне сохранения.
## Проверка положения снаружи (`World_IsPositionOutsideImpl`)

В Steam 1.67.2 запрос передаёт точку обработчику проверки снаружи. Без загруженного мира или без участка в X/Z запрос возвращает `true`. Для обычного загруженного участка движок переводит точку в систему координат LDES и ищет геометрический этаж сверху вниз. При поиске этажа без проверки покрытия высота пола сравнивается с `Y + 0.075`, а положительные этажи также требуют `Y` выше поверхности земли плюс `0.075`. Дополнительная проверка наличия покрытия пола применяется в другом режиме выбора этажа.

На выбранном уровне попадание в объём крыши даёт `false`. Затем запрос читает сектор основной сетки комнат. Ненулевой ID проверяется по первому отсортированному списку из `05512255:005122C9:<lot>`. При нулевом ID запрос читает сектор второй сетки. Ненулевое значение продолжает поиск этажом выше, нулевое завершает проверку результатом `true`. Загрузчик комнат читает сетки `B125533A:002E7B0E:<lot>` и `B125533A:002E7CF1:<lot>` в этом порядке.

В Aurora Skies P01 на участке `AE66005049690AF0` тест проверяет наружную точку уровня 0 и внутренние точки уровней 1 и 2. Отдельно для 12 неподвешенных объектов выбранный этаж совпал с сохранённым Location. Ветви с неподдерживаемой геометрией крыши, неоднозначным участком или отсутствующими ресурсами, влияющими на результат, остаются строгими ошибками совместимости.
## Состояние призрака (`World_ObjectSetGhostState`)

Метод получает GUID, тип призрака и возраст, пол и вид Сима
(`AgeGenderSpecies`). В оригинале обработчик состояния призрака находит у объекта
компонент VisualState. Без объекта или компонента вызов ничего не делает.
Тип больше нуля ставит флаг `0x10000` в поле флагов VisualState (`+8`),
тип 0 его снимает. Затем оба значения уходят сообщением `0x22` объекту, и
сцена меняет вид модели.

`Sim.OnStartup` вызывает метод для призрака: тип равен его `DeathStyle`,
для робота EP11 тип равен 23. Для гостя голографической проекции тип 26.

OpenHood хранит тип и `AgeGenderSpecies` в VisualState объекта. Вид
призрака в сцене пока не рисуется.

## Место у дороги (`World_FindPlaceOnRoad`)

Метод получает идентификатор объекта, точку, вид места и выходные
`Vector3` и `Quaternion`. TS3W ищет объект по GUID. Если точки нет, ответ
`false`. Затем поиск места использует дорожную сеть мира (`World+0x5C`,
формат в `docs/formats/world-roads-network.md`).

1. Ближайшая дорога. В список сети (`+0x30`) входят только
   дороги в порядке файла; тротуары лежат в другом списке (`+0x54`).
   Ключ дороги — расстояние от точки (X, Z) до её рамки (контрольные
   точки ± 6 м) по Z плюс по X; внутри рамки ключ 0. При пяти дорогах и
   меньше список сортируется вставками (устойчиво). При большем числе
   вызывается `std::partial_sort` до четвёртого элемента с построением
   и обновлением кучи. Просматриваются пять первых дорог. Пятый элемент
   остаётся после операций с кучей. Это прежняя вершина или исходный пятый
   элемент, поэтому он может оказаться не пятым по ключу. Для каждой из
   этих дорог поиск ближайшей точки проверяет рамку,
   расширенную на лучшее расстояние, берёт ближайший параметр t (как в
   проверках точек), зажимает его в [0, 1] и считает расстояние до кривой
   `√(dz² + dx²)`. Дорога лучше, если расстояние строго меньше.
   Вид 3 разрешает только тротуары, поэтому дорог не находит.
2. У дороги должен быть сосед хотя бы на одном конце (`vt+0x2C`):
   последняя ссылка этого конца указывает на объект сети. Иначе попытка
   повторяется с той же точкой 20 раз, и ответ `false`.
3. Смещение от оси зависит от вида места. Ширина дороги равна 6,
   тротуара — 1. Смещения для видов 0, 1 и 2 равны (6 − 2)·0,5,
   (6 − 2)·0,75 и 6 − 0,5 соответственно. Для остальных видов
   действуют следующие значения. Вид 3 даёт 0,5, вид 4 — 0,5 на тротуаре
   и 6 − 0,5 вне его, вид 5 — 6 − 2 − 0,4, прочие — 6.
4. Точка P и касательная T кривой в t считаются по степенной форме без
   подмены концов. Если `T.z² + T.x² ≤ 10⁻⁶`, ответ `false`. Направление
   `N = T · rsqrt` с двумя шагами Ньютона, боковой сдвиг
   `s = смещение · (N.z, 0 − N.x)`. Кандидаты `A = s + P` и `B = P − s`.
   Выбирается более близкий к исходной точке, при равенстве B.
5. Высота места — высота рельефа на уровне 0 с участками и без объектов, как
   у `World_GetTerrainHeightImpl`. Точка впереди — `A + N` или `B − N`, у
   неё своя высота. Вектор назад `D = норм(0 − (впереди − место))`,
   вправо `R = норм(вверх × D)` при вверх = (0, 1, 0), вверх
   `U = D × R`. Нормировка — `(z² + y²) + x²` и два шага Ньютона.
   Поворот — кватернион матрицы со столбцами R, U, D. Выбор формулы
   зависит от условия `m22 + (m00 + m11) > 0`. При неположительном следе
   выбирается наибольший из `m00`, `m11`, `m22`. Для `s = √(1 + …)`
   используется множитель `0,5 / s`.
6. Без объекта ответ `true`, место и поворот пишутся в выходы, если они
   есть. С объектом TS3W ещё проверяет его постановку и при
   неудаче сдвигает точку.

Для объекта OpenHood проверяет каждую позу тем же путём, что и при
обычной постановке без дополнительных опций. При отказе новая точка
получается сдвигом от места на метр вдоль положительной касательной дороги.
Высота пересчитывается, поиск ближайшей дороги повторяется. Всего допускается
20 попыток. На процессорах с SSE начальную оценку обратного корня даёт
`rsqrtps`. На других платформах начальная оценка равна обратному корню,
поэтому последние биты могут отличаться. В прежнем прогоне загрузки
Aurora Skies все 340 вызовов шли без объекта и с видом 4.

## Места вдоль дорог (`World_FindPlacesOnRoad`)

Метод получает объект, список игнорируемых объектов, точку, вид места,
число мест и шаг, а возвращает массивы позиций (x, y, z) и поворотов
(x, y, z, w). Список игнорируемых объектов на ответ не влияет. При одном
месте игра идёт путём `World_FindPlaceOnRoad`. При нескольких местах
объект в поиске не участвует:

1. Дороги сети сортируются по тому же ключу рамки, что и в поиске одного
   места, но интроспективной сортировкой: медиана трёх (первый, средний,
   последний), разбиение Хоара, отрезки до 28 элементов, предел глубины
   2·⌊log₂ n⌋ с переходом на сортировку кучей и в конце один проход
   вставками. Порядок равных ключей задаёт сам алгоритм.
2. Дорога без соседей на обоих концах пропускается. Тротуаров в списке
   нет, поэтому вид места дорогу не отсеивает.
3. Начало — точка кривой при t = 0, сдвинутая внутрь вдоль единичной
   касательной на шаг, если на этом конце есть сосед и он не уличный
   перекрёсток (первый список перекрёстков сети), иначе на половину шага.
   Конец — так же от t = 1. Параметры начала и конца — ближайшие точки
   кривой, зажатые в [0, 1].
4. Пока параметр меньше конечного: направление — касательная, делённая
   на свою длину; место ставится сбоку, как в поиске одного места, но для
   вида 5 смещение 6 м. Квадрат расстояния от места до исходной точки
   считается в трёх измерениях. Подходящее место запоминается. Затем точка
   сдвигается на шаг вдоль направления, и берётся ближайший параметр.
   Откат больше чем на 10⁻⁴ заканчивает дорогу. Сдвиг меньше 10⁻⁴
   заменяется на шаг, делённый на длину касательной.
5. После дороги с номером больше 3 (считая пропущенные) поиск
   останавливается, если мест уже не меньше нужного.
6. Места сортируются по расстоянию той же сортировкой. Ответ `true`, если
   мест не меньше нужного. Возвращаются первые из них, но не больше
   нужного числа.

Место подходит, если по нему может пройти маршрут. На участке это решает
проверка следов участка в круге 1 см. В помещении на этом всё, снаружи
дальше идёт проверка мира. Вне участка проверки идут по порядку:

- Полоса у дальнего по Z края рельефа: место подходит.
- Мост в точке: если высота настила отличается от высоты места меньше
  чем на 0,1 м, место подходит.
- Карта ограничений мира (`05DA8AF6`) в целых метрах точки: вес 0,5 и
  больше закрывает место. Точка вне прямоугольника рельефа тоже не
  подходит.
- Рельеф не выше уровня моря (без воды −100): место не подходит.
- Пруд мира в точке: место не подходит.
- Препятствия тайлов маршрутов (`05CD4BB3`) в тайле точки и в соседних по
  X. Контур начинается в вершине вида 14 (младшие пять битов поля usage)
  и идёт по первой ссылке до возврата к началу. Вершины того же тайла
  считаются занятыми этим контуром. Точка внутри контура по правилу
  чётности (ребро берётся полуоткрытым по Z) или ближе 0,001337 м к ребру
  закрывает место.

OpenHood использует общую с планировщиком проверку исходной точки
без профиля маршрута. Высоту настила учитывает на стороне B, как и
при поиске места вне экрана. Список исключений принимается для
совместимости. На постановку одного объекта он также не влияет.
Выходы записываются вместе при успехе. При нехватке мест старые ссылки
не заменяются. В прежнем прогоне загрузки Aurora Skies все 84 вызова
шли без объекта, с видом 0, пятью местами и шагом 16.

## Место на дороге вне экрана (`World_FindPlaceOnRoadOffScreen`)

Метод получает GUID объекта, исходную точку, вид места и желаемое
расстояние в метрах. Обёртка `SimIFace.World` заранее выделяет два
массива на три и четыре числа. При успехе движок записывает в них одну
позицию XYZ и один поворот XYZW. При отказе возвращает `false` и оставляет
оба массива как были. Обёртка в этом случае отдаёт скрипту пустые массивы.

1. Радиус поиска не меньше метра. Перебираются улицы с соседом хотя бы
   на одном конце. Отдельные пешеходные дорожки в этот список не входят,
   поэтому для вида 3 подходящих мест нет. Вид 4 использует тротуар самой
   дороги.
2. В плоскости XZ от исходной точки проводится луч через середину каждой
   кривой. Пусть `r` — радиус, а `d` — расстояние до середины. Если
   `|d² − r²| / r² > 4` или направление слишком короткое для нормировки,
   улица пропускается. Точка на луче в `r` метрах от начала проецируется
   на ось улицы с ограничением параметра кривой от нуля до единицы.
   Для полученной проекции та же относительная ошибка должна быть не
   больше двух. Она задаёт порядок проверки улиц по возрастанию. Порядок
   при равенстве определяет та же сортировка, что и для мест вдоль дорог.
3. Сторона улицы выбирается по близости к точке на луче. Боковое
   смещение и поворот вычисляются как для мест вдоль дорог. Обе пробы
   высоты учитывают пол участка. На стороне, где движение идёт против
   касательной, пробы также учитывают настил моста.
4. Камера проверяет сферу вокруг места. Радиус берётся от физического
   тела объекта. Если тела нет, радиус равен одному метру. Сначала
   проверяются точки за кадром, затем в прежнем порядке видимые точки.
   При отсутствии камеры все точки считаются находящимися за кадром.
   У модели без геометрии радиус тела бесконечен, и при наличии камеры
   видимыми считаются все точки.
   Первый подходящий результат завершает поиск.
5. Только для вида 0 проверяется проходимость исходной точки без фильтра.
   Каждое рассматриваемое место также должно допускать маршрут по земле
   от него до исходной точки. Остальные виды обходятся без планирования.

Вызов без объекта и вызов с GUID, по которому объект не найден, проходят
одинаково. Для существующего объекта перед планированием проверяется
размещение на месте с поворотом выбранной полосы. И для скрытых,
и для видимых точек действуют одинаковые правила.

- Для места в открытом мире четыре замера высоты земли по углам модели
  сравниваются с высотой в центре. Без модели углы берутся у квадрата
  со стороной метр вдоль мировых осей. Настил моста эти замеры не меняет.
  Допустимый перепад задаёт `WorldFlatnessTolerance` в разделе
  `WorldObjectPlacement` ресурса `LotSettings`. Равенство допускается.
- Уклон разрешается не проверять для симов, при соответствующем флаге
  или категории строительства в OBJD, а также при разрешении на всех
  активных областях размещения FTPT. Пустой набор разрешения не даёт.
- У объекта с моделью центр проверяемой коробки поднят на половину высоты.
  Без модели проверяется куб со стороной два метра и центром в точке
  размещения. Коробка не должна пересекать тела других объектов, которые
  сейчас следуют по маршруту. Флаги видимости для луча на это не влияют.

Если точка лежит внутри участка и у объекта есть компонент Location,
исходный движок передаёт проверку системе строительства и покупки.
OpenHood пока отмечает именно этот случай как нереализованный.

## Место для особого объекта участка (`World_FindGoodLocationForSpecialLotObject`)

Метод получает объект, объект-ориентир, участок и выходные `Vector3` и
`Quaternion`. Скрипт `Lot.EnsureLotObjects` ставит им почтовый ящик и
уличный мусорный бак жилого участка. Бак получает ящик как ориентир, и
ящик к этому моменту уже в мире. Если объекта или участка нет, ответ
`false`.

Позиции считаются в тайлах участка. Отступ e равен 1 на плавучем доме и
0 на остальных участках. Середины краёв: край 0 — (W/2, e), 1 — (W − e,
D/2), 2 — (W/2, D − e), 3 — (e, D/2), деление целочисленное. Объект
смотрит наружу: поворот в восьмых долях оборота равен 2, 0, 6 и 4 для
краёв 0–3.

Проход по краю k от середины M идёт по двум рядам: внешнему, затем на
тайл глубже. Длина L равна W − 2e для краёв 0 и 2 и D − 2e для краёв 1
и 3. Для i = 1…L сдвиг o равен 0, +1, −1, +2, −2, … Координата вдоль
края равна `fmod(M + o − e − 0,5, L − 1) + e + 0,5`, со знаком делимого.
Поперёк края берётся центр ряда.

Кольца начинаются с прямоугольника от e + 2 до W − e − 2 и D − e − 2.
Стороны обходятся по порядку: низ (поворот 2), правый край (0), верх (6),
левый край (4), по центрам тайлов. Затем прямоугольник сужается на тайл
с каждой стороны.

Порядок этапов, первый успех — ответ:

1. Если ориентир есть, проход по краю, чья середина в мире (с Y участка)
   ближе всего к позиции ориентира в трёх измерениях. При равенстве
   берётся меньший номер.
2. Четыре прохода по краям, начиная с уличного края s. Это край, чья
   середина ближе всех (X, Z) к своей ближайшей дороге, как в поиске
   места у дороги. Середина, у которой касательная дороги не длиннее
   √10⁻⁵, не участвует. Без сети дорог s = 0.
3. Кольца.
4. Четыре прохода в смягчённом режиме. Край берётся (s + j) mod 4, а
   середина — края j. Игра делает именно так.
5. Кольца в смягчённом режиме, затем кольца без проверки объектов
   участка.
6. Случайные места. Генератор засевается счётчиком тактов процессора,
   поэтому этот этап не воспроизводится.

Тест места: точка лежит в [0, W] × [0, D] и уровень 0 входит в диапазон
уровней участка. Для почтового ящика и уличного бака дальше нужно одно:
пока проверка объектов участка включена, номер комнаты в определении
комнат 1 в четверти тайла под точкой на уровне 0 должен быть нулём.
У этих объектов нет компонента следа, нет размещения на стене и вырезов.
Флаги каталога не запускают остальные проверки теста размещения на
участке.

Ответ — точка участка на высоте пола уровня 0, переведённая в мир
поворотом участка вокруг Y и его позицией. Поворот объекта —
кватернион вокруг Y на угол участка плюс поворот места, где восьмая доля
оборота равна float `0x3F490FDA`. Угол участка больше 6,28319 при
загрузке уменьшается на целое число оборотов.

OpenHood повторяет поиск для объектов, у которых тест размещения сводится
к этим проверкам. Это видно по полям каталога: нет следа, нет размещения
на стене и вырезов, сброшены флаги, запускающие другие проверки. Вызов
записывается в нереализованные, если объект другой, если это сим и если
поиск дошёл до случайного этапа.

## Внутренняя точка участка и настил

`World_LotGetPtInsideImpl` усредняет мировые X и Z четырёх углов участка
в обратном порядке обхода границы. В полученной точке запрос высоты
проверяет пол нулевого уровня с учётом порядка участков, затем рельеф.
Высоты углов, воды и настила моста в расчёт не входят. Для неизвестного
участка результат равен нулевому вектору.

`World_IsDeckFoundationAtLotLocImpl` получает местные X и Z и знаковый
уровень фундамента. В центре плитки нужны все четыре сектора, на диагонали
два, внутри сектора один. На общей границе подходят секторы с любой
стороны, в вершине достаточно подходящей пары хотя бы на одной из четырёх
прилегающих плиток. Пустой сектор исключает проверяемый набор. Разные
материалы допустимы, если каталог подтвердил одинаковый тип. Типы 3, 5
и 6 относятся к бассейнам и фонтанам. Для одного и того же материала
отсутствие записи в каталоге не исключает настил. Вне участка или диапазона
уровней, а также для неизвестного участка результат равен `false`.

## Бассейны

`World_HasPoolImpl` ищет участок по полному идентификатору. Из `LotLocation`
используются местные X, Z и знаковый этаж. Каждая целая координата проходит
через число одинарной точности, затем берётся её младший знаковый байт.
В начале плитки выбран сектор с маской 8. Проверяются основания на указанном
этаже и этажом ниже. Достаточно совпадения на любом из этих уровней.

`World_IsInPoolImpl` ищет первый участок, содержащий мировую точку по X и Z.
Поворот и начало координат участка определяют местную позицию. По высоте Y
выбирается этаж пола под точкой с допуском 0,075 м и обычной проверкой
границы воды. Проверяется только основание этого этажа, сектор задают
дробные части местных X и Z. Поэтому на уровне борта над основанием запрос
плитки может вернуть `true`, а запрос мировой позиции — `false`.

Оба запроса требуют, чтобы все четыре сектора плитки имели общий вид
основания 3 или 6. Фонтан, пустой сектор и смесь разных видов не подходят.
Если центр плитки попадает в прямоугольник криволинейной границы, хотя бы
одна из трёх вершин выбранного треугольника должна принадлежать области
бассейна. Вне участка, без активного мира или без подходящего основания
результат равен `false`.

Источник — локальный анализ двух привязок ScriptCore и запросов участка
в версии 1.67.2 для ПК. См. [основания](../formats/catalog-foundation.md)
и [границы бассейнов](../formats/lot.md).

## Фокус разреза стен

`World_SetWallCutawayFocusPosImpl` принимает мировые координаты. Изменение
любой из трёх координат обновляет фокус в открытом мире. Для первого
подходящего участка сохраняются его идентификатор, местные X и Z и этаж
по высоте пола под точкой. За границами участков идентификатор равен нулю,
местные координаты равны −1, этаж равен нулю. Повтор той же точки сохраняет
предыдущий результат. При закрытии мира состояние исчезает.

Изображение получает эти данные из ScriptCore через
`openhood_get_wall_cutaway_focus_v1`. Фокус дополняет обычный разрез
только на совпавших участке и этаже. Знаковый номер этажа переводится
в номер уровня модели с учётом подвалов. Камера сохраняет своё положение.

От точки в сторону камеры строится путь по сетке стен. Подъём ограничен
тремя метрами. На каждом шаге меняется одна координата. Для отрицательного
направления отсчёт начинается с предшествующей клетки. Диагональ
проверяется внутри отмеченной клетки, осевая стена — по двум смежным
клеткам или по одной у нулевой границы. Разрез скрывает полные стены,
примыкающие к любому из двух концов найденного ребра. На следующие
вершины по цепочке разрез не распространяется. Отображение фасада,
крыши и режим опущенных стен от этой точки не зависят.

## Высота заданного уровня (`World_GetLevelHeightImpl`)

Метод принимает мировые координаты X, Z и знаковый номер этажа. Без активного мира он возвращает `0`, за пределами мира — `-100`.

Внутри мира используется тот же расчёт, что и при прокладке маршрута. Участки проверяются в порядке размещения. Для точки за краем участка координату по каждой затронутой оси сдвигают на `0.01` м внутрь. Первый подходящий участок даёт высоту пола нужного этажа с учётом высоты самого участка. За диапазоном сохранённых этажей отсчёт идёт от крайнего слоя с шагом `3` м. Фонтан на заданном этаже добавляет `0.1875` м.

Если ни один участок не дал высоту, берётся поверхность коллайдера рельефа независимо от этажа. Настилы мостов, море и пруды не поднимают результат. При нехватке обязательных данных активного мира OpenHood регистрирует неподдержанный запрос и возвращает `-100`.

## Изменение высоты вершины участка (`World_LotSetTerrainHeightImpl`)

Метод принимает идентификатор участка, локальные X и Z и **мировую** высоту. Координаты вершины усекаются до целого и проходят проверку в знаковом байте. Внешний ряд вершин остаётся неподвижным. Из Y вычитается высота начала участка. Изменяется слой этажа 0, индекс которого равен минус нижнему этажу из LDES.

При обычных ограничениях строительства проверяются допустимый диапазон локальных высот, покрытие четырёх примыкающих клеток, фундамент бассейна и фонтана, зазор над подвалом и под перекрытиями, а также примыкающие стены. В частности, плитка с узором и ненулевой маской пола запрещает деформацию всех четырёх углов. Такой отказ штатный, метод ничего не возвращает.

Успешная правка меняет высоту вершины и соответствующее значение в сетке воды (локальная высота минус один метр). Обе сетки публикуются вместе в памяти сеанса. Следующие запросы высоты и поиска получают обновлённые данные. Открытая сцена забирает последнюю версию сетки один раз за кадр и обновляет вершины и нормали с прежними отверстиями и материалами. Исходный пакет на диске остаётся неизменным.

Границы реализации охватывают обычный рельеф сохранённого участка. Специальные ограничения редактирования, реакции модульных лестниц и перемещение объектов при изменении опоры отдельно не воспроизведены.

## Высота рельефа в точке (`World_GetTerrainHeightImpl`)

Метод получает X, Z и флаг учёта объектов. TS3W вызывает общую функцию высоты рельефа для уровня 0 с проверкой участков:

1. Точка вне мира даёт `-100`.
2. Для каждого участка, в ячейку сетки которого попадает точка, берётся пол уровня 0 и подъём фонтана `0.1875`. Первая высота, отличная от `-100` больше чем на `2^-16`, становится ответом.
3. С флагом объектов TS3W дополнительно сравнивает высоту объектов с картой высот.
4. Если высоты ещё нет, ответом становится карта высот мира.

OpenHood находит участок под точкой так же, как для типа поверхности. Высота пола описана в следующем разделе. Вызов попадает в счётчик нереализованных, если точка попадает на два участка. В этих случаях возвращается `-100`.

### Высота с объектами

Из объектов в расчёт входят только дорожные мосты, и только если пол участка высоты не дал. Мосты перебираются с конца списка. Мост держит точку, если она лежит в рамке его сплайна, а ближайшая точка сплайна находится не дальше 6 м; за концами сплайна решает след объекта моста. Тогда высота настила моста сравнивается с картой высот, и ответом становится бо́льшая из двух.

Сплайн моста меняет его настройка. Она читает три маршрутных слота объекта моста. Если у сплайна не выставлен признак сохранения формы (поле `flag_b` сплайна в `oh_formats::world_roads`), настройка заменяет сплайн прямой от первого слота к последнему. Объект без трёх маршрутных слотов не настраивается, и такой мост точку не держит. Мосты настраиваются при перестройке кусков дороги в обновлении мира. Успевает ли она пройти до запросов скриптов при загрузке сохранения, не проверено.

OpenHood не воспроизводит высоту настила и момент настройки. Поэтому вызов с флагом объектов получает ответ только там, где точку не может держать ни один мост: ни по сплайну из файла, ни по прямой между слотами. Прямая проверяется с запасом 1 см. Там ответ совпадает с ответом без флага. Мост, у которого нет известного сплайна, или объект моста, чьи слоты и позу OpenHood не прочитал, оставляют вызов нереализованным. До версии 13 мост хранит собственную запись сплайна, и OpenHood её сохраняет.

### Фонтан под точкой

Проверка фонтана переводит точку в координаты участка и проверяет тип фундамента на уровне 0. Фонтан ищется в слое фундаментов участка `B125533A:0093D6D6` (`Lot/DeckFoundationLayer`, `Lot+0x2A4`, формат в `docs/formats/lot.md`). В каждой клетке слоя четыре продукта по секторам. Продукт — младшие 32 бита экземпляра каталожного фундамента `316C78F2` (`docs/formats/catalog-foundation.md`). Фонтан — фундамент вида 5.

Дробные части X и Z считаются от `floor`. Близкой к нулю считается часть с модулем не больше `2^-16`.

1. Обе части близки к нулю: точка в вершине. Вершина — X и Z, округлённые к ближайшему чётному (`fistp`), младший байт каждого. Опрашиваются четыре клетки вокруг: (x−1, z−1) с секторами +x и +z, (x, z−1) с −z и +x, (x, z) с −z и −x, (x−1, z) с +z и −x (таблица смежных секторов). Достаточно одной.
2. Близка к нулю одна часть: точка на ребре. Для части X ребро идёт из (`floor(x + 0,5)`, `floor(z)`) в ту же X и Z + 1. Для части Z ребро идёт из (`floor(x)`, `floor(z + 0,5)`) в X + 1 и ту же Z. Сначала опрашивается сектор слева от ребра, потом слева от обратного ребра. Это правило совпадает с поиском комнат по сторонам двери ниже.
3. Обе части равны 0,5 с тем же допуском: центр клетки `floor`, все четыре сектора, режим «любой».
4. Иначе клетка `floor` и сектор, в котором лежит точка. При dx > dz: сектор −z, если 1 − dx > dz, иначе +x. При dx ≤ dz: −x, если 1 − dx > dz, иначе +z.

Запрос фундамента возвращает «нет» для клетки вне участка или уровня вне диапазона LDES. В остальных случаях он идёт по выбранным секторам по порядку −z, +x, +z, −x. Пустой сектор (`-1`) даёт «нет». Продукт, отличный от найденного ранее, допустим, только если оба есть в каталоге и их вид одинаков. Иначе ответ «нет». В режиме «любой» пустой или несовместимый сектор останавливает перебор, и остаётся найденный продукт. Фонтан есть, если итоговый продукт есть в каталоге и его вид равен 5.

Каталог фундаментов (поле `+0xAC`) TS3W заполняет при загрузке из всех ресурсов `316C78F2` по экземпляру. Поиск по каталогу идёт по возрастанию экземпляра и сравнивает младшие 32 бита. OpenHood берёт победившие ресурсы VFS этого типа в том же порядке. Если один экземпляр встречается в нескольких группах, вызов записывается как нереализованный. Если у участка нет слоя фундаментов, TS3W создаёт пустой слой, и фонтанов на участке нет.

В сохранении P01 слой есть у всех 84 участков. Фонтанные продукты `137CE4C0` и `9E892AC4` (вид 5) лежат на 18 участках.

## Тип поверхности в точке (`World_GetTerrainTypeImpl`)

Метод возвращает флаги `TerrainType`. Оригинал проверяет
точку по порядку. Сначала идут проверки только для уровня 0. Если высота
рельефа ниже уровня моря, это море (`2`). Если точка попадает в пруд
мира, это пруд (`8`). Затем на участке запрос различает бассейн
(`0x40`), пруд участка (`0x80`), пол (`0x20`) и землю участка (`0x10`).
Вне участка остаются дорога (`4`) и обычная земля мира (`1`).

Высоту рельефа вне участков даёт карта высот мира. За пределами мира она
равна `-100`. Уровень моря хранится в ресурсе воды мира
(`docs/formats/world-water.md`). В Aurora Skies он равен `10.1`.

На участке высоту для уровня 0 даёт пол уровня 0: высота сетки
`B125533A:0093D6D4` в точке плюс Y начала участка. Сначала запрос высоты пола
переводит точку в координаты участка и сдвигает её на `0.01` внутрь по каждой
оси, где она вышла за край: отрицательную координату увеличивает, большую
ширины или глубины участка уменьшает. Если точка и после сдвига вне
`[0, ширина] × [0, глубина]`, ответ — `-100`, и запрос высоты рельефа считает, что пола
нет. В Aurora Skies так отвечают 74 точки у краёв участков: маршрутизация
относит их к участку, а сетка пола их не покрывает. У фонтана высота для сравнения с морем
поднимается на `0.1875`. Вода [пруда мира](../formats/world-pond.md)
сравнивается с исходным полом без подъёма. Пролёт моста исключает пруд.

Для самого участка используются данные нулевого уровня даже при запросе
другого этажа. Сначала проверяются бассейны, затем пруд участка и узор
напольного покрытия. Если все проверки отрицательны, это земля участка.
Сектора и условия по каждой плитке приведены в разделе
[«Тип поверхности на участке»](LotTerrainType.md).

Вне участка море определяется по строгому превышению высоты рельефа.
При равенстве высот проверка продолжается. Вода пруда мира должна быть
выше земли в точке, а пространство под дорожным мостом исключается.
Для уровней, отличных от нулевого, обе проверки воды пропускаются.

Поиск дороги учитывает проезжие части и перекрёстки. Тротуары и отдельные
пешеходные дорожки дают обычную землю мира. Эту же классификацию получает
фильтр маршрута при запрете целей на дороге. В отсутствие дорожной сети
после проверок воды остаётся обычная земля.

Рыболовное место `FishingSpawner12` (#7308 при загрузке P01) стоит на
участке `AE66005049690C10` в выкопанном пруду. Пол уровня 0 под ним лежит
на высоте около `9.93`, ниже моря `10.1004`. Вокруг только улица, поэтому
подъёма нет, и TS3W отвечает «море» (`2`). Пруд участка эта точка тоже
прошла бы, но проверка моря идёт раньше.

## Материал в точке (`World_GetTerrainSurfaceTypeImpl`)

Вызов получает мировые X, Z и целый этаж, возвращает индекс материала.
При отсутствии активного мира ответ равен 0. На PC 1.67.2 первая
проверка ищет участок в порядке обхода границ мира.

Вне участков сначала проверяется проезжая часть (31), затем тротуар
дороги (32), отдельная дорожка (10) и море (35). Вода начинается при
равенстве высоты моря и точки пересечения с рельефом. Пролёты мостов
и полы участков в этом сравнении не участвуют. Этаж не ограничивает
проверки дорог и моря.

На участке точка переходит в локальные координаты. Первой проверяется
вода на указанном этаже, включая бассейн (37). Затем идёт лужа с
ненулевой маской покрытия (38). Состояние луж читается заново при
каждом вызове. Для плитки и этажа берётся младший знаковый байт.
Сектор выбирается по диагоналям, как в [запросе имени материала](WorldRooms.md).

1. Для отделки пола сначала проверяется явный индекс товара, затем
   старший бит категории. Если они не определили материал, используется
   имя из первого канала узора. При пустом имени берётся имя товара.
2. Для каждого слоя краски участка учитываются девять вершин сектора
   с шагом в четверть клетки, включая обе диагонали. Побеждает наибольшее
   целое среднее по ненулевым отсчётам. При равенстве остаётся первый
   слой в порядке обхода хеш-таблицы. По ключу текстуры ищется ненулевая
   запись каталога кистей `04ED4BB2`. Версия 3 добавляет номер материала.
3. При отсутствии подходящего покрытия проверяются контуры в центре
   сектора и базовый материал участка на нулевом уровне.

Если материал не определён, только на уровне 0 читается карта мира.
X и Z округляются до ближайших целых, половины к чётному. Основной
источник — сетка `06DC847E:0:1` активного пакета или установленного
мира. При её отсутствии ищется ресурс `08BF4D18` по хешу имени мира.
Если отсутствуют обе сетки, запрос восстанавливает ячейку по весам
`3D8632D0` в порядке слоёв блока `9063660D`. Слои идут сверху вниз
до первого непрозрачного или преобладающего покрытия. Веса ниже 1 %
пропускаются. Для версии 12 индексы берутся из таблицы, для версии 11
из каталога кистей. Повреждённые данные отмечаются в счётчике
неподдержанных запросов.

## Комната точки и комнаты по сторонам двери

`World_GetRoomIdAtPosOnLotImpl` получает идентификатор участка, мировую
позицию и номер определения комнаты. Поиск идёт только на указанном
участке. Точка переводится в координаты участка. Ближайший этаж выбирается
по высоте без проверки покрытия пола, при равенстве расстояний берётся
нижний этаж. Для определений от 0 до 3 используется соответствующая сетка
комнат, для остальных значений — сетка 2.

Координаты X и Z округляются вниз, затем номера плитки и этажа читаются
как знаковые байты. Дробные части X и Z определяют один из четырёх
секторов плитки. Если после сужения координат удалённая точка попала
в сетку, этаж всё равно отсчитывается от рельефа в исходной точке.
При отсутствии участка, сетки или ячейки ответ равен `-1`. Значение
`0` в ячейке обозначает внешнее пространство и возвращается без замены.
Повреждённые данные отмечаются в счётчике неподдержанных запросов.

`World_GetRoomIdAtPosImpl` в Steam 1.67.2 выбирает участок по X/Z и читает выбранную `eRoomDefinition`. При отсутствии участка или менеджера ответ `-1`. Значение определения вне 0–3 выбирает сетку 2. Для обычного участка при поиске ближайшего этажа сравнивают Y с интерполированными высотами, затем используют середину между соседними этажами. Граница уровня 0 учитывает высоту поверхности воды участка `05FF6BA4:00FF2067` и допуск `0.075`. Без воды эта поверхность на 1 ниже пола уровня 0. Для специальных подводных участков и участков с затопленной границей требуется отдельная ветвь этого запроса.

`World_GetRoomIdImpl(lot: u64, location: LotLocation, definition: i32) -> i16`
ищет участок и его менеджер комнат (`+0x298`).
Без них ответ `-1`. `LotLocation` передаётся по значению, 12 байт:
`mX: i32`, `mZ: i32`, `mLevel: i8` (смещение 8), `mRoom: i16` (смещение 10).
Точка `(mX, mZ)` берётся как `f32` без сдвига к центру плитки. Вместе с
этажом и флагом 1 она передаётся менеджеру комнат. Тот берёт сетку
`definition` без проверки границ. OpenHood для значений вне 0–3 записывает
вызов как неподдержанный. Преобразование в клетку округляет X и Z вниз и хранит младший
байт каждого. Поиск в сетке читает эти байты со знаком: `mX = 257` даёт плитку
1, а `mX = 255` — плитку `-1`. Сектор зависит от дробных частей. В углу плитки это
код 8, то есть четвёртый сектор (`dx ≤ dz`, `1 − dx > dz`). Слой равен этажу
минус нижний этаж участка. Плитка или слой вне сетки при флаге 1 дают
`-1`.

`World_GetDoorRoomsImpl` использует направленные стеновые вырезы каталога OBJD и положение объекта на участке. Нативный загрузчик вырезов читает 24 байта на запись. Первые 16 байт дают две пары `f32` X/Z, следующие `u32` задают режим и индекс ключа маски. Обычные вырезы идут парами. Запрос поворачивает и размещает первую запись каждой пары, округляет вершины, находит сектор с каждой стороны и возвращает обе комнаты в порядке направления. Знаки, повторяющиеся комнаты и порядок сохраняются при переносе `SAFEARRAY(I4)` через мост Mono. Поддержаны вырезы режима 0.

Поворот берётся из Location: угол делится на π/4 и округляется до ближайшего с чётным при равенстве, остаток по модулю 8 даёт восьмую часть оборота. По этому значению поворачивается отрезок A→B выреза. Чётные значения — обычный поворот на 0°, 90°, 180° и 270°: (x, z) → (x, z), (z, −x), (−x, −z), (−z, x). Нечётные устроены иначе. Признак «B.x > A.x не совпадает с A.z > 0» выбирает, у какого конца менять знак координаты, а к ней прибавляется номер пары `t`, который вызывающий код передаёт четвёртым аргументом:

- 1: X = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`; Z = (−A.x, −B.x);
- 3: X = (−A.z, B.z) при признаке, иначе (A.z, −B.z), минус `t`; Z = (−A.x, −B.x);
- 5: X = (−A.x, −B.x); Z = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`;
- 7: X = (A.z, −B.z) при признаке, иначе (−A.z, B.z), плюс `t`; Z = (A.x, B.x).

После сдвига на X/Z из Location и округления до байта запрос выбирает клетку стороны отрезка, затем маску секторов. Для прямого отрезка это один сектор: B выше по Z — клетка (A.x − 1, A.z), сектор 1; ниже — (B.x, B.z), сектор 3; правее по X — (A.x, A.z), сектор 0; иначе (B.x, A.z − 1), сектор 2. Диагональ закрывает два сектора: вверх-вправо — (A.x, A.z), секторы 2 и 3; вверх-влево — (B.x, A.z), 0 и 3; вниз-влево — (B.x, B.z), 0 и 1; вниз-вправо — (A.x, B.z), 1 и 2. Поиск комнаты берёт младший сектор маски. Клетка вне сетки комнат даёт 0: запрос передаёт нулевой признак, и `neg`/`sbb` в ветке выхода за границы возвращает 0.

На участке `AE66005049690AF0` сохранения P01 запрос комнаты вернул 0 у наружной точки и 26 у точки уровня 1. У `880F00E085F2AC20` из установленного OBJD `319E4F1D:00000000:0000000000000CC3` четыре пары сторон дают `[0,5,0,5,0,5,0,5]` на основной сетке и нули на сетке 3.

## Проверка блокировки портала

Источник — метаданные и регистрация событий в локальных сборках `SimIFace` и `ScriptCore` Steam 1.67.2.
После подписки и отписки `World` передаёт в `RegisterCallbackDelegate` всю текущую цепочку
обработчиков. Для события `WorldEvent.OnPortalLocked` (59) прослойка запоминает эту цепочку
целиком. Пустая ссылка снимает регистрацию. Та же точка регистрации передаёт
[событие маршрута](RouteSimulation.md) (57) отдельному адаптеру. Для остальных
событий сохраняется исходный импорт `World_RegisterCallbackDelegateImpl`.

Перед открытием сохранения `oh_save_enable_portal_locked` получает один постоянный указатель
на управляемую функцию. Для [поиска маршрута](RouteSearch.md) Rust освобождает блокировку
`READERS` до вызова обработчиков, поскольку они могут сами обращаться к данным мира.
Вызов использует цепочку на момент входа. Изменения подписки во время вызова видны следующему запросу.

Первые три аргумента — 64-битные идентификаторы участка, перемещаемого объекта и владельца портала.
Далее идут комнаты отправления и назначения. В каждой из них сохраняются все 16 бит при передаче
из `u16` в управляемый `Int16`. Последний входной байт задаёт исходное состояние замка (0 или 1).
При успехе функция возвращает 1 и записывает полный `UInt32` последнего обработчика, включая ноль.
Отсутствие подписчиков, недопустимый входной байт и исключение скрипта дают статус 0.
В таком случае поиск не получает решения о доступе. Исключение также попадает в журнал.

## Следы объектов

`World_ObjectEnableFootprint` (TS3W 1.67.2), `World_ObjectIsFootprintEnabled` и `World_ObjectResetFootprintState` находят объект по GUID и его компонент Footprint. Без объекта или компонента все три возвращают `false`. Enable и Reset при найденном компоненте возвращают `true` независимо от того, нашлась ли область с таким именем.

Компонент держит два ресурса FTPT (формат в `docs/formats/footprint.md`) и два массива текущих флагов, по слову на многоугольник. Первый массив соответствует списку областей размещения первого ресурса, второй — списку областей слотов второго. Бит `0x4` означает, что область включена.

Загрузчик компонента читает ключи и массивы флагов, а указатели на ресурсы (`+0x28` и `+0x30`) остаются нулевыми, если ресурса нет ни в одном пакете. Обработчик списка областей пропускает список с нулевым указателем, поэтому сохранённые флаги такого списка не читаются. В Aurora Skies у восьми объектов из магазинного набора (каталог `D653E65070B6FD32` из `StoreFix_Fixes.package`) нет ресурса `D382BF57:00000000:D653E65070B6FD32`. OpenHood строит для такого списка пустой набор областей и не сравнивает его сохранённые флаги.

У объекта, созданного скриптом, компонент Footprint есть, если он указан в списке компонентов OBJK (`0xC807312A`). Ключи ресурсов компонент берёт из свойств OBJK, которые ищутся по хешу FNV-1 32 имени в нижнем регистре. Свойство `footprintKey` (`0xFF0F8907`) даёт ресурс областей размещения, `0x389CED06` — ресурс областей слотов. Во всех OBJK базовой игры встречается только `footprintKey`. Для чтения ресурсов компонент регистрирует обработчик событий 1 и 2. Если число слов в массиве не совпадает с числом областей, массив размещения получает размер списка и копию заданных в ресурсе флагов, а массив слотов только меняет размер. У нового компонента оба массива пусты, поэтому флаги размещения равны флагам ресурса, а слова слотов равны 0. Без ресурса массив очищается. Тот же обработчик читает ресурсы компонента, загруженного из сохранения; при равном числе слов и областей сохранённые слова остаются. OpenHood строит такое же состояние при первом запросе к созданному объекту. Объект без компонента Footprint в OBJK отвечает `false`, как и в оригинале.

Если Enable или Reset у созданного объекта меняет хотя бы одно слово, оригинал передаёт объект в маршрутизацию, а этот путь OpenHood для созданных объектов не моделирует. Такой вызов остаётся неподдержанным, и флаги не меняются. Вызов без изменения поддержан.

- Enable сначала ищет имя в первом списке. Если там есть хотя бы одна область с этим именем, у всех таких областей бит `0x4` ставится или снимается, а второй список не просматривается. Иначе то же выполняется во втором списке.
- IsEnabled возвращает бит `0x4` первой найденной области в том же порядке поиска; неизвестное имя даёт `false`.
- Reset возвращает всем областям авторские флаги из ресурсов.

### Имена контуров и попадание точки

`World_ObjectGetFootprintNameHashes` перечисляет уникальные имена из
основного ресурса размещения в порядке первого появления. Нулевое имя
и выключенные контуры сохраняются. Отсутствующий ресурс и существующий
ресурс без областей дают разные результаты на нативной границе.

`World_ObjectFootprintContainsPoint` переносит вершины совпавших
полигонов в мир и проверяет точку по XZ. Временный буфер вмещает
до 16 вершин на полигон. `World_ObjectFootprintContainsPoints` принимает
ID объектов и переносит их положения в локальные координаты владельца.
На участке оба запроса выбирают ближайший к точке этаж с учётом высоты.
Вне участка сравнения этажей нет.

Пакетный вызов сохраняет порядок входа, пропускает отсутствующие объекты
и выдаёт индекс за каждое попадание в полигон. При отсутствии попаданий
старое значение выходной ссылки остаётся у вызывающего скрипта.

### Границы именованной области

Источник — локальный разбор импорта `ScriptCore.World` и нативного обработчика
`World_ObjectGetFootprintExtents` в версии PC 1.67.2, включая сбор областей
Footprint и преобразования компонента Tree.

Запрос принимает GUID объекта и точный 32-битный хеш имени. Ноль тоже
сравнивается как имя. Если нет объекта или одного из компонентов Footprint,
Transform и Location, запрос возвращает `false` и оставляет все три выхода
без изменений.

Движок объединяет все совпадения в порядке хранения. Сначала идут области
размещения, затем дополнительный динамический список, если он установлен,
затем области слотов. На PC 1.67.2 компонент создаётся без дополнительного
списка, а все найденные вызовы установки ресурсов передают для него ноль.
Поэтому для сохранённых и созданных из OBJK объектов OpenHood читает два
списка FTPT. Запрос не проверяет регистрацию, видимость, флаги
включения и маски. Если сохранённые массивы флагов расходятся по длине с FTPT,
для расчёта границ достаточно самих многоугольников. Проверки операций с
флагами сохраняются.

Каждую вершину `(x, 0, z)` поворачивают мировым кватернионом владельца
и прибавляют его мировое положение с учётом родительского слота. По X и Z
выбирают минимумы и максимумы. Границы из самого FTPT не используются.
Для нескольких растений в одной группе каждый многоугольник повторяется
для каждого экземпляра. Перед мировым преобразованием его масштабируют
и переводят в систему первого экземпляра. У одиночного растения этого шага нет.

Запись начинается с этажа типа `int8`, затем идут два `Vector2` с минимумами
и максимумами XZ. К текущему этажу Location (для `i32::MAX` берут ноль)
прибавляется смещение последней совпавшей области. Остаётся младший байт.
При отсутствии имени запрос возвращает `false`, использует смещение −128
и записывает границы `[f32::MAX; 2]`, `[f32::MIN; 2]`. Найденная область
без вершин даёт `true` и своё смещение. Сами границы она не меняет.

### Следы, которые строит движок

У лестниц, платформ, бассейнов и сборных фонтанов области размещения строит сам движок и ставит их вместо ресурса из пакета. FTPT в пакете для них только заглушка из одной области, поэтому число сохранённых флагов с ней не совпадает. В Aurora Skies таких объектов 234: 188 лестниц (OBJD 1603), 27 платформ (10003078), 12 бассейнов (2295) и 7 фонтанов (10003475); ещё у одного объекта (фургон мороженщика) отличается только список слотов.

Активных областей размещения (`0x5`) у этих объектов в сохранении нет, маршрутные имеют флаги `0x6` или `0xE`. Все четыре генератора пишут в область маску пересечений 8. Сами многоугольники есть в сохранённых формах маршрутизации типа 4: первая группа содержит области `0x6`, вторая (ступени лестниц) — области `0xE`.

Для объекта, загруженного из сохранения, OpenHood не подставляет заглушку. При проверке по маршрутным областям (`0x6`) он берёт многоугольники из сохранённых форм, если их число в обеих группах равно числу флагов. Если форма устарела (объект двигали или меняли) или числа расходятся, а также если у объекта есть активная область размещения, запрос остаётся неподдержанным.

Для объекта, созданного во время игры, OpenHood этих областей не строит и берёт след из пакета, то есть заглушку. У лестницы это одна область 1 × 1 м с флагами `0x6`: проверка клетки видит занятой только её, а остальные ступени считает свободными. У заглушек платформы, бассейна и фонтана флаги 0, такой объект клетку не занимает. Отказа в этих случаях нет, ответ расходится с оригиналом.

След, построенный движком, OpenHood узнаёт только по расхождению числа сохранённых флагов с числом областей в ресурсе. Оригинал числа не сравнивает: области строит компонент самого объекта. Поэтому мод, который меняет число областей у обычного объекта, даёт другой результат: оригинал возьмёт новые области и их флаги, а OpenHood ответит по сохранённым формам или откажет. Без модов в Aurora Skies таких объектов нет.

### Изменение следов

Если хотя бы одно слово изменилось и сцена маршрутизации активна, движок заново регистрирует формы владельца в маршрутизации. Enable после изменения дополнительно отправляет событие мира 46 с GUID, хешем имени и новым значением. Диспетчер вызывает его синхронно, и управляемый `Sims3.SimIFace.World.OnFootprintChanged(ulong, uint, bool)` передаёт его подписчикам: `LotManager` вызывает `OnFootprintChanged` у игрового объекта, а `PathAdaptor` по этому вызову перепланирует маршруты. Reset событие не отправляет.

### Обработка следов в OpenHood

- Сохранённые флаги и ключи ресурсов читаются из компонента `C807312A` версии 3 в OBJN. Ресурсы FTPT читаются при первом обращении к объекту: сначала из смонтированного сохранения, затем из пакетов игрока.
- Ошибку чтения FTPT или неизвестное состояние компонента OpenHood записывает как неподдержанный вызов. Для операций с флагами сюда относится и след, который построил движок. Список слотов другой длины отказом не считается: он меняет размер, имеющиеся слова сохраняются, добавленные равны 0. Enable и Reset в этом случае возвращают `true`, IsEnabled — `false`. Если границы нельзя вычислить из-за неизвестного состояния или неразрешённой привязки к родителю, GetFootprintExtents регистрирует отказ и оставляет выходы без изменений.
- Мост `FootprintBridge` в oh-compat заменяет вызов импорта в `ScriptCore.World.ObjectEnableFootprint`. Он вызывает экспорт `oh_world_enable_footprint` (0 — компонента нет, 1 — без изменений, 2 — изменено) и при ответе 2 вызывает `World.OnFootprintChanged`. Если вызов прошёл в обход моста, изменение записывается как неподдержанное событие `World.OnFootprintChanged`.
- Сохранённые формы типа 4 построены по флагам из сохранения. Первая группа контуров такой формы — это области размещения первого ресурса, у которых установлены биты `0x2` и `0x4`, снят бит `0x8` и смещение этажа равно смещению формы, переведённые из координат объекта в мировые (поворот вокруг вертикальной оси и сдвиг) и затем в координаты участка. На P01 это совпадает для всех 6 050 владельцев с одной формой с точностью до 0,02 м; расхождения порядка 0,005 м объясняются квантованием сохранённых вершин.
- После изменения флагов OpenHood перестраивает эту группу. Условия: у владельца ровно одна форма типа 4, его поза задана без родителя и без наклона, а каждый контур кэшированной группы совпадает с одной из областей этого этажа как набор вершин с допуском 0,02 м. Флаги областей при этом не сравниваются: у нескольких объектов сохранения, например у стульев за столом, в сохранённой форме нет одной из включённых областей или есть выключенная. Области с битами `0x4` и `0x8` образуют вторую группу; её OpenHood не перестраивает, и после её изменения ответ остаётся неразрешённым. Тогда `RouteManager_RoutingBlockerCheck2d` проверяет отрезок по многоугольникам из текущих флагов с рамкой, расширенной на тот же допуск; пустой набор не загораживает. Если условие не выполнено (общие формы нескольких объектов, наклон, расхождение с кэшем), ответ для владельца остаётся неразрешённым; при каждом следующем перемещении и изменении флагов OpenHood пробует перестроить контур снова.
- При перемещении объекта (`Objects_SetPosition`, `Objects_SetForward`, `Objects_SetRotation`, смена матрицы, перенос вместе с корнем) исходный движок регистрирует след заново в новой позе. Точка следа (x, 0, z) в локальных координатах объекта попадает в мировую точку с X и Z её образа при полном преобразовании объекта; высота отбрасывается, наклон не обрабатывается отдельно (локальный анализ TS3W.exe 1.67.2). Поэтому перенос — это новая проекция исходного контура, а не перенос последнего: OpenHood берёт базовый контур (кэшированную сохранённую группу в сохранённой позе или контур, последний раз перестроенный по флагам, в позе перестроения), возвращает его точки в локальные координаты через обратную матрицу из XZ-частей осей X и Z базовой позы и переводит новой позой. Поза «на боку» сворачивает контур в полосу, но следующий перенос снова начинается от базового контура. Условия: одна форма типа 4, хорошо обусловленная проекция базовой позы (|ad − bc| не меньше 0,001·max(|(a,b)|², |(c,d)|²); для осей единичной длины это вертикальная составляющая оси «вверх», то есть наклон не больше ≈89,94°), у участка под объектом есть данные маршрутизации, а на этаже Location — все уровни, нужные форме. Участок и этаж берутся из сохранённого размещения объекта, а если его нет (размещение сбрасывают отсоединение от слота у объекта вне участков и присоединение к родителю без размещения), то из участка под мировой точкой объекта по тому же правилу, что и при движении по маршруту. У присоединённого объекта это размещение его верхнего родителя: в исходном движке Location ребёнка копирует участок, этаж и комнату родителя при каждом его перемещении. Собственный Location ребёнка в OpenHood при этом может остаться без этажа (`i32::MAX`), если объект до присоединения стоял вне участков, поэтому для следа он не используется. След без этажа исходный движок регистрирует на этаже 0 (локальный анализ TS3W.exe 1.67.2). Так площадка концертного зала возвращает на место столы со стульями: снимает их со слотов, уносит за пределы мира и присоединяет обратно. Владелец со скрытым следом при повторном включении появляется на новом месте. Обычный след исходный движок не регистрирует, если объект стоит вне участков (Location с участком 0) или если на любом уровне выше него есть Sim или объект со Steering, например машина (локальный анализ TS3W.exe 1.67.2). OpenHood проверяет оба условия при показе следа, при перемещении и при смене родителя: такой объект маршрутам не мешает, а контур возвращается, как только объект снова оказывается на участке и не на носителе. Мировой след (`World_ObjectSetHiddenFlagsWithWorldFootprint`) регистрируется и вне участков. Исходный движок снимает его при первом же перемещении вне участков, OpenHood пока переносит его вместе с объектом. Внешний след (вне участков) с загруженным состоянием регистрируется заново по областям в новой позе. Если участок или этаж Location не тот, на котором форма зарегистрирована (Sim пришёл в гости или поднялся по лестнице, при этом его менеджер объектов остаётся домашним), она снимается со старого места и регистрируется на новом; за пределы участка выступает только форма наземного этажа. Исходный движок строит форму из объекта и его следа, участок на неё не влияет, поэтому OpenHood копирует сохранённую форму вместе со ссылками на неё и меняет только участок, этаж и контур. Так переносится форма, у которой занята только первая группа контуров. В остальных случаях перенос отказывает.
- Сохранённые формы построены в позе до первого перемещения. OpenHood запоминает эту позу и сверяет с кэшем контуры сохранённых флагов именно в ней, а контуры текущих флагов строит в текущей позе. Возврат к сохранённым флагам в сохранённой позе ставит сохранённую форму на место, и следующее перемещение отсчитывается от этой позы. В другой позе возврат к сохранённым флагам перестраивает форму там, где объект стоит.
- Базовой считается поза перед первым перемещением любого вида, в том числе движением по маршруту и вместе с анимированным слотом: сами они формы не переносят, но следующий перенос отсчитывается от места, где форма построена. Перенос дочерних объектов при правке матрицы родителя (`Objects_SetTransform` и поворот у объекта с детьми) их формы не перемещает; если такой ребёнок позже сдвинется сам, его сохранённая поза будет запомнена неверно. Пока объект с формой скрыт, форма не переносится; при повторном показе её базовый контур один раз проецируется в позу, где объект стоит. То же при возврате объекта, который инструмент удалил с возможностью отмены.
- Если перенос отказал, форма снимается со старого места, а место объекта считается неизвестным только в круге вокруг его новой позы. Радиус круга — расстояние от объекта до самой дальней точки его базового контура (если контур неизвестен, то любой области следа при любых флагах) плюс наибольшее расширение, с которым форма регистрируется. Отказывают только запросы, задевающие круг, на любом этаже; сам объект и исключённые из запроса объекты не считаются, в том числе при проверке занятости цели маршрута. Круг переезжает вместе с объектом, в том числе при движении по маршруту. Отказ снимается, когда перенос удался, след скрыт, объект взят на носитель, вышел за участки или уничтожен. Если состояние следа не загружено и контур неизвестен, радиуса нет: отказывают проверки мира и все клетки на всех участках, пока форма не станет читаемой. `World_BuildRoutingData` тоже может отказать для участка, на котором лежит такой круг.
- Известный пробел: форму с занятой второй группой контуров на другой участок или этаж OpenHood не переносит, как и любую форму на участок без данных маршрутизации; рядом с таким объектом маршруты получают отказ, а не обход. Объект без сохранённой формы, снятый с носителя на участке, препятствием не становится; трасса пишет для него `cause=no_shape`.
- Перемещение родителя формы присоединённых к нему объектов пока не переносит: их препятствия остаются на прежнем месте.
- С `OPENHOOD_ROUTE_TRACE` отказ переноса пишет строку (один раз, пока перенос не удастся) `ROUTE_NOTE stage=carry carry_refused=<объект> cause=<причина> before=x,y,z/up:ux,uy,uz after=… lot=… level=…`. Причины: `no_pose`, `no_lot`, `no_level`, `singular`, `no_shape`, `several_shapes`, `several_groups`, `several_levels`, `references`, `other_lot` (у участка нет данных маршрутизации), `other_level` (у участка нет нужного этажа), `no_placement`, `stale`, `uncached`, `non_finite`, `refresh`, а для внешнего следа `exterior_unloaded` и `exterior_register`.
- Присоединение к слоту или кости, отсоединение и смена рига (дети отсоединяются и присоединяются снова) каждый раз заново регистрируют след самого объекта и всего, что к нему присоединено, как в исходном движке (локальный анализ TS3W.exe 1.67.2). Анимация слота след не двигает.
- Движение по маршруту (`set_route_pose`) формы не переносит: зарегистрированная поза отстаёт до следующего переноса. Переносит ли исходный движок след в этом случае, не установлено. Управляемые скрипты машин след при езде и парковке не выключают; лодки включают и выключают отдельный динамический след. С `OPENHOOD_ROUTE_TRACE` такое отставание больше 0,5 м по XZ пишется один раз на владельца: `ROUTE_NOTE stage=footprint_lag owner=<объект> via=route registered=x,y,z pose=x,y,z distance=…`. Для владельца, которого ещё не переносили, `registered` — поза перед первым таким движением. Успешный перенос, снятие форм или уничтожение владельца сбрасывают отметку, и следующее отставание пишется снова. Поведение трасса не меняет.

Синтетические тесты проверяют порядок поиска по спискам, изменение всех областей с одним именем, возврат авторских флагов, изменение размера списка слотов, отказ для областей, построенных движком, чтение компонента OBJN и перенаправление импорта в мост.

## Режим правки из World Builder (`World_IsEditInGameFromWBModeImpl`)

Метод сообщает, запущена ли игра из World Builder в режиме правки мира. OpenHood так не запускается, поэтому ответ всегда ложь.

## Центр клетки в мире (`World_GetWorldPositionImpl`)

Входные X и Z задают целочисленную клетку участка. К обеим координатам прибавляется половина клетки. Уровень читается со знаком, номер комнаты на результат не влияет. При отсутствии участка возвращается нулевой вектор.

Внутри границ участка высота берётся с треугольника сетки полов указанного этажа. За пределами доступных этажей продолжается крайний слой с шагом три метра. За границами участка высоту задаёт рельеф мира с тем же смещением на каждый уровень относительно нулевого. Полученная локальная высота округляется до `f32` до прибавления высоты начала участка. При переводе в мировые X и Z учитываются поворот и начало участка.

## Положение на участке (`World_GetLotLocationImpl`)

Метод находит участок под мировой точкой и возвращает его идентификатор. В `LotLocation` (12 байт: `int32 x`, `int32 z`, `int8` уровень, `int16` комната по смещению 10) записываются клетка участка, уровень и комната.

Вне участка возвращается 0, в `LotLocation` пишутся `x = z = -1` и уровень 0, поле комнаты не меняется. На участке координаты точки переводятся в систему участка и округляются вниз, уровень выбирается так же, как при поиске комнаты точки (`World_GetRoomIdAtPosImpl`), а комната берётся из сетки комнат выбранного определения `eRoomDefinition`. Если OpenHood не может вычислить уровень или сетку, вызов попадает в счётчик нереализованных и возвращает значения как вне участка.

Участок выбирается только по X и Z. TS3W перебирает участки той клетки сетки мира, в которую попала точка, и берёт первый, в чей прямоугольник `[0, ширина] × [0, глубина]` попала точка в системе самого участка (начало и поворот из его описания); границы входят. Высота в выборе участка не участвует. Точка между участками, за краем мира или с нечисловыми X или Z не проходит ни одного сравнения и получает ответ «вне участка». Тот же ответ даётся, пока мир не создан. Участок без признака готовности в сетку не входит; что выставляет этот признак, не установлено, и OpenHood его не учитывает. `World_GetRoomIdAtPosImpl` ищет участок тем же способом, и OpenHood выбирает его для комнаты точки так же.

OpenHood проверяет точку той же системой участка из LDES, из которой затем считает клетку и уровень. Матрица размещения из данных маршрутов округляет иначе, чем описание участка: на границе расхождение доходит до 0,00002. Поэтому она только отбирает кандидатов, с запасом в половину клетки. Отбор верен, пока прямоугольник каждого участка в данных маршрутов — целое число клеток с полями в половину клетки; при любом другом прямоугольнике вызов считается нереализованным. Порядок участков в клетке сетки для OpenHood не установлен, и точку, которую держат два прямоугольника, OpenHood не решает: вызов считается нереализованным.

Высота сравнивается только при выборе уровня. Нечисловая высота (NaN или бесконечность любого знака) после перевода в систему участка становится NaN, не проходит сравнение ни с одним полом и оставляет нижний уровень участка. OpenHood отвечает так же: участок и клетка берутся по X и Z, уровень нижний, комната читается на нём. Для `World_GetLotLocationAtFloorImpl` выбор участка тот же, а нечисловая высота не разбиралась и остаётся отказом.

С переменной `OPENHOOD_QUERY_TRACE` каждый отказ печатает в stderr строку `LOT_FAIL`: точку входа, отказавшую проверку, положение и определение комнаты. Проверки выбора участка: `save_scope`, `reader_lock`, `no_reader`, `no_routing`, `lot_bounds` (прямоугольник участка в данных маршрутов без полей в половину клетки), `two_lots` (с идентификаторами обоих участков) и `lot_frame` (описание участка не прочитано). Те же строки с точкой входа `World_GetRoomIdAtPosImpl` печатает поиск комнаты точки. Проверка `lot_query` несёт идентификатор участка и текст ошибки чтения уровня или сетки комнат, `level_byte` означает уровень вне диапазона байта.

## Положение на полу участка (`World_GetLotLocationAtFloorImpl`)

TS3W работает как `World_GetLotLocationImpl` и при выборе уровня вызывает поиск геометрического этажа с включённой проверкой пола. Комната записывается, только если у участка есть менеджер комнат (`Lot+0x298`).

Уровни перебираются сверху вниз. Уровень подходит, если точка выше его пола минус 0,075 (пол — треугольная интерполяция сетки высот этажей). Выше уровня 0 точка должна быть ещё и выше границы воды: высота сетки поверхности воды `05FF6BA4:00FF2067` плюс 0,075. Если сетки нет или точка лежит вне `[0, ширина] × [0, глубина]`, граница равна −10000. Для подводного участка (класс 1, подтип `0x50`) граница тоже −10000, а уровни до 1 принимаются без проверки пола.

Для остальных уровней решатель уровня проверяет пол на клетке. Номер клетки — координаты, усечённые `cvttss2si` до знакового байта.

- Уровень 0: клетка вне сетки участка подходит всегда; иначе нужен ненулевой бит секторов маски пола `B125533A:0093D6A5`. У плавучего дома отдельная ветвь проверки пола. OpenHood её не моделирует и записывает вызов в нереализованные.
- Уровни выше 0: клетка должна быть в сетке, и на ней нужны ненулевой узор хотя бы одного сектора `B125533A:0093DEB7` и ненулевой бит маски.

Если пол есть, поиск уровня проверяет, не лежит ли точка в бассейне
с криволинейной границей. На проверяемом этаже все четыре сектора клетки
должны иметь фундамент одного вида, 3 или 6. Точка должна также попасть
в заполненную часть [четверти эллипса](../formats/lot.md) на этом этаже.
Тогда поиск продолжается ниже. При отсутствии таблицы дуг или пустой
таблице этот шаг не исключает этаж. Если ни один уровень не подошёл,
берётся нижний уровень участка.

Главный вызывающий — `GameObject.GetRoomIdOfSlot`: он берёт комнату точки слота.

## Уровень моря (`World_GetSeaLevelImpl`)

Скрипт получает абсолютную высоту морской поверхности в метрах, без
округления и без привязки к участку. В загруженном мире значение берётся
из того же ресурса воды, что и для маршрутов. Высота пруда или бассейна
на результат не влияет. Если мир загружен без моря, результат равен
−100. До создания мира и после его освобождения возвращается 0.

## Доступность точки для камеры (`World_IsCameraRoutableImpl`)

По локальному анализу версии 1.67.2 вызов принимает мировые X и Z. Без мира
и за его пределами результат отрицательный. Нижние границы входят в мир,
верхние исключены. Внутри проверяется нулевой слой [WBND](../formats/world-routing.md#restriction-map).
Индексы ячейки равны координатам, округлённым вниз, без вычитания начала мира.

При отсутствии ячейки или значении меньше 255 камера допускается. Это
включает значение 128, которое запрещает пеший маршрут. При значении 255
камера допускается только на участке. Проверяется исходная точка, включая
дробную часть, в повёрнутом прямоугольнике участка по LDES. Его границы
включены, внешний отступ маршрутизации не учитывается. Вызов не перемещает
камеру и не строит маршрут.

## Границы мира (`World_GetTerrainExtentsImpl`)

TS3W обнуляет `Rect` и, если менеджер мира есть, копирует в него `World+0xB4`, `+0xB8`, `+0xBC`, `+0xC0`: минимальные X и Z, затем максимальные X и Z.

Минимумы читает загрузчик из потока описания мира `90624C1B:00000000:1` установленного `.world`. Поток начинается с версии `u16`; у версий 2–12 за ней пропускается `u32`. Дальше идут начало мира X и Z (`f32`) и размеры по X и Z (`u32`, поля `+0xCC` и `+0xD0`). Максимумы вычисляются при задании границ рельефа. Размер, умноженный на целый шаг отсчётов рельефа (`+0x38` объекта рельефа), переводится в число с плавающей точкой (как беззнаковое), прибавляется к минимуму в точности x87 и сохраняется как `f32`.

OpenHood берёт шаг из карты высот мира и принимает только шаг 1: при нём размер совпадает с числом ячеек карты высот (у Aurora Skies `2048`, карта `2049 × 2049`). Иначе, а также без потока описания вызов попадает в счётчик нереализованных и возвращает нули. У Aurora Skies (версия 14) ответ `(0, 0, 2048, 2048)`.

## Главный вход участка (`World_GetLotMainEntranceLocationImpl`)

TS3W берёт менеджер маршрутов мира. Если его навигационный мир загружен (`+0x974`), объект `+0x95C` выполняет поиск главного входа.

1. Проверка участка отбрасывает идентификаторы `0` и `0xFFFFFFFFFFFFFFFF`, глобальную группу мира (`World+0xB0`, её `+0x48`) и участки без записи маршрутизации.
2. Запись маршрутизации участка хранит в `+0x14` номер портала главного входа. Загрузчик записи берёт его из LOT_LOCATION по абсолютному смещению 40 (смещение 24 в секции размещения). Значение `-1` означает, что входа нет, и ответ `false`.
3. GUID владельца портала собирается по аргументам `(2, 0x12, номер)` и равен `номер << 16 | 0x1205`. Это один из порталов границы участка: у каждого такого портала свой номер.
4. По полученному GUID выбираются порталы участка, принадлежащие этому владельцу. Если их нет, ответ `false`. Иначе запрос берёт начальную точку первого портала (`+0x14`). Локальные X и Z с Y = 0 переводятся в мир матрицей «из участка в мир» (LOT_LOCATION смещение 123). Отрицательный уровень поднимается до 0. Высота — результат запроса рельефа на этом уровне с участками и без объектов, к ней прибавляется 0.
5. В `Vector3` записывается мировая точка, ответ `true`. При `false` выходной вектор не меняется.

OpenHood читает номер из LOT_LOCATION сохранения и ищет портал в живом списке порталов участка; этот же список меняют `RouteManager_AddPortal` и `RouteManager_RemovePortals`. Высота берётся тем же расчётом, что у `World_GetTerrainHeightImpl`. Для входа выше уровня 0 и для точки, где высоту пола OpenHood не воспроизводит, вызов попадает в счётчик нереализованных и возвращает `false`. В P01 номер входа записан у участков `…05D0` (`0x18`) и `…0670` (`0x25`), у `…0680` он равен `-1`.

## Комната гробницы объекта (`World_GetObjectTombRoomIdImpl`)

Метод нужен объекту с компонентами Location и Transform; иначе возвращается -1. Точка берётся в мировой позиции объекта, опущенной на высоту над полом из компонента Location. Вне участка ответ -1, на участке — номер комнаты определения 0 в этой точке.

## Имя, описание и адрес участка

В LDES три пары текста и идентификатора STBL. Методы `World_GetLotNameKey`,
`World_GetLotDescriptionKey` и `World_GetLotAddressKey` возвращают текст
ключа. Варианты без `Key` для непустого текста используют соответствующий
сохранённый идентификатор. При отсутствии перевода остаётся сам ключ.
Неизвестный участок даёт null, пустой ключ даёт пустую строку.

`World_SetLotName` и `World_SetLotDescription` меняют ключ в загруженном
мире. При этом пересчитывается 64-битный FNV-1 по кодовым единицам UTF-16
в нижнем регистре. Нулевой указатель и пустое значение очищают строку и
обнуляют идентификатор. Все шесть методов чтения передают строку через
LPWStr после перенастройки сигнатуры в слое совместимости.


Язык игры записан установщиком в `HKLM\SOFTWARE\Sims(Steam)\The Sims 3`, значение `Locale` (32-битное представление реестра). OpenHood читает его, переменная `OPENHOOD_LOCALE` его заменяет, без обоих используется `en-US`. Строки берутся из установленных пакетов и пользовательского контента, поскольку названия участков мира из магазина лежат там.

## Деревья в радиусе

`World_GetNumSpeedTreesImpl` считает экземпляры компонента Tree напрямую,
даже когда модель SPT2 недоступна. Объект без Tree считается одним
экземпляром. Для пустого компонента и отсутствующего объекта результат нулевой.

`World_TreesWithinRadialRangeImpl` принимает 64-битный ID владельца группы, мировую точку и радиус `float32`. Результат — число экземпляров в его компоненте Tree, тип `uint32`. Неизвестный объект или объект без этого компонента даёт ноль. Участок, этаж, высота точки и состояние видимости в подсчёте не участвуют.

1. Загрузчик переводит центры в систему первого дерева и находит крайние координаты. К каждой границе он прибавляет соответствующий край [габаритов SPT2](../formats/speedtree.md), умноженный на масштаб первого экземпляра. Радиус физического тела для этого не используется.
2. Текущий Transform владельца переводит восемь углов полученной коробки в мир. По X и Z допустим промежуток от минимума минус радиус до максимума плюс радиус включительно. Знак радиуса сохраняется.
3. Внутри этой области каждое дерево проверяется отдельно. Квадрат расстояния от центра дерева до точки на плоскости XZ должен быть строго меньше квадрата радиуса. Равенство исключается. Пока группа стоит на исходном месте, берутся мировые координаты из записи экземпляра. Так повторный поворот не меняет результат на границе.

Семантика проверена локально на сборке 1.67.2. Если у известного дерева не получилось восстановить размещения, габариты или преобразование, OpenHood регистрирует необработанный вызов.

## Красивый вид участка

`World_GetLotBeautifulVistaBuf` принимает 64-битный ID участка. Если менеджер участков или сам участок отсутствует, результат равен нулю. Для найденного участка возвращается сохранённое значение `float32` без округления или изменения масштаба. Его читает загрузчик [LDES](../formats/lot.md#ldes-0xd063545b) сразу после класса и, начиная с версии 35, подтипа. Поле есть во всех поддерживаемых версиях. При ошибке чтения дескриптора известного участка OpenHood регистрирует необработанный запрос.

Порядок полей и результат запроса сверены с локальной установкой 1.67.2. В проверенном сохранении Aurora Skies из 84 участков у шести значение положительное. Тест `mounted_world_returns_the_original_vista_of_each_lot` проверяет все дескрипторы из `OPENHOOD_TEST_SAVE_WORLD`.

## Стоимость земли

`World_GetLotAdditionalPropertyValue` возвращает непосредственно поправку
из LDES. Она хранится в f32 и не входит в стоимость пустого участка.

`World_GetEmptyLotWorth` перемножает размеры участка как 32-битные целые,
приводит результат к f32 и умножает на ставку из раздела `LotWorth` в
`LotSettings.ini`. Полученная стоимость округляется к ближайшему целому.
Для двух равноудалённых вариантов выбирается чётное число. Если участок
не найден, оба запроса дают ноль.

## Класс и флаги участка

`World_GetResidentialLotSubType`, `World_GetCommercialLotSubType`, `World_GetLotBuildBuyEnabledFlag` и `World_IsHouseboatLotImpl` получают ID участка. TS3W находит участок у менеджера участков и читает поля, загруженные из LDES ([формат](../formats/lot.md#ldes-0xd063545b)):

- подтип жилого участка возвращается только для участка класса 0, подтип общественного — только для класса 1, иначе 0;
- флаг строительства и покупки — как записан в LDES;
- флаг плавучего дома — как записан в LDES или выведен для старых версий.

Для неизвестного участка подтипы и флаг плавучего дома равны 0, а флаг строительства — истине. OpenHood читает LDES участка из сохранения. Если сохранение не открыто или LDES не читается, вызов попадает в счётчик нереализованных.

`World_GetLotType` читает текущий класс. `World_SetLotType` обнуляет
подтип только при смене класса. Вызовы установки жилого и общественного
подтипа применимы только к своему классу. Для других значений класса
оба запроса подтипа дают ноль. Флаг плавучего дома сохраняется отдельно.

`World_SetLotBuildBuyEnabledFlag` меняет разрешение в загруженном мире.
При изменении флага устаревают данные строительства и четыре группы
оценки имущества. `World_MarkLotWorthDirty` помечает только эти четыре
группы. Полный расчёт стоимости строений и содержимого ещё не подключён.
Изменения до выгрузки перекрывают поля LDES в памяти.

## Углы и преобразование участка (`World_LotGetCornersImpl`, `World_LotGetWorldToLotTransformImpl`)

`LotGetCornersImpl` возвращает `LotCorners` — четыре `Vector3`. X и Z — мировые углы, которые участок вычисляет при размещении (поля `+0x134…+0x150`) из локальных точек (0, 0), (0, глубина), (ширина, глубина), (ширина, 0). Ширина и глубина берутся из размеров LDES. Перевод в мир округляет синус и косинус поворота до `f32` и даёт `X = X0 + (c·x + s·z)`, `Z = Z0 + (c·z − s·x)`. Y каждого угла — высота рельефа в этой точке (с участками и без объектов, см. раздел «Высота рельефа в точке»). Для неизвестного участка все поля равны 0.

`LotGetWorldToLotTransformImpl` возвращает `Matrix44`, обратную повороту участка вокруг Y на его угол и переносу в его начало. Матрица в построчной записи: строки осей `(c, 0, s, 0)`, `(0, 1, 0, 0)`, `(−s, 0, c, 0)`, строка переноса `(−(c·X0 − s·Z0), −Y0, −(s·X0 + c·Z0), 1)`. TS3W строит её через кватернион половинного угла и его обращение с `rcpps`. Последний бит результата `rcpps` зависит от процессора, поэтому OpenHood вычисляет ту же матрицу напрямую из синуса и косинуса угла. Для неизвестного участка возвращается единичная матрица.

Если LDES известного участка не читается, оба метода попадают в счётчик нереализованных.

## Имя файла мира (`World_GetWorldFileName`)

По локальному анализу версии 1.67.2 запрос без аргументов возвращает имя
базового файла мира вместе с расширением и без каталога. Регистр сохраняется.
Если мир не выбран, возвращается `null`. Для прямой загрузки источником служит
путь найденного файла. При загрузке сохранения имя мира задаёт
[запись активного пакета](../formats/save-world-file.md). Имя самого пакета
сохранения и локализованное название мира используются в других запросах.

При передаче результата в Mono применяется та же замена маршалера на
`LPWStr`, что у поиска файлов миров. Каждому вызову принадлежит отдельная
копия строки UTF-16. Когда смонтированный мир не содержит нужной записи
или она повреждена, OpenHood отмечает неподдержанный запрос.

## Имя файла участка (`World_GetLotSaveFileName`)

TS3W возвращает указатель на часть пути `SaveFilePath` участка (`ObjectGroup+0x60`, распределитель `Objects/SaveFilePath`) после последней обратной косой черты. Если черты нет, возвращается весь путь. Для неизвестного участка возвращается `null`, и управляемая обёртка отдаёт пустую строку. Строка принадлежит нативной стороне и не освобождается.

Путь записывается при чтении описания участка. Загрузчик ищет пакеты менеджера ресурсов с ключом участка и берёт первый, а путь — имя файла этого пакета (`vt+0x28`). Для участка сохранения это `.nhd` активного мира, например `Aurora Skies_0x0de07c8b.nhd`. OpenHood отдаёт имя файла смонтированного `.nhd` для каждого известного участка. В P01 LDES 84 участков есть и в `.nhd`, и в `Aurora Skies.world`. Порядок пакетов в списке `vt+0x48` менеджера ресурсов не проверен: если первым окажется `.world`, TS3W вернёт его имя. Значение попадает только в `Lot.mFileName`, которое читают отладочная подсказка `Lot.ToTooltipString` и команда `OnBuildBuyEnabledForLot`.

## Участок в море (`World_GetLotIsPartiallyInSea`)

Для неизвестного участка ответ равен `true`. С версии 58 описания участка
LDES флаг берётся из байта со смещением 9 после общих полей оценки участка.
В более ранних версиях плавучий дом и подводный участок дают `false`.
У остальных достаточно одной вершины периметра нулевого этажа строго ниже
уровня моря. Высоты сетки отсчитываются от начала участка. Внутренние ямы
и вершины ровно на уровне моря не влияют на ответ.

## Поиск места вне участка (`World_FindPlaceOutsideLot`)

Метод обходит рёбра от локального начала участка вдоль его глубины,
затем вдоль ширины и обратно. В метре наружу от середины каждого ребра
проверяется принадлежность точки любому участку. Первая точка вне всех
участков задаёт начало поиска. Если все четыре пробы попали на участки,
берётся последняя.

Поиск идёт по прямой вдоль выбранного ребра, без ограничения его длиной.
Индекс последней находки увеличивается на единицу по модулю 2³².
Индексы 0 и 1 дают начало поиска, далее идут смещения на +1, −1, +2, −2
метра и так далее. Поиск заканчивается перед меньшей из двух дальних
границ мира по X и Z, округлённой к нулю.

Каждая проба получает высоту рельефа с учётом пола участка на уровне 0.
Море отдельно не проверяется. Свободной считается точка, для которой
сферический запрос радиусом 1 с маской `0x10070` не нашёл видимых для
запроса тел. Тип управляемого объекта не проверяется. При успехе
записываются мировая позиция и её индекс. При исчерпании поиска или
неизвестном участке метод возвращает `false`, сохраняя оба входных значения.
Если для ответа не хватает данных известного участка или тела, OpenHood
регистрирует неподдержанный вызов.

## Обновлённый участок (`World_LotWasRefreshedImpl`)

Метод получает ID участка и возвращает флаг участка «объекты обновлены при загрузке». Для неизвестного участка возвращается `false`. `Sim.OnLoad` по этому флагу отправляет Сима на сброс (`SetObjectToReset`).

Флаг ставится при чтении объектов участка, то есть OBJN `4D1A5589` с instance, равным ID участка (загрузчик объектов Steam 1.67). Участок без такого ресурса флаг не получает. Флаг ставится в любом из случаев:

1. Версия контейнера объектов участка меньше 16.
2. В таблицах зависимостей контейнера (сначала OBJK `02DC343F`, затем VPXY `736884F1`) есть строка, чей instance не найден в установленных картах подписей `94C5D14A` нужного типа, найден с подписью 0 или найден с подписью, которая плюс один не равна сохранённой. Проверяются все строки, включая повторы.
3. Хотя бы один объект участка загружен через запасной каталог (та же ветвь увеличивает счётчик подстановок OBJN).
4. Игра запущена с ключом `forceRefresh`.

Обновление объекта через основной каталог флаг не ставит.

### Проверка обновления участка в OpenHood

При разборе сохранения хост хранит строки таблиц зависимостей каждой группы и для каждого объекта запоминает, через какой каталог он загружается. Подписи сверяются с картами из установленных пакетов и пользовательского контента. Контейнеры версии ниже 20 OpenHood не читает, ключ `forceRefresh` не передаётся. Если результат зависит от карт с разными подписями для одного instance или каталог объекта не определён, а других причин для флага нет, вызов записывается как нереализованный и возвращает `false`.

## Пруды (`World_GetNumPonds`, `World_GetAllPondIds`, `World_GetPondAtPoint`, `World_GetPondInfo`, `World_GetPondLevelImpl`, `World_FindPondRepresentativePositions`)

Первый аргумент `ulong` — полный id объекта участка; 0 означает пруды мира. Форматы — в `docs/formats/world-pond.md`.

- **Мир (0):** `GetNumPonds` — число прудов N, `GetAllPondIds` — 1…N. `GetPondAtPoint` — номер первого пруда с водой в точке плюс один (вода под мостом не считается), иначе 0. `GetPondInfo(id)` для id 1…N пишет четыре угла рамки на высоте воды — (max X − 1, max Z − 1), (max X − 1, min Z), (min X, min Z), (min X, max Z − 1) — уровень воды и id; позицию-представитель, лучший прямоугольник и id объекта не трогает. `GetPondLevelImpl(x, z, out level)` — уровень того же пруда или −100 и `false`; видит только пруды мира. `FindPondRepresentativePositions` для мира отвечает `false`.
- **Участок:** `GetNumPonds` — число записей участка (0 для неизвестного участка), `GetAllPondIds` — их id в порядке файла (для участка без прудов `true` и пустой массив, для неизвестного — `false`). `GetPondAtPoint` переводит точку в координаты участка (нужно 0 ≤ x ≤ ширина и так же по Z), берёт ближайшую вершину `floor(x + 0,5)`, `floor(z + 0,5)` и возвращает положительное значение сетки прудов, иначе 0. `GetPondInfo` ищет первую запись, чей id совпадает как знаковое 16-битное число, и заполняет все поля: позицию из записи, углы рамки A и прямоугольника B (дальние края − 0,9, ближние − 0,1, в том же порядке, повёрнутые и сдвинутые как участок, на высоте воды), уровень, id (не меньше 0) и id объекта. `FindPondRepresentativePositions` — x, y, z позиции каждой записи; без прудов `false`.

Раскладка `PondInfo` (0x80 байт): позиция `+0x00`, углы рамки `+0x0C…+0x30`, углы лучшего прямоугольника `+0x3C…+0x60`, высота воды `+0x6C`, id `+0x70`, id объекта `+0x78`. При `false` структура и массивы не меняются.

Для двух запросов массивов OpenHood передаёт в Rust временный выходной
указатель. Идентификатор участка 0 обозначает пруды мира с номерами от
единицы, на участке отрицательный номер записи заменяется нулём.
Для известного участка без прудов запрос номеров возвращает пустой массив,
запрос позиций оставляет ссылку без изменения. Мост копирует выделенный
блок и освобождает его. Прежние экспорты `oh_world_pond_ids` и
`oh_world_pond_positions` используют те же функции чтения.

## Уровень отображения участка (`World_LotSetDisplayLevelImpl`, `World_LotChangeDisplayLevelImpl`, `World_LotRoofUpImpl`, `World_LotGetDisplayLevelInfoImpl`, `World_SetActiveLotImpl`)

У каждого участка своё состояние: показанный уровень, уровень при
загрузке, нижний и верхний уровень.

- **Загрузка.** Показанный уровень берётся из описания участка (LDES):
  это третье слово после диапазона уровней, перед ним два float. Значение
  кладётся как есть, без зажима, и становится уровнем при загрузке.
  Диапазон — диапазон уровней из того же описания. При сохранении игра
  пишет туда текущий уровень.
- **Set** зажимает уровень в диапазон. Сверху можно подняться на один
  уровень выше верхнего («показать всё»), но только если на верхнем
  уровне начинается хотя бы одна крыша участка: деталь ресурса крыш,
  первый этаж которой равен верхнему уровню. Если уровень не изменился,
  Set ничего не делает.
- **Change** — шаг ровно на один уровень вверх или вниз с тем же зажимом.
  Пустые этажи пропускает скрипт, вызывая Change несколько раз.
- **RoofUp** повторяет Set для уровня на один выше верхнего: при крыше на верхнем уровне показывается всё, иначе верхний уровень. Неизвестный участок не меняется.
- **LotDisplayLevelInfo** — шесть int: текущий, нижний, верхний, число
  уровней (верх − низ + 1), уровень при загрузке и наибольший доступный
  (верх + 1 при крыше на верхнем уровне, иначе верх).
- **SetActiveLot** запоминает активный участок.

Потребители. Физика включает этажи участка от нижнего до показанного:
луч фокуса звука видит у каждого участка только их. Проба `outside`
звука смотрит на активный участок: если он показывает уровень ниже 0,
вход равен 0. Ещё уровень влияет на рендер стен и выреза. Живое окно OpenHood открывает показанный уровень
активного участка в режиме стен из инструмента мира
([UserToolUtils](UserToolUtils.md#режим-стен-из-hud)).

После применения уровня движок сразу, внутри того же вызова, рассылает
событие мира 68 (`OnLotLevelInfoChange`) с номером участка. Set и RoofUp
делают это только при настоящей смене уровня. Change рассылает событие
всегда, даже если зажим оставил прежний уровень. Для неизвестного участка
события нет. По событию участок обновляет сведения об уровнях и корпуса
зданий, а HUD — доступность кнопок этажей. В OpenHood событие уходит после
снятия блокировок, потому что обработчики снова читают уровни.

Открыто: правка крыши тоже может сменить показанный уровень, например
когда исчезает последняя крыша на верхнем этаже. OpenHood зажимает уровень
без события 68. Какие правки крыши рассылают его в оригинале, не
установлено.

Кнопки этажей на шайбе HUD вызывают в модели HUD подъём или спуск
уровня. Модель сначала отпускает камеру от сима, затем берёт у
активного участка следующий уровень с этажом и вызывает смену уровня
столько раз, сколько этажей нужно пройти; каждый шаг — один вызов
`World_LotChangeDisplayLevelImpl`. Перед шагами и для доступности кнопок
скрипт читает `World_LotGetDisplayLevelInfoImpl`. С Shift кнопка меняет
уровень на один шаг у всех участков. Если подниматься некуда, подъём
показывает уровень на один выше верхнего — здание с крышей.

### Хранение уровня отображения в OpenHood

Состояние лежит в `display_levels` и заполняется лениво из сохранения при
первом обращении к участку. При монтировании мира оно сбрасывается.
Неизвестный участок отдаёт нули.

## Сим на крыше (`World_IsOnRoofImpl`)

`World_IsOnRoofImpl(id: u64) -> bool` находит объект и его
компонент Location и возвращает бит `0x20` флагов `+0x2C`.
Без объекта или Location ответ false. Загрузчик Location копирует
сохранённые флаги и только добавляет `0x2` и `0x10`. Бит `0x20`
меняет только метод установки признака крыши. Нативная маршрутизация
вызывает его по двум путям, в одном случае через промежуточный обработчик.
Эти вызовы в OpenHood пока не воспроизведены, поэтому мост читает бит
из сохранённых флагов Location в состоянии мира.

## Прямая видимость (`World_CanSeeObjectImpl`)

`World_CanSeeObjectImpl(eye: Vector3, target: u64, passThrough: bool) -> bool`
запускает проверку видимости с пустым списком пропускаемых GUID.
Управляемый код зовёт его через `Sim.CanSeeObject` и `Sim.CouldSeeObject`
и всегда передаёт `passThrough = true` (параметр называется
`bIgnoreWindows`). Глаза — позиция слота очков сима, у питомца слота рта.
`CanSeeObject` сначала проверяет конус зрения. Если цель не видна, а у неё
есть родитель, проверка повторяется для родителя. В пробе Aurora Skies после
загрузки его вызывает `ReactionBroadcaster.GetInRadiusSims`: каждый сим из
запроса радиуса (глаза ≈1,69 м над позицией) смотрит на транслирующий
объект, в том числе транслирующий сим на самого себя.

Порядок проверки в TS3W 1.67.2:

1. Цель ищется по GUID. Нужны её физическое тело с формой и компонент
   положения с участком. Иначе ответ — false.
2. Если видимый этаж участка (`+0x39C`) ниже этажа цели, обработчик видимости
   временно поднимает его, а после проверки возвращает.
3. Луч идёт от глаз к центру формы цели с видом `0x10`.
   Построитель запроса превращает вид в маску `0x8FFFF`, к которой добавляется
   `0x10000`. Запись учитывается, если в её флагах и флагах её групп есть
   `0x10000`, `0x80000` (VisibleForLOS) и хотя бы один бит вида. Ближайшее
   попадание засчитывается только при доле пути меньше 1.
4. Если попадание — сама цель, ответ true. Если ничего не попало, ответ
   false. Попавшая запись из списка пропуска, а при `passThrough` ещё и
   двери (бит `0x4`), окна (бит `0x10`) и записи типа `0x65BAD16` с битом
   `0x2` сдвигают начало луча за точку попадания, и поиск повторяется.
   Любое другое попадание делает ответ false и возвращает GUID преградившей
   записи.

### Отрезок и цикл видимости

Трассировщик строит отрезок от глаз до центра цели. Если все три разности
по модулю не больше `FLT_EPSILON`, попадания нет. Направление
нормируется через `rsqrtps` с двумя шагами Ньютона; OpenHood берёт
точную обратную величину корня, результаты расходятся в последних
битах. Попадание принимается, только если `t / длина < 1`. Точка
попадания равна `глаза + направление · t`.

Проверка видимости повторяется по следующим правилам.

- нет попадания — false (цель должна попасть в луч сама, поэтому луч
  из глаз сима к центру его же капсулы, идущий изнутри, даёт false);
- попадание в цель — true;
- для записи из списка пропуска (`World_CanSeeObjectImpl` передаёт пустой
  список) и открытого пола (бит `0x2`, тип формы `0x065BAD16`, проверка
  плитки) ответ равен true, если от точки попадания до центра цели меньше
  `0,05`. Иначе глаза переносятся на `0,04` за точку попадания к цели.
- при `passThrough` попадание в стену (бит `0x4`) пропускает только окно.
  Игра находит стену под точкой попадания и плитку этой стены со стороны
  попадания, затем перебирает объекты плитки. Первый объект, чей
  каталожный продукт (OBJD или OBJK объекта) имеет в категориях
  строительства бит окна `0x4` (`kBuildCategoryWindow`), решает дело:
  если его коробка накрывает точку стены, глаза переносятся за стену,
  иначе ответ false. Двери взгляд не пропускают. Подробности — в разделе
  «Окна на пути взгляда»;
- при `passThrough` попадание в запись с битом `0x10` (этот бит несёт
  каждая коробка модели без Steering и каждое дерево) проверяет сам
  объект попадания. Если точка лежит на участке, продукт объекта — окно,
  а рядом найдена стена, глаза переносятся за эту стену. Иначе ответ
  false, и объект записывается как преграда;
- любое другое попадание — false.

У TS3W нет предела числа проходов. OpenHood прерывает цикл после 4096
проходов и записывает вызов как неподдержанный. Проверка открытого пола
не восстановлена (см. ниже).

### Окна на пути взгляда

Разобрано по `TS3W.exe` 1.67.2 (Steam). Все координаты здесь — в системе
участка: X и Z в плитках, Y от начала участка.

*Стена под точкой.* Участок под точкой ищется по прямоугольнику его
плиток. Без участка ответ false. Этаж точки — самый высокий этаж, чей пол
в этой точке ниже `y + 0,075`. Для этажей выше нулевого TS3W может ещё
требовать, чтобы точка была выше рельефа участка на `0,075`: только если у
участка есть рельеф и точка лежит на участке. Для одного вида участков эта
проверка пропускается. Если этаж отвергнут, проверяется этаж ниже. Если
подходящего этажа нет, берётся нижний.

*Поиск стены.* На этаже точки TS3W собирает в множество стены на шести
краях плитки точки: четырёх сторонах и двух диагоналях. Край берётся,
если оба его конца соединены ребром одной из двух карт стен участка.
Карты — это пятый и шестой из шести графов стен участка: основной граф
(группа `2E7B1E`) и граф стен настилов и фундаментов (группа `2E7B01`).
Вершины в картах различаются и по этажу. Каждый край записан с концами
в постоянном порядке: нижняя сторона идёт справа налево, левая снизу вверх, верхняя
слева направо, правая сверху вниз. Диагонали идут из левого верхнего угла
в правый нижний и из правого верхнего в левый нижний. Ещё в множество
попадают все рёбра обеих карт, сходящиеся в вершине угла плитки,
ближайшего к точке, на этаже поиска. Этот угол — `floor(x + 0,5)`,
`floor(z + 0,5)`. Такое ребро записано от угла к другому концу. Одна и та
же стена может попасть в множество дважды, с концами в разном порядке.

Из множества выбирается стена с наименьшим квадратом расстояния до точки
по плоскости. Расстояние до отрезка считается в одинарной точности: до
ближнего конца, если проекция точки выходит за отрезок, иначе до прямой.
Сравнение строгое: при равенстве остаётся стена, встреченная раньше, а
порядок обхода задаётся хеш-множеством. Его ключ складывает координаты
обоих концов, поэтому стена с концами в разном порядке лежит в той же
корзине. Если точка лежит справа от стены
при взгляде от первого конца ко второму (X вправо, Z вверх), концы
меняются местами; слева и на самой линии остаются как записаны. Если множество пусто, поиск повторяется этажом ниже в той же
точке, а ниже нижнего этажа ответ false.

*Плитка и окно.* По упорядоченной стене выбирается плитка: для стены
вдоль оси — плитка слева от направления от первого конца ко второму
(X вправо, Z вверх), то есть со стороны точки; для диагонали — плитка,
которую она пересекает. Берётся список объектов этой плитки на этаже
стены. В него попадают только объекты с компонентом Footprint, у которого
включена регистрация. Из списка берётся первый объект с каталожным окном;
остальные не проверяются. Если его коробка накрывает точку, глаза
переносятся за стену (см. «Новые глаза»), иначе, как и без окна в
списке, ответ false.

*Списки плиток.* Объект попадает в списки, когда его добавляют на
участок, и встаёт в конец списка каждой своей плитки. Плитки — это
прямоугольник под коробкой модели: от `floor(min + 0,025)` до
`ceil(max − 0,025)` по X и по Z, не меньше одной плитки по каждой оси.
Без модели берётся плитка под Location. К прямоугольнику добавляются
прямоугольники под контурами областей следа, у которых в текущих флагах
есть хоть один из битов `0x11`, по тому же правилу; контур, у которого
по одной из осей не остаётся ни одной плитки, пропускается. Этажи — от
этажа Location до этажа каждой учтённой области (этаж Location плюс её
смещение). Каталог может ещё поднять верхний этаж: при одном флаге
каталога объект занимает заданное в каталоге число этажей над нижним.
Всё ограничивается размерами и этажами участка. Порядок списка —
порядок добавления объектов на участок.
Коробка окна — границы модели (компонент Model), повёрнутые на угол
Location вокруг вертикали и поставленные в позицию Location на высоту
пола её этажа. Описанный вокруг восьми углов прямоугольный параллелепипед
должен накрыть точку стены по X и Z и точку попадания по Y, границы
включительно. Точка стены — проекция попадания на линию стены от
первого конца; проекция умножается на длину стены, поэтому у диагональной
стены точка уходит дальше настоящей проекции. Проём окна отдельно не
проверяется: решает коробка всей модели.

*Новые глаза.* Направление стены берётся в мире и нормируется, как и
направление от текущих глаз к цели. Шаг равен `0,2 / |взгляд × стена|`:
так новые глаза отходят на 0,2 поперёк стены. От грани стены толщиной
`0,15` они уходят на `0,05` за другую грань. От точки попадания в тело
окна глаза отходят на те же 0,2 и могут остаться внутри стены. Если доля пути до
попадания плюс шаг, делённый на длину отрезка, больше 1, новые глаза
оказались бы за целью, и ответ false. Иначе глаза ставятся в точку
попадания плюс шаг вдоль взгляда, и луч бросается заново. Тот же шаг
применяется к попаданию в тело окна (бит `0x10`), только без поиска по
плитке: окном должен быть сам объект попадания.

*Стена у начала луча.* Стена в индексе — та же коробка, что у моделей:
длина стены вдоль локальной X, высота по Y, половина толщины `0,075`
поперёк, центр — середина стены по плоскости и по высоте, поворот —
угол стены вокруг вертикали. Следующий бросок луча ничего не исключает:
список пропуска пуст, прошедшая стена отдельно не запоминается. Но
коробку, внутри которой лежат новые глаза, индекс не находит (см. «Лучи
по формам»), и луч идёт дальше. Исключение — луч точно поперёк длины
стены: его коробка находится сразу у глаз.

*`passThrough`.* Без него ни стена, ни окно луч не пропускают. Неудача на
стене не записывает преграду, неудача на теле окна записывает его GUID.

Что OpenHood не воспроизводит и чем это заменяет:

- Порядок добавления объектов на участок OpenHood не хранит. Поэтому
  ответ дают все окна, которые плитка может содержать: если все они
  накрывают точку, глаза переносятся за стену; если ни одно не накрывает
  или окон нет, ответ false. Если два окна в списке расходятся, вызов не
  поддержан (`window in wall`, в `about=` — накрывающее окно).
- Окно считается в списке, если плитка и этаж стены попадают в его
  прямоугольник и этажи. Сомнительным оно считается, если граница
  коробки или области лежит ближе `0,001` к краю плитки (OpenHood ставит
  объект по мировой позе, а не по Location) или не является конечным
  числом (модель без геометрии, плитки TS3W для неё не установлены), если след окна не удалось
  прочитать, и если плитка стены лежит рядом с прямоугольником окна, на
  одну плитку от него, или этаж стены вне этажей окна. Последнее нужно
  потому, что третий источник областей следа, который перебирает TS3W,
  не разобран, а каталожный флаг высоты OpenHood не читает. Если
  сомнительное окно может изменить ответ, вызов не поддержан
  (`window tile`, в `about=` — это окно).
- Области следа OpenHood берёт из двух списков компонента: размещения и
  слотов. Что область третьего источника лежит не дальше одной плитки от
  прочитанного прямоугольника — допущение.
- Стену, внутри которой начинается отрезок, OpenHood, как и TS3W, не
  находит. Строго вертикальный отрезок (в мире X и Z начала и конца
  совпадают) не имеет составляющей вдоль стены ни в одной системе: стены
  повёрнуты только вокруг вертикали. Он встречает стену сразу у начала,
  как в TS3W. Систему координат стены OpenHood строит сам, а не через
  кватернион TS3W, поэтому последние биты могут разойтись. Вызов не
  поддержан (`wall at eye`, в `about=` — участок), если начало лежит
  ближе `0,001` к грани стены (внутри или снаружи; в мировых координатах
  до 2000 м шаг одинарной точности около `0,0001`), если отрезок не
  вертикален, а единичная составляющая вдоль стены не больше `0,00001`
  (поворот кватернионом TS3W может оставить там `1–2e-7`, больше
  `FLT_EPSILON`, даже если у OpenHood выходит ноль), и если начало лежит
  над планом стены выше её низа, а верх стены взят от следующего этажа
  вместо невосстановленной крыши.
  Это правило действует для всех лучей сцены.
- Точку попадания OpenHood считает по своей сцене, и она может
  отличаться от точки TS3W на последние знаки: в мировых координатах до
  2000 м шаг одинарной точности около `0,0001`. Поэтому OpenHood ищет
  стену в точке и в восьми точках вокруг неё, смещённых на `0,001` по X и
  Z. В каждой берутся все стены, выигрывающие поиск с запасом `0,0014`
  (диагональ шага сетки), в том числе равные (порядок хеш-множества OpenHood не повторяет). Если
  точка ближе `0,001` к линии стены, берутся оба порядка её концов. Ответ
  дают все эти стены: если они расходятся (окно пропускает луч у одной и
  не пропускает у другой или новые глаза разные), вызов не поддержан
  (`wall search`, в `about=` — участок). Так же OpenHood отказывает, если
  в одной из этих точек множество пусто, а в другой нет.
- Участок без одного из двух графов в сохранении OpenHood не
  поддерживает (`lot walls and roofs`). TS3W строит шестой граф пустым
  для участков версии ниже 11, а версию OpenHood здесь не различает. В
  сохранении P01 у всех 84 участков есть оба графа.
- Что TS3W делает, если при попадании в тело окна стена не нашлась ни на
  одном этаже, не разобрано. OpenHood в этом случае отказывает
  (`window without wall`, в `about=` — окно).
- Когда TS3W проверяет рельеф, OpenHood не различает. Верхний этаж
  принимается, только если точка выше рельефа из карты высот мира плюс
  `0,075` хотя бы на 0,5 м. Иначе вызов не поддержан (`wall level`, в
  `about=` — участок), а не берётся этаж ниже.
- Угол Location окна OpenHood берёт из мировой позы объекта, переведённой
  в систему участка. Поза с наклоном или масштабом не поддержана
  (`window pose`). Окно без границ модели, Location или пола своего этажа
  тоже не поддержано.
- Участки, чьи прямоугольники плиток перекрываются в точке, не
  поддержаны (`lot overlap`); TS3W берёт первый из списка участков.
- Окна берутся только те, чей участок по Location — участок стены. Это
  допущение: в TS3W объект попадает в списки участка, на который его
  добавили.

### Ответ OpenHood

`sight::can_see_object` бросает луч в той же сцене, что и
`World_CanSeeSkyFromPosImpl`, с маской `0x8FFFF | 0x10000`.

- В сцену входят капсулы людей, коробки питомцев (Species Definitions),
  коробки моделей, кубы эффектов и тела деревьев, а также рельеф по карте
  высот, полы, стены и крыши участков. Записи на участке учитываются до
  видимого этажа участка. Этаж участка цели на время проверки поднимается
  до этажа цели, как в TS3W.
- Цель без тела Physics, без компонента Location или на неизвестном
  участке не видна: ответ false.
- Здание участка читается, если отрезок подходит к расширенным границам
  участка ближе 1 м (полы, стены, заборы, лестницы). Крыши проверяются
  ближе 10 м, с учётом свеса. Это общее правило сцены: оно действует и для
  `World_CanSeePointImpl`, `World_CanSeeSkyFromPosImpl` и лучей поиска
  маршрута. Разобранные здания хранятся между ревизиями мира, пока не
  сменился смонтированный пакет сохранения или уровень моря. Продукт стены,
  который найден, но не читается, делает здание неподдержанным. Раньше
  такая стена молча выпадала. Продукт, которого нет ни в сохранении,
  ни в каталоге, по-прежнему стены не даёт.
- Кусок крыши, форму которого OpenHood не восстанавливает, даёт
  неуверенное пересечение в квадрате вокруг него. Если отрезок не ближе 1 м
  к участку (дальше стен, где бывают только свесы), такой кусок
  учитывается, только когда отрезок над этим квадратом поднимается не
  ниже 1 м под основание куска. У восстановленных крыш край свеса лежит на
  0,42 м ниже основания. Запас в 1 м — оценка OpenHood, не правило TS3W.
  Внутри запаса вызов не поддержан. Ложное «видно» или свободный маршрут
  может дать только кусок, свисающий ниже этого запаса. Кусок без высоты
  основания учитывается всегда.
- Попадание в запись с битом `0x10` вне участка или в продукт, который не
  окно (стул, холодильник, дерево, объект без ключа каталога или с ключом,
  которого нет в каталоге), даёт false. Каталожное окно на участке
  переносит глаза за найденную стену, как в TS3W. Если каталог объекта
  попадания не удаётся прочитать, вызов не поддержан, и такой ответ не
  кэшируется.
- Попадание в стену вне участка или без стены рядом даёт false. Иначе
  OpenHood находит окна, которые может содержать список плитки стены
  (см. «Окна на пути взгляда»). Если все они накрывают точку, глаза
  переносятся за стену; если ни одно не накрывает, ответ false.
  Объект участка, который может быть в этом списке, но чей каталог не
  читается, делает вызов неподдержанным. Окно без мировой позы может
  стоять где угодно, поэтому вызов тоже не поддержан. Исключение: объект без позы,
  чей каталог не читается, окном не считается, иначе один такой объект
  останавливал бы каждое попадание в стену во всём мире. Если это на
  самом деле окно без позы, ответ может ошибочно быть «не видно». При
  `OPENHOOD_QUERY_TRACE` такой объект один раз пишет строку
  `SIGHT_UNPLACED_UNREADABLE` с GUID и ошибкой.
- В Aurora Skies (`walk-ad`, такт 7247) сим смотрел на сима
  `8B0900514BB84020` сквозь стену `(17; 3)–(18; 3)` нулевого этажа
  участка `AE66005049690620` в 1 м от двухплиточного окна
  `3BCF00504B670540`. Коробка окна занимает по стене X от 18,13 до 19,87,
  точка стены — X = 17,12, поэтому ответ false, как в TS3W. Луч сквозь
  само это окно сначала попадает в тело окна. Глаза, перенесённые за
  него, оказываются внутри стены (Z 2,987 при стене от 2,925 до 3,075).
  Эту стену индекс не находит, следующий луч попадает в цель, и ответ
  true.
- В `walk-ah` (такт 13312) сим `8B0900514BB83D20` смотрел на самого
  себя сверху, стоя в стене `(4; 15)–(4; 16)` под окном `3BCF00504B898E50`
  на участке `AE66005049690A60`. Глаза оказались внутри стены, и индекс
  её не находит. Луч доходит до центра капсулы сима изнутри неё, ничего
  не встретив, и ответ false.
- Там же в `walk-ag` (такт 15407) луч к симу `8B0900514BB83B00` попал
  в стену у угла `(17; 3)` в точке `(17,00006; 2,93762)`. Стена
  `(17; 3)–(18; 3)` — верхняя сторона плитки `(17; 2)`, стена
  `(17; 3)–(17; 4)` лишь касается ближайшего угла. Первая ближе на
  несколько единиц последнего знака, но точка в пределах `0,001` от обеих.
  Ни у одной окна над точкой нет, и ответ false.
- В прогоне scout-e (такт 59121) луч к тому же симу из глаз
  `(1471,0986; 12,673208; 1515,1512)` попал в торец стены
  `(17; 3)–(17; 4)` в точке `(16,98761; 3)`. Угол `(17; 3)` даёт ещё стену
  `(17; 3)–(18; 3)` на том же расстоянии, а точка лежит на её линии. Ни у
  одной из стен окна над точкой нет, и ответ false. Раньше OpenHood здесь
  отказывал (`wall search`).
- Попадание в пол даёт false. Это допущение OpenHood: сцена строит
  треугольники пола только там, где на участке есть пол, поэтому дыра в
  полу попадания не даёт. Плиточная проверка открытого пола в TS3W не
  разобрана. Каждое попадание в пол при `OPENHOOD_QUERY_TRACE` пишет в
  stderr строку `SIGHT_FLOOR` с точкой, глазами и целью.
- Не поддержан вызов, если ближе 50 м к пройденной части отрезка стоит
  сим без восстановленной формы или модель без прочитанного прокси.
  Сохранённый ключ модели указывает группу 0, а прокси в пакетах лежат в
  группе 1, поэтому без точного совпадения берётся прокси того же
  экземпляра, если все его копии имеют один ключ. Нулевой ключ оставляет
  границы, с которыми создаётся компонент Model: от `(-0,5; 0; -0,5)` до
  `(0,5; 1; 0,5)`. Не поддержаны также неуверенные пересечения крыш и
  цикл длиннее 4096 проходов.
- Запись, которую индекс не принял, луч не задевает. Индекс отклоняет
  вставку, если центр записи лежит вне его куба или квадрат её радиуса
  не меньше квадрата стороны индекса. Такая запись остаётся только в
  списках менеджера и группы, а луч обходит одни узлы индекса. Так
  ведёт себя модель без геометрии: её VPXY хранит пустые габариты, от
  наибольшего числа float до наименьшего. Размер коробки получается
  −∞, квадрат радиуса +∞, и тело в индекс не попадает. Пример —
  разметка `improvedProtesting_jig` из EP9 (OBJD
  `0x319E4F1D:0x88000000:0x0098DB7F`), которую сценарий протеста
  создаёт вне мира и ставит рядом с организатором.
- Перед записью неподдержанного вызова при заданной `OPENHOOD_QUERY_TRACE`
  в stderr выводится строка `SIGHT_FAIL` с точкой входа, причиной,
  связанным GUID или участком и входными данными (глаза, цель,
  `passThrough`). Такие же строки выводят `World_CanSeePointImpl` и
  `World_CanSeeSkyFromPosImpl`.
  Тело, которое OpenHood не может построить, в первый раз, когда из-за
  него вызов не поддержан (`unknown body`), выводит ещё строку
  `SIGHT_UNKNOWN_BODY`: GUID, участок и этаж записи, центр и радиус,
  мировую позицию, каталожный ключ и компоненты объекта. Строка
  выводится один раз на объект, пока не сменится пакет сохранения.

В Aurora Skies четыре вызова после загрузки дают false, true, false,
false. Это ответы разобранного цикла TS3W: луч сима к себе идёт изнутри
своей капсулы, а на остальных лучах преград нет.

### Лучи по формам

Индекс переводит луч в систему координат записи (поворот `+0x20`,
центр `+0x10`) и отбрасывает запись, если прямая луча проходит от центра
не ближе ограничивающего радиуса. Затем вызывается метод формы (слот 4
таблицы). Он возвращает расстояние до точки входа. Индекс принимает
только расстояние больше нуля и меньше текущего лучшего.

- Капсула вытянута по локальной Y: радиус в `+0x60`,
  половина высоты в `+0x64`. Наклонный луч пересекается с бесконечным
  цилиндром, берётся меньший корень. Если точка входа выше или ниже
  половины высоты, решает сфера на этом конце. Вертикальный
  луч внутри радиуса проверяет сферу в сторону движения. Поэтому луч вниз
  из глаз сима попадает в нижнюю сферу его же капсулы, а слегка наклонный
  луч из той же точки свою капсулу не находит.
- Коробка задана половинами сторон в `+0x60`. Её
  ограничивающий радиус — длина этого вектора. Слои
  отсекаются по X, Y и Z. Слой X задаёт обе границы, следующие сужают
  их. Луч, параллельный оси, промахивается, если начало вне слоя. Луч из
  точки внутри коробки её не находит: вход лежит позади начала. Исключение
  — луч, параллельный оси X (компонента направления не больше
  `FLT_EPSILON`): тогда слой X пропускается, ближняя граница остаётся
  начальной `1e-10`, и коробка находится сразу у начала. Начало на грани
  даёт расстояние 0, которое индекс отбрасывает.

При обходе узла индекса запись пропускается, если её
группа (`+0x50`) или любая родительская группа (`+0x10` группы) не
проходит маску по флагам `+0x2C`. Так же пропускается запись, чьи флаги
`+0x34` не проходят маску. Проверка маски: `flags & mask` должно быть
больше `mask & 0xFFFF0000`. Затем запись пропускается, если квадрат
расстояния от её центра до прямой луча не меньше `+0x30`. Начало и
направление поворачиваются в систему записи сопряжённым кватернионом
`+0x20` (порядок `x, y, z, w`, поворот из локальной системы в мировую).
Новое попадание принимается, только если оно строго ближе лучшего и
строго дальше нуля.

OpenHood повторяет перебор в `saved_native_reader::line_of_sight`.
Тест сверяет его с оригинальным перебором на 15 наборах записей с
настоящими таблицами капсулы и коробки, выполненным в эмуляторе.

Источники записей и их вид (младшее слово `+0x34`, старшее остаётся
`0x9` от `0x9FFFF`, то есть все видны лучу):

| Источник | Вид |
| --- | --- |
| Пол участка, `Lot/FloorManager/LotFloorCollisionShape` | `0x2` или `0x3` |
| Стена, `LotRenderer/WallGeometry/BoxShape` (та же коробка, что у моделей) | `0x4` |
| Крыша, `LotRenderer/RoofCollisionShape` | `0x8` |
| Физика объекта | `0x40` и другие |
| Забор, `LotRenderer/FenceGeometry/ShearedBoxShape` | `0x100` |
| Модульная лестница, `Lot/ModularStairsGeometry/ShearedBoxShape` | `0x200` |
| Перегородки участка, рельеф и другие | ещё не разобраны |

### Физические тела объектов

Компонент Physics выбирает форму тела по остальным компонентам объекта.

- у человека с компонентом Sim — капсула радиуса `0,35` и полувысоты
  `0,9`, центр на `0,9` выше позиции, квадрат ограничивающего радиуса
  `(0,35 + 0,9)²`, вид `0x40`; у питомцев — коробка по размерам вида
  (не восстановлено);
- с компонентом Model — коробка по габаритам VPXY: размер — разность
  углов, смещение центра — их полусумма. Если все три размера по модулю
  не больше `FLT_EPSILON`, тела нет. Квадрат ограничивающего радиуса —
  квадрат длины половины размера. Вид `0x20` при компоненте
  Steering, иначе `0x10`. Для модели вида `0x40000000` (байт OBJK `2`)
  тело дополнительно зависит от проверки рельефа и имени
  объекта (`hill`, `terrain`) — не восстановлено;
- с компонентом Effect — куб постоянного размера, с компонентом Tree —
  набор форм `Physics/ShapeDataVector` (не восстановлено).

Обновление положения тела ставит центр в позицию объекта плюс повёрнутое кватернионом
смещение и берёт поворот объекта. Обновление флагов тела выставляет бит `0x80000`
по флагу VisibleForLOS компонента Physics и бит `0x10000` по биту 0
флагов VisualState (без VisualState бит стоит). Биты `0x20000` и
`0x40000` отмечают вложенность в другой объект и в маску
луча не входят. OpenHood строит эти записи в
`saved_native_reader::physics_bodies`.

OpenHood повторяет обе функции в `saved_native_reader::shape_rays`.
Синтетические тесты сверяют их с результатами оригинальных функций на
68 лучах. Оригинальный код для этого выполнялся в эмуляторе x86.

Формы в индекс добавляют около двенадцати подсистем. Среди них физика
объектов (создание капсул и коробок по габаритам модели) и постройки
участка. Вызовы регистрации форм встречаются в шести группах участков кода.
Пока восстановлены не все источники, которые могут пересечь луч,
мост в таких случаях записывает вызов как неподдержанный.

### Пересечение тела с местом для объекта

При проверке места на дороге движок сопоставляет повёрнутую коробку
объекта с физическими телами других участников движения. Видимость
тела для луча значения не имеет. Сначала ограничивающая сфера тела
должна доставать до каждой из трёх пар граней коробки.

Для капсулы проверяется осевой отрезок в системе координат коробки.
Каждая из шести граней сдвигается наружу на радиус капсулы. Грань
отсекает выступающий конец или отбрасывает весь отрезок. Для двух
коробок проверяются проекции на оси их граней и на нормали к парам
непараллельных рёбер. Касание границы в обоих случаях считается
пересечением.

Проверка в `line_of_sight::overlap` совпала с вычислениями исходных
процедур в эмуляторе x86 для 40 378 синтетических примеров, включая
нулевые размеры, касание и малые сдвиги около границы.
