# JackCraft WIP updater. Run in Windows PowerShell 5.1 or later.
param([string]$InstallDir = 'C:\Editing\JackCraft')
& {
    $ErrorActionPreference = 'Stop'
    $repo = 'jaksack/filmcraft-custom'
    $temp = Join-Path $env:TEMP ('JackCraft-' + [guid]::NewGuid())
    $dest = [IO.Path]::GetFullPath($InstallDir)
    $backup = $null
    $replacing = $false
    $hostBackedUp = $false
    $hadHost = $false
    $files = @('filmcraft.exe','filmcraft-cli.exe')
    try {
        if (!(Test-Path -LiteralPath (Join-Path $dest 'filmcraft.exe') -PathType Leaf)) {
            throw "JackCraft executable not found in $dest. No files changed."
        }
        if (Get-Process filmcraft,filmcraft-cli,UfcHudHost -ErrorAction SilentlyContinue) {
            throw 'Close JackCraft, FilmCraft and the UFC HUD Studio window before updating.'
        }
        if (!(Get-Command gh -ErrorAction SilentlyContinue)) {
            winget install --id GitHub.cli -e --source winget
            if ($LASTEXITCODE -ne 0) { throw 'GitHub CLI installation failed.' }
            $env:Path = [Environment]::GetEnvironmentVariable('Path','Machine') + ';' +
                        [Environment]::GetEnvironmentVariable('Path','User')
            $ghDir = Join-Path $env:ProgramFiles 'GitHub CLI'
            if (Test-Path -LiteralPath (Join-Path $ghDir 'gh.exe')) { $env:Path += ';' + $ghDir }
            if (!(Get-Command gh -ErrorAction SilentlyContinue)) { throw 'GitHub CLI installed. Open a fresh PowerShell window and rerun.' }
        }
        gh auth status --hostname github.com
        if ($LASTEXITCODE -ne 0) {
            gh auth login --hostname github.com --git-protocol https --web
            if ($LASTEXITCODE -ne 0) { throw 'GitHub authentication failed.' }
        }
        $sha = (gh api "repos/$repo/git/ref/heads/wip" --jq '.object.sha')
        if ($LASTEXITCODE -ne 0 -or $sha -notmatch '^[0-9a-f]{40}$') { throw 'Cannot determine current WIP commit.' }
        $response = gh api "repos/$repo/actions/runs?branch=wip&head_sha=$sha"
        if ($LASTEXITCODE -ne 0) { throw 'Cannot check current WIP build.' }
        $run = ($response | ConvertFrom-Json).workflow_runs |
            Where-Object { $_.name -eq 'Custom Windows WIP' -and $_.head_sha -eq $sha } |
            Select-Object -First 1
        if (!$run) { throw 'No build is registered for the latest commit yet. Existing installation unchanged.' }
        if ($run.status -ne 'completed' -or $run.conclusion -ne 'success') {
            throw "Latest build not ready: $($run.status) $($run.conclusion). Existing installation unchanged."
        }
        $installed = Join-Path $dest 'JackCraft-installed-commit.txt'
        if ((Test-Path -LiteralPath $installed) -and ((Get-Content -LiteralPath $installed -Raw).Trim() -eq $sha) -and
            (Test-Path -LiteralPath (Join-Path $dest 'UfcHudHost\UfcHudHost.exe'))) {
            Write-Host 'JackCraft is already on the latest WIP build.' -ForegroundColor Green
            Start-Process -FilePath (Join-Path $dest 'filmcraft.exe') -WorkingDirectory $dest
            return
        }
        New-Item -ItemType Directory -Path $temp | Out-Null
        gh run download $run.id -R $repo -n 'filmcraft-custom-windows-wip' -D $temp
        if ($LASTEXITCODE -ne 0) { throw 'Update download failed.' }
        foreach ($file in ($files + @('UfcHudHost\UfcHudHost.exe','UfcHudHost\Microsoft.Web.WebView2.Core.dll','BASELINE.txt'))) {
            if (!(Test-Path -LiteralPath (Join-Path $temp $file) -PathType Leaf)) { throw "Incomplete update: $file" }
        }
        if (!(Select-String -LiteralPath (Join-Path $temp 'BASELINE.txt') -SimpleMatch $sha)) { throw 'Build commit does not match.' }
        & (Join-Path $temp 'filmcraft-cli.exe') --version
        if ($LASTEXITCODE -ne 0) { throw 'CLI verification failed.' }
        $test = Start-Process -FilePath (Join-Path $temp 'UfcHudHost\UfcHudHost.exe') -ArgumentList '--self-test' -Wait -PassThru
        if ($test.ExitCode -ne 0) { throw 'HUD host verification failed.' }
        if (Get-Process filmcraft,filmcraft-cli,UfcHudHost -ErrorAction SilentlyContinue) { throw 'Close JackCraft before applying update.' }
        $backup = Join-Path $dest ('Backups\' + (Get-Date -Format 'yyyyMMdd-HHmmss') + '-' + [guid]::NewGuid().ToString('N').Substring(0,8))
        New-Item -ItemType Directory -Path $backup -Force | Out-Null
        foreach ($file in $files) {
            $old = Join-Path $dest $file
            if (Test-Path -LiteralPath $old) { Copy-Item -LiteralPath $old -Destination $backup }
        }
        if (Test-Path -LiteralPath $installed) { Copy-Item -LiteralPath $installed -Destination $backup }
        $oldHost = Join-Path $dest 'UfcHudHost'
        $hadHost = Test-Path -LiteralPath $oldHost
        $replacing = $true
        if ($hadHost) {
            Move-Item -LiteralPath $oldHost -Destination (Join-Path $backup 'UfcHudHost')
            $hostBackedUp = $true
        }
        foreach ($file in $files) { Copy-Item -LiteralPath (Join-Path $temp $file) -Destination (Join-Path $dest $file) -Force }
        Copy-Item -LiteralPath (Join-Path $temp 'UfcHudHost') -Destination $oldHost -Recurse
        Set-Content -LiteralPath $installed -Value $sha -Encoding ASCII
        $replacing = $false
        Write-Host "JackCraft updated. Backup: $backup" -ForegroundColor Green
        Start-Process -FilePath (Join-Path $dest 'filmcraft.exe') -WorkingDirectory $dest
    }
    catch {
        $message = $_.Exception.Message
        if ($replacing -and $backup) {
            try {
                foreach ($file in $files) {
                    $old = Join-Path $backup $file
                    $target = Join-Path $dest $file
                    if (Test-Path -LiteralPath $old) { Copy-Item -LiteralPath $old -Destination $target -Force }
                    elseif (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force }
                }
                $targetHost = Join-Path $dest 'UfcHudHost'
                if ($hostBackedUp -or !$hadHost) {
                    if (Test-Path -LiteralPath $targetHost) { Remove-Item -LiteralPath $targetHost -Recurse -Force }
                    if ($hostBackedUp) { Move-Item -LiteralPath (Join-Path $backup 'UfcHudHost') -Destination $targetHost }
                }
                $mark = Join-Path $backup 'JackCraft-installed-commit.txt'
                if (Test-Path -LiteralPath $mark) { Copy-Item -LiteralPath $mark -Destination $installed -Force }
                elseif (Test-Path -LiteralPath $installed) { Remove-Item -LiteralPath $installed -Force }
                Write-Host 'Previous executables restored.' -ForegroundColor Yellow
            } catch { Write-Host "Rollback failed. Backup is at $backup. $_" -ForegroundColor Red }
        }
        Write-Host "Update stopped: $message" -ForegroundColor Red
    }
    finally {
        if (Test-Path -LiteralPath $temp) { Remove-Item -LiteralPath $temp -Recurse -Force -ErrorAction SilentlyContinue }
    }
}
