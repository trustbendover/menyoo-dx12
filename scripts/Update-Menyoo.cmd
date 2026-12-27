@echo off
title Menyoo DX12 - 1-Click Auto-Updater
rem Self-contained updater. Fetches trustbendover/menyoo-dx12 and updates the
rem detected LARP More Better, Americas Launcher / Vodka, or other runner folder.
rem Does not require install.ps1 next to this file, and does not overwrite an
rem extracted Release ZIP folder on the Desktop.
setlocal
set "MENYOO_UPDATER_CMD=%~f0"
powershell -NoProfile -ExecutionPolicy Bypass -Command "$p = $env:MENYOO_UPDATER_CMD; $raw = Get-Content -LiteralPath $p -Raw; $mark = '###MENYOO_UPDATER###'; $i = $raw.LastIndexOf($mark); if ($i -lt 0) { Write-Host '[!] Updater payload missing from Update-Menyoo.cmd.'; exit 1 }; Invoke-Expression $raw.Substring($i + $mark.Length)"
set "ERR=%ERRORLEVEL%"
echo.
if not defined MENYOO_NO_PAUSE pause
exit /b %ERR%

###MENYOO_UPDATER###
$ErrorActionPreference = 'Stop'
$ReleaseApi = 'https://api.github.com/repos/trustbendover/menyoo-dx12/releases/latest'
$ReleasePage = 'https://github.com/trustbendover/menyoo-dx12/releases/latest'
$Here = Split-Path -Parent $env:MENYOO_UPDATER_CMD

function Write-Info([string]$Text, [string]$Color = 'White') {
    Write-Host $Text -ForegroundColor $Color
}

function Test-ExtractedPackage([string]$Dir) {
    if (-not $Dir) { return $false }
    return (Test-Path -LiteralPath (Join-Path $Dir 'Install-Menyoo.cmd') -PathType Leaf)
}

function Test-RunnerInstall([string]$Dir) {
    if (-not $Dir -or -not (Test-Path -LiteralPath $Dir -PathType Container)) { return $false }
    foreach ($rel in @(
        'menyooStuff\.menyoo_dxgi_installed',
        'menyooStuff\.menyoo_version_installed',
        'menyooStuff\.menyoo_mods_installed',
        'mods\menyooStuff\.menyoo_mods_installed',
        'menyooStuff\version.txt',
        'mods\menyooStuff\version.txt',
        'dxgi.dll',
        'mods\MenyooDX12.dll'
    )) {
        if (Test-Path -LiteralPath (Join-Path $Dir $rel)) { return $true }
    }
    return $false
}

function Add-Target([System.Collections.Generic.List[string]]$List, [string]$Dir) {
    if (-not $Dir -or -not (Test-Path -LiteralPath $Dir -PathType Container)) { return }
    try { $full = (Resolve-Path -LiteralPath $Dir).Path.TrimEnd('\') } catch { return }
    if (Test-ExtractedPackage $full) { return }
    if (-not $List.Contains($full)) { [void]$List.Add($full) }
}

function Get-UpdateTargets {
    $found = New-Object System.Collections.Generic.List[string]
    $installed = New-Object System.Collections.Generic.List[string]

    if (-not (Test-ExtractedPackage $Here) -and (Test-RunnerInstall $Here)) {
        Add-Target $installed $Here
    }

    if ($env:LOCALAPPDATA) {
        $lmb = Join-Path $env:LOCALAPPDATA 'larp-more-better'
        foreach ($rel in @('bin', 'mods', '')) {
            $cand = if ($rel) { Join-Path $lmb $rel } else { $lmb }
            if (Test-RunnerInstall $cand) { Add-Target $installed $cand }
            elseif (Test-Path -LiteralPath $cand -PathType Container) { Add-Target $found $cand }
        }
        $vodka = Join-Path $env:LOCALAPPDATA 'AmericasLauncher\sources\vodka\target\release'
        if (Test-RunnerInstall $vodka) { Add-Target $installed $vodka }
        elseif (Test-Path -LiteralPath $vodka -PathType Container) { Add-Target $found $vodka }
        $sources = Join-Path $env:LOCALAPPDATA 'AmericasLauncher\sources'
        if (Test-Path -LiteralPath $sources -PathType Container) {
            Get-ChildItem -LiteralPath $sources -Directory -ErrorAction SilentlyContinue | ForEach-Object {
                foreach ($rel in @('target\release', 'bin', 'mods')) {
                    $cand = Join-Path $_.FullName $rel
                    if (Test-RunnerInstall $cand) { Add-Target $installed $cand }
                }
            }
        }
    }

    $detect = Join-Path $Here 'scripts\americas-detect.ps1'
    if (-not (Test-Path -LiteralPath $detect -PathType Leaf)) {
        $detect = Join-Path $Here 'americas-detect.ps1'
    }
    if (Test-Path -LiteralPath $detect -PathType Leaf) {
        try {
            . $detect
            if (Get-Command Find-LmbInstallTargets -ErrorAction SilentlyContinue) {
                foreach ($d in @(Find-LmbInstallTargets)) {
                    if (Test-RunnerInstall $d) { Add-Target $installed $d } else { Add-Target $found $d }
                }
            }
            if (Get-Command Find-AmericasLauncherInstallTargets -ErrorAction SilentlyContinue) {
                foreach ($at in @(Find-AmericasLauncherInstallTargets)) {
                    $dir = if ($at.Dir) { [string]$at.Dir } else { [string]$at }
                    if (Test-RunnerInstall $dir) { Add-Target $installed $dir }
                }
            }
        } catch {}
    }

    if ($installed.Count -gt 0) { return @($installed) }
    return @($found)
}

function Get-StuffDir([string]$RunnerDir) {
    $modsDll = Join-Path $RunnerDir 'mods\MenyooDX12.dll'
    $modsStuff = Join-Path $RunnerDir 'mods\menyooStuff'
    if ((Test-Path -LiteralPath $modsStuff -PathType Container) -or (Test-Path -LiteralPath $modsDll -PathType Leaf)) {
        return $modsStuff
    }
    if ((Split-Path -Leaf $RunnerDir) -ieq 'mods') {
        return (Join-Path $RunnerDir 'menyooStuff')
    }
    return (Join-Path $RunnerDir 'menyooStuff')
}

function Get-ProxyDest([string]$RunnerDir) {
    if ((Split-Path -Leaf $RunnerDir) -ieq 'mods') {
        return (Join-Path $RunnerDir 'MenyooDX12.dll')
    }
    $modsDll = Join-Path $RunnerDir 'mods\MenyooDX12.dll'
    if (Test-Path -LiteralPath $modsDll -PathType Leaf) { return $modsDll }
    $versionDll = Join-Path $RunnerDir 'version.dll'
    if ((Test-Path -LiteralPath $versionDll -PathType Leaf) -and -not (Test-Path -LiteralPath (Join-Path $RunnerDir 'dxgi.dll') -PathType Leaf)) {
        return $versionDll
    }
    return (Join-Path $RunnerDir 'dxgi.dll')
}

function Copy-IfMissing([string]$Src, [string]$Dst) {
    if ((Test-Path -LiteralPath $Src -PathType Leaf) -and -not (Test-Path -LiteralPath $Dst -PathType Leaf)) {
        $parent = Split-Path -Parent $Dst
        if ($parent -and -not (Test-Path -LiteralPath $parent -PathType Container)) {
            New-Item -ItemType Directory -Path $parent -Force | Out-Null
        }
        Copy-Item -LiteralPath $Src -Destination $Dst
    }
}

function Find-MigratedFile([string]$Name, [string]$DestStuff) {
    $cands = New-Object System.Collections.Generic.List[string]
    if ($env:LOCALAPPDATA) {
        [void]$cands.Add((Join-Path $env:LOCALAPPDATA 'AmericasLauncher\sources\vodka\target\release\menyooStuff'))
        [void]$cands.Add((Join-Path $env:LOCALAPPDATA 'larp-more-better\bin\menyooStuff'))
        [void]$cands.Add((Join-Path $env:LOCALAPPDATA 'larp-more-better\mods\menyooStuff'))
        [void]$cands.Add((Join-Path $env:LOCALAPPDATA 'larp\menyooStuff'))
    }
    foreach ($dir in $cands) {
        if (-not $dir) { continue }
        try {
            if ((Resolve-Path -LiteralPath $dir -ErrorAction SilentlyContinue).Path -ieq (Resolve-Path -LiteralPath $DestStuff -ErrorAction SilentlyContinue).Path) { continue }
        } catch {}
        $src = Join-Path $dir $Name
        if (Test-Path -LiteralPath $src -PathType Leaf) { return $src }
    }
    return $null
}

function Update-Runner([string]$RunnerDir, [string]$PkgRoot, [string]$Tag) {
    $stuff = Get-StuffDir $RunnerDir
    $proxy = Get-ProxyDest $RunnerDir
    $srcDll = Join-Path $PkgRoot 'dxgi.dll'
    if (-not (Test-Path -LiteralPath $srcDll -PathType Leaf)) { throw "Downloaded package is missing dxgi.dll." }
    $proxyParent = Split-Path -Parent $proxy
    if ($proxyParent -and -not (Test-Path -LiteralPath $proxyParent -PathType Container)) {
        New-Item -ItemType Directory -Path $proxyParent -Force | Out-Null
    }
    if (-not (Test-Path -LiteralPath $stuff -PathType Container)) {
        New-Item -ItemType Directory -Path $stuff -Force | Out-Null
    }

    Copy-Item -LiteralPath $srcDll -Destination $proxy -Force
    Write-Info "  [Update] Proxy DLL -> $proxy" 'Green'

    foreach ($keep in @('menyooConfig.ini', 'rvas.json', 'names.json')) {
        $dst = Join-Path $stuff $keep
        if (Test-Path -LiteralPath $dst -PathType Leaf) {
            Write-Info "  [Keep] $dst" 'DarkGray'
        }
    }
    foreach ($name in @('rvas.json', 'names.json')) {
        $dst = Join-Path $stuff $name
        if (-not (Test-Path -LiteralPath $dst -PathType Leaf)) {
            $migrated = Find-MigratedFile $name $stuff
            if ($migrated) {
                Copy-Item -LiteralPath $migrated -Destination $dst
                Write-Info "  [Migrate] Copied $name from $migrated" 'Green'
            }
        }
    }

    $exampleRvas = Join-Path $PkgRoot 'config\rvas.example.json'
    if (-not (Test-Path -LiteralPath $exampleRvas -PathType Leaf)) { $exampleRvas = Join-Path $PkgRoot 'menyooStuff\rvas.example.json' }
    if (Test-Path -LiteralPath $exampleRvas -PathType Leaf) {
        Copy-Item -LiteralPath $exampleRvas -Destination (Join-Path $stuff 'rvas.example.json') -Force
    }
    $pkgScript = Join-Path $PkgRoot 'scripts\install.ps1'
    if (Test-Path -LiteralPath $pkgScript -PathType Leaf) {
        Copy-Item -LiteralPath $pkgScript -Destination (Join-Path $stuff 'install.ps1') -Force
    }
    $pkgUpdater = Join-Path $PkgRoot 'Update-Menyoo.cmd'
    if (-not (Test-Path -LiteralPath $pkgUpdater -PathType Leaf)) { $pkgUpdater = Join-Path $PkgRoot 'scripts\Update-Menyoo.cmd' }
    if (Test-Path -LiteralPath $pkgUpdater -PathType Leaf) {
        Copy-Item -LiteralPath $pkgUpdater -Destination (Join-Path $RunnerDir 'Update-Menyoo.cmd') -Force
    }
    Set-Content -LiteralPath (Join-Path $stuff 'version.txt') -Value $Tag -Encoding ASCII
    Write-Info "  [Update] $RunnerDir is now $Tag. Config, saves, outfits, loadouts, plugins, scripts, rvas.json, and names.json were preserved." 'Green'
}

try {
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
} catch {}

Write-Host ''
Write-Info '  Menyoo DX12 updater (trustbendover/menyoo-dx12)' 'Cyan'
Write-Info "  Checking $ReleaseApi" 'DarkGray'

$headers = @{ 'User-Agent' = 'Menyoo-DX12-Updater'; 'Accept' = 'application/vnd.github+json' }
try {
    $release = Invoke-RestMethod -Uri $ReleaseApi -Headers $headers -Method Get -TimeoutSec 25
} catch {
    throw "Could not reach $ReleaseApi. $($_.Exception.Message) Download manually from $ReleasePage"
}
$tag = "$($release.tag_name)".Trim()
if (-not $tag) { throw "GitHub returned an empty release tag. Download manually from $ReleasePage" }
$asset = @($release.assets | Where-Object { $_.name -match '^Menyoo-DX12-v\d+\.\d+\.\d+-Windows-x64\.zip$' } | Select-Object -First 1)
if ($asset.Count -eq 0 -or -not $asset[0].browser_download_url) {
    throw "Release $tag has no Menyoo-DX12-v*-Windows-x64.zip asset. See $ReleasePage"
}
$downloadUrl = "$($asset[0].browser_download_url)".Trim()
if ($downloadUrl -notmatch '^https://github\.com/trustbendover/menyoo-dx12/releases/download/') {
    throw "Refusing to download from unexpected URL: $downloadUrl"
}
Write-Info "  Latest release: $tag" 'Green'

$targets = @(Get-UpdateTargets)
$chosen = @()
if ($targets.Count -eq 1) {
    $chosen = @($targets[0])
    Write-Info "  Updating runner folder: $($chosen[0])" 'Cyan'
} elseif ($targets.Count -gt 1) {
    Write-Info '  Detected runner folders:' 'Cyan'
    for ($i = 0; $i -lt $targets.Count; $i++) {
        Write-Info ("   [{0}] {1}" -f ($i + 1), $targets[$i])
    }
    Write-Info '   [A] Update all of them' 'Green'
    $pick = (Read-Host '  Press Enter for [1], a number, or [A]').Trim()
    if ($pick -ieq 'A') { $chosen = @($targets) }
    elseif (-not $pick) { $chosen = @($targets[0]) }
    elseif (($pick -match '^\d+$') -and ([int]$pick -ge 1) -and ([int]$pick -le $targets.Count)) { $chosen = @($targets[[int]$pick - 1]) }
    else { throw 'No runner folder selected.' }
} else {
    Write-Info '  No LARP More Better or Americas Launcher / Vodka install was detected.' 'Yellow'
    Write-Info '  This extracted ZIP folder will not be overwritten.' 'Yellow'
    $typed = (Read-Host '  Paste the runner folder to update, or press Enter to cancel').Trim().Trim('"')
    if (-not $typed) { Write-Info '  No changes made.' 'Cyan'; exit 0 }
    if (-not (Test-Path -LiteralPath $typed -PathType Container)) { throw "Folder not found: $typed" }
    if (Test-ExtractedPackage $typed) { throw 'That folder is an extracted Release ZIP, not a game runner. Choose the LMB or Vodka folder instead.' }
    $chosen = @((Resolve-Path -LiteralPath $typed).Path)
}

$tmp = Join-Path $env:TEMP ("MenyooDX12_Update_" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
    $zip = Join-Path $tmp $asset[0].name
    Write-Info "  Downloading $($asset[0].name)..." 'Cyan'
    Invoke-WebRequest -Uri $downloadUrl -OutFile $zip -Headers @{ 'User-Agent' = 'Menyoo-DX12-Updater' }
    if (-not (Test-Path -LiteralPath $zip -PathType Leaf) -or ((Get-Item -LiteralPath $zip).Length -lt 65536)) {
        throw 'Downloaded archive is missing or truncated.'
    }
    $extract = Join-Path $tmp 'extracted'
    Expand-Archive -LiteralPath $zip -DestinationPath $extract -Force
    $pkg = $extract
    if (-not (Test-Path -LiteralPath (Join-Path $pkg 'dxgi.dll') -PathType Leaf)) {
        $inner = Get-ChildItem -LiteralPath $extract -Directory -ErrorAction SilentlyContinue |
            Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'dxgi.dll') -PathType Leaf } |
            Select-Object -First 1
        if ($inner) { $pkg = $inner.FullName }
    }
    if (-not (Test-Path -LiteralPath (Join-Path $pkg 'dxgi.dll') -PathType Leaf)) {
        throw "Extracted archive does not contain dxgi.dll. See $ReleasePage"
    }
    foreach ($dir in $chosen) {
        Update-Runner $dir $pkg $tag
    }
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
exit 0
