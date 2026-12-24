#Requires -Version 7.0
<#
.SYNOPSIS
Compare LockMe and lockme-host from local CSV journals. Only aggregates leave the script.
.EXAMPLE
./tools/Compare.ps1 -Seconds 90
.EXAMPLE
./tools/Compare.ps1 -Seconds 90 -IncludePanel
.EXAMPLE
./tools/Compare.ps1 -SinceMs 1700000000000 -Seconds 120 -WpfLogDir ./old -RustLogDir ./new
.NOTES
Historical mode never queries processes or waits. Windows must have both journals enabled.
CPU is normalized by logical processor count. Working set includes shared resident pages.
Private bytes measure private committed memory, not private working set. Positive clock
offsets mean Rust received the sample later. Empty sets have null rates and differences.
Use -IncludePanel to sample lockme-panel alongside the host or -PanelPid to select
a specific panel. Keep both processes open throughout. Combined working sets may
count shared pages twice. Combined metrics sum unrounded process measurements.
#>
[CmdletBinding()]
param(
    [ValidateRange(2,86400)][int]$Seconds = 60,
    [long]$SinceMs,
    [long]$UntilMs,
    [int]$WpfPid,
    [int]$RustPid,
    [switch]$IncludePanel,
    [ValidateRange(1,2147483647)][int]$PanelPid,
    [string]$WpfLogDir = "$env:LOCALAPPDATA\LockMe\logs",
    [string]$RustLogDir = "$env:LOCALAPPDATA\LockMe\RustPreview\logs"
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest
$invariant = [Globalization.CultureInfo]::InvariantCulture

function Get-LockMeProcess([string]$Name, [int]$Id) {
    $items = @([Diagnostics.Process]::GetProcessesByName($Name) | Where-Object { !$Id -or $_.Id -eq $Id })
    if ($items.Count -ne 1) { throw 'process-selection' }
    return $items[0]
}

function Get-LockMeSample([Diagnostics.Process]$Process) {
    $Process.Refresh()
    if ($Process.HasExited) { throw 'process-exited' }
    [pscustomobject]@{
        cpu = $Process.TotalProcessorTime.TotalSeconds
        workingSet = $Process.WorkingSet64
        privateBytes = $Process.PrivateMemorySize64
        threads = $Process.Threads.Count
    }
}

function Get-LockMeUsage($Rows, [double]$Duration, $Additional = $null) {
    $used = $working = $privateBytes = $threads = 0.0
    foreach ($series in ($Rows, $Additional)) {
        if ($null -eq $series) { continue }
        $used += $series[-1].cpu - $series[0].cpu
        $working += ($series | Measure-Object workingSet -Average).Average
        $privateBytes += ($series | Measure-Object privateBytes -Average).Average
        $threads += ($series | Measure-Object threads -Average).Average
    }
    [ordered]@{
        cpuPct = [math]::Round(100 * $used / $Duration / [Environment]::ProcessorCount, 3)
        avgWorkingSetMiB = [math]::Round($working / 1MB, 2)
        avgPrivateMiB = [math]::Round($privateBytes / 1MB, 2)
        avgThreads = [math]::Round($threads, 1)
    }
}

function Read-LockMeJournal([string]$Dir, [bool]$Rust, [long]$From, [long]$To) {
    $first = [DateTimeOffset]::FromUnixTimeMilliseconds($From).LocalDateTime.ToString('yyyyMMdd', $invariant)
    $last = [DateTimeOffset]::FromUnixTimeMilliseconds($To).LocalDateTime.ToString('yyyyMMdd', $invariant)
    $pattern = if ($Rust) { 'run-*.csv' } else { 'LockMe-log-*.csv' }
    $result = @{
        points = [Collections.Generic.List[object]]::new()
        departures = [Collections.Generic.List[object]]::new()
        returns = [Collections.Generic.List[object]]::new()
        malformed = 0
    }
    # The Rust journal rotates at UTC midnight, the desktop at local midnight.
    $rustDayStart = $From - ($From % 86400000L)
    $files = Get-ChildItem -LiteralPath $Dir -File -Filter $pattern -Attributes !ReparsePoint | Sort-Object Name
    foreach ($file in $files) {
        # File timestamps and directory-entry lengths can be stale on an active journal.
        if ($Rust) {
            if ($file.Name -notmatch '^run-(\d{1,15})\.csv$' -or
                [long]$Matches[1] -lt $rustDayStart -or [long]$Matches[1] -ge $To) { continue }
        } else {
            if ($file.Name -notmatch '^LockMe-log-(\d{8})-' -or $Matches[1] -lt $first -or $Matches[1] -gt $last) { continue }
        }
        # A fresh file may be another run or device. Never infer a transition between files.
        $locked = $null
        $csv = $null
        $stream = [IO.File]::Open($file.FullName, 'Open', 'Read', 'ReadWrite, Delete')
        try {
            $csv = [Microsoft.VisualBasic.FileIO.TextFieldParser]::new($stream, [Text.Encoding]::UTF8, $true)
            $csv.SetDelimiters(',')
            $header = $csv.ReadLine()
            if (!$header) { continue }
            if ($Rust -and $header -ne 'unix_ms,source_ms,event,dbm,filtered,phase,near,weak') { throw 'unexpected-format' }
            if (!$Rust -and !$header.StartsWith('本地时间,事件,')) { throw 'unexpected-format' }
            while (!$csv.EndOfData) {
                try { $fields = $csv.ReadFields() }
                catch [Microsoft.VisualBasic.FileIO.MalformedLineException] { $result.malformed++; continue }
                if (!$fields) { continue }
                if ($Rust) {
                    $time = 0L
                    if ($fields.Count -lt 8 -or ![long]::TryParse($fields[0], [ref]$time)) {
                        $result.malformed++; continue
                    }
                    if ($time -ge $To) { continue }
                    $phase = $fields[5]
                    # A pause can still carry the previous snapshot. Re-baseline after
                    # changing device, editing rules, or losing the radio/session.
                    if ($phase -eq 'Waiting' -or $fields[2] -in 'start','edit','lost','suspend','pause','resume','stop','select','reset') {
                        $locked = $null
                        continue
                    }
                    if ($phase -in 'Present','Leaving','Away','Returning') {
                        $away = $phase -in 'Away','Returning'
                        if ($time -ge $From -and $null -ne $locked -and $away -ne $locked) {
                            $entry = [pscustomobject]@{ms=$time}
                            if ($away) { $result.departures.Add($entry) } else { $result.returns.Add($entry) }
                        }
                        $locked = $away
                    }
                    if ($time -lt $From -or $fields[2] -ne 'sample') { continue }
                    $a = $fields[3]; $b = $fields[4]
                } else {
                    $stamp = [DateTimeOffset]::MinValue
                    if ($fields.Count -lt 11 -or ![DateTimeOffset]::TryParse($fields[0], $invariant, 'None', [ref]$stamp)) {
                        $result.malformed++; continue
                    }
                    $time = $stamp.ToUnixTimeMilliseconds()
                    if ($time -lt $From -or $time -ge $To) { continue }
                    # Only primary transitions count. Ignore initial presence, BLE replays and system actions.
                    if ($fields[1] -in '判定离开','模拟锁屏') { $result.departures.Add([pscustomobject]@{ms=$time}); continue }
                    if ($fields[1] -in '判定返回','模拟解锁') { $result.returns.Add([pscustomobject]@{ms=$time}); continue }
                    if ($fields[1] -ne 'BLE 广播') { continue }
                    $a = $fields[4]; $b = $fields[10]
                }
                $raw = $filtered = 0
                if (![int]::TryParse($a, [ref]$raw) -or ![int]::TryParse($b, [ref]$filtered) -or
                    $raw -lt -126 -or $raw -gt 20 -or $filtered -lt -126 -or $filtered -gt 20) {
                    $result.malformed++; continue
                }
                $result.points.Add([pscustomobject]@{ms=$time;raw=$raw;filtered=$filtered})
            }
        } finally {
            if ($null -ne $csv) { $csv.Dispose() }
            $stream.Dispose()
        }
    }
    $result.points = @($result.points | Sort-Object -Property ms)
    $result.departures = @($result.departures | Sort-Object -Property ms)
    $result.returns = @($result.returns | Sort-Object -Property ms)
    return $result
}

function Get-LockMeMedian($Values) {
    if (!$Values.Count) { return $null }
    $sorted = @($Values | Sort-Object)
    $i = $sorted.Count -shr 1
    if ($sorted.Count % 2) { return $sorted[$i] }
    return ($sorted[$i-1] + $sorted[$i]) / 2
}

function Compare-LockMeSamples($Wpf, $Rust, [switch]$Transitions) {
    $tolerance = if ($Transitions) { 10000 } else { 500 }
    $edges = [Collections.Generic.List[object]]::new()
    $low = 0
    for ($i=0; $i -lt $Wpf.Count; $i++) {
        while ($low -lt $Rust.Count -and $Rust[$low].ms -lt $Wpf[$i].ms - $tolerance) { $low++ }
        for ($j=$low; $j -lt $Rust.Count -and $Rust[$j].ms -le $Wpf[$i].ms + $tolerance; $j++) {
            $delta = $Rust[$j].ms - $Wpf[$i].ms
            $edges.Add([pscustomobject]@{left=$i; right=$j; distance=[math]::Abs($delta); offset=$delta})
        }
    }
    # Shortest distance first, then deterministic tie breaks. Never reuse a sample.
    $left = [bool[]]::new($Wpf.Count)
    $right = [bool[]]::new($Rust.Count)
    $offsets = [Collections.Generic.List[long]]::new()
    $rawSum = $filterSum = $rawDifferent = $filterDifferent = 0
    foreach ($edge in ($edges | Sort-Object -Property distance,left,right)) {
        if ($left[$edge.left] -or $right[$edge.right]) { continue }
        $left[$edge.left] = $right[$edge.right] = $true
        $offsets.Add($edge.offset)
        if ($Transitions) { continue }
        $a = $Wpf[$edge.left]; $b = $Rust[$edge.right]
        if ($a.raw -ne $b.raw) { $rawDifferent++ }
        if ($a.filtered -ne $b.filtered) { $filterDifferent++ }
        $rawSum += [math]::Abs($a.raw - $b.raw)
        $filterSum += [math]::Abs($a.filtered - $b.filtered)
    }
    $count = $offsets.Count
    if ($Transitions) {
        return [ordered]@{
            toleranceMs = $tolerance
            matched = $count
            unmatchedWpf = $Wpf.Count - $count
            unmatchedRust = $Rust.Count - $count
            medianRustMinusWpfMs = Get-LockMeMedian $offsets
            maxAbsDeltaMs = if ($count) { ($offsets | ForEach-Object { [math]::Abs($_) } | Measure-Object -Maximum).Maximum }
        }
    }
    $total = [math]::Max($Wpf.Count, $Rust.Count)
    [ordered]@{
        matched = $count
        matchPctOfLarger = if ($total) { [math]::Round($count * 100 / $total, 2) }
        rawDifferent = $rawDifferent
        filteredDifferent = $filterDifferent
        meanAbsRawDb = if ($count) { [math]::Round($rawSum / $count, 2) }
        meanAbsFilteredDb = if ($count) { [math]::Round($filterSum / $count, 2) }
        medianRustMinusWpfMs = Get-LockMeMedian $offsets
    }
}

function Get-LockMeSummary($Journal) {
    [ordered]@{
        samples = $Journal.points.Count
        departures = $Journal.departures.Count
        returns = $Journal.returns.Count
        malformed = $Journal.malformed
    }
}

$stage = 'parameters'
try {
    $measurement = $null
    if (!$PSBoundParameters.ContainsKey('SinceMs')) {
        if ($PSBoundParameters.ContainsKey('UntilMs')) { throw 'expected-start' }
        $wpf = $rust = $panel = $null
        $old = [Collections.Generic.List[object]]::new()
        $new = [Collections.Generic.List[object]]::new()
        $ui = [Collections.Generic.List[object]]::new()
        try {
            $stage = 'select-wpf-process'
            $wpf = Get-LockMeProcess 'LockMe' $WpfPid
            $stage = 'select-rust-process'
            $rust = Get-LockMeProcess 'lockme-host' $RustPid
            if ($IncludePanel -or $PanelPid) {
                $stage = 'select-panel-process'
                $panel = Get-LockMeProcess 'lockme-panel' $PanelPid
            }
            $stage = 'measure-processes'
            $SinceMs = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
            $clock = [Diagnostics.Stopwatch]::StartNew()
            while ($true) {
                $old.Add((Get-LockMeSample $wpf))
                $new.Add((Get-LockMeSample $rust))
                if ($panel) { $ui.Add((Get-LockMeSample $panel)) }
                $remaining = 1000L * $Seconds - $clock.ElapsedMilliseconds
                if ($remaining -le 0) { break }
                [Threading.Thread]::Sleep([int][math]::Min(1000L, $remaining))
            }
            $clock.Stop()
            $UntilMs = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
        } finally {
            foreach ($process in ($wpf, $rust, $panel)) {
                if ($null -ne $process) { $process.Dispose() }
            }
        }
        $elapsed = $clock.Elapsed.TotalSeconds
        if ([math]::Abs(($UntilMs - $SinceMs) - 1000 * $elapsed) -gt 500) { throw 'clock-changed' }
        $measurement = [ordered]@{
            seconds = [math]::Round($elapsed, 2)
            logicalProcessors = [Environment]::ProcessorCount
            wpf = Get-LockMeUsage $old $elapsed
            rust = Get-LockMeUsage $new $elapsed
        }
        if ($ui.Count) {
            $measurement.panel = Get-LockMeUsage $ui $elapsed
            $measurement.rustCombined = Get-LockMeUsage $new $elapsed $ui
        }
    } elseif (!$PSBoundParameters.ContainsKey('UntilMs')) {
        $UntilMs = $SinceMs + 1000L * $Seconds
    }
    $duration = $UntilMs - $SinceMs
    if ($duration -le 1000 -or $duration -gt 86405000) { throw 'invalid-period' }
    $from = $SinceMs + 500
    $to = $UntilMs - 500
    $stage = 'read-wpf-journal'
    $legacy = Read-LockMeJournal $WpfLogDir $false $from $to
    $stage = 'read-rust-journal'
    $preview = Read-LockMeJournal $RustLogDir $true $from $to
    $stage = 'compare-samples'
    [ordered]@{
        measurement = $measurement
        comparedSeconds = ($to - $from) / 1000
        edgeTrimMs = 500
        toleranceMs = 500
        wpf = Get-LockMeSummary $legacy
        rust = Get-LockMeSummary $preview
        pairing = Compare-LockMeSamples $legacy.points $preview.points
        departures = Compare-LockMeSamples $legacy.departures $preview.departures -Transitions
        returns = Compare-LockMeSamples $legacy.returns $preview.returns -Transitions
    } | ConvertTo-Json -Depth 5
} catch {
    # Do not expose exception messages. They can contain paths and CSV data.
    [ordered]@{ error = $stage; line = $_.InvocationInfo.ScriptLineNumber } | ConvertTo-Json -Compress
    exit 1
}
