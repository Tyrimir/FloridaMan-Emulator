@echo off
rem Sets NVIDIA's shader heap to 2 GiB for FloridaMan.exe (driver setting 0x001ABC0F, profile "larp (shader heap)").
rem The default 512 MiB fills up minutes into play and the device is lost (exit -2005270523).
rem Undo with: FloridaMan.exe nv-profile --remove (as administrator).
net session >nul 2>&1
if errorlevel 1 (
  echo Asking Windows for administrator rights...
  powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
  exit /b
)
cd /d "%~dp0"
"%~dp0target\release\FloridaMan.exe" nv-profile --mb 2048 --exe "game_scarlett_master.exe"
echo.
echo Now applied:
"%~dp0target\release\FloridaMan.exe" nv-profile
pause
