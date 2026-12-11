#Requires -Version 5.1
[CmdletBinding()]
param(
    [ValidateSet('docker', 'native')]
    [string]$Mode = 'docker',
    [ValidateSet('scheduler', 'web', 'all', 'backup-now', 'backup-scheduled', 'status', 'doctor', 'stop')]
    [string]$Action = 'scheduler',
    [ValidateSet('', 'development', 'production')]
    [string]$Env = '',
    [string]$EnvFile = '',
    [Nullable[int]]$Limit = $null,
    [Nullable[int]]$MaxAgeHours = $null,
    [switch]$Foreground,
    [switch]$PurgeVolumes
)

$ErrorActionPreference = 'Stop'
$RepoRoot = $PSScriptRoot
if ([string]::IsNullOrWhiteSpace($EnvFile)) {
    $EnvFile = Join-Path $RepoRoot '.env'
}
$AppBin = Join-Path $RepoRoot 'target\release\auto_backup_pgsql_to_ftp-cli.exe'
$TaskName = 'AutoBackupPgsqlToFtp'

function Write-Info([string]$Msg) { Write-Host "[launch] $Msg" }
function Write-WarnMsg([string]$Msg) { Write-Warning "[launch] $Msg" }

function Invoke-Checked {
    param([string]$Label, [scriptblock]$ActionBlock)
    $global:LASTEXITCODE = 0
    & $ActionBlock
    if ($LASTEXITCODE -ne 0) {
        throw "$Label failed with exit code $LASTEXITCODE"
    }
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

function Get-SafeWorkDir {
    $base = $env:TEMP
    if ([string]::IsNullOrWhiteSpace($base) -or $base.Contains("'")) {
        return (Join-Path $RepoRoot '.tmp')
    }
    return (Join-Path $base 'auto_backup_pgsql_to_ftp')
}

function Invoke-Compose {
    param([string[]]$ComposeArgs)
    if (Test-Path $EnvFile) {
        Invoke-Checked "docker compose $($ComposeArgs -join ' ')" { & docker compose --project-directory $RepoRoot --env-file $EnvFile @ComposeArgs }
    } else {
        Invoke-Checked "docker compose $($ComposeArgs -join ' ')" { & docker compose --project-directory $RepoRoot @ComposeArgs }
    }
}

function Test-ContainerRunning([string]$ServiceName) {
    $prev = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $global:LASTEXITCODE = 0
    $services = if (Test-Path $EnvFile) {
        & docker compose --project-directory $RepoRoot --env-file $EnvFile ps --status running --services 2>$null
    } else {
        & docker compose --project-directory $RepoRoot ps --status running --services 2>$null
    }
    $ok = ($LASTEXITCODE -eq 0) -and ($services -contains $ServiceName)
    $ErrorActionPreference = $prev
    return $ok
}

function Invoke-DockerCli([string[]]$CliArgs) {
    if (Test-ContainerRunning 'scheduler') {
        Invoke-Compose (@('exec', '-T', 'scheduler', '/app/auto_backup_pgsql_to_ftp-cli') + $CliArgs)
    } else {
        Invoke-Compose @('up', '-d', '--wait', 'postgres', 'ftp')
        Invoke-Compose (@('run', '--rm', '--no-deps', 'scheduler') + $CliArgs)
    }
}

function Get-StatusArgs {
    $argsList = @('task', 'backup_status')
    if ($null -ne $Limit) { $argsList += "limit:$Limit" }
    if ($null -ne $MaxAgeHours) { $argsList += "max_age_hours:$MaxAgeHours" }
    return $argsList
}

Import-EnvFile $EnvFile
$LocoEnv = if (-not [string]::IsNullOrWhiteSpace($Env)) { $Env } elseif (-not [string]::IsNullOrWhiteSpace($env:LOCO_ENV)) { $env:LOCO_ENV } else { 'development' }
[Environment]::SetEnvironmentVariable('LOCO_ENV', $LocoEnv, 'Process')

if ($Mode -eq 'docker') {
    if (-not (Get-Command 'docker' -ErrorAction SilentlyContinue)) { throw 'docker not found.' }
    Invoke-Checked 'docker info' { & docker info | Out-Null }

    switch ($Action) {
        'scheduler' {
            Invoke-Compose @('up', '-d', 'postgres', 'ftp', 'migrate', 'scheduler')
            if (-not (Test-ContainerRunning 'scheduler')) {
                throw "scheduler container is not running (check 'docker compose logs scheduler')"
            }
            Invoke-Compose @('exec', '-T', 'scheduler', '/app/auto_backup_pgsql_to_ftp-cli', 'scheduler', '--list')
            Write-Info 'Containerized scheduler is running.'
            if ($Foreground) { Invoke-Compose @('logs', '-f', 'scheduler') }
        }
        'web' {
            Invoke-Compose @('up', '-d', 'postgres', 'ftp', 'migrate', 'web')
            if (-not (Test-ContainerRunning 'web')) {
                throw "web container is not running (check 'docker compose logs web')"
            }
            $portStr = if ([string]::IsNullOrWhiteSpace($env:PORT)) { '5150' } else { $env:PORT }
            Write-Info "Vue dashboard GUI running at http://127.0.0.1:$portStr"
            if ($Foreground) { Invoke-Compose @('logs', '-f', 'web') }
        }
        'all' {
            Invoke-Compose @('up', '-d')
            if (-not (Test-ContainerRunning 'scheduler')) { throw 'scheduler container is not running' }
            if (-not (Test-ContainerRunning 'web')) { throw 'web container is not running' }
            Invoke-Compose @('exec', '-T', 'scheduler', '/app/auto_backup_pgsql_to_ftp-cli', 'scheduler', '--list')
            $portStr = if ([string]::IsNullOrWhiteSpace($env:PORT)) { '5150' } else { $env:PORT }
            Write-Info "Containerized scheduler + Vue dashboard GUI running at http://127.0.0.1:$portStr"
            if ($Foreground) { Invoke-Compose @('logs', '-f', 'scheduler', 'web') }
        }
        'backup-now' { Invoke-DockerCli @('task', 'backup_postgres', 'trigger:manual') }
        'backup-scheduled' { Invoke-DockerCli @('task', 'backup_postgres', 'trigger:scheduled') }
        'status' { Invoke-DockerCli (Get-StatusArgs) }
        'doctor' { Invoke-DockerCli @('doctor', '--environment', 'production') }
        'stop' {
            if ($PurgeVolumes) { Invoke-Compose @('down', '-v') } else { Invoke-Compose @('down') }
        }
    }
    exit 0
}

# Native mode
if ($Action -eq 'stop') {
    $task = Get-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
    if ($task) {
        Stop-ScheduledTask -TaskName $TaskName -ErrorAction SilentlyContinue
        Write-Info "Stopped Scheduled Task '$TaskName'."
    } else {
        Write-Info "Scheduled Task '$TaskName' not found; stop any foreground scheduler process with Ctrl+C."
    }
    exit 0
}

if ([string]::IsNullOrWhiteSpace($env:BACKUP_WORK_DIR) -or $env:BACKUP_WORK_DIR -eq '/tmp') {
    $safeDir = Get-SafeWorkDir
    [Environment]::SetEnvironmentVariable('BACKUP_WORK_DIR', $safeDir, 'Process')
    New-Item -ItemType Directory -Path $safeDir -Force | Out-Null
}
if (-not (Test-Path $AppBin)) {
    throw "Release binary not found at $AppBin. Run install.ps1 -Mode native first."
}

switch ($Action) {
    'scheduler' {
        Invoke-Checked 'scheduler --list' { & $AppBin --environment $LocoEnv scheduler --list }
        Write-Info "Starting native scheduler (LOCO_ENV=$LocoEnv)..."
        Invoke-Checked 'scheduler' { & $AppBin --environment $LocoEnv scheduler }
    }
    'web' {
        $distIdx = Join-Path $RepoRoot 'frontend\dist\index.html'
        if (-not (Test-Path $distIdx)) { throw 'frontend/dist/index.html missing. Run install.ps1 -Mode native first.' }
        Write-Info "Starting native Vue dashboard server (LOCO_ENV=$LocoEnv)..."
        Invoke-Checked 'web' { & $AppBin --environment $LocoEnv start }
    }
    'all' {
        $distIdx = Join-Path $RepoRoot 'frontend\dist\index.html'
        if (-not (Test-Path $distIdx)) { throw 'frontend/dist/index.html missing. Run install.ps1 -Mode native first.' }
        Invoke-Checked 'scheduler --list' { & $AppBin --environment $LocoEnv scheduler --list }
        Write-Info "Starting native Vue dashboard + scheduler (LOCO_ENV=$LocoEnv)..."
        Invoke-Checked 'start --all' { & $AppBin --environment $LocoEnv start --all }
    }
    'backup-now' {
        Invoke-Checked 'backup-now' { & $AppBin --environment $LocoEnv task backup_postgres trigger:manual }
    }
    'backup-scheduled' {
        Invoke-Checked 'backup-scheduled' { & $AppBin --environment $LocoEnv task backup_postgres trigger:scheduled }
    }
    'status' {
        $sArgs = Get-StatusArgs
        Invoke-Checked 'status' { & $AppBin --environment $LocoEnv @sArgs }
    }
    'doctor' {
        Invoke-Checked 'doctor' { & $AppBin --environment $LocoEnv doctor }
    }
}
