# ScriptCore.UserToolUtils

Для категории Object (4) `GetProductImpl` принимает instance, group и type ключа.
Возвращаемое значение служит дескриптором `BuildBuyProduct` с тегом 0x45 в старшем
байте. При отсутствии продукта метод возвращает ноль. Для OBJD и OBJK сначала
проверяется точный ключ. При отсутствии совпадения и нулевых старших четырёх битах группы
повторный поиск переключает бит `0x08000000` группы. Ключ каталога окна из
первого вызова InitObjects в сохранении Aurora Skies — `319E4F1D:00000000:0000000000000418`.
При первом поиске по OBJK OpenHood индексирует ссылки `model_link` из доступных
OBJD подключённого каталога. Для `InsectSpawner5` ключ
`02DC343F:00000000:0000000000000D10` разрешается в `319E4F1D:00000000:0000000000000D10`.
Когда несколько OBJD ссылаются на один OBJK, побеждает последний OBJD в штатном
порядке сортировки по младшему и старшему словам instance, group и type.
Операция 0 `ProductGenericImpl` записывает ключ продукта в три выходных аргумента,
операция 4 освобождает дескриптор. Остальные категории и свойства продуктов
требуют реализации.

Источники — локальные ScriptCore.dll, SimIFace.dll и TS3W.exe 1.67.2.
Адрес входа GetProductImpl — `0xCE6320`, поиск объекта — `0xC8EC50`,
нормализация группы — `0x7D7580`, обработчик операций продукта — `0xCE99E0`.
Ветка OBJK `0xC8ECDE` читает таблицу `+0xD4`. Каталог загружает OBJD
в `0xC922C0` и в `0xC91A80` индексирует каждый продукт по собственному
ключу `+0x08` и ссылке на модель `+0x88`. Сортировка в `0x4AF530` сравнивает
поля как беззнаковые 32-битные значения. Для OBJD с битом группы `0x01000000`
регистрация требует наличия метаданных ресурса модели (`0xC92379`, `0x4AFFC0`).

| Метод | Сигнатура |
| --- | --- |
| UserToolUtils_InitUserToolManagerImpl | void() |
| UserToolUtils_ShutdownUserToolManagerImpl | void() |
| UserToolUtils_ToolInputGenericImpl | void(uint32, float32, float32, int32, int32) |
| UserToolUtils_GetProductCategoryImpl | uint32(uint32, uint32) |
| UserToolUtils_UserToolGenericImpl | void(uint32, uint64, uint32, uint32, uint32) |
| UserToolUtils_SetCurrentUserToolImpl | bool(int32, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, Sims3.SimIFace.ResourceKey, string, uint32) |
| UserToolUtils_SetUserToolModeImpl | void(uint32) |
| UserToolUtils_ProductGenericImpl | string(uint32, uint32, uint32&amp;, uint64&amp;, uint32&amp;, uint32&amp;, float32&amp;) |
| UserToolUtils_FeaturedItemGenericImpl | string(uint64, uint32, uint32, uint32&amp;, uint64&amp;, uint32&amp;, uint32&amp;, float32&amp;, uint64&amp;) |
| UserToolUtils_OnCloseImpl | void() |
| UserToolUtils_FlushCommandQueues | void() |
| UserToolUtils_GetProductImpl | uint32(uint32, uint64, uint32, uint32) |
| UserToolUtils_GetProductSetImpl | uint32[](uint32, uint32) |
| UserToolUtils_GetPresetIdFromProductAndStringImpl | uint32(uint32, string, bool) |
| UserToolUtils_GetProductListImpl | uint32[](uint32) |
| UserToolUtils_GetTerrainProductListByCategoryImpl | uint32[](uint32) |
| UserToolUtils_GetWallPatternProductListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetWallPatternPresetListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetFloorPatternProductListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetFloorPatternPresetListByTypeImpl | uint32[](uint32) |
| UserToolUtils_GetDeckProductListByTypeImpl | uint32[](uint32, int32) |
| UserToolUtils_GetRoofProductListImpl | uint32[](bool) |
| UserToolUtils_GetCollectionListImpl | string() |
| UserToolUtils_GetCollectionPresetListImpl | uint32[](uint64) |
| UserToolUtils_CreateNewCollectionImpl | uint64(string, uint32, uint64, uint32, uint32) |
| UserToolUtils_ModifyCollectionInfoImpl | bool(uint64, string, uint32, uint64, uint32, uint32) |
| UserToolUtils_DeleteCollectionImpl | void(uint64) |
| UserToolUtils_UpdateItemInCollectionImpl | void(bool, uint64, uint64, uint32, uint32, uint32) |
| UserToolUtils_SetCollectionOrderImpl | void(uint64[]) |
| UserToolUtils_SetItemOrderInCollectionImpl | void(uint64, uint8[], uint32[]) |
| UserToolUtils_IsBlueprintOnLotImpl | bool() |
| UserToolUtils_DeleteBlueprintsOnLotImpl | void() |
| UserToolUtils_GetObjectProductListFilteredImpl | uint32[](uint32, uint32, uint64, uint64, uint64, uint64, uint32, uint32) |
| UserToolUtils_GetFeaturedItemsListImpl | uint64[](uint32) |
| UserToolUtils_GetFeaturedMainMenuItemsListImpl | uint64[]() |
| UserToolUtils_GetTNSFeatureItemImpl | uint64[]() |
| UserToolUtils_GetTNSListFeatureItemsImpl | uint64[]() |
| UserToolUtils_GetFeaturedItemsListFilteredImpl | uint64[](uint32, uint32, uint64, uint64, uint64, uint64, uint32, uint32) |
| UserToolUtils_GetFeaturedCASItemsListFilteredImpl | uint64[](uint32, uint32, uint32, uint32, bool) |
| UserToolUtils_TryBuyingStoreFeaturedItemImpl | void(uint64) |
| UserToolUtils_MainMenuFeaturedSetUpdateImpl | void(uint64) |
| UserToolUtils_IncViewCountStoreFeaturedItemImpl | void(uint64) |
| UserToolUtils_SaveViewCountStoreFeaturedItemImpl | void() |
| UserToolUtils_ShouldShowFeaturedItemTNSImpl | bool() |
| UserToolUtils_ShouldShowSingleFeaturedItemTNSFirstImpl | bool() |
| UserToolUtils_GetSimPointBalanceImpl | uint32() |
| UserToolUtils_ForwardUserToolMouseEventImpl | void(uint32, float32, float32, uint32, uint32) |
| UserToolUtils_ForwardUserToolTriggerEventImpl | void(uint32, uint32) |
| UserToolUtils_SetBuildBuyGenericCallbackImpl | void(System.Delegate) |
| UserToolUtils_IsCatalogLoadedImpl | bool() |
| UserToolUtils_SetBuildModePriceScaleImpl | void(float32) |
| UserToolUtils_GetBuildModePriceScaleImpl | float32() |
| UserToolUtils_SetBuyModePriceScaleImpl | void(float32) |
| UserToolUtils_GetBuyModePriceScaleImpl | float32() |
| UserToolUtils_SetElectronicsPriceScaleImpl | void(float32) |
| UserToolUtils_GetElectronicsPriceScaleImpl | float32() |
| UserToolUtils_CheckObjectPlacementImpl | bool(uint32, uint32) |
| UserToolUtils_GetObjectProductPresetIdListImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_GetPresetStringImpl | string(uint32, uint64, uint32) |
| UserToolUtils_GetMoodletIconInfoImpl | bool(uint32, uint64, uint32, uint32&amp;, uint32&amp;) |
| UserToolUtils_GetMoodletEffectTextIdsImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_GetMoodletEffectTextValuesImpl | uint32[](uint32, uint64, uint32) |
| UserToolUtils_CheckDeleteObjectImpl | string(uint64) |
| UserToolUtils_TerrainSculptToolActiveImpl | bool() |
| UserToolUtils_TerrainPaintToolActiveImpl | bool() |
| UserToolUtils_IsUserToolBusyImpl | bool() |

## Назначение

## Поведение

## Статус
