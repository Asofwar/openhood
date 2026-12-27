# ScriptCore.DownloadContent

| Метод | Сигнатура |
| --- | --- |
| DownloadContent_ExportContentImpl | bool(Sims3.SimIFace.CustomContent.ExportContentType, uint64, string, uint8[], uint64[], uint8[], uint8[], int64) |
| DownloadContent_CreateHostMySimInvite | bool(int64, int32, uint32, int64, int64, int32, string, string, string, string, uint8[], uint64[], uint8[], uint8[]) |
| DownloadContent_AcceptSendMeYourSimInvite | bool(uint32, int32, uint32, int64, int64, int32, string, uint8[], uint64[], uint8[], uint8[]) |
| DownloadContent_SaveCustomSim | bool(uint8[], uint64[], uint8[], string, Sims3.SimIFace.ResourceKey, int32, uint32) |
| DownloadContent_DeleteCustomSim | bool(Sims3.SimIFace.ResourceKey) |
| DownloadContent_SaveTravelSim | bool(uint8[], uint64[], uint8[], Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey&amp;) |
| DownloadContent_SetSimSaveMode | void(uint16) |
| DownloadContent_SetExportMode | void(uint16) |
| DownloadContent_IsCustomContentImpl | bool(Sims3.SimIFace.ResourceKey) |
| DownloadContent_StoreInventoryImpl | uint64(uint8[], uint64[], uint8[]) |
| DownloadContent_ImportInventoryImpl | bool(uint64, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteInventoryImpl | bool(uint64) |
| DownloadContent_StoreHouseholdContentsImpl | bool(uint64, uint8[], uint64[], uint8[]) |
| DownloadContent_ImportHouseholdContentsImpl | bool(uint64, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteHouseholdContentsImpl | bool(uint64) |
| DownloadContent_GenerateGUIDImpl | uint64() |
| DownloadContent_StoreLotContentsImpl | uint64(uint64, uint8[], uint64[], uint8[], int64) |
| DownloadContent_ImportLotContentsImpl | bool(uint64, uint64, uint16&amp;, uint16&amp;, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_DeleteLotContentsImpl | bool(uint64) |
| DownloadContent_ExportLotContentsToExportBinImpl | string(uint64) |
| DownloadContent_ExportLotContentsToTravelBinImpl | void(uint64) |
| DownloadContent_ImportLotContentsFromExportBinImpl | uint64(string, uint64&amp;) |
| DownloadContent_ImportHouseholdContentsFromExportBinImpl | uint64(string) |
| DownloadContent_ImportHouseholdContentsFromTravelBinImpl | uint64() |
| DownloadContent_ImportSimDescriptionImpl | bool(Sims3.SimIFace.ResourceKey, uint8[]&amp;, uint64[]&amp;, uint8[]&amp;) |
| DownloadContent_GetImportedSimResourceKeys | int32(uint8[]&amp;, bool) |
| DownloadContent_ExportResourceImpl | bool(Sims3.SimIFace.ResourceKey, string, string) |
| DownloadContent_ExportLotImpl | bool(string, uint8[]) |
| DownloadContent_ExportHouseholdImpl | bool(string, uint8[]) |
| DownloadContent_SetPackageEnabledImpl | uint32(Sims3.SimIFace.PackageId, bool) |
| DownloadContent_GetPackageNameImpl | string(Sims3.SimIFace.PackageId) |
| DownloadContent_GetLocalKeyFromSourceKey | bool(Sims3.SimIFace.PackageId, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey&amp;) |
| DownloadContent_GetContentSourceImpl | uint32(Sims3.SimIFace.ResourceKey) |
| DownloadContent_SetSimSavedCallbackImpl | void(ScriptCore.DownloadContent+SimSavedCallback) |
| DownloadContent_IsCustomContentEnabled | bool() |
| DownloadContent_IsDevBuild | bool() |
| DownloadContent_InitImpl | void() |
| DownloadContent_ShutdownImpl | void() |
| DownloadContent_GetImportsFolderImpl | string() |
| DownloadContent_InstallContentImpl | uint32(string) |
| DownloadContent_UnInstallContentImpl | uint32(string) |
| DownloadContent_GetFirstPackageId | bool(Sims3.SimIFace.PackageId&amp;) |
| DownloadContent_GetNextPackageId | bool(Sims3.SimIFace.PackageId&amp;) |
| DownloadContent_GetFirstPackageEnableData | bool(Sims3.SimIFace.PackageId&amp;, bool&amp;) |
| DownloadContent_GetNextPackageEnableData | bool(Sims3.SimIFace.PackageId&amp;, bool&amp;) |
| DownloadContent_GetFirstFilename | string() |
| DownloadContent_GetNextFilename | string() |
| DownloadContent_GetBaseGameId | void(uint64&amp;, uint64&amp;) |
| DownloadContent_LoadNewlyDownloadedChallenges | void() |
| DownloadContent_DownloadChallenges | bool() |
| DownloadContent_GetNumChallengeManifestEntries | uint32() |
| DownloadContent_RefreshChallengeManifest | void() |
| DownloadContent_GetChallengeManifestEntry | bool(uint32, Sims3.SimIFace.CustomContent.UploadedChallengeManifestEntry) |
| DownloadContent_ManifestContainsChallengeGuid | bool(string) |
| DownloadContent_GetExportBinPackageNamesImpl | string() |
| DownloadContent_GetExportBinPackageInfoImpl | string(string) |
| DownloadContent_DeleteExportBinPackageImpl | bool(string) |
| DownloadContent_HideExportBinPackageImpl | bool(string) |
| DownloadContent_UnhideAllExportBinPackagesImpl | bool() |
| DownloadContent_IsAnyExportBinPackageHiddenImpl | bool() |
| DownloadContent_RefreshExportBin | void() |

## Назначение

Идентификатор для нового описания персонажа запрашивается через
`DownloadContent.GenerateGUID()`. Управляемый код в `SimDescription.MakeUniqueId`
проверяет результат на занятость и при необходимости запрашивает следующий.

## Передача массивов и строк

В исходной сигнатуре DownloadContent таблица ключей, данные сценария
и XML пересекают границу как одномерные SAFEARRAY с элементом VT_UI1.
Таблица идентификаторов содержит элементы VT_UI8. Первые четыре байта
таблицы ключей задают количество 16-байтовых ключей ResourceKey.
Идентификаторы используют размер массива. Нулевые и повторяющиеся записи
сохраняют свои позиции.

Методы Store получают дескрипторы по значению. Методы Import получают
указатели на три переменные с дескрипторами. Перед заменой подготавливаются
все три результата, включая дескрипторы пустых массивов. При ошибке
выделения памяти старые переменные остаются у вызывающей стороны.
При установке участка отдельно передаются две ссылки на UInt16.
SaveTravelSim обновляет переданный по ссылке 16-байтовый ключ.

Пять исходных строковых функций возвращают строку BSTR в VARIANT
для StringFromVariantMarshaler. В процессе Mono действуют адаптеры
закреплённых буферов и LPWStr. Оба пути используют одну реализацию
операций с пакетами, участками, семьями, инвентарём и симами.

## Поведение

### Библиотека семей и участков

Сервис начинает поиск с `Library` текущего профиля и затем проверяет
каталоги `GameData/Shared/NonPackaged/Library` установленных продуктов.
Ключом служит полное имя файла с расширением, с учётом регистра.
`GetExportBinPackageNamesImpl` возвращает [описания записей](ExportBinPackage.md)
в порядке убывания номера продукта, затем по убыванию кодовых единиц
UTF-16 имени. Между записями помещается U+001A. При отсутствии записей
возвращается `null`. Дата изменения задаётся в секундах от начала эпохи Unix.

При перечислении исключаются ключи секции `HiddenPackages` из
`HiddenPackages.ini` профиля. `IsAnyExportBinPackageHiddenImpl` проверяет
сам список скрытых имён. Поиск `GetExportBinPackageInfoImpl` по точному
имени доступен и для скрытого пакета. Неизвестное имя даёт `null`.
`RefreshExportBin` перечитывает файлы библиотеки и оставляет текущий
список скрытых имён без изменений.

Снимки семьи (`6B6D837C`–`6B6D837F`) и участка (`D84E7FC4`–`D84E7FC7`) лежат
в самом пакете под номером его содержимого. Окна выбора семьи и участка
просят их по этому номеру. Экспорт даёт содержимому пакета новый номер, под
которым в базе мира снимка никогда не было. Поэтому OpenHood ищет такой снимок
в пакетах библиотеки последним, когда мир и установка его не дали.

Имя нового пакета `ebf_0x<номер>.package` строится из номера содержимого. Если
пакет с таким именем уже лежит в библиотеке, экспорт берёт следующий номер. При
заданном начальном числе (`OPENHOOD_BOOT_RANDOM_SEED`) номера в каждом процессе
идут заново, и совпадения обычны.

### Участок библиотеки на другом месте

Содержимое участка хранится в системе координат, в которой его сохранили. При
установке на участок города оно поворачивается и сдвигается целиком: объекты, стены,
полы, сетки комнат, записи лестниц. Предметы остаются на участке. Записи лестниц
называют GUID своих объектов, а объекты при установке получают новые, поэтому GUID в
записях заменяется. Если записи не читаются, называют объект не из списка участка или
лестница стоит наискось, они остаются как в библиотеке, а журнал пишет
`LOT_FAIL check=stairs` с участком и причиной. Участок ставится.

Предмет со своим оформлением получает текстуру, собранную на процессоре. На участке
таких предметов бывает больше сотни, и многие оформлены одинаково. OpenHood собирает
текстуру каждого оформления один раз, до расстановки и на всех ядрах. Картинки те же,
что при сборке для каждого предмета отдельно: это проверено на всех участках библиотек
EP2, EP3, EP5 и EP6.

Маршрутных форм (`LOT_LOCATION`) в библиотеке нет. Число сохранённых флагов у лестниц
больше числа областей их ресурса: [области строит движок](World.md#следы-которые-строит-движок).
OpenHood даёт такой лестнице след из пакета, как лестнице, построенной в игре. Раньше
след был неизвестен, и ни один маршрут через участок не строился.

Скругления бассейна (`0A388C4F`) поворачиваются вместе с домом: угол записи переходит
в новую точку, а к направлению прибавляется поворот.

Сначала создаются все объекты, затем предметы встают в слоты, и только потом
запускаются скрипты. Порядок важен: скрипт грядки `SoilAutoPlant` сажает своё растение,
если её слот пуст. Раньше он запускался до привязки, поэтому грядка получала два растения,
а привезённое не находило места.

Деревья и кусты участка входят в сцену с остальными предметами и снимаются с ней при
сносе. У дома из библиотеки может не быть слоя, который был у прежнего (скруглений
бассейна, сетки воды, лестниц, столбов забора). Такой слой удаляется и читается как пустой.
Сетку комнат платформ у дома, который старше платформ, заменяет сетка с комнатой 0.

У дома с заголовком старше версии 40 слой фундаментов считает этажи от земли и бывает
длиннее числа этажей. Участок получает новый заголовок, поэтому при установке слой
приводится к этажам дома.

Перед постановкой дома игра сносит участок, и сцена убирает прежнее здание. Новый дом
отменяет эту очистку, приносит свои этажи и показанный уровень, а открытая сцена читает
участок заново.

Объекты эффектов из библиотеки OpenHood не создаёт. В их записях нет ни имени эффекта, ни
признака запуска, так что показать в них нечего: видимые эффекты начинают скрипты
предметов.

Перед установкой прежнее здание сносится. От порталов остаются только граничные, они
получают новые номера, а таблицы участка перечисляют только их. Главный вход сохраняется,
выбранная и найденная входные двери сбрасываются.

### Регистрация сервиса

Перед запуском игровых скриптов хост создаёт установленный объект
`ScriptCore.DownloadContent`. Конструктор публикует его в текущем домене
Mono. При первом обращении `SimIFace` запоминает поставщика. Если к этому
моменту регистрация не выполнена, `GenerateGUID` возвращает ноль без
обращения к нативному коду. Создание описания питомца повторяет запрос
внутри одного такта, пока не получит свободный идентификатор.

Конструктор удерживает делегат события сохранения сима и передаёт его в
`DownloadContent_SetSimSavedCallbackImpl`. В процессе есть одна ячейка.
Повторная регистрация заменяет предыдущий указатель, пустой указатель
снимает регистрацию. Назначение обработчика само по себе не вызывает
события сохранения.

Параметр объявлен с `MarshalAs(Interface)`, поэтому делегат приходит как
COM-интерфейс. Это данные, а не код: вызывать такой указатель нельзя.
Перенаправление P/Invoke маршалинг этого параметра не меняет, поэтому
интерфейс получают все сгенерированные символы: и экспорт с исходным
именем, и псевдоним. Каждый из них обращается к мосту `DelegateLeaseBridge`
(вид 2). Мост находит по интерфейсу делегат, удерживает его до конца
процесса и возвращает его нативную точку входа. В ячейку попадает только
она. Если мост не смог разрешить интерфейс, ячейка очищается, а вызов
учитывается как неподдержанный `DownloadContent_SetSimSavedCallbackImpl`.

Сигнатура делегата по метаданным сборки: `void(UInt64 instance, UInt32 type,
UInt32 group)`.

### Выдача идентификатора

В локальной версии 1.67.2 нативный `DownloadContent_GenerateGUIDImpl`
возвращает беззнаковое 64-битное число. Аргументов у вызова нет.
Состояние выдачи общее для процесса и не сбрасывается при смене мира.

| Биты | Поле |
| --- | --- |
| 63–48 | Метка текущего компьютера или независимая случайная метка процесса |
| 47–40 | Младшие восемь бит номера внутри текущего отсчёта |
| 39–4 | 36 младших бит числа сотых долей секунды от 1 января 2006 года по UTC |
| 3–0 | Нули для этого вызова |

При запуске счётчика считываются системное время и монотонный таймер.
Начало отсчёта округляется вниз до сотых секунды. Последующие измерения
используют `QueryPerformanceCounter` с поправкой на наименьшую из восьми
измеренных задержек последовательного чтения. Длительность округляется
до миллисекунд перед делением на десять. Отсчёт переходит вперёд не более
чем на единицу за запрос. Изменение отсчёта обнуляет номер внутри него.
При совпадении отсчётов номер увеличивается до 256 включительно. На 256
в результат попадает нулевой байт. Повторение непосредственно предыдущего
результата вызывает новое чтение таймера. Проверки совпадения с более
ранним идентификатором в этом вызове нет.

При доступной локальной службе NetBIOS метка вычисляется по первым шести
байтам первого успешно прочитанного локального состояния. Применяется
CRC-16 с начальным значением `FFFF`, отражённым полиномом `A001` и
инверсией результата. Мост запрашивает только номера и локальное состояние
адаптеров. Он не сбрасывает сетевые сеансы. Если состояние нельзя получить
этими запросами или значение пустое, применяется резервный путь клиента.
Независимый экземпляр MT19937 инициализируется показанием счётчика процессора.
Метка берётся из старших 32 бит произведения первого 32-битного результата
и 65535. Поток случайных чисел симуляции при этом не расходуется.

### Объекты и воспроизводимые замеры

Создание объекта в [симуляторе](Simulator.md#создание-объекта-из-каталога)
без заранее назначенного номера обращается к тому же источнику, что и
`GenerateGUID`. Перед вставкой служба объектов проверяет номер по таблице
мира. При совпадении в обычном запуске она ждёт одну миллисекунду и
запрашивает другой номер. Удаление объекта или отмена создания не
возвращают номер в последовательность.

У измерительного запуска с допустимым `OPENHOOD_BOOT_RANDOM_SEED`
общий счётчик начинается с прежнего префикса динамических объектов
`F000` и нулевой младшей части. Виртуальное время увеличивается на
одну сотую секунды за запрос, то есть числовой шаг равен 16. Величина
самого seed управляет случайностью сценария. Идентификаторы зависят
только от порядка запросов. Системная метка, таймер и ожидание при
коллизии в этом режиме не нужны. До первого запроса от `DownloadContent`
последовательность объектов совпадает с прежними трассами. Далее
каждый запрос от `DownloadContent` тоже занимает один номер.

## Статус

Проверки `download_content::tests` используют искусственные показания часов,
локальные ответы и начальные состояния генератора. Они не опрашивают
адаптеры машины. Проверка генерации привязок контролирует возврат `uint64`.
Отдельные тесты проверяют воспроизведение порядка, исчерпание счётчика,
пропуск уже занятого номера и выдачу из четырёх потоков. Синтетический
мир проверяет два вызова `GenerateGUID` с созданием объекта между ними.

`InstallContentImpl` и `UnInstallContentImpl` возвращают 0 в офлайн-хосте. Оригинальный фасад возвращает тот же код при отсутствии адаптера, а UI отображает ошибку операции. Поведение сверено локально по `SimIFace.dll` и `UI.dll` версии Steam 1.67.2.
