const fs = require('node:fs');
const path = require('node:path');
const { spawn } = require('node:child_process');
const { downloadArtifact, extractZip } = require('./updates.cjs');

const SCRIPT = `param([int]$ParentProcessId, [string]$Stage, [string]$Target, [string]$LogFile)
$ErrorActionPreference = 'Stop'
try {
  Wait-Process -Id $ParentProcessId -ErrorAction SilentlyContinue
  Start-Sleep -Seconds 2
  $stagePath = (Resolve-Path -LiteralPath $Stage).Path
  $targetPath = (Resolve-Path -LiteralPath $Target).Path
  $dataPath = [System.IO.Path]::GetFullPath((Join-Path $targetPath 'data') + [System.IO.Path]::DirectorySeparatorChar)
  if (-not $stagePath.StartsWith($dataPath, [System.StringComparison]::OrdinalIgnoreCase)) { throw 'Stage is outside the launcher data folder' }
  if (-not (Test-Path -LiteralPath (Join-Path $stagePath 'LAA Launcher.exe'))) { throw 'Launcher executable is missing from update' }
  $success = $false
  for ($attempt = 1; $attempt -le 10; $attempt++) {
    & robocopy $stagePath $targetPath /E /R:2 /W:2 /NFL /NDL /NJH /NJS /NP | Out-Null
    if ($LASTEXITCODE -lt 8) { $success = $true; break }
    Start-Sleep -Seconds 3
  }
  if (-not $success) { throw 'Could not copy the update files' }
  $launcher = Start-Process -FilePath (Join-Path $targetPath 'LAA Launcher.exe') -WorkingDirectory $targetPath -WindowStyle Normal -PassThru
  Start-Sleep -Seconds 5
  $launcher.Refresh()
  if ($launcher.HasExited) { throw 'Updated launcher exited immediately' }
  Set-Content -LiteralPath $LogFile -Value ('Launcher update installed and restarted successfully. Process: ' + $launcher.Id) -Encoding UTF8
} catch {
  Set-Content -LiteralPath $LogFile -Value $_.Exception.Message -Encoding UTF8
}
`;

// Starting PowerShell directly from Electron leaves it in Electron's process
// group, so app.quit() can terminate it before the script runs. A short-lived
// PowerShell process uses Start-Process to launch the independent updater.
const STARTER = `param([string]$Script, [int]$ParentProcessId, [string]$Stage, [string]$Target, [string]$LogFile)
$ErrorActionPreference = 'Stop'
try {
  $quotedScript = [char]34 + $Script + [char]34
  $quotedStage = [char]34 + $Stage + [char]34
  $quotedTarget = [char]34 + $Target + [char]34
  $quotedLog = [char]34 + $LogFile + [char]34
  $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-WindowStyle', 'Hidden', '-File', $quotedScript, '-ParentProcessId', [string]$ParentProcessId, '-Stage', $quotedStage, '-Target', $quotedTarget, '-LogFile', $quotedLog)
  $updater = Start-Process -FilePath (Join-Path $PSHOME 'powershell.exe') -ArgumentList $arguments -WindowStyle Hidden -PassThru
  Set-Content -LiteralPath $LogFile -Value ('Updater process started: ' + $updater.Id) -Encoding UTF8
} catch {
  Set-Content -LiteralPath $LogFile -Value $_.Exception.Message -Encoding UTF8
  exit 1
}
`;

function startUpdater(starter, script, stage, portableRoot, log) {
  return new Promise((resolve, reject) => {
    const child = spawn('powershell.exe', [
      '-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', starter,
      '-Script', script, '-ParentProcessId', String(process.pid),
      '-Stage', stage, '-Target', portableRoot, '-LogFile', log
    ], { windowsHide: true, stdio: ['ignore', 'ignore', 'pipe'] });
    let errorText = '';
    child.stderr.on('data', chunk => { errorText += chunk.toString(); });
    child.once('error', reject);
    child.once('close', code => code === 0 ? resolve() : reject(new Error(errorText.trim() || 'Не удалось запустить обновление лаунчера')));
  });
}

async function stageLauncherUpdate(artifact, dataRoot, portableRoot, onStatus = () => {}) {
  const archive = path.join(dataRoot, 'downloads', `launcher-${artifact.version}.zip`);
  const stage = path.join(dataRoot, 'launcher-staging', artifact.version);
  onStatus('Скачиваю обновление лаунчера…');
  await downloadArtifact(artifact, archive, (a, b) => onStatus(`Лаунчер: ${b ? Math.floor(a / b * 100) + '%' : Math.floor(a / 1048576) + ' МБ'}`));
  onStatus('Проверяю и распаковываю лаунчер…');
  await fs.promises.mkdir(stage, { recursive: true });
  await extractZip(archive, stage);
  if (!fs.existsSync(path.join(stage, 'LAA Launcher.exe'))) throw new Error('В архиве нет LAA Launcher.exe');
  const script = path.join(dataRoot, 'apply-launcher-update.ps1');
  await fs.promises.writeFile(script, SCRIPT, 'utf8');
  const starter = path.join(dataRoot, 'start-launcher-update.ps1');
  await fs.promises.writeFile(starter, STARTER, 'utf8');
  const log = path.join(dataRoot, 'launcher-update.log');
  await startUpdater(starter, script, stage, portableRoot, log);
}

module.exports = { stageLauncherUpdate };
