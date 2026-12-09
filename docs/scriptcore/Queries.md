# ScriptCore.Queries

| Метод | Сигнатура |
| --- | --- |
| Query_CountObjects | uint32(System.Type) |
| Query_CountObjectsOnLot | uint32(System.Type, uint64, int32) |
| Query_CountObjectsInRange | uint32(System.Type, Sims3.SimIFace.Vector3, float32) |
| Query_CountGlobalObjects | uint32(System.Type) |
| Query_GetObjects | System.Array(System.Type) |
| Query_GetObjectsOnLot | System.Array(System.Type, uint64, int32) |
| Query_GetObjectsInRange | System.Array(System.Type, Sims3.SimIFace.Vector3, float32) |
| Query_GetGlobalObjects | System.Array(System.Type) |
| Query_GetSimsOverlappingFootprint | System.Array(System.Type, uint64, uint32, float32) |
| Query_GetObjectsOverlappingObject | System.Array(System.Type, uint64) |

## Назначение

Штатный фасад `Sims3.SimIFace.Queries` получает экземпляр
`ScriptCore.Queries` из домена. Запрос в радиусе передаёт тип объектов,
центр в мировых координатах и радиус.

## Поведение

На Steam 1.67.2 `Query_GetObjectsInRange` проверяет пространственные
флаги кандидата. Включённую границу радиуса сравнивает с расстояниями
до позиции объекта и до точки со сдвигом высоты его нативного объекта.
По найденному GUID он получает штатный прокси и проверяет тип цели.
Результат представляет собой массив конкретного запрошенного типа.
При отрицательном радиусе или отсутствии результатов возвращается
нулевой указатель. Управляемый фасад приводит его к пустому массиву.

## Статус

В пробе сохранения Aurora Skies зарегистрированы 142 запроса
`Query_GetObjectsInRange` и один `Query_GetObjectsOnLot`. Пока
бракуется стадия активации. Для реализации нужны восстановленные
мировые позиции, высоты и пространственные флаги, а затем поиск
оригинальных прокси. Источники — локальный анализ TS3W Steam 1.67.2,
ScriptCore, SimIFace и диагностическая трасса.
