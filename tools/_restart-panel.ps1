$ErrorActionPreference = 'SilentlyContinue'
Write-Host 'restarting playback window...'
Get-CimInstance Win32_Process -Filter "Name='thorium.exe'" | Where-Object { $_.CommandLine -like '*profile-onewin2*' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force }
Start-Sleep -Seconds 1
try { $r = Invoke-RestMethod -Uri 'http://127.0.0.1:8799/api/openone' -Method Post -Body '{}' -ContentType 'application/json' -TimeoutSec 6; Write-Host ($r | ConvertTo-Json -Compress) } catch { Write-Host ('failed: ' + $_.Exception.Message); exit 1 }