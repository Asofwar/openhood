# Запуск оригинальных сборок игры

## Что проверено на копии 1.67.2 (Steam)

- Игровая логика лежит в 10 ресурсах S3SA (`0x073FAA07`) в `Game/Bin`: `gameplay.package` (4), `scripts.package` (3), `simcore.package` (3).
- Сборки: `mscorlib`, `System`, `System.Xml` (собственные сборки EA для Mono), `ScriptCore`, `SimIFace`, `Sims3Metadata`, `UI`, `Sims3GameplaySystems`, `Sims3GameplayObjects`, `Sims3StoreObjects`. Все с версией метаданных `v2.0.50727`.
- Объём: около 33 тыс. типов и 180 тыс. методов, из них 11 тыс. типов и 76 тыс. методов в `Sims3GameplaySystems`.
- Ресурс S3SA содержит заголовок (версия, строка версии игры, контрольные суммы) и тело сборки, разбитое на блоки по 512 байт и закрытое простым обратимым преобразованием. Формат описан в публичном коде s3pi; для совместимости его нужно декодировать во время работы. Описание своими словами в `docs/formats/s3sa.md` (задача S01).
- **Граница с движком**: `ScriptCore.dll` объявляет 1 930 методов P/Invoke. 1 786 из них ведут в модуль `Sims3Common` (это сам движок игры) и 144 в `UTFConnector` (тестовая инфраструктура, её можно заглушить). `UI.dll` добавляет 5 вызовов. Уникальных точек входа в `Sims3Common`: 1 783.
- Внутренние вызовы среды (`InternalCall`): 329 в `mscorlib` (это API самой Mono 2.x: `System.MonoType`, `Marshal`, `String` и т. д.) и 2 в `ScriptCore`.

Крупнейшие классы нативного API (число методов): World 372, SocialFeatures 210, CASUtils 206, UIManager 110, Route 96, GameUtils 86, UserToolUtils 66, RouteManager 62, DownloadContent 61, CameraController 44, ThumbnailManager 39, OnlineFeatures 39, LookAtTask 32, Simulator 31, SACS 29, StreamHost 27, Audio 25, Animation 22, DeviceConfig 22, Objects 21, VisualEffect 20, LoadSaveManager 17, Slots 16, TaskControl 11. Онлайн-функции (SocialFeatures, OnlineFeatures, DownloadContent, VideoRecorder) можно реализовать заглушками.

## Ключевые вопросы, которые решают первые задачи

1. **Какая Mono.** `mscorlib` EA рассчитан на конкретную старую версию Mono (около 2.x): его внутренние вызовы должны совпадать с таблицей среды. Варианты: собрать старую Mono под x64 под этот `mscorlib`; или запускать на современной Mono 6.x с её собственными `mscorlib`/`System`, если сборки игры не используют ничего, чего в них нет. Решает задача S03 по результатам проверки.
2. **Задачи скриптов.** Скрипты игры работают как множество задач, которые засыпают и просыпаются (`Simulator`, `TaskControl`). Нужен свой планировщик (S05).
3. **Порядок запуска.** Какие функции и в каком порядке игра вызывает при старте, выясняем трассировкой: всё неизвестное сначала заглушка, которая пишет вызов в журнал (S04, S06). Порядок реализации определяется частотой вызовов в журнале.
