# Real filesystem reads, in disposable directories. No arbitrary folder is renamed or modified.
function New-ComparisonSample([string] $Root) {
    foreach ($side in 'A','B') {
        $dir = New-Item -ItemType Directory -Path (Join-Path $Root $side)
        [IO.File]::WriteAllText((Join-Path $dir 'first.txt'), "First file $side")
        [IO.File]::WriteAllText((Join-Path $dir 'second.txt'), "Second file $side")
    }
}
function Wait-Title([WindowDriver]$Driver, [IntPtr]$Handle, [string]$Pattern) {
    $watch = [Diagnostics.Stopwatch]::StartNew()
    do {
        $title = $Driver.Title($Handle)
        if ($title -match $Pattern) { return $title }
        Start-Sleep -Milliseconds 25
    } while ($watch.Elapsed.TotalSeconds -lt 12 -and $Driver.Owns($Handle))
    throw "Expected '$Pattern', saw '$title'."
}
function Invoke-Result([WindowDriver]$Driver, [IntPtr]$Main, [int]$Key, [string]$Expected) {
    $Driver.Key($Main, $Key)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 25
        $tool = $Driver.Windows().Where({ $_ -ne $Main }, 'First')
        if ($timer.Elapsed.TotalSeconds -gt 12) { throw "Window for $Expected did not open." }
    } until ($tool.Count)
    $h = $tool[0]
    if ($Key -ne 120) {
        # Only the initial Compare/Preview button, once. Never click a subsequent Apply action.
        $title = $Driver.Title($h)
        if ($title -notin '目录比较 · 同步预览','高级改名') { throw "Unexpected tool '$title'." }
        Start-Sleep -Milliseconds 200
        $client = $Driver.Client($h)
        $scale = [WindowDriver]::GetDpiForWindow($h) / 96.0
        $Driver.Click($h, ($client.Right - 46 * $scale), ($client.Bottom - 26 * $scale))
    }
    $actual = Wait-Title $Driver $h $Expected
    $Driver.Close($h)
    while ($Driver.Owns($h)) {
        if ($timer.Elapsed.TotalSeconds -gt 20) { throw "Window did not close: $actual" }
        Start-Sleep -Milliseconds 15
    }
    # The OS may have hidden the tool before its owner has processed activation.
    Start-Sleep -Milliseconds 100
    return $actual
}
function Invoke-ToolCycles($Process, [WindowDriver]$Driver, [IntPtr]$Main, [string]$Kind, [int]$Round, [string]$Csv) {
    $null = Wait-Title $Driver $main '^Pair - '
    Start-Sleep -Milliseconds 800
    for ($i = 0; $i -le 50; $i++) {
        $plan = $diff = $rename = ''
        if ($i) {
            $Driver.Key($main,118) # Select all, mapped to F7 in the private test profile.
            Start-Sleep -Milliseconds 45
            if ($Kind -eq 'Head') {
                $plan = Invoke-Result $Driver $main 119 '^目录比较 · 同步预览 · 2 项结果$'
            }
            $Driver.Key($main,36) # Home, Enter: enter A
            Start-Sleep -Milliseconds 40
            $Driver.Key($main,13)
            $null = Wait-Title $Driver $main '^A - '
            Start-Sleep -Milliseconds 120
            $Driver.Key($main,118)
            Start-Sleep -Milliseconds 45
            if ($Kind -eq 'Head') {
                $diff = Invoke-Result $Driver $main 120 '^文本差异 · 1 处差异$'
                $rename = Invoke-Result $Driver $main 122 '^高级改名 · 2 项预览$'
            }
            # Backspace is limited to FileList. Use the same GoUp action in the wider
            # Explorer context, even if the pane is still restoring the list's focus.
            $Driver.Key($main,115) # F4, private test profile only
            $null = Wait-Title $Driver $main '^Pair - '
            Start-Sleep -Milliseconds 120
        }
        $Process.Refresh()
        $count = $Driver.Windows().Length
        if ($count -ne 1) { throw "Extra windows after cycle $i" }
        if ($i -in 0, 50) { Write-Host "$Kind round $Round cycle $i handles=$($Process.HandleCount)" }
        if ($i -in 0, 1, 10, 25, 50) {
            Write-Host "$Kind round $Round cycle $i objects $([HandleCounts]::Snapshot($Process))"
        }
        [pscustomobject]@{
            Kind=$Kind; Round=$Round; Cycle=$i; Scan=$plan; Diff=$diff; Preview=$rename
            PrivateBytes=$Process.PrivateMemorySize64; WorkingSet=$Process.WorkingSet64
            PeakWorkingSet=$Process.PeakWorkingSet64; Handles=$Process.HandleCount; Windows=$count
        } | Export-Csv -LiteralPath $Csv -Append
    }
}
