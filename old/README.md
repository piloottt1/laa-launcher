# Предыдущий LAA Launcher

Здесь сохранён веб-интерфейс на Electron, React и Vite. Актуальная версия лаунчера находится в [`../native/`](../native/).

Для локальной сборки предыдущей версии нужны Node.js 24, PineconeMC в `vendor/pinecone` и Java в `vendor/java8` и `vendor/java25`. Из этой папки:

```sh
npm ci
npm run build
```

Папки `vendor`, `dist`, `release` и `data` не входят в Git. Старая версия использует прежний `catalog.json` из [laa-packs](https://github.com/piloottt1/laa-packs).
