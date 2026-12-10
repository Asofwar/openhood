# ScriptCore.DeviceConfig

| Метод | Сигнатура |
| --- | --- |
| DeviceConfig_GetResolutionList | uint64[]() |
| DeviceConfig_GetCurrentResolution | void(uint32&amp;, uint32&amp;, uint32&amp;, bool&amp;) |
| DeviceConfig_GetErrorCode | uint32() |
| DeviceConfig_GetErrorLine | int32() |
| DeviceConfig_IsCardRecognized | bool() |
| DeviceConfig_IsCardSupported | bool() |
| DeviceConfig_IsMac | bool() |
| DeviceConfig_IsDriverOld | bool() |
| DeviceConfig_IsAASupported | bool() |
| DeviceConfig_IsNewConfiguration | bool() |
| DeviceConfig_GetProcessorLevel | int32() |
| DeviceConfig_GetVideoCardLevel | int32() |
| DeviceConfig_GetOption | bool(string, uint32&amp;) |
| DeviceConfig_GetOptionDefault | bool(string, uint32&amp;) |
| DeviceConfig_SetOption | bool(string, uint32) |
| DeviceConfig_GetProperty | int32(string, int32) |
| DeviceConfig_SetProperty | void(string, int32) |
| DeviceConfig_ApplyOptions | void() |
| DeviceConfig_SaveOptions | void() |
| DeviceConfig_AuthenticateDisc | int32() |
| DeviceConfig_IsRegistryTelemetryEnabled | bool() |
| DeviceConfig_EnableRegistryTelemetry | void(bool) |

## Назначение

## Поведение

### Чтение параметра (`DeviceConfig_GetOption`)

Конфигурация устройства знает параметры, объявленные строками `option <Имя>` в `Game/Bin/GraphicsRules.sgr`. Имя сравнивается с учётом регистра. Для объявленного параметра метод записывает значение в выходной аргумент и возвращает истину, для необъявленного возвращает ложь и не трогает аргумент.

Текущее значение хранится в разделе `[options]` файла `Options.ini` профиля под тем же именем в нижнем регистре. OpenHood читает это значение (ключ сравнивается без учёта регистра, отрицательное число записывается как его 32-битное представление). Если значения нет, оно повторяется или не является целым числом, исходное значение пришлось бы вычислять по правилам `setOption` из `GraphicsRules.sgr` с учётом видеокарты; это не моделируется, вызов возвращает ложь и попадает в счётчик нереализованных.

## Статус
