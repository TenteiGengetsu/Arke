#requires -Version 7.0
# Run in the repository root on an isolated Windows builder with a freshly built release binary.
[CmdletBinding()]
param([string] $LocalOutput, [string] $Executable = 'target/release/arke.exe')
$ErrorActionPreference = 'Stop'
if ($LocalOutput -and $env:GITHUB_ACTIONS) { throw 'Local packages cannot be requested on Actions' }
if (!$LocalOutput -and $env:GITHUB_ACTIONS -ne 'true') { throw 'Install tests require an isolated runner. Use -LocalOutput for local packaging.' }
$commit = if ($LocalOutput) { git rev-parse HEAD } else { $env:GITHUB_SHA }
$version = (Get-Content Cargo.toml -Raw | Select-String '(?m)^version = "(\d+\.\d+\.\d+)[^"]*"').Matches[0].Groups[1].Value
$short = $commit.Substring(0, 8)
$name = "GengetsuFiles-$version-$short-win-x64"
$stage = if ($LocalOutput) { (Resolve-Path $LocalOutput).Path } else { $env:RUNNER_TEMP }
$root = Join-Path $stage "package-$short"
$payload = Join-Path $root 'GengetsuFiles'
$install = Join-Path $root 'install-test'
$source = Resolve-Path $Executable
$expected = (Get-FileHash -LiteralPath $source).Hash
$null = New-Item -ItemType Directory -Path $root,$payload
$null = New-Item -ItemType Directory -Path (Join-Path $payload "data")
Copy-Item -LiteralPath $source,'LICENSE','NOTICE','THIRD_PARTY_LICENSES.md','THIRD_PARTY_NOTICES.md','crates/core/src/workbench/LICENSE-MIT','docs/workbench.zh-CN.md' -Destination $payload
Set-Content -LiteralPath (Join-Path $payload 'portable.txt') -Encoding utf8 -Value "Gengetsu Files | modified Arke | $version | $commit"
@"
# Gengetsu Files 个人版

基于 Arke $version，个人修改版，源码提交 https://github.com/TenteiGengetsu/Arke/commit/$commit

压缩包需完整解压到可写文件夹，保留 portable.txt。双击 arke.exe 启动。安装版从开始菜单启动。
配置保存在当前副本旁边的 data 文件夹。更新前先退出本版并备份 data，安装版直接运行新安装程序，
便携版解压到新目录后复制自己的 data。卸载保留个人数据。两个版本请分别使用各自的目录。
如与官方版同时使用，请勿开启文件夹接管、系统集成或常驻启动。此构建未签名，不含官方在线更新。
操作说明见 workbench.zh-CN.md。Copyright (C) 2026 Koimsurai，其他许可及署名见随附文件。
"@ | Set-Content -LiteralPath (Join-Path $payload 'README.zh-CN.md') -Encoding utf8

Add-Type -Path "$PSScriptRoot/../memory-bench/WindowDriver.cs"
function Test-App([string]$Folder, [string]$Hash = $expected) {
    $exe = Join-Path $Folder 'arke.exe'
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $Hash) { throw 'Executable mismatch' }
    if (!(Test-Path -LiteralPath (Join-Path $Folder 'portable.txt'))) { throw 'Missing profile marker' }
    $p = Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Version check failed: $($p.ExitCode)" }
    $p = Start-Process -FilePath $exe -ArgumentList '--no-resident','--new-window',('"{0}"' -f $Folder) -WorkingDirectory $Folder -PassThru
    # MainWindowHandle can point at an untitled helper after Refresh.
    $driver = [WindowDriver]::new($p.Id)
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 250
        $p.Refresh()
        if ($p.HasExited -or $timer.Elapsed.TotalSeconds -gt 90) { throw 'Application did not open a window' }
        $windows = $driver.Windows()
    } until ($windows.Length -eq 1)
    Start-Sleep -Seconds 3
    $driver.Close($windows[0])
    if (!$p.WaitForExit(30000)) { throw 'Application did not close' }
    if (!(Test-Path -LiteralPath (Join-Path $Folder 'data'))) { throw 'Profile directory missing' }
    Write-Host "Window smoke passed: $Folder"
}

$portable = Join-Path $root "$name-portable.zip"
[IO.Compression.ZipFile]::CreateFromDirectory($payload, $portable, [IO.Compression.CompressionLevel]::Optimal, $true)
$extracted = Join-Path $root 'unpacked'
[IO.Compression.ZipFile]::ExtractToDirectory($portable,$extracted)
Test-App (Join-Path $extracted 'GengetsuFiles')

$installer = Join-Path $root "$name-setup.exe"
& $env:ISCC "/DAppVersion=$version" "/DBuildId=$short" "/DSourceDirPath=$payload" "/DOutputName=$name-setup" "/O$root" "$PSScriptRoot\personal.iss"
if ($LASTEXITCODE) { throw "Installer compilation failed: $LASTEXITCODE" }
if ($LocalOutput) {
    Write-Host "Local packages only: $installer and $portable"
    return
}

# The real AppId, Start menu link and uninstaller are shared with the user's installed copy.
# Exercise them only on the fresh GitHub-hosted Windows VM.
$oldId = 'd760b58e'
$oldSource = Join-Path $env:RUNNER_TEMP 'previous.exe'
$oldHash = (Get-FileHash -LiteralPath $oldSource).Hash
if ($oldHash -eq $expected) { throw 'Upgrade needs distinct builds' }
$previous = Join-Path $root 'previous'
$null = New-Item -ItemType Directory -Path $previous
Copy-Item $oldSource (Join-Path $previous 'arke.exe')
Copy-Item 'previous/LICENSE','previous/NOTICE','previous/THIRD_PARTY_LICENSES.md','previous/THIRD_PARTY_NOTICES.md','previous/crates/core/src/workbench/LICENSE-MIT','previous/docs/workbench.zh-CN.md' -Destination $previous
Set-Content -LiteralPath (Join-Path $previous 'portable.txt') -Value "Gengetsu Files | modified Arke | 0.15.2 | $oldId"
& $env:ISCC '/DAppVersion=0.15.2' "/DBuildId=$oldId" "/DSourceDirPath=$previous" '/DOutputName=previous-setup' "/O$root" 'previous/tools/personal-build/personal.iss'
if ($LASTEXITCODE) { throw 'Previous installer compilation failed' }
$quiet = @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-')
function Install-Build([string]$Setup) {
    $argsList = $quiet + ('/DIR="{0}"' -f $install)
    $p = Start-Process -FilePath $Setup -ArgumentList $argsList -PassThru -Wait
    if ($p.ExitCode -ne 0) { throw "Install failed: $($p.ExitCode)" }
}
$probe = Join-Path $install 'data\keep-test.txt'
$config = Join-Path $install 'data\settings.json'
$shortcut = Join-Path ([Environment]::GetFolderPath('Programs')) 'Gengetsu Files.lnk'
function Test-EntryPoint {
    if (!(Test-Path -LiteralPath $shortcut)) { throw 'Start menu shortcut missing' }
    $link = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut)
    if ($link.TargetPath -ne (Join-Path $install 'arke.exe') -or
        $link.Arguments -ne '--no-resident --new-window') { throw 'Unexpected Start menu entry' }
}
function Test-Preserved {
    $json = Get-Content -Raw -LiteralPath $config | ConvertFrom-Json
    if ((Get-Content -LiteralPath $probe) -ne $oldId -or $json.theme -ne 'light' -or
        $json.'workbench.pins.Test'[0] -ne 'example' -or
        $json.'workbench.rename.presets'.sample[2][0] -ne '{name}_{n:03}') {
        throw 'Personal settings, workspace or rename preset lost'
    }
}
Install-Build (Join-Path $root 'previous-setup.exe')
Test-EntryPoint
Set-Content -LiteralPath $probe -Value $oldId
Set-Content -LiteralPath $config -Value '{"version":4,"theme":"light","workbench.pins.Test":["example"],"workbench.rename.presets":{"sample":[0,false,["{name}_{n:03}","","1","1"]]}}'
Test-App $install $oldHash
Test-Preserved
$priorConfig = (Get-FileHash $config).Hash
Install-Build $installer
Test-EntryPoint
if ((Get-FileHash $config).Hash -ne $priorConfig) { throw 'Upgrade changed the previous configuration' }
Test-App $install
Test-Preserved
$uninstaller = Join-Path $install 'unins000.exe'
$p = Start-Process -FilePath $uninstaller -ArgumentList $quiet -PassThru -Wait
if ($p.ExitCode -ne 0 -or (Test-Path (Join-Path $install 'arke.exe'))) { throw 'Uninstall failed' }
if (Test-Path -LiteralPath $shortcut) { throw 'Stale Start menu shortcut' }
Test-Preserved
Write-Host "Install, upgrade $oldId to $short and uninstall with data preservation passed"
Write-Host "SHA256 arke.exe $expected"
$sealed = Join-Path $env:GITHUB_WORKSPACE 'sealed'
$null = New-Item -ItemType Directory -Path $sealed
$openssl = (Get-Command openssl.exe).Source
& $openssl version
foreach ($path in @($installer,$portable)) {
    $leaf = Split-Path $path -Leaf
    $dest = Join-Path $sealed "$leaf.cms"
    & $openssl cms -encrypt -binary -aes-256-gcm -outform DER -in $path -out $dest "$PSScriptRoot\recipient.crt"
    if ($LASTEXITCODE -or !(Test-Path -LiteralPath $dest)) { throw "Encryption failed: $leaf" }
    Write-Host "SHA256 $leaf $((Get-FileHash -LiteralPath $path).Hash)"
    Write-Host "SHA256 $leaf.cms $((Get-FileHash -LiteralPath $dest).Hash)"
}
