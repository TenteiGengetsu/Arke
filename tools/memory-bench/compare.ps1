#requires -Version 7.0
# Run against two private builds in a Windows desktop session. No settings from the installed copy.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Base,
    [Parameter(Mandatory)] [string] $Head,
    [Parameter(Mandatory)] [string] $Folder,
    [ValidateSet('Idle', 'Browse', 'AfterTools')] [string] $Scenario = 'Idle',
    [ValidateRange(5, 99)] [int] $Runs = 5,
    [ValidateRange(5, 600)] [int] $SettleSeconds = 30
)
$ErrorActionPreference = 'Stop'
if (-not $IsWindows) { throw 'This measurement needs a Windows desktop.' }
if ($Runs % 2 -eq 0) { throw 'Use an odd number of rounds.' }
$folderPath = (Get-Item -LiteralPath $Folder).FullName
if (-not [IO.Directory]::Exists($folderPath)) { throw 'Folder must be a directory.' }
$inputPaths = @{ Base = (Get-Item -LiteralPath $Base).FullName; Head = (Get-Item -LiteralPath $Head).FullName }
if ($inputPaths.Base -eq $inputPaths.Head) { throw 'Use separate baseline and candidate executables.' }
$outDir = Join-Path (Get-Location) ('memory-' + $Scenario + '-' + [guid]::NewGuid().ToString('N'))
$null = New-Item -ItemType Directory -Path $outDir
$csv = Join-Path $outDir 'samples.csv'
if (!('WindowDriver' -as [type])) { Add-Type -Path "$PSScriptRoot/WindowDriver.cs" }
if ($Scenario -eq 'AfterTools') {
    if (!('HandleCounts' -as [type])) { Add-Type -Path "$PSScriptRoot/HandleCounts.cs" }
    . "$PSScriptRoot/cycles.ps1"
    $folderPath = Join-Path $outDir 'Pair'
    New-ComparisonSample $folderPath
    Write-Host "Sample volume $([HandleCounts]::Volume($folderPath))"
}
# One private binary copy per build. Each round links to its copy next to fresh portable data.
# Windows may still hold the image after the main window process exits.
foreach ($kind in 'Base','Head') {
    Copy-Item -LiteralPath $inputPaths[$kind] -Destination (Join-Path $outDir "$kind.exe")
}
function Get-Middle([double[]] $Values) {
    $sorted = @($Values | Sort-Object)
    return $sorted[[int][math]::Floor($sorted.Count / 2)]
}
function Measure-Window([string] $Kind, [int] $Round) {
    $work = Join-Path $outDir "$Kind-$Round"
    $null = New-Item -ItemType Directory -Path (Join-Path $work 'data') -Force
    $settings = if ($Scenario -eq 'AfterTools') {
        '{"version":4,"onboarding_done":true,"shortcuts":{"go_up":["f4"],"select_all":["f7"],"workbench_plan":["f8"],"workbench_diff":["f9"],"workbench_rename":["f11"]}}'
    } else { '{}' }
    [IO.File]::WriteAllText((Join-Path $work 'data/settings.json'), $settings)
    [IO.File]::WriteAllText((Join-Path $work 'portable.txt'), 'measurement')
    $exe = Join-Path $work 'arke.exe'
    $null = New-Item -ItemType HardLink -Path $exe -Target (Join-Path $outDir "$Kind.exe")
    $info = [Diagnostics.ProcessStartInfo]::new($exe)
    $info.UseShellExecute = $false
    $info.WorkingDirectory = $work
    $info.Environment['ARKE_NO_FOLDER_HANDLER'] = '1'
    foreach ($item in @('--no-resident','--new-window',$folderPath)) { $info.ArgumentList.Add($item) }
    $process = [Diagnostics.Process]::Start($info)
    $driver = [WindowDriver]::new($process.Id)
    try {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        do {
            Start-Sleep -Milliseconds 250
            $process.Refresh()
            if ($process.HasExited -or $clock.Elapsed.TotalSeconds -gt 90) { throw "No window for $Kind" }
            # Process.MainWindowHandle can switch to an untitled 50x50 helper after Refresh.
            # Keep the same titled, process-owned window for input and all size samples.
            $windows = $driver.Windows()
        } until ($windows.Length -eq 1)
        $main = $windows[0]
        if ($Scenario -eq 'AfterTools') {
            Invoke-ToolCycles $process $driver $main $Kind $Round (Join-Path $outDir 'cycles.csv')
        }
        Start-Sleep -Seconds $SettleSeconds
        $samples = foreach ($j in 1..5) {
            $process.Refresh()
            if ($process.HasExited -or !$driver.Owns($main)) { throw 'Window closed during measurement.' }
            [pscustomobject]@{
                Kind=$Kind; Round=$Round; Scenario=$Scenario; Sample=$j
                PrivateBytes=$process.PrivateMemorySize64; WorkingSet=$process.WorkingSet64
                PeakWorkingSet=$process.PeakWorkingSet64; Handles=$process.HandleCount
                Windows=$driver.Windows().Length; Dpi=[WindowDriver]::GetDpiForWindow($main)
                Width=$driver.Client($main).Right; Height=$driver.Client($main).Bottom
            }
            Start-Sleep -Milliseconds 500
        }
        Write-Host "$Kind round $Round private=$(Get-Middle $samples.PrivateBytes) workingSet=$(Get-Middle $samples.WorkingSet)"
        Write-Host "$Kind round $Round settled handles=$(Get-Middle $samples.Handles)"
        if ($Scenario -eq 'AfterTools') {
            Write-Host "$Kind round $Round settled objects $([HandleCounts]::Snapshot($process))"
        }
        $samples | Export-Csv -LiteralPath $csv -Append
        [pscustomobject]@{
            Kind=$Kind; Round=$Round
            PrivateBytes=Get-Middle $samples.PrivateBytes
            WorkingSet=Get-Middle $samples.WorkingSet
        }
    } finally {
        if (-not $process.HasExited) {
            foreach ($h in $driver.Windows()) {
                if ($driver.Owns($h)) { $driver.Close($h) }
            }
            if (-not $process.WaitForExit(10000)) { throw "Close only this test window manually. PID $($process.Id)" }
        }
        $process.Dispose()
    }
}
Write-Host "Samples: $csv"
Write-Host "Explorer shell present: $([WindowDriver]::GetShellWindow() -ne [IntPtr]::Zero)"
$all = foreach ($round in 1..$Runs) {
    $order = if ($round % 2) { 'Base','Head' } else { 'Head','Base' }
    foreach ($kind in $order) { Measure-Window $kind $round }
}
$allowed = if ($Scenario -eq 'Idle') { 3 } else { 5 }
$failed = $false
foreach ($field in 'PrivateBytes','WorkingSet') {
    $a = Get-Middle ($all.Where({$_.Kind -eq 'Base'}).$field)
    $b = Get-Middle ($all.Where({$_.Kind -eq 'Head'}).$field)
    $delta = 100 * ($b - $a) / $a
    Write-Host "$Scenario $field base=$a head=$b change=$([math]::Round($delta,2))% allowed=$allowed%"
    [pscustomobject]@{ Metric=$field; BaseBytes=$a; HeadBytes=$b; ChangePercent=[math]::Round($delta,2); LimitPercent=$allowed }
    if ($delta -gt $allowed) { $failed = $true }
}
if ($failed) { throw "Memory budget exceeded for $Scenario." }
