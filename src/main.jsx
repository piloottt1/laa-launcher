import React, { useEffect, useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';
import logo from './assets/laa-logo.png';
import playImage from './assets/play.png';
import discordImage from './assets/discord.png';
import settingsImage from './assets/settings.png';

function App() {
  const [data, setData] = useState(null);
  const [selected, setSelected] = useState('gtnh');
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [mode, setMode] = useState('offline');
  const [nick, setNick] = useState('');
  const [memory, setMemory] = useState(6144);
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('Проверяю обновления…');
  const [error, setError] = useState(false);
  const [splashSeed] = useState(() => Math.random());

  useEffect(() => {
    window.launcher.getState().then(value => {
      setData(value);
      setSelected(value.catalog.packs[0]?.id || '');
      setNick(value.nick);
      setMemory(value.memoryMb);
      setSettingsOpen(!value.nick);
      setStatus(value.online ? 'Готов к запуску' : 'Каталог загружен из кэша');
    }).catch(e => { setStatus(e.message); setError(true); });
    return window.launcher.onStatus(value => {
      setStatus(value.message);
      setError(value.kind === 'error');
    });
  }, []);

  const pack = useMemo(() => data?.catalog.packs.find(item => item.id === selected), [data, selected]);
  const installed = pack && data?.installed[pack.id];
  const needsPackUpdate = installed && installed.version !== pack.version;
  const needsLauncherUpdate = data && data.catalog.launcher.version !== data.appVersion;
  const splash = pack?.splashes?.length ? pack.splashes[Math.floor(splashSeed * pack.splashes.length)] : 'Пора обратно\nна сервер.';

  async function run(action) {
    if (busy) return;
    setBusy(true);
    setError(false);
    try {
      const result = await action();
      if (result?.ok === false) throw new Error(result.error);
      if (result?.state) setData(result.state);
      return result;
    } catch (e) {
      setStatus(e.message);
      setError(true);
    } finally { setBusy(false); }
  }

  async function onPlay() {
    if (!pack) return;
    await run(async () => {
      setStatus(installed ? 'Запускаю игру…' : 'Устанавливаю сборку…');
      return window.launcher.play({ packId: pack.id, mode, nick });
    });
  }

  async function onMemoryChange(value) {
    setMemory(Number(value));
    await run(async () => { await window.launcher.setMemory(Number(value)); return { ok: true }; });
  }

  return <main className="app-shell">
    <header className="topbar">
      <div className="brand"><img className="brand-logo" src={logo} alt="LAA" /><strong>LAA Launcher</strong></div>
      <div className="topbar-actions">
        {needsLauncherUpdate && <button className="update-badge" onClick={() => run(() => window.launcher.updateLauncher())} disabled={busy}>Обновить лаунчер · {data.catalog.launcher.version}</button>}
        <button className="image-button settings-button" onClick={() => setSettingsOpen(!settingsOpen)} title="Настройки"><img src={settingsImage} alt="Настройки" /></button>
        <div className="window-controls"><button onClick={() => window.launcher.windowControl('minimize')} title="Свернуть">−</button><button onClick={() => window.launcher.windowControl('maximize')} title="Развернуть">□</button><button className="close-window" onClick={() => window.launcher.windowControl('close')} title="Закрыть">×</button></div>
      </div>
    </header>

    <aside className="sidebar">
      <span className="section-label">СБОРКИ</span>
      <div className="pack-list">
        {data?.catalog.packs.map(item => <button key={item.id} className={`pack-item ${selected === item.id ? 'selected' : ''}`} onClick={() => setSelected(item.id)}>
          <span className="pack-dot" /><span className="pack-name">{item.name}</span>
          <small>{data.installed[item.id] ? data.installed[item.id].version === item.version ? 'Установлена' : 'Есть обновление' : 'Не установлена'}</small>
        </button>)}
      </div>
      <button className="update-all" onClick={() => run(() => window.launcher.updateAllPacks())} disabled={busy || !data}>Обновить все установленные сборки</button>
      <button className="image-button discord-button" onClick={() => window.launcher.openDiscord()} title="Наш Discord"><img src={discordImage} alt="Discord" /></button>
    </aside>

    <section className="content">
      {pack ? <>
        <div className="splash" style={pack.splashImages?.length ? { backgroundImage: `linear-gradient(90deg, #00570de0, #004c0b77), url(${pack.splashImages[Math.floor(splashSeed * pack.splashImages.length)]})` } : undefined}>
          <div className="splash-top"><span className="splash-label">{pack.subtitle || pack.name.toUpperCase()}</span><span className="version-badge">СБОРКА {pack.version}</span></div>
          <h1>{splash}</h1>
          <p>{pack.description || 'Выбери способ входа и отправляйся в мир.'}</p>
        </div>
        <div className="launch-row">
          <button className="play-button" onClick={onPlay} disabled={busy}><img src={playImage} alt="Играть" />{!installed && <span>УСТАНОВИТЬ И ИГРАТЬ</span>}</button>
          <div className="pack-actions">
            <span>{installed ? `Установлена ${installed.version}` : 'Не установлена'}</span>
            {needsPackUpdate && <button onClick={() => run(() => window.launcher.installPack(pack.id))} disabled={busy}>Обновить сборку</button>}
            <small>{pack.server}</small>
          </div>
        </div>
      </> : <div className="loading">{error ? status : 'Загружаю каталог сборок…'}</div>}
      <div className={`status ${error ? 'status-error' : ''}`}><span className="status-dot" />{status}</div>
    </section>

    {settingsOpen && <div className="settings-scrim" onClick={() => setSettingsOpen(false)}><aside className="settings-panel" onClick={e => e.stopPropagation()}>
      <div className="settings-heading"><div><span className="section-label">ПАРАМЕТРЫ</span><h2>Настройки</h2></div><button onClick={() => setSettingsOpen(false)} aria-label="Закрыть настройки">×</button></div>
      <div className="mode-tabs"><button className={mode === 'offline' ? 'active' : ''} onClick={() => setMode('offline')}>По нику</button><button className={mode === 'ely' ? 'active' : ''} onClick={() => setMode('ely')}>Ely.by</button></div>
      {mode === 'offline' ? <><label htmlFor="nick">НИК ИГРОКА</label><input id="nick" value={nick} maxLength="16" autoComplete="off" spellCheck="false" placeholder="Введи свой ник" onChange={e => setNick(e.target.value)} /><p className="hint">Используй прежний ник — к нему привязан прогресс на сервере.</p></> : <div className="ely-panel"><p>Добавь аккаунт Ely.by в PineconeMC и закрой его окно перед запуском игры.</p><button onClick={() => run(() => window.launcher.openPinecone())}>Открыть PineconeMC</button></div>}
      <label htmlFor="memory">ВЫДЕЛЕНО ОЗУ <b>{Math.round(memory / 1024)} ГБ</b></label><input id="memory" type="range" min="2048" max="16384" step="1024" value={memory} onChange={e => onMemoryChange(e.target.value)} />
      <button className="pinecone-settings" onClick={() => run(() => window.launcher.openPinecone())}>Настройки PineconeMC ↗</button>
      <div className="settings-meta">Java 25 включена в лаунчер. Сборки хранятся рядом с ним в папке data.</div>
    </aside></div>}
  </main>;
}

createRoot(document.getElementById('root')).render(<App />);
