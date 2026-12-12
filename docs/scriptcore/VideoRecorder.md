# ScriptCore.VideoRecorder

| Метод | Сигнатура |
| --- | --- |
| VideoRecorder_GetStatus | uint32() |
| VideoRecorder_Pause | void() |
| VideoRecorder_Start | void() |
| VideoRecorder_Stop | void() |
| VideoRecorder_TakeSnapshot | void() |
| VideoRecorder_TakeSnapshotWithUI | void() |
| VideoRecorder_GetSettings | int32[]() |
| VideoRecorder_SetSettings | void(uint32[]) |
| VideoRecorder_SetFileName | void(string) |
| VideoRecorder_SetSnapshotFileName | void(string) |
| VideoRecorder_GetLastPath | string() |
| VideoRecorder_GetLastSnapshotPath | string() |
| VideoRecorder_GetLastVideoKey | Sims3.SimIFace.ResourceKey() |

## Назначение

Нативный интерфейс записи видео и снимков. В диагностическом хосте оригинальный адаптер регистрируется в слоте AppDomain `VideoRecorder` до первого обращения к управляемому фасаду.

## Поведение

`GetStatus` опрашивает [активный источник состояния](SocialFeatures.md)
на каждом вызове. Состояния записи с номерами от 1 до 4 передаются с
тем же номером. При отсутствии сервиса, остановленной записи или значении
за пределами перечисления возвращается 0. Вызов не начинает запись и
не выводит её состояние из настроек. Источник — локальный анализ
ScriptCore.dll, SimIFace.dll и TS3W.exe версии 1.67.2.

`GetSettings` возвращает восемь целых полей. Оригинальный адаптер читает формат, размеры, качество, содержимое кадра, лимит времени и флаги записи. Для отключённого рекордера хост предоставляет допустимые нулевые значения перечислений, лимит 60 секунд и выключенные флаги. Эти значения задают настройки офлайн-хоста.

## Статус

Запись в офлайн-хосте не запускается. Нулевой результат `GetStatus` соответствует `VideoRecording.Status.Stopped` по метаданным `SimIFace.dll` версии Steam 1.67.2.

`GetSettings` в установленной сборке объявлен как `SAFEARRAY(VT_I4)`. При загрузке в Mono OpenHood перенаправляет этот импорт в памяти. Псевдоним из таблицы перенаправлений возвращает фиксированный маркер, по которому специальный маршалер создаёт новый `int[8]`. Проверка на установленной сборке вызывает импорт и свойства `Settings` и `Status` через исходный фасад. [Путь маршалинга результата в Mono 6.12](https://github.com/mono/mono/blob/mono-6.12.0.206/mono/metadata/marshal-ilgen.c#L1846-L1853)
