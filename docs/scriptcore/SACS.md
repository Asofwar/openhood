# ScriptCore.SACS

## Создание драйвера и выбор состояния

При `SACS_AcquireDriverNoYieldImpl` Steam 1.67.2 разрешает GUID объекта,
проверяет его компонент SACS и открывает JAZZ по переданному ключу.
Тег компонента OBJN равен `0x3AE9A8E7`, тег дескриптора драйвера —
`0x20`. Код `−8` означает отсутствие компонента, `−9` — отсутствие
объекта или графа. При отрицательном аргументе приоритет остаётся
равным значению по умолчанию `−2`. Каждый запрос создаёт отдельное
состояние привязок акторов, параметров и фильтров. Обёртка затем
создаёт очередь событий и передаёт её драйверу. Неизменяемые объявления JAZZ
могут использоваться совместно внутри загруженного мира.

Первый новый драйвер P01 запросил `02D5DF13:00000000:F145720134D0738E`
(`facial_idle`). Штатная обёртка связала актора `x` и передала
`SACS_EnterStateImpl` состояние `0x8D31B469` (`Enter`).
Связанный блок `S_DG` версии `0x101` содержит ноль операций и корней.
Оригинал ставит переход в очередь анимационного сервиса. Установка
активного состояния и доставка событий происходят при обновлении
сервиса, поэтому вызов `Enter` сам по себе подтверждает только запрос.

В цикле кадра Steam 1.67.2 очереди управляемых задач обслуживаются
в нескольких местах. В ветке шага симуляции менеджер SACS обновляется
перед обработкой очереди `ScriptProxy.PostLoad`. В ветке с нулевым
шагом очередь `PostLoad` также может быть обслужена, а проход SACS
пропускается. В обоих случаях переход из этого `PostLoad` ожидает
следующего обновления анимационного сервиса.

На сохранении Aurora Skies после восстановления семьи 27 новых драйверов
`facial_idle` получили один и тот же запрос для слота `0x050C5D67`
и состояния `0x8D31B469`. На этих дескрипторах не было вызовов
`SetEventQueueImpl`. Драйверы добавляли и снимали фильтры для событий
`(0x50, 5, 0)` и `(0x50, 7, 0)`. Уведомления о постановке этого
перехода и достижении состояния покоя имеют типы `0x0A` и `0x0B`
соответственно и под эти фильтры не попадают.

При проверке сохранённых продолжений OpenHood оставляет запросы в очереди
на нулевом шаге. Следующий шаг с продвижением времени обслуживает их
перед продолжением диспетчеризации. Прогон Aurora Skies применил все 27
переходов и дошёл до проверки активации мира. Остались вызовы
местоположения и поиска объектов, а также маршрутизации.

Источники — локальные `TS3W.exe` Steam 1.67.2, метаданные
`ScriptCore` и установленный JAZZ из `Game/Bin/Jazz/JazzData.package`.

## Нативные импорты

| Метод | Сигнатура |
| --- | --- |
| SACS_AcquireDriverImpl | uint32(uint64, uint64, uint32, uint32, int32, System.Delegate) |
| SACS_AcquireDriverNoYieldImpl | uint32(uint64, uint64, uint32, uint32, int32) |
| SACS_ReleaseDriverImpl | void(uint32) |
| SACS_IsEventQueueValidImpl | bool(uint32) |
| SACS_SetEventQueueImpl | void(uint32, uint32) |
| SACS_SetActorImpl | void(uint32, uint32, uint64) |
| SACS_HasActorImpl | bool(uint32, uint32) |
| SACS_SetParamImpl | void(uint32, uint32, uint32) |
| SACS_SetParamStringImpl | void(uint32, uint32, string) |
| SACS_SetParamCompositeImpl | void(uint32, string, string, uint32) |
| SACS_SetParamCompositeStringValImpl | void(uint32, string, string, string) |
| SACS_GetParamImpl | uint32(uint32, uint32) |
| SACS_GetParamStringImpl | string(uint32, uint32) |
| SACS_GetNumParamsImpl | uint32(uint32) |
| SACS_GetParamNameImpl | string(uint32, uint32) |
| SACS_GetDebugStringImpl | string(uint64) |
| SACS_EnterStateImpl | void(uint32, uint32, uint32) |
| SACS_RequestStateImpl | Sims3.SimIFace.SACS.ResultCodes(uint32, uint32, uint32, Sims3.SimIFace.SACS.DriverRequestFlags, uint32, uint32, uint32) |
| SACS_CanPauseImpl | bool(uint32, uint32) |
| SACS_PauseImpl | bool(uint32, uint32) |
| SACS_ContinueImpl | void(uint32, uint32) |
| SACS_UpdateEventFilterImpl | void(uint32, uint32, uint32, uint32, uint32) |
| SACS_GetActiveClipCountImpl | int32(uint64, System.Delegate) |
| SACS_GetActiveClipInfoImpl | string(native int, uint32, uint32&amp;) |
| SACS_DestroyClipInfoHandleImpl | void(native int) |
| SACS_GetDefaultPriorityImpl | uint32(uint32) |
| SACS_StopAllAnimationImpl | int32(Sims3.SimIFace.ObjectGuid) |
| SACS_SetRigImpl | int32(Sims3.SimIFace.ObjectGuid, Sims3.SimIFace.ResourceKey) |
| SACS_SetClipInterruptibleImpl | void(Sims3.SimIFace.ObjectGuid, uint32, bool) |

## Назначение

## Поведение

## Статус
