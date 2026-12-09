# ScriptCore.LoadSaveManager

| Метод | Сигнатура |
| --- | --- |
| LoadSaveManager_CreateLoadSaveFileInfo_Impl | uint32(string) |
| LoadSaveManager_SaveGame_Impl | uint32(uint32, bool, bool) |
| LoadSaveManager_ResetSaveLocation_Impl | void() |
| LoadSaveManager_LoadGame_Impl | bool(uint32) |
| LoadSaveManager_SaveWorld | void(ScriptCore.LoadSaveManager+SaveWorldDelegate) |
| LoadSaveManager_GetCurrentGameGuid_Impl | uint64() |
| LoadSaveManager_GetCurrentSaveGameInfo_Impl | uint32() |
| LoadSaveManager_GetLoadSaveFileInfoID_Impl | string(uint32) |
| LoadSaveManager_ReleaseLoadSaveFileInfoHandle_Impl | bool(uint32) |
| LoadSaveManager_LoadNativeObject | uint32(uint32, int32) |
| LoadSaveManager_SaveNativeObject | int32(uint32, uint32) |
| LoadSaveManager_CreateNativeWriter | uint32() |
| LoadSaveManager_DestroyNativeWriter | void(uint32) |
| LoadSaveManager_SaveChallengeData | uint32(string, uint32, string) |
| LoadSaveManager_LoadChallengeData | string(string) |
| LoadSaveManager_SavePassportData | uint32(string, uint32, string) |
| LoadSaveManager_LoadPassportData | string(string) |

## Чтение явно выбранного слота

На Windows x64 команда `--script-boot-trace --script-boot-save <путь>`
передаёт абсолютный путь к локальному каталогу `.sims3` изолированному
процессу. Путь хранится в окружении процесса. В нативном вызове
используется локальный идентификатор `openhood-explicit-slot`.
Флаг `--script-boot-world` предназначен для отдельного сценария запуска.

- `CreateLoadSaveFileInfo_Impl` принимает строку LPWStr и возвращает
  ненулевой дескриптор чтения для выбранного слота. Мост открывает DBPF
  из файлов `.nhd` и `.package` непосредственно в каталоге слота и
  держит индексы до освобождения дескриптора. Неподдерживаемый идентификатор,
  пустой слот или ошибка контейнера дают ноль.
- `ReleaseLoadSaveFileInfoHandle_Impl` освобождает удерживаемые контейнеры.
  Результат I1 равен единице только для действующего дескриптора.
- В отчёт запуска записываются только счётчики мира, контейнеров и записей.
  `LoadGame_Impl` проверяет действующий дескриптор, читает ссылку на
  семью и сопоставляет её участок с выбранным миром. Пока хост не
  восстанавливает состояние города и семьи, этот вызов возвращает I1 = 0.

ABI сверён по метаданным установленной сборки `ScriptCore`. Семантика
локального идентификатора задана OpenHood для явного выбора снимка.

### Выбор сохранённого мира

`1a5tf1l3.dat` указывает на основу имени `.nhd` в каталоге сохранения.
В локальном образце она занимает первые 23 байта ASCII. Следом идут NUL
по смещению 23 и LF по смещению 24. OpenHood читает основу как UTF-8
и сопоставляет её с именами найденных контейнеров. При отсутствии
указателя единственный `.nhd` подходит для проверки. Для слота с
несколькими мирами требуется однозначный указатель.
[Наблюдение сообщества для сохранений после путешествия](https://modthesims.info/t/431858)

Проверка выбранного `.nhd` распаковывает и разбирает `LDES` тем же
парсером, что и проверка установленного `.world`, и считает
`LOT_LOCATION`. Эти данные описывают участки. Активная семья и её
состояние проверяются отдельно.

### Ссылка на активную семью

`Meta.data` — отдельный DBPF-контейнер. В локальном слоте в нём одна
сжатая запись `0x628A788F` размером 198 байт после распаковки. Читается
проверенный префикс версии 3. Все числа имеют порядок от младшего байта.

| Поле | Размер и положение |
| --- | --- |
| Версия | 4 байта с начала записи |
| Имя мира и имя семьи | Две последовательности. Перед каждой стоит счётчик в 4 байта. Каждый элемент UTF‑16LE занимает 2 байта. |
| Зарезервированное поле | 4 байта после обеих строк. В локальном образце равно нулю. |
| Идентификатор семьи и идентификатор участка | По 8 байт, сразу после зарезервированного поля |

Участок проверяется по идентификатору экземпляра в `LDES` и
`LOT_LOCATION` выбранного `.nhd`. Неизвестный остаток записи
пропускается. Имена и значения идентификаторов в отчёт не выводятся.
[Публичное описание полей](https://modthesims.info/wiki.php?title=Sims_3%3A0x628A788F)

## Назначение

## Поведение

## Статус
