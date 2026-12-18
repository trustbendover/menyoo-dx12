# Americas Launcher + runner auto-detection for the 1-click Menyoo installer.
# Dot-sourced by scripts/install.ps1. Safe to run on its own with -DetectOnly via the test harness.

function Get-MenyooSafeFullPath([string]$Path) {
    if (-not $Path) { return "" }
    $trim = $Path.Trim().Trim('"')
    if (-not $trim) { return "" }
    if ($trim -match '(^|[\\/])\.\.([\\/]|$)') { return "" }
    try {
        if (Test-Path -LiteralPath $trim) {
            return (Resolve-Path -LiteralPath $trim).Path
        }
        return [System.IO.Path]::GetFullPath($trim)
    } catch {
        return ""
    }
}

function Test-MenyooSafeInstallDir([string]$Dir) {
    $full = Get-MenyooSafeFullPath $Dir
    if (-not $full) { return $false }
    if (-not (Test-Path -LiteralPath $full -PathType Container)) { return $false }
    $norm = $full.TrimEnd('\', '/')
    if ($norm -match '(?i)[\\/](Windows|Program Files|Program Files \(x86\)|ProgramData)([\\/]|$)') {
        return $false
    }
    return $true
}

function Get-AmericasLauncherRoot {
    $candidates = New-Object System.Collections.ArrayList
    if ($env:MENYOO_AMERICAS_ROOT) {
        [void]$candidates.Add($env:MENYOO_AMERICAS_ROOT)
    }
    if ($env:LOCALAPPDATA) {
        [void]$candidates.Add((Join-Path $env:LOCALAPPDATA "AmericasLauncher"))
    }
    if ($env:APPDATA) {
        [void]$candidates.Add((Join-Path $env:APPDATA "AmericasLauncher"))
    }
    foreach ($cand in $candidates) {
        $full = Get-MenyooSafeFullPath $cand
        if ($full -and (Test-Path -LiteralPath $full -PathType Container)) {
            return $full
        }
    }
    return ""
}

function Get-AmericasLauncherSettingsRoots([string]$LauncherRoot) {
    $roots = New-Object System.Collections.ArrayList
    if ($LauncherRoot) { [void]$roots.Add($LauncherRoot) }
    if (-not $LauncherRoot) { return @($roots) }
    foreach ($cfgName in @("settings.json", "config.json", "launcher.json", "appsettings.json")) {
        $cfg = Join-Path $LauncherRoot $cfgName
        if (-not (Test-Path -LiteralPath $cfg -PathType Leaf)) { continue }
        try {
            $json = Get-Content -LiteralPath $cfg -Raw -ErrorAction Stop | ConvertFrom-Json
        } catch {
            continue
        }
        foreach ($prop in @(
            "runnersDir", "runners_dir", "runnersFolder", "RunnersFolder",
            "installDir", "install_dir", "gameDir", "game_dir", "gameFolder",
            "vodkaDir", "darnerDir", "modsDir"
        )) {
            $val = $json.$prop
            if ($val -is [string] -and $val.Trim()) {
                $full = Get-MenyooSafeFullPath $val.Trim()
                if ($full -and (Test-Path -LiteralPath $full -PathType Container)) {
                    [void]$roots.Add($full)
                }
            }
        }
    }
    return @($roots | Select-Object -Unique)
}

function Test-AmericasLauncherRunnerDir([string]$Dir) {
    $full = Get-MenyooSafeFullPath $Dir
    if (-not $full) { return $false }
    $norm = $full -replace '/', '\'
    if ($norm -match '(?i)\\AmericasLauncher\\') { return $true }
    if ($env:LOCALAPPDATA) {
        $larp = (Join-Path $env:LOCALAPPDATA "larp") -replace '/', '\'
        $darner = (Join-Path $env:LOCALAPPDATA "darner") -replace '/', '\'
        if ($norm.StartsWith($larp, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
        if ($norm.StartsWith($darner, [System.StringComparison]::OrdinalIgnoreCase)) { return $true }
    }
    return $false
}

function Find-AmericasLauncherInstallTargets {
    $seen = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
    $results = New-Object System.Collections.ArrayList

    $addTarget = {
        param([string]$Dir, [string]$Label, [string]$Kind)
        if (-not (Test-MenyooSafeInstallDir $Dir)) { return }
        $full = Get-MenyooSafeFullPath $Dir
        if (-not $seen.Add($full)) { return }
        $exes = @(Get-ChildItem -LiteralPath $full -Filter "*.exe" -File -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -notmatch '(?i)(launcher|setup|unins|crashpad|updater)\.exe$' } |
            Select-Object -First 6 |
            ForEach-Object { $_.Name })
        $installed = $false
        if (Get-Command Test-HasMenyooInstall -ErrorAction SilentlyContinue) {
            $installed = [bool](Test-HasMenyooInstall $full)
        } elseif (Test-Path -LiteralPath (Join-Path $full "menyooStuff") -PathType Container) {
            $installed = $true
        }
        [void]$results.Add([PSCustomObject]@{
            Dir       = $full
            Exes      = $exes
            Installed = $installed
            Label     = $Label
            Kind      = $Kind
        })
    }

    $considerExeDir = {
        param([string]$Dir, [string]$Label, [string]$Kind)
        if (-not (Test-MenyooSafeInstallDir $Dir)) { return }
        $full = Get-MenyooSafeFullPath $Dir
        $hasExe = @(Get-ChildItem -LiteralPath $full -Filter "*.exe" -File -ErrorAction SilentlyContinue).Count -gt 0
        $hasMods = Test-Path -LiteralPath (Join-Path $full "mods") -PathType Container
        $hasMenyoo = Test-Path -LiteralPath (Join-Path $full "menyooStuff") -PathType Container
        $isModsLeaf = ((Split-Path -Leaf $full) -match '^(?i)mods$')
        if ($hasExe -or $hasMods -or $hasMenyoo -or $isModsLeaf) {
            & $addTarget $full $Label $Kind
        }
    }

    $launcherRoot = Get-AmericasLauncherRoot
    $roots = @(Get-AmericasLauncherSettingsRoots $launcherRoot)

    foreach ($root in $roots) {
        & $considerExeDir $root "Americas Launcher" "launcher-root"
        foreach ($pkg in @("menyoo", "Menyoo", "mods", "packages\menyoo", "Mods\menyoo")) {
            $pkgDir = Join-Path $root $pkg
            if (Test-Path -LiteralPath $pkgDir -PathType Container) {
                & $addTarget $pkgDir "Americas Launcher Menyoo package" "menyoo-package"
            }
        }
        $sources = Join-Path $root "sources"
        if (Test-Path -LiteralPath $sources -PathType Container) {
            foreach ($src in @(Get-ChildItem -LiteralPath $sources -Directory -ErrorAction SilentlyContinue)) {
                foreach ($rel in @(
                    "target\release",
                    "target\release\mods",
                    "bins",
                    "bin",
                    ""
                )) {
                    $cand = if ($rel) { Join-Path $src.FullName $rel } else { $src.FullName }
                    & $considerExeDir $cand ("Americas Launcher " + $src.Name) "runner"
                }
            }
        }
        foreach ($runnerName in @("vodka", "darner", "larp", "gimzzy", "victory")) {
            $rdir = Join-Path $root $runnerName
            & $considerExeDir $rdir ("Americas Launcher " + $runnerName) "runner"
            & $considerExeDir (Join-Path $rdir "mods") ("Americas Launcher " + $runnerName + " mods") "mods"
        }
    }

    if ($env:LOCALAPPDATA) {
        foreach ($pair in @(
            @{ Dir = (Join-Path $env:LOCALAPPDATA "larp"); Label = "Vodka / Larp data" },
            @{ Dir = (Join-Path $env:LOCALAPPDATA "larp\mods"); Label = "Vodka mods" },
            @{ Dir = (Join-Path $env:LOCALAPPDATA "darner"); Label = "Darner" },
            @{ Dir = (Join-Path $env:LOCALAPPDATA "darner\mods"); Label = "Darner mods" }
        )) {
            & $considerExeDir $pair.Dir $pair.Label "runner-data"
        }
    }

    return @($results)
}
