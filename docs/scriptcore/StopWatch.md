# ScriptCore.StopWatch

| Метод | Сигнатура |
| --- | --- |
| StopWatch_CreateStopwatch | uint32(int32) |
| StopWatch_DestroyStopwatch | void(uint32) |
| StopWatch_StartStopwatch | void(uint32) |
| StopWatch_StopStopwatch | void(uint32) |
| StopWatch_ResetStopwatch | void(uint32) |
| StopWatch_RestartStopwatch | void(uint32) |
| StopWatch_GetElapsedTimeStopwatch | uint32(uint32) |
| StopWatch_GetElapsedTimeFloatStopwatch | float32(uint32) |
| StopWatch_SetElapsedTimeStopwatch | void(uint32, uint32) |
| StopWatch_SetElapsedTimeFloatStopwatch | void(uint32, float32) |
| StopWatch_IsRunningStopwatch | bool(uint32) |

## Назначение

Управляемые задачи используют дескриптор секундомера для отсчёта времени между обновлениями. Стиль 5 измеряет реальные секунды по монотонному счётчику. На Steam 1.67.2 функция преобразования счётчика находится по VA `0x4F30E0`.

## Поведение

- `Create(i32) -> u32` для стиля 5 создаёт остановленный секундомер с ненулевым дескриптором.
- `Start(u32)` начинает отсчёт или возобновляет накопленное время. `Stop(u32)` сохраняет накопленное время и останавливает отсчёт.
- `Reset(u32)` сбрасывает время и останавливает отсчёт. `Restart(u32)` сбрасывает время и сразу запускает секундомер.
- `GetElapsedTime(u32) -> u32` возвращает целые секунды. `GetElapsedTimeFloat(u32) -> f32` включает дробную часть. `IsRunning(u32) -> I1` показывает текущее состояние.
- `Destroy(u32)` освобождает дескриптор. Чтение неизвестного или освобождённого дескриптора возвращает нулевое значение.

## Статус

Стиль 5 подключён в S07. Проверены управление состоянием, счёт времени и освобождение дескриптора. Сеттеры времени и остальные стили пока используют трассировочные заглушки.
