#requires -Version 5.1
[CmdletBinding()]
param([string]$OutputDir, [switch]$SkipBuild, [switch]$Installer, [string]$IsccPath, [string]$TargetDir)
$ErrorActionPreference = 'Stop'
$repo = Split-Path -Parent $PSScriptRoot
# The version lives once in the root [workspace.package]; every member must inherit it.
function Read-WorkspaceVersion([string]$Path) {
    $text = [IO.File]::ReadAllText($Path)
    if ($text -match '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') { return $Matches[1] }
    throw "Cannot read [workspace.package] version from $Path"
}
$version = Read-WorkspaceVersion (Join-Path $repo 'Cargo.toml')
$mismatch = @()
foreach ($manifest in @('Cargo.toml', 'runtime\Cargo.toml', 'launcher\Cargo.toml', 'crates\protocol\Cargo.toml', 'crates\control\Cargo.toml')) {
    $text = [IO.File]::ReadAllText((Join-Path $repo $manifest))
    if ($text -notmatch '(?m)^version\.workspace\s*=\s*true\s*$') { $mismatch += $manifest }
}
if ($mismatch.Count) { throw "These manifests do not inherit the workspace version ($version): $($mismatch -join ', '). Use 'version.workspace = true'." }
function Find-Iscc {
    if ($IsccPath) {
        if (-not (Test-Path -LiteralPath $IsccPath -PathType Leaf)) { throw "ISCC not found at -IsccPath: $IsccPath" }
        return (Resolve-Path -LiteralPath $IsccPath).Path
    }
    $candidates = @(
        $env:ISCC,
        $(if (${env:ProgramFiles(x86)}) { Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }),
        $(if ($env:ProgramFiles) { Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe' }),
        $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe' })
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return (Resolve-Path -LiteralPath $candidate).Path }
    }
    $command = Get-Command iscc -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    throw 'Inno Setup 6 compiler (ISCC.exe) not found. Install Inno Setup 6, set $env:ISCC, or pass -IsccPath.'
}
# Resolve the compiler before the slow build so a missing tool fails early.
$iscc = if ($Installer) { Find-Iscc } else { $null }
if (-not $OutputDir) { $OutputDir = Join-Path $repo ('dist\autogui-agent-' + (Get-Date -Format 'yyyyMMdd-HHmmss')) }
# Resolve relative paths against the caller's PowerShell location before changing it.
$OutputDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($OutputDir)
if (Test-Path -LiteralPath $OutputDir) { throw "Output already exists: $OutputDir" }
if (Test-Path -LiteralPath "$OutputDir.zip") { throw "Archive already exists: $OutputDir.zip" }
if (-not $TargetDir) { $TargetDir = Join-Path $repo 'target' }
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
if (-not $SkipBuild) {
    Push-Location $repo
    try { & cargo build --release --workspace --all-features --locked --target-dir $TargetDir; if ($LASTEXITCODE -ne 0) { throw 'Build failed' } }
    finally { Pop-Location }
}
# A previous build may still be present, especially with -SkipBuild.
$release = Join-Path $TargetDir 'release'
$launcher = Join-Path $release 'autogui-control.exe'
$info = & $launcher --version --json | ConvertFrom-Json
if ($LASTEXITCODE -ne 0 -or $info.version -cne $version) {
    throw "Expected launcher $version in $release, found '$($info.version)'. Rebuild without -SkipBuild."
}
$runtime = & $launcher __runtime-version
if ($LASTEXITCODE -ne 0 -or $runtime -cne $version) {
    throw "Expected runtime $version in $release, found '$runtime'. Rebuild without -SkipBuild."
}
New-Item -ItemType Directory -Path $OutputDir | Out-Null
foreach ($name in @('autogui-control.exe','autogui_runtime.dll')) {
    Copy-Item -LiteralPath (Join-Path $release $name) -Destination $OutputDir
}
foreach ($name in @('install.ps1','uninstall.ps1','install.cmd','ConfigEditor.cs')) {
    Copy-Item -LiteralPath (Join-Path $repo "installer\$name") -Destination $OutputDir
}
# Never ship local runtime.json, backups, or other unlisted Skill files.
foreach ($name in @('SKILL.md','agents\openai.yaml','references\cli.md')) {
    $relative = "skills\autogui-control\$name"
    $dest = Join-Path $OutputDir $relative
    New-Item -ItemType Directory -Path (Split-Path -Parent $dest) -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $repo $relative) -Destination $dest
}
New-Item -ItemType Directory -Path (Join-Path $OutputDir 'docs') | Out-Null
foreach ($name in @('agent-installation.md','recognition-app-control.md','screensaver.md','virtual-display.md','headless.md','performance.md','ui-automation.md','vision.md')) {
    Copy-Item -LiteralPath (Join-Path $repo "docs\$name") -Destination (Join-Path $OutputDir 'docs')
}
New-Item -ItemType Directory -Path (Join-Path $OutputDir 'scripts') | Out-Null
foreach ($name in @('virtual-display.ps1','rdp-to-console.ps1')) {
    Copy-Item -LiteralPath (Join-Path $repo "scripts\$name") -Destination (Join-Path $OutputDir 'scripts')
}
Copy-Item -LiteralPath (Join-Path $repo 'crates\protocol\src\tools.json') -Destination (Join-Path $OutputDir 'docs\mcp-tools.json')
Copy-Item -LiteralPath (Join-Path $repo 'README.md') -Destination $OutputDir
Copy-Item -LiteralPath (Join-Path $repo 'LICENSE') -Destination $OutputDir
$files = @(Get-ChildItem -LiteralPath $OutputDir -Recurse -File | ForEach-Object {
    @{path=$_.FullName.Substring($OutputDir.Length + 1);sha256=(Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash;bytes=$_.Length}
})
$utf8 = New-Object System.Text.UTF8Encoding($false)
[IO.File]::WriteAllText((Join-Path $OutputDir 'payload.json'), (@{version=1;files=$files} | ConvertTo-Json -Depth 6), $utf8)
$sums = @($files | ForEach-Object { "$($_.sha256)  $($_.path)" })
$sums += "$((Get-FileHash -LiteralPath (Join-Path $OutputDir 'payload.json') -Algorithm SHA256).Hash)  payload.json"
[IO.File]::WriteAllLines((Join-Path $OutputDir 'SHA256SUMS.txt'), $sums, $utf8)
Compress-Archive -Path (Join-Path $OutputDir '*') -DestinationPath "$OutputDir.zip"
Get-Item -LiteralPath "$OutputDir.zip" | Select-Object FullName,Length
if ($Installer) {
    # Setup goes next to the payload directory's parent, not inside the payload.
    $distDir = Split-Path -Parent $OutputDir
    $issPath = Join-Path $repo 'installer\autogui.iss'
    & $iscc /Qp "/DAppVersion=$version" "/DPackageDir=$OutputDir" "/DOutputDir=$distDir" $issPath
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup compilation failed (exit $LASTEXITCODE)" }
    $setup = Join-Path $distDir "AutoGui-$version-setup.exe"
    Get-Item -LiteralPath $setup | Select-Object FullName,Length
    Write-Host "SHA256 $((Get-FileHash -LiteralPath $setup -Algorithm SHA256).Hash)  $setup"
}
