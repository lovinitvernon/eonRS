@echo off
setlocal
where pwsh.exe >nul 2>&1
if errorlevel 1 (
  echo PowerShell 7 is required. See README.md for manual installation.
  pause
  exit /b 1
)
pwsh.exe -NoLogo -NoProfile -File "%~dp0install-local-player.ps1"
set "install_result=%errorlevel%"
pause
exit /b %install_result%
