@echo off
setlocal
title FloridaMan - Step 1: Select your game
set "FM_ROOT=%~dp0"
if "%FM_ROOT:~-1%"=="\" set "FM_ROOT=%FM_ROOT:~0,-1%"
echo Pick your unpacked Xbox Series X^|S game's main .exe.
powershell.exe -NoProfile -ExecutionPolicy Bypass -STA -Command "Add-Type -AssemblyName System.Windows.Forms; $d = New-Object System.Windows.Forms.OpenFileDialog; $d.Title = 'Select the game''s main .exe'; $d.Filter = 'Game executable (*.exe)|*.exe'; if ($d.ShowDialog() -eq 'OK') { [IO.File]::WriteAllText((Join-Path $env:FM_ROOT 'game-exe.txt'), $d.FileName + \"`r`n\", [Text.UTF8Encoding]::new($false)); Write-Host ('Saved: ' + $d.FileName) -ForegroundColor Green } else { Write-Host 'Cancelled.' -ForegroundColor Yellow; exit 1 }"
echo.
pause
