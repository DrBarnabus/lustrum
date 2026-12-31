# What stays if the options can't be read.
$global:LASTEXITCODE = 2
# In a module of its own, so that a session that this is piped into keeps none of its settings, functions and variables.
. (New-Module {}) {
    [CmdletBinding(PositionalBinding = $false)]
    param(
        # Gets this release, such as 0.2.0, and not the latest one.
        [string] $Version,
        # A folder with the files of a release, or an address of releases in place of GitHub's.
        [string] $From,
        # Builds the checkout that this script is in.
        [switch] $FromSource,
        [Parameter(ValueFromRemainingArguments)] [string[]] $Unknown
    )

    $wantedVersion = $Version -replace '^v'
    $isFromAddress = -not $From -or $From -match '^https?://'
    $misuse = if ($Unknown) {
        "there is no option $Unknown"
    } elseif ($PSBoundParameters.ContainsKey('Version') -and -not $Version) {
        '-Version needs a value'
    } elseif ($PSBoundParameters.ContainsKey('From') -and -not $From) {
        '-From needs a value'
    } elseif ($FromSource -and ($Version -or $From)) {
        '-FromSource builds what is in the checkout, so it goes with no other option'
    } elseif ($Version -and $wantedVersion -notmatch '^\d+\.\d+\.\d+(-[0-9A-Za-z.-]+)?$') {
        "$Version isn't a version, such as 0.2.0"
    } elseif ($Version -and -not $isFromAddress) {
        'a folder has the files of only one release, so -Version doesn''t go with it'
    }
    if ($misuse) {
        $Host.UI.WriteErrorLine("error: $misuse")
        return
    }

    Set-StrictMode -Version 3.0
    $ErrorActionPreference = 'Stop'
    $PSNativeCommandUseErrorActionPreference = $false
    # Windows PowerShell takes far longer for a download if it shows how far that is.
    $ProgressPreference = 'SilentlyContinue'

    $names = 'lustrumd.exe', 'lustrum.exe', 'lustrum-app.exe'
    $repository = 'https://github.com/DrBarnabus/lustrum'
    $releases = 'https://github.com/DrBarnabus/lustrum/releases'
    $knownNotices = 'LICENSE-APACHE', 'LICENSE-MIT', 'LICENSE-LITELLM', 'LICENSE-INTER', 'THIRD-PARTY-NOTICES'
    $newVersion = ''
    $installedVersion = ''
    $cargo = ''
    $isUpgrade = $false
    $isChanging = $false
    $isInstalled = $false
    $hasSucceeded = $false
    $hasTriedEntry = $false
    $toDo = ''
    $staging = ''
    $scratch = ''
    $checkout = ''
    $variables = @{}

    function Write-Problem([string] $Message) {
        $Host.UI.WriteErrorLine($Message)
    }

    function Set-TemporaryVariable([string] $Name, [string] $Value) {
        if (-not $variables.ContainsKey($Name)) {
            $variables[$Name] = [Environment]::GetEnvironmentVariable($Name)
        }
        if ($Value) { Set-Item "env:$Name" $Value } else { Remove-Item "env:$Name" -ErrorAction Ignore }
    }

    function Restore-Variables {
        foreach ($name in $variables.Keys) {
            if ($null -ne $variables[$name]) {
                Set-Item "env:$name" $variables[$name]
            } else {
                Remove-Item "env:$name" -ErrorAction Ignore
            }
        }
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

    function Assert-IsLustrum {
        foreach ($name in $names) {
            $file = "$programs\$name"
            if (-not (Test-Path -LiteralPath $file)) { continue }
            $found = Get-Version $file
            if (-not $found) {
                throw "$file doesn't answer as Lustrum's own does, so it may be something else. Move it away first."
            }
            if (-not $installedVersion -or (Test-IsOlder $installedVersion $found)) { $script:installedVersion = $found }
            if ($name -ne 'lustrum-app.exe') { $script:isUpgrade = $true }
        }
    }

    # A release comes after all of its previews, which are numbered.
    function Get-Order([string] $Version) {
        $preview = [regex]::Match($Version, '^([\d.]+)-preview\.(\d+)(\+|$)')
        if ($preview.Success) { return [version] ($preview.Groups[1].Value + '.' + $preview.Groups[2].Value) }
        return [version] (($Version -replace '[-+].*') + '.999999999')
    }

    function Test-IsOlder([string] $Version, [string] $Other) {
        return (Get-Order $Version) -lt (Get-Order $Other)
    }

    # Its output is always UTF-8, which Windows PowerShell wouldn't expect.
    function Read-CargoOutput([string[]] $Arguments) {
        $start = New-Object Diagnostics.ProcessStartInfo $cargo, ($Arguments -join ' ')
        $start.UseShellExecute = $false
        $start.RedirectStandardOutput = $true
        $start.StandardOutputEncoding = [Text.Encoding]::UTF8
        $start.WorkingDirectory = (Get-Location).ProviderPath
        $process = [Diagnostics.Process]::Start($start)
        $output = $process.StandardOutput.ReadToEnd()
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw 'the build failed, for the reason above.' }
        return $output
    }

    function New-Scratch {
        $script:scratch = Join-Path ([IO.Path]::GetTempPath()) ('lustrum-' + [IO.Path]::GetRandomFileName())
        [void] [IO.Directory]::CreateDirectory($scratch)
    }

    function Remove-Scratch {
        if ($scratch) { Remove-Item -LiteralPath $scratch -Recurse -Force -ErrorAction Ignore }
    }

    # The programs themselves could only fail to start on such a computer.
    function Assert-IsSupported {
        # Programs for x64 are told that they run on such a processor, wherever they run.
        $processor = [Environment]::GetEnvironmentVariable('PROCESSOR_ARCHITECTURE', 'Machine')
        if ($processor -and $processor -ne 'AMD64') {
            throw ("there is no release for this computer, because it has the processor $processor, and releases are " +
                "for x64. You can try to build Lustrum yourself: get the source from $repository, and run its " +
                'scripts\install.ps1 -FromSource.')
        }
    }

    # Windows PowerShell follows a redirect from HTTPS to HTTP without a word.
    function Get-FinalAddress($Response) {
        if ($Response.PSObject.Properties['ResponseUri']) { return $Response.ResponseUri }
        return $Response.RequestMessage.RequestUri
    }

    function Get-ReleaseFile([string] $Place, [string] $Name) {
        if (-not $isFromAddress) {
            [IO.File]::Copy("$Place\$Name", "$scratch\$Name")
            return
        }
        $request = @{
            UseBasicParsing = $true
            Uri = "$Place/$Name"
            OutFile = "$scratch\$Name"
            TimeoutSec = 30
            # Windows PowerShell takes ten times the size of the file in memory for this. The archive can do without,
            # because the checksums vouch for it.
            PassThru = $Name -eq 'SHA256SUMS'
        }
        # Without it, as in Windows PowerShell, a download that stalls ends after five minutes.
        if ((Get-Command Invoke-WebRequest).Parameters.ContainsKey('OperationTimeoutSeconds')) {
            $request.OperationTimeoutSeconds = 60
        }
        try {
            $answer = Invoke-WebRequest @request
            if ($answer -and $Place -match '^https:' -and (Get-FinalAddress $answer.BaseResponse).Scheme -ne 'https') {
                throw 'it led to an address without HTTPS.'
            }
        } catch {
            $answer = $_.Exception.PSObject.Properties['Response']
            if ($answer -and $answer.Value -and [int] $answer.Value.StatusCode -eq 404) {
                throw "there is no $Place/$Name, so there is no such release, or it isn't complete."
            }
            throw "$Place/$Name can't be downloaded: $($_.Exception.Message)"
        }
    }

    function Assert-IsAsPublished([string] $Name) {
        $sums = @{}
        foreach ($line in [IO.File]::ReadAllLines("$scratch\SHA256SUMS")) {
            if ($line -match '^([0-9a-f]{64}) [ *](.+)$') { $sums[$Matches[2]] = $Matches[1] }
        }
        if (-not $sums.ContainsKey($Name)) { throw "SHA256SUMS doesn't name $Name." }
        $algorithm = [Security.Cryptography.SHA256]::Create()
        $file = [IO.File]::OpenRead("$scratch\$Name")
        try {
            $found = [BitConverter]::ToString($algorithm.ComputeHash($file)).Replace('-', '')
        } finally {
            $file.Dispose()
            $algorithm.Dispose()
        }
        if ($found -ne $sums[$Name]) {
            throw ("the checksum of $Name isn't the one in SHA256SUMS, so the file is damaged or was changed. Run this " +
                'again.')
        }
    }

    # Everything after this only needs what it returns, which are lists of files.
    function Get-Release {
        $target = 'lustrum-x86_64-pc-windows-msvc'
        $archive = "$target.zip"
        Assert-IsSupported
        if (-not $isFromAddress) {
            $place = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($From)
            if (-not [IO.Directory]::Exists($place)) { throw "there is no folder $place." }
        } else {
            $place = if ($From) { $From.TrimEnd('/') } else { $releases }
            $place += if ($wantedVersion) { "/download/v$wantedVersion" } else { '/latest/download' }
        }
        New-Scratch
        Write-Host "Getting $archive from $place."
        Get-ReleaseFile $place 'SHA256SUMS'
        Get-ReleaseFile $place $archive
        Assert-IsAsPublished $archive
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        [IO.Compression.ZipFile]::ExtractToDirectory("$scratch\$archive", $scratch)
        $new = @{
            Programs = @($names | ForEach-Object { "$scratch\$target\$_" })
            Notices = @('THIRD-PARTY-NOTICES', 'LICENSE-APACHE', 'LICENSE-MIT' | ForEach-Object { "$scratch\$target\$_" })
        }
        foreach ($file in $new.Programs + $new.Notices) {
            if (-not [IO.File]::Exists($file)) { throw "$archive has no $(Split-Path -Leaf $file)." }
        }
        return $new
    }

    function Assert-BuildTools {
        Set-TemporaryVariable 'Path' "$env:Path;$userFolder\.cargo\bin"
        Set-TemporaryVariable 'RUSTUP_AUTO_INSTALL' '0'
        $tools = @(Get-Command cargo, rustc -CommandType Application -ErrorAction Ignore)
        if ($tools.Count -lt 2) {
            throw 'Rust isn''t installed. Get it from https://rustup.rs, open a new terminal and run this again.'
        }
        $script:cargo = $tools[0].Source
        $toolchain = [IO.File]::ReadAllText("$checkout\rust-toolchain.toml")
        $needed = [regex]::Match($toolchain, '(?m)^channel = "(.*)"').Groups[1].Value
        $found = (Invoke-Native 'rustc' '--version' 2>$null | Out-String).Trim()
        if ($LASTEXITCODE -ne 0 -or -not $found.StartsWith("rustc $needed ")) {
            if ($LASTEXITCODE -ne 0) { $found = 'none that works' }
            throw ("Rust $needed is needed, but found $found. Run 'rustup toolchain install' in $checkout, and then " +
                'this again.')
        }
        # Programs of the other one need libraries that are missing when Windows starts them.
        if ((Invoke-Native 'rustc' '-vV' | Out-String) -notmatch '-pc-windows-msvc') {
            throw 'the Rust that was found isn''t the one for MSVC. Get that one from https://rustup.rs.'
        }

        New-Scratch
        [IO.File]::WriteAllText("$scratch\probe.rs", 'fn main() {}')
        Invoke-Native 'rustc' '-o', "$scratch\probe.exe", "$scratch\probe.rs"
        if ($LASTEXITCODE -ne 0) {
            throw ('the tools for C and C++, which Rust needs too, are missing or don''t work. Install ' +
                '''Desktop development with C++'' with the Visual Studio Installer.')
        }
    }

    # It returns the same as `Get-Release`.
    function Build-Checkout {
        # Piped into PowerShell, this script has no folder.
        if ($PSScriptRoot) { $script:checkout = Split-Path -Parent $PSScriptRoot }
        if (-not $checkout -or -not [IO.File]::Exists("$checkout\scripts\install.ps1") -or
            -not [IO.File]::Exists("$checkout\rust-toolchain.toml")) {
            throw ("-FromSource builds the checkout that this script is in, and it isn't in one. Get one with " +
                "'git clone $repository.git', and run its scripts\install.ps1 -FromSource.")
        }
        Push-Location -LiteralPath $checkout
        try {
            Assert-BuildTools | Out-Host
            $hasGit = (Test-Path -LiteralPath '.git') -and (Get-Command git -CommandType Application -ErrorAction Ignore)
            if ($hasGit -and (Invoke-Native 'git' 'status', '--porcelain', '--untracked-files=no' 2>$null)) {
                Write-Host 'This checkout has uncommitted changes, which the version to install says nothing about.'
            }
            Write-Host "Building Lustrum in $checkout. The first time takes several minutes."
            $output = Read-CargoOutput 'build', '--release', '--locked', '--package', 'lustrum-daemon', '--package',
                'lustrum-cli', '--package', 'lustrum-app', '--message-format', 'json-render-diagnostics'
        } finally {
            Pop-Location
        }
        # Cargo's configuration can put them anywhere.
        $built = @($output -split "`n" | Where-Object { $_ -like '*"executable":"*' } |
            ForEach-Object { ($_ | ConvertFrom-Json).executable })
        return @{
            Programs = @(foreach ($name in $names) {
                $file = $built | Where-Object { [IO.Path]::GetFileName($_) -eq $name } | Select-Object -Last 1
                if (-not $file) { throw "the build has made no $name." }
                $file
            })
            Notices = "$checkout\LICENSE-APACHE", "$checkout\LICENSE-MIT",
                "$checkout\crates\lustrum-prices\prices\LICENSE-LITELLM",
                "$checkout\crates\lustrum-app\fonts\inter\LICENSE-INTER"
        }
    }

    # In the same file system as the programs, so that replacing them can't run out of space.
    function Copy-ToStaging([string[]] $NewPrograms) {
        [void] [IO.Directory]::CreateDirectory($programs)
        $script:staging = "$programs\.lustrum-" + [IO.Path]::GetRandomFileName().Substring(0, 6)
        foreach ($folder in 'new', 'old') { [void] [IO.Directory]::CreateDirectory("$staging\$folder") }
        foreach ($program in $NewPrograms) { [IO.File]::Copy($program, "$staging\new\$(Split-Path -Leaf $program)") }
        foreach ($name in $names) {
            $script:newVersion = Get-Version "$staging\new\$name"
            if (-not $newVersion) { throw "the new $name doesn't run on this computer." }
        }
        # Again, because a build or a download takes long enough for somebody to have put something else there.
        Assert-IsLustrum
        if ($installedVersion -and (Test-IsOlder $newVersion $installedVersion)) {
            throw ("Lustrum $installedVersion is installed, and this is the older $newVersion. It may not be able to " +
                'use the database any more, so only a newer one can be installed.')
        }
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

    function Install-Programs([string[]] $NewNotices) {
        $script:isChanging = $true
        Update-Marker
        Invoke-Native "$staging\new\lustrum.exe" 'service', 'stop'
        if ($LASTEXITCODE -ne 0) { throw 'the service that runs now can''t be stopped.' }
        Update-Marker
        foreach ($name in $names) {
            if ([IO.File]::Exists("$programs\$name")) {
                if (-not (Move-Program "$programs\$name" "$staging\old\$name")) {
                    throw "$programs\$name can't be replaced. Close whatever uses it, and run this again."
                }
            }
            if (-not (Move-Program "$staging\new\$name" "$programs\$name")) { throw "$programs\$name can't be written." }
        }
        [void] [IO.Directory]::CreateDirectory($notices)
        foreach ($notice in $NewNotices) {
            [IO.File]::Copy($notice, (Join-Path $notices (Split-Path -Leaf $notice)), $true)
        }
        Remove-Notices ($NewNotices | Split-Path -Leaf)
        $script:toDo = "& `"$lustrum`" service restart"
        if (-not $isUpgrade) { $script:toDo = "& `"$lustrum`" service enable; $toDo" }
        [IO.File]::Delete($marker)
        $script:isInstalled = $true
        $script:isChanging = $false
        Write-Host "Installed lustrum, lustrumd and lustrum-app $newVersion in $programs."
        Remove-Staging
        Remove-OlderStaging
    }

    # The programs work without it, so nothing here may make the installation fail.
    function Add-LauncherEntry {
        $script:hasTriedEntry = $true
        try {
            if ((Test-HasEntry) -and -not (Test-IsOwnEntry)) {
                Write-Host ("$entry isn't Lustrum's, so it was left as it is. Start the app with " +
                    "$programs\lustrum-app.exe instead.")
                return
            }
            [void] [IO.Directory]::CreateDirectory((Split-Path -Parent $entry))
            $ErrorActionPreference = 'Continue'
            # It has no console, so PowerShell only waits for it if its output is piped right here.
            & "$programs\lustrum-app.exe" --write-shortcut $entry | Out-Host
            $hasEntry = $LASTEXITCODE -eq 0
        } catch {
            Write-Problem $_.Exception.Message
            $hasEntry = $false
        }
        if ($hasEntry) {
            Write-Host 'The app is in the Start menu, as Lustrum.'
        } else {
            Write-Problem ('The app couldn''t be added to your applications, for the reason above. Start it with ' +
                "$programs\lustrum-app.exe instead.")
        }
    }

    # All that any version has installed, except those that are named.
    function Remove-Notices([string[]] $Except) {
        foreach ($notice in $knownNotices) {
            if ($Except -notcontains $notice) { [IO.File]::Delete("$notices\$notice") }
        }
    }

    function Undo-Installation {
        $isWhole = $true
        foreach ($name in $names) {
            if (-not [IO.File]::Exists("$staging\new\$name")) {
                $isWhole = (Move-Program "$programs\$name" "$staging\new\$name") -and $isWhole
            }
            if ([IO.File]::Exists("$staging\old\$name")) {
                $isWhole = (Move-Program "$staging\old\$name" "$programs\$name") -and $isWhole
            }
        }
        $script:isChanging = $false
        [IO.File]::Delete($marker)
        if (-not $isWhole) {
            Write-Problem "The programs couldn't be put back. The old ones are in $staging\old. Run this script again."
            $script:staging = ''
        } elseif ($isUpgrade) {
            Write-Problem 'Nothing was changed. What was installed before is still there.'
            Invoke-Native $lustrum 'service', 'start'
            if ($LASTEXITCODE -ne 0) { Write-Problem 'It doesn''t run now.' }
        } else {
            if ([IO.Directory]::Exists($notices)) {
                Remove-Notices
                if ([IO.Directory]::GetFileSystemEntries($notices).Length -eq 0) { [IO.Directory]::Delete($notices) }
            }
            Write-Problem 'Nothing was installed.'
        }
    }

    function Remove-Staging {
        if (-not $staging) { return }
        foreach ($try in 1..10) {
            try {
                if ([IO.Directory]::Exists($staging)) { [IO.Directory]::Delete($staging, $true) }
                $script:staging = ''
                return
            } catch {
                [Threading.Thread]::Sleep(500)
            }
        }
        if ([IO.File]::Exists("$staging\old\lustrum-app.exe")) {
            Write-Host ('The app is still open, with the version from before. To use the new one, close its window and ' +
                'open it again.')
        }
        Write-Host "The old programs are still in use, so they stay in $staging until the next upgrade."
        $script:staging = ''
    }

    # They can hold the only copy of a program, so this must wait until the new ones are in place.
    function Remove-OlderStaging {
        foreach ($old in [IO.Directory]::GetDirectories($programs, '.lustrum-??????')) {
            if ([IO.Directory]::GetLastWriteTimeUtc($old) -lt [DateTime]::UtcNow.AddMinutes(-10)) {
                try { [IO.Directory]::Delete($old, $true) } catch { }
            }
        }
    }

    function Restart-Quietly {
        $ErrorActionPreference = 'Continue'
        & $lustrum service restart 2>$null
    }

    function Start-Lustrum {
        $loginStartWorks = $true
        if (-not $isUpgrade) {
            Invoke-Native $lustrum 'service', 'enable'
            $loginStartWorks = $LASTEXITCODE -eq 0
        }
        $script:toDo = "& `"$lustrum`" service restart"
        # An update of the database can take longer than one try.
        foreach ($try in 1..5) {
            Restart-Quietly
            if ($LASTEXITCODE -eq 0) { break }
            Start-Sleep -Seconds 1
        }
        if ($LASTEXITCODE -ne 0) {
            Invoke-Native $lustrum 'service', 'restart'
            if ($LASTEXITCODE -ne 0) {
                throw ('the service hasn''t answered yet. If it is still updating its database, that is no problem. ' +
                    'Wait for some minutes and try again. Otherwise, its latest log says why it stopped. It is in the ' +
                    'folder logs beside the database.')
            }
        }
        if (-not $loginStartWorks) {
            $script:toDo = "& `"$lustrum`" service enable"
            throw 'Lustrum runs, but can''t be started when you log in, for the reason above.'
        }
    }

    function Write-PathAdvice {
        $folders = $originalPath.Split(';') | ForEach-Object { $_.TrimEnd('\') }
        if ($folders -notcontains $programs) {
            Write-Host ("$programs isn't on your PATH. Search the Start menu for 'environment variables', choose 'Edit " +
                "environment variables for your account', add this folder to Path, and open a new terminal.")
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

    # A source each, with its name, state and folder, from what `lustrum status` prints into a pipe.
    function Get-Sources([string] $Status) {
        $isInTable = $false
        foreach ($line in $Status -split "`n") {
            $line = $line.TrimEnd("`r")
            if ($line -ceq "name`tstate`tfollowed by`tprogress`tpath") {
                $isInTable = $true
            } elseif (-not $line.Contains("`t")) {
                $isInTable = $false
            } elseif ($isInTable) {
                $cells = $line.Split("`t")
                @{ Name = $cells[0]; State = $cells[1]; Path = $cells[$cells.Length - 1] }
            }
        }
    }

    # As it has to be typed in a command.
    function Get-Quoted([string] $Name) {
        if ($Name -match '^[A-Za-z0-9_.-]+$') { return $Name }
        return "'" + [Management.Automation.Language.CodeGeneration]::EscapeSingleQuotedStringContent($Name) + "'"
    }

    function Install-Skill([string] $Name) {
        $run = Invoke-Lustrum 'skill', 'install', "--source=$Name"
        if ($run.Output) { Write-Host $run.Output }
        if ($run.Problem) { Write-Problem $run.Problem }
        if (-not $run.Succeeded) {
            Write-Host ("The agent skill for source $Name wasn't installed or updated, for the reason above. To try " +
                "again, run: & `"$lustrum`" skill install --source=$(Get-Quoted $Name)")
        }
    }

    function Test-IsInTerminal {
        return [Environment]::UserInteractive -and -not [Console]::IsInputRedirected -and
            -not [Console]::IsOutputRedirected -and -not [Console]::IsErrorRedirected
    }

    function Read-Consent([string] $Question) {
        try { return (Read-Host "$Question [y/N]") -match '^\s*y' } catch { return $false }
    }

    # One that is still starting is given a while, because a share can take that long to answer.
    function Find-Sources {
        $clock = [Diagnostics.Stopwatch]::StartNew()
        $isWaiting = $false
        while ($true) {
            $status = Invoke-Lustrum 'status'
            if (-not $status.Succeeded) {
                if ($status.Problem) { Write-Problem $status.Problem }
                return $null
            }
            $sources = @(Get-Sources $status.Output)
            $isStarting = @($sources | Where-Object { $_.State -eq 'starting' }).Count -gt 0
            if (-not $isStarting -or $clock.Elapsed.TotalSeconds -ge 30) { return @{ All = $sources } }
            if (-not $isWaiting) { Write-Host 'Waiting up to 30 seconds for the sources to answer.' }
            $isWaiting = $true
            Start-Sleep -Seconds 1
        }
    }

    # The installation is complete by now, so nothing here may make it fail.
    function Set-Skill {
        $command = "& `"$lustrum`" skill install"
        $how = "To install the agent skill, which tells agents when to use Lustrum, run: $command"
        if (-not $isUpgrade -and -not (Test-IsInTerminal)) {
            Write-Host $how
            return
        }
        $found = Find-Sources
        if ($null -eq $found) {
            Write-Host "The agent skill wasn't set up, because the sources can't be listed. To install it, run: $command"
            return
        }
        $sources = $found.All
        if ($sources.Count -eq 0) {
            Write-Host $how
            return
        }
        if (-not $isUpgrade) { Write-Host 'The agent skill tells agents when to use Lustrum.' }
        $hasSkill = $false
        $isDeclined = $false
        $isUnreachable = $false
        foreach ($source in $sources) {
            $name = $source.Name
            $path = $source.Path
            # Looking into a folder that is out of reach can take for ever, so only the service does that.
            if ($source.State -ne 'online') {
                $isUnreachable = $true
                Write-Host ("The folder of source $name can't be reached: $path. To install or update the agent skill " +
                    "there later, run: $command --source=$(Get-Quoted $name)")
            } elseif ($isUpgrade) {
                # An upgrade only brings up to date what is there.
                if ([IO.File]::Exists("$path\skills\lustrum\SKILL.md")) {
                    $hasSkill = $true
                    Install-Skill $name
                }
            } elseif (Read-Consent "Install the agent skill for source $name, in ${path}?") {
                Install-Skill $name
            } else {
                $isDeclined = $true
            }
        }
        if ($isDeclined -or ($isUpgrade -and -not $hasSkill -and -not $isUnreachable)) { Write-Host $how }
    }

    function Write-Ending([string] $SeparateCopy) {
        if ($isUpgrade) {
            Write-Host ("Lustrum is upgraded to $newVersion. Whether it starts when you log in, and its folders, are " +
                'as they were.')
        } elseif ($FromSource) {
            Write-Host ("Lustrum $newVersion is installed. To upgrade it, run: " +
                "& `"$checkout\scripts\install.ps1`" -FromSource")
            Write-Host "To remove it, run: & `"$checkout\scripts\uninstall.ps1`""
        } else {
            Write-Host ("Lustrum $newVersion is installed. To upgrade it, run: " +
                "irm $releases/latest/download/install.ps1 | iex")
            Write-Host "To remove it, run: irm $releases/latest/download/uninstall.ps1 | iex"
        }
        if ($SeparateCopy) {
            Write-Host ("In this shell, lustrum uses the separate copy in $SeparateCopy, until you remove the variable " +
                'LUSTRUM_HOME.')
        }
    }

    $originalPath = [string] $env:Path
    try {
        if ($env:OS -ne 'Windows_NT') { throw 'this script is for Windows. Run install.sh instead.' }
        $userFolder = [string] $env:USERPROFILE
        if (-not [IO.Path]::IsPathRooted($userFolder) -or -not [IO.Directory]::Exists($userFolder)) {
            throw "your home folder can't be found, because USERPROFILE is '$userFolder'."
        }
        $userFolder = $userFolder.TrimEnd('\')
        $programs = "$userFolder\.local\bin"
        $notices = "$userFolder\.local\share\doc\lustrum"
        $marker = "$programs\lustrumd.upgrading"
        $lustrum = "$programs\lustrum.exe"
        $entry = "$(Get-StartMenu)\Lustrum.lnk"

        $separateCopy = [string] $env:LUSTRUM_HOME
        if ($separateCopy) {
            Write-Host 'LUSTRUM_HOME is set, which is for a separate copy of Lustrum. This script ignores it.'
            Set-TemporaryVariable 'LUSTRUM_HOME' ''
        }

        Assert-IsLustrum
        $new = if ($FromSource) { Build-Checkout } else { Get-Release }
        Copy-ToStaging $new.Programs
        Install-Programs $new.Notices
        Remove-Scratch
        Start-Lustrum
        $toDo = ''
        Add-LauncherEntry
        Write-Ending $separateCopy
        $hasSucceeded = $true
        try {
            Set-Skill
        } catch {
            Write-Host ("The agent skill wasn't set up: $($_.Exception.Message) To install it, run: " +
                "& `"$lustrum`" skill install")
        } finally {
            # Even after Ctrl+C at a question.
            Write-PathAdvice
        }
    } catch {
        Write-Problem "error: $($_.Exception.Message)"
        if ($isInstalled -and -not $hasTriedEntry) { Add-LauncherEntry }
    } finally {
        if ($isChanging) {
            Undo-Installation
        } elseif (-not $hasSucceeded -and $isInstalled) {
            if ($toDo) { Write-Problem "Lustrum $newVersion is installed, but this is left to do: $toDo" }
        } elseif (-not $hasSucceeded) {
            Write-Problem 'Nothing was changed.'
        }
        Remove-Staging
        Remove-Scratch
        Restore-Variables
    }
    $global:LASTEXITCODE = [int] (-not $hasSucceeded)
} @args
# Piped, it has no file, and this would close the window.
if ({}.File) { exit $LASTEXITCODE }
