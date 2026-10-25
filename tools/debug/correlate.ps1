$log = "$env:APPDATA\com.remoteenv.collector\logs\collector.log"
$out = 'D:\Files\Develop\Cross-Platform\RemoteEnvCollector\tools\debug\correlate.csv'
"t,priv_mb,ws_mb,cpu_s,authenticating_cum,ready_cum,reconnecting_cum,loglines" | Set-Content $out
$auth = 0; $ready = 0; $reconn = 0; $nlines = 0
$t0 = Get-Date
for ($i = 0; $i -lt 180; $i++) {
    $p = Get-Process -Id 12560 -ErrorAction SilentlyContinue
    if (-not $p) { "PROCESS_GONE" | Add-Content $out; break }
    $new = Get-Content $log -Tail 200 -ErrorAction SilentlyContinue
    if ($new) {
        $nlines = (Get-Content $log | Measure-Object -Line).Lines
        $auth = ([regex]::Matches((Get-Content $log -Raw), 'connection=Authenticating')).Count
        $ready = ([regex]::Matches((Get-Content $log -Raw), 'connection=Ready')).Count
        $reconn = ([regex]::Matches((Get-Content $log -Raw), 'connection=Reconnecting')).Count
    }
    $el = ((Get-Date) - $t0).TotalSeconds
    "$([math]::Round($el,1)),$([math]::Round($p.PrivateMemorySize64/1MB,1)),$([math]::Round($p.WorkingSet64/1MB,1)),$([math]::Round($p.CPU,1)),$auth,$ready,$reconn,$nlines" | Add-Content $out
    Start-Sleep -Seconds 1
}
"done"
