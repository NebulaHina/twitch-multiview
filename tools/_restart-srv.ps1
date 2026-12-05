$ErrorActionPreference = 'SilentlyContinue'
Write-Host 'stopping server...'
Get-CimInstance Win32_Process -Filter "Name='node.exe'" | Where-Object { $_.CommandLine -like '*twitch-multiview*server.js*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
$c = Get-NetTCPConnection -LocalPort 8799 -State Listen | Select-Object -First 1
if ($c) { Stop-Process -Id $c.OwningProcess -Force }
Start-Sleep -Seconds 2
Start-Process -FilePath 'wscript.exe' -ArgumentList ('"' + (Join-Path $PSScriptRoot '..\run-hidden.vbs') + '"') -WorkingDirectory (Resolve-Path (Join-Path $PSScriptRoot '..')) -WindowStyle Hidden
for ($i = 0; $i -lt 20; $i++) {
  Start-Sleep -Milliseconds 400
  try { $r = Invoke-RestMethod -Uri 'http://127.0.0.1:8799/api/status' -TimeoutSec 2; Write-Host ('server up: ' + ($r | ConvertTo-Json -Compress)); exit 0 } catch { }
}
Write-Host 'server did not come up (see server.log)'
exit 1