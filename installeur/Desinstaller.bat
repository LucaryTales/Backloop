@echo off
title Desinstallation de Backloop
powershell -NoProfile -ExecutionPolicy Bypass -Command "Get-Process Backloop -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1; Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Backloop' -ErrorAction SilentlyContinue; Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'Backloop.lnk') -ErrorAction SilentlyContinue; Remove-Item (Join-Path $env:LOCALAPPDATA 'Programs\Backloop') -Recurse -Force -ErrorAction SilentlyContinue"
echo Backloop est desinstalle. Tes videos (Videos\Backloop) et tes reglages (%%APPDATA%%\Backloop) sont conserves.
pause
