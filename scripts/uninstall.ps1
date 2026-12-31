# What stays if the options can't be read.
$global:LASTEXITCODE = 2
# In a module of its own, so that a session that this is piped into keeps none of its settings, functions and variables.
. (New-Module {}) {
    [CmdletBinding()]
    param(
        [switch] $DeleteData,
        [Parameter(ValueFromRemainingArguments)] [string[]] $Unknown
    )

    if ($Unknown) {
        $Host.UI.WriteErrorLine("error: there is no option $Unknown")
        return
    }

    Set-StrictMode -Version 3.0
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $false

    $names = 'lustrumd.exe', 'lustrum.exe', 'lustrum-app.exe'
    $releases = 'https://github.com/DrBarnabus/lustrum/releases'
    $isChanging = $false
    $hasTriedSkill = $false
    $hasProblem = $false
    $hasSucceeded = $false
    $staging = ''
    $separateCopy = [string] $env:LUSTRUM_HOME
    # The first line of the AGENTS.md that lustrumd writes. A file of that name without it is somebody else's.
    $guideLine = '<!-- Lustrum writes this file at every start, so changes to it are lost. -->'

    function Write-Problem([string] $Message) {
        $Host.UI.WriteErrorLine($Message)
    }

    # With `Stop`, Windows PowerShell takes any text on standard error for a failure if that is redirected.
    function Invoke-Native([string] $Program, [string[]] $Arguments) {
        $ErrorActionPreference = 'Continue'
        & $Program $Arguments
    }

    # Anything else with these names belongs to somebody else, and is never moved or deleted.
    function Get-Version([string] $Program) {
        $ErrorActionPreference = 'Continue'
        try {
            $text = & $Program --version 2>$null | Out-String
            $name = [IO.Path]::GetFileNameWithoutExtension($Program)
            $found = [regex]::Match($text.Trim(), "^$name (\d+\.\d+\.\d+)([-+]\S+)?$")
            if ($LASTEXITCODE -eq 0 -and $found.Success) { return $found.Groups[1].Value + $found.Groups[2].Value }
        } catch { }
        return ''
    }

    # Empty if it can't be understood, or can't be one that Lustrum chose, whose folders are all named after it.
    function Get-SavedFolder([string] $Name) {
        $text = [IO.File]::ReadAllText("$state\folders.toml")
        $found = [regex]::Match($text, "(?m)^$Name = ('''|`"`"`"|'|`")(.*)\1\r?$")
        $folder = $found.Groups[2].Value
        if (-not $folder -or ($found.Groups[1].Value -eq '"' -and $folder.Contains('\'))) { return '' }
        if (-not [IO.Path]::IsPathRooted($folder)) { $folder = "$userFolder\$folder" }
        $folder = $folder.Replace('/', '\')
        if ("$folder\".Contains('\..\') -or -not $folder.EndsWith('\lustrum')) { return '' }
        return $folder
    }

    # The unexpanded value, because the system's own answer leads to the real Start menu whatever the home folder is.
    function Get-StartMenu {
        $key = Get-Item 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Explorer\User Shell Folders' -ErrorAction Ignore
        $folder = if ($key) { [string] $key.GetValue('Programs', '', 'DoNotExpandEnvironmentNames') } else { '' }
        if ($folder -like '%USERPROFILE%*') { $folder = $userFolder + $folder.Substring(13) }
        if ($folder -and -not $folder.Contains('%') -and [IO.Directory]::Exists($folder)) { return $folder }
        return "$userFolder\AppData\Roaming\Microsoft\Windows\Start Menu\Programs"
    }

    # Also a link that leads nowhere.
    function Test-HasEntry {
        return $null -ne (Get-Item -LiteralPath $entry -Force -ErrorAction Ignore)
    }

    # Some of the text in a shortcut has two bytes for each character.
    function Test-IsOwnEntry {
        if (-not [IO.File]::Exists($entry)) { return $false }
        if ((Get-Item -LiteralPath $entry -Force).LinkType -eq 'SymbolicLink') { return $false }
        $text = [Text.Encoding]::GetEncoding('iso-8859-1').GetString([IO.File]::ReadAllBytes($entry))
        return $text.Replace("`0", '').Contains('\.local\bin\lustrum-app.exe')
    }

    # A virus scanner or a client can hold a program for a moment.
    function Move-Program([string] $From, [string] $To) {
        foreach ($try in 1..20) {
            try {
                [IO.File]::Move($From, $To)
                return $true
            } catch {
                [Threading.Thread]::Sleep(500)
            }
        }
        return $false
    }

    function Update-Marker {
        [IO.File]::WriteAllText($marker, 'upgrading')
    }

    function Assert-IsLustrum {
        foreach ($name in $names) {
            $file = "$programs\$name"
            if ((Test-Path -LiteralPath $file) -and -not (Get-Version $file)) {
                throw "$file doesn't answer as Lustrum's own does, so it may be something else. Move it away first."
            }
        }
    }

    # An installation or a removal that was cut off can have left the programs in its own folder.
    function Restore-Programs {
        if (-not [IO.Directory]::Exists($programs)) { return }
        foreach ($name in $names) {
            foreach ($folder in [IO.Directory]::GetDirectories($programs, '.lustrum-??????')) {
                foreach ($file in "$folder\$name", "$folder\old\$name", "$folder\new\$name") {
                    if ([IO.File]::Exists("$programs\$name") -or -not (Get-Version $file)) { continue }
                    if (-not (Move-Program $file "$programs\$name")) { throw "$file can't be moved." }
                }
            }
        }
    }

    function Write-LoginStart {
        $run = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
        $key = Get-Item -LiteralPath $run -ErrorAction Ignore
        if ($key -and [string] $key.GetValue('Lustrum') -like '*lustrumd*') {
            $script:hasProblem = $true
            Write-Problem ('Lustrum is still set to start when you log in, and its programs, which could change that, ' +
                'are gone.')
            Write-Problem "To remove it yourself, run: Remove-ItemProperty '$run' Lustrum"
        }
    }

    # `&` would read the output in the code page of the machine, and Windows PowerShell breaks quotes in arguments.
    function Invoke-Lustrum([string[]] $Arguments) {
        $quoted = $Arguments | ForEach-Object { '"' + ($_ -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"' }
        $start = New-Object Diagnostics.ProcessStartInfo $lustrum, ($quoted -join ' ')
        $start.UseShellExecute = $false
        $start.RedirectStandardOutput = $true
        $start.StandardOutputEncoding = [Text.Encoding]::UTF8
        $start.RedirectStandardError = $true
        $start.StandardErrorEncoding = [Text.Encoding]::UTF8
        $process = [Diagnostics.Process]::Start($start)
        # Both at once, because it waits as long as one of them is full.
        $problem = $process.StandardError.ReadToEndAsync()
        $output = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        return @{ Output = $output.TrimEnd(); Problem = $problem.Result.TrimEnd(); Succeeded = $process.ExitCode -eq 0 }
    }

    # Older versions have no skill.
    function Test-HasSkillCommand {
        $ErrorActionPreference = 'Continue'
        $null = & $lustrum skill --help 2>&1
        return $LASTEXITCODE -eq 0
    }

    # It needs the service, so this comes before that is stopped.
    function Remove-Skill {
        if (-not (Test-HasSkillCommand)) { return }
        # Without it, Lustrum has no data, and the service would make some.
        if (-not [IO.File]::Exists("$state\folders.toml")) { return }
        $script:hasTriedSkill = $true
        Write-Host 'Removing the agent skill from every source. One that is out of reach can take half a minute.'
        $run = Invoke-Lustrum 'skill', 'uninstall'
        if ($run.Output) { Write-Host $run.Output }
        if ($run.Problem) { Write-Problem $run.Problem }
        if (-not $run.Succeeded) {
            Write-Host ('The agent skill couldn''t be removed everywhere, for the reason above. What is left is in ' +
                'skills/lustrum in the source''s folder, so delete it yourself if you don''t want it.')
        }
    }

    function New-Staging {
        $script:staging = "$programs\.lustrum-" + [IO.Path]::GetRandomFileName().Substring(0, 6)
        [void] [IO.Directory]::CreateDirectory($staging)
    }

    function Uninstall-Programs {
        Assert-IsLustrum
        Restore-Programs
        # Older versions have no app.
        $hasApp = [IO.File]::Exists("$programs\lustrum-app.exe")
        $missing = @('lustrumd.exe', 'lustrum.exe' | Where-Object { -not [IO.File]::Exists("$programs\$_") })
        if ($missing.Count -eq 2) {
            if ($hasApp) {
                New-Staging
                if (-not (Move-Program "$programs\lustrum-app.exe" "$staging\lustrum-app.exe")) {
                    throw "$programs\lustrum-app.exe can't be removed. Close whatever uses it, and run this again."
                }
                Write-Host "Removed lustrum-app from $programs. The other programs weren't there any more."
            } else {
                Write-Host "Lustrum isn't installed in $programs."
            }
            Write-LoginStart
            return
        }
        if ($missing.Count -gt 0) {
            throw "$programs\$($missing[0]) is missing, and removing Lustrum needs it. Install Lustrum again first."
        }
        # One that a run that was cut off has left would keep the service from starting.
        [IO.File]::Delete($marker)
        Remove-Skill
        New-Staging
        $script:isChanging = $true
        Update-Marker
        Invoke-Native "$programs\lustrum.exe" 'service', 'stop'
        if ($LASTEXITCODE -ne 0) { throw 'the service can''t be stopped.' }
        Update-Marker
        foreach ($name in $names) {
            if ($name -eq 'lustrum-app.exe' -and -not $hasApp) { continue }
            if (-not (Move-Program "$programs\$name" "$staging\$name")) {
                throw "$programs\$name can't be removed. Close whatever uses it, and run this again."
            }
        }
        # A client can have started another one just before the programs went away.
        Invoke-Native "$staging\lustrum.exe" 'service', 'stop' | Out-Null
        if ($LASTEXITCODE -ne 0) { throw 'the service can''t be stopped.' }
        Invoke-Native "$staging\lustrum.exe" 'service', 'disable'
        if ($LASTEXITCODE -ne 0) { throw 'Lustrum can''t be kept from starting when you log in.' }
        [IO.File]::Delete($marker)
        $script:isChanging = $false
        $removed = if ($hasApp) { 'lustrum, lustrumd and lustrum-app' } else { 'lustrum and lustrumd' }
        Write-Host "Removed $removed from $programs."
    }

    function Undo-Removal {
        $isWhole = $true
        foreach ($name in $names) {
            if ([IO.File]::Exists("$staging\$name")) {
                $isWhole = (Move-Program "$staging\$name" "$programs\$name") -and $isWhole
            }
        }
        $script:isChanging = $false
        [IO.File]::Delete($marker)
        if ($isWhole) {
            Write-Problem 'The programs weren''t removed.'
            Invoke-Native "$programs\lustrum.exe" 'service', 'start'
            if ($LASTEXITCODE -ne 0) { Write-Problem 'The service doesn''t run now.' }
            if ($hasTriedSkill) {
                Write-Problem "The agent skill may be gone already. To install it again, run: & `"$lustrum`" skill install"
            }
        } else {
            Write-Problem "The programs couldn't be put back in $programs. They are in $staging."
            $script:staging = ''
        }
    }

    function Remove-LauncherEntry {
        if (-not (Test-HasEntry)) { return }
        try {
            if (-not (Test-IsOwnEntry)) {
                Write-Host "$entry isn't Lustrum's, so it was kept."
                return
            }
            [IO.File]::Delete($entry)
            Write-Host "Removed $entry."
        } catch {
            $script:hasProblem = $true
            Write-Problem "$entry can't be deleted: $($_.Exception.Message) Delete it yourself."
        }
    }

    function Remove-Leftovers {
        if ([IO.Directory]::Exists($programs)) {
            foreach ($folder in [IO.Directory]::GetDirectories($programs, '.lustrum-??????')) {
                $isRemoved = $false
                foreach ($try in 1..10) {
                    try {
                        [IO.Directory]::Delete($folder, $true)
                        $isRemoved = $true
                        break
                    } catch {
                        Start-Sleep -Milliseconds 500
                    }
                }
                if (-not $isRemoved) {
                    $script:hasProblem = $true
                    Write-Problem "A program that was removed is still in use. Close it, and delete $folder"
                }
            }
            [IO.File]::Delete($marker)
        }
        $script:staging = ''
        if ([IO.Directory]::Exists($notices)) {
            foreach ($notice in 'LICENSE-APACHE', 'LICENSE-MIT', 'LICENSE-LITELLM', 'LICENSE-INTER',
                'THIRD-PARTY-NOTICES') {
                [IO.File]::Delete("$notices\$notice")
            }
            Remove-IfEmpty $notices
        }
    }

    function Remove-IfEmpty([string] $Folder) {
        if (-not [IO.Directory]::Exists($Folder)) { return }
        if ([IO.Directory]::GetFileSystemEntries($Folder).Length -eq 0) {
            [IO.Directory]::Delete($Folder)
        } else {
            Write-Host "$Folder holds something else, so it was kept."
        }
    }

    function Read-Consent([string] $Question) {
        if (-not [Environment]::UserInteractive -or [Console]::IsInputRedirected -or [Console]::IsOutputRedirected) {
            return $false
        }
        try { return (Read-Host "$Question [y/N]") -match '^\s*y' } catch { return $false }
    }

    function Remove-AgentGuide {
        $file = "$config\AGENTS.md"
        if (-not [IO.File]::Exists($file) -or (Get-Item -LiteralPath $file -Force).LinkType -eq 'SymbolicLink') { return }
        $reader = [IO.StreamReader]::new($file)
        try { $first = $reader.ReadLine() } finally { $reader.Dispose() }
        if ($first -ceq $guideLine) { Remove-Item -LiteralPath $file -Force }
    }

    function Remove-Data {
        if (@($state, $data, $config | Where-Object { $_ -and [IO.Directory]::Exists($_) }).Count -eq 0) {
            Write-Host 'There is no data of Lustrum.'
            return
        }
        $shown = @($config, $data) | ForEach-Object { if ($_) { $_ } else { 'unknown' } }
        Write-Host 'The data of Lustrum is in these folders:'
        Write-Host "  Configuration: $($shown[0])"
        Write-Host "  Database and logs: $($shown[1])"
        Write-Host "  State: $state"
        if ([IO.File]::Exists("$state\app-filter.json")) {
            Write-Host "  The filter that the app remembers: $state\app-filter.json"
        }
        if (-not $config -or -not $data) {
            if (-not $DeleteData) { return }
            throw "$state\folders.toml names a folder that can't be one of Lustrum's, so no data was deleted."
        }
        if (-not $DeleteData) {
            Write-Host 'Sessions that Claude Code has deleted since they were collected are only in this database.'
            if (-not (Read-Consent 'Delete the data for good?')) {
                Write-Host ('The data was kept. To delete it, run this script with -DeleteData, or this command: ' +
                    "& ([scriptblock]::Create((irm $releases/latest/download/uninstall.ps1))) -DeleteData")
                return
            }
        }

        # Names the files, because a folder with this name can also hold something else, such as a checkout of Lustrum.
        $log = '^(lustrumd|worker|lustrum-app)\.\d{4}-\d\d-\d\d\.log$'
        Remove-Matching $data '^(lustrum\.db(-(wal|shm|journal))?|analytics\.duckdb(\..*)?|data\.lock)$'
        $unfinished = '\.lustrum-[A-Za-z0-9]{6}\.new'
        Remove-Matching $config "^(config\.toml|$unfinished)$"
        Remove-AgentGuide
        foreach ($folder in "$data\logs", "$state\logs") {
            Remove-Matching $folder $log
            Remove-IfEmpty $folder
        }
        Remove-Matching $state "^(lustrumd\.(lock|pipe|pipe\.new|sock)|folders\.toml\.new|$unfinished)$"
        Remove-Matching $state '^app-(filter|window)\.json([A-Za-z0-9]{6})?$'
        # Last, because it names the other folders, and this may have to be run again.
        Remove-Matching $state '^folders\.toml$'
        foreach ($folder in $data, $config, $state) { Remove-IfEmpty $folder }
        Write-Host 'The data was deleted.'
    }

    function Remove-Matching([string] $Folder, [string] $Pattern) {
        if (-not [IO.Directory]::Exists($Folder)) { return }
        foreach ($item in Get-ChildItem -LiteralPath $Folder -Force) {
            if ($item.Name -match $Pattern) { Remove-Item -LiteralPath $item.FullName -Recurse -Force }
        }
    }

    try {
        if ($env:OS -ne 'Windows_NT') { throw 'this script is for Windows. Run uninstall.sh instead.' }
        $userFolder = [string] $env:USERPROFILE
        if (-not [IO.Path]::IsPathRooted($userFolder) -or -not [IO.Directory]::Exists($userFolder)) {
            throw "your home folder can't be found, because USERPROFILE is '$userFolder'."
        }
        $userFolder = $userFolder.TrimEnd('\')
        $programs = "$userFolder\.local\bin"
        $notices = "$userFolder\.local\share\doc\lustrum"
        $state = "$userFolder\.local\state\lustrum"
        $marker = "$programs\lustrumd.upgrading"
        $lustrum = "$programs\lustrum.exe"
        $entry = "$(Get-StartMenu)\Lustrum.lnk"
        $config = "$userFolder\.config\lustrum"
        $data = "$userFolder\.local\share\lustrum"
        if ([IO.File]::Exists("$state\folders.toml")) {
            $config = Get-SavedFolder 'config'
            $data = Get-SavedFolder 'data'
        }
        if ($separateCopy) {
            Write-Host 'LUSTRUM_HOME is set, which is for a separate copy of Lustrum. This script leaves that copy alone.'
            Remove-Item 'env:LUSTRUM_HOME'
        }

        Uninstall-Programs
        Remove-LauncherEntry
        Remove-Leftovers
        Remove-Data
        $hasSucceeded = -not $hasProblem
    } catch {
        Write-Problem "error: $($_.Exception.Message)"
    } finally {
        if ($isChanging) { Undo-Removal }
        if ($staging) { Remove-Item -LiteralPath $staging -Recurse -Force -ErrorAction Ignore }
        if ($separateCopy) { Set-Item 'env:LUSTRUM_HOME' $separateCopy }
    }
    $global:LASTEXITCODE = [int] (-not $hasSucceeded)
} @args
# Piped, it has no file, and this would close the window.
if ({}.File) { exit $LASTEXITCODE }
