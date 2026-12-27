@echo off
title Menyoo DX12 - Universal Installer
(
    powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\install.ps1" -Interactive %*
    if errorlevel 1 (
        echo.
        echo Installer stopped with an error. Check the message above.
        echo.
        if not defined MENYOO_NO_PAUSE pause
        exit /b 1
    ) else (
        echo.
        echo   Tip: Press Enter on the first menu for 1-click Install / Update.
        echo        Americas Launcher users do not need to find Vodka, Darner, or LMB folders.
        echo   Tip: Already using OptiScaler, ReShade, or another dxgi.dll mod? Use Advanced
        echo        and pick version.dll -- never rename dxgi.dll to a random name.
        echo.
        if not defined MENYOO_NO_PAUSE pause
        exit /b 0
    )
)
