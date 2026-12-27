$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$Version = if ($env:JUMABEK_VERSION) { $env:JUMABEK_VERSION } else { "latest" }
$Repo = if ($env:JUMABEK_REPO) { $env:JUMABEK_REPO } else { "jumabek-dev/jumabek" }
$Yes = [bool]$env:JUMABEK_YES

$Home_ = Join-Path $env:USERPROFILE ".jumabek"
$BinDir = Join-Path $Home_ "bin"
$SkillsDir = Join-Path $Home_ "skills"
$Target = "x86_64-pc-windows-msvc"

function Say($text) { Write-Host "  $text" }
function Step($text) { Write-Host "  $text" -ForegroundColor Cyan }
function Warn($text) { Write-Host "  $text" -ForegroundColor Yellow }
function Die($text) { Write-Host "  $text" -ForegroundColor Red; exit 1 }

function Confirm($question, $default = $true) {
    if ($Yes) { return $true }
    if (-not [Environment]::UserInteractive) { return $default }

    $suffix = if ($default) { "[Y/n]" } else { "[y/N]" }
    $answer = Read-Host "  $question $suffix"
    if ([string]::IsNullOrWhiteSpace($answer)) { return $default }
    return $answer -match '^(y|yes|д|да)$'
}

Write-Host ""
Write-Host "  JumaBek installer" -ForegroundColor Cyan
Write-Host ""

if (Get-Process jumabek -ErrorAction SilentlyContinue) {
    Die "JumaBek is running. Close it first - Windows will not let us replace a running binary."
}

if ($Version -eq "latest") {
    Step "looking up the latest release"
    try {
        $release = Invoke-RestMethod "https://api.github.com/repos/$Repo/releases/latest"
    } catch {
        Die "cannot reach GitHub: $($_.Exception.Message)"
    }
    $Version = $release.tag_name
}

$asset = "jumabek-$Target.zip"
$url = "https://github.com/$Repo/releases/download/$Version/$asset"
Say "version $Version"

$work = Join-Path ([System.IO.Path]::GetTempPath()) ("jumabek-install-" + [guid]::NewGuid().ToString("N"))
New-Item -ItemType Directory -Path $work -Force | Out-Null

try {
    Step "downloading $asset"
    $archive = Join-Path $work $asset
    try {
        Invoke-WebRequest -Uri $url -OutFile $archive
    } catch {
        Die "download failed: $url`n  is there a release for $Version and $Target?"
    }

    try {
        $expected = (Invoke-WebRequest -Uri "$url.sha256").Content.Split()[0].Trim()
        $actual = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
        if ($expected.ToLower() -ne $actual) {
            Die "checksum mismatch - the download is not what the release published"
        }
        Say "checksum ok"
    } catch {
        if ($_.Exception.Message -like "*checksum mismatch*") { throw }
        Warn "no checksum published, continuing without verification"
    }

    Step "unpacking"
    Expand-Archive -Path $archive -DestinationPath $work -Force
    $payload = Join-Path $work "jumabek-$Target"

    New-Item -ItemType Directory -Path $BinDir -Force | Out-Null
    New-Item -ItemType Directory -Path $SkillsDir -Force | Out-Null

    Copy-Item (Join-Path $payload "jumabek.exe") $BinDir -Force
    Copy-Item (Join-Path $payload "shell_executor.exe") $SkillsDir -Force
    Step "installed to $BinDir"

    foreach ($file in @("config.toml", "prompt.md", "secrets.toml.example")) {
        $source = Join-Path $payload $file
        $destination = Join-Path $Home_ $file
        if (-not (Test-Path $source)) { continue }

        if (Test-Path $destination) {
            Say "kept your existing $file"
        } else {
            Copy-Item $source $destination
            Say "created $file"
        }
    }
} finally {
    Remove-Item $work -Recurse -Force -ErrorAction SilentlyContinue
}

$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
if ($userPath -split ";" -notcontains $BinDir) {
    [Environment]::SetEnvironmentVariable("Path", "$userPath;$BinDir", "User")
    Step "added $BinDir to your PATH - restart your terminal for it to take effect"
} else {
    Say "PATH already contains $BinDir"
}
$env:Path = "$env:Path;$BinDir"

Write-Host ""
Write-Host "  JumaBek needs an OpenAI-compatible endpoint to talk to." -ForegroundColor Cyan
Write-Host "  Pick whichever you use:"
Write-Host "    a local runner   Ollama, LM Studio, llama.cpp  (these want no API key)"
Write-Host "    a router         one endpoint in front of several providers"
Write-Host "    a provider       directly, with its own key"
Write-Host "  Tell JumaBek where it is from inside it:  /set llm.base_uri <url>  and  /set llm.model <name>"
Write-Host ""

if ([Environment]::UserInteractive -and -not $env:JUMABEK_API_KEY) {
    $reply = Read-Host "  Does your endpoint want an API key? [y/N]"
    if ($reply -match '^[yY]') {
        & (Join-Path $BinDir "jumabek.exe") secret set llm
    }
}

Write-Host ""
if ([Environment]::UserInteractive) {
    & (Join-Path $BinDir "jumabek.exe") model offer
} else {
    Say "Smart search needs a model (about 470 MB), not downloaded now:  jumabek model download"
}

Write-Host ""
Step "checking the setup"
& (Join-Path $BinDir "jumabek.exe") doctor

function Invoke-Voice($jumabek, $arguments, $later) {
    try {
        & $jumabek voice @arguments
        if ($LASTEXITCODE -ne 0) { Warn "voice is not ready, run:  jumabek voice $later" }
    } catch {
        Warn "voice is not ready ($($_.Exception.Message)), run:  jumabek voice $later"
    }
}

function Step-Voice($jumabek) {
    $choice = "$env:JUMABEK_VOICE".ToLower()
    $wanted = $choice -match '^(y|yes|1)$'
    $refused = $choice -match '^(n|no|0)$'
    $asking = -not $Yes -and [Environment]::UserInteractive -and -not [Console]::IsInputRedirected

    $record = Join-Path $Home_ "voice\installed.json"
    if ((Test-Path $record) -and (Select-String -Path $record -SimpleMatch '"component"' -Quiet)) {
        $known = $false
        if (-not $refused) {
            try {
                & $jumabek voice update --help | Out-Null
                $known = $LASTEXITCODE -eq 0
            } catch {
                $known = $false
            }
        }
        if ($refused) {
            Say "Voice parts were not updated. To do it:  jumabek voice update"
        } elseif (-not $known) {
            Say "This version cannot update the voice parts."
        } elseif ($asking) {
            Invoke-Voice $jumabek @("update") "update"
        } elseif ($Yes -or $wanted) {
            Invoke-Voice $jumabek @("update", "--yes") "update"
        } else {
            Say "To update the voice parts:  jumabek voice update"
        }
        return
    }

    if (-not $wanted -and -not $refused -and $asking) {
        Say "Sizes and licences are shown before anything is downloaded."
        $wanted = (Read-Host "  Set up local voice now? [y/N]") -match '^(y|yes|д|да)$'
    }
    if (-not $wanted) {
        Say "Local voice can be set up any time:  jumabek voice setup"
    } elseif ($asking) {
        Invoke-Voice $jumabek @("setup") "setup"
    } else {
        Invoke-Voice $jumabek @("setup", "--yes") "setup"
    }
}

Write-Host ""
Step-Voice (Join-Path $BinDir "jumabek.exe")

Write-Host ""
Write-Host "  Run:  jumabek" -ForegroundColor Cyan
Write-Host "    An API key can be entered any time (hidden):  jumabek secret set llm" -ForegroundColor DarkGray
Write-Host "    or inside JumaBek:  /secret set llm   (the JUMABEK_API_KEY variable also works)" -ForegroundColor DarkGray
Write-Host ""
