@echo off
rem Runs install.ps1 whatever the PowerShell execution policy of the machine.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" %*
exit /b %ERRORLEVEL%
