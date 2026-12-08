# Verifies that the laptop never enters Modern Standby and keeps network alive during a Stay Awake run.
#
#   powershell -File tools\standby-test.ps1 -Minutes 40
#
# Pass condition:
#   - 0 Kernel-Power 506 (enter Modern Standby) events
#   - largest gap between 5 s log lines < 15 s
#   - 0 failed pings

param(
    [int]$Minutes = 40
)

$ErrorActionPreference = 'Continue'
$logPath = Join-Path $env:TEMP 'standby-test.log'
$start = Get-Date
$end = $start.AddMinutes($Minutes)

"Start: $($start.ToString('o')) | Planned duration: $Minutes min" | Set-Content -Path $logPath -Encoding utf8
Write-Host "Logging every 5 s to $logPath until $($end.ToString('T')) (Ctrl+C to stop early)..."

$prev = $null
$maxGapSec = 0.0
$failedPings = 0
$samples = 0

try {
    while ((Get-Date) -lt $end) {
        $now = Get-Date
        if ($null -ne $prev) {
            $gap = ($now - $prev).TotalSeconds
            if ($gap -gt $maxGapSec) { $maxGapSec = $gap }
        }
        $prev = $now

        $bat = Get-CimInstance -ClassName Win32_Battery -ErrorAction SilentlyContinue | Select-Object -First 1
        $pct = if ($bat) { "$($bat.EstimatedChargeRemaining)%" } else { "n/a" }
        $pingOk = Test-Connection 1.1.1.1 -Count 1 -Quiet -ErrorAction SilentlyContinue
        if (-not $pingOk) { $failedPings++ }
        $samples++

        $line = "{0} | Battery: {1,4} | Ping 1.1.1.1: {2}" -f $now.ToString('yyyy-MM-dd HH:mm:ss'), $pct, ($(if ($pingOk) { 'OK' } else { 'FAIL' }))
        Add-Content -Path $logPath -Value $line -Encoding utf8
        Write-Host $line

        $remaining = ($end - (Get-Date)).TotalSeconds
        if ($remaining -le 0) { break }
        Start-Sleep -Seconds ([Math]::Min(5, [Math]::Ceiling($remaining)))
    }
}
finally {
    Write-Host ""
    Write-Host "================ STANDBY TEST SUMMARY ================"
    Write-Host "Log file:       $logPath"
    Write-Host "Samples:        $samples"
    Write-Host ("Largest gap:    {0:N1} s (pass: < 15 s)" -f $maxGapSec)
    Write-Host "Failed pings:   $failedPings (pass: 0)"
    Write-Host ""
    Write-Host "Kernel-Power 506/507 events since $($start.ToString('G')):"

    $events = Get-WinEvent -FilterHashtable @{
        LogName      = 'System'
        ProviderName = 'Microsoft-Windows-Kernel-Power'
        Id           = 506, 507
        StartTime    = $start
    } -ErrorAction SilentlyContinue

    if (-not $events) {
        Write-Host "  (none — PASS)"
    }
    else {
        foreach ($ev in ($events | Sort-Object TimeCreated)) {
            $kind = if ($ev.Id -eq 506) { 'ENTER standby (506)' } else { 'EXIT standby (507)' }
            $reasonLine = ($ev.Message -split "`r?`n" | Where-Object { $_ -match 'Reason' } | Select-Object -First 1)
            if (-not $reasonLine) { $reasonLine = ($ev.Message -split "`r?`n" | Select-Object -First 1) }
            Write-Host ("  {0} | {1} | {2}" -f $ev.TimeCreated.ToString('yyyy-MM-dd HH:mm:ss'), $kind, $reasonLine.Trim())
        }
    }

    $enterCount = @($events | Where-Object { $_.Id -eq 506 }).Count
    $passed = ($enterCount -eq 0) -and ($maxGapSec -lt 15) -and ($failedPings -eq 0)
    Write-Host ""
    Write-Host ("OVERALL: {0}" -f ($(if ($passed) { 'PASS' } else { 'FAIL' })))
    Write-Host "======================================================"
}
