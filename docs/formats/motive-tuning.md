# Числовые параметры Motives XML

Ресурс `_XML` с ключом `0333406C:00000000:08CB212AFA111A92` встречается в `GameplayData.package`. XML хранится как текст UTF-8, а числовые поля представлены атрибутами элемента `Tuning` внутри `Motive`.

Поддерживаются `Energy` и `Fun` с `ageSpecificity="All"` и `traitSpecificity="Unknown"`. Наличие атрибута `speciesSpecificity` или `codeVersions` исключает запись из общего профиля. Парсер читает конечные числа из `initialMin`, `initialMax` и `decayValue`. Пропущенное или повреждённое число возвращается как отсутствующее значение. Повтор общего профиля считается неоднозначным документом.

Парсер работает над полученными байтами, ограничивает размер и глубину и отклоняет объявления DTD. Проверка локальной установки читает запрошенный ключ через VFS. На проверенной установке обнаружены две общие записи и шесть числовых полей.

## Источники

- [Mod The Sims. Список типов ресурсов DBPF](https://modthesims.info/wiki.php?title=Sims_3%3APackedFileTypes)
- [Mod The Sims. Ключ ресурса Motives и пример квалификаторов](https://modthesims.info/t/487622)
- [Pandemonic Art. Структура Motive и назначение числовых полей](https://pandemonium91.wixsite.com/pandemonic-art/ts3tut-editmotives)
