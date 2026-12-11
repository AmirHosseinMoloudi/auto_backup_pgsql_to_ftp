#Requires -Version 5.1
[CmdletBinding()]
param(
    [string]$HostName = '',
    [int]$Port = 22,
    [string]$User = '',
    [string]$KeyPath = '',
    [string]$Target = 'auto',
    [switch]$ReconfigureEnv,
    [switch]$MigrateBackupActivity,
    [switch]$Rollback,
    [switch]$Status,
    [switch]$SkipBuild,
    [switch]$DryRun,
    [switch]$Help,
    [string]$Binding = '127.0.0.1'
)

$ErrorActionPreference = 'Stop'
if ($MigrateBackupActivity -and ($ReconfigureEnv -or $Status -or $Rollback)) {
    throw '-MigrateBackupActivity requires an upgrade using the installed production environment.'
}
$RepoRoot = $PSScriptRoot
$BuildScriptRel = 'scripts/deploy/build-release.sh'
$ActivateScript = Join-Path $RepoRoot 'scripts\deploy\remote-activate.sh'

if ($Help) {
    @'
Usage: .\deploy.cmd [OPTIONS]  (or .\deploy.ps1 [OPTIONS])

Automated first-time and repeatable (n-times) production VPS deployer (Windows -> Linux systemd).
Builds the Linux binary and Vue 3 SPA locally (via WSL2, cargo-zigbuild, or local build container),
uploads over SSH, and activates isolated Linux-native systemd services on the VPS.

Options:
  -HostName <ip-or-domain>   Production VPS IP or hostname
  -Port <port>               SSH port (default: prompt / 22)
  -User <username>           SSH username (default: prompt / root)
  -KeyPath <path>            SSH private key path
  -Target <triple|auto>      Rust target triple or 'auto'
  -Binding <address>         Dashboard IPv4 address or hostname for setup (default: 127.0.0.1)
  -ReconfigureEnv            Re-prompt and overwrite /etc/auto-backup-pgsql-to-ftp/env on n-th deploy
  -MigrateBackupActivity     Back up metadata and apply the reviewed activity migration on an existing VPS
  -Status                    Check live systemd status and health on the VPS
  -Rollback                  Roll back VPS to previous release
  -SkipBuild                 Reuse latest release tarball in .\dist\
  -DryRun                    Probe VPS and build bundle without modifying the VPS
  -Help                      Show this help message
'@ | Write-Host
    exit 0
}

function Write-Info([string]$Msg) { Write-Host "[deploy] $Msg" }
function Write-WarnMsg([string]$Msg) { Write-Warning "[deploy] $Msg" }

function Get-LocalTunnelPort([int]$PreferredPort) {
    $listeners = [System.Net.NetworkInformation.IPGlobalProperties]::GetIPGlobalProperties().GetActiveTcpListeners()
    $usedPorts = @{}
    foreach ($listener in $listeners) { $usedPorts[$listener.Port] = $true }
    $first = [Math]::Max(1024, $PreferredPort)
    for ($candidate = $first; $candidate -le 65535; $candidate++) {
        if (-not $usedPorts.ContainsKey($candidate)) { return $candidate }
    }
    for ($candidate = 1024; $candidate -lt $first; $candidate++) {
        if (-not $usedPorts.ContainsKey($candidate)) { return $candidate }
    }
    throw 'No free local tunnel port was found.'
}

function Write-LfFile([string]$Path, [string]$Content) {
    $lf = $Content -replace "`r`n", "`n"
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $lf, $utf8NoBom)
}

function Read-Prompt([string]$Label, [string]$DefaultVal = '') {
    if (-not [string]::IsNullOrWhiteSpace($DefaultVal)) {
        $ans = Read-Host -Prompt "$Label [$DefaultVal]"
        if ([string]::IsNullOrWhiteSpace($ans)) { return $DefaultVal }
        return $ans.Trim()
    }
    while ($true) {
        $ans = Read-Host -Prompt $Label
        if (-not [string]::IsNullOrWhiteSpace($ans)) { return $ans.Trim() }
    }
}

function Read-MaskedSecret([string]$Label, [bool]$AllowEmpty = $false) {
    while ($true) {
        $sec = Read-Host -Prompt $Label -AsSecureString
        $bstr = [Runtime.InteropServices.Marshal]::SecureStringToBSTR($sec)
        try {
            $plain = [Runtime.InteropServices.Marshal]::PtrToStringAuto($bstr)
        } finally {
            [Runtime.InteropServices.Marshal]::ZeroFreeBSTR($bstr)
        }
        if (-not [string]::IsNullOrEmpty($plain) -or $AllowEmpty) {
            return $plain
        }
        Write-WarnMsg 'Value cannot be empty.'
    }
}

function Read-PostgresUrl([string]$Name, [string]$Description) {
    while ($true) {
        $url = Read-MaskedSecret "$Description ($Name; input hidden)"
        if ($url -cmatch '^postgres(?:ql)?://[^\s]+$' -and $url -cnotlike '*:CHANGE_ME@*') {
            return $url
        }
        Write-WarnMsg "$Name requires a postgres:// or postgresql:// URI with the actual connection details."
    }
}

function New-HexToken([int]$ByteCount = 32) {
    $bytes = New-Object byte[] $ByteCount
    $rng = [System.Security.Cryptography.RandomNumberGenerator]::Create()
    try {
        $rng.GetBytes($bytes)
    } finally {
        $rng.Dispose()
    }
    return ([System.BitConverter]::ToString($bytes) -replace '-', '').ToLowerInvariant()
}

function Escape-ShSingleQuote([string]$Val) {
    return "'" + $Val.Replace("'", "'\''") + "'"
}

if ([string]::IsNullOrWhiteSpace($HostName)) {
    $HostName = Read-Prompt 'Production VPS IP or hostname'
}
if (-not $PSBoundParameters.ContainsKey('Port')) {
    $portStr = Read-Prompt 'SSH port' '22'
    $Port = [int]$portStr
}
if ($Port -lt 1 -or $Port -gt 65535) { throw "Invalid SSH port '$Port'" }
if ([string]::IsNullOrWhiteSpace($User)) {
    $User = Read-Prompt 'SSH username' 'root'
}

$TempDir = Join-Path ([System.IO.Path]::GetTempPath()) ("abpg_deploy_" + [Guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $TempDir -Force | Out-Null

$PwFile = ''
$UsePlink = $false
$SudoPw = ''
$GeneratedAdminToken = ''
$LocalEnvUpload = ''
$ConfiguredPort = '5150'
$ConfiguredBinding = '127.0.0.1'

try {
    $AuthMode = 'key'
    if ([string]::IsNullOrWhiteSpace($KeyPath)) {
        $choice = Read-Prompt 'SSH auth method: (1) Key/agent, (2) Password' '1'
        if ($choice -eq '2') {
            $AuthMode = 'password'
        } else {
            $defKey = ''
            foreach ($cand in @(
                (Join-Path $HOME '.ssh\id_ed25519'),
                (Join-Path $HOME '.ssh\id_rsa')
            )) {
                if (Test-Path $cand) { $defKey = $cand; break }
            }
            $promptAns = Read-Host -Prompt "SSH private key path (blank for ssh-agent/default) [$defKey]"
            $KeyPath = if ([string]::IsNullOrWhiteSpace($promptAns)) { $defKey } else { $promptAns.Trim() }
        }
    }

    if (-not [string]::IsNullOrWhiteSpace($KeyPath) -and -not (Test-Path $KeyPath)) {
        throw "SSH key not found: $KeyPath"
    }

    $plinkCmd = Get-Command 'plink.exe' -ErrorAction SilentlyContinue
    $pscpCmd = Get-Command 'pscp.exe' -ErrorAction SilentlyContinue

    if ($AuthMode -eq 'password') {
        if ($plinkCmd -and $pscpCmd) {
            $sshPass = Read-MaskedSecret "SSH password for ${User}@${HostName}"
            $PwFile = Join-Path $TempDir 'ssh.pw'
            Write-LfFile -Path $PwFile -Content $sshPass
            $UsePlink = $true
        } else {
            Write-WarnMsg 'PuTTY plink/pscp not installed; OpenSSH will prompt interactively for your SSH password.'
        }
    }

    $sshExe = Get-Command 'ssh.exe' -ErrorAction SilentlyContinue
    $scpExe = Get-Command 'scp.exe' -ErrorAction SilentlyContinue
    if (-not $UsePlink -and (-not $sshExe -or -not $scpExe)) {
        throw 'Windows OpenSSH client (ssh.exe / scp.exe) is required.'
    }

    function Invoke-RemoteSsh([string]$RemoteCmd, [string]$StdinText = '') {
        $argsList = @()
        if ($UsePlink) {
            $argsList += @('-P', "$Port", '-pwfile', $PwFile, "${User}@${HostName}", $RemoteCmd)
            $exe = $plinkCmd.Source
        } else {
            $argsList += @('-p', "$Port", '-o', 'ConnectTimeout=15', '-o', 'StrictHostKeyChecking=accept-new')
            if (-not [string]::IsNullOrWhiteSpace($KeyPath)) {
                $argsList += @('-i', $KeyPath, '-o', 'IdentitiesOnly=yes')
            }
            $argsList += @("${User}@${HostName}", $RemoteCmd)
            $exe = $sshExe.Source
        }
        $global:LASTEXITCODE = 0
        if ([string]::IsNullOrEmpty($StdinText)) {
            $out = & $exe @argsList
        } else {
            $out = ($StdinText + "`n") | & $exe @argsList
        }
        if ($LASTEXITCODE -ne 0) {
            throw "SSH command failed with exit code $LASTEXITCODE"
        }
        return ($out -join "`n")
    }

    function Invoke-RemoteUpload([string[]]$LocalFiles, [string]$RemoteDestDir) {
        $argsList = @()
        if ($UsePlink) {
            $argsList += @('-P', "$Port", '-pwfile', $PwFile)
            $argsList += $LocalFiles
            $argsList += @("${User}@${HostName}:${RemoteDestDir}/")
            $exe = $pscpCmd.Source
        } else {
            $argsList += @('-P', "$Port", '-o', 'ConnectTimeout=15', '-o', 'StrictHostKeyChecking=accept-new')
            if (-not [string]::IsNullOrWhiteSpace($KeyPath)) {
                $argsList += @('-i', $KeyPath, '-o', 'IdentitiesOnly=yes')
            }
            $argsList += $LocalFiles
            $argsList += @("${User}@${HostName}:${RemoteDestDir}/")
            $exe = $scpExe.Source
        }
        $global:LASTEXITCODE = 0
        & $exe @argsList
        if ($LASTEXITCODE -ne 0) {
            throw "SCP upload failed with exit code $LASTEXITCODE"
        }
    }

    function Invoke-RemoteRoot([string]$RemoteCmd) {
        $wrapped = 'bash -lc ' + (Escape-ShSingleQuote $RemoteCmd)
        if ($User -eq 'root') {
            return Invoke-RemoteSsh $wrapped
        }
        if (-not [string]::IsNullOrEmpty($SudoPw)) {
            return Invoke-RemoteSsh ("sudo -S -p '' " + $wrapped) $SudoPw
        }
        return Invoke-RemoteSsh ('sudo -n ' + $wrapped)
    }

    Write-Info "Connecting to ${User}@${HostName}:${Port} and probing environment..."
    $probeScript = @'
set -e
echo "ARCH=$(uname -m)"
libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || libc=""
case "$libc" in glibc\ *) echo "GLIBC=${libc#glibc }" ;; *) echo "GLIBC=0.0" ;; esac
echo "HAS_SYSTEMD=$(command -v systemctl >/dev/null 2>&1 && echo 1 || echo 0)"
'@ -replace "`r`n", "`n"

    $probeOut = Invoke-RemoteSsh ('bash -lc ' + (Escape-ShSingleQuote $probeScript))
    $probeMap = @{}
    foreach ($line in ($probeOut -split "`n")) {
        if ($line -match '^([A-Z_]+)=(.*)$') {
            $probeMap[$matches[1]] = $matches[2].Trim()
        }
    }

    if ($probeMap['HAS_SYSTEMD'] -ne '1') {
        throw 'systemd (systemctl) is required on the target VPS.'
    }
    $RemoteArch = $probeMap['ARCH']
    $RemoteGlibc = $probeMap['GLIBC']
    Write-Info "VPS detected: arch=$RemoteArch, glibc=$RemoteGlibc"

    if ($User -ne 'root' -and -not $DryRun) {
        try {
            $null = Invoke-RemoteSsh 'sudo -n true'
        } catch {
            $SudoPw = Read-MaskedSecret "Remote sudo password for $User"
        }
    }

    $LocalActivateLf = Join-Path $TempDir 'remote-activate.sh'
    Write-LfFile -Path $LocalActivateLf -Content ([System.IO.File]::ReadAllText($ActivateScript))

    if ($Status -or $Rollback) {
        $opSubcmd = if ($Status) { 'status' } else { 'rollback' }
        $remoteStage = "/tmp/auto-backup-op-$([DateTimeOffset]::UtcNow.ToUnixTimeSeconds())"
        $null = Invoke-RemoteSsh "mkdir -p '$remoteStage' && chmod 700 '$remoteStage'"
        try {
            Invoke-RemoteUpload @($LocalActivateLf) $remoteStage
            $null = Invoke-RemoteSsh "chmod 700 '${remoteStage}/remote-activate.sh'"
            $out = Invoke-RemoteRoot "'${remoteStage}/remote-activate.sh' $opSubcmd"
            Write-Host $out
        } finally {
            try { $null = Invoke-RemoteSsh "rm -rf '$remoteStage'" } catch {}
        }
        exit 0
    }

    $HasEnv = $false
    if (-not $DryRun) {
        $envProbe = @'
if [ -f /etc/auto-backup-pgsql-to-ftp/env ]; then
    echo HAS_ENV=1
    awk '/^[[:space:]]*(PORT|BINDING)=/ { print }' /etc/auto-backup-pgsql-to-ftp/env
else
    echo HAS_ENV=0
fi
'@
        $envProbeResult = Invoke-RemoteRoot ($envProbe -replace "`r`n", "`n")
        $envStatus = $null
        foreach ($line in ($envProbeResult -split "`n")) {
            if ($line -match '^HAS_ENV=([01])$') {
                if ($null -ne $envStatus) { throw 'VPS returned multiple production environment statuses.' }
                $envStatus = $Matches[1]
            } elseif ($line -match '^\s*(PORT|BINDING)=(.*)$') {
                $setting = $Matches[1]
                $value = $Matches[2].Trim().Trim("`"'")
                if ($setting -eq 'PORT' -and $value -match '^\d+$') { $ConfiguredPort = $value }
                if ($setting -eq 'BINDING' -and $value -match '^[A-Za-z0-9._-]+$') { $ConfiguredBinding = $value }
            }
        }
        if ($null -eq $envStatus) { throw 'VPS returned an invalid production environment status.' }
        $HasEnv = ($envStatus -eq '1')
    }

    if ($MigrateBackupActivity -and -not $DryRun -and -not $HasEnv) {
        throw '-MigrateBackupActivity requires an existing production environment.'
    }

    if (-not $DryRun -and (-not $HasEnv -or $ReconfigureEnv)) {
        if (-not $HasEnv) {
            Write-Info "First-time deployment detected on $HostName."
        } else {
            Write-Info '-ReconfigureEnv requested; updating /etc/auto-backup-pgsql-to-ftp/env.'
        }
        Write-Info 'Existing nginx and other services will NOT be modified. Choose a free local port.'

        $pPort = Read-Prompt 'Dedicated HTTP & Dashboard listen port (must be free)' '5150'
        $portNum = [int]$pPort
        if ($portNum -lt 1 -or $portNum -gt 65535) { throw "Invalid PORT '$pPort'" }
        $ConfiguredPort = "$portNum"

        if ($Binding -notmatch '^[A-Za-z0-9._-]+$') { throw 'Set -Binding to an IPv4 address or hostname.' }
        $pBind = $Binding
        $ConfiguredBinding = $pBind
        Write-Info "Dashboard listen address: $pBind"
        $pHostUrl = Read-Prompt 'Public/local dashboard base URL' "http://127.0.0.1:${portNum}"
        $pDbUrl = Read-PostgresUrl 'DATABASE_URL' 'Metadata PostgreSQL database URI'
        $pSrcUrl = Read-PostgresUrl 'BACKUP_SOURCE_DATABASE_URL' 'Source PostgreSQL cluster URI'
        $pLabel = Read-Prompt 'Backup source label (^[a-z0-9_-]{1,64}$)' 'main'
        $pCron = Read-Prompt 'UTC backup cron schedule (6-field sec min hour dom mon dow)' '0 0 2 * * *'
        $pKeep = Read-Prompt 'Number of FTP backups to retain (keep_last)' '14'

        $pFtpHost = Read-Prompt 'Plain FTP server host / IP'
        $pFtpPort = Read-Prompt 'Plain FTP port' '21'
        $pFtpUser = Read-Prompt 'Plain FTP username'
        $pFtpPass = Read-MaskedSecret 'Plain FTP password'
        while ($true) {
            $pFtpDir = Read-Prompt 'FTP base directory from the FTP server root (starts with /)' '/backups'
            if ($pFtpDir.StartsWith('/') -and $pFtpDir.Length -le 256 -and
                $pFtpDir -notmatch '[\s\p{Cc}]|(?:^|/)\.\.(?:/|$)') { break }
            Write-WarnMsg "Use an absolute FTP path such as /backups, up to 256 characters, with no whitespace, control characters, or '..' segments."
        }
        $pFtpPlainAns = Read-Prompt 'Allow cleartext non-SSL FTP for credentials and database dumps? (y/N)' 'N'
        if ($pFtpPlainAns -notin @('y', 'Y', 'yes', 'YES', 'true', 'TRUE')) {
            throw 'FTP_ALLOW_INSECURE_PLAINTEXT=true is required for plain FTP deployment.'
        }

        $pAdminTok = Read-MaskedSecret 'Admin Bearer Token (leave blank to auto-generate strong token)' $true
        if ([string]::IsNullOrEmpty($pAdminTok)) {
            $pAdminTok = New-HexToken 32
            $GeneratedAdminToken = $pAdminTok
        }
        if ($pAdminTok.Length -lt 16) { throw 'DASHBOARD_ADMIN_TOKEN must be at least 16 characters.' }

        $pViewerTok = Read-MaskedSecret 'Viewer Bearer Token (optional, leave blank to disable)' $true
        if (-not [string]::IsNullOrEmpty($pViewerTok) -and $pViewerTok.Length -lt 16) {
            throw 'DASHBOARD_VIEWER_TOKEN must be at least 16 characters if set.'
        }

        $envLines = @(
            'LOCO_ENV=production'
            'LOG_LEVEL=info'
            "PORT=$portNum"
            "BINDING=$pBind"
            "HOST=$pHostUrl"
            "DATABASE_URL=$pDbUrl"
            'DB_AUTO_MIGRATE=false'
            'DB_MAX_CONNECTIONS=2'
            "BACKUP_SOURCE_DATABASE_URL=$pSrcUrl"
            "BACKUP_LABEL=$pLabel"
            "BACKUP_SCHEDULE=$pCron"
            'PG_DUMPALL_PATH=pg_dumpall'
            'BACKUP_WORK_DIR=/opt/auto-backup-pgsql-to-ftp/work'
            'BACKUP_DUMP_TIMEOUT_SECS=7200'
            "BACKUP_KEEP_LAST=$pKeep"
            "FTP_HOST=$pFtpHost"
            "FTP_PORT=$pFtpPort"
            "FTP_USERNAME=$pFtpUser"
            "FTP_PASSWORD=$pFtpPass"
            "FTP_REMOTE_DIR=$pFtpDir"
            'FTP_ALLOW_INSECURE_PLAINTEXT=true'
            'FTP_PASSIVE_NAT_WORKAROUND=true'
            'FTP_UPLOAD_TIMEOUT_SECS=3600'
            "DASHBOARD_ADMIN_TOKEN=$pAdminTok"
            "DASHBOARD_VIEWER_TOKEN=$pViewerTok"
        ) -join "`n"

        $LocalEnvUpload = Join-Path $TempDir 'prod.env'
        Write-LfFile -Path $LocalEnvUpload -Content ($envLines + "`n")
    } elseif (-not $DryRun) {
        Write-Info 'N-th deployment detected; existing /etc/auto-backup-pgsql-to-ftp/env and DB ledger will be preserved.'
    }

    $ReleaseId = ''
    $TarballPath = ''
    $TarballSha = ''

    if ($SkipBuild) {
        $latest = Get-ChildItem -Path (Join-Path $RepoRoot 'dist') -Filter 'auto_backup_pgsql_to_ftp-*.tar.gz' -ErrorAction SilentlyContinue |
            Sort-Object LastWriteTimeUtc | Select-Object -Last 1
        if (-not $latest) { throw '-SkipBuild passed, but no tarball found in .\dist\' }
        $TarballPath = $latest.FullName
        $TarballSha = (Get-FileHash -Path $TarballPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($latest.Name -match '^auto_backup_pgsql_to_ftp-([0-9T]+Z)') {
            $ReleaseId = $matches[1]
        } else {
            $ReleaseId = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ')
        }
        Write-Info "Reusing local bundle: $TarballPath ($ReleaseId)"
    } else {
        $wslCmd = Get-Command 'wsl.exe' -ErrorAction SilentlyContinue
        $hasWslCargo = $false
        if ($wslCmd) {
            try {
                $global:LASTEXITCODE = 0
                & $wslCmd.Source bash -lc 'command -v cargo >/dev/null 2>&1 && command -v npm >/dev/null 2>&1'
                $hasWslCargo = ($LASTEXITCODE -eq 0)
            } catch {
                $hasWslCargo = $false
            }
        }

        if ($hasWslCargo) {
            Write-Info "Building Linux release bundle via WSL2 ($BuildScriptRel)..."
            $wslRoot = (& $wslCmd.Source wslpath -a ($RepoRoot -replace '\\', '/')).Trim()
            $wslCmdStr = "cd $(Escape-ShSingleQuote $wslRoot) && sed 's/\r$//' $BuildScriptRel | bash -s -- --target $(Escape-ShSingleQuote $Target) --remote-arch $(Escape-ShSingleQuote $RemoteArch) --remote-glibc $(Escape-ShSingleQuote $RemoteGlibc)"
            $buildOut = & $wslCmd.Source bash -lc $wslCmdStr
            if ($LASTEXITCODE -ne 0) { throw "WSL2 build failed with exit code $LASTEXITCODE" }
            foreach ($line in $buildOut) {
                if ($line -match '^RELEASE_ID=(.+)$') { $ReleaseId = $matches[1].Trim() }
                elseif ($line -match '^TARBALL=(.+)$') {
                    $fileName = [System.IO.Path]::GetFileName($matches[1].Trim())
                    $TarballPath = Join-Path (Join-Path $RepoRoot 'dist') $fileName
                }
                elseif ($line -match '^TARBALL_SHA256=(.+)$') { $TarballSha = $matches[1].Trim() }
            }
        } else {
            # Cross-compile natively on Windows via cargo-zigbuild OR local Docker build-only container
            $muslArch = if ($RemoteArch -match 'aarch64|arm64') { 'aarch64' } else { 'x86_64' }
            $zigTarget = if ($Target -eq 'auto') { "${muslArch}-unknown-linux-musl" } else { $Target }

            Write-Info 'Building Vue 3 frontend bundle (frontend/dist)...'
            Push-Location (Join-Path $RepoRoot 'frontend')
            try {
                npm.cmd ci --loglevel=warn
                if ($LASTEXITCODE -ne 0) { throw 'npm ci failed in frontend/. Check the npm output above for the failing path or dependency.' }
                npm.cmd run typecheck
                if ($LASTEXITCODE -ne 0) { throw 'frontend typecheck failed' }
                npm.cmd run build
                if ($LASTEXITCODE -ne 0) { throw 'frontend build failed' }
            } finally {
                Pop-Location
            }

            $cargoZig = $false
            try {
                $global:LASTEXITCODE = 0
                & cargo zigbuild --version *> $null
                $cargoZig = ($LASTEXITCODE -eq 0)
            } catch {
                $cargoZig = $false
            }

            $BuiltBin = ''
            if ($cargoZig) {
                Write-Info "Cross-compiling Linux binary via cargo zigbuild ($zigTarget)..."
                & rustup target add $zigTarget
                & cargo zigbuild --release --locked --target $zigTarget
                if ($LASTEXITCODE -ne 0) { throw "cargo zigbuild failed for $zigTarget" }
                $BuiltBin = Join-Path $RepoRoot "target\$zigTarget\release\auto_backup_pgsql_to_ftp-cli"
            } else {
                $dockerCmd = Get-Command 'docker.exe' -ErrorAction SilentlyContinue
                if (-not $dockerCmd) {
                    throw 'To build the Linux VPS binary from Windows, install either WSL2 (with Rust + Node), cargo-zigbuild, or Docker Desktop (used only for local compilation; VPS runs native systemd).'
                }
                Write-Info 'Using local Docker build container (local compile only; VPS stays 100% native systemd without Docker)...'
                $dockerPlatform = if ($muslArch -eq 'aarch64') { 'linux/arm64' } else { 'linux/amd64' }
                $dockerMount = "${RepoRoot}:/work"
                $dockerCmdStr = "rustup target add ${muslArch}-unknown-linux-musl && apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq musl-tools >/dev/null && cargo build --release --locked --target ${muslArch}-unknown-linux-musl --target-dir /work/target/win-cross"
                & $dockerCmd.Source run --rm --platform $dockerPlatform -v $dockerMount -w /work rust:1.94-bookworm bash -lc $dockerCmdStr
                if ($LASTEXITCODE -ne 0) { throw 'Local Linux cross-compile container failed' }
                $zigTarget = "${muslArch}-unknown-linux-musl"
                $BuiltBin = Join-Path $RepoRoot "target\win-cross\$zigTarget\release\auto_backup_pgsql_to_ftp-cli"
            }

            if (-not (Test-Path $BuiltBin)) { throw "Compiled binary missing at $BuiltBin" }

            $ReleaseId = [DateTime]::UtcNow.ToString('yyyyMMddTHHmmssZ')
            $StageDir = Join-Path $TempDir 'stage'
            New-Item -ItemType Directory -Path (Join-Path $StageDir 'bin'), (Join-Path $StageDir 'config'), (Join-Path $StageDir 'frontend\dist') -Force | Out-Null
            Copy-Item $BuiltBin (Join-Path $StageDir 'bin\auto_backup_pgsql_to_ftp-cli')
            Copy-Item (Join-Path $RepoRoot 'config\production.yaml') (Join-Path $StageDir 'config\production.yaml')
            Copy-Item (Join-Path $RepoRoot 'frontend\dist\*') (Join-Path $StageDir 'frontend\dist') -Recurse

            $meta = "RELEASE_ID=$ReleaseId`nBUILT_AT_UTC=$([DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ'))`nRUST_TARGET=$zigTarget`n"
            Write-LfFile -Path (Join-Path $StageDir 'RELEASE_METADATA') -Content $meta

            $sumLines = New-Object System.Collections.Generic.List[string]
            Get-ChildItem -Path $StageDir -Recurse -File | Sort-Object FullName | ForEach-Object {
                $rel = './' + ($_.FullName.Substring($StageDir.Length + 1) -replace '\\', '/')
                $h = (Get-FileHash -Path $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
                $sumLines.Add("$h  $rel")
            }
            Write-LfFile -Path (Join-Path $StageDir 'SHA256SUMS') -Content (($sumLines -join "`n") + "`n")

            $DistDir = Join-Path $RepoRoot 'dist'
            New-Item -ItemType Directory -Path $DistDir -Force | Out-Null
            $TarballPath = Join-Path $DistDir "auto_backup_pgsql_to_ftp-${ReleaseId}-${zigTarget}.tar.gz"
            & tar.exe -C $StageDir -czf $TarballPath .
            if ($LASTEXITCODE -ne 0) { throw 'tar.exe failed creating release tarball' }
            $TarballSha = (Get-FileHash -Path $TarballPath -Algorithm SHA256).Hash.ToLowerInvariant()
            Write-LfFile -Path "${TarballPath}.sha256" -Content "$TarballSha  $([System.IO.Path]::GetFileName($TarballPath))`n"
        }
    }

    if (-not (Test-Path $TarballPath) -or [string]::IsNullOrWhiteSpace($TarballSha)) {
        throw 'Release tarball or SHA-256 missing after build step.'
    }

    if ($DryRun) {
        Write-Info "Dry run complete. Built $TarballPath (sha256=$TarballSha)."
        exit 0
    }

    $remoteStage = "/tmp/auto-backup-deploy-${ReleaseId}"
    $null = Invoke-RemoteSsh "mkdir -p '$remoteStage' && chmod 700 '$remoteStage'"

    try {
        $toUpload = @($LocalActivateLf, $TarballPath)
        $remoteEnvArg = ''
        if ($MigrateBackupActivity) { $remoteEnvArg = ' --migrate-backup-activity' }
        if (-not [string]::IsNullOrEmpty($LocalEnvUpload)) {
            $toUpload += $LocalEnvUpload
            $remoteEnvArg = " --env-file-upload $(Escape-ShSingleQuote "$remoteStage/prod.env")"
            if (-not $HasEnv -and -not $ReconfigureEnv) { $remoteEnvArg += ' --initial-env' }
        }
        Write-Info "Uploading bundle to $HostName ($remoteStage)..."
        Invoke-RemoteUpload $toUpload $remoteStage
        $null = Invoke-RemoteSsh "chmod 700 '${remoteStage}/remote-activate.sh'"

        $remoteTarball = "$remoteStage/" + [System.IO.Path]::GetFileName($TarballPath)
        Write-Info 'Activating native systemd services on VPS (with automatic health check & rollback)...'
        $activateCmd = "'${remoteStage}/remote-activate.sh' activate --release-id $(Escape-ShSingleQuote $ReleaseId) --tarball $(Escape-ShSingleQuote $remoteTarball) --sha256 $(Escape-ShSingleQuote $TarballSha)$remoteEnvArg"
        $out = Invoke-RemoteRoot $activateCmd
        Write-Host $out
    } finally {
        try { $null = Invoke-RemoteSsh "rm -rf '$remoteStage'" } catch {}
    }

    Write-Host ''
    Write-Info "Deployment succeeded! Isolated systemd units active on ${HostName}:"
    Write-Info '  - auto-backup-pgsql-to-ftp-web.service'
    Write-Info '  - auto-backup-pgsql-to-ftp-scheduler.service'
    Write-Info "Logs:     ssh ${User}@${HostName} -p ${Port} 'journalctl -u auto-backup-pgsql-to-ftp-web -u auto-backup-pgsql-to-ftp-scheduler -f'"
    $tunnelBinding = if ($ConfiguredBinding -eq '0.0.0.0') { '127.0.0.1' } else { $ConfiguredBinding }
    try {
        $localTunnelPort = Get-LocalTunnelPort $ConfiguredPort
    } catch {
        $localTunnelPort = $ConfiguredPort
        Write-WarnMsg 'Could not check local ports. If the tunnel port is occupied, change only its local port.'
    }
    Write-Info "Tunnel:   ssh -p ${Port} -o ExitOnForwardFailure=yes -N -L 127.0.0.1:${localTunnelPort}:${tunnelBinding}:${ConfiguredPort} ${User}@${HostName}"
    Write-Info "Open:     http://127.0.0.1:${localTunnelPort}"
    Write-Info "Status:   .\deploy.cmd -HostName $HostName -Port $Port -User $User -Status"
    Write-Info "Rollback: .\deploy.cmd -HostName $HostName -Port $Port -User $User -Rollback"
    if (-not [string]::IsNullOrEmpty($GeneratedAdminToken)) {
        Write-Host ''
        Write-Host "[deploy] GENERATED DASHBOARD_ADMIN_TOKEN (save now; stored in /etc/auto-backup-pgsql-to-ftp/env):"
        Write-Host $GeneratedAdminToken
    }
} finally {
    if (Test-Path $TempDir) {
        Remove-Item -Path $TempDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}
