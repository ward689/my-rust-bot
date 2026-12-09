$ErrorActionPreference = "Continue"

$RootDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$DashboardDir = Join-Path (Split-Path -Parent $RootDir) "apex_web_dashboard"
$BridgeSecret = if ($env:BRIDGE_SECRET) { $env:BRIDGE_SECRET } else { "apex_bridge_2027" }

$env:OLLAMA_MODELS = "D:\OllamaModels"
$env:BRIDGE_SECRET = $BridgeSecret

Write-Host "[Apex PC Bridge] Starting PC services..." -ForegroundColor Cyan

# 1. Start Ollama if port 11434 is not listening
$ollamaUp = Get-NetTCPConnection -LocalPort 11434 -State Listen -ErrorAction SilentlyContinue
if (-not $ollamaUp) {
    Write-Host "[1/4] Starting Ollama (OLLAMA_MODELS=D:\OllamaModels)..."
    Start-Process -FilePath "ollama" -ArgumentList "serve" -WindowStyle Hidden
    Start-Sleep -Seconds 3
} else {
    Write-Host "[1/4] Ollama already running on port 11434."
}

# 2. Start Voice Assistant Service (port 5005)
$voiceUp = Get-NetTCPConnection -LocalPort 5005 -State Listen -ErrorAction SilentlyContinue
if (-not $voiceUp) {
    Write-Host "[2/4] Starting assistant\service.py on port 5005..."
    Start-Process -FilePath "python" -ArgumentList "assistant\service.py" -WorkingDirectory $RootDir -WindowStyle Minimized
} else {
    Write-Host "[2/4] Voice Assistant already running on port 5005."
}

# 3. Start Web Dashboard & Reverse Bridge (port 8090)
$dashUp = Get-NetTCPConnection -LocalPort 8090 -State Listen -ErrorAction SilentlyContinue
if (-not $dashUp) {
    Write-Host "[3/4] Starting apex_web_dashboard\server.py on port 8090..."
    Start-Process -FilePath "python" -ArgumentList "server.py" -WorkingDirectory $DashboardDir -WindowStyle Minimized
} else {
    Write-Host "[3/4] Web Dashboard already running on port 8090."
}

# 4. Start Cloudflare Quick Tunnel to 127.0.0.1:8090
$TunnelLog = Join-Path $RootDir "cloudflared_bridge.log"
if (Test-Path $TunnelLog) { Remove-Item $TunnelLog -Force -ErrorAction SilentlyContinue }

# Stop any previous cloudflared quick tunnel so we get a clean URL
Get-Process -Name "cloudflared" -ErrorAction SilentlyContinue | Stop-Process -Force -ErrorAction SilentlyContinue
Start-Sleep -Seconds 1

Write-Host "[4/4] Starting cloudflared tunnel -> http://127.0.0.1:8090..."
Start-Process -FilePath "cloudflared" -ArgumentList "tunnel", "--url", "http://127.0.0.1:8090", "--logfile", $TunnelLog -WindowStyle Hidden

$TunnelUrl = $null
for ($i = 0; $i -lt 25; $i++) {
    Start-Sleep -Seconds 1
    if (Test-Path $TunnelLog) {
        $content = Get-Content $TunnelLog -Raw -ErrorAction SilentlyContinue
        if ($content -match "https://[a-z0-9-]+\.trycloudflare\.com") {
            $TunnelUrl = $matches[0]
            break
        }
    }
}

if (-not $TunnelUrl) {
    Write-Host "ERROR: Timed out waiting for cloudflared tunnel URL. Check $TunnelLog" -ForegroundColor Red
    exit 1
}

Write-Host "Tunnel URL: $TunnelUrl" -ForegroundColor Green

# Wait up to 15s for Voice Assistant HTTP endpoint on 5005
for ($i = 0; $i -lt 15; $i++) {
    $voiceReady = Get-NetTCPConnection -LocalPort 5005 -State Listen -ErrorAction SilentlyContinue
    if ($voiceReady) { break }
    Start-Sleep -Seconds 1
}

try {
    $body = @{ url = $TunnelUrl; secret = $BridgeSecret } | ConvertTo-Json
    $resp = Invoke-RestMethod -Method Post -Uri "http://127.0.0.1:5005/announce_bridge" -ContentType "application/json" -Body $body -TimeoutSec 15
    Write-Host "Bridge announced to cloud bot: $($resp | ConvertTo-Json -Compress)" -ForegroundColor Green
} catch {
    Write-Host "WARNING: Failed to call /announce_bridge on 127.0.0.1:5005: $_" -ForegroundColor Yellow
}
