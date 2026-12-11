# ParserFunctions.ParseBool

Источник: локальный анализ `Sims3GameplaySystems.dll` и `mscorlib.dll` из `simcore.package` версии 1.67.2. Описание своими словами. Замена: `ParserReplacements.ParseBool`, id `parse-bool`.

## Идентичность

`Sims3GameplaySystems`, `Sims3.Gameplay.Utilities.ParserFunctions`, `public static bool ParseBool(string entry)`.

## Назначение

Разбор логического значения из строки тюнинга (`XmlDbRow.GetBool` и прямые вызовы). При неудаче `false`.

## Семантика `Boolean.TryParse` в библиотеке игры

1. `null` — `false`.
2. Строка обрезается с обеих сторон по фиксированному набору из 25 символов: U+0009–U+000D, U+0020, U+0085, U+00A0, U+1680, U+2000–U+200A, U+200B, U+2028, U+2029, U+3000, U+FEFF. Набор не совпадает с `char.IsWhiteSpace`: U+200B и U+FEFF обрезаются, U+180E, U+202F и U+205F нет.
3. `true`, только если остаток равен `true` без учёта регистра. Всё остальное, включая `"1"` и `"False"`, даёт `false`.

Mono 6.12 дополнительно отбрасывает завершающие `\0`: `"true\0"` в игре даёт `false`, в Mono 6.12 `true`.

## Замена

Находит границы без символов набора, проверяет длину 4 и сравнивает буквы без учёта регистра ASCII-преобразованием. Аллокаций нет.

## Крайние случаи для тестов

`null`, `""`, `"   "`, `"true"`, `"True"`, `"TRUE"`, `"tRuE"`, `"  true  "`, табуляция и перевод строки по краям, U+00A0, U+FEFF, U+200B перед `true` (true); U+202F, U+180E перед `true`, `true` с завершающим `\0` (false); `"false"`, `"1"`, `"0"`, `"yes"`, `"truee"`, `"tru"`, `"t r u e"`, `tru` с кириллической «е», U+0130 (false).

## Частота

Профиль запуска Sunset Valley: 57 606 вызовов, 11,2 мс собственного времени.
