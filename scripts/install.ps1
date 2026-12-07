<#
.SYNOPSIS
  Builds termorcli and the termorcharness daemon from local checkouts and installs both, so that
  `termorcli` starts the app from any terminal.

.DESCRIPTION
  Installs, under the termorcli folder (%LOCALAPPDATA%\termorcli unless TERMORCLI_HOME or -TermorcliHome):
    bin\termorcli.exe                         the app
    harness\<version>+<commit>-local\       a harness package: harness.json and bin\termorcharnessd.exe
    harness\current                         the name of that package
  and adds bin\ to the user's PATH. Run it again after a change to rebuild and replace.

.PARAMETER Harness
  The termorcharness checkout to build the daemon from. Default: ..\termorcharness beside this repository.
.PARAMETER DebugBuild
  Build both in the dev profile: faster to compile, slower to run.
.PARAMETER SkipHarness
  Only rebuild and install termorcli; keep the installed harness (refused if its RPC protocol differs).
.PARAMETER NoPath
  Do not touch the user's PATH.
#>
param(
    [string]$Harness,
    [string]$TermorcliHome,
    [switch]$DebugBuild,
    [switch]$SkipHarness,
    [switch]$NoPath
)

$ErrorActionPreference = 'Stop'
$utf8 = New-Object System.Text.UTF8Encoding $false

function Write-Step([string]$text) {
    Write-Host "==> $text" -ForegroundColor Yellow
}

# cargo in `dir`; its failure stops the script.
function Invoke-Cargo([string]$dir, [string[]]$arguments) {
    Push-Location $dir
    try {
        & cargo @arguments
        if ($LASTEXITCODE -ne 0) { throw "cargo $($arguments -join ' ') a échoué dans $dir" }
    } finally {
        Pop-Location
    }
}

# A file copied over an installed one. A running program holds its file on Windows: it
# cannot be overwritten, but it can be renamed. The old one is put aside, the session that
# runs it keeps it, and a later run of this script removes it once nothing holds it.
function Copy-Program([string]$from, [string]$to) {
    $dir = Split-Path -Parent $to
    $name = Split-Path -Leaf $to
    Get-ChildItem -LiteralPath $dir -Filter "$name.old-*" -ErrorAction SilentlyContinue |
        ForEach-Object { try { Remove-Item -LiteralPath $_.FullName -Force -ErrorAction Stop } catch {} }
    try {
        Copy-Item -LiteralPath $from -Destination $to -Force -ErrorAction Stop
        return
    } catch {}
    try {
        $aside = "$to.old-$([DateTime]::Now.Ticks)"
        Rename-Item -LiteralPath $to -NewName (Split-Path -Leaf $aside) -ErrorAction Stop
        Copy-Item -LiteralPath $from -Destination $to -Force -ErrorAction Stop
        Write-Host "    $name en cours d'utilisation : remplacé, les sessions ouvertes gardent l'ancien jusqu'à leur fin" -ForegroundColor DarkGray
    } catch {
        throw "impossible de remplacer $to : ferme les sessions termorcli ouvertes, puis relance ce script ($($_.Exception.Message))"
    }
}

$root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $TermorcliHome) {
    if ($env:TERMORCLI_HOME) { $TermorcliHome = $env:TERMORCLI_HOME } else { $TermorcliHome = Join-Path $env:LOCALAPPDATA 'termorcli' }
}
$binDir = Join-Path $TermorcliHome 'bin'
$flavor = 'release'
$buildArgs = @('build', '--locked', '--release')
if ($DebugBuild) {
    $flavor = 'debug'
    $buildArgs = @('build', '--locked')
}
if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    throw 'cargo est introuvable : installe Rust (https://rustup.rs) puis relance ce script'
}

Write-Step "Compilation de termorcli ($flavor)"
Invoke-Cargo $root $buildArgs
# Put in place last: the new termorcli first checks the harness it will run, and a refusal
# keeps the installed pair as it was.
$cli = Join-Path $root "target\$flavor\termorcli.exe"
if (-not (Test-Path $cli)) { throw "$cli introuvable après la compilation" }

if (-not $SkipHarness) {
    if (-not $Harness) { $Harness = Join-Path $root '..\termorcharness' }
    if (-not (Test-Path (Join-Path $Harness 'Cargo.toml'))) {
        throw "dépôt termorcharness introuvable dans $Harness : donne -Harness <dossier>"
    }
    $Harness = (Resolve-Path $Harness).Path

    # The package says what it is: the workspace version, the commit, and the RPC protocol of the source.
    $manifestToml = Get-Content -Raw (Join-Path $Harness 'Cargo.toml')
    if ($manifestToml -notmatch '(?m)^version\s*=\s*"([^"]+)"') { throw 'version du workspace termorcharness illisible' }
    $version = $Matches[1]
    $rpcSource = Get-Content -Raw (Join-Path $Harness 'host\termorcharness-rpc\src\lib.rs')
    if ($rpcSource -notmatch 'PROTOCOL_VERSION:\s*u32\s*=\s*(\d+)') { throw 'protocole RPC de termorcharness illisible' }
    $protocol = [int]$Matches[1]
    $commit = (& git -C $Harness rev-parse --short=7 HEAD)
    if ($LASTEXITCODE -ne 0 -or -not $commit) { $commit = 'inconnu' }
    $build = "$version+$commit"
    $name = "$build-local"
    # Baked into the daemon, so that it reports the build its manifest names.
    $env:TERMORCHARNESS_BUILD_ID = $build

    Write-Step "Compilation de termorcharnessd ($flavor) depuis $Harness"
    Invoke-Cargo $Harness ($buildArgs + @('-p', 'termorcharness-host', '--bin', 'termorcharnessd'))

    # Staged beside the packages, checked by the new termorcli, then put in place.
    $package = Join-Path $TermorcliHome "harness\$name"
    $staging = Join-Path $TermorcliHome "harness\.staging.$PID"
    if (Test-Path $staging) { Remove-Item -LiteralPath $staging -Recurse -Force }
    New-Item -ItemType Directory -Force (Join-Path $staging 'bin') | Out-Null
    Copy-Item -LiteralPath (Join-Path $Harness "target\$flavor\termorcharnessd.exe") -Destination (Join-Path $staging 'bin\termorcharnessd.exe')

    # The Claude engine needs its bridge beside the daemon; it is built apart, with Bun.
    $sdkManifest = Join-Path $Harness 'claude-sdk\dist\manifest.json'
    if (Test-Path $sdkManifest) {
        $sdk = Get-Content -Raw $sdkManifest | ConvertFrom-Json
        Copy-Item -LiteralPath (Join-Path $Harness "claude-sdk\dist\$($sdk.executable)") -Destination (Join-Path $staging 'bin\termorcharness-claude-sdk.exe')
        # The daemon takes a bridge only with its bridge.json beside it, naming it and its sha256.
        Copy-Item -LiteralPath (Join-Path $Harness 'claude-sdk\dist\bridge.json') -Destination (Join-Path $staging 'bin\bridge.json')
        $bridge = Get-Content -Raw (Join-Path $staging 'bin\bridge.json') | ConvertFrom-Json
        $digest = (Get-FileHash -Algorithm SHA256 (Join-Path $staging 'bin\termorcharness-claude-sdk.exe')).Hash.ToLowerInvariant()
        if ($bridge.executable -ne 'termorcharness-claude-sdk.exe' -or $bridge.sha256 -ne $digest) {
            throw "le bridge.json de $Harness\claude-sdk\dist ne correspond pas au pont : relance bun run build dans claude-sdk"
        }
    } else {
        Write-Host "    pont Claude SDK absent : le moteur Claude ne démarrera pas. Pour l'ajouter : cd $Harness\claude-sdk; bun install; bun run build, puis relance ce script" -ForegroundColor DarkGray
    }

    $manifest = [ordered]@{
        format      = 1
        id          = 'termorcharness'
        name        = 'Termorcharness'
        version     = $build
        launch      = [ordered]@{ protocol = 1; program = 'bin/termorcharnessd.exe'; args = @('--stdio') }
        rpcProtocol = $protocol
    }
    # Without a byte order mark: termorcli reads these two files as plain UTF-8.
    [System.IO.File]::WriteAllText((Join-Path $staging 'harness.json'), ($manifest | ConvertTo-Json -Depth 4) + "`n", $utf8)

    Write-Step "Vérification du protocole RPC du harness $build"
    & $cli check-package $staging
    if ($LASTEXITCODE -ne 0) {
        Remove-Item -LiteralPath $staging -Recurse -Force
        throw "harness refusé par ce termorcli : l'installation précédente reste en place"
    }

    Write-Step "Installation du harness $build"
    New-Item -ItemType Directory -Force (Join-Path $package 'bin') | Out-Null
    foreach ($file in @('bin\termorcharnessd.exe', 'bin\termorcharness-claude-sdk.exe', 'bin\bridge.json')) {
        if (Test-Path (Join-Path $staging $file)) { Copy-Program (Join-Path $staging $file) (Join-Path $package $file) }
    }
    Copy-Item -LiteralPath (Join-Path $staging 'harness.json') -Destination (Join-Path $package 'harness.json') -Force
    # The new termorcli goes in before the pointer moves and before the older packages go: if
    # it cannot be written (a locked file, a full disk), the pair installed before stays whole.
    New-Item -ItemType Directory -Force $binDir | Out-Null
    Copy-Program $cli (Join-Path $binDir 'termorcli.exe')
    [System.IO.File]::WriteAllText((Join-Path $TermorcliHome 'harness\current'), "$name`n", $utf8)
    Remove-Item -LiteralPath $staging -Recurse -Force
    # Only the package just installed stays: the others are no longer reachable from `current`.
    # A package whose daemon is still running is locked on Windows: it goes at the next install.
    Get-ChildItem -LiteralPath (Join-Path $TermorcliHome 'harness') -Directory |
        Where-Object { $_.Name -ne $name -and -not $_.Name.StartsWith('.') -and (Test-Path (Join-Path $_.FullName 'harness.json')) } |
        ForEach-Object { try { Remove-Item -LiteralPath $_.FullName -Recurse -Force -ErrorAction Stop } catch {} }
} else {
    $current = Join-Path $TermorcliHome 'harness\current'
    if (Test-Path $current) {
        # The harness stays: the new termorcli must speak its protocol.
        Write-Step 'Vérification du protocole RPC du harness installé'
        $active = Join-Path $TermorcliHome "harness\$((Get-Content -LiteralPath $current -TotalCount 1).Trim())"
        & $cli check-package $active
        if ($LASTEXITCODE -ne 0) { throw "harness installé refusé par ce termorcli : l'installation précédente reste en place" }
    }
    New-Item -ItemType Directory -Force $binDir | Out-Null
    Copy-Program $cli (Join-Path $binDir 'termorcli.exe')
}

if (-not $NoPath) {
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $entries = @()
    if ($userPath) { $entries = $userPath.Split(';') | Where-Object { $_ } }
    if ($entries -notcontains $binDir) {
        Write-Step "Ajout de $binDir au PATH de l'utilisateur"
        [Environment]::SetEnvironmentVariable('Path', (($entries + $binDir) -join ';'), 'User')
    }
    # This terminal too, without waiting for a new one.
    if (($env:Path.Split(';')) -notcontains $binDir) { $env:Path = "$env:Path;$binDir" }
}

$installed = & (Join-Path $binDir 'termorcli.exe') --version
Write-Host ''
Write-Host "$installed installé dans $binDir" -ForegroundColor Green
if ($NoPath) {
    Write-Host "Lance-le avec : $(Join-Path $binDir 'termorcli.exe')"
} else {
    Write-Host 'Lance-le avec : termorcli   (dans un nouveau terminal si la commande est encore inconnue ici)'
}
