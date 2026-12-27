# LAA Launcher

[Read in English](README.en.md)

[Скачать лаунчер](https://github.com/piloottt1/laa-launcher/releases/latest) · [Сборки Minecraft](https://github.com/piloottt1/laa-packs) · [LAA Freesm](https://github.com/piloottt1/laa-freesm) · [Discord](https://discord.gg/wweVSEV5ng)

**LAA Launcher** устанавливает сборки Minecraft из каталога LAA Packs и поддерживает их в актуальном состоянии. Выбери сборку, настрой аккаунт и нажми «Установить и играть». Нужную Java и игровые библиотеки лаунчер скачает сам.

![Главное окно LAA Launcher с выбранной сборкой GT New Horizons](docs/screenshots/launcher.webp)

## Как начать играть

1. Скачай архив для своей системы из [релизов LAA Launcher](https://github.com/piloottt1/laa-launcher/releases/latest) и распакуй его в отдельную папку. На Windows открой `laa-launcher.exe`. На Linux запусти `./laa-launcher` из распакованной папки.
2. В «Настройках» выбери **«По нику»** или **Ely.by**. Если уже играл на сервере с входом по нику, используй прежний ник. Для Ely.by подтверди вход в браузере.
3. Выбери сборку и нажми **«Установить и играть»**. При первом запуске игра может открываться дольше: лаунчер скачивает сборку, Java и библиотеки.

## Настройки и обновления

В настройках можно изменить выделенную память, язык и цвет интерфейса. Сборки обновляются при запуске. Лаунчер создаёт резервную копию перед обновлением сборки и переносит сохранения, изменённые настройки и дополнительные моды по правилам пакета.

<details>
<summary>Обновление сборки</summary>


![Окно обновления GT New Horizons с индикатором скачивания](docs/screenshots/updating.webp)

</details>

Сборки, настройки и игровые данные хранятся в папке `data` рядом с лаунчером. Если переносишь лаунчер на другой диск, перенеси всю папку.

Для Linux используется один портативный ZIP x64 с glibc 2.39 или новее. Проверки запуска на Debian, Fedora и Arch находятся в [Linux portability](https://github.com/piloottt1/laa-launcher/actions/workflows/linux-portability.yml).

В архив лаунчера входит FFmpeg для воспроизведения видео в карточках и импорта видео в редактор. На Windows обе программы используют `bin/ffmpeg/ffmpeg.exe`.

Для обновления самого лаунчера на Linux распакуй новый ZIP отдельно и перенеси туда папку `data`.

## Репозиторий

Интерфейс написан на Rust и Slint. Игру запускает форк Freesm Launcher. Отдельный Pack Editor позволяет менять оформление сборок и настраивать сплеши.

| Путь | Содержимое |
| --- | --- |
| [`src/`](src/) и [`pack-editor/`](pack-editor/) | Лаунчер, помощник обновления и редактор сборок. |
| [`docs/pack-format-v3.md`](docs/pack-format-v3.md) | Формат каталога, профиля оформления и обновлений сборок. |
| [`old/`](old/) | Предыдущий веб-лаунчер на Electron и React. |

Каталог сборок, переводы и файлы для скачивания находятся в отдельном репозитории [laa-packs](https://github.com/piloottt1/laa-packs). Игра запускается через [LAA Freesm](https://github.com/piloottt1/laa-freesm), наш форк Freesm Launcher 3.0.0.

## Разработка

Установи стабильный Rust и запусти из корня репозитория:

```sh
cargo test --workspace --locked
cargo build --workspace --locked
```

Для портативного архива собери [LAA Freesm](https://github.com/piloottt1/laa-freesm/tree/36057f9b53a762c7605f9eb2ddd5b53d4a5dd664) с подмодулями и установи результат в `freesm` внутри каталога зависимостей. Проверь, что справка Freesm Launcher `--help` содержит `--laa-login`, `--profile-id` и `--quiet-launch`. Собери FFmpeg командой `bash scripts/build-ffmpeg.sh /path/to/dependencies/ffmpeg`. На Windows запусти её из MSYS2 UCRT64 с GCC, make и pkg-config.

```sh
python scripts/package.py --vendor-root C:/path/to/dependencies --output release
```

Java и игровые данные в исходники и архив лаунчера не входят. Java скачивается при первом запуске в `bin/java`, а сборки и настройки хранятся в `data`. Подробности о сборке, каталоге и редакторе — в [документации формата сборок](docs/pack-format-v3.md).

## Лицензия

Исходники LAA Launcher распространяются по [GPL-3.0-only](LICENSE). У встроенных шрифтов есть собственные лицензии в [`third-party/fonts/`](third-party/fonts/). Сведения о FFmpeg находятся в [`third-party/ffmpeg.txt`](third-party/ffmpeg.txt). Minecraft, GT New Horizons, Java и Freesm Launcher распространяются отдельно на условиях своих правообладателей.
