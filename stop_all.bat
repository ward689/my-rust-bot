@echo off
title Stop Apex Bot & Services

net session >nul 2>&1
if %errorLevel% neq 0 (
    powershell -NoProfile -Command "Start-Process -FilePath '%~f0' -Verb RunAs"
    exit /b
)

echo Stopping Apex Bot and all services...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "Stop-ScheduledTask -TaskName 'ApexModeratorBoot' -ErrorAction SilentlyContinue;" ^
  "Get-CimInstance Win32_Process | Where-Object { ($_.Name -eq 'powershell.exe' -and $_.CommandLine -match 'boot_all\.ps1') -or ($_.Name -eq 'python.exe' -and ($_.CommandLine -match 'service\.py' -or $_.CommandLine -match 'server\.py')) -or $_.Name -eq 'apex_moderator.exe' -or $_.Name -eq 'cloudflared.exe' } | ForEach-Object { Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue };" ^
  "Write-Host 'SUCCESS: Apex Bot and services stopped.' -ForegroundColor Yellow"
timeout /t 3 >nul
