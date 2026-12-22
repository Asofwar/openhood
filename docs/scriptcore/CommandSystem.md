# ScriptCore.CommandSystem

| Метод | Сигнатура |
| --- | --- |
| Command_RegisterCommandImpl | bool(string, string, System.Delegate, bool) |
| Command_UnregisterCommandImpl | void(string) |
| Command_ExecuteCommandStringImpl | bool(string) |
| Command_GetCommandListImpl | string() |
| Command_GetCommandHelpImpl | string(string) |

## Назначение

Реестр хранит имена, справку и управляемые обработчики команд.
Выполнение ставится в очередь до начала прохода симулятора.

Конструктор публикует службу под ключом `CommandSystem`. Команды
регистрируют `Commands`, `BinModel` и контроллеры интерфейса. Обёртка
проверяет ссылку: без службы регистрация и выполнение молча не
срабатывают, и чит-коды недоступны. OpenHood создаёт службу до
конструктора `Gameflow`.

## Поведение

У исходного экспорта регистрации обе строки передаются как `LPWStr`.
Параметр делегата имеет тип `Interface` в метаданных `ScriptCore.dll`.
Мост разрешает заимствованный COM-интерфейс на время регистрации,
сохраняет сам делегат и освобождает временный корень до возврата.
Удаление команды снимает её регистрацию. Скрытая команда остаётся
доступна для запроса справки по имени.

Возвращаемое значение списка и справки для исходных имён Win64
совместимо с `StringFromVariantMarshaler`. Получатель читает `VARIANT`
с `BSTR`, вызывает `VariantClear` и освобождает внешний блок через
`Marshal.FreeHGlobal`. Псевдонимы Mono получают `LPWStr`, выделенную
через `CoTaskMemAlloc`.

## Статус

Сценарий `OriginalScriptImports.Tests.cs` использует исходные имена,
освобождает временную ссылку COM до выполнения команды и проверяет
справку и список, включая символы за пределами ASCII.
