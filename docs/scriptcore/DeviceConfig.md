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

### Произвольное свойство (`DeviceConfig_GetProperty`)

Входом служат имя свойства в UTF-16 и запасное значение `int32`. Для
чтения достаточно ключа в разделе `[options]` профиля. Объявление в
`GraphicsRules.sgr` не требуется. Регистр имени раздела и ключа не
учитывается. При отсутствии профиля, имени или ключа возвращается запасное
значение. У найденного значения берётся целое со знаком в начале строки
после пробелов (`_wtol`). Остаток строки не участвует в разборе. Если
цифр нет, результат равен нулю, даже если запасное значение другое.
При повторе ключа используется последнее значение.
Чтение не меняет профиль.

Источник — локальный анализ ScriptCore.dll и TS3W.exe версии 1.67.2.

### Уровень процессора (`DeviceConfig_GetProcessorLevel`)

В TS3W обработчик `DeviceConfig_GetProcessorLevel` преобразует значение
переменной `cpuLevel` (`+0x138`) в целое функцией `atol` и возвращает
результат. При запуске игры система конфигурации описывает оборудование
и вычисляет `cpuLevel` по правилам `GraphicsRules.sgr`. Для расчёта
уровня процессора используются следующие переменные.

| Переменная | Источник в TS3W | OpenHood |
| --- | --- | --- |
| `cpu` | строка производителя CPUID 0 | то же |
| `cpuSpeed` | значение `~MHz` ключа `HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0`, если оно больше 0 | то же, без значения вызов считается нереализованным |
| `cpuCount` | `dwNumberOfProcessors` из `GetSystemInfo` 32-битного процесса | то же, не больше 32 |
| `cpuFamily`, `cpuModel` | базовые семейство и модель CPUID 1 | то же |
| `osMajorVersion` | `GetVersionExA`; без манифеста совместимости Windows 8 и новее отвечают 6 | 6 |
| `forcedCpuLevel` | `"0"`, пока уровень не задан отладочной командой | `"0"` |

TS3W может заменить `cpuCount` числом ядер из перебора APIC. OpenHood этот перебор не повторяет. Правила проверяют только `cpuCount >= 2`, поэтому ответ может разойтись лишь на одноядерном процессоре с Hyper-Threading.

OpenHood выполняет правила целиком. Учитываются присваивания `set`, `seti`, `setb` и условия `if`, `elseif`, `else`, `endif`. Выражения поддерживают `$имя`, `${имя}`, строки с подстановкой `${имя}`, целые и дробные числа, `0x`, `+ - * /`, сравнения, `and`, `or`, `not`. Из функций — `round`, `match` (`*` и `?`, с учётом регистра) и `versionLessThan` (её ответ неизвестен). Остальные операторы ничего не присваивают и пропускаются. Значение переменной, которой нет в описании машины, неизвестно; это касается всего, что выставляет база видеокарт `GraphicsCards.sgr`. Неизвестно и всё, что присвоено под условием, зависящим от неизвестного. Если `cpuLevel` неизвестен или описания машины нет, вызов записывается как нереализованный и возвращает 0. Ответ вычисляется один раз за запуск.

Проверка: на машине P01 игра записала в `DeviceConfig.log` строки `CPU: 4 … CPU Speed: 3187` и `Adjusted CPU: 3850 … Cores: 32`. Установленные правила с теми же входами дают `adjustedCPU = 3850` и `cpuLevel = 4`. `~MHz` этой машины равен 3187.

## Статус
