# ScriptCore.DataFactory

| Метод | Сигнатура |
| --- | --- |
| DataFactory_GetPrototypeResourceImpl | native int(uint64, uint32, uint32) |
| DataFactory_GetDataClassResourceImpl | native int(native int) |
| DataFactory_ReleasePrototypeResourceImpl | void(native int) |
| DataFactory_ReleaseDataClassResourceImpl | void(native int) |
| DataFactory_GetDataClassNameImpl | string(native int) |
| DataFactory_GetDataClassAssemblyNameImpl | string(native int) |
| DataFactory_GetXMLStringFromPrototypeResourceImpl | string(native int) |

## Назначение

Чтение прототипа объекта и связанного с ним класса данных из установленных
пакетов.

## Поведение

Прототип имеет тип ресурса `02D6E559`, класс данных — `02D6E819`. Ключ
класса строится по имени из прототипа, по умолчанию в группе прототипа.
Загрузка возвращает дескриптор. Для чужого типа, отсутствующего или
повреждённого ресурса он нулевой. Владелец освобождает оба дескриптора
отдельно. Из прототипа читается текст XML, из класса — имя и имя сборки.

Конструктор публикует службу под ключом `DataFactory`. В сборках игры
Steam 1.67.2 обращений к `Sims3.SimIFace.DataFactory` не найдено, поэтому без
службы сеанс ничего не теряет. OpenHood создаёт её, как и TS3W.

## Статус

Реализовано в `crates/scriptcore/src/data_factory.rs`.
