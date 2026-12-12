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

Управляемые объявления этих трёх методов возвращают строку через
`ScriptCore.StringFromVariantMarshaler`, управляемая часть которого всегда
даёт `null`. Как и для `GameUtils_GetCommandLineSwitch`, OpenHood при
загрузке `ScriptCore` в памяти меняет маршалинг результата на `LPWStr` и
возвращает буфер, выделенный `CoTaskMemAlloc`, который освобождает Mono.

## Статус

`GetLocale`, `GetLocalizedLogoSuffix` и `GetLocalizedLogoSuffixEP`
реализованы в `crates/scriptcore/src/game_locale.rs`.
