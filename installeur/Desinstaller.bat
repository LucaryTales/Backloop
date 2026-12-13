@echo off
title Desinstallation de Rustedwall
powershell -NoProfile -ExecutionPolicy Bypass -Command "Get-Process Rustedwall -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1; Remove-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Rustedwall' -ErrorAction SilentlyContinue; Remove-Item (Join-Path ([Environment]::GetFolderPath('Programs')) 'Rustedwall.lnk') -ErrorAction SilentlyContinue; Remove-Item (Join-Path $env:LOCALAPPDATA 'Programs\Rustedwall') -Recurse -Force -ErrorAction SilentlyContinue"
echo Rustedwall est desinstalle. Tes videos (Videos\Rustedwall) et tes reglages (%%APPDATA%%\Rustedwall) sont conserves.
pause
