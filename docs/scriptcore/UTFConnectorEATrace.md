# ScriptCore.UTFConnectorEATrace

| Метод | Сигнатура |
| --- | --- |
| EATrace_ShouldLogImpl | bool(int32, string) |
| EATrace_LogImpl | int32(int32, string, string, string, int32, string) |
| EATrace_TraceImpl | int32(string, string, int32, string) |
| EATrace_WarnImpl | int32(bool, string, string, int32, string) |
| EATrace_NotifyImpl | int32(bool, string, string, int32, string) |
| EATrace_AssertImpl | int32(bool, string, string, int32, string) |
| EATrace_VerifyImpl | int32(bool, string, string, int32, string) |
| EATrace_FailImpl | int32(string, string, int32, string) |

## Назначение

Альтернативные импорты диагностики для `UTFConnector.dll`.

## Поведение

В локальной установке Steam 1.67.2 у восьми объявлений совпадают имена и
типы аргументов и результатов с [EATrace](EATrace.md). OpenHood применяет
к ним тот же контракт обычной сборки. Запрос разрешения журнала возвращает
ложь, остальные методы возвращают целочисленный ноль. Содержимое строк
не считывается и не передаётся в журнал вызовов Sims3Common.

## Статус

Проверяются сборка, модуль, класс, имя и полная сигнатура метода.
Совпадение сигнатур установлено по локальным объявлениям. Равенство
поведения с отдельной диагностической библиотекой остаётся предположением.
