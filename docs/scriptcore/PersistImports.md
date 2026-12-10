# ScriptCore.PersistImports

| Метод | Сигнатура |
| --- | --- |
| Serializer_ReadPrimitiveArray | bool(System.Array, uint32, uint8) |
| Serializer_WritePrimitiveArray | bool(System.Array, uint32, uint8) |
| Serializer_LookupFieldOffsets | uint32(ScriptCore.PersistFastField[]) |
| Serializer_ReadFastFields | int32(object, ScriptCore.PersistFastField[], uint32) |
| Serializer_WriteFastFields | uint32(object, ScriptCore.PersistFastField[], uint32) |
| Serializer_GetAssemblyHashCode | object(System.Reflection.Assembly) |

## Назначение

## Поведение

Локальная Steam-сборка 1.67.2.024037 позволяет читателю оставить поля
на штатном поэлементном пути. Отрицательное смещение первого поля
отключает автоматическое выделение быстрого префикса. Прослойка
применяет этот выбор в месте вызова внутри `PersistedClass.Read`.
Читатель сам берёт значения из потока в исходном порядке и
присваивает их через управляемую рефлексию. Вызов для записи
сохраняется.

В Steam 1.67.2.024037 и используемом оверлее `ScriptCore.Persist.LookupField`
на современной Mono пропускает закрытые поля базовых классов. Прослойка
сначала сохраняет результат штатного поиска, включая поиск по старому
имени поля. Если он ничего не нашёл, прослойка возвращает закрытое поле
экземпляра с однозначным именем в цепочке базовых типов. Значение поля
читает и присваивает штатный `PersistReader` в порядке таблицы OBJS.

В сохранении Aurora Skies запись OBJS 9701 объекта `41D2005051873680`
содержит ссылки `mSeatingGroup` и `mInsideSeats` на записи 52246 и 52247.
Внешняя группа и внутренний массив содержат по четыре сохранённых
`PicnicTableSeat`. У всех восьми мест `Container` ссылается обратно на
тот же стол. Эти ссылки нужны в `PicnicTable.OnStartup`. При загрузке
`GameObject.Init(true)` запускает `OnLoad`, поэтому заново создавать
места через `OnCreation` не требуется.

## Статус

На сохранении исходный путь сделал 52 758 обращений к
`Serializer_ReadFastFields` и 1 912 к `Serializer_LookupFieldOffsets`.
После выбора поэлементного пути трасса не содержит ни одного такого
вызова, а управляемые поля семьи и обоих участников читаются из графа.
На сохранении Aurora Skies читатель дошёл до `EndLoadObjects`,
завершил `OnObjectGroupsPostLoad` и опубликовал активную семью и выбранного
сима через штатные прокси. До применения дополнения
`SocialNetworkingSkill.UnlockPhoneSkins` останавливал загрузку на пустом
`Inventory`. Активация игрового мира пока останавливается на
неподдержанных операциях нативного слоя.
Запись сохранений этим режимом не проверялась.
