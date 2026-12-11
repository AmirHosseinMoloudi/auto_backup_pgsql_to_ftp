#Requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateSet('docker', 'native')]
    [string]$Mode = 'docker',
    [ValidateSet('', 'development', 'production')]
    [string]$Env = '',
    [string]$EnvFile = '',
    [switch]$InstallDeps,
    [switch]$InstallService,
    [switch]$UninstallService,
    [switch]$Launch
)

$ErrorActionPreference = 'Stop'
$RepoRoot = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($EnvFile)) {
    $EnvFile = Join-Path $RepoRoot '.env'
}
$AppBin = Join-Path $RepoRoot 'target\release\auto_backup_pgsql_to_ftp-cli.exe'
$TaskName = 'AutoBackupPgsqlToFtp'

function Write-Info([string]$Msg) { Write-Host "[install] $Msg" }
function Write-WarnMsg([string]$Msg) { Write-Warning "[install] $Msg" }

function Invoke-Checked {
    param([string]$Label, [scriptblock]$Action)
    $global:LASTEXITCODE = 0
    & $Action
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE"
    }
}

function Get-SafeWorkDir {
    $base = $env:TEMP
    if ([string]::IsNullOrWhiteSpace($base) -or $base.Contains("'")) {
        return (Join-Path $RepoRoot '.tmp')
    }
    return (Join-Path $base 'auto_backup_pgsql_to_ftp')
}

function Find-PgDump {
    $configured = [Environment]::GetEnvironmentVariable('PG_DUMP_PATH', 'Process')
    if (-not [string]::IsNullOrWhiteSpace($configured)) {
        if (Test-Path $configured) { return $configured }
        $cmd = Get-Command $configured -ErrorAction SilentlyContinue
        if ($cmd) { return $cmd.Source }
    }
    $onPath = Get-Command 'pg_dumpall' -ErrorAction SilentlyContinue
    if ($onPath) { return $onPath.Source }

    $pgRoot = 'C:\Program Files\PostgreSQL'
    if (Test-Path $pgRoot) {
        $dirs = Get-ChildItem -Path $pgRoot -Directory | Sort-Object {
            $n = 0
            if ([int]::TryParse($_.Name, [ref]$n)) { $n } else { 0 }
        } -Descending
        foreach ($d in $dirs) {
            $candidate = Join-Path $d.FullName 'bin\pg_dumpall.exe'
            if (Test-Path $candidate) { return $candidate }
        }
    }
    return $null
}

function Import-EnvFile([string]$Path) {
    if (-not (Test-Path $Path)) { return }
    $existing = [Environment]::GetEnvironmentVariables('Process')
    foreach ($rawLine in [System.IO.File]::ReadAllLines($Path)) {
        $line = $rawLine.TrimEnd("`r").TrimStart()
        if ([string]::IsNullOrWhiteSpace($line) -or $line.StartsWith('#')) { continue }
        if ($line -match '^([A-Za-z_][A-Za-z0-9_]*)=(.*)$') {
            $key = $Matches[1]
            $val = $Matches[2]
            if ($val.Length -ge 2 -and (($val.StartsWith('"') -and $val.EndsWith('"')) -or ($val.StartsWith("'") -and $val.EndsWith("'")))) {
                $val = $val.Substring(1, $val.Length - 2)
            }
            if (-not $existing.Contains($key)) {
                [Environment]::SetEnvironmentVariable($key, $val, 'Process')
            }
        } else {
            Write-WarnMsg "Ignoring malformed line in $Path"
        }
    }
}

function Initialize-EnvFile([string]$Path) {
    if (Test-Path $Path) {
        Write-Info "Using existing $Path (not overwritten)."
        return
    }
    $example = Join-Path $RepoRoot '.env.example'
    if (-not (Test-Path $example)) { throw "Missing template: $example" }
    $parent = Split-Path -Parent $Path
    if (-not [string]::IsNullOrWhiteSpace($parent) -and -not (Test-Path $parent)) {
        New-Item -ItemType Directory -Path $parent -Force | Out-Null
    }
    $workDir = (Get-SafeWorkDir).Replace('\', '/')
    $detectedPg = Find-PgDump
    $lines = Get-Content -Path $example
    $updated = foreach ($l in $lines) {
        if ($l -eq 'BACKUP_WORK_DIR=/tmp') {
            "BACKUP_WORK_DIR=$workDir"
        } elseif ($l -eq 'PG_DUMPALL_PATH=pg_dumpall' -and $detectedPg -and (-not (Get-Command 'pg_dumpall' -ErrorAction SilentlyContinue))) {
            "PG_DUMPALL_PATH=$($detectedPg.Replace('\', '/'))"
        } else {
            $l
        }
    }
    [System.IO.File]::WriteAllLines($Path, $updated)
    Write-Info "Created $Path from .env.example."
}

function Invoke-Compose {
    param([string[]]$ComposeArgs)
    if (Test-Path $EnvFile) {
        Invoke-Checked "docker compose $($ComposeArgs -join ' ')" { & docker compose --project-directory $RepoRoot --env-file $EnvFile @ComposeArgs }
    } else {
        Invoke-Checked "docker compose $($ComposeArgs -join ' ')" { & docker compose --project-directory $RepoRoot @ComposeArgs }
    }
}

function Test-RustVersion194 {
    $rustc = Get-Command 'rustc' -ErrorAction SilentlyContinue
    if (-not $rustc) { return $false }
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $out = & rustc --version 2>$null
    $ErrorActionPreference = $prev
    if ($out -match '(\d+)\.(\d+)\.\d+') {
        $major = [int]$Matches[1]
        $minor = [int]$Matches[2]
        return ($major -gt 1) -or ($major -eq 1 -and $minor -ge 94)
    }
    return $false
}

function Test-DockerDaemon {
    if (-not (Get-Command 'docker' -ErrorAction SilentlyContinue)) { return $false }
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = 0
    & docker info 2>&1 | Out-Null
    $ok = ($LASTEXITCODE -eq 0)
    $ErrorActionPreference = $prev
    return $ok
}

function Install-WingetPkg([string]$Id) {
    $winget = Get-Command 'winget' -ErrorAction SilentlyContinue
    if (-not $winget) { throw "winget not available to install $Id automatically." }
    Invoke-Checked "winget install $Id" {
        & winget install --id $Id -e --accept-source-agreements --accept-package-agreements
    }
}

function Unregister-BackupTask {
    $existing = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($existing) {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false
        Write-Info "Removed Scheduled Task '$TaskName'."
    } else {
        Write-Info "Scheduled Task '$TaskName' not present."
    }
}

function Register-BackupTask([string]$LocoEnv) {
    $pwsh = Get-Command 'pwsh.exe' -ErrorAction SilentlyContinue
    $shellExe = if ($pwsh) { $pwsh.Source } else { (Get-Command 'powershell.exe').Source }
    $launchScript = Join-Path $RepoRoot 'launch.ps1'
    $argStr = "-NoProfile -NonInteractive -WindowStyle Hidden -ExecutionPolicy Bypass -File `"$launchScript`" -Mode native -Action scheduler -Env $LocoEnv -EnvFile `"$EnvFile`""
    $action = New-ScheduledTaskAction -Execute $shellExe -Argument $argStr -WorkingDirectory $RepoRoot
    $isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
    $trigger = if ($isAdmin) { New-ScheduledTaskTrigger -AtStartup } else { New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME }
    $settings = New-ScheduledTaskSettingsSet -MultipleInstances IgnoreNew -RestartCount 3 -RestartInterval (New-TimeSpan -Minutes 5) -ExecutionTimeLimit ([TimeSpan]::Zero) -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries
    Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger -Settings $settings -Description 'auto_backup_pgsql_to_ftp daily PostgreSQL to FTP scheduler' -Force | Out-Null
    Start-ScheduledTask -TaskName $TaskName
    Write-Info "Registered and started Scheduled Task '$TaskName'."
}

if ($UninstallService) {
    Unregister-BackupTask
    exit 0
}

Initialize-EnvFile $EnvFile
Import-EnvFile $EnvFile
$LocoEnv = if (-not [string]::IsNullOrWhiteSpace($Env)) { $Env } elseif (-not [string]::IsNullOrWhiteSpace($env:LOCO_ENV)) { $env:LOCO_ENV } else { 'development' }
[Environment]::SetEnvironmentVariable('LOCO_ENV', $LocoEnv, 'Process')

if ($Mode -eq 'docker') {
    $dockerCmd = Get-Command 'docker' -ErrorAction SilentlyContinue
    if (-not $dockerCmd) {
        if ($InstallDeps) {
            Install-WingetPkg 'Docker.DockerDesktop'
            throw 'Docker Desktop installed. Launch Docker Desktop, wait until ready, then re-run install.ps1.'
        }
        throw 'docker not found. Install Docker Desktop (or pass -InstallDeps).'
    }
    Invoke-Checked 'docker info' { & docker info | Out-Null }
    Invoke-Compose @('config', '--quiet')
    Invoke-Compose @('build')
    Invoke-Compose @('up', '-d', '--wait', 'postgres', 'ftp')
    Invoke-Compose @('run', '--rm', 'migrate')
    Invoke-Compose @('run', '--rm', '--no-deps', 'scheduler', 'doctor', '--environment', 'production')
    Invoke-Compose @('run', '--rm', '--no-deps', 'scheduler', 'scheduler', '--list')
    Invoke-Compose @('run', '--rm', '--no-deps', 'scheduler', 'task')
    Write-Info 'Docker installation complete.'
    if ($Launch) {
        & (Join-Path $RepoRoot 'launch.ps1') -Mode docker -Action all -EnvFile $EnvFile
        exit 0
    }
    exit 0
}

# Native mode
if ($InstallDeps) {
    if (-not (Test-RustVersion194)) {
        if (Get-Command 'rustup' -ErrorAction SilentlyContinue) {
            Invoke-Checked 'rustup update stable' { & rustup update stable }
        } else {
            Install-WingetPkg 'Rustlang.Rustup'
        }
    }
    if (-not (Find-PgDump)) {
        Install-WingetPkg 'PostgreSQL.PostgreSQL.18'
    }
}
if (-not (Test-RustVersion194)) { throw 'Rust >= 1.94.0 required. Install/update via rustup or pass -InstallDeps.' }
if (-not (Get-Command 'cargo' -ErrorAction SilentlyContinue)) { throw 'cargo not found.' }
$pgDumpAll = Find-PgDump
if (-not $pgDumpAll) { throw 'pg_dumpall not found on PATH or under C:\Program Files\PostgreSQL\*\bin. Install PostgreSQL client tools or pass -InstallDeps.' }
[Environment]::SetEnvironmentVariable('PG_DUMPALL_PATH', $pgDumpAll, 'Process')

$workDir = if ([string]::IsNullOrWhiteSpace($env:BACKUP_WORK_DIR) -or $env:BACKUP_WORK_DIR -eq '/tmp') { Get-SafeWorkDir } else { $env:BACKUP_WORK_DIR }
[Environment]::SetEnvironmentVariable('BACKUP_WORK_DIR', $workDir, 'Process')
New-Item -ItemType Directory -Path $workDir -Force | Out-Null

if ($LocoEnv -eq 'development' -and ([string]::IsNullOrWhiteSpace($env:DATABASE_URL) -or $env:DATABASE_URL -match '(localhost|127\.0\.0\.1):55433')) {
    if (Test-DockerDaemon) {
        Write-Info 'Ensuring local Compose postgres and ftp dependencies are healthy...'
        Invoke-Compose @('up', '-d', '--wait', 'postgres', 'ftp')
    }
}

$frontendPkg = Join-Path $RepoRoot 'frontend\package.json'
if (Test-Path $frontendPkg) {
    if (-not (Get-Command 'node' -ErrorAction SilentlyContinue) -or -not (Get-Command 'npm' -ErrorAction SilentlyContinue)) {
        throw 'node and npm are required to build frontend/dist.'
    }
    Write-Info 'Building Vue.js dashboard frontend (frontend/dist)...'
    Push-Location (Join-Path $RepoRoot 'frontend')
    try {
        if (Test-Path 'package-lock.json') {
            Invoke-Checked 'npm ci' { & npm ci --silent }
        } else {
            Invoke-Checked 'npm install' { & npm install --silent }
        }
        Invoke-Checked 'npm run build' { & npm run build }
    } finally {
        Pop-Location
    }
}

Push-Location $RepoRoot
try {
    Invoke-Checked 'cargo build --release --locked' { & cargo build --release --locked }
} finally {
    Pop-Location
}
if (-not (Test-Path $AppBin)) { throw "Expected release binary missing at $AppBin" }

if ($LocoEnv -eq 'production') {
    Invoke-Checked 'production doctor' { & $AppBin --environment production doctor }
}
Invoke-Checked 'db migrate' { & $AppBin --environment $LocoEnv db migrate }
Invoke-Checked 'db status' { & $AppBin --environment $LocoEnv db status }
Invoke-Checked 'scheduler --list' { & $AppBin --environment $LocoEnv scheduler --list }
Invoke-Checked 'task list' { & $AppBin --environment $LocoEnv task }

if ($InstallService) {
    Register-BackupTask $LocoEnv
} elseif ($Launch) {
    & (Join-Path $RepoRoot 'launch.ps1') -Mode native -Action all -Env $LocoEnv -EnvFile $EnvFile
    exit 0
}
Write-Info 'Native installation complete.'
