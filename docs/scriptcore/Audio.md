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

## Статус
