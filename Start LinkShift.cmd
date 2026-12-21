@echo off
cd /d "%~dp0"
if not exist "node_modules\electron\package.json" (
  call npm.cmd ci || exit /b 1
)
call npm.cmd run build || exit /b 1
node -p "require('electron')" >nul || exit /b 1
start "" "node_modules\electron\dist\electron.exe" .
