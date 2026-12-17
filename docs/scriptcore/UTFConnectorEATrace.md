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
В штатном запуске 1.67.2 регистрируется обычный `EATrace`. Вызовы читают
общий объект диагностики один раз при инициализации. Альтернативному
поставщику потребовалась бы явная регистрация до этого чтения.
В установленном издании Steam отдельной библиотеки `UTFConnector.dll`
нет. Совпадение типов установлено по локальным объявлениям. Фактическое
поведение отдельной библиотеки не проверялось.
