# Передача проекта OpenHood

Документ описывает состояние P01 на 12 декабря 2026 года. Исторические счётчики приведены с указанием сборки. Подробности по отдельным направлениям лежат в `docs/handoff/`.

## 1. Что такое OpenHood и как он устроен

OpenHood — чистая реализация движка The Sims 3 на Rust. Оригинальные скрипты игры (управляемые сборки Sims3GameplaySystems, UI и другие) выполняются на современной Mono. Нативную часть, которую в оригинале давал TS3W.exe, OpenHood реализует сам. Принципы и устройство:

- [architecture.md](architecture.md) — общая архитектура, крейты и их связи;
- [clean-room.md](clean-room.md) — правила чистой комнаты: в репозиторий попадают только собственные спецификации и код, никакого кода EA;
- [script-host.md](script-host.md) — как Mono загружает оригинальные сборки и как их вызовы попадают в `oh-scriptcore`;
- [original-client.md](original-client.md) — что известно об оригинальном клиенте;
- [save-format.md](save-format.md), [formats/](formats/) — форматы сохранений и ресурсов;
- [scriptcore/](scriptcore/) — спецификации нативных классов ScriptCore, по одному файлу на класс (World, Queries, Route, RouteSearch, UIManager, GameUtils и т. д.);
- [perf/](perf/) — профилирование (P01), базовые замеры;
- [viewer.md](viewer.md), [viewer-lot.md](viewer-lot.md), [lot-spec.md](lot-spec.md), [streets.md](streets.md) — просмотрщик участков и мира;
- [roadmap.md](roadmap.md) — общий план этапов.

Основные крейты: `crates/scriptcore` (нативные функции ScriptCore, загрузка сохранения, запросы, маршруты, UI-модель), `crates/formats` (разбор ресурсов), `crates/world` (мир, освещение участков), `crates/ui` (данные участков и рендер), `crates/assets` (сборка моделей симов), `compat/oh-compat` (C#-прослойка для Mono: перенаправление P/Invoke, загрузочная трасса).

## 2. Статус P01 (загрузка сохранения Aurora Skies)

P01 — профилирование нативных вызовов и запуска Mono на полном сохранении Aurora Skies. По пути пришлось довести загрузку сохранения до активации мира. PR [#70](https://github.com/Asofwar/openhood/pull/70), ветка `perf/p01-profiling`.

### Что работает (проверочная загрузка от 12.12, оптимизированная сборка)

- Чтение сохранения: 216 487 записей, 14 247 сущностей, 12 988 скриптовых прокси, `EndLoadObjects`, `OnObjectGroupsPostLoad`, восстановление нативных дескрипторов.
- Доставлены оригинальные `World.OnFinishedLoadingSaveGame` и `World.OnWorldLoadFinished`.
- [Модели и позы персонажей](scriptcore/SimFrame.md) восстановлены для 54 симов, без ошибок сборки. Снимок профиля и установка дали 629 сеток и 376 074 вершины. Два персонажа получили позу на активном участке. При выгрузке персонажей 44 878 пикселей контрольного вида вернулись к исходному цвету. В проверке запуска `GameUtils_WaitForSceneReadiness` для маски `0x200000` занял 103 мс. Сборка моделей идёт перед этим ожиданием. [Источник нарядов в сохранении](formats/save-sim-outfits.md).
- Кадр сохранённого участка, частицы, пешеходные пути улиц.
- HUD: сервис локализованных строк, EAText (деньги, числа, время, сравнение строк), кнопки и эффекты, таблица ячеек сетки, выделение и прокрутка сетки, поля изображений drawable.
- Кэш запросов проверен на 2 904 вызовах без расхождения с полным обходом. На следующем прогоне [планировщик](handoff/p01-route-search.md) обработал все 17 запросов перестроения маршрута без неподдержанных ответов.

- При проверке на базе [#163](https://github.com/Asofwar/openhood/pull/163) обработаны 238 вызовов `World_ObjectSetModel` и 21 вызов `World_AddObjectToSceneImpl`. При смене ресурса модель теряет старую геометрию и материалы. Повторная передача в сцену обновляет узел на границе кадра. При отсутствии наряда в сохранении поиск продолжается по точному ключу SIMO в смонтированных пакетах. Отдельные обработчики Effect и Tree требуют собственной проверки.
- На той же семье [HUD](handoff/p01-activation.md) заполнил обе ячейки отношений без исключений `FillBarController.RefreshBar`. При проверке 4 347 674 нативных вызовов единственной неподдержанной операцией активации стал запуск движения по маршруту.

### Исторические счётчики до кэша и планировщика (`b29e317` без последнего коммита hud2)

| Функция | Вызовов | Кто / где |
| --- | ---: | --- |
| UIManager_GetImagePropertyImpl | 36 | поля drawable других классов (hud2 доделал часть после загрузки) |
| UIManager_InvalidateImpl | 21 | по TS3W это просто постановка в очередь перерисовки, см. [handoff/p01-activation.md](handoff/p01-activation.md) |
| Query_GetObjectsInRange | 22 | направление звука (InRange/OnLot) |
| UIManager_DestroyEffectImpl | 11 | эффекты, незаконченная модель |
| Route_ReplanFromPosition | 11 | поиск маршрута TS3W, раздел 3 |
| UIManager_SetFloatPropertyImpl | 8 | эффекты |
| UIManager_GetStringPropertyImpl, TextAutoSizeImpl | 6 + 6 | строковые свойства, измерение текста |
| UIManager_GetThumbnailImageImpl | 5 | |
| SocialFeaturesHost_IsLoggedIn, Camera_GetObjectFollowId, GetDrawablePropertyImpl, GetVector2FloatPropertyImpl, TriggerEffectImpl, ShutdownLayoutImpl | по 2 | |
| Query_GetObjectsOnLot, GetFloatPropertyImpl, SetVector2FloatPropertyImpl, UserToolUtils_OnCloseImpl, VideoRecorder_GetStatus, DeviceConfig_GetProperty | по 1 | |

В этой сборке отмечены две ошибки `FillBarController.RefreshBar` при заполнении сетки отношений. Неподдержанный вызов прерывает активацию мира с сообщением `Saved world activation requested an unsupported native operation`.

Для контрольных загрузок задавайте `CARGO_PROFILE_DEV_OPT_LEVEL=2`. В старой отладочной сборке без кэша задача 1025 не укладывалась в бюджет прохода. Кэш вошёл в `main` с [#160](https://github.com/Asofwar/openhood/pull/160).

### Освещение

[Решатель освещения](handoff/lot-lighting.md) подключён в `viewer.rs`. На участке Monotone в ясный полдень средняя абсолютная ошибка яркости Y′ по шкале 0–255 уменьшилась с 121,02 до 5,17 для 12 пар образцов пола и с 80,78 до 1,43 для шести пар образцов холодильника и столешницы. Это локальные сравнения поверхностей. Камеры полных кадров в стенде и исходной игре расходятся. Для уличного покрытия и светильников остаются отдельные проверки.

## 3. Открытая работа по приоритету

1. **Движение по маршруту.** После подключения `TsRouteSearch` первым новым запросом стал `Route_BeginFollowingRouteAnimationSpec`. [Результаты загрузки и разделение поиска и движения](handoff/p01-route-search.md).
2. **Вывод HUD в окне живого режима.** Приёмник получает [видимые окна](scriptcore/UIManager-frame.md) и [слои изображений](scriptcore/UIImages.md). Сверить вывод и ввод на сохранённой семье при работающей симуляции.
3. **Наряды симов.** При изменении обработки моделей проверять сохранённые позы, имена и индексы костей, веса и материалы в [установочных тестах](scriptcore/SimFrame.md#проверка).
4. **InRange/OnLot** проверены на ПК. При изменении таблиц запросов повторите сравнение с полным обходом из [описания запросов](scriptcore/Queries.md).
5. Затем: окно живого режима (live mode), проверка стеков управляемых задач после активации, живые тики и 50-часовой профиль P01.

## 4. Как запускать на ПК владельца

- Рабочая копия P01: `C:\Users\Admin\.codex\worktrees\p01-door\openhood` (ветка `perf/p01-profiling`). Скрипты проверок и загрузки — в соседнем `..\verify\claude-slots\`:
  - `regen-stubs.ps1` — собрать `s3inspect`, `oh-compat.dll` и сгенерировать `native_stubs.rs`/`native_aliases.tsv` (нужно после любой правки привязок в `codegen.rs` или C#);
  - `checks.ps1` — пять проверок: fmt, тесты рабочего пространства, clippy, тесты и clippy с нативными заглушками. Все пять должны дать 0 перед каждым push;
  - `run3cdb.ps1` — загрузка сохранения под cdb; результат в `boot.txt` (смесь UTF-8 и UTF-16 после маркера `FF FE`), трасса нативных вызовов в `queries.jsonl`.
- Переменные: `P01_USER_SNAPSHOT` — снимок пользовательского каталога (`..\verify\userdir-snapshot`), из него берётся `OPENHOOD_USER_DIR`; `CARGO_PROFILE_DEV_OPT_LEVEL=2` — обязательно для загрузки; `P01_TRACE_CLASS` / `P01_TRACE_FUNCTION` — фильтр трассы нативных вызовов (`OPENHOOD_NATIVE_TRACE_*`).
- Сохранение — `D:\OpenHood\P01-Saves\*.sims3`, игра — `D:\OpenHood\The Sims 3`. Протокол проверок P01 — `D:\OpenHood\P01-Aurora-verification.md`, снимки экрана — `D:\OpenHood\reports\p01\` (не в репозитории).
- Субагентская инфраструктура (если продолжать параллельно): `D:\OpenHood\p01-agents\` — `BRIEF.md` с правилами, `agent-env.ps1`, `agent-regen.ps1 -Name`, `agent-checks.ps1 -Name`, общие инструменты и последний лог загрузки в `shared\`.

## 5. Правила

- **Загрузки по одной.** Перед загрузкой создать замок `D:\OpenHood\p01-load.lock`, после — удалить. Не загружать, пока запущена оригинальная игра или объявлена пауза (общий DCCache).
- **Чистая комната.** Дизассемблированный и декомпилированный код только локально (scratch-каталоги), в репозиторий — собственные спецификации на русском и свой код. Адреса функций TS3W в спецификациях допустимы как ссылки.
- **EA-ассеты** и снимки экрана в репозиторий не коммитятся.
- Не трогать `D:\OpenHood\openhood` (рабочая копия другого потока) и `Options.ini`. Не будить монитор владельца. Компьютер общий: останавливать только свои процессы.
- Коммиты: `P01 <English summary>`, автор `Asofwar`, без атрибуции агентов, без force-push и rebase.

## 6. Ветки и PR

- Сводный перенос P01 вошёл в `main` с [#70](https://github.com/Asofwar/openhood/pull/70). Дальнейшие задачи открываются прямо в `main`.
- Сведения о стенах, комнатах и освещении из прежней ветки `p01/main-sync` см. в [заметках по освещению](handoff/lot-lighting.md).
- `p01/rs-tunnels` и материалы `p01/rs-walk` учтены в [подключённом планировщике](handoff/p01-route-search.md).
- `p01/hud`, `p01/hud2`, `p01/sim-models`, `p01/route-core`, `p01/getobjects` — влиты в perf.
- `p01/ui-props` — один WIP-коммит (модель полей эффектов в `windows.rs`, не собирается, не влит), см. [handoff/p01-activation.md](handoff/p01-activation.md).
- Актуальный статус веток проверяется в [списке PR](https://github.com/Asofwar/openhood/pulls). Отдельные направления — #158 (TerrainLightProbe), #75 (CI) и #73 (P02 AOT-кэш сборок).

## 7. Заметки направлений

- [handoff/p01-route-search.md](handoff/p01-route-search.md) — подключение планировщика, проверенные маршруты и ограничения диагностики.
- [handoff/p01-activation.md](handoff/p01-activation.md) — активация мира: UI-нативы, сетка, эффекты, ближайшие шаги.
- [handoff/render-realign.md](handoff/render-realign.md) — рендер участков и согласование с main (направление realign).
- [handoff/p01-queries-placement.md](handoff/p01-queries-placement.md) — запросы объектов (InRange/OnLot) и размещение; кэш запросов и точные правила лежат в черновом PR #160.
- [handoff/lot-lighting.md](handoff/lot-lighting.md) — освещение участков и помещений.
- [handoff/audio.md](handoff/audio.md) — звук и луч фокуса.
- [handoff/p04-parallel.md](handoff/p04-parallel.md) — P04, многопоточная нативная сторона: готовый механизм и что осталось подключить.
