@echo off
title Installation de Rustedwall
powershell -NoProfile -ExecutionPolicy Bypass -Command "$ErrorActionPreference='Stop'; $src=Join-Path '%~dp0' 'Rustedwall.exe'; $dst=Join-Path $env:LOCALAPPDATA 'Programs\Rustedwall'; Get-Process Rustedwall -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1; New-Item -ItemType Directory -Force $dst | Out-Null; Copy-Item $src $dst -Force; $exe=Join-Path $dst 'Rustedwall.exe'; $lnk=Join-Path ([Environment]::GetFolderPath('Programs')) 'Rustedwall.lnk'; $s=(New-Object -ComObject WScript.Shell).CreateShortcut($lnk); $s.TargetPath=$exe; $s.Description='Fond d''ecran anime'; $s.Save(); Set-ItemProperty 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run' -Name 'Rustedwall' -Value ('\"'+$exe+'\" --attendre'); New-Item -ItemType Directory -Force (Join-Path ([Environment]::GetFolderPath('MyVideos')) 'Rustedwall') | Out-Null; Start-Process $exe"
if errorlevel 1 (echo. & echo L'installation a echoue. & pause & exit /b 1)
echo.
echo Rustedwall est installe et lance.
echo Clique sur son icone dans la zone de notification (en bas a droite) pour choisir tes fonds.
echo Mets tes videos dans le dossier Videos\Rustedwall.
echo.
pause
