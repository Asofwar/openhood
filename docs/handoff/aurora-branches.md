# Aurora Skies на другом ПК

**13 декабря 2026 года. Разработка на паузе.** После возобновления работы начните с [`wip/aurora/resume`](https://github.com/Asofwar/openhood/tree/wip/aurora/resume). Код для совместной проверки — `bd8b2372b6`. Ветка уже содержит [#330](https://github.com/Asofwar/openhood/pull/330), очередь 01–16, запрос пересечения с контуром предмета (17) и отрисовку царапин (18). Повторно накладывать их не нужно. Ветки 19–24 в `resume` не включены.

## Как забрать исходники

Windows x64, PowerShell 7, Git. Выберите свободное имя каталога. В среде с RTK добавьте `rtk proxy` перед каждым вызовом Git.

```powershell
git clone --branch wip/aurora/resume https://github.com/Asofwar/openhood.git OpenHood-Resume
if ($LASTEXITCODE) { throw 'Клонирование прервано' }
Set-Location -LiteralPath ./OpenHood-Resume
git status --short --branch
git branch --remotes --list 'origin/wip/aurora/*'
git merge-base --is-ancestor bd8b2372b63f74474d6f939ee9f1034e3fb2b2ed HEAD
if ($LASTEXITCODE) { throw 'Проверьте ветку и историю загрузки' }
```

Для существующей копии достаточно получить ссылки командой `git fetch origin "refs/heads/wip/aurora/*:refs/remotes/origin/wip/aurora/*"`. Сначала проверьте `git status`. Рабочую копию с незавершёнными правками оставьте на её ветке. Для эксперимента в чистой копии можно создать новую ветку от нужного `origin/wip/aurora/…`.

Git содержит исходники и описания проверок. На другом ПК понадобятся собственная установка 1.67.2, мир, профиль, сохранение с активной семьёй, Mono и свежая генерация нативных привязок. Сгенерированные файлы, скриншоты, установку и сохранение в Git не переносили. [Состояние рабочего дерева `stage-7/transport`](https://github.com/Asofwar/openhood/tree/checkpoint/stage-7-transport) уже сохранено отдельно и не требуется для Aurora.

**Первая проверка** — [собрать мост и подтвердить приход сима по команде «Идти сюда»](p01-aurora-live.md#запуск-из-исходников). Затем повторить без ручного ввода. При остановке записать первый отказ и такт. [Профиль на 50 игровых часов](p01-aurora-live.md#полный-профиль-и-следующие-этапы) остаётся открытым. Не запускайте две загрузки P01 или P01 одновременно с исходной игрой из-за общего DCCache.

## Ветки и зависимости

В таблице `main` означает [`625dcbdb`](https://github.com/Asofwar/openhood/commit/625dcbdb3a0053c00fde1101b5bcf7c32005501f). База 00 соединяет этот срез документации с уже опубликованной веткой #330. Каждая следующая ветка до 16 включительно добавляет одну задачу к предыдущей. Для отдельных изменений сравнивайте ветку с указанной основой. Например, в 17 нужен только запрос пересечения, в 18 только отрисовка.

Для переноса на другом ПК используйте колонку «SHA в GitHub». Прежние SHA оставлены для сопоставления с локальными отчётами. История подготовлена поверх опубликованного кода без промежуточных трассировок из рабочих деревьев. Прежние SHA могут отсутствовать в клоне.

| Ветка после `wip/aurora/` | Основа | SHA в GitHub | Прежние SHA | Содержимое |
| --- | --- | --- | --- | --- |
| [`00-base`](https://github.com/Asofwar/openhood/tree/wip/aurora/00-base) | `main` + [#330](https://github.com/Asofwar/openhood/pull/330) | [`f2bc94f350`](https://github.com/Asofwar/openhood/commit/f2bc94f3502deeb1b607b320a21c6547140c491e) | `cbcdb255` | База для P01 с открытым #330 |
| [`01-rig-ik-chains`](https://github.com/Asofwar/openhood/tree/wip/aurora/01-rig-ik-chains) | `00` | [`fef376ba64`](https://github.com/Asofwar/openhood/commit/fef376ba64eaee8784d09598419de4d2b31d0d47) | `d7806dea`, `bd4220dd` | Цепи IK из RIG |
| [`02-clip-ik-targets`](https://github.com/Asofwar/openhood/tree/wip/aurora/02-clip-ik-targets) | `01` | [`11c8d953fd`](https://github.com/Asofwar/openhood/commit/11c8d953fd940c3132b89229a3df1e0cc0a19023) | `365e3ca7` | Цели IK из CLIP |
| [`03-terrain-surface-index`](https://github.com/Asofwar/openhood/tree/wip/aurora/03-terrain-surface-index) | `02` | [`0cf6596a09`](https://github.com/Asofwar/openhood/commit/0cf6596a098eb30e968dcc8d45cea92982aaad19) | `85e56776` | Материал поверхности мира и участка |
| [`04-jazz-prop-actors`](https://github.com/Asofwar/openhood/tree/wip/aurora/04-jazz-prop-actors) | `03` | [`7bd53f9304`](https://github.com/Asofwar/openhood/commit/7bd53f9304f054f71530123ef5ddabb3c2f7b72b) | `75fea685` | Реквизит в ролях JAZZ |
| [`05-ik-joint-solver`](https://github.com/Asofwar/openhood/tree/wip/aurora/05-ik-joint-solver) | `04` | [`4b39ce6a0e`](https://github.com/Asofwar/openhood/commit/4b39ce6a0e7f4b9bf35962870777380ada9b8d6e) | `73cc0010` | Решение цепей IK |
| [`06-sim-frame-translations`](https://github.com/Asofwar/openhood/tree/wip/aurora/06-sim-frame-translations) | `05` | [`f480932067`](https://github.com/Asofwar/openhood/commit/f480932067dd0cf8bd0dc16aa29d6ebbcf750be5) | `83c8038a` | Положения суставов в кадре V4 |
| [`07-standalone-task-lookup`](https://github.com/Asofwar/openhood/tree/wip/aurora/07-standalone-task-lookup) | `06` | [`74a0795b5d`](https://github.com/Asofwar/openhood/commit/74a0795b5d46ba836c144d02c4cb686f80360a3e) | `dac44e34` | Прокси самостоятельных задач |
| [`08-swarm-model-motion`](https://github.com/Asofwar/openhood/tree/wip/aurora/08-swarm-model-motion) | `07` | [`3e75f94a46`](https://github.com/Asofwar/openhood/commit/3e75f94a4603ef4201e93b19d8446627e02117df) | `9b62030e`, `fd177d13` | Анимированные модели эффектов |
| [`09-swarm-model-pick-override`](https://github.com/Asofwar/openhood/tree/wip/aurora/09-swarm-model-pick-override) | `08` | [`d624bb90e6`](https://github.com/Asofwar/openhood/commit/d624bb90e62cc99176a22d7c13efb6292aee7aa5) | `4081e29e`, `8ee60f7c` | Выбор объектов по маскам эффектов |
| [`10-placement-on-world-crossing`](https://github.com/Asofwar/openhood/tree/wip/aurora/10-placement-on-world-crossing) | `09` | [`f2a2fa7f2b`](https://github.com/Asofwar/openhood/commit/f2a2fa7f2b9109c648178c348a24d2dd99f72821) | `995f62cd`, `3161d221` | Поиск места при пересечении границы участка |
| [`11-entry-slot-position`](https://github.com/Asofwar/openhood/tree/wip/aurora/11-entry-slot-position) | `10` | [`bfb099dc36`](https://github.com/Asofwar/openhood/commit/bfb099dc369aa7638e950fe2f6dc3c5532ee1da3) | `c77cef8d`, `7f5db7b5` | Позиция входного слота для персонажа |
| [`12-swarm-attachment-translation`](https://github.com/Asofwar/openhood/tree/wip/aurora/12-swarm-attachment-translation) | `11` | [`af8a435bb5`](https://github.com/Asofwar/openhood/commit/af8a435bb52dff17df9318fcb68884a4e2ab66c6) | `3d488fe2`, `d95d0ac3` | Привязка эффектов к перемещению сустава |
| [`13-route-slot-obstruction`](https://github.com/Asofwar/openhood/tree/wip/aurora/13-route-slot-obstruction) | `12` | [`6b0783dfaf`](https://github.com/Asofwar/openhood/commit/6b0783dfaff9be00f7b80b9d810eee1c7aaeced5) | `9f833ca0`, `ac5bcbfe` | Причины блокировки слотов маршрута |
| [`14-pose-ik-tracks`](https://github.com/Asofwar/openhood/tree/wip/aurora/14-pose-ik-tracks) | `13` | [`3faa896858`](https://github.com/Asofwar/openhood/commit/3faa896858aca99d2907540f30f2338a3b1bd2f3) | `156cb2d6`, `faaa587d` | Слои анимации и маски для IK |
| [`15-object-footprint-extents`](https://github.com/Asofwar/openhood/tree/wip/aurora/15-object-footprint-extents) | `14` | [`38b63f037f`](https://github.com/Asofwar/openhood/commit/38b63f037f04973e78c7167797c2ed21dc72b2a8) | `33277d8b`, `1f55729f` | Границы именованных контуров |
| [`16-scratch-material-queue`](https://github.com/Asofwar/openhood/tree/wip/aurora/16-scratch-material-queue) | `15` | [`e2298cdb38`](https://github.com/Asofwar/openhood/commit/e2298cdb38fc21eda172de740bb07f14377f90f9) | `df5398d5`, `c4120742` | Очередь смены материала предмета |
| [`17-sim-overlap`](https://github.com/Asofwar/openhood/tree/wip/aurora/17-sim-overlap) | `15` | [`1a2a2bef61`](https://github.com/Asofwar/openhood/commit/1a2a2bef612397d231cdaa77f7ecce25563857ee) | `99cce8f2` | Пересечение симов с контуром предмета |
| [`18-scratch-render`](https://github.com/Asofwar/openhood/tree/wip/aurora/18-scratch-render) | `16` | [`62e2aa13ed`](https://github.com/Asofwar/openhood/commit/62e2aa13ed5f1cfa6780bb71bb354bccd6d03684) | `c138780d` | Царапины на моделях разных уровней детализации |
| [`19-window-intervals`](https://github.com/Asofwar/openhood/tree/wip/aurora/19-window-intervals) | `16` | [`79d8d27aeb`](https://github.com/Asofwar/openhood/commit/79d8d27aeb1b549f7b3f8bf296d7271360a4830e) | `76b2b581` | Измерение интервалов окна в CSV |
| [`20-jazz-ik`](https://github.com/Asofwar/openhood/tree/wip/aurora/20-jazz-ik) | `15` | [`b749f98d3b`](https://github.com/Asofwar/openhood/commit/b749f98d3bf654c7ab5ff499dfc4e43d0616d963) | `811503ee`, `e60a9dd0`, `dea526e9` | Привязки JAZZ к суставам и расчёт позы |
| [`21-scratch-diagnostics`](https://github.com/Asofwar/openhood/tree/wip/aurora/21-scratch-diagnostics) | `06` | [`ce23929267`](https://github.com/Asofwar/openhood/commit/ce2392926766a1c197fe4c4975bae579007ed2ab) | `bafcdb97`, `b281c924`, `f45d9395` | Контрольная ветка с диагностикой размещения и царапин |
| [`22-p02-aot`](https://github.com/Asofwar/openhood/tree/wip/aurora/22-p02-aot) | `main` | [`295550b5d5`](https://github.com/Asofwar/openhood/commit/295550b5d53b3680a1d7563e3d75760642de66c3) | `e3a3ce66`, `a502cae9` | AOT для профиля P02 на отдельной базе |
| [`23-household-clock`](https://github.com/Asofwar/openhood/tree/wip/aurora/23-household-clock) | `main` | [`66e6b2e5f7`](https://github.com/Asofwar/openhood/commit/66e6b2e5f75277f2e4f50ac0f6476aaac319d68b) | `c1b4ced7` | Изоляция таймера Lua в тесте сохранения семьи |
| [`24-vegetation-notes`](https://github.com/Asofwar/openhood/tree/wip/aurora/24-vegetation-notes) | `main` | [`444ad85327`](https://github.com/Asofwar/openhood/commit/444ad85327b5e284bbc82bba47c464a6d3c2fe14) | `970f45a2` | Исследование 25 групп растений без готового изображения |

## Как продолжить отдельную задачу

- **16–18.** Ветка 16 соответствует локальным `p01/live-staging-71` и `p01/world-scratch-object`. Для 17 проверить положительное попадание и разные этажи. Для 18 проверить включение и снятие эффекта из живой симуляции на обоих уровнях детализации. В `resume` проверять обе операции вместе. На ветке 18 после переноса в `83f20af5fa` отдельно обновлено сравнение RGBA-пикселей в двух GPU-тестах. Перегенерировать привязки после переключения ветки.
- **19.** Локальная `p01/measure-window-delivery` перенесена в `f488d1a6c0`. Следующий коммит `79d8d27aeb` инициализирует часы в тесте. Для замера поверх `resume` применить оба коммита в отдельной ветке. Указать новый путь `OPENHOOD_LIVE_INTERVALS` вне Git. Файл создаётся без перезаписи. Колонки без заголовка идут в порядке `frame,pass,discard,hidden,width,height,ticks,seconds,speed,start,before,after,prepared,end`. Последние пять значений даны в микросекундах. [Методика](p01-aurora-live.md#измерение-окна).
- **20.** Локальная `p01/live-target-joints` перенесена последовательностью `40dbde5b37`, `61bf38ba80`, `6489ad4257`. При совмещении сохранены модули реквизита и целей. В `b749f98d3b` добавлено поле привязок в тест реквизита. Проверить снятие контроля после конца клипа и освобождение владельцев IK без LookAt.
- **21.** Контрольная серия `prf104` без прокси из 07. В этой ветке есть временный вывод причин отказа размещения. При обычной генерации диагностическая функция не вызывается, поэтому компилятор предупреждает о `dead_code`. Для диагностики на этой ветке создайте отдельную копию сгенерированного `native_stubs.rs` вне Git. В обработчике `World_ScratchObjectImpl` перед регистрацией неподдержанного вызова добавьте `crate::saved_native_reader::trace_scratch_owner(_arg0);` и укажите эту копию в `OPENHOOD_NATIVE_STUBS` при сборке. После проверки вернитесь к обычной генерации. Не переносить эти изменения в продукт.
- **22.** Обе локальные интеграции `perf/p02-aurora-local` и `perf/p02-compat-20261213` дают одинаковые изменения AOT. Ветка основана на указанном срезе `main`. Для сравнения с P01 перенести её изменение на тот же код симуляции, проверить зависимости, пересобрать кэш и использовать один сценарий. [Черновик #73](https://github.com/Asofwar/openhood/pull/73).
- **23–24.** Отдельные материалы по тесту сохранения и [отсутствующим моделям растений](https://github.com/Asofwar/openhood/blob/wip/aurora/24-vegetation-notes/docs/formats/speedtree-aurora.md). Не требуются для первого прогона.

## Проверки переноса

Проверено локально на Windows x64 при переносе исходников.

| Срез | Результат |
| --- | --- |
| `resume` | Форматирование и Clippy с предупреждениями как ошибками прошли. Тесты рабочей области — 2 262 прошли, 192 пропущены. |
| Нативный мост | Две генерации привязок. В `oh-scriptcore` с привязками прошли 1 923 теста, 95 пропущены. Clippy прошёл. Для `oh-compat` успешно выполнили 21 группу проверок, включая `SavedTaskResume` и `LegacyTask`. |
| Царапины | Отдельно прошли оба GPU-теста наложения, включая снятие эффекта на разных уровнях детализации. |
| 19, 20 и 22 | В 19 прошли 88 тестов приложения. В 20 прошли 1 918 тестов с нативными привязками. В 22 прошли 129 тестов приложения и хоста. Числа относятся к разным сборкам. |

Окно и сохранение для этой проверки не запускали. Интервалы кадров, прибытие сима и полный профиль предстоит проверить при возобновлении работы.

Ветки оставлены для продолжения работы. Для изменений в `main` сохранить порядок зависимостей, готовить отдельный PR на каждую задачу и дождаться успешного CI. Общую ветку `resume` целиком не сливать.

[Состояние живого режима и запуск](p01-aurora-live.md) · [Общая передача](../HANDOFF.md)
