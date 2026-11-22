# LAA Launcher

Портативный лаунчер сборок Minecraft на Electron и PineconeMC. Поддерживает вход по нику и Ely.by, выбор памяти, автоматическое обновление лаунчера и установленных сборок. Java 8, Java 25 и изменённый PineconeMC входят в выпуск. Публичный каталог сборок: [LAA Packs](https://github.com/piloottt1/laa-packs). Исходники PineconeMC для входа через Ely.by: [LAA Pinecone Backend](https://github.com/piloottt1/laa-pinecone).

## Разработка

Для сборки нужны Windows и Node.js 24. Скопируйте portable-сборку [LAA Pinecone Backend](https://github.com/piloottt1/laa-pinecone) в `vendor/pinecone`, Temurin JRE 8 в `vendor/java8`, Temurin JRE 25.0.5.1+2 или новее в `vendor/java25`. Эта версия Java 25 содержит исправление [CVE-2026-114938](https://adoptium.net/news/2026/11/temurin-november-2026-cspu-java4shell/). Затем:

```powershell
npm ci
npm run build
```

Готовая папка находится в `release/win-unpacked`. Архивы игр не входят в лаунчер. При первом запуске сборка скачивается из GitHub Releases по адресу из `catalog.json`, сверяется SHA-256 и распаковывается в `data/instances`.

## Публикация

Исходники лаунчера хранятся в приватном репозитории. ZIP лаунчера и ZIP каждой сборки загружаются в отдельные Releases публичного репозитория `laa-packs`. В `laa-packs/catalog.json` у каждой сборки укажите `java: 8` или `java: 25`, версии, ссылки, размеры и SHA-256 файлов. Новые сборки добавляются с уникальными `id` и `instanceId`. Архив сборки содержит `mmc-pack.json` и `instance.cfg` в корне.

Лаунчер проверяет каталог при старте. Обновление лаунчера сохраняет папку `data`. Обновление сборки распаковывает новый архив, сохраняет предыдущую копию в `data/backups`, переносит сохранения, карты, `options*.txt` и изменённые пользователем файлы в `.minecraft/config`. Конфиги, не изменённые игроком, обновляются из новой версии сборки. При отсутствии предыдущего архива все конфиги сохраняются.

Перед публикацией архива сборки удалите личные сохранения, карты, скриншоты и данные входа.

PineconeMC: <https://github.com/ElyPrismLauncher/Launcher>  
Изменённый PineconeMC: <https://github.com/piloottt1/laa-pinecone>
Temurin JRE: <https://adoptium.net/>
