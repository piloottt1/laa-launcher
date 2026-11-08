import React, { useEffect, useMemo, useState } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';
import logo from './assets/laa-logo.png';
import { copy, translateMessage } from './i18n.js';

function App() {
  const [data, setData] = useState(null);
  const [selected, setSelected] = useState('gtnh');
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [settingsClosing, setSettingsClosing] = useState(false);
  const [mode, setMode] = useState('offline');
  const [language, setLanguage] = useState('ru');
  const [elyStatus, setElyStatus] = useState('');
  const [elyStartStamp, setElyStartStamp] = useState(null);
  const [nick, setNick] = useState('');
  const [nickError, setNickError] = useState(false);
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
        setLanguage(state.language || 'ru');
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
    if (!settingsOpen || mode !== 'ely' || elyStartStamp === null) return;
    const timer = setInterval(() => window.launcher.getState().then(next => {
      if (next.elyAccounts?.length && next.elyAccountsUpdatedAt > elyStartStamp) {
        setData(next);
        setElyStatus(copy[language].accountConnected);
        setStatus(`Ely.by: ${next.elyAccounts[0]}`);
        setElyStartStamp(null);
      }
    }).catch(() => {}), 2000);
    return () => clearInterval(timer);
  }, [settingsOpen, mode, elyStartStamp, language]);

  const pack = useMemo(() => data?.catalog.packs.find(item => item.id === selected), [data, selected]);
  const installed = pack && data?.installed[pack.id];
  const t = copy[language];
  const splashList = language === 'en' ? pack?.splashesEn : pack?.splashes;
  const splash = splashList?.length ? splashList[Math.floor(splashSeed * splashList.length)] : t.fallbackSplash;

  async function run(title, action) {
    if (activity) return;
    setActivity({ title, message: 'Подготавливаю…' });
    try {
      const result = await action();
      if (result?.ok === false) throw new Error(result.error);
      if (result?.state) setData(result.state);
      setActivity(null);
    } catch (error) {
      if (error.message.startsWith('Ник:')) {
        setActivity(null);
        setNickError(true);
        setMode('offline');
        setSettingsOpen(true);
        return;
      }
      setActivity({ title: 'Не удалось выполнить действие', message: error.message, error: true });
    }
  }

  async function connectEly() {
    setElyStatus(t.openingEly);
    setElyStartStamp(data?.elyAccountsUpdatedAt || 0);
    const result = await window.launcher.openElyLogin();
    if (result.ok === false) {
      setElyStartStamp(null);
      setStatus(result.error);
      setElyStatus(result.error);
      return;
    }
    setElyStatus(t.waitingEly);
    setStatus(t.waitingElyStatus);
  }

  function chooseMode(next) {
    setMode(next);
    window.launcher.setAuthMode(next).catch(error => setStatus(error.message));
  }

  function chooseLanguage(next) {
    setLanguage(next);
    window.launcher.setLanguage(next).catch(error => setStatus(error.message));
  }

  function closeSettings() {
    setSettingsClosing(true);
    setTimeout(() => { setSettingsOpen(false); setSettingsClosing(false); }, 260);
  }

  function playSelected() {
    if (mode === 'ely' && !data?.elyAccounts?.length) { setSettingsOpen(true); return; }
    if (mode === 'offline' && !/^[A-Za-z0-9_]{3,16}$/.test(nick.trim())) {
      setNickError(true);
      setSettingsOpen(true);
      return;
    }
    run('Запускаю игру', () => window.launcher.play({ packId: pack.id, mode, nick }));
  }

  return <main className="app-shell">
    <header className="topbar">
      <div className="brand"><img className="brand-logo" src={logo} alt="" /><strong>LAA Launcher</strong></div>
      <div className="topbar-actions">
        <button className="top-link" onClick={() => setSettingsOpen(!settingsOpen)}>{t.settings}</button>
        <div className="window-controls">
          <button onClick={() => window.launcher.windowControl('minimize')} aria-label={t.minimize} title={t.minimize}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 17h14" /></svg></button>
          <button onClick={() => window.launcher.windowControl('maximize')} aria-label={t.maximize} title={t.maximize}><svg viewBox="0 0 24 24" aria-hidden="true"><rect x="5" y="5" width="14" height="14" rx="1.5" /></svg></button>
          <button onClick={() => window.launcher.windowControl('close')} aria-label={t.close} title={t.close}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M6 6 18 18M18 6 6 18" /></svg></button>
        </div>
      </div>
    </header>

    <aside className="sidebar">
      <span className="section-label">{t.packs}</span>
      <div className="pack-list">
        {data?.catalog.packs.map(item => <button key={item.id} className={`pack-item ${selected === item.id ? 'selected' : ''}`} onClick={() => setSelected(item.id)}>
          <span className="pack-dot" /><span className="pack-name">{item.name}</span>
          <small>{data.installed[item.id] ? data.installed[item.id].version === item.version ? t.installed : t.updateAvailable : t.notInstalled}</small>
        </button>)}
      </div>
      <button className="discord-button" onClick={() => window.launcher.openDiscord()}>Discord ↗</button>
    </aside>

    <section className="content">
      {pack ? <>
        <div className="splash" style={pack.splashImages?.length ? { backgroundImage: `linear-gradient(90deg, #00570de0, #004c0b77), url(${pack.splashImages[Math.floor(splashSeed * pack.splashImages.length)]})` } : undefined}>
          <div className="splash-top"><span className="splash-label">{pack.subtitle || pack.name.toUpperCase()}</span><span className="version-badge">{t.packVersion} {pack.version}</span></div>
          <h1>{splash}</h1>
        </div>
        <div className="launch-row">
          <button className="play-button" onClick={playSelected}>
            {mode === 'ely' && !data?.elyAccounts?.length ? t.setupEly : installed ? t.play : t.installAndPlay}
          </button>
        </div>
      </> : <div className="loading">{t.loadingCatalog}</div>}
      <div className="status"><span className="status-dot" />{translateMessage(status, language)}</div>
    </section>

    {settingsOpen && <div className={`settings-scrim ${settingsClosing ? 'closing' : ''}`}>
      <button className="settings-close" onClick={closeSettings} aria-label={t.close} title={t.close}><svg viewBox="0 0 24 24" aria-hidden="true"><path d="M5 5 19 19M19 5 5 19" /></svg></button>
      <aside className="settings-panel">
        <div className="settings-heading"><div><span className="section-label">{t.parameters}</span><h2>{t.settings}</h2></div></div>
        <div className="settings-fields">
        <div className="mode-tabs">
          <button className={mode === 'offline' ? 'active' : ''} onClick={() => chooseMode('offline')}>{t.byNick}</button>
          <button className={mode === 'ely' ? 'active' : ''} onClick={() => chooseMode('ely')}>Ely.by</button>
        </div>
        {mode === 'offline' ? <>
          <label htmlFor="nick">{t.playerNick}</label>
          <input id="nick" value={nick} maxLength="16" autoComplete="off" spellCheck="false" placeholder={t.enterNick} aria-invalid={nickError} onChange={e => { setNick(e.target.value); setNickError(false); }} />
          {nickError && <p className="field-error" role="alert">{t.nickError}</p>}
          <p className="hint">{t.nickHint}</p>
        </> : <div className="ely-login">
          {data?.elyAccounts?.length ? <><div className="account-name">{t.account}: {data.elyAccounts[0]}</div><button onClick={connectEly}>{t.switchEly}</button></> : <><div className="account-name">{t.elyViaPinecone}</div><button onClick={connectEly}>{t.connectEly}</button></>}
          {elyStatus && <div className="ely-status">{translateMessage(elyStatus, language)}</div>}
        </div>}
        <label htmlFor="memory">{t.memory} <b>{Math.round(memory / 1024)} {t.gb}</b></label>
        <input id="memory" type="range" min="2048" max="16384" step="1024" value={memory} onChange={e => setMemory(Number(e.target.value))} />
        <label htmlFor="language">{t.language}</label>
        <select id="language" className="language-select" value={language} onChange={e => chooseLanguage(e.target.value)}><option value="ru">Русский</option><option value="en">English</option></select>
        <button className="pinecone-settings" onClick={() => run('Открываю PineconeMC', () => window.launcher.openPinecone())}>{t.pineconeSettings}</button>
        </div>
      </aside>
    </div>}

    {activity && <div className="activity-backdrop">
      <div className="activity-card">
        <span className={`activity-indicator ${activity.error ? 'is-error' : ''}`} />
        <h2>{translateMessage(activity.title, language)}</h2>
        <p>{translateMessage(activity.message, language)}</p>
        {activity.title === 'Обновляю лаунчер' && <small>{t.dataPreserved}</small>}
        {activity.error && <button onClick={() => setActivity(null)}>{t.close}</button>}
      </div>
    </div>}
  </main>;
}

createRoot(document.getElementById('root')).render(<App />);
