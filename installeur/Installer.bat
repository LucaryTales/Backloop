@echo off
title Backloop
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $src=Join-Path '%~dp0' 'Backloop.exe'; $dst=Join-Path $env:LOCALAPPDATA 'Programs\Backloop'; Get-Process Backloop -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1; New-Item -ItemType Directory -Force $dst | Out-Null; Copy-Item $src $dst -Force; $exe=Join-Path $dst 'Backloop.exe'; $lnk=Join-Path ([Environment]::GetFolderPath('Programs')) 'Backloop.lnk'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($lnk); $s.TargetPath=$exe; $s.Description='Fond d''ecran anime'; $s.Save(); Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Backloop' -Value ('\"'+$exe+'\" --attendre'); New-Item -ItemType Directory -Force (Join-Path ([Environment]::GetFolderPath('MyVideos')) 'Backloop') | Out-Null; Start-Process $exe"
if errorlevel 1 (echo. & echo L'installation a echoue. / Installation failed. & pause & exit /b 1)
echo.
echo Backloop est installe et lance.
echo Clique sur son icone en bas a droite de la barre des taches pour choisir tes fonds.
echo Tes videos vont dans le dossier Videos\Backloop.
echo.
echo Backloop is installed and running.
echo Click its icon at the bottom right of the taskbar to choose your wallpapers.
echo Put your videos in the Videos\Backloop folder.
echo.
pause
