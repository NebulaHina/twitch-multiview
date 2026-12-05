@echo off
rem Kill whatever is listening on the multiview port (a server started from the
rem launcher exe tree cannot spawn browser windows, so it must be replaced).
for /f "tokens=5" %%a in ('netstat -ano ^| findstr /r /c:":8799 .*LISTENING"') do taskkill /F /PID %%a >nul 2>&1
exit /b 0
