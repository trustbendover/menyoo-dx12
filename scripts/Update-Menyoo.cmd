@echo off
title Menyoo DX12 - 1-Click Auto-Updater
rem v4.4.1: install.ps1 -Update copies a missing rvas.json / names.json from an
rem existing runner menyooStuff folder (Vodka, LMB, sibling installs) and never
rem overwrites a populated rvas.json already in the target folder.
(
    if exist "%~dp0scripts\install.ps1" (
        powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\install.ps1" -Update %*
    ) else if exist "%~dp0mods\menyooStuff\install.ps1" (
        powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0mods\menyooStuff\install.ps1" -Update -GameDir "%~dp0." %*
    ) else if exist "%~dp0menyooStuff\install.ps1" (
        powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0menyooStuff\install.ps1" -Update -GameDir "%~dp0." %*
    ) else if exist "%~dp0install.ps1" (
        powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install.ps1" -Update %*
    ) else (
        echo.
        echo [!] Could not locate scripts\install.ps1 or menyooStuff\install.ps1 next to Update-Menyoo.cmd.
        echo     Download the latest Release .zip from https://github.com/joeplenty/menyoo-dx12/releases/latest
        cmd /c exit 1
    )
    if errorlevel 1 (
        echo.
        echo Updater stopped with an error. Check the message above.
        echo.
        if not defined MENYOO_NO_PAUSE pause
        exit /b 1
    ) else (
        echo.
        if not defined MENYOO_NO_PAUSE pause
        exit /b 0
    )
)
