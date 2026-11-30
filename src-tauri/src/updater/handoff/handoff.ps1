param(
    [Parameter(Mandatory=$true)][int]$ParentPid,
    [Parameter(Mandatory=$true)][string]$CommitMapping,
    [Parameter(Mandatory=$true)][string]$ShellUserSid,
    [Parameter(Mandatory=$true)][string]$InstallerPath,
    [Parameter(Mandatory=$true)][long]$ExpectedSize,
    [Parameter(Mandatory=$true)][string]$ExpectedHash,
    [Parameter(Mandatory=$true)][string]$ExpectedVersion,
    [Parameter(Mandatory=$true)][string]$ExpectedPublisher,
    [Parameter(Mandatory=$true)][string]$ExpectedCertificate
)
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

function Assert-LocalInstaller {
    # The native host pins each directory and the installer until READY.
    # The child's Windows current directory pins downloads after its parent exits.
    $directory = [IO.DirectoryInfo][Environment]::CurrentDirectory
    if ($directory.Name -ne 'downloads' -or $directory.Parent.Name -ne 'updater' -or
        [IO.Path]::GetDirectoryName($InstallerPath) -ne $directory.FullName -or
        [IO.Path]::GetExtension($InstallerPath) -ne '.exe') {
        throw 'Unexpected installer path'
    }
    while ($null -ne $directory) {
        if (($directory.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) {
            throw 'Updater directory is a reparse point'
        }
        $directory = $directory.Parent
    }
    $attributes = [IO.File]::GetAttributes($InstallerPath)
    if (($attributes -band ([IO.FileAttributes]::ReparsePoint -bor [IO.FileAttributes]::Directory)) -ne 0) {
        throw 'Installer is not a regular file'
    }
}

function Test-UserProcesses([string]$Sid) {
    if (Get-Process -Id $ParentPid -ErrorAction SilentlyContinue) { return $true }
    $candidates = Get-CimInstance Win32_Process -Filter "Name='fyagent.exe' OR Name='fyagent-user-helper.exe'" -OperationTimeoutSec 3
    foreach ($candidate in $candidates) {
        try {
            $owner = Invoke-CimMethod -InputObject $candidate -MethodName GetOwnerSid -OperationTimeoutSec 3
        } catch {
            if (Get-Process -Id $candidate.ProcessId -ErrorAction SilentlyContinue) { throw }
            continue
        }
        if ($owner.ReturnValue -ne 0) { throw 'Unable to identify process owner' }
        if ($owner.Sid -eq $Sid -or $owner.Sid -eq $ShellUserSid) { return $true }
    }
    return $false
}

$pin = $null
$verificationFailed = $false
$mapping = $null
$commit = $null
try {
    Assert-LocalInstaller
    $pin = [IO.File]::Open($InstallerPath, [IO.FileMode]::Open, [IO.FileAccess]::Read, [IO.FileShare]::Read)
    $mapping = [IO.MemoryMappedFiles.MemoryMappedFile]::OpenExisting(
        $CommitMapping, [IO.MemoryMappedFiles.MemoryMappedFileRights]::Read)
    $commit = $mapping.CreateViewAccessor(0, 4, [IO.MemoryMappedFiles.MemoryMappedFileAccess]::Read)
    if ($commit.ReadInt32(0) -ne 0) { throw 'Invalid initial handoff admission' }
    [Console]::Out.WriteLine('READY')
    [Console]::Out.Flush()
    if ([Console]::In.ReadLine() -cne 'CONTINUE') { throw 'Parent did not admit handoff' }

    # EOF follows the parent's lifecycle decision. A rejected claim or a
    # disconnected parent leaves the section zero, even after CONTINUE.
    if ($null -ne [Console]::In.ReadLine() -or $commit.ReadInt32(0) -ne 1) {
        throw 'Parent did not commit updater exit'
    }

    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $clock = [Diagnostics.Stopwatch]::StartNew()
    do {
        $busy = Test-UserProcesses $sid
        if ($clock.Elapsed.TotalSeconds -ge 45) { throw 'Timed out waiting for FyAgent to exit' }
        if ($busy) { Start-Sleep -Milliseconds 300 }
    } while ($busy)

    Assert-LocalInstaller
    $verificationFailed = $true
    if ($pin.Length -ne $ExpectedSize) { throw 'Installer size mismatch' }
    $hash = Get-FileHash -InputStream $pin -Algorithm SHA256
    if ($hash.Hash -ne $ExpectedHash) { throw 'Installer SHA-256 mismatch' }
    $sig = Get-AuthenticodeSignature -LiteralPath $InstallerPath
    if ($sig.Status -ne 'Valid' -or $null -eq $sig.SignerCertificate) { throw 'Invalid Authenticode status' }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $fingerprint = [BitConverter]::ToString($sha.ComputeHash($sig.SignerCertificate.RawData)).Replace('-', '')
    } finally { $sha.Dispose() }
    $publisher = $sig.SignerCertificate.GetNameInfo([Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
    if ($fingerprint -ne $ExpectedCertificate -or $publisher -cne $ExpectedPublisher) {
        throw 'Installer signer identity mismatch'
    }
    $versionInfo = [Diagnostics.FileVersionInfo]::GetVersionInfo($InstallerPath)
    $ordinal = [StringComparison]::Ordinal
    if (-not [string]::Equals($versionInfo.ProductName, 'FyAgent', $ordinal) -or
        -not [string]::Equals($versionInfo.ProductVersion, $ExpectedVersion, $ordinal) -or
        -not [string]::Equals($versionInfo.FileVersion, $ExpectedVersion, $ordinal)) {
        throw 'Installer product name or signed version mismatch'
    }
    $verificationFailed = $false
    Start-Process -FilePath $InstallerPath -ArgumentList @('/P', '/UPDATE', '/R')
} catch {
    # stderr is the native, no-follow updater.log handle.
    [Console]::Error.WriteLine(('{0:o} {1}' -f [DateTime]::UtcNow, $_.Exception.Message))
    if ($verificationFailed) {
        if ($null -ne $pin) { $pin.Dispose(); $pin = $null }
        Assert-LocalInstaller
        [IO.File]::Delete($InstallerPath)
    }
    exit 1
} finally {
    if ($null -ne $commit) { $commit.Dispose() }
    if ($null -ne $mapping) { $mapping.Dispose() }
    if ($null -ne $pin) { $pin.Dispose() }
}
