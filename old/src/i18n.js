export const copy = {
  ru: {
    checking: 'Проверяю обновления', connectingCatalog: 'Подключаюсь к каталогу сборок…',
    ready: 'Готов к запуску', updatingLauncher: 'Обновляю лаунчер',
    downloadingLauncher: 'Скачиваю новую версию. Папка data сохранится.',
    updatingPacks: 'Обновляю сборки', preparingPacks: 'Подготавливаю установленные сборки…',
    checkFailed: 'Не удалось завершить проверку', accountConnected: 'Аккаунт подключён',
    preparing: 'Подготавливаю…', actionFailed: 'Не удалось выполнить действие',
    openingEly: 'Открываю вход Ely.by…', waitingEly: 'Ожидаю подтверждения входа на сайте Ely.by…',
    waitingElyStatus: 'Ожидаю подтверждения входа Ely.by…',
    settings: 'Настройки', minimize: 'Свернуть', maximize: 'Развернуть', close: 'Закрыть',
    packs: 'СБОРКИ', installed: 'Установлена', updateAvailable: 'Есть обновление',
    notInstalled: 'Не установлена', packVersion: 'СБОРКА', launchGame: 'Запускаю игру',
    play: 'Играть', installAndPlay: 'Установить и играть', setupEly: 'Подключить Ely.by',
    loadingCatalog: 'Загружаю каталог сборок…', parameters: 'ПАРАМЕТРЫ',
    byNick: 'По нику', playerNick: 'НИК ИГРОКА', enterNick: 'Введи свой ник',
    nickError: 'Ник должен содержать 3–16 латинских букв, цифр или подчёркиваний.',
    nickHint: 'Используй прежний ник — к нему привязан прогресс на сервере.',
    account: 'Аккаунт', elyViaPinecone: 'Вход через сайт Ely.by. Пароль в лаунчере не нужен.',
    switchEly: 'Сменить аккаунт Ely.by', connectEly: 'Войти через Ely.by',
    memory: 'ВЫДЕЛЕНО ОЗУ', openingPinecone: 'Открываю PineconeMC',
    pineconeSettings: 'Настройки PineconeMC ↗', dataPreserved: 'Папка data с играми и настройками сохранится.',
    language: 'ЯЗЫК ЛАУНЧЕРА', fallbackSplash: 'Пора обратно\nна сервер.', gb: 'ГБ'
  },
  en: {
    checking: 'Checking for updates', connectingCatalog: 'Connecting to the pack catalog…',
    ready: 'Ready to play', updatingLauncher: 'Updating launcher',
    downloadingLauncher: 'Downloading the new version. The data folder will be preserved.',
    updatingPacks: 'Updating packs', preparingPacks: 'Preparing installed packs…',
    checkFailed: 'Could not finish checking', accountConnected: 'Account connected',
    preparing: 'Preparing…', actionFailed: 'Could not complete the action',
    openingEly: 'Opening Ely.by sign-in…', waitingEly: 'Waiting for confirmation on Ely.by…',
    waitingElyStatus: 'Waiting for Ely.by sign-in confirmation…',
    settings: 'Settings', minimize: 'Minimize', maximize: 'Maximize', close: 'Close',
    packs: 'PACKS', installed: 'Installed', updateAvailable: 'Update available',
    notInstalled: 'Not installed', packVersion: 'PACK', launchGame: 'Launching game',
    play: 'Play', installAndPlay: 'Install and play', setupEly: 'Connect Ely.by',
    loadingCatalog: 'Loading pack catalog…', parameters: 'PREFERENCES',
    byNick: 'By nickname', playerNick: 'PLAYER NAME', enterNick: 'Enter your nickname',
    nickError: 'Use 3–16 Latin letters, digits, or underscores.',
    nickHint: 'Use your previous nickname to keep your server progress.',
    account: 'Account', elyViaPinecone: 'Sign in on Ely.by. No password is needed in the launcher.',
    switchEly: 'Switch Ely.by account', connectEly: 'Sign in with Ely.by',
    memory: 'ALLOCATED MEMORY', openingPinecone: 'Opening PineconeMC',
    pineconeSettings: 'PineconeMC settings ↗', dataPreserved: 'Your games and settings in the data folder will be preserved.',
    language: 'LAUNCHER LANGUAGE', fallbackSplash: 'Time to return\nto the server.', gb: 'GB'
  }
};

const statusEnglish = new Map([
  ['Сборка установлена.', 'Pack installed.'],
  ['Сборка обновлена. Предыдущая версия сохранена в backups.', 'Pack updated. Previous version saved in backups.'],
  ['Готов к запуску', 'Ready to play'],
  ['Можно запускать игру снова.', 'You can launch the game again.'],
  ['Обновление скачано. Лаунчер перезапустится.', 'Update downloaded. The launcher will restart.'],
  ['Скачиваю сборку…', 'Downloading pack…'],
  ['Распаковываю сборку…', 'Extracting pack…'],
  ['Переношу настройки игрока…', 'Preserving player settings…'],
  ['Скачиваю обновление лаунчера…', 'Downloading launcher update…'],
  ['Проверяю и распаковываю лаунчер…', 'Verifying and extracting launcher…'],
  ['Дождись завершения текущего действия', 'Wait for the current action to finish.'],
  ['Закрой игру и дождись завершения загрузок', 'Close the game and wait for downloads to finish.'],
  ['Сборка ещё не установлена', 'Pack is not installed yet.'],
  ['Сборка не найдена в каталоге', 'Pack not found in the catalog.'],
  ['Сначала войди через Ely.by в настройках лаунчера', 'Sign in with Ely.by from the launcher settings first.'],
  ['Аккаунт Ely.by не найден. Войди через Ely.by в настройках лаунчера', 'Ely.by account not found. Sign in from the launcher settings.'],
  ['Ник: 3–16 латинских букв, цифр или подчёркиваний', 'Nickname: 3–16 Latin letters, digits, or underscores.'],
  ['Неверный объём памяти', 'Invalid memory amount.'],
  ['Неверный способ входа', 'Invalid sign-in method.'],
  ['Неверный язык интерфейса', 'Invalid interface language.'],
  ['SHA-256 архива не совпадает с каталогом', 'Archive SHA-256 does not match the catalog.'],
  ['Формат accounts.json не распознан', 'accounts.json format is not recognized.']
]);

export function translateMessage(message, language) {
  if (language !== 'en' || !message) return message;
  const key = Object.keys(copy.ru).find(item => copy.ru[item] === message);
  if (key) return copy.en[key];
  if (statusEnglish.has(message)) return statusEnglish.get(message);
  return message
    .replace(/^Скачиваю сборку: /, 'Downloading pack: ')
    .replace(/^Распаковываю: /, 'Extracting: ')
    .replace(/^Лаунчер: /, 'Launcher: ')
    .replace(/^Обновляю (.+)…$/, 'Updating $1…')
    .replace(/^Запускаю (.+) через PineconeMC…$/, 'Launching $1 via PineconeMC…')
    .replace(/^PineconeMC завершился с кодом (\d+)\.$/, 'PineconeMC exited with code $1.');
}
