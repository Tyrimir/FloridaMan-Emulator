@echo off
setlocal
title FloridaMan - Series X
set "FM_ROOT=%~dp0"
if "%FM_ROOT:~-1%"=="\" set "FM_ROOT=%FM_ROOT:~0,-1%"
if not exist "%FM_ROOT%\game-exe.txt" (
    echo Run 1-Select-Game.bat first.
    pause
    exit /b 1
)
rem game-exe.txt is UTF-8: read it with code page 65001, then restore.
set "FM_OLD_CP="
for /f "tokens=2 delims=:." %%c in ('chcp') do set /a "FM_OLD_CP=%%c"
chcp 65001 >nul
set /p "FM_GAME="<"%FM_ROOT%\game-exe.txt"
if defined FM_OLD_CP chcp %FM_OLD_CP% >nul
set "FM_GAME=%FM_GAME:"=%"
if not exist "%FM_GAME%" (
    echo The game in game-exe.txt was not found. Run 1-Select-Game.bat again.
    pause
    exit /b 1
)
for %%d in (cache data logs mods) do if not exist "%FM_ROOT%\%%d" mkdir "%FM_ROOT%\%%d"
set "LARP_CACHE_DIR=%FM_ROOT%\cache"
set "LARP_DATA_DIR=%FM_ROOT%\data"
set "LARP_MODS=%FM_ROOT%\mods"
set "LARP_DLSS_PATH=%FM_ROOT%\bin\dlss"
set "LARP_SHADER_REPLACE=%FM_ROOT%\bin\shader-replace"
set "LARP_CONTROLS_INI=%FM_ROOT%\controls.ini"
set "LARP_PRELOAD_THREADS=high"
if not defined LARP_GAME_ACTIONS set "LARP_GAME_ACTIONS=1"
set "LOG=%FM_ROOT%\logs\play.log"
if exist "%LOG%" move /y "%LOG%" "%FM_ROOT%\logs\play-prev.log" >nul
echo FloridaMan (Series X). The first start builds every shader and takes a while.
echo F10 settings, F4 GatorMenu, F9 overlay, Alt+Enter fullscreen. Log: %LOG%
"%FM_ROOT%\bin\FloridaMan.exe" run "%FM_GAME%" --console series-x --execute %* 2>"%LOG%"
pause
