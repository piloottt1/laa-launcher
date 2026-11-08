const { contextBridge, ipcRenderer } = require('electron');

contextBridge.exposeInMainWorld('launcher', {
  getInfo: () => ipcRenderer.invoke('get-info'),
  play: (options) => ipcRenderer.invoke('play', options),
  openPinecone: () => ipcRenderer.invoke('open-pinecone'),
  openDiscord: () => ipcRenderer.invoke('open-discord'),
  windowControl: (action) => ipcRenderer.invoke('window-control', action),
  onStatus: (callback) => {
    const listener = (_event, data) => callback(data);
    ipcRenderer.on('status', listener);
    return () => ipcRenderer.removeListener('status', listener);
  }
});
