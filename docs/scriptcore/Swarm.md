# ScriptCore.Swarm

Статический конструктор `ScriptCore.Swarm` регистрирует
`ScriptCore.VisualEffect(string)` в текущем AppDomain под ключом
`VisualEffectCtor`. OpenHood запускает этот конструктор при подготовке
управляемых служб, до обратных вызовов загружаемых объектов.

В `JunkPile.UpdateVisualState` заполненная куча создаёт эффект
`ep2JunkPileTwinkleSmall` и привязывает его к слоту `_FX_0_junk`
перед вызовом `Start`. Без зарегистрированного конструктора
`Sims3.SimIFace.VisualEffect.Create` возвращает null, и штатный
вызов `ParentTo` останавливает загрузку.

| Метод | Сигнатура |
| --- | --- |

## Назначение

## Поведение

## Статус
