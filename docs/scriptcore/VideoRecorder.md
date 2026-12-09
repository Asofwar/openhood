# ScriptCore.VideoRecorder

| Метод | Сигнатура |
| --- | --- |
| VideoRecorder_GetStatus | uint32() |
| VideoRecorder_Pause | void() |
| VideoRecorder_Start | void() |
| VideoRecorder_Stop | void() |
| VideoRecorder_TakeSnapshot | void() |
| VideoRecorder_TakeSnapshotWithUI | void() |
| VideoRecorder_GetSettings | int32[]() |
| VideoRecorder_SetSettings | void(uint32[]) |
| VideoRecorder_SetFileName | void(string) |
| VideoRecorder_SetSnapshotFileName | void(string) |
| VideoRecorder_GetLastPath | string() |
| VideoRecorder_GetLastSnapshotPath | string() |
| VideoRecorder_GetLastVideoKey | Sims3.SimIFace.ResourceKey() |

## Назначение

## Поведение

## Статус

Запись в офлайн-хосте не запускается. Нулевой результат `GetStatus` соответствует `VideoRecording.Status.Stopped` по метаданным `SimIFace.dll` версии Steam 1.67.2.

`GetSettings` остаётся открытым контрактом совместимости. Оригинальный потребитель читает восемь полей из возвращённого `SAFEARRAY(VT_I4)` без проверки на `null`. Для подключения настроек нужна проверка возврата массива на используемой Mono.
