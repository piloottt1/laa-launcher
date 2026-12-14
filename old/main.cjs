const { app, BrowserWindow, ipcMain, shell } = require('electron');
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const { spawn } = require('node:child_process');
const { loadCatalog, readPackState, installPack } = require('./lib/updates.cjs');
const { stageLauncherUpdate } = require('./lib/self-update.cjs');

const NICK_RE = /^[A-Za-z0-9_]{3,16}$/;
const ELY_CLIENT_ID = 'laa-launcher3';
const portableRoot = app.isPackaged ? path.dirname(process.execPath) : __dirname;
const resourceRoot = app.isPackaged ? process.resourcesPath : path.join(__dirname, 'vendor');
const dataRoot = path.join(portableRoot, 'data');
let window;
let activeLaunch = false;
let activeUpdate = false;
let catalog;
let catalogOnline = false;

function isNewerVersion(candidate, current) {
  const next = String(candidate).split('.').map(Number);
  const now = String(current).split('.').map(Number);
  if (next.some(Number.isNaN) || now.some(Number.isNaN)) return candidate !== current;
  for (let i = 0; i < Math.max(next.length, now.length); i++) {
    if ((next[i] || 0) !== (now[i] || 0)) return (next[i] || 0) > (now[i] || 0);
  }
  return false;
}

function emit(message, kind = 'info') {
  if (window && !window.isDestroyed()) window.webContents.send('status', { message, kind });
}

function findFile(root, test, depth = 3) {
  if (depth < 0 || !fs.existsSync(root)) return null;
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    const full = path.join(root, entry.name);
    if (entry.isFile() && test(entry.name)) return full;
    if (entry.isDirectory()) {
      const found = findFile(full, test, depth - 1);
      if (found) return found;
    }
  }
  return null;
}

function binaries() {
  const pinecone = findFile(path.join(resourceRoot, 'pinecone'), n => /^(pineconemc|elyprismlauncher)\.exe$/i.test(n));
  if (!pinecone) throw new Error('В комплекте не найден PineconeMC.exe');
  return { pinecone };
}

function javaFor(pack) {
  const major = pack.java === 8 ? 8 : 25;
  const java = findFile(path.join(resourceRoot, `java${major}`), n => n.toLowerCase() === 'javaw.exe', 5);
  if (!java) throw new Error(`В комплекте не найдена Java ${major}`);
  return java;
}

function setConfigValue(text, key, value) {
  const line = `${key}=${value}`;
  const re = new RegExp(`^${key}=.*$`, 'm');
  return re.test(text) ? text.replace(re, line) : `${text.trimEnd()}\n${line}\n`;
}

async function prepareInstance(pack, java, maxMemory) {
  const target = path.join(dataRoot, 'instances', pack.instanceId);
  const config = path.join(target, 'instance.cfg');
  if (!fs.existsSync(config)) throw new Error('Сборка ещё не установлена');

  let text = await fs.promises.readFile(config, 'utf8');
  text = setConfigValue(text, 'OverrideJavaLocation', 'true');
  text = setConfigValue(text, 'JavaPath', java.replace(/\\/g, '/'));
  text = setConfigValue(text, 'OverrideMemory', 'true');
  text = setConfigValue(text, 'MinMemAlloc', '1024');
  text = setConfigValue(text, 'MaxMemAlloc', String(maxMemory));
  text = setConfigValue(text, 'LowMemWarning', 'false');
  await fs.promises.writeFile(config, text, 'utf8');
}

async function readSettings() {
  try { return JSON.parse(await fs.promises.readFile(path.join(dataRoot, 'launcher-settings.json'), 'utf8')); }
  catch { return {}; }
}

async function saveSettings(next) {
  await fs.promises.mkdir(dataRoot, { recursive: true });
  await fs.promises.writeFile(path.join(dataRoot, 'launcher-settings.json'), JSON.stringify(next, null, 2));
}

let settingsWrite = Promise.resolve();
function updateSettings(patch) {
  const write = settingsWrite.catch(() => {}).then(async () => saveSettings({ ...await readSettings(), ...patch }));
  settingsWrite = write;
  return write;
}

async function refreshCatalog() {
  const result = await loadCatalog(dataRoot, path.join(__dirname, 'catalog.default.json'));
  catalog = result.catalog;
  catalogOnline = result.online;
  return result;
}

async function getState() {
  if (!catalog) await refreshCatalog();
  const settings = await readSettings();
  const installed = await readPackState(dataRoot);
  for (const pack of catalog.packs) {
    if (!installed[pack.id] && fs.existsSync(path.join(dataRoot, 'instances', pack.instanceId, 'instance.cfg'))) {
      installed[pack.id] = { version: 'legacy', instanceId: pack.instanceId };
    }
  }
  const accountsFile = path.join(dataRoot, 'accounts.json');
  const elyAccountsUpdatedAt = fs.existsSync(accountsFile) ? fs.statSync(accountsFile).mtimeMs : 0;
  return { catalog, online: catalogOnline, installed, nick: settings.nick || '', memoryMb: settings.memoryMb || 6144, authMode: settings.authMode === 'ely' ? 'ely' : 'offline', language: settings.language === 'en' ? 'en' : 'ru', appVersion: app.getVersion(), launcherUpdateAvailable: isNewerVersion(catalog.launcher.version, app.getVersion()), elyAccounts: await elyAccounts(), elyAccountsUpdatedAt };
}

function selectedPack(id) {
  const pack = catalog?.packs.find(item => item.id === id);
  if (!pack) throw new Error('Сборка не найдена в каталоге');
  return pack;
}

async function installSelectedPack(id) {
  if (activeUpdate || activeLaunch) return { ok: false, error: 'Дождись завершения текущего действия' };
  activeUpdate = true;
  try {
    if (!catalog) await refreshCatalog();
    const pack = selectedPack(id);
    await installPack(pack, dataRoot, emit);
    return { ok: true, state: await getState() };
  } catch (error) {
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  } finally { activeUpdate = false; }
}

async function updateAllPacks() {
  if (activeUpdate || activeLaunch) return { ok: false, error: 'Дождись завершения текущего действия' };
  activeUpdate = true;
  try {
    if (!catalog) await refreshCatalog();
    const installed = await readPackState(dataRoot);
    for (const pack of catalog.packs) {
      const exists = fs.existsSync(path.join(dataRoot, 'instances', pack.instanceId, 'instance.cfg'));
      if (exists && installed[pack.id]?.version !== pack.version) {
        emit(`Обновляю ${pack.name}…`);
        await installPack(pack, dataRoot, emit);
      }
    }
    return { ok: true, state: await getState() };
  } catch (error) {
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  } finally { activeUpdate = false; }
}

async function preparePinecone(java) {
  await fs.promises.mkdir(dataRoot, { recursive: true });
  for (const name of ['PolyMC', 'MultiMC', 'Prism Launcher']) {
    const marker = path.join(dataRoot, `${name}_nomigrate.txt`);
    if (!fs.existsSync(marker)) await fs.promises.writeFile(marker, '');
  }
  const config = path.join(dataRoot, 'elyprismlauncher.cfg');
  const existing = fs.existsSync(config) ? await fs.promises.readFile(config, 'utf8') : null;
  let settings = existing ?? [
    'Language=ru',
    'IgnoreJavaWizard=true',
    'UserAskedAboutAutomaticJavaDownload=true',
    'IconTheme=pe_colored',
    'ApplicationTheme=dark',
    `JavaPath=${java.replace(/\\/g, '/')}`,
    ''
  ].join('\n');
  settings = setConfigValue(settings, 'ElyClientIDOverride', ELY_CLIENT_ID);
  if (settings !== existing) await fs.promises.writeFile(config, settings, 'utf8');
}

function offlineUuid(nick) {
  const hash = crypto.createHash('md5').update(`OfflinePlayer:${nick}`, 'utf8').digest();
  hash[6] = (hash[6] & 0x0f) | 0x30;
  hash[8] = (hash[8] & 0x3f) | 0x80;
  return hash.toString('hex');
}

async function ensureOfflineAccount(nick) {
  const file = path.join(dataRoot, 'accounts.json');
  let list = { formatVersion: 3, accounts: [] };
  if (fs.existsSync(file)) list = JSON.parse(await fs.promises.readFile(file, 'utf8'));
  if (list.formatVersion !== 3 || !Array.isArray(list.accounts)) throw new Error('Формат accounts.json не распознан');
  const existing = list.accounts.find(a => a.type === 'Offline' && a.profile?.name === nick);
  if (!existing) {
    list.accounts.push({
      type: 'Offline',
      ygg: { token: '0', iat: Math.floor(Date.now() / 1000), extra: { userName: nick, clientToken: crypto.randomUUID().replace(/-/g, '') } },
      profile: { id: offlineUuid(nick), name: nick, skin: { id: '', url: '', variant: '' }, capes: [] },
      active: !list.accounts.some(a => a.active)
    });
    await fs.promises.writeFile(file, JSON.stringify(list, null, 2), 'utf8');
  }
}

async function elyAccountName() {
  const file = path.join(dataRoot, 'accounts.json');
  if (!fs.existsSync(file)) throw new Error('Сначала войди через Ely.by в настройках лаунчера');
  const list = JSON.parse(await fs.promises.readFile(file, 'utf8'));
  const account = list.accounts?.find(a => a.type === 'Ely' && a['msa-client-id'] === ELY_CLIENT_ID && a.active) || list.accounts?.find(a => a.type === 'Ely' && a['msa-client-id'] === ELY_CLIENT_ID);
  if (!account?.profile?.name) throw new Error('Аккаунт Ely.by не найден. Войди через Ely.by в настройках лаунчера');
  return account.profile.name;
}

async function elyAccounts() {
  try {
    const list = JSON.parse(await fs.promises.readFile(path.join(dataRoot, 'accounts.json'), 'utf8'));
    return list.accounts?.filter(a => a.type === 'Ely' && a['msa-client-id'] === ELY_CLIENT_ID && a.profile?.name).sort((a, b) => Number(!!b.active) - Number(!!a.active)).map(a => a.profile.name) || [];
  } catch { return []; }
}

function spawnPinecone(pinecone, args) {
  return new Promise((resolve, reject) => {
    const child = spawn(pinecone, args, {
      cwd: path.dirname(pinecone),
      shell: false,
      windowsHide: false,
      stdio: 'ignore'
    });
    child.once('error', reject);
    child.once('spawn', () => resolve(child));
  });
}

async function play(_event, options) {
  if (activeLaunch || activeUpdate) return { ok: false, error: 'Дождись завершения текущего действия' };
  const mode = options?.mode === 'ely' ? 'ely' : 'offline';
  const nick = String(options?.nick || '').trim();
  if (mode === 'offline' && !NICK_RE.test(nick)) {
    return { ok: false, error: 'Ник: 3–16 латинских букв, цифр или подчёркиваний' };
  }

  activeLaunch = true;
  try {
    if (!catalog) await refreshCatalog();
    const pack = selectedPack(options?.packId);
    const { pinecone } = binaries();
    const java = javaFor(pack);
    const state = await readPackState(dataRoot);
    if (!fs.existsSync(path.join(dataRoot, 'instances', pack.instanceId, 'instance.cfg')) || state[pack.id]?.version !== pack.version) {
      await installPack(pack, dataRoot, emit);
    }
    const settings = await readSettings();
    const maxMemory = Number(settings.memoryMb) || 6144;
    await prepareInstance(pack, java, maxMemory);
    await preparePinecone(java);
    if (mode === 'offline') {
      await updateSettings({ nick });
    }
    if (mode === 'offline') await ensureOfflineAccount(nick);
    const profile = mode === 'offline' ? nick : await elyAccountName();
    const args = ['--dir', dataRoot, '--launch', pack.instanceId, '--profile', profile, '--quiet-launch'];
    if (pack.server) args.push('--server', pack.server);
    // An Offline account can launch normally. --offline disables library downloads.
    emit(`Запускаю ${pack.name} через PineconeMC…`);
    const child = await spawnPinecone(pinecone, args);
    child.once('exit', (code) => {
      activeLaunch = false;
      if (code && code !== 0) emit(`PineconeMC завершился с кодом ${code}.`, 'error');
      else emit('Можно запускать игру снова.');
    });
    return { ok: true, state: await getState() };
  } catch (error) {
    activeLaunch = false;
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  }
}

async function openPinecone() {
  try {
    const { pinecone } = binaries();
    const java = javaFor({ java: 25 });
    await preparePinecone(java);
    await spawnPinecone(pinecone, ['--dir', dataRoot, '--show-window']);
    return { ok: true };
  } catch (error) {
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  }
}

async function openElyLogin() {
  try {
    const { pinecone } = binaries();
    await preparePinecone(javaFor({ java: 25 }));
    await spawnPinecone(pinecone, ['--dir', dataRoot, '--ely-login']);
    return { ok: true };
  } catch (error) {
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  }
}

app.whenReady().then(async () => {
  ipcMain.handle('get-state', getState);
  ipcMain.handle('refresh-catalog', async () => { await refreshCatalog(); return getState(); });
  ipcMain.handle('set-memory', async (_event, value) => {
    const amount = Number(value);
    if (!Number.isInteger(amount) || amount < 2048 || amount > 16384 || amount % 1024 !== 0) throw new Error('Неверный объём памяти');
    await updateSettings({ memoryMb: amount });
    return amount;
  });
  ipcMain.handle('set-auth-mode', async (_event, mode) => {
    if (!['offline', 'ely'].includes(mode)) throw new Error('Неверный способ входа');
    await updateSettings({ authMode: mode });
    return mode;
  });
  ipcMain.handle('set-language', async (_event, language) => {
    if (!['ru', 'en'].includes(language)) throw new Error('Неверный язык интерфейса');
    await updateSettings({ language });
    return language;
  });
  ipcMain.handle('install-pack', (_event, id) => installSelectedPack(id));
  ipcMain.handle('update-all-packs', updateAllPacks);
  ipcMain.handle('update-launcher', async () => {
    if (activeUpdate || activeLaunch) return { ok: false, error: 'Закрой игру и дождись завершения загрузок' };
    activeUpdate = true;
    try {
      if (!catalog) await refreshCatalog();
      if (!isNewerVersion(catalog.launcher.version, app.getVersion())) return { ok: true, current: true };
      if (!app.isPackaged) throw new Error('Обновление лаунчера доступно только в готовой сборке');
      await stageLauncherUpdate(catalog.launcher, dataRoot, portableRoot, emit);
      emit('Обновление скачано. Лаунчер перезапустится.');
      setTimeout(() => app.quit(), 1000);
      return { ok: true };
    } catch (error) {
      emit(error.message, 'error');
      return { ok: false, error: error.message };
    } finally { activeUpdate = false; }
  });
  ipcMain.handle('play', play);
  ipcMain.handle('open-pinecone', openPinecone);
  ipcMain.handle('open-ely-login', openElyLogin);
  ipcMain.handle('open-discord', () => shell.openExternal('https://discord.gg/wweVSEV5ng'));
  ipcMain.handle('window-control', (_event, action) => {
    if (!window || window.isDestroyed()) return;
    if (action === 'minimize') window.minimize();
    if (action === 'maximize') window.isMaximized() ? window.unmaximize() : window.maximize();
    if (action === 'close') window.close();
  });

  window = new BrowserWindow({
    width: 1020,
    height: 680,
    minWidth: 820,
    minHeight: 600,
    backgroundColor: '#101815',
    frame: false,
    autoHideMenuBar: true,
    webPreferences: { preload: path.join(__dirname, 'preload.cjs'), contextIsolation: true, nodeIntegration: false }
  });
  await window.loadFile(path.join(__dirname, 'dist', 'index.html'));
});

app.on('window-all-closed', () => app.quit());
