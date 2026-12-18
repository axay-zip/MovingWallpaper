<#
.SYNOPSIS
  Samples the resource use of one or more process trees and of the desktop
  compositor (dwm), then prints a summary and appends it to results.csv.
.EXAMPLE
  .\measure.ps1 -Label "prototype playing" -RootId 1234 -Seconds 600
#>
param(
    [Parameter(Mandatory)][string]$Label,
    [int[]]$RootId = @(),
    [Parameter(Mandatory)][int]$Seconds,
    [int]$Interval = 2
)
$ErrorActionPreference = 'Stop'
$cores = [Environment]::ProcessorCount

# The given processes and everything they started.
function Get-Tree([int[]]$roots) {
    $all = Get-CimInstance Win32_Process -Property ProcessId, ParentProcessId, Name, KernelModeTime, UserModeTime
    $ids = [System.Collections.Generic.HashSet[int]]::new()
    foreach ($r in $roots) { [void]$ids.Add($r) }
    do {
        $before = $ids.Count
        foreach ($p in $all) {
            if ($ids.Contains([int]$p.ParentProcessId)) { [void]$ids.Add([int]$p.ProcessId) }
        }
    } while ($ids.Count -gt $before)
    $all | Where-Object { $ids.Contains([int]$_.ProcessId) }
}

# One sample for a set of processes. Memory is in MB, GPU in percent.
function Get-Sample($processes, $ram, $gpuMemory, $gpuEngine) {
    $ids = @($processes | ForEach-Object { [int]$_.ProcessId })
    $own = { if ($_.Name -match '^pid_(\d+)_') { $ids -contains [int]$Matches[1] } }
    $memory = @($gpuMemory | Where-Object $own)
    $engines = @($gpuEngine | Where-Object $own)
    $sum = { param($items, $name) [double]($items | Measure-Object $name -Sum).Sum }
    $cpu = @{}
    foreach ($p in $processes) { $cpu[[int]$p.ProcessId] = $p.KernelModeTime + $p.UserModeTime }
    [pscustomobject]@{
        Ram       = (& $sum @($ram | Where-Object { $ids -contains [int]$_.IDProcess }) 'WorkingSetPrivate') / 1MB
        Dedicated = (& $sum $memory 'DedicatedUsage') / 1MB
        Shared    = (& $sum $memory 'SharedUsage') / 1MB
        Gpu3D     = & $sum @($engines | Where-Object { $_.Name -match 'engtype_3D' }) 'UtilizationPercentage'
        Decode    = & $sum @($engines | Where-Object { $_.Name -match 'engtype_Video' }) 'UtilizationPercentage'
        Cpu       = $cpu
    }
}

# CPU percent of the whole computer between two samples.
function Get-Cpu($old, $new, [double]$seconds) {
    $ticks = 0
    foreach ($id in $new.Keys) { if ($old.ContainsKey($id)) { $ticks += $new[$id] - $old[$id] } }
    100 * $ticks / 1e7 / $seconds / $cores
}

$dwmId = @((Get-Process dwm).Id)
$targets = @{ dwm = $dwmId }
if ($RootId) { $targets.app = $RootId }
$samples = @{ app = @(); dwm = @() }
$last = @{}
$names = @()
$clock = [Diagnostics.Stopwatch]::StartNew()

while ($clock.Elapsed.TotalSeconds -lt $Seconds) {
    $ram = Get-CimInstance Win32_PerfFormattedData_PerfProc_Process -Property IDProcess, WorkingSetPrivate
    $gpuMemory = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUProcessMemory
    $gpuEngine = Get-CimInstance Win32_PerfFormattedData_GPUPerformanceCounters_GPUEngine
    foreach ($key in $targets.Keys) {
        $tree = @(Get-Tree $targets[$key])
        $at = $clock.Elapsed.TotalSeconds
        foreach ($id in $targets[$key]) {
            if (-not ($tree | Where-Object { $_.ProcessId -eq $id })) { throw 'Process ended during measurement' }
        }
        if ($key -eq 'app') { $names = @($names + $tree.Name | Sort-Object -Unique) }
        $sample = Get-Sample $tree $ram $gpuMemory $gpuEngine
        if ($last[$key]) {
            $cpu = Get-Cpu $last[$key].Cpu $sample.Cpu ($at - $last[$key].At)
            $samples[$key] += $sample | Select-Object Ram, Dedicated, Shared, Gpu3D, Decode, @{ n = 'CpuPercent'; e = { $cpu } }
        }
        $last[$key] = @{ Cpu = $sample.Cpu; At = $at }
    }
    Start-Sleep -Seconds $Interval
}

$row = [ordered]@{ Time = (Get-Date -Format s); Label = $Label; Samples = $samples.dwm.Count; Processes = $names -join ' ' }
foreach ($key in 'app', 'dwm') {
    foreach ($metric in 'Ram', 'Dedicated', 'Shared', 'Gpu3D', 'Decode', 'CpuPercent') {
        $m = $samples[$key] | Measure-Object $metric -Average -Maximum
        $row["$key$($metric)Avg"] = if ($m.Count) { [math]::Round($m.Average, 2) } else { '' }
        $row["$key$($metric)Max"] = if ($m.Count) { [math]::Round($m.Maximum, 2) } else { '' }
    }
}
$result = [pscustomobject]$row
$result | Export-Csv (Join-Path $PSScriptRoot 'results.csv') -Append -NoTypeInformation -Encoding utf8
$result
