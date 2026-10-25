param([int]$Seconds = 150)
$out = 'D:\Files\Develop\Cross-Platform\RemoteEnvCollector\tools\debug\io_sample.csv'
"t,priv_mb,io_read_mb_s,io_write_mb_s,io_other_mb_s,cpu_s" | Set-Content $out
$prevRead = $null; $prevWrite = $null; $prevOther = $null; $prevCpu = $null
$t0 = Get-Date
for ($i = 0; $i -lt $Seconds; $i++) {
    $p = Get-Process -Id 12560 -ErrorAction SilentlyContinue
    if (-not $p) { 'PROCESS_GONE' | Add-Content $out; break }
    $read = $p.ReadTransferCount; $write = $p.WriteTransferCount; $other = $p.OtherTransferCount
    if ($null -ne $prevRead) {
        $r = ($read - $prevRead) / 1MB; $w = ($write - $prevWrite) / 1MB; $o = ($other - $prevOther) / 1MB
    } else { $r = 0; $w = 0; $o = 0 }
    $prevRead = $read; $prevWrite = $write; $prevOther = $other
    $el = ((Get-Date) - $t0).TotalSeconds
    "$([math]::Round($el,1)),$([math]::Round($p.PrivateMemorySize64/1MB,1)),$([math]::Round($r,1)),$([math]::Round($w,1)),$([math]::Round($o,1)),$([math]::Round($p.CPU,1))" | Add-Content $out
    Start-Sleep -Seconds 1
}
'done'
