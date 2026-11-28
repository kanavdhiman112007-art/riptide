@echo off
setlocal
if not "%~1"=="" goto console
set "launcher_target=%~dp0target"
if defined CARGO_TARGET_DIR set "launcher_target=%CARGO_TARGET_DIR%"
if exist "%launcher_target%\release\victory-launcher.exe" (
    start "" "%launcher_target%\release\victory-launcher.exe"
    exit /b
)

:console
pwsh -NoProfile -ExecutionPolicy Bypass -File "%~dp0scripts\play.ps1" %*
exit /b %errorlevel%
