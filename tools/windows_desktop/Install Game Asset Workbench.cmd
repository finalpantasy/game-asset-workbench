@echo off
powershell.exe -NoLogo -NoProfile -ExecutionPolicy Bypass -File "%~dp0Install-GawWorkbench.ps1"
if errorlevel 1 (
  pause
  exit /b 1
)
