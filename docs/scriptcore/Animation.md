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
вычислить кватернион по заданному времени. Подключение к отрисовке
моделей и подача времени кадров остаются отдельной работой.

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

## Идентификатор клипа по возрастам (`Animation_GetClipInstanceIdForAges`)

Метод получает имя клипа и два значения `AnimationAge` (актёр и цель) и возвращает 64-битный instance ресурса клипа `6B20C4F3`.

1. Имя нормализуется по префиксу до первого `_`. Префикс длиннее пяти символов не трогается. Если в префиксе есть `2` на позиции 1 или 2, он делится на часть актёра и часть цели; без `2` весь префикс считается частью цели. Часть цели должна иметь длину 1 или 2, иначе имя остаётся как есть.
2. Каждая часть, которая точно (с учётом регистра) совпадает с буквами возраста из таблицы, заменяется на `a`; незнакомая часть (например `o` для объекта) сохраняется. Так `c2a_sit` и `t2e_sit` дают одно имя `a2a_sit`.
3. Базовый хэш — 64-битный FNV-1 (смещение `0xCBF29CE484222325`, множитель `0x100000001B3`, сначала умножение, затем исключающее «или») по байтам имени, приведённым к нижнему регистру. Байт перед «или» расширяется со знаком. Старший бит результата сбрасывается.
4. Коды возрастов берутся из таблицы ниже; неизвестное значение `AnimationAge` даёт код 0. Код актёра сдвигается на 56 бит, код цели на 48, и сумма складывается с базой исключающим «или». Если сумма кодов не ноль, устанавливается старший бит.

| Буквы | Код | `AnimationAge` |
| --- | --- | --- |
| a | 0 | `0xA4135FF7` |
| b | 1 | `0x5BF9CDE9` |
| p | 2 | `0x9F4202B7` |
| c | 3 | `0xFFF75A95` |
| t | 4 | `0xC62C1B35` |
| h | 5 | `0x9994B2AE` |
| e | 6 | `0x3A256B2B` |
| ad | 8 | `0x260A22B4` |
| cd | 9 | `0x435695E1` |
| al | 10 | `0x126D9995` |
| ac | 13 | `0x2410DB06` |
| cc | 14 | `0x76ECBD50` |
| ah | 16 | `0x17E230A1` |
| ch | 17 | `0x85B7E893` |
| ab | 18 | `0x940E366E` |
| ar | 19 | `0xCBAFD7FD` |

Проверка: для всех установленных клипов с читаемым именем (2109 шт.) хэш нормализованного имени совпал с instance без старших битов, а у 848 клипов с возрастным вариантом разница лежит только в битах 48–63.

В OpenHood не моделируются имена с явным шестнадцатеричным instance (`_0x…`) и имена не в ASCII: такой вызов возвращает 0 и попадает в счётчик нереализованных вызовов.

## Дорожки анимации (`Animation_HasAnimation`, `Animation_PlayPose`)

Компонент Animation хранит дорожки по приоритету. В сохранении версии 7 после ключа рига и флага лежит таблица записей `[u32 приоритет][дерево контроллеров]`. `HasAnimation(объект, приоритет)` возвращает истину, если у объекта есть компонент Animation и на дорожке с этим приоритетом есть контроллер: сохранённый ненулевой корень дерева или поза, поставленная после загрузки. Без компонента ответ — ложь.

`PlayPose(объект, приоритет, клип)` ставит на дорожку удерживаемую позу клипа. В OpenHood поза запоминается ключом клипа, после чего `HasAnimation` для этой дорожки возвращает истину, а объект с позой не считается статичным для привязки эффектов к костям. Проигрывание кадров позы пока не выполняется. Для объектов, созданных после загрузки, оба вызова попадают в счётчик нереализованных.

Так `Sim.OnLoad` проверяет дорожку 10000 и при её отсутствии ставит позу по умолчанию.
