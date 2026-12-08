# ScriptCore.GameUtils

| Метод | Сигнатура |
| --- | --- |
| GameUtils_CreateWorldFileSearchImpl | uint32(uint32) |
| GameUtils_WorldFileSearchCompleteImpl | bool(uint32) |
| GameUtils_WorldFileSearchMoveNextImpl | bool(uint32) |
| GameUtils_WorldFileSearchGetCurrentImpl | string(uint32) |
| GameUtils_WorldFileSearchFreeSearchImpl | void(uint32) |
| GameUtils_CreateCSVFileImpl | uint32(string) |
| GameUtils_CSVFileMoveNextImpl | bool(uint32) |
| GameUtils_CSVFileSetToBeginImpl | bool(uint32) |
| GameUtils_CSVFileGetCurrentImpl | string(uint32) |
| GameUtils_CSVFileGetLabelsImpl | string(uint32) |
| GameUtils_DeleteCSVFileImpl | void(uint32) |
| GameUtils_CreateCSVFile_ListImpl | uint32(string) |
| GameUtils_CSVFileMoveNext_ListImpl | bool(uint32) |
| GameUtils_CSVFileSetToBegin_ListImpl | bool(uint32) |
| GameUtils_CSVFileGetCurrent_ListImpl | string(uint32) |
| GameUtils_DeleteCSVFile_ListImpl | void(uint32) |
| GameUtils_TransitionToLoadWorldImpl | void(string) |
| GameUtils_TransitionToNotInWorldImpl | void() |
| GameUtils_TransitionToQuitImpl | void() |
| GameUtils_StartLauncherImpl | void() |
| GameUtils_InitSceneWindowImpl | void() |
| GameUtils_DestroySceneWindowImpl | void() |
| GameUtils_PauseImpl | void() |
| GameUtils_UnpauseImpl | void() |
| GameUtils_IsPausedImpl | bool() |
| GameUtils_SetGameTimeScaleImpl | void(float32) |
| GameUtils_GetGameTimeScaleImpl | float32() |
| GameUtils_SetGameTimeSpeedLevel | void(int32) |
| GameUtils_GetGameTimeSpeedLevel | int32() |
| GameUtils_IsValidFilename | bool(string) |
| GameUtils_SetScreenPostProcessOverride | void(int32) |
| GameUtils_SetWeatherOverride | void(float32, float32) |
| GameUtils_HasValidFilenameChars | bool(string) |
| GameUtils_GetNativePath | string(string) |
| GameUtils_DeleteSaveFileImpl | bool(string) |
| GameUtils_RenameSaveFileImpl | bool(string, string) |
| GameUtils_CopySaveFileImpl | bool(string, string) |
| GameUtils_HasSaveFileImpl | bool(string, string) |
| GameUtils_UpdateLocalAutonomyRadiusDisplay | void(float32) |
| GameUtils_GetGenericString | string(uint32) |
| GameUtils_SetGenericString | bool(uint32, string) |
| GameUtils_GetCommandLineSwitch | string(string) |
| GameUtils_GetConfigValue | bool(string, uint32&amp;) |
| GameUtils_GetConfigStringValue | string(string, string) |
| GameUtils_ToggleDebugInfo | void(bool) |
| GameUtils_DumpResourceCacheSummary | void() |
| GameUtils_DumpProfilerScopeAverages | void() |
| GameUtils_ResetProfilerScopeAverages | void() |
| GameUtils_ResetProfilerPeaks | void() |
| GameUtils_DumpProfilerReport | void(uint32, System.Delegate) |
| GameUtils_AddOrConfigureProfiler | bool(string, string) |
| GameUtils_AddOrConfigureLogReporter | bool(string, string) |
| GameUtils_SetDebugOption | bool(string, string) |
| GameUtils_IsSingleThreadedMode | bool() |
| GameUtils_IsCallstackProfilingEnabled | bool() |
| GameUtils_SetMemoryTrackingMode | void(uint32) |
| GameUtils_DumpMemoryReport | void(uint32, System.Delegate) |
| GameUtils_GetFrameNumber | uint32() |
| GameUtils_GetCurrentFps | float32() |
| GameUtils_GetCurrentMemoryUsage | float32() |
| GameUtils_BeginLoadEvent | void(string) |
| GameUtils_EndLoadEvent | void() |
| GameUtils_ResetLoadEvents | void() |
| GameUtils_RegisterCheats | void() |
| GameUtils_UnregisterCheats | void() |
| GameUtils_GetProductFlags | uint32() |
| GameUtils_GetModFilesCount | uint32() |
| GameUtils_GetModFilesName | string(uint32) |
| GameUtils_EnableSceneDraw | void(bool) |
| GameUtils_FreezeLotLODs | void(bool) |
| GameUtils_WaitForSceneReadiness | void(uint32, System.Delegate) |
| GameUtils_WaitForFrameEvaluation | void(System.Delegate) |
| GameUtils_StartupYield | void(System.Delegate) |
| GameUtils_StartupComplete | void() |
| GameUtils_RemoveStartupScreen | void() |
| GameUtils_SwapLoadScreen | void(System.Delegate) |
| GameUtils_WaitForTextureCompositor | void(System.Delegate) |
| GameUtils_WaitForSimService | void(System.Delegate) |
| GameUtils_IsValidInstallation | bool() |
| GameUtils_IsPreExistingInstallation | bool() |
| GameUtils_GetWorldName | Sims3.SimIFace.WorldName() |
| GameUtils_GetWorldType | Sims3.SimIFace.WorldType() |
| GameUtils_IsValidSavegame | bool(string) |
| GameUtils_IsSaveGameCorruptedByEP1 | bool(string) |
| GameUtils_FixSaveGameCorruptedByEP1 | bool(string) |
| GameUtils_IsWorldInstalled | bool(uint32) |

## Назначение

## Поведение

## Статус
