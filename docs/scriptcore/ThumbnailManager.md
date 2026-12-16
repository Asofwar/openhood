# ScriptCore.ThumbnailManager

| Метод | Сигнатура |
| --- | --- |
| ThumbnailManager_SetCallbacks | void(ScriptCore.ThumbnailManager+PrepareThumbnailObjectCallback, ScriptCore.ThumbnailManager+StartPregenerationCallback) |
| ThumbnailManager_NotifyPreparationCompleted | void() |
| ThumbnailManager_GetPregenerationStatus | uint64() |
| ThumbnailManager_KeyExistsInDB | bool(Sims3.SimIFace.ResourceKey, uint64, int32, int32, Sims3.SimIFace.ThumbnailCamera, Sims3.SimIFace.ThumbnailTechnique) |
| ThumbnailManager_AddPose | uint64(Sims3.SimIFace.ResourceKey) |
| ThumbnailManager_AddDisplacement | uint64(float32, float32, float32) |
| ThumbnailManager_AddRotation | uint64(float32) |
| ThumbnailManager_AddNameSpace | uint64(uint32) |
| ThumbnailManager_AddOccultState | uint64(uint32) |
| ThumbnailManager_AddRig | uint64(Sims3.SimIFace.ResourceKey) |
| ThumbnailManager_AddModel | uint64(uint32) |
| ThumbnailManager_AddSimBuilder | uint64(uint32) |
| ThumbnailManager_AddBoneDeltaFromBuilder | uint64(uint32) |
| ThumbnailManager_SetSceneObject | uint64(uint64) |
| ThumbnailManager_InvalidateThumbnail | void(bool, Sims3.SimIFace.ResourceKey, uint64, int32, int32, Sims3.SimIFace.ThumbnailCamera, Sims3.SimIFace.ThumbnailTechnique) |
| ThumbnailManager_InvalidateHouseholdThumbnail | void(uint64, uint64, uint32) |
| ThumbnailManager_InvalidateHouseholdSimThumbnail | void(Sims3.SimIFace.ResourceKey, uint64, uint32, uint32) |
| ThumbnailManager_InvalidateLotThumbnails | void(uint64, uint64, uint32) |
| ThumbnailManager_InvalidateLotThumbnailsForGroup | void(uint64, uint64, uint32, uint32) |
| ThumbnailManager_GenerateLotThumbnails | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateLotThumbnailsForGroup | void(uint64, uint64, uint32, uint32, System.Delegate) |
| ThumbnailManager_UpdateDirtyLotThumbnails | void(System.Delegate) |
| ThumbnailManager_GenerateHouseholdThumbnail | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GeneratePromPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateThumbnailForSimsUsingObject | void(uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateHouseholdSimThumbnail | void(Sims3.SimIFace.ResourceKey, uint64, uint32, uint32, uint8, bool, uint32, System.Delegate) |
| ThumbnailManager_GeneratePhotoBoothPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_GenerateSelfPhotoPicture | void(uint64, uint64, uint32, System.Delegate) |
| ThumbnailManager_StitchPhotoboothPictures | void(Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, uint32, System.Delegate) |
| ThumbnailManager_GenerateTravelSimThumbnail | bool(Sims3.SimIFace.ResourceKey, uint64, uint32, uint8) |
| ThumbnailManager_GenerateSculpture | bool(Sims3.SimIFace.ResourceKey, System.Delegate) |
| ThumbnailManager_GenerateServoBotArenaPicture | bool(uint64, uint32, System.Delegate) |
| ThumbnailManager_CloneObject | uint64(uint64) |
| ThumbnailManager_SetLotView | void(Sims3.SimIFace.Vector3) |
| ThumbnailManager_SetHouseholdCamera | void(uint32) |
| ThumbnailManager_SaveSimFaceThumbnail | bool(Sims3.SimIFace.ResourceKey, uint32, uint32, string, string, string) |
| ThumbnailManager_SetCheatSaveSimFace | void(bool) |
| ThumbnailManager_IsCheatSaveSimFaceEnabled | bool() |
| ThumbnailManager_LookupBBPreviewBound | float32[](uint64) |

## Сброс миниатюр семьи

`ThumbnailManager_InvalidateHouseholdThumbnail(householdId, cacheId, sizeMask)`
ставит в очередь сброс изображений. Без менеджера или при нулевых четырёх
младших битах маски вызов ничего не меняет. Описание семьи имеет ключ
`0x0B3A415E:0:householdId`. Для каждого установленного бита от 0 до 3
передан явный ключ изображения. Его тип равен `0x6B6D837C` плюс номер бита,
группа равна нулю, а экземпляр равен `cacheId`, в том числе при нулевом
значении. Описание семьи и индивидуальные портреты персонажей сохраняются.

При следующей обработке очереди [миниатюр UI](UIManager.md) движок проверяет
каждый полный ключ. Ресурс `32C83095:00000000:0000000000000001` содержит
версию `0x100` и число записей в двух полях `u32`. Далее идут тип и группа
по 32 бита и экземпляр в 64 бита, все поля в порядке от младшего байта.
Если ключ есть в таблице действительных изображений, движок снимает эту
отметку. Иначе он исключает запись из индекса изображений текущего мира.
В обоих случаях новое чтение больше не использует прежний результат из
кэша или пакета установки. Другие размеры и группы остаются доступными.

Очередь разделяет чтения одного ключа до и после команды. Выданные ранее
дескрипторы остаются во владении интерфейса. Если готового изображения больше
нет, новый запрос требует отрисовки. Сама команда не запускает отрисовку.
Изменения действуют в памяти смонтированного мира. Файлы сохранения и
установки остаются неизменными.

## Ключи и портреты

При сбросе портрета семьи переданные идентификатор кэша и группа прямо
задают адресата. Для участка тип начинается с `D84E7FC4`, группа ноль
выбирает общий вид. Остальные группы идут попарно до удвоенного верхнего
уровня. Вариант вызова с явной группой затрагивает только эту группу.
Срок действия изображения можно завершить, сохранив исходный поток.

Для поездки движок читает уже имеющиеся портреты выбранного наряда
с указанной техникой. В TravelDB получателем служит запись SIME группы
1. Изображения используют её экземпляр, группу 0 и тип от `54372470`.
Отсутствующий размер не мешает переносу остальных.

В розничной сборке 1.67.2 отладочная выгрузка лица отключена. При создании
менеджера флаг сброшен, установка не меняет его, а сохранение отчёта
завершается с отрицательным результатом без записи файлов. На создание
обычных портретов и сохранение в SavedSims флаг не влияет.

## Назначение

Служба обслуживает миниатюры мира, участков и семей. Во время загрузки
сохранения движок создаёт исходный объект службы до первого обращения
к нему через SimIFace. SimIFace запоминает полученный экземпляр, поэтому
поздняя регистрация не исправит уже прерванное обновление состава семьи.

## Обратные вызовы

Конструктор передаёт в `ThumbnailManager_SetCallbacks` две функции в порядке
подготовки объекта и начала предварительного построения миниатюр. Повторная
регистрация заменяет обе функции. Нулевой указатель очищает соответствующую
позицию. Обе позиции могут быть пусты у существующего менеджера. Время жизни
делегатов обеспечивает исходный объект службы. При завершении сеанса хост
освобождает регистрацию до выгрузки среды выполнения.

Регистрация сама по себе не создаёт изображение. Получение готовых изображений
для виджетов описано в [UIManager](UIManager.md).

## Подготовка предмета и рамка предпросмотра

Только текущий запрос подготовки может создать временную копию предмета.
Копия получает отдельный идентификатор и локальную единичную трансформацию.
Она доступна по идентификатору во время подготовки и отрисовки, но не
включается в список размещённых предметов участка. Вне запроса и при
отсутствии исходного предмета результат нулевой.

`SetSceneObject` принимает идентификатор участника сцены. Для декорации
группового снимка нужен ключ ресурса, полученный в момент вызова. Управляемый
код может уничтожить временный предмет ещё до завершения подготовки.
Обёртка не использует числовой результат вызова.

`LookupBBPreviewBound` ищет настройку камеры по младшим 24 битам модели.
Для каталожного объекта ключ модели берётся из свойства `modelKey` OBJK
через ссылку OBJD с очищенными младшими байтами группы. На имя модели
указывает раздел с `HashType = model` в таблице камер миниатюр установки.
Свойство `PreviewBound` содержит шесть вещественных значений, сначала минимум
XYZ, затем максимум XYZ. Если подходящей записи нет, результат равен null.
Обёртка в этом случае зануляет обе точки и возвращает false.
Исходный экспорт возвращает вызывающему коду во владение одномерный
`SAFEARRAY(VT_R4)` с нижним индексом 0 и шестью элементами. Вариант
для Mono использует ту же последовательность координат в буфере со
счётчиком, который освобождает `FloatArrayMarshaler`. Отсутствие
границ в обоих вариантах обозначается нулевым указателем.

## Генерация снимков семьи и участка

Явный запрос использует ID семьи или участка при подготовке, а отдельный
ID кэша при записи. Маска из четырёх младших битов выбирает размеры,
группы и типы совпадают с описанными выше правилами сброса. Участок
подготавливается синхронно с типом 4 и направлением из `SetLotView`.
У группы 0 виден весь участок с крышей. Для этажа с номером N, начиная
с наземного этажа 0, группа 2N+1 опускает стены, группа 2N+2 поднимает их.
Отрицательные уровни учитываются при поиске соответствия уровней в файле.
Камера использует проекцию из раздела `DefaultLot`, ориентированную по
направлению входа, полученному от скрипта. Отдельная сцена позволяет
переключать стены и этажи без изменения игрового вида.
Семья подготавливается задачей с типом 2. Модели, позы, смещения,
повороты и камеру определяет управляемый обработчик.
Один запрос с ожиданием передаёт один общий результат независимо от числа
размеров и групп. Без делегата запрос не требует ожидания в скрипте.

`UpdateDirtyLotThumbnails` обходит участки смонтированного мира.
Для каждого отсутствующего общего вида он запрашивает размер Large
в группе 0, сохраняя результат под ID самого участка. Отсутствие
пропущенных изображений при наличии обоих менеджеров означает успех.

## Предварительное построение

Параметр запуска `generateThumbnails` принимает разделённые точками
названия разделов `objects`, `floors`, `walls`, `cas` и наборов
`base`, `basegame`, `epNN`, `spNN` или `productN`. При отсутствии
раздела выбираются все четыре, при отсутствии набора выбирается базовая
игра. Номер набора в группе ресурса занимает пять старших битов.
В маске, передаваемой второму делегату `SetCallbacks`, разделам отведены
четыре младших бита, следующие биты выбирают наборы по порядку выпуска.
Обратный вызов добавляет число запросов скрипта к общему числу заданий.
Обычный запуск оставляет эти счётчики пустыми.

Предметы включают объекты, камины, ограды, лестницы и перила. Для
покрытий учитывается назначение пола либо стены, кисти грунта входят
в раздел пола. Пресет занимает младшие три байта группы. На каждую
запись каталога и её варианты запрашиваются Small, Medium и Large.
Скрипт может также запросить именованную модель с двумя состояниями
или снимок наряда. Для модели верхняя половина идентификатора обычной
миниатюры равна хешу четырёх байтов состояния материала с начальным
значением из состояния геометрии.

`GetPregenerationStatus` возвращает в битах 0–19 число обработанных
размеров, в битах 20–39 общее число, в битах 40–59 число успешных.
Старший бит берётся из отдельного флага. В исследованной сборке этот
флаг инициализируется нулём, а запуск меняет соседний флаг менеджера.
На заполненность очереди старший бит не указывает. Без менеджера все
биты нулевые.

Источники — локальный анализ TS3W.exe, ScriptCore, SimIFace,
Sims3GameplaySystems версии 1.67.2 и формата ресурсов камер из установки.
