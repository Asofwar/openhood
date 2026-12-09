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

## Статус

Проверены числа, переходы по потоку, строки и закрытие. Реализация
ограничивает чтение границами выбранного ресурса. Запись, чтение массивов
и десятичных значений ещё не подключены. Сигнатуры и порядок байтов
сверены на локальной Steam-сборке 1.67.2.024037.
[Правила выделения BSTR](https://learn.microsoft.com/en-us/windows/win32/api/oleauto/nf-oleauto-sysallocstringlen)
