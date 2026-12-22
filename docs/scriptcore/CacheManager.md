# ScriptCore.CacheManager

| Метод | Сигнатура |
| --- | --- |
| CacheManager_IsCachingAllowed | bool(string) |
| CacheManager_ReadCachedData | bool(string, uint8[]&amp;) |
| CacheManager_ReadCachedDataAsStream | uint32(string) |
| CacheManager_WriteCachedData | void(string, uint8[], uint32) |
| CacheManager_WriteCachedDataFromStream | void(string, uint32) |
| CacheManager_ClearCache | void() |
| CacheManager_ReadDatabaseChecksum | bool(string, uint64&amp;, uint64&amp;, int32&amp;) |

## Назначение

Сценарии сохраняют разобранные настройки в `scriptCache.package`, чтобы не читать их при каждом запуске.

## Поведение

`CacheManager_IsCachingAllowed` находит базу с контрольной суммой (тип `0x82B43584`, имя `GameplayData`) и разрешает кэш, только если эта база выигрывает каждый свой ключ. Один мод, который заменяет хотя бы одну настройку из `GameplayData.package`, запрещает кэш. Управляемая сторона в этом случае вызывает `CacheManager_ClearCache` и дальше кэш не использует. То же происходит, когда изменилась подпись: число сборок, сумма их хэшей, контрольная сумма, размер и число записей `GameplayData`.

Поэтому старые настройки не переживают мод, который их заменяет, ни при установке, ни при удалении. Мод, который только добавляет новые ключи, подпись не меняет: ни оригинал, ни OpenHood его не замечают. В профиле P01 моды заменяют 31 ключ `GameplayData.package`, кэш там всегда запрещён.

## Статус

Реализовано в `crates/scriptcore/src/database_cache.rs`.
