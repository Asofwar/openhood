# ScriptCore.Animation

`Animation_CreateTimeController` привязывает контроллер ко времени мира и
анимационному компоненту объекта. В TS3W.exe 1.67.2 точка входа `0x73A4A0`
регистрирует его под ID `0x3A98`. `Animation_SetBoneTimeRotation` находит
контроллер этого типа и регистрирует период оборота в игровых минутах
для индекса кости. Если хеш отсутствует в риге, операция ничего не меняет
(`0x73A400`, `0x56C720`). Обновление существующей записи заменяет период.

Вычисление канала в `0x56C3A0` использует секунды текущих игровых суток
и даёт кватернион вращения вокруг локальной оси Z с углом
`−2π × (worldSeconds / 60) / periodMinutes`.
OpenHood хранит каналы вместе с объектами загруженного мира и может
вычислить кватернион по заданному времени.

Сохранённая мэрия Aurora Skies `2A9E0050B9D0A980` проходит штатное обновление
визуального ресурса через основной каталог `319E4F1D:00000000:00000000000F5A20`.
Каталог приводит к VPXY `736884F1:00000001:00000000008BFF52`. Его риг
содержит 13 костей. Хеши `257E78E0` и `4EE4847A`, которые передаёт
управляемая мэрия, в этом риге отсутствуют. Стандартная мэрия `OBJD:0:379`
и настенные часы `OBJD:0:57A` содержат обе кости.

Сохранённый будильник Aurora Skies `AE6600504BBB9FE0` восстанавливает
риг непосредственно из компонента Animation v7. Функция `0x941EF7`
читает 16-битную ссылку, `0x7D6F60` разворачивает её в ключ, а
`0x9400D0` открывает RIG и сохраняет его в компоненте. Для этой записи
ключ равен `8EAF13DE:00000000:47FE78D410D24705`. Сохранённый заголовочный
VPXY `736884F1:00000000:00000000007F15C1` отсутствует в установке.

У рига семь костей. Управляемый метод `AlarmClock.OnStartup`, унаследованный
`AlarmClockCheap`, создаёт контроллер и устанавливает периоды для обеих стрелок.
Часовая кость `_bind_0_clockHandHour` имеет индекс 5 и период 720 игровых минут.
Минутная `_bind_0_clockHandMinute` имеет индекс 6 и период 60 игровых минут.
Тест на сохранении проверяет для каждой кости четверть оборота вокруг локальной Z.

| Метод | Сигнатура |
| --- | --- |
| Animation_SetLookAtsHidden | void(uint64, bool) |
| Animation_SetBonePosition | void(uint64, uint32, Sims3.SimIFace.Vector3, float32) |
| Animation_CreateTransformController | void(uint64) |
| Animation_SetBoneTimeRotation | void(uint64, uint32, float32) |
| Animation_CreateTimeController | void(uint64) |
| Animation_PlayAnimation | void(uint64, uint32, Sims3.SimIFace.ResourceKey, float32, bool) |
| Animation_PlayPose | void(uint64, uint32, Sims3.SimIFace.ResourceKey) |
| Animation_StopAllAnimation | void(uint64) |
| Animation_ForceAnimation | void(uint64, bool) |
| Animation_StartRandomClipController | uint32(uint64, uint32, float32, Sims3.SimIFace.ResourceKey, uint64[], float32[], float32[]) |
| Animation_StopRandomClipController | void(uint64, uint32, uint32) |
| Animation_ClipExists | bool(uint64, uint32) |
| Animation_HasAnimation | bool(uint64, uint32) |
| Animation_GetClipInstanceId | uint64(string) |
| Animation_GetClipInstanceIdForAges | uint64(string, uint32, uint32) |
| Animation_PlayProcedurallyMotionAccumulatedAnimation | void(uint64, uint32, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Animation_SetPMAAnimationFinishedCallback | void(System.Delegate) |
| Animation_MeasureControllerDistanceTravelled | Sims3.SimIFace.Vector3(uint64, Sims3.SimIFace.ResourceKey) |
| Animation_EnableDisableForceDiscontinuousOnParenting | void(uint64, bool) |
| Animation_EnableDisableLargeAnimalEvalNode | void(uint64, bool) |
| Animation_EnableDisableScubaDivingMode | void(uint64, bool, bool) |
| Animation_SetMissingAnimationCallback | void(System.Delegate) |

## Назначение

## Поведение

## Статус

При запросе сохранённого кадра прослойка берёт `SimClock.CurrentTicks` у
штатного календаря. Оригинальный код `0xC636F3`–`0xC63763` сначала
вычисляет знаковый остаток по 54 000 тикам, затем умножает на 1,6
секунды. Один кадр несёт одно значение времени для всех объектов.
До загрузки календаря диагностический запрос кадра не задаёт позу часов.

Для каждого зарегистрированного контроллера рендерер получает полный GUID
размещения, ключ RIG, хеш кости и локальный кватернион. Для будильника P01
на участке `AE660050496909A0` основной MLOD содержит по 19 вершин
на каждой стрелке, 388 вершин корпуса и четыре вершины тени. Поза
применяется к выбранному LOD конкретного размещения через его исходные
веса и обратные матрицы привязки. В упрощённом LOD стрелок нет.
