# Regression: launcher detection must not recurse until Windows PowerShell 5.1 overflows.
# Written for Windows PowerShell 5.1 (Desktop) and PowerShell 7.
$ErrorActionPreference = 'Stop'
$here = Split-Path -Parent $MyInvocation.MyCommand.Path
$install = Join-Path $here "install.ps1"
if (-not (Test-Path -LiteralPath $install -PathType Leaf)) {
    throw "install.ps1 not found next to this test"
}

$tmp = Join-Path ([System.IO.Path]::GetTempPath()) ("menyoo-installer-stack-" + [guid]::NewGuid().ToString("N"))
$local = Join-Path $tmp "Local"
$roam = Join-Path $tmp "Roam"
New-Item -ItemType Directory -Path $local, $roam -Force | Out-Null
try {
    foreach ($name in @("FakeLauncherA", "FakeLauncherB")) {
        $dir = Join-Path $local $name
        New-Item -ItemType Directory -Path (Join-Path $dir "mods") -Force | Out-Null
        Set-Content -LiteralPath (Join-Path $dir ($name + "Launcher.exe")) -Value "fake" -Encoding ASCII
    }
    $vodka = Join-Path $local "AmericasLauncher\sources\vodka\target\release"
    New-Item -ItemType Directory -Path $vodka -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $vodka "vodka.exe") -Value "fake" -Encoding ASCII

    $prevLocal = $env:LOCALAPPDATA
    $prevRoam = $env:APPDATA
    $env:LOCALAPPDATA = $local
    $env:APPDATA = $roam
    $env:MENYOO_AMERICAS_ROOT = ""

    $exe = "powershell.exe"
    if ($PSVersionTable.PSVersion.Major -ge 6) {
        if (Get-Command pwsh -ErrorAction SilentlyContinue) { $exe = "pwsh" }
    }
    if (-not (Get-Command $exe -ErrorAction SilentlyContinue)) {
        $exe = "powershell"
    }

    $outFile = Join-Path $tmp "detect.out"
    $errFile = Join-Path $tmp "detect.err"
    $psi = New-Object System.Diagnostics.ProcessStartInfo
    $psi.FileName = $exe
    $psi.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$install`" -DetectOnly"
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $proc = New-Object System.Diagnostics.Process
    $proc.StartInfo = $psi
    [void]$proc.Start()
    $stdoutTask = $proc.StandardOutput.ReadToEndAsync()
    $stderrTask = $proc.StandardError.ReadToEndAsync()
    if (-not $proc.WaitForExit(20000)) {
        try { $proc.Kill() } catch {}
        throw "install.ps1 -DetectOnly timed out; launcher detection is still recursing"
    }
    $stdout = $stdoutTask.Result
    $stderr = $stderrTask.Result
    $combined = "$stdout`n$stderr"
    Set-Content -LiteralPath $outFile -Value $stdout -Encoding ASCII
    Set-Content -LiteralPath $errFile -Value $stderr -Encoding ASCII
    if ($combined -match "Insufficient stack|InsufficientExecutionStackException|call depth overflow") {
        throw "Installer detection overflowed the call stack:`n$combined"
    }
    if ($proc.ExitCode -ne 0) {
        throw "install.ps1 -DetectOnly failed with exit $($proc.ExitCode):`n$combined"
    }
    if (($stdout -notmatch "vodka") -and ($stdout -notmatch "target.release") -and ($stdout -notmatch "target\\release")) {
        throw "DetectOnly did not report the Americas Launcher Vodka folder.`n$stdout"
    }
    Write-Host "OK: launcher detection completed without stack overflow on PowerShell $($PSVersionTable.PSVersion)"

    # Existing Menyoo dxgi.dll must stay on dxgi.dll, even if a stale Menyoo version.dll is present.
    $runner = Join-Path $tmp "VodkaRunner"
    New-Item -ItemType Directory -Path $runner -Force | Out-Null
    Set-Content -LiteralPath (Join-Path $runner "vodka.exe") -Value "fake" -Encoding ASCII
    $markerDll = [System.Text.Encoding]::ASCII.GetBytes("MZ fake MenyooDX12ProxyMarker menyoo_proxy.log")
    [System.IO.File]::WriteAllBytes((Join-Path $runner "dxgi.dll"), $markerDll)
    [System.IO.File]::WriteAllBytes((Join-Path $runner "version.dll"), $markerDll)
    $probeOut = Join-Path $tmp "proxy.out"
    $probeErr = Join-Path $tmp "proxy.err"
    $probe = New-Object System.Diagnostics.ProcessStartInfo
    $probe.FileName = $exe
    $probe.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$install`" -ProbeOneClickProxy -GameDir `"$runner`""
    $probe.UseShellExecute = $false
    $probe.RedirectStandardOutput = $true
    $probe.RedirectStandardError = $true
    $probe.CreateNoWindow = $true
    $probeProc = New-Object System.Diagnostics.Process
    $probeProc.StartInfo = $probe
    [void]$probeProc.Start()
    $probeStdout = $probeProc.StandardOutput.ReadToEndAsync()
    $probeStderr = $probeProc.StandardError.ReadToEndAsync()
    if (-not $probeProc.WaitForExit(20000)) {
        try { $probeProc.Kill() } catch {}
        throw "ProbeOneClickProxy timed out"
    }
    $probeText = (($probeStdout.Result) + "`n" + ($probeStderr.Result)).Trim()
    if ($probeProc.ExitCode -ne 0) {
        throw "ProbeOneClickProxy failed:`n$probeText"
    }
    if ($probeStdout.Result -notmatch '(?m)^dxgi\s*$') {
        throw "Existing Menyoo dxgi.dll was not kept on dxgi.dll. Probe output:`n$probeText"
    }
    if ($probeStdout.Result -match '(?m)^version\s*$') {
        throw "Existing Menyoo dxgi.dll was flipped to version.dll.`n$probeText"
    }
    Write-Host "OK: existing Menyoo dxgi.dll stays on dxgi.dll"
    exit 0
} finally {
    if ($prevLocal) { $env:LOCALAPPDATA = $prevLocal }
    if ($prevRoam) { $env:APPDATA = $prevRoam }
    Remove-Item -LiteralPath $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
