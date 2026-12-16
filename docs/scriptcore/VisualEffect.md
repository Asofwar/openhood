# ScriptCore.VisualEffect

| Метод | Сигнатура |
| --- | --- |
| Swarm_CreateVisualEffect | uint64(string) |
| Swarm_StartVisualEffect | bool(uint64, int32, bool) |
| Swarm_StopVisualEffect | bool(uint64, int32) |
| Swarm_SetPosAndOrient | void(uint64, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Swarm_SetEffectColor | bool(uint64, Sims3.SimIFace.Vector3) |
| Swarm_SetEffectColorScale | bool(uint64, Sims3.SimIFace.Vector3) |
| Swarm_SetEffectModelOverride | bool(uint64, int32, int32) |
| Swarm_SetEffectTextureOverride | bool(uint64, uint64, int32, uint32) |
| Swarm_SetEffectDoubleTextureOverride | bool(uint64, uint64, int32, uint32, uint64, int32, uint32) |
| Swarm_SetEffectThumbnailTextureOverride | bool(uint64, Sims3.SimIFace.ResourceKey, uint64, int32, int32, uint32, uint32, int32) |
| Swarm_SetEffectHeadlineTextureOverride | bool(uint64, string) |
| Swarm_SetEffectLifeScale | bool(uint64, float32) |
| Swarm_SetAutoDestroy | void(uint64, bool) |
| Swarm_SetNeverHide | void(uint64, bool) |
| Swarm_SetIntParams | bool(uint64, int32, int32[]) |
| Swarm_SetFloatParams | bool(uint64, int32, float32[]) |
| Swarm_HasEffectStarted | bool(uint64) |
| Swarm_RegisterCallbackMethod | void(uint32, string, string) |
| Swarm_SetTargetObjectAndSlotOrBone | bool(uint64, uint64, uint32, Sims3.SimIFace.Vector3, bool) |
| Swarm_SetPickOverriderId | bool(uint64, uint64) |

## Назначение

## Поведение

По локальному анализу ScriptCore, SimIFace и Steam 1.67.2
`Swarm_SetNeverHide` переключает принудительную видимость одного эффекта.
Сцена продолжает отслеживать видимость родителя. При снятии флага
применяется его текущее состояние. Скрытие под действием флага не прерывает
воспроизведение с параметром 5. Отмена флага у скрытого родителя считается
переходом в скрытое состояние и может остановить такой эффект.

## Время жизни эффекта

`Swarm_SetAutoDestroy` меняет флаг компонента независимо от запуска и
уведомления о завершении. У отсутствующего объекта или объекта без эффекта
вызов ничего не запускает. Состояние `Swarm_HasEffectStarted` сохраняется.
При создании визуального экземпляра сцена получает уже установленный флаг.

При удалении объекта с включённым флагом его GUID сразу исчезает. Эффект
сохраняет последнюю мировую позу без повторной привязки к родителю. Сцена
выполняет первый выбор детализации даже для объекта, удалённого сразу после
запуска. После завершения частиц и звука сцена освобождает экземпляр.
При выключенном флаге удаление объекта принудительно останавливает эффект.

Если определение эффекта принимает параметры, ненулевой параметр 5 закрепляет
в экземпляре сцены остановку при скрытии. Для уже скрытого экземпляра остановка
происходит сразу. Нулевое значение сбрасывает флаг компонента, но установленное
правило скрытия продолжает действовать до освобождения экземпляра. Возврат
видимости сам по себе не перезапускает частицы.

Число циклов метачастиц в описании эмиттера хранится как беззнаковое
32-битное целое. Ноль разрешает неограниченное повторение. Для конечной
серии после последнего цикла дочерние эффекты завершаются в обычном порядке.

## Параметры эффекта

`Swarm_SetEffectHeadlineTextureOverride` передаёт строку UTF-16
для отрисовки на прозрачном квадрате 256 × 256. Надпись белая,
с чёрной тенью на пиксель правее и ниже. Назначение — набор 4,
общий с миниатюрой. При отсутствии объекта с компонентом результат
`false`. Успех отправки сообщения не зависит от загрузки шрифта.
OpenHood получает гарнитуры из пакета интерфейса текущей локали.
Для отсутствующих знаков проверяет остальные гарнитуры таблицы стилей.
Изображение с альфа-каналом передаётся в V6 как DDS в памяти.

`Swarm_SetEffectColor` и `Swarm_SetEffectColorScale`
в TS3W 1.67.2 вызывают общую функцию настройки эффекта. Ей передаются GUID, номер
параметра (7 — цвет, 6 — масштаб цвета), три `f32` и их количество. Функция
ищет объект и его компонент эффекта и отправляет компоненту сообщение
`E73A6138` с параметром. При найденном компоненте результат
`true`, без объекта или компонента — `false`. OpenHood записывает масштаб
цвета в эффект, созданный `Swarm_CreateVisualEffect`. Отрисовка частиц пока
не учитывает это значение.
