# ScriptCore.LookAtTask

| Метод | Сигнатура |
| --- | --- |
| LookAt_CreateLookAtTaskImpl | uint32(uint64, int32, int32) |
| LookAt_DestroyLookAtTaskImpl | void(uint32) |
| LookAt_EnableLookAtTaskImpl | bool(uint32) |
| LookAt_StopLookAtTaskImpl | void(uint32, bool) |
| LookAt_GetTargetObjectIdImpl | uint64(uint32) |
| LookAt_SetTargetObjectIdImpl | void(uint32, uint64) |
| LookAt_GetTargetSlotNameHashImpl | uint32(uint32) |
| LookAt_SetTargetSlotNameHashImpl | void(uint32, uint32) |
| LookAt_GetTargetOffsetVectorImpl | Sims3.SimIFace.Vector3(uint32) |
| LookAt_SetTargetOffsetVectorImpl | void(uint32, Sims3.SimIFace.Vector3) |
| LookAt_GetLookTowardsSpeedImpl | float32(uint32) |
| LookAt_SetLookTowardsSpeedImpl | void(uint32, float32) |
| LookAt_GetLookAwaySpeedImpl | float32(uint32) |
| LookAt_SetLookAwaySpeedImpl | void(uint32, float32) |
| LookAt_GetIgnoreFrustumImpl | bool(uint32) |
| LookAt_SetIgnoreFrustumImpl | void(uint32, bool) |
| LookAt_GetHoldJointLimitsImpl | bool(uint32) |
| LookAt_SetHoldJointLimitsImpl | void(uint32, bool) |
| LookAt_SetBlendInFramesImpl | void(uint32, uint32) |
| LookAt_SetEventHandlerImpl | void(uint32, System.Delegate) |
| LookAt_GetRightTiltnessImpl | float32(uint32) |
| LookAt_SetRightTiltnessImpl | void(uint32, float32) |
| LookAt_GetTorsoThresholdImpl | float32(uint32) |
| LookAt_SetTorsoThresholdImpl | void(uint32, float32) |
| LookAt_GetTorsoPercentImpl | float32(uint32) |
| LookAt_SetTorsoPercentImpl | void(uint32, float32) |
| LookAt_GetAttenuatorPitchImpl | float32(uint32) |
| LookAt_SetAttenuatorPitchImpl | void(uint32, float32) |
| LookAt_GetAttenuatorYawImpl | float32(uint32) |
| LookAt_SetAttenuatorYawImpl | void(uint32, float32) |
| LookAt_GetLookTowardsCurveRateImpl | float32(uint32) |
| LookAt_SetLookTowardsCurveRateImpl | void(uint32, float32) |

## Назначение

Привязать взгляд владельца к точке или объекту. Каждая задача задаёт
приоритет, набор суставов, цель и способ поворота. В коде границы
с управляемыми сборками углы и угловые скорости выражаются в радианах.
Управляемый слой сам переводит значения из градусов.

## Поведение

Владелец определяется по полному идентификатору. Нет объекта или
компонента анимации — ответ 0. Отрицательный приоритет или отсутствие
контроллера дают недействительный дескриптор с единичными битами.
Для задач выделяется тип дескриптора `0x46`. Первоначальные угловые
параметры читаются из установленной копии, а параметры конкретной
реакции затем задаёт её сценарий.

При назначении отсутствующего объекта предыдущая цель сохраняется.
При удалении ранее назначенного объекта его идентификатор читается как 0.

До включения меняются цель, слот, смещение, скорости поворота,
признаки ограничения поля зрения и суставов, число кадров смешивания
и получатель событий. После включения изменяются только наклон вправо,
порог и доля корпуса, коэффициенты по двум осям и скорость кривой.
Повторное включение успешно и не создаёт новой записи. Неизвестный
дескриптор даёт нули для цели, слота, вектора и обеих скоростей,
истину для логических свойств и единицу для остальных величин.

Очередь отдельная у каждого владельца. Первыми рассматриваются более
высокие приоритеты, при равенстве более позднее включение. В кадр
попадают не более десяти задач. Задача, добавляющая хотя бы один
ещё не занятый сустав, проходит целиком. При повороте от цели задача
уже не резервирует суставы для себя. Видимый ранее поворот продолжает
отсчёт времени, даже если очередная выборка пропустила его.

События обозначают начало поворота к цели (0), удержания (1),
возврата (2), окончание (3), выход за поле зрения (4) и достижение
ограничителя сустава (5). Длительность поворота зависит от угла
между текущим направлением владельца и направлением на цель.
Нулевое расстояние завершает задачу. Если расстояние не является
конечным числом (например, сценарий задал такое смещение), угол равен
полуобороту.
Удержание начинается после прохождения всей дуги. Избыток времени
переносится в удержание. Немедленная остановка завершает задачу
однократно. Обычная запрашивает обратный поворот, который начинается
на следующем обновлении. При освобождении дескриптора отключается
обработчик. Ссылка очереди живёт независимо до конца поворота.

Своих клипов у задач взгляда нет. Поворот строится от текущей позы тела,
поэтому `missing animation resource` в строке `LOOKAT_SKIP` называет клип
дорожки [Animation](Animation.md), а не задачи.
