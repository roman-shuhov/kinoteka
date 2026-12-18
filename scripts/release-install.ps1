# Installs Kinoteka from its release on GitHub on Windows 10 or 11, for the user who runs this, with no
# administrator's rights and nothing to build: the program for this machine, checked against the release's
# SHA256SUMS, put in %LOCALAPPDATA%\Programs\Kinoteka, started now and whenever that user signs in.
#
#   irm https://github.com/roman-shuhov/kinoteka/releases/latest/download/install.ps1 | iex
#
# Every release that has a program for Windows carries this file as install.ps1. $env:KINOTEKA_VERSION = '0.5.0'
# takes that release instead of the latest; $env:KINOTEKA_REPO = 'owner/name', a fork's; $env:KINOTEKA_BASE_URL,
# a copy of a release's files somewhere else. To hand words on to `kinoteka install` (`--dry-run` shows what it
# would do), run it as a block:
#
#   & ([scriptblock]::Create((irm https://github.com/roman-shuhov/kinoteka/releases/latest/download/install.ps1))) --dry-run
#
# Kinoteka reads films with ffmpeg: where it is missing and Windows has winget, winget is asked to install it (it
# asks you about its terms itself), unless $env:KINOTEKA_NO_FFMPEG is set.
#
# It ends with an error, never with `exit`: run through iex, that would close the window it was typed in.

& {
    $ErrorActionPreference = 'Stop'
    # Windows PowerShell draws a bar for every download, which makes it many times slower.
    $ProgressPreference = 'SilentlyContinue'
    # GitHub takes nothing older than TLS 1.2, and an old Windows PowerShell does not offer it by itself.
    try { [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12 } catch { }

    $repo = if ($env:KINOTEKA_REPO) { $env:KINOTEKA_REPO } else { 'roman-shuhov/kinoteka' }
    if ($env:KINOTEKA_BASE_URL) { $base = $env:KINOTEKA_BASE_URL.TrimEnd('/') }
    elseif ($env:KINOTEKA_VERSION) { $base = "https://github.com/$repo/releases/download/$($env:KINOTEKA_VERSION)" }
    else { $base = "https://github.com/$repo/releases/latest/download" }

    if ($env:OS -ne 'Windows_NT') { throw 'kinoteka: this installs the program for Windows; on Linux, use install.sh from the same release' }
    # What the machine is, not what this PowerShell was built for.
    $machine = if ($env:PROCESSOR_ARCHITEW6432) { $env:PROCESSOR_ARCHITEW6432 } else { $env:PROCESSOR_ARCHITECTURE }
    switch ($machine) {
        'AMD64' { $arch = 'x86_64' }
        # Windows 11 on ARM runs programs made for x86-64.
        'ARM64' { $arch = 'x86_64' }
        default { throw "kinoteka: there is no release of Kinoteka for this processor ($machine)" }
    }
    $tar = Join-Path $env:SystemRoot 'System32\tar.exe'
    if (-not (Test-Path $tar)) { throw 'kinoteka: this Windows has no tar to unpack the release with (it came with Windows 10 in 2018): update Windows, or unpack the release by hand and run kinoteka.exe install' }

    $name = "kinoteka-windows-$arch.tar.gz"
    $tmp = Join-Path ([IO.Path]::GetTempPath()) ("kinoteka-install-" + [Guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $tmp | Out-Null
    try {
        Write-Host "Fetching $name from $base"
        $archive = Join-Path $tmp $name
        $sums = Join-Path $tmp 'SHA256SUMS'
        try { Invoke-WebRequest -UseBasicParsing -Uri "$base/$name" -OutFile $archive }
        catch { throw "kinoteka: the release has no $name, or GitHub could not be reached ($($_.Exception.Message))" }
        try { Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS" -OutFile $sums }
        catch { throw "kinoteka: the release has no SHA256SUMS to check $name against ($($_.Exception.Message))" }

        # A line of SHA256SUMS: the sum, then the file's name, with "*" before it where the file was read as it is.
        $want = $null
        foreach ($line in Get-Content $sums) {
            $parts = $line.Trim() -split '\s+', 2
            if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $name) { $want = $parts[0].ToLower() }
        }
        $got = (Get-FileHash -Algorithm SHA256 -Path $archive).Hash.ToLower()
        if (-not $want -or $want -ne $got) { throw "kinoteka: $name does not match the release's SHA256SUMS: nothing was installed" }

        & $tar -xzf $archive -C $tmp
        if ($LASTEXITCODE -ne 0) { throw "kinoteka: $name could not be unpacked" }
        $exe = Join-Path $tmp 'kinoteka.exe'
        # A signed bundle holds the program as "kinoteka", whatever system it is for.
        $plain = Join-Path $tmp 'kinoteka'
        if (-not (Test-Path $exe) -and (Test-Path $plain)) { Rename-Item -Path $plain -NewName 'kinoteka.exe' }
        if (-not (Test-Path $exe)) { throw "kinoteka: $name holds no kinoteka program" }
        & $exe --version | Out-Null
        if ($LASTEXITCODE -ne 0) { throw "kinoteka: the program for $arch does not start on this machine ($machine)" }

        if (-not $env:KINOTEKA_NO_FFMPEG -and -not ((Get-Command ffmpeg -ErrorAction SilentlyContinue) -and (Get-Command ffprobe -ErrorAction SilentlyContinue))) {
            if (Get-Command winget -ErrorAction SilentlyContinue) {
                Write-Host 'Installing ffmpeg with winget: Kinoteka reads every film with it. winget may ask you about its terms.'
                & winget install -e --id Gyan.FFmpeg
                # What winget added to the PATH, for the server that is started below.
                $env:Path = [Environment]::GetEnvironmentVariable('Path', 'Machine') + ';' + [Environment]::GetEnvironmentVariable('Path', 'User')
            }
            else {
                Write-Host 'ffmpeg is not installed, and Kinoteka reads every film with it: install it, or put ffmpeg.exe and ffprobe.exe beside the program.'
            }
        }

        & $exe install @args
        if ($LASTEXITCODE -ne 0) { throw 'kinoteka: the install did not go through; what it said is above' }
    }
    finally {
        Remove-Item -Recurse -Force -Path $tmp -ErrorAction SilentlyContinue
    }
} @args
