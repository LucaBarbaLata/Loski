<#
.SYNOPSIS
    Installs Loski on Windows.

.DESCRIPTION
    In PowerShell:

        irm https://raw.githubusercontent.com/LucaBarbaLata/Loski/main/scripts/install.ps1 | iex

    It puts Loski's files in a folder named Loski in your user folder and
    starts it, which opens the setup page. It needs Docker Desktop, but no
    administrator rights and no git, and changes nothing outside that folder.
    For another folder, set it first:

        $env:LOSKI_DIR = 'D:\Loski'

    Running it again brings the files up to date; your keys, history and
    settings stay as they are. ".\loski update" runs it with -Update, which
    does only that.
#>
param([switch]$Update)

# In a block of its own, so nothing stays behind in the window it's pasted in.
& {
    param([bool]$Update)

    $Archive = 'https://github.com/LucaBarbaLata/Loski/archive/refs/heads/main.zip'
    $DockerDesktop = Join-Path $env:ProgramFiles 'Docker\Docker\Docker Desktop.exe'
    # Says that this script made the folder, so it may replace files in it.
    $Marker = '.installed'

    function Write-Step([string]$Text) { Write-Host "> $Text" -ForegroundColor Yellow }
    function Write-Done([string]$Text) { Write-Host "  $Text" -ForegroundColor Green }
    function Write-Problem([string]$Text) { Write-Host "  $Text" -ForegroundColor Red }

    # The folder of a Loski that's on this computer already, or ''.
    function Get-OtherLoski {
        if (-not (Get-Command docker -ErrorAction SilentlyContinue)) { return '' }
        # Docker writes UTF-8, and a folder's name may not be plain English.
        $encoding = [Console]::OutputEncoding
        try {
            [Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
            $labels = docker inspect -f '{{json .Config.Labels}}' loski 2>$null
        }
        finally { [Console]::OutputEncoding = $encoding }
        if ($LASTEXITCODE -ne 0 -or -not $labels) { return '' }
        $from = ($labels | ConvertFrom-Json).'com.docker.compose.project.working_dir'
        if ($from) { return "$from" }
        return 'a container named loski'
    }

    # Downloads Loski's files into $Folder, over the ones from last time.
    # .env and data aren't among them, so they stay.
    function Get-Files([string]$Folder) {
        $temp = Join-Path ([IO.Path]::GetTempPath()) "loski-install-$([Guid]::NewGuid().ToString('N'))"
        # The progress bar makes the download many times slower.
        $ProgressPreference = 'SilentlyContinue'
        try {
            New-Item -ItemType Directory -Path $temp -ErrorAction Stop | Out-Null
            # Older Windows 10 doesn't offer this by itself, and GitHub needs it.
            [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
            $zip = Join-Path $temp 'loski.zip'
            Invoke-WebRequest -Uri $Archive -OutFile $zip -UseBasicParsing -ErrorAction Stop
            Expand-Archive -LiteralPath $zip -DestinationPath (Join-Path $temp 'files') -ErrorAction Stop
            # GitHub puts everything in one folder, named after the branch.
            $files = Get-ChildItem -LiteralPath (Join-Path $temp 'files') -Directory | Select-Object -First 1
            if (-not $files -or -not (Test-Path -LiteralPath (Join-Path $files.FullName 'docker-compose.yml'))) {
                throw "The download doesn't look like Loski."
            }
            New-Item -ItemType Directory -Path $Folder -Force -ErrorAction Stop | Out-Null
            Get-ChildItem -LiteralPath $files.FullName -Force |
                Copy-Item -Destination $Folder -Recurse -Force -ErrorAction Stop
            Set-Content -LiteralPath (Join-Path $Folder $Marker) -Encoding ascii -ErrorAction Stop -Value @(
                'Made by scripts/install.ps1. "loski update" sees this file and brings'
                "Loski's own files up to date too. Delete it to keep your changes to them."
            )
            return $true
        }
        catch {
            Write-Problem "Couldn't get Loski's files: $($_.Exception.Message)"
            return $false
        }
        finally {
            Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue
        }
    }

    if ($Update) {
        if (-not (Get-Files (Split-Path -Parent $PSScriptRoot))) { exit 1 }
        exit 0
    }

    $folder = if ($env:LOSKI_DIR) { $env:LOSKI_DIR } else { Join-Path $HOME 'Loski' }
    $folder = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($folder).TrimEnd('\')

    if (-not (Get-Command docker -ErrorAction SilentlyContinue) -and -not (Test-Path -LiteralPath $DockerDesktop)) {
        Write-Problem 'Loski runs in Docker Desktop, which is not on this computer yet.'
        Write-Problem 'Get it from https://www.docker.com/products/docker-desktop/ and open it once.'
        Write-Problem 'Then run this again.'
        return
    }

    $other = Get-OtherLoski
    if ($other -and $other -ne $folder) {
        Write-Problem "Loski is on this computer already: $other"
        Write-Problem 'Go to that folder and run: .\loski start   (or: .\loski update)'
        return
    }

    if (Test-Path -LiteralPath (Join-Path $folder '.git')) {
        Write-Problem "$folder is a git clone, so it updates itself. Run there: .\loski update"
        return
    }
    $again = Test-Path -LiteralPath (Join-Path $folder $Marker)
    if (-not $again -and (Test-Path -LiteralPath $folder) -and (Get-ChildItem -LiteralPath $folder -Force | Select-Object -First 1)) {
        Write-Problem "There's something in $folder already, so nothing was touched."
        Write-Problem 'Pick another folder, then run this again, like: $env:LOSKI_DIR = ''D:\Loski'''
        return
    }

    if ($again) { Write-Step "Bringing the files in $folder up to date" }
    else { Write-Step "Putting Loski in $folder" }
    if (-not (Get-Files $folder)) { return }
    Write-Done 'Done'

    & (Join-Path $folder 'loski.cmd') start
    Write-Step 'From now on, Loski answers to these:'
    Write-Host "    cd `"$folder`""
    Write-Host '    .\loski start      also stop, update, logs, status and backup'
} $Update.IsPresent
