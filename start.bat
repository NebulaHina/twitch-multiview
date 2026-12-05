@echo off
cd /d "%~dp0"
chcp 65001 >nul
curl -s -o nul --max-time 1 http://127.0.0.1:8799/api/status
if errorlevel 1 (
  echo Twitch 掛台：啟動伺服器（背景執行，不會開視窗）...
  wscript //nologo "%~dp0run-hidden.vbs"
  timeout /t 3 >nul
) else (
  echo Twitch 掛台：伺服器已在執行，開控制面板（不會自動開直播視窗）。
)
if defined TW_BROWSER (
  start "" "%TW_BROWSER%" --app=http://127.0.0.1:8799/
) else (
  start "" "%LOCALAPPDATA%\Thorium\Application\thorium.exe" --app=http://127.0.0.1:8799/
)
exit
