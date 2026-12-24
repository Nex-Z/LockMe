#Requires -Version 7.0
# Synthetic regression test. No access to installed LockMe processes or journals.
$ErrorActionPreference = 'Stop'
$dir = Join-Path ([IO.Path]::GetTempPath()) ("LockMe-compare-" + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $dir
$start = [DateTimeOffset]::Now.Date.AddHours(12)
$epoch = ([DateTimeOffset]$start).ToUnixTimeMilliseconds()
$day = $start.ToString('yyyyMMdd')
$legacy = Join-Path $dir "LockMe-log-$day-test.csv"
$rust = Join-Path $dir "run-$epoch.csv"
$second = Join-Path $dir "run-$($epoch+45000).csv"
function New-LegacyRow([int]$Ms, [string]$Name, [string]$Dbm = '') {
    $time = ([DateTimeOffset]$start.AddMilliseconds($Ms)).ToString('o')
    "$time,$Name,,,$Dbm,,,1,,,$Dbm"
}
try {
    @(
        '本地时间,事件,详情,查询耗时_ms,BLE信号_dBm,查询成功,系统错误码,检测轮次,模式,判定,平滑信号_dBm'
        New-LegacyRow 300 'BLE 广播' '-40' # inside the edge trim
        New-LegacyRow 2000 'BLE 广播' '-63'
        New-LegacyRow 8000 'BLE 广播' '-60'
        New-LegacyRow 11000 '判定离开'
        New-LegacyRow 11200 '系统锁屏'
        New-LegacyRow 21100 '判定返回'
        New-LegacyRow 21500 '回放返回'
        New-LegacyRow 31000 '判定离开'
        New-LegacyRow 56000 '判定返回'
    ) | Set-Content -LiteralPath $legacy -Encoding utf8
    $header = 'unix_ms,source_ms,event,dbm,filtered,phase,near,weak'
    @(
        $header
        "$($epoch+2001),,sample,-63,-63,Present,-65,-80"
        "$($epoch+8500),,sample,-62,-61,Present,-65,-80"
        "$($epoch+11500),,phase,,,Away,-65,-80"
        "$($epoch+12000),,phase,,,Returning,-65,-80"
        "$($epoch+21000),,phase,,,Present,-65,-80"
        "$($epoch+31000),,phase,,,Away,-65,-80"
        "$($epoch+31001),,edit,,,Waiting,-65,-80"
        "$($epoch+32000),,phase,,,Present,-65,-80"
    ) | Set-Content -LiteralPath $rust -Encoding utf8
    @(
        $header
        "$($epoch+45000),,start,,,Away,-65,-80"
        "$($epoch+45001),,resume_away,,,Away,-65,-80"
    ) | Set-Content -LiteralPath $second -Encoding utf8
    $result = & "$PSScriptRoot\Compare.ps1" -SinceMs $epoch -Seconds 60 -WpfLogDir $dir -RustLogDir $dir | ConvertFrom-Json
    if ($result.measurement -or $result.wpf.samples -ne 2 -or $result.pairing.matched -ne 2 -or
        $result.pairing.meanAbsRawDb -ne 1 -or $result.pairing.meanAbsFilteredDb -ne 0.5 -or
        $result.departures.matched -ne 2 -or $result.departures.maxAbsDeltaMs -ne 500 -or
        $result.departures.medianRustMinusWpfMs -ne 250 -or $result.returns.medianRustMinusWpfMs -ne -100 -or
        $result.returns.unmatchedWpf -ne 1 -or $result.returns.unmatchedRust -ne 0 -or
        $result.departures.unmatchedRust -ne 0) { throw 'Synthetic journal comparison failed' }
    'Synthetic sample and transition comparison passed.'
} finally {
    foreach ($file in @($legacy, $rust, $second)) {
        if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file }
    }
    [IO.Directory]::Delete($dir, $false)
}
