# ScriptCore.SACS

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
