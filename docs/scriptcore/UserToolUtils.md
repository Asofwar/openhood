# ScriptCore.UserToolUtils

`IsCatalogLoadedImpl` сообщает готовность указателя каталога и его записей.
OpenHood публикует индекс ресурсов после синхронного подключения установленных
пакетов и проверяет наличие записей OBJD. Декодирование отдельных продуктов
отложено до обращения. Отсутствие открытых дескрипторов не выгружает индекс.
`World_GetCatalogRefundRateImpl` использует только наличие каталога.
До его создания возвращается единица, затем 0,8.

Для категории Object (4) `GetProductImpl` принимает instance, group и type ключа.
Возвращаемое значение служит дескриптором `BuildBuyProduct` с тегом 0x45 в старшем
байте. При отсутствии продукта метод возвращает ноль. Для OBJD и OBJK сначала
проверяется точный ключ. При отсутствии совпадения и нулевых старших четырёх битах группы
повторный поиск переключает бит `0x08000000` группы. Ключ каталога окна из
первого вызова InitObjects в сохранении Aurora Skies — `319E4F1D:00000000:0000000000000418`.
При первом поиске по OBJK OpenHood индексирует ссылки `model_link` из доступных
OBJD подключённого каталога. Для `InsectSpawner5` ключ
`02DC343F:00000000:0000000000000D10` разрешается в `319E4F1D:00000000:0000000000000D10`.
Когда несколько OBJD ссылаются на один OBJK, побеждает последний OBJD в штатном
порядке сортировки по младшему и старшему словам instance, group и type.

`CheckObjectPlacementImpl` принимает дескриптор объекта и тип поверхности
из `BuildBuyProductType`. Результат зависит от одного бита в выбранной записи
[OBJD](../formats/objd.md). Проверка не расходует дескриптор.

| Тип поверхности | Условие для `true` |
| --- | --- |
| `Wall` (0) | В `wall_placement` установлен бит `0x4000` |
| `Ceiling` (21) | В `object_flags` установлен бит `0x0400` |

Для других типов поверхности, отсутствующего продукта и освобождённого
дескриптора результат равен `false`. Геометрия участка в запросе не участвует.

`ProductGenericImpl` получает дескриптор, номер операции и пять ссылок
на значения в порядке `uint32, instance, group, type, float`. Операция 0
записывает ключ продукта в три средних аргумента, операция 4 освобождает
дескриптор. Если дескриптор недействителен или уже освобождён, выходные
значения сохраняются.

Для продукта Object следующие операции меняют только первый `uint32`.
Дескриптор сохраняет поля вместе с ключом выбранного OBJD. При поиске по
OBJK они берутся из той же записи подключённого каталога, что и ссылка на
модель. Так замена записи в подключённом пакете сохраняет свои флаги.
Операции 7 и 31 копируют все 32 бита. Логические запросы записывают 1 при
установленном бите и 0 в остальных случаях. До версии OBJD `0x1A` вторичные
флаги отсутствуют и считаются нулевыми.

| Операция | Свойство | Поле OBJD | Маска |
| --- | --- | --- | --- |
| 7 | `FireType` | `fire_type` | `0xFFFFFFFF` |
| 31 | `WallPlacementFlags` | `wall_placement` | `0xFFFFFFFF` |
| 32 | `PetCannotSitUnder` | `secondary_flags` | `0x04` |
| 33 | `PetsCannotJumpOn` | `secondary_flags` | `0x08` |
| 35 | `LargeAnimalsCannotUse` | `secondary_flags` | `0x10` |
| 37 | `IsBuildableShell` | `object_flags` | `0x04000000` |
| 38 | `IsGiftable` | `secondary_flags` | `0x80` |

`BuildBuyProduct.FireType` возвращает тип возгорания предмета. В общем блоке
продукта OBJD это слово следует за оценкой окружения и предшествует байтам,
которые разрешают кражу и изъятие предмета. Скрипт получает исходное число,
включая ноль. Цена и три поля ключа при этом сохраняют прежние значения.

`BuildBuyProduct.IsGiftable` проверяет, можно ли подарить предмет.
Операция 34 и другие категории продуктов требуют отдельной обработки.

Для операций 17–21 и `GetObjectProductPresetIdListImpl` порядок общий.
После каждого блока материала OBJD записан идентификатор варианта.
Пользовательские варианты из раздела 1 добавляются в конец. Повторы
сохраняются. Поиск по ID возвращает первый индекс среди встроенных
вариантов, затем при бите 23 продолжает поиск среди пользовательских.
Отсутствующий ID или индекс даёт `uint.MaxValue`. Вид содержимого берётся
из пользовательской записи, у остальных он нулевой. Пустой список
передаётся как null. Для этой сигнатуры требуется обновить oh-compat и
таблицу перенаправления.

`GetPresetStringImpl` оставляет старший байт группы для поиска продукта.
Остальные 24 бита задают ID. Ноль и все единицы выбирают первый встроенный
вариант, даже если существуют пользовательские записи. При отсутствии
совпадения выходит пустая строка. Ранние записи материала хранят число
кодовых единиц UTF-16. Двоичная запись хранит длину в байтах и использует
собственную таблицу ресурсов. Пользовательская строка выдаётся как записана.

`GetPresetIdFromProductAndStringImpl` принимает строку материала или
три шестнадцатеричных поля ключа материала через двоеточие. Точное
сравнение идёт по кодовым единицам после разворачивания материала.
При разрешённом приближении после расхождения поиск синхронизации
охватывает 64 позиции. При равной оценке остаётся более ранняя запись.
Отсутствие результата обозначается всеми единицами в 32 битах.

В `GetObjectProductListFilteredImpl` активные маски двух подкатегорий
покупки объединяются по ИЛИ. Запреты на комнату и её тип применяются
независимо. Сортировка использует младший выбранный бит, приоритет
со знаком, цену без множителей и локализованное имя. Если хотя бы
одного перевода нет, выбор между двумя товарами определяется ключом
ресурса. Список передаёт отдельный дескриптор на каждый товар.

Товары обоев, пола и кромок ссылаются на каталог отделки. Фильтр
проверяет пересечение маски категории товара. Отдельная операция
`GetProductCategoryImpl` применима к обоям и полу. Коды 15 и 16
возвращают вид отделки и её категорию. У отделки пользовательские
варианты читаются из раздела 2, даже если в файле есть раздел предметов.

Для выборки вариантов покрытий в список попадают пары из дескриптора
продукта и ID варианта. К маске применяется его собственная категория,
при нуле для отбора берётся бит 1. Операция 22 возвращает исходную маску.
Нулевая группа упорядочена по цене, прочие по группе и позиции. При равенстве
выбирает ключ продукта. В пользовательских записях версии 3 после ID идут
маска категории и байт вида содержимого. В версии 2 байты вида содержимого
записаны отдельно в конце каждой группы.

Списки строительства запрашивают свой класс товара. Общий список
предметов исключает колонны по биту 4, а их отдельный список требует
этот бит. Обычный забор и полустена разделяются ссылкой на стену.
Отбор набора проверяет ненулевой ID. Крыши фильтруются по признаку
диагонали, фундаменты по виду и подкатегории, кисти по категории окраски.
Для криволинейных границ проверяется вид связанного фундамента. Цены
кистей сохраняют дробную часть после применения множителя строительства.

Операция 5 записывает в последний выходной аргумент (`float&`) цену,
которую берут инструменты покупки. Расчёт начинается с цены каталога
(`+0x58`). Для продуктов строительства (метод `+0x20`) используется множитель
менеджера инструментов `+0x16C`, для остальных — `+0x170`. Для объекта
с флагом `0x4` в `+0xB0` предусмотрен ещё один множитель `+0x174`.
Конструктор менеджера задаёт всем трём множителям значение 1.0.
Затем цена округляется как `floor(p + 0.5)`, кроме продуктов
строительства с интерфейсом `0x4ED4893`.
Без менеджера берётся цена каталога как есть. Операции чтения множителей
возвращают 1, запись без менеджера пропускается. После инициализации можно
независимо менять `BuildModePriceScale`, `BuyModePriceScale` и
`ElectronicsPriceScale`. Смена самого инструмента сохраняет множители.
Замена менеджера сбрасывает все три значения.

Для OBJD достаточно одного из младших 31 бита категорий строительства,
чтобы применялся только первый множитель. В остальных случаях применяется
второй и, при бите 2 категорий функций, третий. Оба произведения считаются
в f32. Округление происходит один раз в конце, включая дробные цены.
При чтении используется тот же продукт, который выбран при поиске по ключу.

Операции 1 и 2 ищут название и описание в таблицах строк по соответствующему
идентификатору. Начальное значение хеша пустой строки выбирает текст самого
продукта. Операция 39 передаёт 64-битный ключ имени. Варианты 13, 14 и 36
передают первую маску покупок, маску комнаты и вторую маску покупок через
тот же выходной аргумент. Для старого формата OBJD вторая маска пуста.

Код 3 возвращает байт статуса, 6 записывает оценку окружения во float,
8 и 9 читают разрешения на кражу и изъятие. Коды 10–12 возвращают маски
помещений, функций и строительства. Код 28 читает идентификатор набора.
В общем блоке версии 12 появляется знаковый приоритет показа. Поле
набора в версии 15 следует за двумя флагами. Код 29 выдаёт число уровней
из последнего слова блока размещения, 30 — флаг видимости в редакторе мира.
Пустую категорию при загрузке обозначает старший бит поля. Если
строительная категория пуста, дополнительно учитываются признаки объекта.
У всех результатов один источник, включая обращение через OBJK.

`InitUserToolManagerImpl` создаёт менеджер инструментов размером `0x1D8`
байт и записывает его в глобальное поле вместо прежнего. При инициализации
менеджер подписывается на пять сообщений
(`045AD6E5`, `050116F1`, `04891B02`, `04E11976`, `082A66CC`). Остальная
инициализация регистрирует отладочные настройки. OpenHood отмечает, что
менеджер создан.

`UserToolGenericImpl(op, …)` без менеджера ничего не делает.

Операции 200–204 выбирают режим мира. Они используют только номер
операции. Если мир отсутствует, вызов завершается сразу. Мир создаётся
в режиме Live (200). Смена инструмента или вида и повторная инициализация
менеджера не меняют этот режим.

| Операция | Режим | Группа редактора |
| --- | --- | --- |
| 200 | Live | нет |
| 201 | Build | да |
| 202 | Buy | да |
| 203 | AddSim | нет |
| 204 | Blueprint | да |

При совпадении с текущим режимом обработчик возвращается до любых
уведомлений. Поэтому после команд 300 и 400 подтверждение Live перед
`GameUtils.Unpause` сохраняет режим мира и состояние паузы.

При фактической смене режима движок сохраняет новое значение. При входе
в группу редактора он сначала передаёт идентификатор активного участка
сообщением `0x04E11976`. При выходе он обновляет активный участок, если
тот найден. При пересечении границы группы менеджер инструментов очищает
историю отмены и повтора, а мир запрашивает обновление рельефа. При
выходе после этих действий отправляется
`0x04E119BB` с идентификатором участка. Любая смена режима завершается
сообщением `0x055118EA` с новым режимом для представления мира. Оно
обновляет отрисовку полов, стен и оград на участках. Обработчик крыш
активного участка получает отдельный признак Live.

OpenHood поддерживает подтверждение текущего режима во всех пяти
случаях. Без подключённой отрисовки работают также переходы между Live
и AddSim. Если при смене режима нужны обработчики редактора или
обновление представления мира, OpenHood сохраняет прежний режим и
регистрирует неподдержанный вызов `UserToolUtils_UserToolGenericImpl`.

Операции 300–302 переключают инструмент мира. Только что созданный мир
хранит инструмент 302. Если инструмент изменился, обработчик записывает
новое значение и рассылает сообщение `0x487C406`. Менеджер звука получает
его с `Audio_InitWorldImpl` до `Audio_ShutdownWorldImpl`. Он запоминает у
себя признак «инструмент равен 300» (по умолчанию 1). Этот признак
читает обработчик обновления объёмного звука. Второй получатель — вид мира.
Он передаёт инструмент отрисовке.

### Режим стен из HUD

Кнопки режима стен на шайбе живого режима (`PuckController` в UI.dll)
не обращаются к нативным функциям напрямую. Выбор кнопки записывает
свойство `WallMode` модели HUD. Модель переводит его в операцию
`UserToolGenericImpl` с нулевым ключом продукта: стены подняты — 300,
опущены — 301, вырез — 302. Обратное чтение `WallMode` нативный код не
спрашивает: скрипт помнит последнюю отправленную операцию сам. После
смены режима модель смотрит на активный участок: если показанный уровень
выше 0 и выше `max − 1` (`max` — верхний уровень из `LotDisplayLevelInfo`),
она опускает его до `max − 1` сменой уровня участка
([World](World.md#уровень-отображения-участка-world_lotsetdisplaylevelimpl-world_lotchangedisplaylevelimpl-world_lotroofupimpl-world_lotgetdisplaylevelinfoimpl-world_setactivelotimpl)).
Те же операции посылают клавиши смены режима и шайба вида на карте.

Живое окно OpenHood читает инструмент мира и уровень активного участка
через `openhood_get_live_view_v1`. Инструмент 300 открывает показанный
этаж с целыми стенами, 302 — с вырезом стен перед точкой фокуса, 301 —
с опущенными стенами. Уровень выше верхнего этажа показывает здание с
крышей; при опущенных стенах крыша скрыта и открыт верхний этаж. Оба
последних сочетания — допущение OpenHood: при уровне «с крышей» окно не
делает выреза (302 рисуется как 300), а при 301 показывает верхний этаж
без крыши. На оригинале это не проверено.
Клавиши PageUp, PageDown и Home остаются запасным способом: этажная клавиша
перекрывает выбор игры до следующей смены инструмента или уровня, Home
возвращает выбор игре. Без сведений игры окно выбирает вид по клавишам,
как раньше.

Операции 400 и 401 задают режим вида и всегда рассылают сообщение
`0x69DB35E`. Вид мира записывает значение в глобальное поле режима
(начальное значение 400) и обновляет отрисовку. Читает это поле только
отрисовка участков. OpenHood хранит инструмент мира, признак менеджера
звука и режим вида. Получателей отрисовки в
headless-мире нет. Остальные операции пока не поддержаны.

Источники — локальные ScriptCore.dll, SimIFace.dll, UI.dll и TS3W.exe 1.67.2.
Проверены поиск объекта и нормализация группы в `GetProductImpl`,
а также обработка операций продукта в `ProductGenericImpl`.
Для поиска по OBJK используется таблица `+0xD4`. При загрузке OBJD
каталог индексирует каждый продукт по собственному
ключу `+0x08` и ссылке на модель `+0x88`. Сортировка ключей сравнивает
поля как беззнаковые 32-битные значения. Для OBJD с битом группы `0x01000000`
регистрация требует наличия метаданных ресурса модели.

| Метод | Сигнатура |
| --- | --- |
| UserToolUtils_InitUserToolManagerImpl | void() |
| UserToolUtils_ShutdownUserToolManagerImpl | void() |
| UserToolUtils_ToolInputGenericImpl | void(uint32, float32, float32, int32, int32) |
| UserToolUtils_GetProductCategoryImpl | uint32(uint32, uint32) |
| UserToolUtils_UserToolGenericImpl | void(uint32, uint64, uint32, uint32, uint32) |
| UserToolUtils_SetCurrentUserToolImpl | bool(int32, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, string, uint32) |
| UserToolUtils_SetUserToolModeImpl | void(uint32) |
| UserToolUtils_ProductGenericImpl | string(uint32, uint32, uint32&amp;, uint64&amp;, uint32&amp;, uint32&amp;, float32&amp;) |
| UserToolUtils_FeaturedItemGenericImpl | string(uint64, uint32, uint32, uint32&amp;, uint64&amp;, uint32&amp;, uint32&amp;, float32&amp;, uint64&amp;) |
| UserToolUtils_OnCloseImpl | void() |
| UserToolUtils_FlushCommandQueues | void() |
| UserToolUtils_GetProductImpl | uint32(uint32, uint64, uint32, uint32) |
| UserToolUtils_GetProductSetImpl | uint32[](uint32, uint32) |
| UserToolUtils_GetPresetIdFromProductAndStringImpl | uint32(uint32, string, bool) |
| UserToolUtils_GetProductListImpl | uint32[](uint32) |
| UserToolUtils_GetTerrainProductListByCategoryImpl | uint32[](uint32) |
| UserToolUtils_GetWallPatternProductListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetWallPatternPresetListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetFloorPatternProductListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetFloorPatternPresetListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetDeckProductListByTypeImpl | uint32[](uint32, int32) |
| UserToolUtils_GetRoofProductListImpl | uint32[](bool) |
| UserToolUtils_GetCollectionListImpl | string() |
| UserToolUtils_GetCollectionPresetListImpl | uint32[](uint64) |
| UserToolUtils_CreateNewCollectionImpl | uint64(string, uint32, uint64, uint32, uint32) |
| UserToolUtils_ModifyCollectionInfoImpl | bool(uint64, string, uint32, uint64, uint32, uint32) |
| UserToolUtils_DeleteCollectionImpl | void(uint64) |
| UserToolUtils_UpdateItemInCollectionImpl | void(bool, uint64, uint64, uint32, uint32, uint32) |
| UserToolUtils_SetCollectionOrderImpl | void(uint64[]) |
| UserToolUtils_SetItemOrderInCollectionImpl | void(uint64, uint8[], uint32[]) |
| UserToolUtils_IsBlueprintOnLotImpl | bool() |
| UserToolUtils_DeleteBlueprintsOnLotImpl | void() |
| UserToolUtils_GetObjectProductListFilteredImpl | uint32[](uint32, uint32, uint64, uint64, uint64, uint64, uint32, uint32) |
| UserToolUtils_GetFeaturedItemsListImpl | uint64[](uint32) |
| UserToolUtils_GetFeaturedMainMenuItemsListImpl | uint64[]() |
| UserToolUtils_GetTNSFeatureItemImpl | uint64[]() |
| UserToolUtils_GetTNSListFeatureItemsImpl | uint64[]() |
| UserToolUtils_GetFeaturedItemsListFilteredImpl | uint64[](uint32, uint32, uint64, uint64, uint64, uint64, uint32, uint32) |
| UserToolUtils_GetFeaturedCASItemsListFilteredImpl | uint64[](uint32, uint32, uint32, uint32, bool) |
| UserToolUtils_TryBuyingStoreFeaturedItemImpl | void(uint64) |
| UserToolUtils_MainMenuFeaturedSetUpdateImpl | void(uint64) |
| UserToolUtils_IncViewCountStoreFeaturedItemImpl | void(uint64) |
| UserToolUtils_SaveViewCountStoreFeaturedItemImpl | void() |
| UserToolUtils_ShouldShowFeaturedItemTNSImpl | bool() |
| UserToolUtils_ShouldShowSingleFeaturedItemTNSFirstImpl | bool() |
| UserToolUtils_GetSimPointBalanceImpl | uint32() |
| UserToolUtils_ForwardUserToolMouseEventImpl | void(uint32, float32, float32, uint32, uint32) |
| UserToolUtils_ForwardUserToolTriggerEventImpl | void(uint32, uint32) |
| UserToolUtils_SetBuildBuyGenericCallbackImpl | void(System.Delegate) |
| UserToolUtils_IsCatalogLoadedImpl | bool() |
| UserToolUtils_SetBuildModePriceScaleImpl | void(float32) |
| UserToolUtils_GetBuildModePriceScaleImpl | float32() |
| UserToolUtils_SetBuyModePriceScaleImpl | void(float32) |
| UserToolUtils_GetBuyModePriceScaleImpl | float32() |
| UserToolUtils_SetElectronicsPriceScaleImpl | void(float32) |
| UserToolUtils_GetElectronicsPriceScaleImpl | float32() |
| UserToolUtils_CheckObjectPlacementImpl | bool(uint32, uint32) |
| UserToolUtils_GetObjectProductPresetIdListImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_GetPresetStringImpl | string(uint32, uint64, uint32) |
| UserToolUtils_GetMoodletIconInfoImpl | bool(uint32, uint64, uint32, uint32&amp;, uint32&amp;) |
| UserToolUtils_GetMoodletEffectTextIdsImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_GetMoodletEffectTextValuesImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_CheckDeleteObjectImpl | string(uint64) |
| UserToolUtils_TerrainSculptToolActiveImpl | bool() |
| UserToolUtils_TerrainPaintToolActiveImpl | bool() |
| UserToolUtils_IsUserToolBusyImpl | bool() |

## Назначение

## Поведение

`OnCloseImpl` снимает текущий инструмент с менеджера. Если менеджер
не создан или у него нет активного инструмента, состояние не меняется.
Закрытие повторно не уведомляет уже снятый инструмент. Менеджер после
закрытия остаётся доступен. `ShutdownUserToolManagerImpl` закрывает
инструмент и убирает сам менеджер.

Нативный инструмент, принятый хостом, может зарегистрировать обработчик
освобождения через `oh_user_tool_open_v1`. Менеджер снимает его перед
вызовом и не удерживает блокировку во время вызова. Номера режимов мира
300–302 не являются дескрипторами активного инструмента. Создание
инструментов строительства через `SetCurrentUserToolImpl` по-прежнему
отслеживается отдельно. Источник — локальный анализ TS3W.exe 1.67.2.

## Статус
