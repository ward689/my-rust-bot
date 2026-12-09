@echo off
title Install Apex Bot Windows Boot Service
echo Installing Apex Bot to start automatically on Windows boot (before login)...
powershell -NoProfile -ExecutionPolicy Bypass -Command ^
  "$action = New-ScheduledTaskAction -Execute 'powershell.exe' -Argument '-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File \"C:\Users\ward\.gemini\antigravity\scratch\apex_moderator\boot_all.ps1\"';" ^
  "$trigger = New-ScheduledTaskTrigger -AtStartup;" ^
  "$trigger.Delay = 'PT5S';" ^
  "$principal = New-ScheduledTaskPrincipal -UserId 'NT AUTHORITY\SYSTEM' -LogonType ServiceAccount -RunLevel Highest;" ^
  "$settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries -ExecutionTimeLimit (New-TimeSpan -Days 0) -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 1);" ^
  "Register-ScheduledTask -TaskName 'ApexModeratorBoot' -Action $action -Trigger $trigger -Principal $principal -Settings $settings -Force | Out-Null;" ^
  "if ($?) { Write-Host 'SUCCESS: ApexModeratorBoot registered to start at Windows boot (SYSTEM, pre-login)!' -ForegroundColor Green } else { Write-Host 'FAILED: Please run this file as Administrator!' -ForegroundColor Red }"
pause
