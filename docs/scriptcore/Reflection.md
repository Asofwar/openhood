# ScriptCore.Reflection

| Метод | Сигнатура |
| --- | --- |
| Reflection_GetTypeClassification | uint32(System.Type) |
| Reflection_IsTypeAssignableFrom | bool(System.Type, System.Type) |

## Назначение

Классификация типов и проверка совместимости при чтении графа `OBJS`.

## Поведение

OpenHood перенаправляет два `InternalCall` из `ScriptCore.Reflection`
в методы с теми же сигнатурами в `Sims3.SimIFace.ReflectionShared`.
Методы взяты из установленной сборки. Публичный адаптер `ScriptCore`
уже обращается к этой управляемой реализации. Перенаправление находится
в прослойке загрузчика и применяется в памяти.

TS3W не создаёт `ScriptCore.Reflection` при запуске. Ключ `Reflection` никто
не читает: `Sims3.SimIFace.Reflection` обращается к `ReflectionShared` прямо.
OpenHood его тоже не создаёт.

## Статус

На локальной сборке Steam 1.67.2.024037 начальный сбой в
`PersistedClass.Read` устранён. Читатель продолжил чтение и дошёл
до нативных импортов сериализатора. Совпадение классификации всех
типов с исходным нативным вызовом отдельно не проверялось.
