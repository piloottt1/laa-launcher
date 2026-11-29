const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('launcher', {
  getState: () => ipcRenderer.invoke('get-state'),
  refreshCatalog: () => ipcRenderer.invoke('refresh-catalog'),
  setMemory: (value) => ipcRenderer.invoke('set-memory', value),
  setAuthMode: (mode) => ipcRenderer.invoke('set-auth-mode', mode),
  setLanguage: (language) => ipcRenderer.invoke('set-language', language),
  installPack: (id) => ipcRenderer.invoke('install-pack', id),
  updateAllPacks: () => ipcRenderer.invoke('update-all-packs'),
  updateLauncher: () => ipcRenderer.invoke('update-launcher'),
  play: (options) => ipcRenderer.invoke('play', options),
  openPinecone: () => ipcRenderer.invoke('open-pinecone'),
  openElyLogin: () => ipcRenderer.invoke('open-ely-login'),
  openDiscord: () => ipcRenderer.invoke('open-discord'),
  windowControl: (action) => ipcRenderer.invoke('window-control', action),
  onStatus: (callback) => {
    const listener = (_event, data) => callback(data);
    ipcRenderer.on('status', listener);
    return () => ipcRenderer.removeListener('status', listener);
  }
});
