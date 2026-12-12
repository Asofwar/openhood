# ScriptCore.LocalizedStringService

| Метод | Сигнатура |
| --- | --- |
| LocalizedStringService_GetLocalizedStringByUInt64 | string(uint64) |
| LocalizedStringService_GetLocalizedStringByString | string(string) |
| LocalizedStringService_GetLocale | string() |
| LocalizedStringService_GetLocalizedLogoSuffix | string() |
| LocalizedStringService_GetLocalizedLogoSuffixEP | string() |

## Назначение

Служба локализованных строк хранит текущую локаль и по ней выбирает
суффикс логотипа, из которого экран загрузки собирает ключ PNG
`logo_small_<суффикс>`.

## Поведение

Смещения приведены как VA локальной Steam 1.67.2.024037.

Установка локали `0x59C430` берёт строку локали (при `null` это
`en-us`), переводит в нижний регистр каждую единицу UTF-16 не больше
`0xFF` через CRT `tolower` и копирует в поле службы `+0x28` не больше
пяти единиц с завершающим нулём. OpenHood берёт исходную строку из
`game_locale::configured` (`OPENHOOD_LOCALE`, затем значение `Locale`
установщика, затем `en-US`) и меняет регистр только у букв ASCII.

`GetLocale` (`0x59C890`) возвращает поле `+0x28` управляемой строкой.
`GetLocalizedLogoSuffix` (`0x59B390`) и `GetLocalizedLogoSuffixEP`
(`0x59B860`) точно (с учётом регистра) сравнивают это поле со
списком локалей. Если служба не создана, все три метода возвращают
`null`.

| Локаль | Базовая игра | Дополнения (`EP`) |
| --- | --- | --- |
| `zh-cn`, `zh-sg` | `zh_cn` | `zh_cn` |
| `zh-hk`, `zh-tw` | `zh_tw` | `zh_tw` |
| `ja-jp` | `ja_jp` | `ja_jp` |
| `th-th` | `th_th` | `th_th` |
| `nl-nl`, `nl-be` | `nl_nl` | `nl_nl` |
| `de-de`, `de-at`, `de-ch` | `de_de` | `de_de` |
| `fr-fr`, `fr-be`, `fr-ca`, `fr-ch` | `fr_fr` | `fr_fr` |
| `es-es` | `es_es` | `es_es` |
| `pt-pt` | `pt_br` | `pt_pt` |
| `pt-br` | `en_us` | `pt_br` |
| `es-mx` | `en_us` | `es_mx` |
| `it-it`, `it-ch` | `en_us` | `it_it` |
| `sv-se`, `sv-fi` | `en_us` | `sv_se` |
| `da-dk`, `no-no`, `fi-fi`, `hu-hu`, `cs-cz`, `el-gr`, `ko-kr`, `ru-ru`, `pl-pl` | `en_us` | та же локаль через `_` |
| `en-*`, `is-is`, `ro-ro` и прочие | `en_us` | `en_us` |

Экран загрузки `LoadingScreenController.GetLocalizedLogoKey` сразу
вызывает `Equals` у результата `GetLocalizedLogoSuffixEP`, поэтому
`null` от заглушки давал `NullReferenceException` в `Init` при каждом
прикреплении экрана загрузки.

### Таблицы строк

`TS3W` регистрирует модуль `LocalizedStringService` (`0x743880`) вместе с
`NameGuidMapService` и другими модулями, и управляемый конструктор
публикует службу в AppDomain под этим именем. `Sims3.UI.StringTable`
читает её в статическом конструкторе. Без службы все методы
`StringTable` возвращают пустую строку или `null`. Хост OpenHood создаёт
службу перед `NameGuidMapService`.

Загрузка таблиц (`0x59BDE0`) перечисляет ключи STBL (`0x220557DA`) через
слот `0x20` менеджера ресурсов (`0x4B1AE0`). Без отбора повторов он
обходит пакеты в порядке поиска ресурса (`0x4AFFC0`): от пакета высшего
приоритета вниз, внутри пакета в порядке индекса. Таблица берётся в
список, если старший байт её экземпляра равен номеру локали службы в
таблице `0x1152D30`:

`en-us` 0, `zh-cn` 1, `zh-tw` 2, `cs-cz` 3, `da-dk` 4, `nl-nl` 5,
`fi-fi` 6, `fr-fr` 7, `de-de` 8, `el-gr` 9, `hu-hu` 10, `it-it` 11,
`ja-jp` 12, `ko-kr` 13, `no-no` 14, `pl-pl` 15, `pt-pt` 16, `pt-br` 17,
`ru-ru` 18, `es-es` 19, `es-mx` 20, `sv-se` 21, `th-th` 22.

Локаль вне списка получает номер 0. Затем в конец списка идут таблицы
резервной локали (`0x59AC00`): `es-es` для `es-mx`, `en-us` для `zh-cn`,
`zh-tw`, `ja-jp` и `ko-kr`. У остальных локалей резервная совпадает с
основной, и второй проход ничего не добавляет. Каждая таблица читается по
своему ключу, то есть из выигравшего пакета. Поэтому повтор ключа в
пакете ниже не меняет ответа, и OpenHood проходит только выигравшие
ключи в том же порядке (`Vfs::type_by_precedence`). Таблица, которую не
удалось прочитать, остаётся в списке пустой.

`GetLocalizedStringByUInt64` (`0x743790` → `0x59C5B0`) обходит таблицы по
порядку и берёт первую непустую строку ключа. Если строка найдена не в
первой таблице и локаль службы не `ja-jp`, каждый знак `©` (U+00A9)
заменяется на `(C)`. Если строки нет, метод возвращает пустую строку, а не
`null`. `GetLocalizedStringByString` (`0x7437E0`) хэширует имя
(`0x7CFE40` → `0x4AEB90`) по FNV-1 64: для каждой единицы UTF-16
`h = h * 0x100000001B3 ^ towlower(unit)` от `0xCBF29CE484222325`. CRT
`towlower` в локали C меняет только `A`-`Z`. Затем он ищет ключ так же,
как `GetLocalizedStringByUInt64`. Для имени `null` OpenHood хэширует
пустую строку.

Управляемые объявления этих пяти методов возвращают строку через
`ScriptCore.StringFromVariantMarshaler`, управляемая часть которого всегда
даёт `null`. Как и для `GameUtils_GetCommandLineSwitch`, OpenHood при
загрузке `ScriptCore` в памяти меняет маршалинг результата на `LPWStr` и
возвращает буфер, выделенный `CoTaskMemAlloc`, который освобождает Mono.

## Статус

`GetLocalizedStringByUInt64`, `GetLocalizedStringByString`, `GetLocale`,
`GetLocalizedLogoSuffix` и `GetLocalizedLogoSuffixEP` реализованы в `crates/scriptcore/src/game_locale.rs`.
