@echo off
chcp 65001 > nul
echo ========================================================
echo       ЗАПУСК БОТА-МОДЕРАТОРА АПЕКС (RUST EDITION)
echo ========================================================
cd /d "%~dp0"
set PATH=%~dp0..\w64devkit\bin;%PATH%
set RUST_LOG=info
target\debug\apex_moderator.exe
pause
