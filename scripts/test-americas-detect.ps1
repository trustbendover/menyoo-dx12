# Verifies Americas Launcher auto-detection against a fake LOCALAPPDATA tree.
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $here "americas-detect.ps1")

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("menyoo-americas-detect-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $tmp -Force | Out-Null
try {
    $env:LOCALAPPDATA = $tmp
    $env:MENYOO_AMERICAS_ROOT = ""
    $launcher = Join-Path $tmp "AmericasLauncher"
    $vodka = Join-Path $launcher "sources\vodka\target\release"
    $menyooPkg = Join-Path $launcher "menyoo"
    $darner = Join-Path $tmp "darner"
    $larpMods = Join-Path $tmp "larp\mods"
    $lmb = Join-Path $launcher "sources\lmb\release"
    $lmbStandalone = Join-Path $tmp "LarpMoreBetter"
    foreach ($d in @($vodka, $menyooPkg, $darner, $larpMods, $lmb, $lmbStandalone)) {
        New-Item -ItemType Directory -Path $d -Force | Out-Null
    }
    Set-Content -LiteralPath (Join-Path $lmb "larp.exe") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $lmb "larp_runtime.dll") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $lmb "lmb.toml") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $lmb "larp-launcher.exe") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $lmbStandalone "larp-znver5.exe") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $lmbStandalone "larp_runtime.dll") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $vodka "vodka.exe") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $darner "darner.exe") -Value "fake" -Encoding ASCII
    Set-Content -LiteralPath (Join-Path $launcher "settings.json") -Value '{"runnersDir":""}' -Encoding ASCII

    $root = Get-AmericasLauncherRoot
    if (-not $root) { throw "Americas Launcher root was not detected" }
    if (-not (Test-AmericasLauncherRunnerDir $vodka)) { throw "Vodka release dir was not recognized as an Americas runner" }
    if (Test-MenyooSafeInstallDir (Join-Path $tmp "..\Windows")) { throw "path traversal was accepted" }

    $targets = @(Find-AmericasLauncherInstallTargets)
    $dirs = @($targets | ForEach-Object { $_.Dir })
    if (-not (Test-LmbRunnerDir $lmb)) { throw "LMB release dir was not recognized" }
    if (-not (Test-AmericasLauncherRunnerDir $lmb)) { throw "LMB release dir was not treated as a runner dir" }
    $need = @($vodka, $menyooPkg, $darner, $larpMods, $lmb, $lmbStandalone)
    foreach ($n in $need) {
        $full = (Resolve-Path -LiteralPath $n).Path
        if ($dirs -notcontains $full) {
            throw "missing detected target: $full`nfound:`n$($dirs -join "`n")"
        }
    }
    Write-Host "OK: Americas Launcher detection found $($targets.Count) target(s)"

    $installerDir = Join-Path $tmp "MenyooInstaller"
    $gameDir = Join-Path $tmp "ConfiguredGame"
    New-Item -ItemType Directory -Path $installerDir, $gameDir -Force | Out-Null
    $settingsPath = Join-Path $launcher "settings.json"
    $settingsObj = @{ runnersDir = ""; gameDir = $gameDir }
    ($settingsObj | ConvertTo-Json -Compress) | Set-Content -LiteralPath $settingsPath -Encoding ASCII

    $exclusionPaths = @(Get-MenyooDefenderExclusionPaths -RepoRoot $installerDir -Targets $targets)
    $needExclude = @(
        (Resolve-Path -LiteralPath $installerDir).Path,
        (Resolve-Path -LiteralPath $launcher).Path,
        (Resolve-Path -LiteralPath $vodka).Path,
        (Resolve-Path -LiteralPath $darner).Path,
        (Resolve-Path -LiteralPath $lmb).Path,
        (Resolve-Path -LiteralPath $lmbStandalone).Path,
        (Resolve-Path -LiteralPath $gameDir).Path
    )
    foreach ($n in $needExclude) {
        if ($exclusionPaths -notcontains $n) {
            throw "Get-MenyooDefenderExclusionPaths missing: $n`nfound:`n$($exclusionPaths -join "`n")"
        }
    }
    Write-Host "OK: Defender exclusion paths include installer, Americas Launcher, runners, and configured game folder"

    $stackTest = Join-Path $here "test-installer-stack.ps1"
    if (Test-Path -LiteralPath $stackTest -PathType Leaf) {
        & $stackTest
        if ($LASTEXITCODE -ne 0) { throw "installer stack regression test failed" }
    }
    exit 0
} finally {
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
