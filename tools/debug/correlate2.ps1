param([int]$Seconds = 600)
$log = "$env:APPDATA\com.remoteenv.collector\logs\collector.log"
$out = 'D:\Files\Develop\Cross-Platform\RemoteEnvCollector\tools\debug\correlate2.csv'
"t,priv_mb,ws_mb,cpu_s,log_last_epoch,log_last_state,log_lines" | Set-Content $out
$t0 = Get-Date
for ($i = 0; $i -lt $Seconds; $i++) {
    $p = Get-Process -Id 12560 -ErrorAction SilentlyContinue
    if (-not $p) { "PROCESS_GONE" | Add-Content $out; break }
    $tail = Get-Content $log -Tail 1 -ErrorAction SilentlyContinue
    $epoch = ''; $state = ''
    if ($tail -match '^(\d+) \[INFO\] 状态变化 connection=(\w+)') { $epoch = $matches[1]; $state = $matches[2] }
    elseif ($tail -match '^(\d+) \[INFO\] (.{0,24})') { $epoch = $matches[1]; $state = 'other:' + $matches[2] }
    $n = (Get-Item $log).Length
    $el = ((Get-Date) - $t0).TotalSeconds
    "$([math]::Round($el,1)),$([math]::Round($p.PrivateMemorySize64/1MB,1)),$([math]::Round($p.WorkingSet64/1MB,1)),$([math]::Round($p.CPU,1)),$epoch,$state,$n" | Add-Content $out
    Start-Sleep -Seconds 1
}
"done"
