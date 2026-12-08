@echo off
setlocal
title FloridaMan - Step 2: NVIDIA shader heap
net session >nul 2>&1
if errorlevel 1 (
    echo Right-click this file and choose "Run as administrator".
    pause
    exit /b 1
)
echo NVIDIA's default 512 MiB shader heap makes the GPU drop out (0x887A0005) a few minutes in.
echo   [1] 2048 MiB - 12 GB+ VRAM
echo   [2] 1024 MiB - 8-10 GB VRAM
choice /c 12 /n /m "Press 1 or 2: "
if errorlevel 2 (set "HEAP_MB=1024") else (set "HEAP_MB=2048")
"%~dp0bin\FloridaMan.exe" nv-profile --mb %HEAP_MB%
echo.
"%~dp0bin\FloridaMan.exe" nv-profile
echo.
echo Done. Run it again after every NVIDIA driver update.
pause
