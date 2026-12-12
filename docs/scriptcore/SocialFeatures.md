# ScriptCore.SocialFeatures

| Метод | Сигнатура |
| --- | --- |
| SocialFeaturesHost_Login | uint32() |
| SocialFeaturesHost_Logout | uint32(bool) |
| SocialFeaturesHost_GetID | int64() |
| SocialFeaturesHost_IsLoggedIn | bool() |
| SocialFeaturesHost_IsLoggedInFromLauncherOrWeb | bool() |
| SocialFeaturesHost_GetRegCode | string(uint32) |
| SocialFeaturesHost_GetHighestRegCode | uint32() |
| SocialFeaturesHost_GetJobCount | uint32() |
| SocialFeaturesHost_GetLoginToken | string() |
| SocialFeaturesHost_GetBlazeLoginToken | string() |
| SocialFeaturesHost_GetCrossroadsTime | uint32() |
| SocialFeaturesHost_GetEntitlementImageKey | Sims3.SimIFace.ResourceKey(uint32) |
| SocialFeaturesHost_GetEntitlementName | string(uint32) |
| SocialFeaturesHost_SetDevGiftToAccepted | void(int32) |
| SocialFeaturesHost_ResetGiftTimeLimit | void() |
| SocialFeaturesHost_ResetAllGiftingValues | void() |
| SocialFeaturesHost_GetNumGiftsSentInTimeLimit | int32() |
| SocialFeaturesHost_GetTotalNumberGiftsSent | int32() |
| SocialFeaturesHost_GetGiftTimeLimitElapseTimeMinutes | int32() |
| SocialFeaturesHost_GetPendingDevGiftType | int32() |
| SocialFeaturesHost_GetShareToFB | int32() |
| SocialFeaturesHost_GetShareToTwitter | int32() |
| SocialFeaturesHost_GetFriends | uint32(int64, uint32, uint32, uint32, uint32, uint32) |
| SocialFeaturesHost_SearchForFriend | uint32(int64, string, uint32, bool, uint32, uint32, uint32, uint32, uint32) |
| SocialFeaturesHost_GetFriendCount | uint32(uint32) |
| SocialFeaturesHost_GetNumberOfSearchResults | uint32() |
| SocialFeaturesHost_FriendsGetSearchResultCrossroadsName | string(uint32) |
| SocialFeaturesHost_FriendsGetSearchResultImageKey | Sims3.SimIFace.ResourceKey(uint32) |
| SocialFeaturesHost_FriendsGetSearchResultNucleusID | int64(uint32) |
| SocialFeaturesHost_GetNumberOfFriends | uint32(int64, uint32) |
| SocialFeaturesHost_FriendsGetNucleusID | int64(int64, uint32, uint32) |
| SocialFeaturesHost_FriendsGetPersona | string(int64, uint32, uint32) |
| SocialFeaturesHost_FriendsGetCrossroadsName | string(int64, uint32, uint32) |
| SocialFeaturesHost_FriendsGetCrossroadsDesc | string(int64, uint32, uint32) |
| SocialFeaturesHost_FriendsGetFriendImage | Sims3.SimIFace.ResourceKey(int64, uint32, uint32) |
| SocialFeaturesHost_FriendsGetFriendStatus | uint32(int64, uint32) |
| SocialFeaturesHost_FriendsGetFriendStatusID | uint32(int64) |
| SocialFeaturesHost_FriendsHaveFriendsChanged | bool(int64) |
| SocialFeaturesHost_InviteToBeFriend | void(int64) |
| SocialFeaturesHost_BlockFriend | void(int64) |
| SocialFeaturesHost_UnblockFriend | void(int64) |
| SocialFeaturesHost_AcceptFriendInvite | void(int64) |
| SocialFeaturesHost_RejectFriendInvite | void(int64) |
| SocialFeaturesHost_RemoveFriend | void(int64) |
| SocialFeaturesHost_HasFriends | bool() |
| SocialFeaturesHost_IsSubscribed | bool(int64) |
| SocialFeaturesHost_SetFriendSubscription | void(int64, bool) |
| SocialFeaturesHost_GetWall | uint32(int64, uint32, uint32, uint32, uint32) |
| SocialFeaturesHost_GetWallPostComments | uint32(int64, int64, uint32) |
| SocialFeaturesHost_GetNumberOfWallPosts | uint32(int64) |
| SocialFeaturesHost_GetNumberOfGiftPosts | uint32(int64) |
| SocialFeaturesHost_GetWallPostNucleusID | int64(int64, int64) |
| SocialFeaturesHost_GetWallPostXroadsID | int64(int64, uint32) |
| SocialFeaturesHost_GetWallPostType | uint32(int64, int64) |
| SocialFeaturesHost_GetWallPostText | string(int64, int64) |
| SocialFeaturesHost_GetWallPostAuthor | string(int64, int64) |
| SocialFeaturesHost_GetWallPostAuthorImage | Sims3.SimIFace.ResourceKey(int64, int64) |
| SocialFeaturesHost_GetWallPostImage | Sims3.SimIFace.ResourceKey(int64, int64) |
| SocialFeaturesHost_GetLatestStatusUpdate | uint32(int64) |
| SocialFeaturesHost_GetLatestStatusUpdateText | string(int64) |
| SocialFeaturesHost_GetWallPostIsPostToMyWall | bool(int64, int64) |
| SocialFeaturesHost_GetWallPostUserLiked | bool(int64, int64) |
| SocialFeaturesHost_GetWallPostPassportBroadcast | bool(int64, int64) |
| SocialFeaturesHost_GetWallPostTime | uint32(int64, int64) |
| SocialFeaturesHost_GetWallCommentTime | uint32(int64, int64, int64) |
| SocialFeaturesHost_GetNumberOfLikes | uint32(int64, int64) |
| SocialFeaturesHost_LikePost | uint32(int64, int64) |
| SocialFeaturesHost_HidePost | uint32(int64, int64) |
| SocialFeaturesHost_FlagPost | uint32(int64, int64, uint32) |
| SocialFeaturesHost_DeletePost | uint32(int64, int64) |
| SocialFeaturesHost_LikeComment | uint32(int64, int64, int64) |
| SocialFeaturesHost_GetNumberOfCommentLikes | uint32(int64, int64, int64) |
| SocialFeaturesHost_GetCommentUserLiked | bool(int64, int64, int64) |
| SocialFeaturesHost_FlagComment | uint32(int64, int64, int64, uint32) |
| SocialFeaturesHost_DeleteComment | uint32(int64, int64, int64) |
| SocialFeaturesHost_GetNumberOfComments | uint32(int64, int64) |
| SocialFeaturesHost_GetCommentXroadsID | int64(int64, int64, uint32) |
| SocialFeaturesHost_GetCommentNucleusID | int64(int64, int64, int64) |
| SocialFeaturesHost_GetCommentText | string(int64, int64, int64) |
| SocialFeaturesHost_GetCommentAuthor | string(int64, int64, int64) |
| SocialFeaturesHost_GetCommentAuthorImage | Sims3.SimIFace.ResourceKey(int64, int64, int64) |
| SocialFeaturesHost_SendPost | uint32(int64, string) |
| SocialFeaturesHost_SendPostImage | uint32(int64, string, Sims3.SimIFace.ResourceKey) |
| SocialFeaturesHost_SendComment | uint32(int64, int64, string) |
| SocialFeaturesHost_PostToSocial | uint32(int64, uint32) |
| SocialFeaturesHost_ClearOfflineTNSMessages | void() |
| SocialFeaturesHost_GetNumOfflineTNSMessages | int32() |
| SocialFeaturesHost_GetOfflineTNSMessageId | int64(int32) |
| SocialFeaturesHost_SendGiftPost | uint32(int64, string, string, string, string, string, uint32, int32, int32, int32) |
| SocialFeaturesHost_GetGiftPostGiftName | string(int64, int64) |
| SocialFeaturesHost_GetGiftPostGiftHALId | string(int64, int64) |
| SocialFeaturesHost_GetGiftPostObjectParams | string(int64, int64) |
| SocialFeaturesHost_GetGiftPostImageKey | string(int64, int64) |
| SocialFeaturesHost_GetGiftPostGiftRequiredEP | uint32(int64, int64) |
| SocialFeaturesHost_GetGiftPostGiftParam | int32(int64, int64) |
| SocialFeaturesHost_GetGiftPostGiftType | int32(int64, int64) |
| SocialFeaturesHost_GetGiftPostGiftAccepted | bool(int64, int64) |
| SocialFeaturesHost_GetGiftPostIsSystemGift | bool(int64, int64) |
| SocialFeaturesHost_GetGiftPostDefaultText | bool(int64, int64) |
| SocialFeaturesHost_MarkGiftPostAsAccepted | void(int64, int64) |
| SocialFeaturesHost_GetSystemPostsWall | uint32(int64, uint32, uint32, uint32) |
| SocialFeaturesHost_GetNumberOfSystemWallPosts | uint32(int64) |
| SocialFeaturesHost_GetSystemWallPostXroadsID | int64(int64, uint32) |
| SocialFeaturesHost_GetSystemWallPostNucleusID | int64(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostType | uint32(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostText | string(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostAuthor | string(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostAuthorImage | Sims3.SimIFace.ResourceKey(int64, int64) |
| SocialFeaturesHost_GetNumberOfSystemPostLikes | uint32(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostTime | uint32(int64, int64) |
| SocialFeaturesHost_LikeSystemPost | uint32(int64, int64) |
| SocialFeaturesHost_GetSystemWallPostUserLiked | bool(int64, int64) |
| SocialFeaturesHost_GetProfile | uint32(int64, uint32, uint32) |
| SocialFeaturesHost_RefreshProfile | uint32(int64, uint32, uint32) |
| SocialFeaturesHost_GetProfileImage | Sims3.SimIFace.ResourceKey(int64) |
| SocialFeaturesHost_GetProfilePersona | string(int64) |
| SocialFeaturesHost_GetProfileName | string(int64) |
| SocialFeaturesHost_GetProfileMyStatus | string(int64) |
| SocialFeaturesHost_GetProfileCrossroadsDesc | string(int64) |
| SocialFeaturesHost_GetProfileEntitlements | uint32(int64) |
| SocialFeaturesHost_HasRegisteredProduct | bool(int64) |
| SocialFeaturesHost_SetProfileMyStatus | uint32(int64, string) |
| SocialFeaturesHost_SetProfileCrossroadsDesc | uint32(int64, string) |
| SocialFeaturesHost_PostChallengeCompletion | uint32(string) |
| SocialFeaturesHost_GetNumberOfProfileBadges | uint32(int64) |
| SocialFeaturesHost_GetProfileBadgeImageKey | Sims3.SimIFace.ResourceKey(int64, string) |
| SocialFeaturesHost_GetProfileBadgeName | string(int64, string) |
| SocialFeaturesHost_GetProfileBadgeDesc | string(int64, string) |
| SocialFeaturesHost_GetProfileBadgeStartDate | string(int64, string) |
| SocialFeaturesHost_GetProfileBadgeImageKeyIndex | Sims3.SimIFace.ResourceKey(int64, uint32) |
| SocialFeaturesHost_GetProfileBadgeNameIndex | string(int64, uint32) |
| SocialFeaturesHost_GetProfileBadgeDescIndex | string(int64, uint32) |
| SocialFeaturesHost_GetProfileBadgeStartDateIndex | string(int64, uint32) |
| SocialFeaturesHost_GetRankPoints | uint32(int64) |
| SocialFeaturesHost_GetRankCode | int64(int64) |
| SocialFeaturesHost_GetRankMessageKey | string(int64) |
| SocialFeaturesHost_GetRankImageKey | Sims3.SimIFace.ResourceKey(int64) |
| SocialFeaturesHost_GetRankDescription | string(int64) |
| SocialFeaturesHost_GetBadges | uint32(uint32, uint32, uint32) |
| SocialFeaturesHost_GetNumberOfBadges | uint32() |
| SocialFeaturesHost_GetBadgeID | string(uint32) |
| SocialFeaturesHost_GetBadgeImageKey | Sims3.SimIFace.ResourceKey(string) |
| SocialFeaturesHost_GetBadgeGrayImageKey | Sims3.SimIFace.ResourceKey(string) |
| SocialFeaturesHost_GetBadgeName | string(string) |
| SocialFeaturesHost_GetBadgeStoreID | string(string) |
| SocialFeaturesHost_GetBadgeStartDate | string(string) |
| SocialFeaturesHost_GetBadgeEndDate | string(string) |
| SocialFeaturesHost_GetBadgeDescription | string(string) |
| SocialFeaturesHost_GetBadgePoints | uint32(string) |
| SocialFeaturesHost_GetBadgeCategories | string(string) |
| SocialFeaturesHost_GetEarnedBadges | uint32(int64, uint32, uint32, uint32) |
| SocialFeaturesHost_GetNumberOfEarnedBadges | uint32(int64) |
| SocialFeaturesHost_GetTotalNumberOfEarnedBadges | uint32(int64) |
| SocialFeaturesHost_GetEarnedBadgeID | string(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeName | string(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeDescription | string(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeStartDate | string(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeEndDate | string(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeEarnedDate | uint32(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeImageKey | Sims3.SimIFace.ResourceKey(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeGrayImageKey | Sims3.SimIFace.ResourceKey(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeMedalType | uint32(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgePoints | uint32(int64, uint32) |
| SocialFeaturesHost_GetEarnedBadgeCategories | string(int64, uint32) |
| SocialFeaturesHost_GetBadgeStatistics | uint32(uint32) |
| SocialFeaturesHost_GetNumberOfBadgeStatistics | uint32(int64) |
| SocialFeaturesHost_GetBadgeStatCount | uint32(int64, uint32) |
| SocialFeaturesHost_GetBadgeStatCategory | int64(int64, uint32) |
| SocialFeaturesHost_GetBadgeStatEarnedCount | uint32(int64, uint32) |
| SocialFeaturesHost_GetBadgeStatMedalType | uint32(int64, uint32) |
| SocialFeaturesHost_GetBadgeStatPlatform | uint32(int64, uint32) |
| SocialFeaturesHost_GetPrivacySettingsIsProfileViewable | bool(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsWallActivityViewable | bool(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsFriendsListViewable | bool(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsPostAllowed | bool(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsReshareAllowed | bool(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsFbTokenValid | uint32(int64) |
| SocialFeaturesHost_GetPrivacySettingsIsTwitterTokenValid | uint32(int64) |
| SocialFeaturesHost_RegisterSocialFeaturesCallback | void(ScriptCore.SocialFeatures+CppCbSocialFeaturesDelegate) |
| SocialFeaturesHost_HandlePassportUploadError | void(int32) |
| SocialFeaturesHost_CreateSendMeYourSimInvite | void(int64, int32, string, string, string) |
| SocialFeaturesHost_AcceptHostMySimInvite | void(int64) |
| SocialFeaturesHost_GetPassportSimResourceKey | Sims3.SimIFace.ResourceKey() |
| SocialFeaturesHost_GetPassportId | int32(int32) |
| SocialFeaturesHost_GetPassportIdFromPost | int32(int64) |
| SocialFeaturesHost_IsPassportUploadOrDownloadActive | bool() |
| SocialFeaturesHost_CancelPassport | void(int32) |
| SocialFeaturesHost_ResetPassportSlot | void(int32) |
| SocialFeaturesHost_GetPassportSimName | string(int32) |
| SocialFeaturesHost_GetPassportInviteeName | string(int32) |
| SocialFeaturesHost_GetPassportSimImage | Sims3.SimIFace.ResourceKey(int32) |
| SocialFeaturesHost_GetPassportGuid | int64(int32) |
| SocialFeaturesHost_GetPassportCareerId | int64(int32) |
| SocialFeaturesHost_GetPassportSimOwner | int64(int32) |
| SocialFeaturesHost_GetPassportHost | int64(int32) |
| SocialFeaturesHost_GetPassportSimLevel | int32(int32) |
| SocialFeaturesHost_GetPassportGiftedItem | int32(int32) |
| SocialFeaturesHost_IsTiedToCurentSave | bool(int64) |
| SocialFeaturesHost_RejectPassportInvite | void(int64) |
| SocialFeaturesHost_CompletePassportHosting | void(int32) |
| SocialFeaturesHost_GetPassportStatus | int32(int32) |
| SocialFeaturesHost_GetAvailableTravelSlot | int32() |
| SocialFeaturesHost_IsPassportPostValid | bool(int64) |
| SocialFeaturesHost_SendPassportMessage | int32(int32, int32, int32) |
| SocialFeaturesHost_ReplyToPassportMessage | int32(int32, string) |
| SocialFeaturesHost_GetPassportMessageType | int32(int32) |
| SocialFeaturesHost_GetPassportMessageValue | int32(int32) |
| SocialFeaturesHost_GetPassportMessageText | string(int32) |
| SocialFeaturesHost_GetPassportMessageSenderId | int64(int32) |
| SocialFeaturesHost_DebugClearAllPassportState | void() |

## Назначение

## Поведение

`IsLoggedIn` истинно при состоянии менеджера 8 и доступной активной
сессии. Одного номера состояния недостаточно. Без сервиса, при отсутствии
учётной сессии или во время её блокировки ответ отрицательный.

Нативный хост может подключить источник состояния через
`oh_set_ui_service_status_v1`. При каждом обращении он возвращает
три 32-разрядных беззнаковых числа в порядке «стадия менеджера,
доступность сессии, состояние записи». Нулевой указатель отключает
источник после завершения текущего чтения. Регистрация и отключение
выполняются вне обработчика чтения. В офлайн-хосте источника нет.
Чтение статуса не инициирует вход. Источник сведений о проверках —
локальный анализ ScriptCore.dll и TS3W.exe версии 1.67.2.

`GetAvailableTravelSlot() -> i32` возвращает `PASSPORTSLOT_INVALID` (6) в офлайн-хосте. Значение 0 означает `PASSPORTSLOT_HOST`. `IsPassportUploadOrDownloadActive` возвращает `false`.

## Статус

Значения и проверка недоступности сверены по метаданным `SimIFace.dll` и оригинальным потребителям Steam 1.67.2. Офлайн-хост не открывает паспортный сеанс.
