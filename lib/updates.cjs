const fs = require('node:fs');
// Electron treats *.asar paths as virtual archives. Use its unpatched filesystem
// API when writing downloaded files, including resources/app.asar.
const rawFs = process.versions.electron ? require('original-fs') : fs;
const path = require('node:path');
const https = require('node:https');
const crypto = require('node:crypto');
const { pipeline } = require('node:stream/promises');
const yauzl = require('yauzl');
const crc32 = require('buffer-crc32');

const CATALOG_URL = 'https://raw.githubusercontent.com/piloottt1/laa-packs/main/catalog.json';
const PACK_ID = /^[a-z0-9][a-z0-9-]{0,49}$/;
const INSTANCE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]{0,79}$/;
const SHA256 = /^[a-f0-9]{64}$/i;

function request(url, redirects = 0) {
  if (redirects > 6) return Promise.reject(new Error('Слишком много перенаправлений при скачивании'));
  const parsed = new URL(url);
  if (parsed.protocol !== 'https:') return Promise.reject(new Error('Загрузка должна идти по HTTPS'));
  return new Promise((resolve, reject) => {
    https.get(parsed, { headers: { 'User-Agent': 'LAA-Launcher', Accept: '*/*' }, timeout: 30000 }, response => {
      if ([301, 302, 303, 307, 308].includes(response.statusCode) && response.headers.location) {
        response.resume();
        resolve(request(new URL(response.headers.location, parsed).toString(), redirects + 1));
      } else if (response.statusCode !== 200) {
        response.resume();
        reject(new Error(`Сервер загрузки ответил ${response.statusCode}`));
      } else resolve(response);
    }).on('error', reject).on('timeout', function () { this.destroy(new Error('Превышено время ожидания загрузки')); });
  });
}

async function fetchJson(url) {
  const response = await request(url);
  const chunks = [];
  let bytes = 0;
  for await (const chunk of response) {
    bytes += chunk.length;
    if (bytes > 1024 * 1024) throw new Error('Каталог слишком большой');
    chunks.push(chunk);
  }
  return JSON.parse(Buffer.concat(chunks).toString('utf8'));
}

function validateArtifact(artifact) {
  if (!artifact || typeof artifact.url !== 'string' || !SHA256.test(artifact.sha256 || '')) throw new Error('Неверная ссылка или SHA-256 в каталоге');
  if (new URL(artifact.url).protocol !== 'https:') throw new Error('Архив должен загружаться по HTTPS');
}

function validateCatalog(catalog) {
  if (catalog?.schema !== 1 || !Array.isArray(catalog.packs) || !/^[a-zA-Z0-9._-]+$/.test(catalog.launcher?.version || '')) throw new Error('Неизвестный формат каталога');
  validateArtifact(catalog.launcher);
  const ids = new Set();
  for (const pack of catalog.packs) {
    if (!PACK_ID.test(pack.id || '') || ids.has(pack.id) || !INSTANCE_ID.test(pack.instanceId || '')) throw new Error('Неверный ID сборки');
    if (typeof pack.name !== 'string' || !/^[a-zA-Z0-9._-]+$/.test(pack.version || '') || typeof pack.server !== 'string' || (pack.java !== undefined && ![8, 25].includes(pack.java))) throw new Error('Неполная запись сборки');
    validateArtifact(pack);
    ids.add(pack.id);
  }
  return catalog;
}

async function loadCatalog(dataRoot, fallbackFile) {
  const cache = path.join(dataRoot, 'catalog-cache.json');
  try {
    const catalog = validateCatalog(await fetchJson(`${CATALOG_URL}?t=${Date.now()}`));
    await fs.promises.mkdir(dataRoot, { recursive: true });
    await fs.promises.writeFile(cache, JSON.stringify(catalog, null, 2));
    return { catalog, online: true };
  } catch (error) {
    for (const file of [cache, fallbackFile]) {
      try { return { catalog: validateCatalog(JSON.parse(await fs.promises.readFile(file, 'utf8'))), online: false, error: error.message }; } catch {}
    }
    throw error;
  }
}

async function downloadArtifact(artifact, destination, onProgress = () => {}) {
  validateArtifact(artifact);
  await fs.promises.mkdir(path.dirname(destination), { recursive: true });
  const part = `${destination}.part`;
  const response = await request(artifact.url);
  const total = Number(response.headers['content-length']) || Number(artifact.size) || 0;
  const hash = crypto.createHash('sha256');
  let received = 0;
  let lastReport = 0;
  const writer = fs.createWriteStream(part, { flags: 'w' });
  response.on('data', chunk => {
    received += chunk.length;
    hash.update(chunk);
    const now = Date.now();
    if (now - lastReport > 200) {
      onProgress(received, total);
      lastReport = now;
    }
  });
  try {
    await pipeline(response, writer);
    onProgress(received, total);
    if (hash.digest('hex').toLowerCase() !== artifact.sha256.toLowerCase()) throw new Error('SHA-256 архива не совпадает с каталогом');
    await fs.promises.rename(part, destination);
    return destination;
  } catch (error) {
    await fs.promises.rm(part, { force: true });
    throw error;
  }
}

async function artifactMatches(file, sha256) {
  if (!fs.existsSync(file)) return false;
  const hash = crypto.createHash('sha256');
  for await (const chunk of fs.createReadStream(file)) hash.update(chunk);
  return hash.digest('hex').toLowerCase() === sha256.toLowerCase();
}

function extractZip(archive, destination, onProgress = () => {}) {
  return new Promise((resolve, reject) => {
    yauzl.open(archive, { lazyEntries: true, autoClose: true }, (openError, zip) => {
      if (openError) return reject(openError);
      let done = false;
      let count = 0;
      let unpacked = 0;
      const fail = error => { if (!done) { done = true; zip.close(); reject(error); } };
      zip.on('error', fail);
      zip.on('end', () => { if (!done) { done = true; resolve(); } });
      zip.on('entry', async entry => {
        try {
          count++;
          if (count > 60000 || (unpacked += entry.uncompressedSize) > 12 * 1024 ** 3) throw new Error('Архив превышает допустимый размер');
          const name = entry.fileName.replace(/\\/g, '/');
          const segments = name.split('/');
          if (!name || name.startsWith('/') || segments.some(s => s === '..' || s === '.' || s.includes(':'))) throw new Error('Небезопасный путь внутри архива');
          const mode = (entry.externalFileAttributes >>> 16) & 0o170000;
          if (mode === 0o120000) throw new Error('Символические ссылки в архиве запрещены');
          const target = path.resolve(destination, ...segments.filter(Boolean));
          if (!target.startsWith(path.resolve(destination) + path.sep)) throw new Error('Файл архива выходит за пределы сборки');
          if (name.endsWith('/')) {
            await fs.promises.mkdir(target, { recursive: true });
            zip.readEntry();
          } else {
            await fs.promises.mkdir(path.dirname(target), { recursive: true });
            zip.openReadStream(entry, async (streamError, stream) => {
              if (streamError) return fail(streamError);
              try {
                await pipeline(stream, rawFs.createWriteStream(target, { flags: 'w' }));
                if (count % 100 === 0) onProgress(count, zip.entryCount);
                zip.readEntry();
              } catch (error) { fail(error); }
            });
          }
        } catch (error) { fail(error); }
      });
      zip.readEntry();
    });
  });
}

async function readPackState(dataRoot) {
  try { return JSON.parse(await fs.promises.readFile(path.join(dataRoot, 'pack-state.json'), 'utf8')); }
  catch { return {}; }
}

async function writePackState(dataRoot, state) {
  const file = path.join(dataRoot, 'pack-state.json');
  await fs.promises.mkdir(dataRoot, { recursive: true });
  await fs.promises.writeFile(`${file}.tmp`, JSON.stringify(state, null, 2));
  await fs.promises.rename(`${file}.tmp`, file);
}

function configArchiveIndex(archive) {
  if (!archive || !fs.existsSync(archive)) return Promise.resolve(null);
  return new Promise((resolve, reject) => {
    yauzl.open(archive, { lazyEntries: true }, (error, zip) => {
      if (error) return reject(error);
      const entries = new Map();
      zip.on('error', reject);
      zip.on('entry', entry => {
        if (entry.fileName.startsWith('.minecraft/config/') && !entry.fileName.endsWith('/')) {
          entries.set(entry.fileName, { size: entry.uncompressedSize, crc: entry.crc32 >>> 0 });
        }
        zip.readEntry();
      });
      zip.on('end', () => resolve(entries));
      zip.readEntry();
    });
  });
}

async function fileCrc(file) {
  let crc;
  for await (const chunk of fs.createReadStream(file)) crc = crc32(chunk, crc);
  return crc ? crc.readUInt32BE(0) : crc32.unsigned(Buffer.alloc(0));
}

async function preservePlayerFiles(previous, next, oldConfigIndex) {
  const minecraft = '.minecraft';
  const names = ['saves', 'journeymap', 'screenshots', 'visualprospecting', 'TCNodeTracker', 'serverutilities', 'shaderpacks', 'resourcepacks', 'servers.dat'];
  const oldMinecraft = path.join(previous, minecraft);
  if (fs.existsSync(oldMinecraft)) {
    for (const name of await fs.promises.readdir(oldMinecraft)) {
      if (/^options.*\.txt$/i.test(name)) names.push(name);
    }
  }
  for (const name of names) {
    const from = path.join(oldMinecraft, name);
    if (!fs.existsSync(from)) continue;
    const to = path.join(next, minecraft, name);
    await fs.promises.mkdir(path.dirname(to), { recursive: true });
    await fs.promises.cp(from, to, { recursive: true, force: true });
  }
  const config = path.join(oldMinecraft, 'config');
  if (fs.existsSync(config)) {
    async function visit(dir) {
      for (const entry of await fs.promises.readdir(dir, { withFileTypes: true })) {
        const from = path.join(dir, entry.name);
        if (entry.isDirectory()) { await visit(from); continue; }
        if (!entry.isFile()) continue;
        const relative = path.relative(previous, from).replace(/\\/g, '/');
        const original = oldConfigIndex?.get(relative);
        if (original) {
          const stat = await fs.promises.stat(from);
          if (stat.size === original.size && await fileCrc(from) === original.crc) continue;
        }
        const to = path.join(next, relative);
        await fs.promises.mkdir(path.dirname(to), { recursive: true });
        await fs.promises.copyFile(from, to);
      }
    }
    await visit(config);
  }
}

async function installPack(pack, dataRoot, onStatus = () => {}) {
  if (!PACK_ID.test(pack.id) || !INSTANCE_ID.test(pack.instanceId)) throw new Error('Неверный ID сборки');
  const instances = path.join(dataRoot, 'instances');
  const target = path.join(instances, pack.instanceId);
  const stage = path.join(dataRoot, 'staging', `${pack.id}-${Date.now()}`);
  const backup = path.join(dataRoot, 'backups', `${pack.id}-${Date.now()}`);
  const archive = path.join(dataRoot, 'downloads', `${pack.id}-${pack.version}.zip`);
  const previousState = await readPackState(dataRoot);
  const oldArchive = previousState[pack.id]?.version && path.join(dataRoot, 'downloads', `${pack.id}-${previousState[pack.id].version}.zip`);
  await fs.promises.mkdir(instances, { recursive: true });
  await fs.promises.mkdir(path.dirname(stage), { recursive: true });
  onStatus('Скачиваю сборку…');
  if (!(await artifactMatches(archive, pack.sha256))) {
    await fs.promises.rm(archive, { force: true });
    await downloadArtifact(pack, archive, (a, b) => onStatus(`Скачиваю сборку: ${b ? Math.floor(a / b * 100) + '%' : Math.floor(a / 1048576) + ' МБ'}`));
  }
  onStatus('Распаковываю сборку…');
  await extractZip(archive, stage, (a, b) => onStatus(`Распаковываю: ${Math.floor(a / b * 100)}%`));
  if (!fs.existsSync(path.join(stage, 'mmc-pack.json')) || !fs.existsSync(path.join(stage, 'instance.cfg'))) throw new Error('В архиве нет экземпляра PineconeMC');
  let movedOld = false;
  try {
    if (fs.existsSync(target)) {
      await fs.promises.mkdir(path.dirname(backup), { recursive: true });
      await fs.promises.rename(target, backup);
      movedOld = true;
    }
    await fs.promises.rename(stage, target);
    if (movedOld) {
      onStatus('Переношу настройки игрока…');
      await preservePlayerFiles(backup, target, await configArchiveIndex(oldArchive));
    }
    const state = await readPackState(dataRoot);
    state[pack.id] = { version: pack.version, instanceId: pack.instanceId, updatedAt: new Date().toISOString() };
    await writePackState(dataRoot, state);
    onStatus(movedOld ? 'Сборка обновлена. Предыдущая версия сохранена в backups.' : 'Сборка установлена.');
    return target;
  } catch (error) {
    if (movedOld && fs.existsSync(backup)) {
      if (fs.existsSync(target)) await fs.promises.rename(target, `${stage}.failed`);
      await fs.promises.rename(backup, target);
    }
    throw error;
  }
}

module.exports = { CATALOG_URL, loadCatalog, validateCatalog, downloadArtifact, extractZip, readPackState, installPack };
