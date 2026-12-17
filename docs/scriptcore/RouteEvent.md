# ScriptCore.RouteEvent

| Метод | Сигнатура |
| --- | --- |
| RouteEvent_CreateRouteEvent | uint32() |
| RouteEvent_DestroyRouteEvent | void(uint32) |
| RouteEvent_GetRouteEventType | uint32(uint32) |
| RouteEvent_GetRouteEventPosition | uint32(uint32, float32&amp;, float32&amp;, float32&amp;) |
| RouteEvent_GetRouteEventSource | uint32(uint32, float32&amp;, float32&amp;, float32&amp;) |
| RouteEvent_GetRouteEventDirection | uint32(uint32, float32&amp;, float32&amp;, float32&amp;) |
| RouteEvent_GetRouteEventDistanceTravelled | float32(uint32) |
| RouteEvent_GetRouteEventDistanceRemaining | float32(uint32) |
| RouteEvent_GetObjectID | uint64(uint32) |
| RouteEvent_GetData | uint32(uint32) |
| RouteEvent_GetData2 | uint32(uint32) |

## Назначение

Управляемая обёртка может принять существующий дескриптор события или
запросить новый, передав ноль. Владелец освобождает его при Dispose
либо при финализации. Вызов слушателя мира при движении передаёт поля
по значению. Он не должен заменять содержимое ранее созданной обёртки.

## Поведение

Менеджер хранит аргументы в пределах загрузки мира. Тип дескриптора
равен 0x26. Чужой или удалённый дескриптор даёт ноль при чтении,
три выходные координаты остаются нетронутыми. Для существующего
события позиция, источник и направление читаются независимо. Успешная
запись трёх координат возвращает единицу. Тип события расширяется
с 16 бит без знака. Идентификатор предмета отделён от исполнителя.

У нового события тип, оба расстояния, предмет и два поля данных
равны нулю. Конструктор 1.67.2 не задаёт начальные координаты трёх
векторов. OpenHood использует нулевые векторы до заполнения события.

## Статус

В исходниках подключены 11 импортов. Слушатель и обёртка используют
одинаковое представление аргументов. Проверка в сборке с генерацией
привязок отложена до окончания реализации нативных вызовов.
