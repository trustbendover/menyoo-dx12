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

function Test-IsMenyooProxyDll([string]$DllPath) {
    if (-not $DllPath -or -not (Test-Path -LiteralPath $DllPath -PathType Leaf)) { return $false }
    try {
        $fi = Get-Item -LiteralPath $DllPath -ErrorAction Stop
        if ($fi.Length -gt 32MB -or $fi.Length -lt 16) { return $false }
        try {
            $vi = $fi.VersionInfo
            if ($vi) {
                if (($vi.ProductName -and ($vi.ProductName -match '(?i)Menyoo\s*DX12')) -or
                    ($vi.InternalName -and ($vi.InternalName -ieq 'menyoo_dx12_proxy')) -or
                    ($vi.FileDescription -and ($vi.FileDescription -match '(?i)Menyoo\s*DX12'))) {
                    return $true
                }
            }
        } catch {}
        $fs = [System.IO.File]::Open($DllPath, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, ([System.IO.FileShare]::ReadWrite -bor [System.IO.FileShare]::Delete))
        try {
            $len = [int]$fs.Length
            $bytes = New-Object byte[] $len
            $offset = 0
            while ($offset -lt $len) {
                $n = $fs.Read($bytes, $offset, ($len - $offset))
                if ($n -le 0) { break }
                $offset += $n
            }
        } finally {
            $fs.Dispose()
        }
        $ascii = [System.Text.Encoding]::ASCII.GetString($bytes, 0, $offset)
        if (($ascii.IndexOf('MenyooDX12ProxyMarker', [System.StringComparison]::Ordinal) -ge 0) -or
            ($ascii.IndexOf('menyoo_proxy.log', [System.StringComparison]::Ordinal) -ge 0) -or
            ($ascii.IndexOf('menyoo_dx12_proxy', [System.StringComparison]::Ordinal) -ge 0)) {
            return $true
        }
        $evenLen = $offset - ($offset % 2)
        if ($evenLen -ge 22) {
            $utf16 = [System.Text.Encoding]::Unicode.GetString($bytes, 0, $evenLen)
            if (($utf16.IndexOf('Menyoo DX12', [System.StringComparison]::Ordinal) -ge 0) -or
                ($utf16.IndexOf('menyoo_dx12_proxy', [System.StringComparison]::Ordinal) -ge 0)) {
                return $true
            }
        }
        return $false
    } catch {
        return $false
    }
}

function Test-RealRunnerFolder([string]$Dir) {
    if (-not $Dir -or -not (Test-Path -LiteralPath $Dir -PathType Container)) { return $false }
    foreach ($name in @('larp.exe', 'larp-znver5.exe', 'vodka.exe', 'game_scarlett_master.exe', 'lmb.toml', 'larp_runtime.dll')) {
        if (Test-Path -LiteralPath (Join-Path $Dir $name)) { return $true }
    }
    $parent = Split-Path -Parent $Dir
    if ($parent) {
        foreach ($name in @('larp.exe', 'larp-znver5.exe', 'vodka.exe', 'game_scarlett_master.exe', 'lmb.toml', 'larp_runtime.dll')) {
            if (Test-Path -LiteralPath (Join-Path $parent $name)) { return $true }
        }
    }
    return $false
}

function Read-TrimmedFile([string]$Path) {
    if (-not $Path -or -not (Test-Path -LiteralPath $Path -PathType Leaf)) { return '' }
    try { return (Get-Content -LiteralPath $Path -Raw -ErrorAction Stop).Trim() } catch { return '' }
}

function Get-InstallMode([string]$RunnerDir) {
    foreach ($rel in @('mods\menyooStuff\install_mode.txt', 'menyooStuff\install_mode.txt')) {
        $raw = (Read-TrimmedFile (Join-Path $RunnerDir $rel)).ToLowerInvariant()
        if ($raw -eq 'trainer' -or $raw -eq 'online' -or $raw -eq 'both') { return $raw }
    }
    if ((Split-Path -Leaf $RunnerDir) -ieq 'mods') {
        $parent = Split-Path -Parent $RunnerDir
        foreach ($rel in @('mods\menyooStuff\install_mode.txt', 'menyooStuff\install_mode.txt')) {
            $raw = (Read-TrimmedFile (Join-Path $parent $rel)).ToLowerInvariant()
            if ($raw -eq 'trainer' -or $raw -eq 'online' -or $raw -eq 'both') { return $raw }
        }
    }
    return 'both'
}

function Get-ProxyRelPath([string]$RunnerDir) {
    if (-not $RunnerDir -or -not (Test-Path -LiteralPath $RunnerDir -PathType Container)) { return '' }
    $leafIsMods = ((Split-Path -Leaf $RunnerDir) -ieq 'mods')

    foreach ($rel in @('mods\menyooStuff\install_proxy.txt', 'menyooStuff\install_proxy.txt')) {
        $raw = Read-TrimmedFile (Join-Path $RunnerDir $rel)
        if (-not $raw) { continue }
        if ($raw -ieq 'version.dll') { return 'version.dll' }
        if ($raw -ieq 'dxgi.dll') { return 'dxgi.dll' }
        if ($raw -ieq 'mods\MenyooDX12.dll' -or $raw -ieq 'mods\menyoo.dll' -or $raw -ieq 'MenyooDX12.dll') {
            if ($leafIsMods) { return 'MenyooDX12.dll' }
            return 'mods\MenyooDX12.dll'
        }
    }

    foreach ($rel in @('mods\menyooStuff\.menyoo_mods_installed', 'menyooStuff\.menyoo_mods_installed')) {
        $marker = Join-Path $RunnerDir $rel
        if (Test-Path -LiteralPath $marker -PathType Leaf) {
            $mval = Read-TrimmedFile $marker
            if ($leafIsMods) { return 'MenyooDX12.dll' }
            if ($mval -like 'mods\*') { return $mval }
            return 'mods\MenyooDX12.dll'
        }
    }
    if (Test-Path -LiteralPath (Join-Path $RunnerDir 'menyooStuff\.menyoo_version_installed') -PathType Leaf) {
        return 'version.dll'
    }
    if (Test-Path -LiteralPath (Join-Path $RunnerDir 'menyooStuff\.menyoo_dxgi_installed') -PathType Leaf) {
        return 'dxgi.dll'
    }

    $modsDll = if ($leafIsMods) { Join-Path $RunnerDir 'MenyooDX12.dll' } else { Join-Path $RunnerDir 'mods\MenyooDX12.dll' }
    if ((Test-Path -LiteralPath $modsDll -PathType Leaf) -and (Test-IsMenyooProxyDll $modsDll)) {
        if ($leafIsMods) { return 'MenyooDX12.dll' }
        return 'mods\MenyooDX12.dll'
    }
    $verDll = Join-Path $RunnerDir 'version.dll'
    if ((Test-Path -LiteralPath $verDll -PathType Leaf) -and (Test-IsMenyooProxyDll $verDll)) { return 'version.dll' }
    $dxgiDll = Join-Path $RunnerDir 'dxgi.dll'
    if ((Test-Path -LiteralPath $dxgiDll -PathType Leaf) -and (Test-IsMenyooProxyDll $dxgiDll)) { return 'dxgi.dll' }

    if (-not (Test-RealRunnerFolder $RunnerDir)) { return '' }
    if ($leafIsMods) { return 'MenyooDX12.dll' }
    if (Test-Path -LiteralPath (Join-Path $RunnerDir 'mods') -PathType Container) { return 'mods\MenyooDX12.dll' }
    if ((Test-Path -LiteralPath $dxgiDll -PathType Leaf) -and -not (Test-IsMenyooProxyDll $dxgiDll)) {
        if ((Test-Path -LiteralPath $verDll -PathType Leaf) -and -not (Test-IsMenyooProxyDll $verDll)) { return '' }
        return 'version.dll'
    }
    return 'dxgi.dll'
}

function Get-ProxyDest([string]$RunnerDir) {
    $rel = Get-ProxyRelPath $RunnerDir
    if (-not $rel) { return '' }
    return (Join-Path $RunnerDir $rel)
}

function Get-StuffDir([string]$RunnerDir) {
    $rel = Get-ProxyRelPath $RunnerDir
    if ($rel -like 'mods\*' -or (Split-Path -Leaf $RunnerDir) -ieq 'mods') {
        if ((Split-Path -Leaf $RunnerDir) -ieq 'mods') { return (Join-Path $RunnerDir 'menyooStuff') }
        return (Join-Path $RunnerDir 'mods\menyooStuff')
    }
    return (Join-Path $RunnerDir 'menyooStuff')
}

function Resolve-ModeProxyDll([string]$PkgRoot, [string]$ModeKey, [string]$ProxyRelPath) {
    $mode = 'both'
    if ($ModeKey) {
        $norm = $ModeKey.Trim().ToLowerInvariant()
        if ($norm -eq 'trainer' -or $norm -eq 'online' -or $norm -eq 'both') { $mode = $norm }
    }
    $leaf = [System.IO.Path]::GetFileName($ProxyRelPath)
    if ($leaf -ieq 'version.dll') {
        $modeVer = Join-Path $PkgRoot ("bins\{0}\version.dll" -f $mode)
        if (Test-Path -LiteralPath $modeVer -PathType Leaf) { return $modeVer }
        $bothVer = Join-Path $PkgRoot 'bins\both\version.dll'
        if (Test-Path -LiteralPath $bothVer -PathType Leaf) { return $bothVer }
        return ''
    }
    if ($leaf -ieq 'MenyooDX12.dll' -or $ProxyRelPath -like 'mods\*') {
        $modeAsi = Join-Path $PkgRoot ("bins\{0}\MenyooDX12.dll" -f $mode)
        if (Test-Path -LiteralPath $modeAsi -PathType Leaf) { return $modeAsi }
        $bothAsi = Join-Path $PkgRoot 'bins\both\MenyooDX12.dll'
        if (Test-Path -LiteralPath $bothAsi -PathType Leaf) { return $bothAsi }
        return ''
    }
    $modeDxgi = Join-Path $PkgRoot ("bins\{0}\dxgi.dll" -f $mode)
    if ($mode -ne 'both' -and (Test-Path -LiteralPath $modeDxgi -PathType Leaf)) { return $modeDxgi }
    $rootDll = Join-Path $PkgRoot 'dxgi.dll'
    if ($mode -eq 'both' -and (Test-Path -LiteralPath $rootDll -PathType Leaf)) { return $rootDll }
    if (Test-Path -LiteralPath $modeDxgi -PathType Leaf) { return $modeDxgi }
    if (Test-Path -LiteralPath $rootDll -PathType Leaf) { return $rootDll }
    return ''
}

function Test-RunnerInstall([string]$Dir) {
    if (-not $Dir -or -not (Test-Path -LiteralPath $Dir -PathType Container)) { return $false }
    if (Test-ExtractedPackage $Dir) { return $false }
    foreach ($rel in @(
        'menyooStuff\.menyoo_dxgi_installed',
        'menyooStuff\.menyoo_version_installed',
        'menyooStuff\.menyoo_mods_installed',
        'mods\menyooStuff\.menyoo_mods_installed',
        'menyooStuff\install_proxy.txt',
        'mods\menyooStuff\install_proxy.txt',
        'menyooStuff\version.txt',
        'mods\menyooStuff\version.txt'
    )) {
        if (Test-Path -LiteralPath (Join-Path $Dir $rel)) { return $true }
    }
    $dest = Get-ProxyDest $Dir
    if ($dest -and (Test-Path -LiteralPath $dest -PathType Leaf) -and (Test-IsMenyooProxyDll $dest)) { return $true }
    return $false
}

function Add-Target([System.Collections.Generic.List[string]]$List, [string]$Dir) {
    if (-not $Dir -or -not (Test-Path -LiteralPath $Dir -PathType Container)) { return }
    try { $full = (Resolve-Path -LiteralPath $Dir).Path.TrimEnd('\') } catch { return }
    if (Test-ExtractedPackage $full) { return }
    foreach ($existing in $List) {
        if ($existing -ieq $full) { return }
    }
    [void]$List.Add($full)
}

function Select-UniqueProxyTargets([string[]]$Dirs) {
    $out = New-Object System.Collections.Generic.List[string]
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    foreach ($dir in @($Dirs)) {
        if (-not $dir) { continue }
        $dest = Get-ProxyDest $dir
        if (-not $dest) { continue }
        try { $destFull = [System.IO.Path]::GetFullPath($dest) } catch { continue }
        if ($seen.Add($destFull)) { [void]$out.Add($dir) }
    }
    return @($out)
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
            elseif ((Test-Path -LiteralPath $cand -PathType Container) -and (Test-RealRunnerFolder $cand)) { Add-Target $found $cand }
        }
        $vodka = Join-Path $env:LOCALAPPDATA 'AmericasLauncher\sources\vodka\target\release'
        if (Test-RunnerInstall $vodka) { Add-Target $installed $vodka }
        elseif ((Test-Path -LiteralPath $vodka -PathType Container) -and (Test-RealRunnerFolder $vodka)) { Add-Target $found $vodka }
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
                    if (Test-RunnerInstall $d) { Add-Target $installed $d }
                    elseif (Test-RealRunnerFolder $d) { Add-Target $found $d }
                }
            }
            if (Get-Command Find-AmericasLauncherInstallTargets -ErrorAction SilentlyContinue) {
                foreach ($at in @(Find-AmericasLauncherInstallTargets)) {
                    $dir = ''
                    if ($at -and $at.Dir) { $dir = [string]$at.Dir } elseif ($at) { $dir = [string]$at }
                    if (Test-RunnerInstall $dir) { Add-Target $installed $dir }
                }
            }
        } catch {}
    }

    if ($installed.Count -gt 0) { return @(Select-UniqueProxyTargets @($installed)) }
    return @(Select-UniqueProxyTargets @($found))
}

function Get-RunningRunnerNames {
    $names = New-Object System.Collections.Generic.List[string]
    foreach ($procName in @('larp', 'larp-znver5', 'vodka', 'game_scarlett_master')) {
        $procs = @(Get-Process -Name $procName -ErrorAction SilentlyContinue)
        if ($procs.Count -gt 0 -and -not $names.Contains($procName)) { [void]$names.Add($procName) }
    }
    return @($names)
}

function Wait-ForRunnerClosed {
    $running = @(Get-RunningRunnerNames)
    if ($running.Count -eq 0) { return }
    Write-Info ("  [!] Close the running game/runner before replacing DLLs: {0}" -f ($running -join ', ')) 'Yellow'
    if ($env:MENYOO_NO_PAUSE) {
        throw ("Runner is still running ({0}). Close it and re-run Update-Menyoo.cmd." -f ($running -join ', '))
    }
    [void](Read-Host '  Close it completely, then press Enter to continue')
    $running = @(Get-RunningRunnerNames)
    if ($running.Count -gt 0) {
        throw ("Runner is still running ({0}). Close it and re-run Update-Menyoo.cmd." -f ($running -join ', '))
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
            $srcFull = (Resolve-Path -LiteralPath $dir -ErrorAction SilentlyContinue).Path
            $dstFull = (Resolve-Path -LiteralPath $DestStuff -ErrorAction SilentlyContinue).Path
            if ($srcFull -and $dstFull -and ($srcFull -ieq $dstFull)) { continue }
        } catch {}
        $src = Join-Path $dir $Name
        if (Test-Path -LiteralPath $src -PathType Leaf) { return $src }
    }
    return $null
}

function Update-Runner([string]$RunnerDir, [string]$PkgRoot, [string]$Tag) {
    $rel = Get-ProxyRelPath $RunnerDir
    if (-not $rel) { throw "No safe Menyoo proxy destination in '$RunnerDir'." }
    $proxy = Join-Path $RunnerDir $rel
    $stuff = Get-StuffDir $RunnerDir
    $mode = Get-InstallMode $RunnerDir
    $srcDll = Resolve-ModeProxyDll $PkgRoot $mode $rel
    if (-not $srcDll -or -not (Test-Path -LiteralPath $srcDll -PathType Leaf)) {
        throw "Downloaded package is missing the $mode proxy for $rel."
    }
    $srcLeaf = [System.IO.Path]::GetFileName($srcDll)
    $dstLeaf = [System.IO.Path]::GetFileName($proxy)
    if ($dstLeaf -ieq 'version.dll' -and $srcLeaf -ieq 'dxgi.dll') {
        throw "Refusing to copy dxgi.dll onto version.dll."
    }
    if ($dstLeaf -ieq 'MenyooDX12.dll' -and $srcLeaf -ieq 'dxgi.dll') {
        throw "Refusing to copy dxgi.dll onto MenyooDX12.dll."
    }

    if (Test-Path -LiteralPath $proxy -PathType Leaf) {
        if (-not (Test-IsMenyooProxyDll $proxy)) {
            throw "Refusing to overwrite third-party proxy '$proxy'."
        }
    } elseif (-not (Test-RealRunnerFolder $RunnerDir) -and -not (Test-RunnerInstall $RunnerDir)) {
        throw "Refusing to create a proxy in '$RunnerDir' because it is not a Menyoo runner install."
    }

    $proxyParent = Split-Path -Parent $proxy
    if ($proxyParent -and -not (Test-Path -LiteralPath $proxyParent -PathType Container)) {
        New-Item -ItemType Directory -Path $proxyParent -Force | Out-Null
    }
    if (-not (Test-Path -LiteralPath $stuff -PathType Container)) {
        New-Item -ItemType Directory -Path $stuff -Force | Out-Null
    }

    Copy-Item -LiteralPath $srcDll -Destination $proxy -Force
    Write-Info "  [Update] $mode $srcLeaf -> $proxy" 'Green'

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
        $updaterDst = Join-Path $RunnerDir 'Update-Menyoo.cmd'
        if ((Split-Path -Leaf $RunnerDir) -ieq 'mods') {
            $updaterDst = Join-Path (Split-Path -Parent $RunnerDir) 'Update-Menyoo.cmd'
        }
        Copy-Item -LiteralPath $pkgUpdater -Destination $updaterDst -Force
    }
    if (-not (Test-Path -LiteralPath (Join-Path $stuff 'install_mode.txt') -PathType Leaf)) {
        Set-Content -LiteralPath (Join-Path $stuff 'install_mode.txt') -Value $mode -Encoding ASCII
    }
    Set-Content -LiteralPath (Join-Path $stuff 'install_proxy.txt') -Value $rel -Encoding ASCII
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
    if ($pick -ieq 'A') { $chosen = @(Select-UniqueProxyTargets @($targets)) }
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

Wait-ForRunnerClosed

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
