#requires -Version 7.0
# Run in the repository root on an isolated Windows builder with a freshly built release binary.
$ErrorActionPreference = 'Stop'
$version = (Get-Content Cargo.toml -Raw | Select-String '(?m)^version = "(\d+\.\d+\.\d+)[^"]*"').Matches[0].Groups[1].Value
$short = $env:GITHUB_SHA.Substring(0, 8)
$name = "GengetsuFiles-$version-$short-win-x64"
$root = Join-Path $env:RUNNER_TEMP "package-$short"
$payload = Join-Path $root 'GengetsuFiles'
$sealed = Join-Path $env:GITHUB_WORKSPACE 'sealed'
$install = Join-Path $root 'install-test'
$source = Resolve-Path 'target/release/arke.exe'
$expected = (Get-FileHash -LiteralPath $source).Hash
$null = New-Item -ItemType Directory -Path $root,$payload,$sealed
$null = New-Item -ItemType Directory -Path (Join-Path $payload "data")
Copy-Item -LiteralPath $source,'LICENSE','NOTICE','THIRD_PARTY_LICENSES.md','THIRD_PARTY_NOTICES.md','crates/core/src/workbench/LICENSE-MIT','docs/workbench.zh-CN.md' -Destination $payload
Set-Content -LiteralPath (Join-Path $payload 'portable.txt') -Encoding utf8 -Value "Gengetsu Files | modified Arke | $version | $env:GITHUB_SHA"
@"
# Gengetsu Files 个人版

基于 Arke $version，个人修改版，源码提交 https://github.com/TenteiGengetsu/Arke/commit/$env:GITHUB_SHA

压缩包需完整解压到可写文件夹，保留 portable.txt。双击 arke.exe 启动。安装版从开始菜单启动。
配置保存在当前副本旁边的 data 文件夹。更新前先退出本版并备份 data，安装版直接运行新安装程序，
便携版解压到新目录后复制自己的 data。卸载保留个人数据。两个版本请分别使用各自的目录。
如与官方版同时使用，请勿开启文件夹接管、系统集成或常驻启动。此构建未签名，不含官方在线更新。
操作说明见 workbench.zh-CN.md。Copyright (C) 2026 Koimsurai，其他许可及署名见随附文件。
"@ | Set-Content -LiteralPath (Join-Path $payload 'README.zh-CN.md') -Encoding utf8

function Test-App([string]$Folder) {
    $exe = Join-Path $Folder 'arke.exe'
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $expected) { throw 'Executable mismatch' }
    if (!(Test-Path -LiteralPath (Join-Path $Folder 'portable.txt'))) { throw 'Missing profile marker' }
    $p = Start-Process -FilePath $exe -ArgumentList '--version' -Wait -PassThru
    if ($p.ExitCode -ne 0) { throw "Version check failed: $($p.ExitCode)" }
    $p = Start-Process -FilePath $exe -ArgumentList '--no-resident','--new-window',('"{0}"' -f $Folder) -WorkingDirectory $Folder -PassThru
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        Start-Sleep -Milliseconds 250
        $p.Refresh()
        if ($p.HasExited -or $timer.Elapsed.TotalSeconds -gt 90) { throw 'Application did not open a window' }
    } until ($p.MainWindowHandle -ne 0)
    Start-Sleep -Seconds 3
    $null = $p.CloseMainWindow()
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
$quiet = @('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/SP-')
function Install-Build {
    $argsList = $quiet + ('/DIR="{0}"' -f $install)
    $p = Start-Process -FilePath $installer -ArgumentList $argsList -PassThru -Wait
    if ($p.ExitCode -ne 0) { throw "Install failed: $($p.ExitCode)" }
    if ((Get-FileHash (Join-Path $install 'arke.exe')).Hash -ne $expected) { throw 'Installed EXE mismatch' }
}
Install-Build
Test-App $install
$probe = Join-Path $install 'data\keep-test.txt'
Set-Content -LiteralPath $probe -Value $short
Install-Build
if ((Get-Content -LiteralPath $probe) -ne $short) { throw 'Reinstall did not preserve user data' }
$uninstaller = Join-Path $install 'unins000.exe'
$p = Start-Process -FilePath $uninstaller -ArgumentList $quiet -PassThru -Wait
if ($p.ExitCode -ne 0 -or (Test-Path (Join-Path $install 'arke.exe')) -or (Get-Content -LiteralPath $probe) -ne $short) {
    throw 'Uninstall or profile preservation check failed'
}
Write-Host 'Install, reinstall and uninstall checks passed'
Write-Host "SHA256 arke.exe $expected"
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
