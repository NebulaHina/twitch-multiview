$ours = Get-CimInstance Win32_Process -Filter "Name='thorium.exe'" |
  Where-Object { $_.CommandLine -like '*twitch-multiview*' }
"count=" + ($ours | Measure-Object).Count
$ours | Select-Object -First 1 -ExpandProperty CommandLine
