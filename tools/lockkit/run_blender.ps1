# Run one lockkit script in headless Blender under the shared heavy-process lock.
# Usage: run_blender.ps1 <script.py> [script args...]
# BelowNormal priority, 10-minute limit, logs in GAW_LOCKKIT_LOG_DIR or the temporary directory.
param([Parameter(Mandatory = $true)][string]$Script, [Parameter(ValueFromRemainingArguments = $true)][string[]]$Rest)
$ErrorActionPreference = 'Stop'
$blender = if ($env:GAW_BLENDER_EXE) { $env:GAW_BLENDER_EXE } else { (Get-Command blender -CommandType Application).Source }
$logs = if ($env:GAW_LOCKKIT_LOG_DIR) { $env:GAW_LOCKKIT_LOG_DIR } else { Join-Path ([IO.Path]::GetTempPath()) 'gaw-lockkit' }
[IO.Directory]::CreateDirectory($logs) | Out-Null
$lock = Join-Path $logs 'HEAVY.lock'
$log = Join-Path $logs ('lockkit-' + [Guid]::NewGuid().ToString('N') + '.log')

$clock = [Diagnostics.Stopwatch]::StartNew()
while (!$lease) {
    try {
        $lease = [IO.File]::Open($lock, 'OpenOrCreate', 'ReadWrite', 'None')
    } catch [IO.IOException] {
        if ($clock.Elapsed.TotalSeconds -ge 600) { throw "Lockkit workspace stayed busy: $logs" }
        Start-Sleep -Seconds 2
    }
}
try {
    $argList = @('--background', '--factory-startup', '--python-exit-code', '1', '--python', "`"$Script`"", '--') + ($Rest | ForEach-Object { "`"$_`"" })
    $p = Start-Process -FilePath $blender -ArgumentList $argList -WindowStyle Hidden -PassThru `
        -RedirectStandardOutput $log -RedirectStandardError "$log.err"
    $p.PriorityClass = 'BelowNormal'
    if (-not $p.WaitForExit(600000)) {
        taskkill /PID $p.Id /T /F | Out-Null
        throw "Blender passed 10 minutes; killed PID $($p.Id)"
    }
    Get-Content $log | Where-Object { $_ -match '^\[lk\]|Error|Traceback|line \d+' } | Select-Object -Last 80
    Get-Content "$log.err" | Select-Object -Last 15
    if ($p.ExitCode -ne 0) { throw "Blender exited with code $($p.ExitCode). See $log." }
} finally {
    $lease.Dispose()
}
