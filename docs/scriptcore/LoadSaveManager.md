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
  На этой границе команда возвращает ошибку с пояснением, что восстановление
  активной семьи ещё недоступно. `LoadGame_Impl` пока остаётся заглушкой.

ABI сверён по метаданным установленной сборки `ScriptCore`. Семантика
локального идентификатора задана OpenHood для явного выбора снимка.

## Назначение

## Поведение

## Статус
