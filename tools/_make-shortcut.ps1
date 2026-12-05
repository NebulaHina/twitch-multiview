$root = 'C:\Users\NebulaHina\Documents\deepseek-harness\default-workspace\twitch-multiview'
$desktop = [Environment]::GetFolderPath('Desktop')
$name = 'Twitch ' + [char]0x639B + [char]0x53F0 + '.lnk'
$lnk = Join-Path $desktop $name
$ws = New-Object -ComObject WScript.Shell
$s = $ws.CreateShortcut($lnk)
$s.TargetPath = Join-Path $env:WINDIR 'System32\wscript.exe'
$s.Arguments = '"' + (Join-Path $root 'tools\launch-panel.vbs') + '"'
$s.WorkingDirectory = $root
$s.IconLocation = (Join-Path $root 'app.ico') + ',0'
$s.Description = 'Twitch multiview'
$s.Save()
"made: $lnk"
# remove the mojibake shortcut made earlier
Get-ChildItem $desktop -Filter 'Twitch *.lnk' | Where-Object { $_.Name -notlike ($name) } | ForEach-Object { "removing: " + $_.Name; Remove-Item $_.FullName -Force }
