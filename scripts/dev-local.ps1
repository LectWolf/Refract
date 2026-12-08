# Local development launcher for Refract (Backend :8080 + Web Console :5173)
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
Write-Host "Starting Refract local gateway on http://127.0.0.1:8080 ..." -ForegroundColor Cyan
$backend = Start-Process -FilePath "cargo" -ArgumentList "run","-p","refract-server" -WorkingDirectory $root -PassThru

Write-Host "Starting Refract Web Console on http://localhost:5173 ..." -ForegroundColor Green
try {
    pnpm --dir "$root\web" dev
} finally {
    if ($backend -and -not $backend.HasExited) {
        Stop-Process -Id $backend.Id -Force
    }
}
