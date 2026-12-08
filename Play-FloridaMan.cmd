@echo off
rem FloridaMan on larp (gamingwithhomie/larp). Data, save and settings (F10) in F:\Games\larp-data\play;
rem keys in F:\Games\larp-data\controls.ini. Controls and button prompts are F10 choices (menu_style.ini), not set here. The first start translates every shader again (long).
rem The log of the last start is F:\Games\larp-data\logs\play.log (the one before it, play-prev.log).
cd /d "%~dp0"
set "LOCALAPPDATA=F:\Games\larp-data\home"
set "LARP_DATA_DIR=F:\Games\larp-data\play"
set "LARP_CACHE_DIR=F:\Games\larp-data\cache"
set "LARP_DLSS_PATH=F:\Games\cnf-data\home\darner\nvidia-sdk\Streamline\bin\x64"
set "LARP_SHADER_REPLACE=%~dp0target\shader-replace"
set "LARP_CONTROLS_INI=F:\Games\larp-data\controls.ini"
set "LARP_PRELOAD_THREADS=high"
rem Driver 621.01 reports byte-offset buffer views (591.59 did not); two GPU removals (0x887A0005) followed
rem on it, so views are made by element as on 591.59.
set "LARP_BYTE_VIEWS=0"
rem Temporary: device-removed data (the command each list stopped at, the faulting address) for the GPU removals; a small cost, take out once they are found.
set "LARP_D3D12_DRED=1"
rem Lua mods (F4 menu, docs/lua-modding.md): a folder outside the source tree.
set "LARP_MODS=F:\Games\cnf-data\mods"
rem The F4 mod menu's actions run through the title's own code (docs/mod-menu.md).
set "LARP_GAME_ACTIONS=1"

set "LOG=F:\Games\larp-data\logs\play.log"
if exist "%LOG%" move /y "%LOG%" "F:\Games\larp-data\logs\play-prev.log" >nul
echo Playing. The log goes to %LOG%
"%~dp0target\release\FloridaMan.exe" run "F:\Games\GTA6XBOX\game_scarlett_master.exe" --console series-x --execute %* 2>"%LOG%"
pause
