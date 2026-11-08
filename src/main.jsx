import React, { useEffect, useState } from 'react';
import { createRoot } from 'react-dom/client';
import './style.css';
import logo from './assets/laa-logo.png';
import playImage from './assets/play.png';
import discordImage from './assets/discord.png';
import settingsImage from './assets/settings.png';

function App() {
  const [nick, setNick] = useState('');
  const [mode, setMode] = useState('offline');
  const [busy, setBusy] = useState(false);
  const [status, setStatus] = useState('Готов к запуску');
  const [error, setError] = useState(false);
  const [info, setInfo] = useState({ server: 'piloottt.msk.millida.host:25565', memoryMb: 6144, javaVersion: '25' });

  useEffect(() => {
    window.launcher.getInfo().then(value => {
      setInfo(value);
      setNick(value.nick || '');
    });
    return window.launcher.onStatus(value => {
      setStatus(value.message);
      setError(value.kind === 'error');
      if (value.message.includes('Можно запускать')) setBusy(false);
    });
  }, []);

  async function onPlay(event) {
    event.preventDefault();
    setBusy(true);
    setError(false);
    setStatus('Подготовка запуска…');
    const result = await window.launcher.play({ mode, nick });
    if (!result.ok) {
      setError(true);
      setStatus(result.error);
      setBusy(false);
    } else {
      setBusy(false);
    }
  }

  async function onElySettings() {
    setStatus('Открываю PineconeMC для входа в Ely.by…');
    const result = await window.launcher.openPinecone();
    if (!result.ok) { setError(true); setStatus(result.error); }
  }

  return <main className="app-shell">
    <div className="ambient ambient-a" /><div className="ambient ambient-b" />
    <header className="topbar">
      <div className="brand"><img className="brand-logo" src={logo} alt="LAA" /><div><strong>LAA Launcher</strong><small>GT NEW HORIZONS</small></div></div>
      <div className="topbar-right"><div className="build"><span className="live-dot" /> СБОРКА 2.9.0</div><div className="window-controls"><button type="button" title="Свернуть" aria-label="Свернуть" onClick={() => window.launcher.windowControl('minimize')}>−</button><button type="button" title="Развернуть" aria-label="Развернуть" onClick={() => window.launcher.windowControl('maximize')}>□</button><button type="button" className="close-window" title="Закрыть" aria-label="Закрыть" onClick={() => window.launcher.windowControl('close')}>×</button></div></div>
    </header>

    <section className="hero">
      <div className="eyebrow"><span className="eyebrow-line" /> GREGTECH NEW HORIZONS</div>
      <h1>Пора обратно<br /><em>на сервер.</em></h1>
      <p>Твоя сборка, Java и параметры запуска уже подготовлены. Выбери способ входа и отправляйся в мир.</p>
      <div className="details">
        <span><b>JAVA</b> {info.javaVersion}</span>
        <span><b>ПАМЯТЬ</b> {Math.round(info.memoryMb / 1024)} ГБ</span>
        <span><b>СЕРВЕР</b> {info.server}</span>
      </div>
    </section>

    <section className="launch-card">
      <div className="card-top"><div><span className="card-kicker">ДОСТУП К МИРУ</span><h2>Запуск игры</h2></div><span className="card-symbol">⌘</span></div>
      <div className="mode-tabs">
        <button className={mode === 'offline' ? 'active' : ''} onClick={() => setMode('offline')} type="button">По нику</button>
        <button className={mode === 'ely' ? 'active' : ''} onClick={() => setMode('ely')} type="button">Ely.by</button>
      </div>
      <form onSubmit={onPlay}>
        {mode === 'offline' ? <><label htmlFor="nick">НИК ИГРОКА</label><input id="nick" autoComplete="off" spellCheck="false" maxLength="16" placeholder="Введи свой ник" value={nick} onChange={e => setNick(e.target.value)} /><p className="hint">Используй тот же ник, что и раньше — к нему привязан твой прогресс.</p></> : <div className="ely-panel"><strong>Вход через Ely.by</strong><p>Войди в аккаунт через PineconeMC один раз, затем возвращайся сюда и нажимай «Играть».</p><button type="button" className="secondary" onClick={onElySettings}>Открыть вход в Ely.by ↗</button></div>}
        <button type="submit" className="play" disabled={busy}><img src={playImage} alt={busy ? 'Подготовка…' : 'Играть'} /></button>
      </form>
      <div className={`status ${error ? 'status-error' : ''}`}><span className="status-dot" />{status}</div>
    </section>
    <footer><span>GTNH 2.9.0 · PINECONEMC</span><div className="footer-actions"><button type="button" onClick={onElySettings} title="Настройки PineconeMC"><img src={settingsImage} alt="Настройки" /></button><button type="button" onClick={() => window.launcher.openDiscord()} title="Наш Discord"><img src={discordImage} alt="Discord" /></button></div></footer>
  </main>;
}

createRoot(document.getElementById('root')).render(<App />);
