<#
.SYNOPSIS
Installs rig and rigd on Windows, or upgrades them.

.DESCRIPTION
  irm https://raw.githubusercontent.com/ManzoliW/open-bitrig/main/scripts/install.ps1 | iex

Downloads both programs from one GitHub release, checks their SHA-256 sums,
tries them, and only then replaces the installed ones. It adds their folder to
your user PATH unless it is there (-NoPath leaves PATH alone). Works in
Windows PowerShell 5.1 and PowerShell 7, without administrator rights.

With options (or set RIG_VERSION, RIG_PRE=1, RIG_INSTALL_DIR, RIG_FROM):
  & ([scriptblock]::Create((irm <the address above>))) -Pre

.PARAMETER Version
This version, such as 0.1.0-rc.5.
.PARAMETER Pre
The newest release, pre-releases included. By default it is the newest stable
release and, while there is none, the newest pre-release.
.PARAMETER Dir
Where to put them. By default where they are already, else
%LOCALAPPDATA%\Programs\rig.
.PARAMETER From
Take the archives and their .sha256 files from this folder instead of GitHub.
.PARAMETER NoPath
Do not add the folder to your user PATH.
#>
param(
    [string]$Version = $env:RIG_VERSION,
    [switch]$Pre,
    [string]$Dir = $env:RIG_INSTALL_DIR,
    [string]$From = $env:RIG_FROM,
    [switch]$NoPath
)

# In a function, so that `irm | iex` neither changes your session's settings
# nor closes the window on an error.
function Install-Rig {
    param([string]$Version, [bool]$Pre, [string]$Dir, [string]$From, [bool]$NoPath)
    $ErrorActionPreference = 'Stop'
    $ProgressPreference = 'SilentlyContinue' # Windows PowerShell downloads slowly with it.
    $repo = 'ManzoliW/open-bitrig'
    $target = 'x86_64-pc-windows-msvc'

    if ($env:OS -ne 'Windows_NT') { throw 'This is for Windows; on macOS and Linux use install.sh.' }
    if (-not [Environment]::Is64BitOperatingSystem) { throw 'rig needs 64-bit Windows.' }
    [Net.ServicePointManager]::SecurityProtocol =
        [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    # What `<program> --version` prints, or nothing when it does not run.
    function Read-ProgramVersion([string]$Program) {
        try { $text = @(& $Program --version)[0] } catch { return $null }
        if ($LASTEXITCODE -ne 0) { return $null }
        return "$text"
    }
    function Test-OwnFolder([string]$Folder) {
        $rigd = Join-Path $Folder 'rigd.exe'
        (Test-Path -LiteralPath (Join-Path $Folder 'rig.exe') -PathType Leaf) -and
            (Test-Path -LiteralPath $rigd -PathType Leaf) -and
            ((Read-ProgramVersion $rigd) -match '^rigd \d')
    }

    if (-not $From -and -not $Version) {
        try {
            $releases = @(Invoke-RestMethod -UseBasicParsing "https://api.github.com/repos/$repo/releases?per_page=50" |
                    ForEach-Object { $_ } | Where-Object { -not $_.draft })
        } catch {
            throw "Cannot read the release list (GitHub limits how often); name one with -Version. $_"
        }
        $pick = $null
        if (-not $Pre) {
            $pick = $releases | Where-Object { -not $_.prerelease } | Select-Object -First 1
            if (-not $pick) { Write-Host 'There is no stable release yet; taking the newest pre-release.' }
        }
        if (-not $pick) { $pick = $releases | Select-Object -First 1 }
        if (-not $pick) { throw "Found no release of $repo." }
        $Version = $pick.tag_name
    }
    $Version = $Version -replace '^v', ''

    $default = Join-Path $env:LOCALAPPDATA 'Programs\rig'
    if (-not $Dir) {
        $cargo = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
        $candidates = @($env:Path -split ';') + (Join-Path $cargo 'bin') + $default
        $Dir = $candidates |
            Where-Object { $_ -and [IO.Path]::IsPathRooted($_) -and (Test-OwnFolder $_) } |
            Select-Object -First 1
        if (-not $Dir) { $Dir = $default }
    }
    $Dir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Dir)
    if ((Test-Path -LiteralPath (Join-Path $Dir 'rig.exe')) -and -not (Test-OwnFolder $Dir)) {
        throw "$Dir\rig.exe is another program (or its rigd.exe is missing); choose a folder with -Dir."
    }

    $tmp = Join-Path ([IO.Path]::GetTempPath()) ('rig-install-' + [Guid]::NewGuid().ToString('N'))
    $new = Join-Path $tmp 'new'
    New-Item -ItemType Directory -Path $new | Out-Null
    try {
        foreach ($package in 'rigd', 'rig-cli') {
            $archive = "$package-$target.zip"
            $file = Join-Path $tmp $archive
            if ($From) {
                Copy-Item -LiteralPath (Join-Path $From $archive), (Join-Path $From "$archive.sha256") $tmp
            } else {
                $url = "https://github.com/$repo/releases/download/v$Version/$archive"
                Write-Host "Downloading $archive"
                try {
                    Invoke-WebRequest -UseBasicParsing $url -OutFile $file
                    Invoke-WebRequest -UseBasicParsing "$url.sha256" -OutFile "$file.sha256"
                } catch {
                    throw "Cannot download $url or its .sha256; does release v$Version exist? $_"
                }
            }
            $want = ((Get-Content -LiteralPath "$file.sha256" -TotalCount 1) -split '\s+')[0]
            $got = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
            if ($want -notmatch '^[0-9a-fA-F]{64}$') { throw "$archive.sha256 holds no SHA-256 sum." }
            if ($want -ne $got) {
                throw "$archive does not match its checksum; nothing was installed. Expected $want, got $got."
            }
            $unpacked = Join-Path $tmp $package
            Expand-Archive -LiteralPath $file -DestinationPath $unpacked
            # rig-login.exe, in newer releases, starts rigd at login.
            Get-ChildItem -LiteralPath $unpacked -Recurse -Filter '*.exe' |
                Copy-Item -Destination $new
        }

        $rig = Read-ProgramVersion (Join-Path $new 'rig.exe')
        $rigd = Read-ProgramVersion (Join-Path $new 'rigd.exe')
        if (-not $rig -or -not $rigd) { throw 'The downloaded programs do not run here; nothing was changed.' }
        $now = $rigd -replace '^rigd ', ''
        if (($rig -replace '^rig ', '') -ne $now) { throw "rig and rigd differ in version ($rig, $rigd); nothing was changed." }
        if ($Version -and $Version -ne $now) { throw "Asked for $Version, but the archives hold $now; nothing was changed." }

        $before = $null
        if (Test-OwnFolder $Dir) { $before = (Read-ProgramVersion (Join-Path $Dir 'rigd.exe')) -replace '^rigd ', '' }
        New-Item -ItemType Directory -Force -Path $Dir | Out-Null
        # Files of an upgrade while rigd ran; one that still runs stays.
        Get-ChildItem -LiteralPath $Dir -Filter '*.exe.old-*' |
            Where-Object { $_.Name -match '^(rig|rigd|rig-login)\.exe\.old-' } |
            Remove-Item -Force -ErrorAction SilentlyContinue
        # Windows locks a running program but lets it be renamed.
        $moved = @()
        try {
            foreach ($program in Get-ChildItem -LiteralPath $new -Filter '*.exe') {
                $to = Join-Path $Dir $program.Name
                $old = $null
                if (Test-Path -LiteralPath $to) {
                    $old = "$to.old-" + [Guid]::NewGuid().ToString('N')
                    Move-Item -LiteralPath $to $old
                }
                $moved += , @($to, $old)
                Copy-Item -LiteralPath $program.FullName $to
            }
        } catch {
            foreach ($pair in $moved) {
                Remove-Item -LiteralPath $pair[0] -Force -ErrorAction SilentlyContinue
                if ($pair[1]) { Move-Item -LiteralPath $pair[1] $pair[0] }
            }
            throw "Cannot write to $Dir; the old programs were put back. $_"
        }
        foreach ($pair in $moved) {
            if ($pair[1]) { Remove-Item -LiteralPath $pair[1] -Force -ErrorAction SilentlyContinue }
        }
    } finally {
        Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
    }

    if (-not $before) { Write-Host "Installed rig and rigd $now in $Dir" }
    elseif ($before -eq $now) { Write-Host "rig and rigd $now were already in $Dir; installed them again" }
    else { Write-Host "Upgraded rig and rigd from $before to $now in $Dir" }

    $trimmed = $Dir.TrimEnd('\')
    $inPath = @($env:Path -split ';' | ForEach-Object { $_.TrimEnd('\') }) -contains $trimmed
    if (-not $inPath -and $NoPath) {
        Write-Host "$Dir is not in your PATH; it was left alone (-NoPath)."
    } elseif (-not $inPath) {
        # Through the registry: [Environment] would write %VARIABLES% in it out.
        $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
        try {
            $user = [string]$key.GetValue('Path', '', 'DoNotExpandEnvironmentNames')
            $entries = @($user -split ';' | Where-Object { $_ })
            if (@($entries | ForEach-Object { $_.TrimEnd('\') }) -notcontains $trimmed) {
                $key.SetValue('Path', (@($entries) + $trimmed) -join ';', 'ExpandString')
                # Setting any variable this way tells Explorer to read them again.
                [Environment]::SetEnvironmentVariable('RIG_INSTALL_TMP', '1', 'User')
                [Environment]::SetEnvironmentVariable('RIG_INSTALL_TMP', $null, 'User')
                Write-Host "Added $trimmed to your user PATH."
            }
        } finally { $key.Dispose() }
        $env:Path = "$env:Path;$trimmed"
        Write-Host 'Terminals and editors that are already open see it after you restart them.'
    } else {
        $first = Get-Command rig.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($first -and $first.Source -ne (Join-Path $Dir 'rig.exe')) {
            Write-Host "Careful: ``rig`` runs $($first.Source), which comes first in your PATH."
        }
    }
    if ($before) {
        Write-Host 'A rigd that is running stays the old one until it restarts, which stops its agents:'
        Write-Host '  rig service restart   (if you used `rig service install`)'
    } else {
        Write-Host 'Next: rig service install   (starts rigd now and at every login)'
    }
}

Install-Rig -Version $Version -Pre ($Pre -or $env:RIG_PRE -eq '1') -Dir $Dir -From $From -NoPath $NoPath
