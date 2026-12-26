# Tests scripts/install.ps1 with a real build in a temporary folder, without
# the network. -Programs is a folder with rig.exe and rigd.exe. User PATH is
# not touched.
param([Parameter(Mandatory)][string]$Programs)
$ErrorActionPreference = 'Stop'
$script = Join-Path $PSScriptRoot '..\install.ps1'
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('rig test ' + [Guid]::NewGuid().ToString('N'))
$release = Join-Path $tmp 'release'
$dir = Join-Path $tmp 'bin'
$target = 'x86_64-pc-windows-msvc'
New-Item -ItemType Directory $release | Out-Null
function Assert([bool]$Ok, [string]$What) { if (-not $Ok) { throw "FAILED: $What" } }
function Get-Refusal([scriptblock]$Do) { try { & $Do; '' } catch { "$_" } }
$path = [Environment]::GetEnvironmentVariable('Path', 'User')
try {
    foreach ($pair in @('rigd', 'rigd.exe'), @('rig-cli', 'rig.exe')) {
        $zip = Join-Path $release "$($pair[0])-$target.zip"
        Compress-Archive -LiteralPath (Join-Path $Programs $pair[1]) -DestinationPath $zip
        "$((Get-FileHash $zip).Hash.ToLower()) *$($pair[0])-$target.zip" | Set-Content "$zip.sha256"
    }
    & $script -From $release -Dir $dir -NoPath
    $version = & "$dir\rig.exe" --version
    Assert ($version -match '^rig \d') 'a first install'

    # Upgrading while rigd runs. Its own rig home and ports.
    $env:RIG_HOME = Join-Path $tmp 'home'
    New-Item -ItemType Directory $env:RIG_HOME | Out-Null
    [IO.File]::WriteAllText("$env:RIG_HOME\config.toml", "[daemon]`nport = 47520`n[node]`nport = 47521`ndiscovery = false`n")
    $rigd = Start-Process "$dir\rigd.exe" -PassThru -WindowStyle Hidden
    Start-Sleep 2
    Assert (-not $rigd.HasExited) 'rigd runs'
    & $script -From $release -Dir $dir -NoPath
    Assert (-not $rigd.HasExited) 'the running rigd was left alone'
    Stop-Process $rigd
    $rigd.WaitForExit()
    & $script -From $release -Dir $dir -NoPath
    Assert (@(Get-ChildItem $dir -Filter '*.old-*').Count -eq 0) 'old programs are cleaned up'

    $refused = Get-Refusal { & $script -From $release -Dir $dir -NoPath -Version 99.0.0 }
    Assert ($refused -match 'Asked for 99.0.0') "another version than asked for: $refused"
    [IO.File]::AppendAllText("$release\rig-cli-$target.zip", 'x')
    $refused = Get-Refusal { & $script -From $release -Dir "$tmp\other" -NoPath }
    Assert ($refused -match 'does not match its checksum') "a changed archive: $refused"
    Assert (-not (Test-Path "$tmp\other")) 'nothing was installed'
    Assert ($path -eq [Environment]::GetEnvironmentVariable('Path', 'User')) 'user PATH is as before'
    Write-Host 'install.ps1: ok'
} finally {
    if ($rigd -and -not $rigd.HasExited) { Stop-Process $rigd }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
