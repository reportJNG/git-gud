<#
.SYNOPSIS
  Installs the WORK CLI (`work`) from a published GitHub release. User-level; no administrator rights.

.DESCRIPTION
  Downloads the Windows release zip and its SHA-256 checksum over HTTPS, verifies it, installs
  work.exe into a user-owned folder, and adds that folder to the *user* PATH (once, without
  duplicates, keeping every existing entry exactly as it was).

  It does not run `work`, does not run `work setup`, does not change the execution policy, does not
  touch the machine PATH or any profile, and does not install Claude Code, Git or anything else.
  Nothing downloaded is executed. Needs 64-bit Windows (x86-64) and Windows PowerShell 5.1 or newer.

.PARAMETER Version
  Release tag such as v0.1.0, or 'latest' (default).

.PARAMETER InstallDir
  Where work.exe goes. Default: %LOCALAPPDATA%\Programs\work

.PARAMETER Uninstall
  Remove work.exe and the PATH entry added by this script. Config and cache are left in place.

.PARAMETER Force
  Replace (or remove) a work.exe that does not look like WORK CLI. Normally the script refuses.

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
    [switch]$Uninstall,
    [switch]$Force
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
# The progress bar makes Invoke-WebRequest dramatically slower in Windows PowerShell 5.1.
$ProgressPreference = 'SilentlyContinue'

$Repo = 'reportJNG/git-gud'
$AssetName = 'work-x86_64-pc-windows-msvc.zip'
$ExeName = 'work.exe'
# Text that is part of every WORK CLI binary (its --help description); used to recognise our own file.
$Marker = 'WORK CLI'

function Write-Step([string]$Message) {
    Write-Host "[install] $Message"
}

function Stop-Install([string]$Message) {
    throw "[install] ERROR: $Message"
}

function Get-NormalizedPath([string]$Path) {
    # Resolve relative paths against PowerShell's current location, not the process directory.
    $full = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)
    return $full.TrimEnd('\')
}

function Test-SupportedArchitecture {
    $arch = $env:PROCESSOR_ARCHITECTURE
    $wow = [Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITEW6432')
    return ($arch -eq 'AMD64') -or ($wow -eq 'AMD64')
}

function Test-IsWorkBinary([string]$Path) {
    try {
        $bytes = [IO.File]::ReadAllBytes($Path)
        return [Text.Encoding]::ASCII.GetString($bytes).Contains($Marker)
    }
    catch {
        return $false
    }
}

function Get-DownloadedFile([string]$Url, [string]$Path) {
    if (-not $Url.StartsWith('https://')) { Stop-Install "Refusing a non-HTTPS download: $Url" }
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

# ── user PATH, edited in the registry so existing entries (including %VAR% ones) stay untouched ──

function Get-RawUserPath {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $false)
    if ($null -eq $key) { return '' }
    try {
        $value = $key.GetValue('Path', '', [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
        if ($null -eq $value) { return '' }
        return [string]$value
    }
    finally {
        $key.Close()
    }
}

function Send-EnvironmentChange {
    # Tell running programs (Explorer, new terminals) that the environment changed. Not essential:
    # opening a new terminal after signing in again always works, so failures here are ignored.
    try {
        if (-not ('WorkInstaller.NativeMethods' -as [type])) {
            Add-Type -Namespace WorkInstaller -Name NativeMethods -MemberDefinition @'
[System.Runtime.InteropServices.DllImport("user32.dll", SetLastError = true, CharSet = System.Runtime.InteropServices.CharSet.Auto)]
public static extern System.IntPtr SendMessageTimeout(System.IntPtr hWnd, uint Msg, System.UIntPtr wParam, string lParam, uint fuFlags, uint uTimeout, out System.UIntPtr lpdwResult);
'@
        }
        $result = [UIntPtr]::Zero
        [void][WorkInstaller.NativeMethods]::SendMessageTimeout([IntPtr]0xffff, 0x1A, [UIntPtr]::Zero, 'Environment', 2, 5000, [ref]$result)
    }
    catch { }
}

function Set-RawUserPath([string]$Value) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Environment', $true)
    if ($null -eq $key) { Stop-Install 'Cannot open the user environment in the registry.' }
    try {
        # ExpandString keeps %VAR% entries working, exactly as Windows' own settings dialog stores PATH.
        $key.SetValue('Path', $Value, [Microsoft.Win32.RegistryValueKind]::ExpandString)
    }
    finally {
        $key.Close()
    }
    Send-EnvironmentChange
}

function Get-PathEntries([string]$Raw) {
    return @($Raw -split ';' | Where-Object { $_ -ne '' })
}

function Test-SamePath([string]$Entry, [string]$Dir) {
    try {
        $expanded = [Environment]::ExpandEnvironmentVariables($Entry)
        return ((Get-NormalizedPath $expanded) -ieq (Get-NormalizedPath $Dir))
    }
    catch {
        return $false
    }
}

function Add-ToUserPath([string]$Dir) {
    $raw = Get-RawUserPath
    foreach ($entry in (Get-PathEntries $raw)) {
        if (Test-SamePath $entry $Dir) {
            Write-Step "$Dir is already on your user PATH."
            return $false
        }
    }
    $trimmed = $raw.TrimEnd(';')
    if ($trimmed -eq '') { $new = $Dir } else { $new = "$trimmed;$Dir" }
    Set-RawUserPath $new
    Write-Step "Added $Dir to your user PATH."
    return $true
}

function Remove-FromUserPath([string]$Dir) {
    $raw = Get-RawUserPath
    $kept = @()
    $removed = $false
    foreach ($entry in (Get-PathEntries $raw)) {
        if (Test-SamePath $entry $Dir) { $removed = $true } else { $kept += $entry }
    }
    if ($removed) {
        Set-RawUserPath ($kept -join ';')
        Write-Step "Removed $Dir from your user PATH."
    }
}

function Invoke-Uninstall([string]$Dir) {
    $exe = Join-Path $Dir $ExeName
    if ((Test-Path -LiteralPath $exe -PathType Leaf) -and -not $Force -and -not (Test-IsWorkBinary $exe)) {
        Stop-Install "$exe does not look like WORK CLI, so it was not removed. Use -Force to remove it anyway."
    }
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
    if ((Test-Path -LiteralPath $dest -PathType Leaf) -and -not $Force -and -not (Test-IsWorkBinary $dest)) {
        Stop-Install ("$dest exists but does not look like WORK CLI, so it was not replaced. " +
            'Choose another folder with -InstallDir, or use -Force to replace it (the old file is kept as work.exe.old).')
    }

    # Windows PowerShell 5.1 may default to old TLS versions.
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
        # Copy next to the target first, then move: an interrupted install never leaves a half-written work.exe.
        $staged = "$dest.new"
        Copy-Item -LiteralPath $newExe -Destination $staged -Force
        try { Move-Item -LiteralPath $staged -Destination $dest -Force }
        catch {
            Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue
            Stop-Install "Cannot replace $dest. Is work.exe still running? Close it and try again."
        }
        Write-Step "Installed $dest"

        # Warn about another `work` command that could shadow this one.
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
        Write-Step 'WORK needs Git and Claude Code (logged in) for the Claude workflows; both are installed separately.'
        Write-Step 'To update later, run this script again. To remove WORK, run it with -Uninstall.'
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
