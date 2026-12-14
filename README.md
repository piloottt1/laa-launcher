# LAA Launcher

**LAA Launcher** устанавливает сборки Minecraft из каталога LAA Packs и поддерживает их в актуальном состоянии. Выбери сборку, настрой аккаунт и нажми «Установить и играть». Нужную Java и игровые библиотеки лаунчер скачает сам.

![Главное окно LAA Launcher с выбранной сборкой GT New Horizons](docs/screenshots/launcher.webp)

## Как начать играть

1. Скачай архив **LAA Launcher для Windows x64** из [релизов LAA Packs](https://github.com/piloottt1/laa-packs/releases), распакуй его в отдельную папку и запусти `laa-launcher.exe`.
2. В «Настройках» выбери **«По нику»** или **Ely.by**. Если уже играл на сервере с входом по нику, используй прежний ник. Для Ely.by подтверди вход в браузере.
3. Выбери сборку и нажми **«Установить и играть»**. При первом запуске игра может открываться дольше: лаунчер скачивает сборку, Java и библиотеки.

## Настройки и обновления

В настройках можно изменить выделенную память, язык и цвет интерфейса. Сборки обновляются при запуске. Лаунчер создаёт резервную копию перед обновлением сборки и переносит сохранения, изменённые настройки и дополнительные моды по правилам пакета.

<details>
<summary>Скриншоты настроек и обновления сборки</summary>

![Настройки аккаунта, памяти, языка и внешнего вида](docs/screenshots/settings.webp)

![Окно обновления GT New Horizons с индикатором скачивания](docs/screenshots/updating.webp)

</details>

Сборки, настройки и игровые данные хранятся в папке `data` рядом с лаунчером. Если переносишь лаунчер на другой диск, перенеси всю папку.

Готовый архив проверен на Windows x64. Исходники для Linux и macOS проверяются в CI.

### Видео на Linux и macOS

Для воспроизведения видео в карточках сборок и импорта видео в редактор нужен FFmpeg. Для запуска Minecraft и просмотра карточек из SVG он не требуется. Linux и macOS ищут `ffmpeg` в `PATH`.

- Ubuntu и Debian — `sudo apt install ffmpeg`
- macOS с Homebrew — `brew install ffmpeg`

Если FFmpeg установлен в другой папке, укажи полный путь к нему в переменной окружения `LAA_FFMPEG`.

## Репозиторий

Интерфейс написан на Rust и Slint. Игру запускает форк PineconeMC. Отдельный Pack Editor позволяет менять оформление сборок и настраивать сплеши.

| Путь | Содержимое |
| --- | --- |
| [`src/`](src/) и [`pack-editor/`](pack-editor/) | Лаунчер, помощник обновления и редактор сборок. |
| [`docs/pack-format-v3.md`](docs/pack-format-v3.md) | Формат каталога, профиля оформления и обновлений сборок. |
| [`old/`](old/) | Предыдущий веб-лаунчер на Electron и React. |

Каталог сборок, переводы и файлы для скачивания находятся в отдельном репозитории [laa-packs](https://github.com/piloottt1/laa-packs). Код PineconeMC поддерживается в [laa-pinecone](https://github.com/piloottt1/laa-pinecone).

## Разработка

Установи стабильный Rust и запусти из корня репозитория:

```sh
cargo test --workspace --locked
cargo build --workspace --locked
```

Для портативного архива нужен [релизный PineconeMC нашего форка](https://github.com/piloottt1/laa-pinecone/actions/workflows/build.yml) в папке `pinecone` внутри каталога зависимостей. Проверь, что справка PineconeMC `--help` содержит `--laa-login`, `--profile-id` и `--quiet-launch`: обычный PineconeMC не поддерживает прямой вход Ely.by из LAA Launcher. В Windows видео воспроизводится через Media Foundation. FFmpeg в архив не входит: редактор сборок скачивает его при первом запуске для импорта видео.

```sh
python scripts/package.py --vendor-root C:/path/to/dependencies --output release
```

Java и игровые данные в исходники и архив лаунчера не входят. Java скачивается при первом запуске в `bin/java`, а сборки и настройки хранятся в `data`. Подробности о сборке, каталоге и редакторе — в [документации формата сборок](docs/pack-format-v3.md).

## Лицензия

Исходники LAA Launcher распространяются по [GPL-3.0-only](LICENSE). У встроенных шрифтов есть собственные лицензии в [`third-party/fonts/`](third-party/fonts/). Сведения о FFmpeg находятся в [`third-party/ffmpeg.txt`](third-party/ffmpeg.txt). Minecraft, GT New Horizons, Java и PineconeMC распространяются отдельно на условиях своих правообладателей.
