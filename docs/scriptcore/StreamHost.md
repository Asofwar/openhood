# ScriptCore.StreamHost

| Метод | Сигнатура |
| --- | --- |
| StreamHost_WriteInt | int32(uint32, int32, int32) |
| StreamHost_WriteInt64 | int32(uint32, int64) |
| StreamHost_WriteFloat | int32(uint32, float32) |
| StreamHost_WriteDouble | int32(uint32, float64) |
| StreamHost_WriteDecimal | int32(uint32, System.Decimal) |
| StreamHost_WriteByteArray | int32(uint32, uint8[], int32, int32) |
| StreamHost_WriteCharUTF8 | int32(uint32, char) |
| StreamHost_WriteCharArrayUTF8 | int32(uint32, char[], int32, int32) |
| StreamHost_WriteStringUTF8 | int32(uint32, string) |
| StreamHost_ReadInt | int32(uint32, int32, int32&amp;) |
| StreamHost_ReadInt64 | int32(uint32, int64&amp;) |
| StreamHost_ReadFloat | int32(uint32, float32&amp;) |
| StreamHost_ReadDouble | int32(uint32, float64&amp;) |
| StreamHost_ReadDecimal | int32(uint32, System.Decimal&amp;) |
| StreamHost_ReadCharUTF8 | int32(uint32, char&amp;) |
| StreamHost_ReadStringUTF8 | int32(uint32, string&amp;) |
| StreamHost_ReadByteArray | int32(uint32, uint8[], int32, int32) |
| StreamHost_ReadCharArrayUTF8 | int32(uint32, char[], int32, int32) |
| StreamHost_Create | uint32() |
| StreamHost_CreateFromBuffer | uint32(uint8[]) |
| StreamHost_Close | void(uint32) |
| StreamHost_Flush | void(uint32) |
| StreamHost_GetSize | int32(uint32) |
| StreamHost_GetPosition | int32(uint32) |
| StreamHost_SetPosition | int32(uint32, int32, int32) |
| StreamHost_CopyStream | int32(uint32, uint32) |
| StreamHost_ToArray | uint8[](uint32) |

## Назначение

Передаёт управляемому сериализатору поток байтов по нативному дескриптору.
В проверке `LoadGame_Impl` дескриптор читает распакованный `OBJS` с позиции
ноль. Части потока доступны до завершения или ошибки управляемого вызова.

## Поведение

- `ReadInt` принимает ширину в байтах. Штатный адаптер запрашивает 1, 2
  или 4 байта. Позиция и размер возвращаются напрямую.
- `SetPosition` принимает смещение и начало отсчёта: 0 от начала,
  1 от текущей позиции и 2 от конца. Успешная установка возвращает ноль.
- `ReadStringUTF8` читает длину в байтах младшими семибитными группами
  вперёд. Затем читает UTF-8 и записывает результат через выходной
  `BSTR`. `ReadCharUTF8` выдаёт одно значение UTF-16.
- Отрицательный результат сообщает об ошибке чтения, закрытом
  дескрипторе, ошибке потока или недопустимом аргументе. Повторное
  закрытие не изменяет другой открытый поток.

## Изменяемые потоки

`Create` создаёт пустой расширяемый поток. `CreateFromBuffer` копирует
массив, оставляет позицию в начале и фиксирует длину. Несколько потоков
могут существовать вместе с дескриптором загрузки графа объектов.
Каждый закрывается независимо. Старшая часть дескриптора потока равна
`0x60`.

Запись в фиксированный буфер доходит до его конца, затем сообщает
ошибку `-3`, если оставались байты. Переход за конец ограничивает
позицию концом и тоже сообщает `-3`. В расширяемом потоке переход
вперёд резервирует память. Видимая длина увеличивается только при записи.
OpenHood обнуляет промежуток между прежним концом и новой записью.

`CopyStream` перематывает источник, пишет в текущую позицию назначения
блоками до 4096 байт и не восстанавливает позиции. `ToArray` возвращает
копию всех байтов и оставляет позицию в конце, в том числе после чтения
части потока до вызова. Нулевой размер даёт пустой массив.

`ReadByteArray` возвращает число прочитанных байтов. `WriteByteArray`
принимает только положительную длину. Адаптер удерживает исходную память
массива на время вызова. `Decimal` передаётся без пересчёта значения.
В потоке идут три слова мантиссы от младшего к старшему и слово флагов.

## Статус

Исходная проверка загрузки охватывала чтение чисел, переходы, строки
и закрытие. Обработчики изменяемых потоков, массивов байтов и десятичных
значений в WIP ожидают общего прогона.
[Правила выделения BSTR](https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-sysallocstringlen)
