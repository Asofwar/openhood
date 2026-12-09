# ScriptCore.OnlineFeatures

| Метод | Сигнатура |
| --- | --- |
| OnlineFeaturesHost_LogTelemetryEvent | void(Sims3.SimIFace.TelemetryModuleId, Sims3.SimIFace.TelemetryGroupId, string) |
| OnlineFeaturesHost_IsPackInstalled | bool(string) |
| OnlineFeaturesHost_GetStoreManifestFile | bool() |
| OnlineFeaturesHost_StartLauncher | void(bool) |
| OnlineFeaturesHost_PostPipeMessage | bool(Sims3Launcher.S3L_ServerName, Sims3Launcher.S3L_NamedPipeMessage, string) |
| OnlineFeaturesHost_FunctionProxy | string(Sims3Launcher.S3L_FunctionProxyKey) |
| OnlineFeaturesHost_GetAvailableEntitlements | uint32(uint32) |
| OnlineFeaturesHost_GetSharingServiceStatus | uint32(uint32) |
| OnlineFeaturesHost_GetPersonaName | string() |
| OnlineFeaturesHost_GetUserID | string() |
| OnlineFeaturesHost_IsConnectedToInternet | bool() |
| OnlineFeaturesHost_CheckConnectionURL | bool(string) |
| OnlineFeaturesHost_GetCrossroadsServerURL | string() |
| OnlineFeaturesHost_GetBlazeServerURL | string() |
| OnlineFeaturesHost_IsLoggedIn | bool() |
| OnlineFeaturesHost_IsSims3ServiceUnreachable | bool() |
| OnlineFeaturesHost_GetSims3ServiceUnreachableTitle | string() |
| OnlineFeaturesHost_GetSims3ServiceUnreachableMsg | string() |
| OnlineFeaturesHost_Login | uint32(string, string, string&amp;) |
| OnlineFeaturesHost_GetCookieValueByKey | string(Sims3Launcher.S3L_CookieKeys) |
| OnlineFeaturesHost_SetCookieValueByKey | void(Sims3Launcher.S3L_CookieKeys, string) |
| OnlineFeaturesHost_IsStatusUpdateComplete | bool() |
| OnlineFeaturesHost_RequestStatusUpdate | void() |
| OnlineFeaturesHost_GetSharingInfoStatus | uint32() |
| OnlineFeaturesHost_IsRegisteredWithSharingService | bool(uint32) |
| OnlineFeaturesHost_UnregisteredFromSharingService | void(uint32) |
| OnlineFeaturesHost_IsSharingServiceEnabled | bool(uint32) |
| OnlineFeaturesHost_GetNumberOfMemoriesShared | uint32() |
| OnlineFeaturesHost_GetNumberOfCustomMemoriesShared | uint32() |
| OnlineFeaturesHost_ShareMemory | void(uint32, uint32, Sims3.SimIFace.ResourceKey, string, string, string, bool, uint32) |
| OnlineFeaturesHost_ShareHolidayGreetingCard | void(uint32, uint32, Sims3.SimIFace.ResourceKey, string, string, uint64[]) |
| OnlineFeaturesHost_RegisterMemoryUploadStatusChangedCallback | void(ScriptCore.OnlineFeatures+CppCbMemoryUploadStatusChangedDelegate) |
| OnlineFeaturesHost_RegisterPromptForCredentialsCallback | void(ScriptCore.OnlineFeatures+CppCbPromptForCredentialsDelegate) |
| OnlineFeaturesHost_HandlePromptForCredentialsResponse | void(bool) |
| OnlineFeaturesHost_RegisterPromptForShareCredentialsCallback | void(ScriptCore.OnlineFeatures+CppCbPromptForShareCredentialsDelegate) |
| OnlineFeaturesHost_HandlePromptForShareCredentialsResponse | void(bool) |
| OnlineFeaturesHost_OverrideInGameBrowserUrl | void(string) |
| OnlineFeaturesHost_OverrideInGameBrowserUrlXroads | void(string) |
| OnlineFeaturesHost_WaitForDownload | void(uint64, System.Delegate) |

## Назначение

Сообщает управляемым сборкам состояние сетевых сервисов и принимает запросы входа и обновления статуса.

## Поведение

В офлайн-хосте `IsSims3ServiceUnreachable` возвращает `true`. Оригинальные проверки входа и доступности браузера используют этот признак для раннего выхода. `RequestStatusUpdate` не создаёт сетевой запрос, а `IsStatusUpdateComplete` возвращает `true`, чтобы опрашивающий код продолжил работу.

`OnlineFeaturesHost_Login` возвращает 5 и обнуляет выходной указатель сообщения. Оригинальная обёртка `ScriptCore.OnlineFeatures.Login` устанавливает признак `serversDown` для кода 5. Код успешного входа равен 0. Аргументы имени и пароля имеют маршалинг `LPWStr`, а сообщение передаётся через выходную ссылку.

## Статус

Семантика офлайн-проверок сверена локально по потребителям из `UI.dll`, а контракт входа и значение кода сверены по обёртке в `ScriptCore.dll` версии Steam 1.67.2. Генератор применяет эти ответы к объявлениям `ScriptCore.OnlineFeatures` из `Sims3Common`.
