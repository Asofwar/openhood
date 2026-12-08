# ScriptCore.Animation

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
