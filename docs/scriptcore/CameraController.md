# ScriptCore.CameraController

| Метод | Сигнатура |
| --- | --- |
| Camera_RegisterCallbackMethod | void(uint32, string, string) |
| Camera_GetControllerType | uint32() |
| Camera_SetControllerType | bool(uint32) |
| Camera_GetPosition | Sims3.SimIFace.Vector3() |
| Camera_GetTarget | Sims3.SimIFace.Vector3() |
| Camera_GetLODInterestPosition | Sims3.SimIFace.Vector3() |
| Camera_SetPositionAndTarget | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3) |
| Camera_GetZoom | float32() |
| Camera_GetRegularZoomLimits | void(float32&amp;, float32&amp;) |
| Camera_GetPitchDegrees | float32() |
| Camera_GetYawDegrees | float32() |
| Camera_LoadTuning | void(uint32, float32[], bool) |
| Camera_Shake | void(float32, float32[], float32[], float32[], float32[]) |
| Camera_RequestLerpToTarget | void(Sims3.SimIFace.Vector3, float32, bool) |
| Camera_RequestLerpToPositionAndTarget | void(Sims3.SimIFace.Vector3, Sims3.SimIFace.Vector3, float32, bool) |
| Camera_RequestLerpToZoomAndRotation | void(float32, float32, float32, float32) |
| Camera_FocusOnLot | void(uint64, float32, float32, float32) |
| Camera_FocusOnLotForBuildBuy | void(uint64, float32, float32, float32, float32) |
| Camera_SetOnStairs | void(bool) |
| Camera_EnableObjectFollow | void(uint64, Sims3.SimIFace.Vector3) |
| Camera_DisableObjectFollow | void() |
| Camera_GetObjectFollowId | uint64() |
| Camera_GetDistanceFromTargetToObject | float32(uint64) |
| Camera_TetherToLot | void(uint64, bool) |
| Camera_FinishTimeLerp | void() |
| Camera_TetherToObject | void(uint64) |
| Camera_Untether | void() |
| Camera_Lock | void(uint64, Sims3.SimIFace.Vector3, float32, float32, float32, float32) |
| Camera_Unlock | void() |
| Camera_SetMotion | void(uint32, bool) |
| Camera_SetRotating | void(bool) |
| Camera_EnableMapViewMode | void(float32) |
| Camera_DisableMapViewMode | void(float32, float32, float32) |
| Camera_IsMapViewModeEnabled | bool() |
| Camera_EnableNHoodPlopMode | void() |
| Camera_DisableNHoodPlopMode | void() |
| Camera_IsHorizontalRotationInverted | bool() |
| Camera_IsVerticalRotationInverted | bool() |
| Camera_SetGameEntryMode | bool(bool) |
| Camera_SetTutorialMode | bool(bool) |
| Camera_ActivatePhotographMode | void(uint64, bool, float32, float32, uint32) |
| Camera_StartFlyThrough | void(uint32, bool) |
| Camera_GetCustomFlyThroughIndex | uint32() |
| Camera_EnableHouseboatFollow | void(uint64) |

## Назначение

## Поведение

При сохранении `Camera.OnObjectGroupSaving` помещает `Camera+PersistedData`
в список объектов глобальной группы. Поля `mPosition` и `mTarget`
содержат две позиции в координатах мира. При загрузке
`ToInWorldState.OnWorldLoadFinished` сначала вызывает
`Camera.RestorePersistedState`, затем ставит в очередь `SceneReadyTask`.
Событие `OnWorldLoadFinished` следует за барьером стартовых объектов
`PendingAdds`. Ранние вызовы `Swarm_StartVisualEffect` из `InitObjects`
могут предшествовать применению позиции из сохранения.

`Camera.RestorePersistedState` передаёт обе позиции штатному
`Camera_SetPositionAndTarget` при наличии сохранённой камеры и отсутствии
параметров запуска `campos` и `camtarget`. В TS3W.exe версии Steam 1.67.2
обработчик установки позиции и цели принимает два `Vector3` по 12 байт.

## Статус

Мост передаёт принятые координаты активному миру, игровой сцене через
`openhood_get_saved_camera_v1` и Swarm через направление `target - eye`.
До вызова штатного сеттера и после освобождения мира запрос возвращает 0.

### Текущая цель

`Camera_GetTarget` без аргументов возвращает `Vector3` из трёх `float32`
в порядке X, Y, Z. Координаты мировые. Основная камера сообщает текущий
центр вращения. Во время движения запрос читает уже достигнутую точку
и не меняет время перехода. При слежении учитывается смещение объекта
на последнем обновлении камеры. Для взгляда выше горизонта центр
вращения и видимая точка [различаются](CameraTransition.md#запросы-положения-камеры).
Если мира или принятой позы нет, результат равен нулевому вектору.

В интерактивном окне ручная камера и слежение клавишей F передают
через `openhood_set_manual_camera_v2` единый снимок кадра. В нём
шесть плоскостей видимости, позиция и цель. Оба конца отрезка
переходят из координат участка в мировые с учётом поворота и начала
координат участка. На одном и том же луче разные расстояния до цели
дают разные снимки. Неверная поза или плоскость отклоняет весь снимок.

Ручной снимок задаёт текущие ответы о позиции, цели, дальности и точке
детализации. Основной контроллер продолжает движение независимо.
`openhood_get_saved_camera_v1` передаёт рендереру его программный
ракурс. После снятия ручного вида запросы снова читают последний ракурс
основного контроллера. Профильный прогон использует его с самого начала.

### Запрос режима карты

`Camera_IsMapViewModeEnabled` возвращает флаг карты активного контроллера.
Если мир или контроллер отсутствует, результат ложный. При открытии мира
исходный вид обычный. Задание позиции и точки взгляда само по себе флаг
не меняет. При выгрузке мира значение теряется вместе с контроллером.

### Объект слежения

`Camera_GetObjectFollowId` возвращает 64-разрядный идентификатор объекта,
за которым следит текущая камера. При отсутствии контроллера или цели
ответ равен нулю. Обычная установка позиции и
точки взгляда из сохранения не выбирает объект.

`Camera_EnableObjectFollow` заменяет прежнюю цель. При её разрешении
используются идентификатор объекта и его локальное смещение. Мировая
точка слежения получается применением преобразования объекта к смещению.
Если объект не найден или лишён преобразования, слежение выключается.
`Camera_DisableObjectFollow` освобождает цель. Состояние существует
только в пределах активного мира.

При включении слежения текущая цель уже доступна в управляемом
обработчике `OnCameraFollowEnabled`. При выключении обработчик ещё
видит прежний идентификатор. Мост вызывает его вне блокировки мира.
Повторное выключение не посылает второе уведомление. Потерю объекта
при движении контроллер выявляет на кадре сцены.

Контроллер сохраняет разность между позицией и точкой взгляда при
движении цели. Новую позицию получают слушатель звука и камера частиц.
При первоначальном выборе цели используется прямое перемещение.
Запрос `Camera_RequestLerpToZoomAndRotation` плавно меняет ракурс вокруг
текущей цели. Если цель движется, центр вращения на каждом кадре следует
за ней. Порядок расчёта описан в [переходах камеры](CameraTransition.md).

Источник — локальный анализ ScriptCore.dll, SimIFace.dll и TS3W.exe версии 1.67.2.

### Настройки режимов камеры

`Sims3.Gameplay.Core.Camera.LoadCameraVars` при загрузке мира четыре раза
вызывает `CameraController.LoadTuning(type, vars, b)` с массивами
настроечных величин режимов камеры. В TS3W.exe обработчик
`Camera_LoadTuning` получает данные и длину массива и передаёт их
менеджеру камер вместе с флагом. Менеджер выбирает контроллер
по типу. Тип 0 идёт в контроллер `+0x94`, тип 1 в `+0x98`, тип 2 в оба
контроллера `+0x9C` и `+0xA0`, тип 3 в `+0xB0`. Контроллер получает
значения через свой метод `+0x28`. Другие типы менеджер пропускает. Для
типа 0 менеджер также обновляет зависимый контроллер `+0xA8`.

В ScriptCore параметр объявлен как SafeArray без типа элемента. Слой
совместимости передаёт его как буфер с числом значений, как для
`World_ObjectSetVisualOverride`. Мост хранит последние значения и флаг
каждого типа 0–3 в активном мире. Пустая ссылка на массив даёт ноль
значений. При выборе ракурса и переключении карты основная камера берёт
из профиля типа 0 опорные расстояния, границы наклона и разрешение
направлять взгляд в небо.
