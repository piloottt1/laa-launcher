const { app, BrowserWindow, ipcMain, shell } = require('electron');
const fs = require('node:fs');
const path = require('node:path');
const os = require('node:os');
const crypto = require('node:crypto');
const { spawn } = require('node:child_process');

const INSTANCE_ID = 'GTNH-2.9.0';
const SERVER = 'piloottt.msk.millida.host:25565';
const NICK_RE = /^[A-Za-z0-9_]{3,16}$/;
const portableRoot = app.isPackaged ? path.dirname(process.execPath) : __dirname;
const resourceRoot = app.isPackaged ? process.resourcesPath : path.join(__dirname, 'vendor');
const dataRoot = path.join(portableRoot, 'data');
let window;
let activeLaunch = false;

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
  const java = findFile(path.join(resourceRoot, 'java25'), n => n.toLowerCase() === 'javaw.exe', 5);
  if (!pinecone) throw new Error('В комплекте не найден PineconeMC.exe');
  if (!java) throw new Error('В комплекте не найдена Java 25');
  return { pinecone, java };
}

function memoryMb() {
  const total = Math.floor(os.totalmem() / 1024 / 1024);
  if (total >= 24000) return 8192;
  if (total >= 16000) return 7168;
  if (total >= 12000) return 6144;
  return 4096;
}

function setConfigValue(text, key, value) {
  const line = `${key}=${value}`;
  const re = new RegExp(`^${key}=.*$`, 'm');
  return re.test(text) ? text.replace(re, line) : `${text.trimEnd()}\n${line}\n`;
}

async function prepareInstance(java) {
  const target = path.join(dataRoot, 'instances', INSTANCE_ID);
  const source = path.join(resourceRoot, 'pack', INSTANCE_ID);
  const config = path.join(target, 'instance.cfg');

  if (!fs.existsSync(config)) {
    if (!fs.existsSync(path.join(source, 'mmc-pack.json'))) throw new Error('В комплекте нет экземпляра GTNH');
    emit('Подготавливаю сборку. Первый запуск может занять несколько минут…');
    await fs.promises.mkdir(path.dirname(target), { recursive: true });
    const temporary = `${target}.preparing`;
    await fs.promises.rm(temporary, { recursive: true, force: true });
    await fs.promises.cp(source, temporary, { recursive: true });
    await fs.promises.rename(temporary, target);
  }

  let text = await fs.promises.readFile(config, 'utf8');
  text = setConfigValue(text, 'OverrideJavaLocation', 'true');
  text = setConfigValue(text, 'JavaPath', java.replace(/\\/g, '/'));
  text = setConfigValue(text, 'OverrideMemory', 'true');
  text = setConfigValue(text, 'MinMemAlloc', '1024');
  text = setConfigValue(text, 'MaxMemAlloc', String(memoryMb()));
  await fs.promises.writeFile(config, text, 'utf8');
}

async function preparePinecone(java) {
  await fs.promises.mkdir(dataRoot, { recursive: true });
  for (const name of ['PolyMC', 'MultiMC', 'Prism Launcher']) {
    const marker = path.join(dataRoot, `${name}_nomigrate.txt`);
    if (!fs.existsSync(marker)) await fs.promises.writeFile(marker, '');
  }
  const config = path.join(dataRoot, 'elyprismlauncher.cfg');
  if (fs.existsSync(config)) return;
  const settings = [
    'Language=ru',
    'IgnoreJavaWizard=true',
    'UserAskedAboutAutomaticJavaDownload=true',
    'IconTheme=pe_colored',
    'ApplicationTheme=dark',
    `JavaPath=${java.replace(/\\/g, '/')}`,
    ''
  ].join('\n');
  await fs.promises.writeFile(config, settings, 'utf8');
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
  if (!fs.existsSync(file)) throw new Error('Сначала добавь аккаунт Ely.by через PineconeMC');
  const list = JSON.parse(await fs.promises.readFile(file, 'utf8'));
  const account = list.accounts?.find(a => a.type === 'Ely' && a.active) || list.accounts?.find(a => a.type === 'Ely');
  if (!account?.profile?.name) throw new Error('Аккаунт Ely.by не найден. Добавь его через PineconeMC');
  return account.profile.name;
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
  if (activeLaunch) return { ok: false, error: 'Запуск уже идёт' };
  const mode = options?.mode === 'ely' ? 'ely' : 'offline';
  const nick = String(options?.nick || '').trim();
  if (mode === 'offline' && !NICK_RE.test(nick)) {
    return { ok: false, error: 'Ник: 3–16 латинских букв, цифр или подчёркиваний' };
  }

  activeLaunch = true;
  try {
    const { pinecone, java } = binaries();
    await prepareInstance(java);
    await preparePinecone(java);
    if (mode === 'offline') {
      await fs.promises.mkdir(dataRoot, { recursive: true });
      await fs.promises.writeFile(path.join(dataRoot, 'launcher-settings.json'), JSON.stringify({ nick }, null, 2));
    }
    if (mode === 'offline') await ensureOfflineAccount(nick);
    const profile = mode === 'offline' ? nick : await elyAccountName();
    const args = ['--dir', dataRoot, '--launch', INSTANCE_ID, '--server', SERVER, '--profile', profile];
    if (mode === 'offline') args.push('--offline', nick);
    emit('Запускаю GTNH через PineconeMC…');
    const child = await spawnPinecone(pinecone, args);
    child.once('exit', (code) => {
      activeLaunch = false;
      if (code && code !== 0) emit(`PineconeMC завершился с кодом ${code}.`, 'error');
      else emit('Можно запускать игру снова.');
    });
    return { ok: true };
  } catch (error) {
    activeLaunch = false;
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  }
}

async function openPinecone() {
  try {
    const { pinecone, java } = binaries();
    await prepareInstance(java);
    await preparePinecone(java);
    await spawnPinecone(pinecone, ['--dir', dataRoot, '--show-window']);
    return { ok: true };
  } catch (error) {
    emit(error.message, 'error');
    return { ok: false, error: error.message };
  }
}

app.whenReady().then(async () => {
  ipcMain.handle('get-info', async () => {
    let nick = '';
    try { nick = JSON.parse(await fs.promises.readFile(path.join(dataRoot, 'launcher-settings.json'), 'utf8')).nick || ''; } catch {}
    return { nick, memoryMb: memoryMb(), server: SERVER, javaVersion: '25' };
  });
  ipcMain.handle('play', play);
  ipcMain.handle('open-pinecone', openPinecone);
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
