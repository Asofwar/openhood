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
при чтении таблицы полей сима не находит закрытое поле базового
`Sims3.Gameplay.Abstracts.GameObject.mObjComponents` на современной Mono.
Прослойка дополняет исходный поиск только для этого поля, включая
сохранение результата штатного поиска по старому имени. Значение поля
по-прежнему читает и присваивает сам `PersistReader`.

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
