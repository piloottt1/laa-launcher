# LAA Launcher

Портативный лаунчер для Minecraft-сборок LAA. Выбираешь сборку, входишь по нику или через Ely.by и запускаешь игру. Лаунчер сам скачивает нужную Java, проверяет файлы сборки и устанавливает обновления.

**Нативный интерфейс на Rust и Slint** сохраняет зелёный стиль LAA Launcher и работает без встроенного браузера. Minecraft запускает [наш форк PineconeMC](https://github.com/piloottt1/laa-pinecone).

## Что умеет

- Показывает несколько сборок из публичного каталога [LAA Packs](https://github.com/piloottt1/laa-packs).
- Устанавливает и обновляет сборки с проверкой размера и SHA-256 скачанных архивов.
- При обновлении сохраняет изменённые игроком файлы и дополнительные моды, создаёт резервную копию и отчёт о конфликтах.
- Поддерживает вход по нику и Ely.by, выбор памяти и языка. Можно использовать цвет сборки или выбрать свой акцентный цвет для всего интерфейса.
- Включает отдельный редактор оформления: слои, изображения, GIF, видео, шрифты, переводы и случайные надписи.
- Обновляет сам лаунчер отдельно от сборок и не заменяет папку `data` с пользовательскими данными.

## Скачать

Готовые архивы публикуются в [релизах LAA Packs](https://github.com/piloottt1/laa-packs/releases). Распакуй архив лаунчера в отдельную папку и запусти `laa-launcher.exe`. Сборки Minecraft скачиваются при первом запуске.

Сейчас выпуск для Windows x64 проверен локально. Код для Linux и macOS собирается в CI; готовые архивы для этих систем появятся после проверки PineconeMC и запуска игры на каждой платформе.

## Репозиторий

| Путь | Содержимое |
| --- | --- |
| [`native/`](native/) | Актуальный лаунчер, редактор сборок и помощник обновления на Rust и Slint. |
| [`native/docs/pack-format-v3.md`](native/docs/pack-format-v3.md) | Формат каталога, профиля оформления и обновлений сборок. |
| [`old/`](old/) | Предыдущий веб-интерфейс на Electron и React. Он оставлен для истории и сравнения дизайна. |

Каталог сборок, переводы и файлы для скачивания находятся в отдельном репозитории [laa-packs](https://github.com/piloottt1/laa-packs). Код PineconeMC поддерживается в [laa-pinecone](https://github.com/piloottt1/laa-pinecone).

## Разработка

Установи стабильный Rust и запусти из корня репозитория:

```sh
cargo test --workspace --manifest-path native/Cargo.toml --locked
cargo build --workspace --manifest-path native/Cargo.toml --locked
```

Для портативного архива нужен [релизный PineconeMC нашего форка](https://github.com/piloottt1/laa-pinecone/actions/workflows/build.yml) в `vendor/pinecone`. Проверь, что справка PineconeMC `--help` содержит `--laa-login`, `--profile-id` и `--quiet-launch`: обычный PineconeMC не поддерживает прямой вход Ely.by из LAA Launcher. В Windows видео воспроизводится через Media Foundation. FFmpeg в архив не входит: редактор сборок скачивает его при первом запуске для импорта видео.

```sh
python native/scripts/package.py --vendor-root vendor --output release
```

Java и игровые данные в исходники и архив лаунчера не входят. Java скачивается при первом запуске в `bin/java`, а сборки и настройки хранятся в `data`. Подробности о сборке, каталоге и редакторе — в [документации нативной версии](native/README.md).

## Лицензия

Исходники LAA Launcher распространяются по [GPL-3.0-only](LICENSE). У встроенных шрифтов есть собственные лицензии в [`native/third-party/fonts/`](native/third-party/fonts/). Сведения о FFmpeg находятся в [`native/third-party/ffmpeg.txt`](native/third-party/ffmpeg.txt). Minecraft, GT New Horizons, Java и PineconeMC распространяются отдельно на условиях своих правообладателей.
