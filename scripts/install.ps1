<#
.SYNOPSIS
  Installs the WORK CLI (`work`) from a published GitHub release. User-level; no administrator rights.

.DESCRIPTION
  Downloads the Windows release zip and its SHA-256 checksum, verifies it, installs work.exe into a
  user-owned folder, and adds that folder to the *user* PATH (once, without duplicates).

  It does not run `work`, does not run `work setup`, does not change the execution policy, does not
  touch the machine PATH or any profile, and does not install Agy, Git or anything else.
  Nothing downloaded is executed.

.PARAMETER Version
  Release tag such as v0.1.0, or 'latest' (default).

.PARAMETER InstallDir
  Where work.exe goes. Default: %LOCALAPPDATA%\Programs\work

.PARAMETER Uninstall
  Remove work.exe and the PATH entry added by this script. Config and cache are left in place.

.EXAMPLE
  .\scripts\install.ps1
  .\scripts\install.ps1 -Version v0.1.0
  .\scripts\install.ps1 -Uninstall

  If PowerShell blocks the script, run it for this one process only:
  powershell -ExecutionPolicy Bypass -File .\scripts\install.ps1
#>
[CmdletBinding()]
param(
    [string]$Version = 'latest',
    [string]$InstallDir = (Join-Path $env:LOCALAPPDATA 'Programs\work'),
    [switch]$Uninstall
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Repo = 'reportJNG/git-gud'
$AssetName = 'work-x86_64-pc-windows-msvc.zip'
$ExeName = 'work.exe'

function Write-Step([string]$Message) {
    Write-Host "[install] $Message"
}

function Stop-Install([string]$Message) {
    throw "[install] ERROR: $Message"
}

function Get-NormalizedPath([string]$Path) {
    return ([IO.Path]::GetFullPath($Path)).TrimEnd('\')
}

function Test-SupportedArchitecture {
    $arch = $env:PROCESSOR_ARCHITECTURE
    $wow = [Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITEW6432')
    return ($arch -eq 'AMD64') -or ($wow -eq 'AMD64')
}

function Get-DownloadedFile([string]$Url, [string]$Path) {
    try {
        Invoke-WebRequest -Uri $Url -OutFile $Path -UseBasicParsing
    }
    catch {
        # StrictMode throws on a missing property, and not every exception type has Response.
        $status = $null
        $responseProperty = $_.Exception.PSObject.Properties['Response']
        if ($responseProperty -and $responseProperty.Value) { $status = [int]$responseProperty.Value.StatusCode }
        if ($status -eq 404) {
            Stop-Install ("Not found: $Url`n" +
                "No published release matches. Releases are published manually by the project owner; " +
                "until one exists, build from source (see the README).")
        }
        Stop-Install "Download failed for $Url : $($_.Exception.Message)"
    }
}

function Get-UserPathEntries {
    $raw = [Environment]::GetEnvironmentVariable('Path', 'User')
    if ([string]::IsNullOrEmpty($raw)) { return @() }
    return @($raw -split ';' | Where-Object { $_ -ne '' })
}

function Test-OnUserPath([string]$Dir) {
    $target = Get-NormalizedPath $Dir
    foreach ($entry in (Get-UserPathEntries)) {
        try {
            if ((Get-NormalizedPath $entry) -ieq $target) { return $true }
        }
        catch { }
    }
    return $false
}

function Add-ToUserPath([string]$Dir) {
    if (Test-OnUserPath $Dir) {
        Write-Step "$Dir is already on your user PATH."
        return $false
    }
    $entries = @(Get-UserPathEntries) + $Dir
    [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'User')
    Write-Step "Added $Dir to your user PATH."
    return $true
}

function Remove-FromUserPath([string]$Dir) {
    $target = Get-NormalizedPath $Dir
    $kept = @()
    $removed = $false
    foreach ($entry in (Get-UserPathEntries)) {
        $same = $false
        try { $same = ((Get-NormalizedPath $entry) -ieq $target) } catch { }
        if ($same) { $removed = $true } else { $kept += $entry }
    }
    if ($removed) {
        [Environment]::SetEnvironmentVariable('Path', ($kept -join ';'), 'User')
        Write-Step "Removed $Dir from your user PATH."
    }
}

function Invoke-Uninstall([string]$Dir) {
    $exe = Join-Path $Dir $ExeName
    foreach ($name in @($ExeName, "$ExeName.old", "$ExeName.new")) {
        $file = Join-Path $Dir $name
        if (Test-Path -LiteralPath $file -PathType Leaf) {
            try { Remove-Item -LiteralPath $file -Force }
            catch { Stop-Install "Cannot remove $file. Is work.exe still running? Close it and try again." }
            Write-Step "Removed $file"
        }
    }
    Remove-FromUserPath $Dir
    if ((Test-Path -LiteralPath $Dir -PathType Container) -and -not (Get-ChildItem -LiteralPath $Dir -Force)) {
        Remove-Item -LiteralPath $Dir -Force
    }
    Write-Step 'Your WORK configuration and session history were left in place:'
    Write-Step "  $env:APPDATA\work-cli   and   $env:LOCALAPPDATA\work-cli"
    Write-Step 'Delete those folders yourself if you want them gone. Open a new terminal for PATH changes to apply.'
    if (Test-Path -LiteralPath $exe) { Stop-Install "$exe is still there." }
}

function Invoke-Install {
    if (-not (Test-SupportedArchitecture)) {
        Stop-Install ("Unsupported architecture ($($env:PROCESSOR_ARCHITECTURE)). WORK CLI releases are built for 64-bit " +
            'Windows on x86-64 only.')
    }
    if ($Version -ne 'latest' -and $Version -notmatch '^v\d+\.\d+\.\d+([-.][0-9A-Za-z.]+)?$') {
        Stop-Install "Invalid -Version '$Version'. Use a release tag like v0.1.0, or 'latest'."
    }
    $dir = Get-NormalizedPath $InstallDir
    $dest = Join-Path $dir $ExeName
    if (Test-Path -LiteralPath $dest -PathType Container) {
        Stop-Install "$dest is a folder; refusing to overwrite it."
    }

    # PowerShell 5.1 may default to old TLS versions.
    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12

    if ($Version -eq 'latest') {
        $baseUrl = "https://github.com/$Repo/releases/latest/download"
    }
    else {
        $baseUrl = "https://github.com/$Repo/releases/download/$Version"
    }

    $temp = Join-Path ([IO.Path]::GetTempPath()) ('work-install-' + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $temp | Out-Null
    try {
        $zip = Join-Path $temp $AssetName
        $sumFile = "$zip.sha256"

        Write-Step "Downloading $AssetName ($Version)..."
        Get-DownloadedFile "$baseUrl/$AssetName" $zip
        Get-DownloadedFile "$baseUrl/$AssetName.sha256" $sumFile

        $expected = ((Get-Content -LiteralPath $sumFile -TotalCount 1) -split '\s+')[0].ToLowerInvariant()
        if ($expected -notmatch '^[0-9a-f]{64}$') {
            Stop-Install 'The published checksum file is not a valid SHA-256 line; refusing to install.'
        }
        $actual = (Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            Stop-Install "Checksum mismatch.`n  expected $expected`n  actual   $actual`nThe download was discarded; nothing was installed."
        }
        Write-Step 'Checksum verified.'

        $extract = Join-Path $temp 'extract'
        Expand-Archive -LiteralPath $zip -DestinationPath $extract -Force
        $newExe = Join-Path $extract $ExeName
        if (-not (Test-Path -LiteralPath $newExe -PathType Leaf)) {
            Stop-Install "The release archive does not contain $ExeName."
        }

        New-Item -ItemType Directory -Path $dir -Force | Out-Null
        if (Test-Path -LiteralPath $dest -PathType Leaf) {
            Write-Step "Replacing the existing $dest (the old one is kept as $ExeName.old)."
            Copy-Item -LiteralPath $dest -Destination "$dest.old" -Force
        }
        $staged = "$dest.new"
        Copy-Item -LiteralPath $newExe -Destination $staged -Force
        try { Move-Item -LiteralPath $staged -Destination $dest -Force }
        catch {
            Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
            Stop-Install "Cannot replace $dest. Is work.exe still running? Close it and try again."
        }
        Write-Step "Installed $dest"

        # Warn about another `work` command that could be shadowed or could shadow this one.
        $other = Get-Command work -ErrorAction SilentlyContinue | Where-Object { $_.Source -and ((Get-NormalizedPath $_.Source) -ine (Get-NormalizedPath $dest)) } | Select-Object -First 1
        if ($other) {
            Write-Host "[install] WARNING: another command named 'work' exists at $($other.Source). Whichever folder comes first on PATH wins."
        }

        $pathChanged = Add-ToUserPath $dir
        Write-Host ''
        if ($pathChanged) {
            Write-Step 'Open a NEW terminal so the PATH change takes effect, then run:'
        }
        else {
            Write-Step 'Next, run:'
        }
        Write-Step '  work --help'
        Write-Step '  work setup'
        Write-Step 'work agent and work rebase also need Google Antigravity CLI (agy), which is installed separately.'
    }
    finally {
        Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
    }
}

try {
    if ($Uninstall) { Invoke-Uninstall (Get-NormalizedPath $InstallDir) }
    else { Invoke-Install }
}
catch {
    $message = $_.Exception.Message
    if (-not $message.StartsWith('[install]')) { $message = "[install] ERROR: $message" }
    Write-Host $message -ForegroundColor Red
    exit 1
}
