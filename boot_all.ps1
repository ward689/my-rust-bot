$ErrorActionPreference = "Continue"

$RootDir = "C:\Users\ward\.gemini\antigravity\scratch\apex_moderator"
$DashboardDir = "C:\Users\ward\.gemini\antigravity\scratch\apex_web_dashboard"
$PythonExe = "C:\Users\ward\AppData\Local\Programs\Python\Python312\python.exe"
$OllamaExe = "C:\Users\ward\AppData\Local\Programs\Ollama\ollama.exe"
$CloudflaredExe = "C:\Program Files (x86)\cloudflared\cloudflared.exe"
$BotExe = Join-Path $RootDir "target\release\apex_moderator.exe"
$EnvFile = Join-Path $RootDir ".env"
$LogDir = Join-Path $RootDir "logs"

New-Item -ItemType Directory -Force -Path $LogDir | Out-Null

# Ensure user-level paths & models work even when launched by SYSTEM/ONSTART before user login
$FfmpegBin = "C:\Users\ward\AppData\Local\Microsoft\WinGet\Packages\Gyan.FFmpeg_Microsoft.Winget.Source_8wekyb3d8bbwe\ffmpeg-9.0-full_build\bin"
$WinGetLinks = "C:\Users\ward\AppData\Local\Microsoft\WinGet\Links"
$env:PATH = "$FfmpegBin;$WinGetLinks;$env:PATH"
$env:OLLAMA_MODELS = "D:\OllamaModels"
$env:PYTHONPATH = "C:\Users\ward\AppData\Roaming\Python\Python312\site-packages"
$env:PYTHONIOENCODING = "utf-8"
$env:USERPROFILE = "C:\Users\ward"
$env:HOME = "C:\Users\ward"

function Write-BootLog($msg) {
    $line = "[$(Get-Date -Format 'yyyy-MM-dd HH:mm:ss')] $msg"
    Add-Content -Path (Join-Path $LogDir "boot_all.log") -Value $line -Encoding UTF8
}

Write-BootLog "=== Apex Boot Launcher started ==="

# 1. Start Ollama (and verify it sees D:\OllamaModels; restart if Ollama Desktop started early with wrong path)
$ollamaListening = Get-NetTCPConnection -LocalPort 11434 -State Listen -ErrorAction SilentlyContinue
$ollamaHasModels = $false
if ($ollamaListening -and (Test-Path $OllamaExe)) {
    $listOut = & $OllamaExe list 2>$null | Out-String
    if ($listOut -match "qwen3\.5") { $ollamaHasModels = $true }
}
if (-not $ollamaListening -or -not $ollamaHasModels) {
    if (Test-Path $OllamaExe) {
        if ($ollamaListening) {
            Write-BootLog "Ollama running without D:\OllamaModels; restarting with OLLAMA_MODELS=D:\OllamaModels..."
            Get-Process -Name "ollama*" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
            Start-Sleep -Seconds 1
        } else {
            Write-BootLog "Starting Ollama..."
        }
        Start-Process -FilePath $OllamaExe -ArgumentList "serve" -WindowStyle Hidden
        Start-Sleep -Seconds 3
    }
} else {
    Write-BootLog "Ollama already listening on 11434 with D:\OllamaModels."
}

# 2. Start Voice Assistant (port 5005)
if (-not (Get-NetTCPConnection -LocalPort 5005 -State Listen -ErrorAction SilentlyContinue)) {
    Write-BootLog "Starting assistant\service.py..."
    Start-Process -FilePath $PythonExe -ArgumentList "assistant\service.py" -WorkingDirectory $RootDir -WindowStyle Hidden `
        -RedirectStandardOutput (Join-Path $LogDir "service_out.log") `
        -RedirectStandardError (Join-Path $LogDir "service_err.log")
} else {
    Write-BootLog "Voice Assistant already listening on 5005."
}

# 3. Start Web Dashboard (port 8090)
if (-not (Get-NetTCPConnection -LocalPort 8090 -State Listen -ErrorAction SilentlyContinue)) {
    Write-BootLog "Starting apex_web_dashboard\server.py..."
    Start-Process -FilePath $PythonExe -ArgumentList "server.py" -WorkingDirectory $DashboardDir -WindowStyle Hidden `
        -RedirectStandardOutput (Join-Path $LogDir "dashboard_out.log") `
        -RedirectStandardError (Join-Path $LogDir "dashboard_err.log")
} else {
    Write-BootLog "Web Dashboard already listening on 8090."
}

# 4. Start Cloudflared tunnel for Dashboard & update DASHBOARD_URL in .env
$TunnelLog = Join-Path $LogDir "cloudflared_boot.log"
if (Test-Path $CloudflaredExe) {
    if (-not (Get-Process -Name "cloudflared" -ErrorAction SilentlyContinue)) {
        if (Test-Path $TunnelLog) { Remove-Item $TunnelLog -Force -ErrorAction SilentlyContinue }
        Write-BootLog "Starting cloudflared tunnel -> http://127.0.0.1:8090..."
        Start-Process -FilePath $CloudflaredExe -ArgumentList "tunnel", "--url", "http://127.0.0.1:8090", "--logfile", $TunnelLog -WindowStyle Hidden

        for ($i = 0; $i -lt 20; $i++) {
            Start-Sleep -Seconds 1
            if (Test-Path $TunnelLog) {
                $cfText = Get-Content $TunnelLog -Raw -ErrorAction SilentlyContinue
                if ($cfText -match "https://[a-z0-9-]+\.trycloudflare\.com") {
                    $newUrl = $matches[0]
                    Write-BootLog "Cloudflared URL: $newUrl"
                    if (Test-Path $EnvFile) {
                        $envRaw = Get-Content $EnvFile -Raw -Encoding UTF8
                        if ($envRaw -match "(?m)^DASHBOARD_URL=.*$") {
                            $envRaw = $envRaw -replace "(?m)^DASHBOARD_URL=.*$", "DASHBOARD_URL=$newUrl"
                        } else {
                            $envRaw = $envRaw.TrimEnd() + "`r`nDASHBOARD_URL=$newUrl`r`n"
                        }
                        Set-Content -Path $EnvFile -Value $envRaw -Encoding UTF8 -NoNewline
                    }
                    break
                }
            }
        }
    } else {
        Write-BootLog "cloudflared already running."
    }
}

# 5. Start Rust Bot (apex_moderator.exe) with watchdog
if (-not (Get-Process -Name "apex_moderator" -ErrorAction SilentlyContinue)) {
    Write-BootLog "Starting apex_moderator.exe..."
    while ($true) {
        if (-not (Get-Process -Name "apex_moderator" -ErrorAction SilentlyContinue)) {
            $proc = Start-Process -FilePath $BotExe -WorkingDirectory $RootDir -WindowStyle Hidden -PassThru `
                -RedirectStandardOutput (Join-Path $LogDir "bot_out.log") `
                -RedirectStandardError (Join-Path $LogDir "bot_err.log")
            $proc.WaitForExit()
            Write-BootLog "apex_moderator.exe exited with code $($proc.ExitCode); restarting in 3s..."
            Start-Sleep -Seconds 3
        } else {
            Start-Sleep -Seconds 10
        }
    }
} else {
    Write-BootLog "apex_moderator.exe already running."
}
