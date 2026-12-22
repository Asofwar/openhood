# openhood

Движок жизненного симулятора с открытым кодом на Rust, совместимый с данными **The Sims 3**. Сам по себе он не содержит ресурсов игры: при запуске он читает файлы из купленной копии, установленной у пользователя. Подход тот же, что у [OpenMW](https://openmw.org) и [OpenRCT2](https://openrct2.io).

> openhood не связан с Electronic Arts и Maxis и не одобрен ими. The Sims является товарным знаком Electronic Arts Inc.

## Цели

- Точно повторить поведение оригинальной игры (восстанавливаем по наблюдению, без кода EA).
- Работать быстрее оригинала: многопоточность, стриминг мира, разная детализация симуляции для близких и дальних участков.
- Поддержать ресурсы базовой игры, дополнений и пользовательский контент (.package).

## Статус

Ранний этап. Сейчас пишется `s3inspect`, инструмент для чтения .package. План в [docs/roadmap.md](docs/roadmap.md).

## Сборка

```sh
cargo build --workspace
cargo run -p oh-tools --bin s3inspect -- --help
```

Путь к установленной игре задаётся переменной `OPENHOOD_GAME_DIR`.

## Инспектор пакетов

```sh
cargo run -p oh-tools --bin s3inspect -- list input.package
cargo run -p oh-tools --bin s3inspect -- list input.package --type 0xA --json
cargo run -p oh-tools --bin s3inspect -- extract input.package 0000000A:00000000:0000000000000001 -o resource.bin
cargo run -p oh-tools --bin s3inspect -- extract-all input.package -o extracted --type 0xA
cargo run --release -p oh-tools --bin s3inspect -- stats "путь к установленной игре"
cargo run --release -p oh-tools --bin s3inspect -- vfs-stats "путь к установленной игре"
cargo run --release -p oh-tools --bin s3inspect -- strings "путь к установленной игре" --lang ru --find "стол"
cargo run --release -p oh-tools --bin s3inspect -- texture "путь к установленной игре" 00B2D882:00000000:0000000000000001 -o preview.png
```

`--json` выдаёт по одному JSON-объекту на строку. `stats` читает индексы пакетов, показывает суммарные размеры и 20 самых частых типов. Для несжатых записей в сумму размера в памяти входит фактический размер ресурса. При ошибках чтения команда печатает сводку и возвращает ненулевой код.

`extract-all` использует TGI как имя файла. На Windows разделители в имени заменяются на `_`. Извлечение сохраняет существующие файлы. Держи извлечённые ресурсы вне репозитория.

`vfs-stats` показывает число пакетов по источникам, уникальные ключи, перекрытия и время холодного и повторного построения индекса. Корень профиля с пользовательским контентом задаётся через `OPENHOOD_USER_DIR` или `--user-dir`. Правила загрузки описаны в [заметке об установке](docs/formats/install-layout.md).

`list` и `stats` показывают имена известных типов рядом с идентификаторами. `strings` принимает код языка и выводит найденные строки в терминал.

`texture` экспортирует DDS-ресурс с указанным TGI в PNG для локального просмотра. `--mip` выбирает уровень, по умолчанию используется уровень 0. Держи PNG из установленных пакетов вне репозитория.

## Просмотр участка

```powershell
cargo run --release -p oh-tools --bin viewer -- --lot demo:courtyard
```

Демо открывается без установки игры. [Управление, свой участок и снимок](docs/viewer-lot.md).

## Документы

- [Архитектура](docs/architecture.md)
- [Правила clean-room](docs/clean-room.md): обязательны для всех, кто присылает код
- [Дорожная карта](docs/roadmap.md)
- [Проверка на установленной игре](docs/installed-tests.md)
- [AGENTS.md](AGENTS.md): правила для ИИ-агентов (Codex и др.)
- [prompts/](prompts/): готовые задачи для агентов по этапам

## Лицензия

GPL-3.0-or-later, см. [LICENSE](LICENSE).
