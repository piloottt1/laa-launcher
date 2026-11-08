# LAA Launcher

Портативная оболочка для GT New Horizons 2.9.0. Интерфейс написан на React и Electron; игру запускает PineconeMC. Есть вход по нику и через Ely.by, предустановленный адрес сервера, выбор Java 25 и памяти.

## Разработка

Нужны Node.js 24, Python 3 с Pillow (только для пересоздания иконки) и Windows для сборки `.exe`.

```powershell
npm ci
npm run build:ui
```

Для полной сборки положите файлы в `vendor/`:

```text
vendor/
  pinecone/                # содержимое portable-архива PineconeMC
  java25/                  # распакованный Temurin JRE 25
  pack/
    GTNH-2.9.0/           # экземпляр с mmc-pack.json и instance.cfg
```

Затем запустите `npm run build`. Результат будет в `release/win-unpacked/`. Для пересоздания иконки выполните `python make_icon.py`.

Архив игры, Java, PineconeMC, результаты сборки и личные данные игроков исключены через `.gitignore`. Сборку GTNH нужно предоставить отдельно. При первом запуске лаунчер копирует её в папку `data/` рядом с `.exe`; при обновлении папку `data/` нужно сохранить.

PineconeMC: <https://github.com/ElyPrismLauncher/Launcher>

Temurin JRE: <https://adoptium.net/>
