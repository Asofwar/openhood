# ScriptCore.Audio

| Метод | Сигнатура |
| --- | --- |
| Audio_InitWorldImpl | bool() |
| Audio_ShutdownWorldImpl | void() |
| Audio_StartSoundImpl | uint32(string) |
| Audio_StartSoundMP3Impl | uint32(string) |
| Audio_StartSoundAtPositionImpl | uint32(string, Sims3.SimIFace.Vector3) |
| Audio_CreateSoundImpl | uint32(string) |
| Audio_StartSoundByIdImpl | bool(uint32) |
| Audio_SetSoundPropertyImpl | bool(uint32, uint32, float32) |
| Audio_MuteAllObjectSoundsImpl | void(uint64, bool) |
| Audio_StopSoundImpl | bool(uint32) |
| Audio_StartObjectSoundImpl | uint32(uint64, string, bool) |
| Audio_StartObjectSoundWithFlagsImpl | uint32(uint64, string, uint32) |
| Audio_SoundFinishedCallbackImpl | void(uint32, System.Delegate) |
| Audio_StopObjectSoundImpl | void(uint64, uint32) |
| Audio_StopAllObjectSoundImpl | void(uint64) |
| Audio_PlayObjectPutSoundImpl | uint32(uint64, uint64) |
| Audio_PlayObjectGetSoundImpl | uint32(uint64, uint64) |
| Audio_SetEventModifiersImpl | void(System.Delegate, System.Delegate, System.Delegate, System.Delegate) |
| Audio_PauseGroupImpl | void(uint32, bool) |
| Audio_StopGroupImpl | void(uint32, bool) |
| Audio_EnableGroupImpl | void(uint32, bool) |
| Audio_StartSoundArrayImpl | uint32(string, string, uint64[]) |
| Audio_UpdateSoundArrayImpl | bool(uint32, string, uint64[]) |
| Audio_StopSoundArrayImpl | bool(uint32) |
| Audio_SetSoundArrayGainImpl | bool(uint32, float32) |

## Назначение

## Поведение

У объекта бассейна `41D200504EEF7010` в Aurora Skies сохранён компонент
`Audio` (`3FC40859`, версия 2). При штатной загрузке менеджер OBJN рассылает
событие `0x0B` до managed PostLoad. Обработчик компонента активирует звук
(`TS3W.exe` 1.67.2, VA `0xC6E337`, `0x944AE0`, `0x9449E0`).

`StartObjectSoundImpl` находит компонент по GUID. Для обычного события
компонент допускает до восьми записей. Активный компонент резервирует
глобальный ID, отправляет команду `0x03475365` с именем события и сохраняет
ID у объекта. Объект получает ID до результата воспроизведения. Флаг в
младшем бите сохраняет имя для повторной активации. Неактивный компонент
может сохранить запрос до активации с тем же ID (`0x8644A0`, `0x9442D0`,
`0x94448D`, `0x94490F`). Глобальный пул начинается с чисел 1–1000,
выдаёт и принимает свободные номера в порядке очереди и возвращает 0 при
исчерпании (`0x8B3FE7`, `0x8B8C60`, `0x8B6810`).

Уведомление `0x03A129EE` завершает голос. При непустом сохранённом имени и
сброшенном бите `0x40000000` номер и запись остаются у объекта. Остановка
через владельца очищает имя перед отправкой команды остановки. При
последующем уведомлении обработчик освобождает номер и удаляет запись.
Уничтожение компонента освобождает его записи (`0x944100`, `0x944160`,
`0x943FB0`, `0x9440A0`).

Диспетчер `0x8BCBB0` направляет запрос воспроизведения в `0x8BCCB4`.
При ошибке создания голоса он отправляет уведомление о завершении с
исходным ID (`0x8BCCE3`). Отдельная команда остановки при отсутствии
голоса завершается без повторного уведомления (`0x8BCF38`, `0x8B1A40`).
Остановка всех звуков активного объекта посылает команду по каждому его
ID и сохраняет имена (`0x9441F0`).

## Статус

В P01 у бассейна `41D200504EEF7010` managed PostLoad запрашивает
`pool_water_loop` с флагом повтора. Установленная таблица `modifiers`
не задаёт замену для полного имени или префикса `pool_`. Победивший
пакет DeltaBuild1 закрывает поток AUDT `59ECB820F7E2C900` и оба
исторических сэмпла. Загрузчик AUDT запоминает ключ при отказе открытия
(`0x8BA824`, `0x8BA9A9`) и исключает повтор того же TGI в пакетах ниже
(`0x8BA7EE`). Других групп этого события в проверенной установке нет.
Для запроса используется монтаж игрока с пакетами из `OPENHOOD_USER_DIR`. Если мод замещает закрытый AUDT читаемым ресурсом, загрузчик выбирает этот ресурс.

OpenHood восстанавливает компонент из OBJN и выдаёт числовой дескриптор
обычному циклическому событию. Закрытый поток передаётся аудиосистеме как
недоступный. При отсутствии дескриптора события оригинальный обработчик
выходит до создания голоса (`0x8B9E3C`, `0x8B9E40`, `0x8BA5C9`).
Диспетчер отправляет уведомление `0x03A129EE` с исходным ID
(`0x8BCCDB`–`0x8BCCFD`). В headless-режиме OpenHood обрабатывает очередь
этих уведомлений при обслуживании часов аудиосистемы.

У установленного холодильника `fridge_running_norm_lp` минимальное качество
звука равно 3 (целочисленное свойство AUDT `B2550953`). Профиль P01
запрашивает качество 1 в `Options.ini`. `GraphicsRules.sgr` сопоставляет
числа 1, 2 и 3 с теми же значениями свойства `Config.AudioQuality`.
Микшер сравнивает его с порогом до создания голоса (Steam 1.67.2,
`0x865ACD`, `0x8BEBE6`, `0x8B9EAF`). При низком качестве экземпляр
получает дескриптор и уведомление об отказе.

При качестве 3 OpenHood выбирает единственную запись Samples, проверяет
контейнер, декодирует 57 567 кадров при 32 кГц и передаёт общий PCM
независимым голосам с усилением 0,15. Микшер ведёт часы по монотонному
реальному времени без открытия устройства в headless. Два повтора
соответствуют 172 701 кадру микшера при 48 кГц. Выход пространственной
шины оригинала ещё не проверен, поэтому строгая проверка сохраняет
отметку для слышимой ветви. Неизвестное качество, модификатор имени,
неоднозначный набор сэмплов или несовместимый контейнер также оставляют
вызов неподдержанным, если для него требуется создание голоса.
