#Requires -Version 5.1
<#
.SYNOPSIS
    Registers HallelujahIME-Win TSF COM DLLs (x64 & x86) for local development/testing.
.DESCRIPTION
    1. Verifies Administrator privileges.
    2. Checks that dist/HallelujahTsf64.dll and dist/HallelujahTsf32.dll exist.
    3. Grants ALL APPLICATION PACKAGES (S-1-15-2-1) RX ACL on dist/ so Win11 UWP/AppContainer
       hosts (Notepad, Edge, etc.) can load the portable DLLs.
    4. Registers both 64-bit and 32-bit DLLs via regsvr32.exe /s.
.NOTES
    Reversible via scripts/unregister_dev.ps1.
#>

[CmdletBinding()]
param(
    [string]$DistDir
)

$ErrorActionPreference = 'Stop'

# 1. Require Administrator privileges.
$identity = [Security.Principal.WindowsIdentity]::GetCurrent()
$principal = New-Object Security.Principal.WindowsPrincipal($identity)
if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
    Write-Error "register_dev.ps1 must be run as Administrator. Right-click PowerShell and choose 'Run as administrator'."
    exit 1
}

# 2. Resolve DLL directory relative to this script (Release `dll/` or dev `dist/`).
$repoRoot = Split-Path -Parent $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($DistDir)) {
    $releaseDllDir = Join-Path $repoRoot 'dll'
    if (Test-Path -LiteralPath (Join-Path $releaseDllDir 'HallelujahTsf64.dll') -PathType Leaf) {
        $DistDir = $releaseDllDir
    } else {
        $DistDir = Join-Path $repoRoot 'dist'
    }
}
$DistDir = [System.IO.Path]::GetFullPath($DistDir)

$dll64 = Join-Path $DistDir 'HallelujahTsf64.dll'
$dll32 = Join-Path $DistDir 'HallelujahTsf32.dll'
$releaseExe = Join-Path $repoRoot 'exe\HallelujahIME.exe'
$serverExe = if (Test-Path -LiteralPath $releaseExe -PathType Leaf) {
    $releaseExe
} else {
    Join-Path $DistDir 'HallelujahIME.exe'
}

foreach ($dll in @($dll64, $dll32)) {
    if (-not (Test-Path -LiteralPath $dll -PathType Leaf)) {
        Write-Error "Missing required TSF DLL: $dll`nBuild first with: .\build.ps1 -Task All -Configuration Release"
        exit 1
    }
}

# 3. Grant ALL APPLICATION PACKAGES (S-1-15-2-1) read & execute access on dist/.
Write-Host "Granting ALL APPLICATION PACKAGES (RX) on: $DistDir" -ForegroundColor Cyan
& "$env:SystemRoot\System32\icacls.exe" $DistDir /grant '*S-1-15-2-1:(OI)(CI)(RX)' /T /C
if ($LASTEXITCODE -ne 0) {
    Write-Error "icacls failed with exit code $LASTEXITCODE."
    exit $LASTEXITCODE
}

# 4. Register 64-bit and 32-bit TSF COM DLLs.
$regsvr64 = Join-Path $env:SystemRoot 'System32\regsvr32.exe'
$regsvr32 = Join-Path $env:SystemRoot 'SysWOW64\regsvr32.exe'

Write-Host "Registering 64-bit TSF DLL: $dll64" -ForegroundColor Cyan
$p64 = Start-Process -FilePath $regsvr64 -ArgumentList @('/s', "`"$dll64`"") -Wait -PassThru
if ($p64.ExitCode -ne 0) {
    Write-Error "64-bit regsvr32 failed with exit code $($p64.ExitCode)."
    exit $p64.ExitCode
}

Write-Host "Registering 32-bit TSF DLL: $dll32" -ForegroundColor Cyan
$p32 = Start-Process -FilePath $regsvr32 -ArgumentList @('/s', "`"$dll32`"") -Wait -PassThru
if ($p32.ExitCode -ne 0) {
    Write-Error "32-bit regsvr32 failed with exit code $($p32.ExitCode)."
    exit $p32.ExitCode
}

Write-Host ""
Write-Host "HallelujahIME-Win TSF registration succeeded." -ForegroundColor Green
Write-Host "  1. Start the backend server: $serverExe"
Write-Host "  2. Switch keyboard layout (Win+Space) to 'Hallelujah English IME'."
Write-Host "  3. To uninstall cleanly, run: $(Join-Path $PSScriptRoot 'unregister_dev.ps1')"
