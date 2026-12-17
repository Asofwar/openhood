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

Поведение проверено по локальной сборке TS3W Steam 1.67.2.024037.

При установке локали служба берёт строку локали (при `null` это
`en-us`), переводит в нижний регистр каждую единицу UTF-16 не больше
`0xFF` через CRT `tolower` и копирует в поле службы `+0x28` не больше
пяти единиц с завершающим нулём. OpenHood берёт исходную строку из
`game_locale::configured` (`OPENHOOD_LOCALE`, затем значение `Locale`
установщика, затем `en-US`) и меняет регистр только у букв ASCII.

`GetLocale` возвращает поле `+0x28` управляемой строкой.
`GetLocalizedLogoSuffix` и `GetLocalizedLogoSuffixEP`
сравнивают это поле с учётом регистра со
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

`TS3W` регистрирует модуль `LocalizedStringService` вместе с
`NameGuidMapService` и другими модулями, и управляемый конструктор
публикует службу в AppDomain под этим именем. `Sims3.UI.StringTable`
читает её в статическом конструкторе. Без службы все методы
`StringTable` возвращают пустую строку или `null`. Хост OpenHood создаёт
службу перед `NameGuidMapService`.

Загрузчик таблиц перечисляет ключи STBL (`0x220557DA`) через
слот `0x20` менеджера ресурсов. Без отбора повторов менеджер
обходит пакеты в порядке поиска ресурса от пакета высшего
приоритета вниз, внутри пакета в порядке индекса. Таблица берётся в
список, если старший байт её экземпляра равен номеру локали службы в
[таблице стран](EAText.md#локаль).

`en-us` 0, `zh-cn` 1, `zh-tw` 2, `cs-cz` 3, `da-dk` 4, `nl-nl` 5,
`fi-fi` 6, `fr-fr` 7, `de-de` 8, `el-gr` 9, `hu-hu` 10, `it-it` 11,
`ja-jp` 12, `ko-kr` 13, `no-no` 14, `pl-pl` 15, `pt-pt` 16, `pt-br` 17,
`ru-ru` 18, `es-es` 19, `es-mx` 20, `sv-se` 21, `th-th` 22.

Локаль вне списка получает номер 0. Затем добавляются таблицы
резервной локали. Выбирается `es-es` для `es-mx`, `en-us` для `zh-cn`,
`zh-tw`, `ja-jp` и `ko-kr`. У остальных локалей резервная совпадает с
основной, и второй проход ничего не добавляет. Каждая таблица читается по
своему ключу, то есть из выигравшего пакета. Поэтому повтор ключа в
пакете ниже не меняет ответа, и OpenHood проходит только выигравшие
ключи в том же порядке (`Vfs::type_by_precedence`). Таблица, которую не
удалось прочитать, остаётся в списке пустой.

`GetLocalizedStringByUInt64` обходит таблицы по
порядку и берёт первую непустую строку ключа. Если строка найдена не в
первой таблице и локаль службы не `ja-jp`, каждый знак `©` (U+00A9)
заменяется на `(C)`. Если строки нет, метод возвращает пустую строку, а не
`null`. `GetLocalizedStringByString` хэширует имя
по FNV-1 64. Для каждой единицы UTF-16 вычисляется
`h = h * 0x100000001B3 ^ towlower(unit)` от `0xCBF29CE484222325`. CRT
`towlower` в локали C меняет только `A`-`Z`. Затем он ищет ключ так же,
как `GetLocalizedStringByUInt64`. Для имени `null` OpenHood хэширует
пустую строку.

Управляемые объявления этих пяти методов возвращают строку через
`ScriptCore.StringFromVariantMarshaler`, управляемая часть которого всегда
даёт `null`. Как и для `GameUtils_GetCommandLineSwitch`, OpenHood при
загрузке `ScriptCore` в памяти меняет маршалинг результата на `LPWStr` и
возвращает буфер, выделенный `CoTaskMemAlloc`, который освобождает Mono.

## Импорты UI

По метаданным `UI.dll` у `Sims3.UI.LocalizedStringService` четыре импорта
`UTFConnector.dll`. В локальной сборке Steam 1.67.2.024037 получатель
`ColumnControl.Localize` использует этот сервис, когда не задана модель
локализации. Совпадение имён двух экспортов с `ScriptCore` не объединяет их
управляемые объявления. Для каждого вызова важны сборка и токен метода.

| Метод | Сигнатура | Поведение |
| --- | --- | --- |
| LocalizedStringService_GetLocalizedStringByUInt64 | string(uint64) | Читает таблицы общей службы по числовому ключу. |
| LocalizedStringService_GetLocalizedStringByString | string(string) | Вычисляет FNV-1 имени и ищет результат по числовому ключу. |
| LocalizedStringService_GetLocalizedStringByStringKey | string(string) | Разбирает шестнадцатеричный ключ ресурса и ищет его экземпляр. |
| LocalizedStringService_ChangeLocale | void(string) | Меняет текущую локаль и таблицы службы на время работы процесса. |

Как и в LAYO, ключ имеет вид `тип:группа:экземпляр`. Допустимы единое
64-битное число или две части с апострофом между ними и восемью цифрами
в младшей части, а также комментарий после пробела. Ошибка разбора даёт
`null`. Для корректного ключа без перевода результатом остаётся пустая строка.

Служба сравнивает номера языка без учёта регистра имени. При совпадении
номеров сохраняет действующий язык. При смене номера последующие запросы
строк, локали и логотипа видят новую локаль. Для `null` используется
`en-us`. Значения установщика при этом не меняются.

Строковые аргументы трёх методов имеют тип `LPWStr`. Исходный маршалер
`Sims3.UI.StringFromVariantMarshaler` читает и освобождает `VARIANT`.
Для трёх строковых результатов OpenHood заменяет его в памяти на `LPWStr`
с тем же владением буфером, что у `ScriptCore`. Исходные символы трёх
методов поиска возвращают `VARIANT` с `BSTR` в блоке, который вызывающая
сторона освобождает через `VariantClear` и `FreeHGlobal`. На результате `ChangeLocale`
есть лишний дескриптор маршалинга. В сигнатуре CLR у метода нет результата,
поэтому в манифесте и на границе с родным кодом используется `void`.

## Статус

`GetLocalizedStringByUInt64`, `GetLocalizedStringByString`, `GetLocale`,
`GetLocalizedLogoSuffix`, `GetLocalizedLogoSuffixEP` и все четыре импорта
`UI` реализованы в `crates/scriptcore/src/game_locale.rs`.
