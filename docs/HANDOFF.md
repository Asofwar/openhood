# Передача проекта OpenHood

Документ описывает состояние на 12 декабря 2026 года, момент паузы. Цель — чтобы следующий исполнитель мог продолжить без чтения истории переписки. Подробности по отдельным направлениям лежат в `docs/handoff/` (раздел «Заметки направлений» в конце).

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
- Модели симов: **54 собрано, 0 ошибок** (наряды берутся из потока службы симов в пакете слота, см. [formats/save-sim-outfits.md](formats/save-sim-outfits.md)). Готовность сцены (`GameUtils_WaitForSceneReadiness`, маска 0x200000) — **137 мс** вместо прежнего ожидания 60 с.
- Кадр сохранённого участка, частицы, пешеходные пути улиц.
- HUD: сервис локализованных строк, EAText (деньги, числа, время, сравнение строк), кнопки и эффекты, таблица ячеек сетки, выделение и прокрутка сетки, поля изображений drawable.
- Запросы: `Query_GetObjects` и подсчёты по точным таблицам симулятора; маршрут `Route` (кадр, `GetDestPoint`, `Stop`); остальное — см. счётчики.

### Последние счётчики неподдержанных вызовов (загрузка на `b29e317` без последнего коммита hud2)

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

Ошибок в скриптах — 2 (обе `FillBarController.RefreshBar` при заполнении сетки отношений). Активация мира останавливается на первом неподдержанном вызове: `Saved world activation requested an unsupported native operation`.

Важно: отладочная сборка `oh-scriptcore` слишком медленна для этой загрузки. Запросы `Query_GetObjectsInRange` занимают ~111 мс на вызов, задача 1025 не укладывается в бюджет прохода (TimeoutException). Загружать нужно с `CARGO_PROFILE_DEV_OPT_LEVEL=2`. Направление звука сделало кэш запросов (840 вызовов: 24 с → 0,5 с в отладке), его PR идёт отдельно.

### Освещение

Освещение участков и помещений ведёт направление звука/размещения (`crates/world/lot_lighting*`, `crates/ui/src/lot_data/*`). Ветка `p01/main-sync` переносит в perf модель стен main (призма 0,15 м, `RoomSurfaces`, `PartLighting`) с сохранением высот стен под крышей, на которых держится звуковой луч фокуса (#110/#111).

## 3. Открытая работа по приоритету

1. **Поиск маршрута TS3W** → `Route_ReplanFromPosition` (11). Сейчас перепланирование идёт через упрощённый `WalkSearch` (`route_plan/walk_search.rs`); точный поиск собирается в `route_search/` за трейтом `RouteSearch`. Готовые части и ветки — в [handoff/p01-route-search.md](handoff/p01-route-search.md). Порядок: влить ветки поиска, перенести классификацию точки и высоту маршрутизации, потом обход порталов, план пути и подпути, затем заменить `WalkSearch::new` в `saved_native_reader::replan_saved_route` на `TsRouteSearch`.
2. **UI-нативы, всплывшие после HUD** (таблица выше). Разбор каждой функции и незаконченный патч модели эффектов — в [handoff/p01-activation.md](handoff/p01-activation.md).
3. **Наряды симов** — сделано, проверить на следующей загрузке, что не регрессировало.
4. **InRange/OnLot** — черновой PR #160 (ветка `claude/project-thread-fg9dlp`): кэш запросов (840 вызовов InRange: 24 с → 0,5 с в отладке) и точные правила InRange/OnLot. Не влит: нужен прогон пяти проверок с нативными заглушками на ПК и проверочная загрузка, затем сравнить счётчики InRange/OnLot и время загрузки. См. [handoff/p01-queries-placement.md](handoff/p01-queries-placement.md).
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

- `perf/p01-profiling` — основная ветка P01, PR #70 (перенацелен на `main`).
- `p01/main-sync` — слияние `main` в perf (модель стен, комнаты, крыши, дальние модели); после пяти проверок и загрузки вливается в perf.
- Ветки поиска маршрута: готовые влиты в perf (поиск ещё не подключён), `p01/rs-tunnels` и `p01/rs-walk` — нет; см. [handoff/p01-route-search.md](handoff/p01-route-search.md).
- `p01/hud`, `p01/hud2`, `p01/sim-models`, `p01/route-core`, `p01/getobjects` — влиты в perf.
- `p01/ui-props` — один WIP-коммит (модель полей эффектов в `windows.rs`, не собирается, не влит), см. [handoff/p01-activation.md](handoff/p01-activation.md).
- Открытые PR на момент паузы: #160 (черновик: кэш запросов и точные InRange/OnLot, см. выше), #155 (освещение объектов в помещениях), #156 (фронтоны как стены), #79 (P04 детерминированное параллельное выполнение), #75 (CI), #73 (P02 AOT-кэш сборок).

## 7. Заметки направлений

- [handoff/p01-route-search.md](handoff/p01-route-search.md) — поиск маршрута TS3W: что перенесено, ветки, что осталось.
- [handoff/p01-activation.md](handoff/p01-activation.md) — активация мира: UI-нативы, сетка, эффекты, ближайшие шаги.
- [handoff/render-realign.md](handoff/render-realign.md) — рендер участков и согласование с main (направление realign).
- [handoff/p01-queries-placement.md](handoff/p01-queries-placement.md) — запросы объектов (InRange/OnLot) и размещение; кэш запросов и точные правила лежат в черновом PR #160.
- [handoff/lot-lighting.md](handoff/lot-lighting.md) — освещение участков и помещений.
- [handoff/audio.md](handoff/audio.md) — звук и луч фокуса.
- [handoff/p04-parallel.md](handoff/p04-parallel.md) — P04, многопоточная нативная сторона: готовый механизм и что осталось подключить.
