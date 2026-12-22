# ScriptCore.EATrace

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

## Поведение в Steam 1.67.2

При вызове через Sims3Common проверка `EATrace_ShouldLogImpl` возвращает
ложь. Остальные семь методов этой таблицы возвращают целочисленный ноль.
Они не читают переданные строки, не записывают сообщения и не вызывают
окно подтверждения. Значение входного условия на ответ не влияет.

Источник — локальный анализ регистрации ScriptCore и всех восьми точек
входа в установленной Steam 1.67.2. Результат относится только к этой
версии и библиотеке. Отдельные импорты UTFConnector не использовались
для вывода о поведении Sims3Common.

Конструктор публикует службу под ключом `EATrace`. Обёртка проверяет ссылку,
а её `ShouldLog` всегда отвечает «нет», поэтому отсутствие службы на игру не
влияло.
