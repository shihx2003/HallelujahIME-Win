#Requires -Version 5.1
<#
.SYNOPSIS
    Unregisters HallelujahIME-Win TSF COM DLLs (x64 & x86).
.DESCRIPTION
    1. Verifies Administrator privileges.
    2. Runs regsvr32.exe /u /s on both dist/HallelujahTsf64.dll and dist/HallelujahTsf32.dll.
    3. Prints confirmation status.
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
    Write-Error "unregister_dev.ps1 must be run as Administrator. Right-click PowerShell and choose 'Run as administrator'."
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

$regsvr64 = Join-Path $env:SystemRoot 'System32\regsvr32.exe'
$regsvr32 = Join-Path $env:SystemRoot 'SysWOW64\regsvr32.exe'

$failed = $false

foreach ($entry in @(
    @{ Arch = '64-bit'; Regsvr = $regsvr64; Dll = $dll64 },
    @{ Arch = '32-bit'; Regsvr = $regsvr32; Dll = $dll32 }
)) {
    if (-not (Test-Path -LiteralPath $entry.Dll -PathType Leaf)) {
        Write-Warning "$($entry.Arch) DLL not found (skipping): $($entry.Dll)"
        continue
    }

    Write-Host "Unregistering $($entry.Arch) TSF DLL: $($entry.Dll)" -ForegroundColor Cyan
    $proc = Start-Process -FilePath $entry.Regsvr -ArgumentList @('/u', '/s', "`"$($entry.Dll)`"") -Wait -PassThru
    if ($proc.ExitCode -ne 0) {
        Write-Warning "$($entry.Arch) regsvr32 /u returned exit code $($proc.ExitCode)."
        $failed = $true
    }
}

Write-Host ""
if ($failed) {
    Write-Error "Unregistration finished with warnings/errors. Close any host apps using HallelujahIME-Win and retry."
    exit 1
}

Write-Host "HallelujahIME-Win TSF unregistration completed cleanly." -ForegroundColor Green
Write-Host "Note: If HallelujahIME.exe is running, exit it from the system tray."
