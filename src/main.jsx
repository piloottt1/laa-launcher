import React, { useEffect, useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';
import logo from './assets/laa-logo.png';

function App() {
  const [data, setData] = useState(null);
  const [selected, setSelected] = useState('gtnh');
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [mode, setMode] = useState('offline');
  const [elyStatus, setElyStatus] = useState('');
  const [nick, setNick] = useState('');
  const [memory, setMemory] = useState(6144);
  const [activity, setActivity] = useState({ title: 'Проверяю обновления', message: 'Подключаюсь к каталогу сборок…' });
  const [status, setStatus] = useState('Готов к запуску');
  const [splashSeed] = useState(() => Math.random());

  useEffect(() => {
    let alive = true;
    const unsubscribe = window.launcher.onStatus(value => {
      if (!alive) return;
      setStatus(value.message);
      setActivity(current => current ? { ...current, message: value.message } : current);
    });
    async function initialize() {
      try {
        let state = await window.launcher.getState();
        if (!alive) return;
        setData(state);
        setSelected(state.catalog.packs[0]?.id || '');
        setNick(state.nick);
        setMode(state.authMode || 'offline');
        setMemory(state.memoryMb);
        setSettingsOpen(!state.nick);
        if (state.online && state.launcherUpdateAvailable) {
          setActivity({ title: 'Обновляю лаунчер', message: 'Скачиваю новую версию. Папка data сохранится.' });
          const result = await window.launcher.updateLauncher();
          if (result.ok === false) throw new Error(result.error);
          return;
        }
        if (state.online && state.catalog.packs.some(pack => state.installed[pack.id] && state.installed[pack.id].version !== pack.version)) {
          setActivity({ title: 'Обновляю сборки', message: 'Подготавливаю установленные сборки…' });
          const result = await window.launcher.updateAllPacks();
          if (result.ok === false) throw new Error(result.error);
          state = result.state;
          if (alive) setData(state);
        }
        if (alive) setActivity(null);
      } catch (error) {
        if (alive) setActivity({ title: 'Не удалось завершить проверку', message: error.message, error: true });
      }
    }
    initialize();
    return () => { alive = false; unsubscribe(); };
  }, []);

  useEffect(() => {
    if (!data) return;
    const timer = setTimeout(() => window.launcher.setMemory(memory).catch(error => setStatus(error.message)), 350);
    return () => clearTimeout(timer);
  }, [memory, data]);

  useEffect(() => {
    if (!settingsOpen || mode !== 'ely' || data?.elyAccounts?.length) return;
    const timer = setInterval(() => window.launcher.getState().then(next => {
      if (next.elyAccounts?.length) {
        setData(next);
        setElyStatus('Аккаунт подключён');
        setStatus(`Ely.by: ${next.elyAccounts[0]}`);
      }
    }).catch(() => {}), 2000);
    return () => clearInterval(timer);
  }, [settingsOpen, mode, data?.elyAccounts?.length]);

  const pack = useMemo(() => data?.catalog.packs.find(item => item.id === selected), [data, selected]);
  const installed = pack && data?.installed[pack.id];
  const splash = pack?.splashes?.length ? pack.splashes[Math.floor(splashSeed * pack.splashes.length)] : 'Пора обратно\nна сервер.';

  async function run(title, action) {
    if (activity) return;
    setActivity({ title, message: 'Подготавливаю…' });
    try {
      const result = await action();
      if (result?.ok === false) throw new Error(result.error);
      if (result?.state) setData(result.state);
      setActivity(null);
    } catch (error) {
      setActivity({ title: 'Не удалось выполнить действие', message: error.message, error: true });
    }
  }

  async function connectEly() {
    setElyStatus('Открываю вход Ely.by…');
    const result = await window.launcher.openPinecone();
    if (result.ok === false) {
      setStatus(result.error);
      setElyStatus(result.error);
      return;
    }
    setElyStatus('Ожидаю завершения входа в PineconeMC…');
    setStatus('Ожидаю входа Ely.by в PineconeMC…');
  }

  function chooseMode(next) {
    setMode(next);
    window.launcher.setAuthMode(next).catch(error => setStatus(error.message));
  }

  return <main className="app-shell">
    <header className="topbar">
      <div className="brand"><img className="brand-logo" src={logo} alt="" /><strong>LAA Launcher</strong></div>
      <div className="topbar-actions">
        <button className="top-link" onClick={() => setSettingsOpen(!settingsOpen)}>Настройки</button>
        <div className="window-controls">
          <button onClick={() => window.launcher.windowControl('minimize')} aria-label="Свернуть">−</button>
          <button onClick={() => window.launcher.windowControl('maximize')} aria-label="Развернуть">□</button>
          <button onClick={() => window.launcher.windowControl('close')} aria-label="Закрыть">×</button>
        </div>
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
      <button className="discord-button" onClick={() => window.launcher.openDiscord()}>Discord ↗</button>
    </aside>

    <section className="content">
      {pack ? <>
        <div className="splash" style={pack.splashImages?.length ? { backgroundImage: `linear-gradient(90deg, #00570de0, #004c0b77), url(${pack.splashImages[Math.floor(splashSeed * pack.splashImages.length)]})` } : undefined}>
          <div className="splash-top"><span className="splash-label">{pack.subtitle || pack.name.toUpperCase()}</span><span className="version-badge">СБОРКА {pack.version}</span></div>
          <h1>{splash}</h1>
        </div>
        <div className="launch-row">
          <button className="play-button" onClick={() => mode === 'ely' && !data?.elyAccounts?.length ? setSettingsOpen(true) : run('Запускаю игру', () => window.launcher.play({ packId: pack.id, mode, nick }))}>
            {mode === 'ely' && !data?.elyAccounts?.length ? 'Войти через Ely.by' : installed ? 'Играть' : 'Установить и играть'}
          </button>
        </div>
      </> : <div className="loading">Загружаю каталог сборок…</div>}
      <div className="status"><span className="status-dot" />{status}</div>
    </section>

    {settingsOpen && <div className="settings-scrim">
      <aside className="settings-panel">
        <div className="settings-heading"><div><span className="section-label">ПАРАМЕТРЫ</span><h2>Настройки</h2></div><button onClick={() => setSettingsOpen(false)} aria-label="Закрыть настройки">×</button></div>
        <div className="settings-fields">
        <div className="mode-tabs">
          <button className={mode === 'offline' ? 'active' : ''} onClick={() => chooseMode('offline')}>По нику</button>
          <button className={mode === 'ely' ? 'active' : ''} onClick={() => chooseMode('ely')}>Ely.by</button>
        </div>
        {mode === 'offline' ? <>
          <label htmlFor="nick">НИК ИГРОКА</label>
          <input id="nick" value={nick} maxLength="16" autoComplete="off" spellCheck="false" placeholder="Введи свой ник" onChange={e => setNick(e.target.value)} />
          <p className="hint">Используй прежний ник — к нему привязан прогресс на сервере.</p>
        </> : <div className="ely-login">
          {data?.elyAccounts?.length ? <><div className="account-name">Аккаунт: {data.elyAccounts[0]}</div><button onClick={connectEly}>Сменить аккаунт Ely.by</button></> : <><div className="account-name">Авторизация откроется в PineconeMC.</div><button onClick={connectEly}>Войти через Ely.by</button></>}
          {elyStatus && <div className="ely-status">{elyStatus}</div>}
        </div>}
        <label htmlFor="memory">ВЫДЕЛЕНО ОЗУ <b>{Math.round(memory / 1024)} ГБ</b></label>
        <input id="memory" type="range" min="2048" max="16384" step="1024" value={memory} onChange={e => setMemory(Number(e.target.value))} />
        <button className="pinecone-settings" onClick={() => run('Открываю PineconeMC', () => window.launcher.openPinecone())}>Настройки PineconeMC ↗</button>
        </div>
      </aside>
    </div>}

    {activity && <div className="activity-backdrop">
      <div className="activity-card">
        <span className={`activity-indicator ${activity.error ? 'is-error' : ''}`} />
        <h2>{activity.title}</h2>
        <p>{activity.message}</p>
        {activity.title === 'Обновляю лаунчер' && <small>Папка data с играми и настройками сохранится.</small>}
        {activity.error && <button onClick={() => setActivity(null)}>Закрыть</button>}
      </div>
    </div>}
  </main>;
}

createRoot(document.getElementById('root')).render(<App />);
