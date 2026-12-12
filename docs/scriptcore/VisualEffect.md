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

## Статус

## Параметры эффекта

`Swarm_SetEffectColor` (`0x777190`) и `Swarm_SetEffectColorScale` (`0x7771E0`)
в TS3W 1.67.2 вызывают общую функцию `0x776ED0`. Ей передаются GUID, номер
параметра (7 — цвет, 6 — масштаб цвета), три `f32` и их количество. Функция
ищет объект и его компонент эффекта и отправляет компоненту сообщение
`E73A6138` с параметром (`0x945A50`). При найденном компоненте результат
`true`, без объекта или компонента — `false`. OpenHood записывает масштаб
цвета в эффект, созданный `Swarm_CreateVisualEffect`. Отрисовка частиц пока
не учитывает это значение.
