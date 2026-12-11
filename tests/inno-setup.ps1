# Compiles installer/autogui.iss with a throwaway AppId and installs only into
# disposable .agent fixtures with no agent-host tasks. It never uses the real
# profile or the default %LOCALAPPDATA%\Programs\AutoGui directory.
[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$PackageRoot, [string]$IsccPath)
$ErrorActionPreference='Stop'
$repo=Split-Path -Parent $PSScriptRoot
function Assert($Condition,[string]$Message) { if (-not $Condition) { throw $Message } }
function Find-Iscc {
    if ($IsccPath) { return $IsccPath }
    $candidates=@(
        $env:ISCC,
        $(if ($env:LOCALAPPDATA) { Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe' }),
        $(if (${env:ProgramFiles(x86)}) { Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe' }),
        $(if ($env:ProgramFiles) { Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe' })
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
    }
    throw 'ISCC.exe not found; pass -IsccPath.'
}
function Run-Setup([string]$File,[string[]]$Options) {
    $arguments=(@('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART') + $Options) -join ' '
    return (Start-Process -FilePath $File -ArgumentList $arguments -Wait -PassThru).ExitCode
}
$PackageRoot=[IO.Path]::GetFullPath($PackageRoot)
Assert (Test-Path -LiteralPath (Join-Path $PackageRoot 'install.ps1')) 'PackageRoot lacks install.ps1'
Assert (Test-Path -LiteralPath (Join-Path $PackageRoot 'payload.json')) 'PackageRoot lacks payload.json'
$iscc=Find-Iscc
$fixture=Join-Path $repo ('.agent\inno-test-'+[guid]::NewGuid().ToString('N'))
$program=Join-Path $fixture 'program'
$appId=[guid]::NewGuid().ToString().ToUpperInvariant()
$version='0.0.0-test'
New-Item -ItemType Directory -Path $fixture -Force | Out-Null
& $iscc /Qp "/DAppVersion=$version" "/DAppIdGuid=$appId" "/DPackageDir=$PackageRoot" "/DOutputDir=$fixture" (Join-Path $repo 'installer\autogui.iss')
Assert ($LASTEXITCODE -eq 0) "ISCC failed with exit $LASTEXITCODE"
$setup=Join-Path $fixture "AutoGui-$version-setup.exe"
Assert (Test-Path -LiteralPath $setup) 'Setup executable was not produced'
$uninstaller="$program.setup\unins000.exe"
$registryKey="HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\{$appId}_is1"

# Fresh install: no tasks, so install.ps1 receives no host lists.
$code=Run-Setup $setup @("/DIR=""$program""","/LOG=""$(Join-Path $fixture 'install-1.log')""")
Assert ($code -eq 0) "Install exited $code; see install-1.log"
# RedirectionGuard=no: install.ps1 must be able to follow user junctions (the Codex CLI path is one).
Assert (-not (Select-String -LiteralPath (Join-Path $fixture 'install-1.log') -Pattern 'RedirectionGuard status for current process: Enabled' -Quiet)) 'Setup enabled RedirectionGuard'
Assert (Test-Path -LiteralPath (Join-Path $program 'autogui-control.exe')) 'Launcher not installed'
Assert (Test-Path -LiteralPath (Join-Path $program 'autogui_runtime.dll')) 'Runtime DLL not installed'
Assert (Test-Path -LiteralPath (Join-Path $program '.install\manifest.json')) 'Manifest not written by install.ps1'
Assert (-not (Test-Path -LiteralPath (Join-Path $program 'unins000.exe'))) 'Inno wrote into the program directory'
Assert (Test-Path -LiteralPath $uninstaller) 'Uninstaller not written beside the program directory'
Assert (Test-Path -LiteralPath $registryKey) 'Per-user uninstall registration missing'
& (Join-Path $program 'autogui-control.exe') --help | Out-Null
Assert ($LASTEXITCODE -eq 0) 'Installed launcher --help failed'

# Upgrade over the same AppId: Inno runs the old uninstaller, then install.ps1 reinstalls.
$code=Run-Setup $setup @("/DIR=""$program""","/LOG=""$(Join-Path $fixture 'install-2.log')""")
Assert ($code -eq 0) "Upgrade exited $code; see install-2.log"
Assert (Test-Path -LiteralPath (Join-Path $program 'autogui-control.exe')) 'Upgrade did not reinstall the launcher'
Assert (Test-Path -LiteralPath (Join-Path $program '.install\manifest.json')) 'Upgrade did not write a manifest'

# Uninstall removes manifest-owned files and retains recovery data as documented.
$code=Run-Setup $uninstaller @()
Assert ($code -eq 0) "Uninstall exited $code"
Assert (-not (Test-Path -LiteralPath (Join-Path $program 'autogui-control.exe'))) 'Uninstall left the launcher'
Assert (-not (Test-Path -LiteralPath (Join-Path $program '.install'))) 'Uninstall left the manifest directory'
Assert (-not (Test-Path -LiteralPath "$program.setup")) 'Uninstaller data remained'
Assert (-not (Test-Path -LiteralPath $registryKey)) 'Uninstall left the registration'
$recovery=@(Get-ChildItem -LiteralPath $fixture -Directory -Filter 'program.recovery-*')
Assert ($recovery.Count -ge 1) 'Recovery backups were not retained'

# Setup started from a PowerShell 7 terminal inherits PowerShell 7's PSModulePath,
# and Windows PowerShell 5.1 then cannot load Get-FileHash in install.ps1 or
# uninstall.ps1. (pwsh cleans the path only for a powershell.exe it starts
# itself.) Install, upgrade (which runs the old uninstall.ps1) and uninstall are
# started from pwsh exactly as a user would; skipped when pwsh is not installed.
$pwsh=Get-Command pwsh.exe -ErrorAction SilentlyContinue
$ps7Result='PowerShell 7 launch skipped (no pwsh)'
if ($pwsh) {
    function Run-SetupFromPwsh([string]$File,[string[]]$Options) {
        $env:AUTOGUI_TEST_SETUP=$File
        $env:AUTOGUI_TEST_SETUP_ARGS=(@('/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART') + $Options) -join ' '
        try {
            & $pwsh.Source -NoProfile -NonInteractive -Command 'exit (Start-Process -FilePath $env:AUTOGUI_TEST_SETUP -ArgumentList $env:AUTOGUI_TEST_SETUP_ARGS -Wait -PassThru).ExitCode'
            return $LASTEXITCODE
        } finally {
            Remove-Item Env:AUTOGUI_TEST_SETUP, Env:AUTOGUI_TEST_SETUP_ARGS -ErrorAction SilentlyContinue
        }
    }
    $ps7=Join-Path $fixture 'program-ps7'
    $code=Run-SetupFromPwsh $setup @("/DIR=""$ps7""","/LOG=""$(Join-Path $fixture 'install-ps7-1.log')""")
    Assert ($code -eq 0) "Install started from pwsh exited $code; see install-ps7-1.log"
    $code=Run-SetupFromPwsh $setup @("/DIR=""$ps7""","/LOG=""$(Join-Path $fixture 'install-ps7-2.log')""")
    Assert ($code -eq 0) "Upgrade started from pwsh exited $code; see install-ps7-2.log"
    Assert (-not (Select-String -LiteralPath (Join-Path $fixture 'install-ps7-2.log') -Pattern 'uninstall.ps1 did not complete' -Quiet)) 'Old uninstall.ps1 failed during the upgrade started from pwsh'
    Assert (@(Get-ChildItem -LiteralPath $fixture -Directory -Filter 'program-ps7.preserved-*').Count -eq 0) 'Upgrade started from pwsh moved the old install aside'
    Assert (Test-Path -LiteralPath (Join-Path $ps7 '.install\manifest.json')) 'Upgrade started from pwsh did not write a manifest'
    $code=Run-SetupFromPwsh "$ps7.setup\unins000.exe" @()
    Assert ($code -eq 0) "Uninstall started from pwsh exited $code"
    Assert (-not (Test-Path -LiteralPath (Join-Path $ps7 '.install'))) 'Uninstall started from pwsh left the manifest'
    $ps7Result='PowerShell 7 launch'
}

# Partial-uninstall leftovers: a modified program file keeps the manifest and
# uninstall.ps1 removes itself. Silent Setup refuses by default and, with
# /PRESERVELEFTOVERS=1, moves the directory aside and installs cleanly.
$leftover=Join-Path $fixture 'program-leftover'
$code=Run-Setup $setup @("/DIR=""$leftover""","/LOG=""$(Join-Path $fixture 'install-leftover-1.log')""")
Assert ($code -eq 0) "Leftover fixture install exited $code"
Add-Content -LiteralPath (Join-Path $leftover 'autogui-control.exe') -Value 'modified' -Encoding ASCII
& powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $leftover 'uninstall.ps1') -InstallDir $leftover | Out-Null
Assert (Test-Path -LiteralPath (Join-Path $leftover '.install\manifest.json')) 'Fixture did not reproduce a partial uninstall'
Assert (-not (Test-Path -LiteralPath (Join-Path $leftover 'uninstall.ps1'))) 'Fixture uninstall.ps1 unexpectedly remained'
$code=Run-Setup $setup @("/DIR=""$leftover""","/LOG=""$(Join-Path $fixture 'install-leftover-2.log')""")
Assert ($code -ne 0) 'Leftover install without consent unexpectedly succeeded'
Assert (Test-Path -LiteralPath (Join-Path $leftover '.install\manifest.json')) 'Refused install changed leftovers'
$code=Run-Setup $setup @("/DIR=""$leftover""","/PRESERVELEFTOVERS=1","/LOG=""$(Join-Path $fixture 'install-leftover-3.log')""")
Assert ($code -eq 0) "Leftover install with /PRESERVELEFTOVERS=1 exited $code; see install-leftover-3.log"
$preserved=@(Get-ChildItem -LiteralPath $fixture -Directory -Filter 'program-leftover.preserved-*')
Assert ($preserved.Count -eq 1) 'Leftovers were not moved to a .preserved sibling'
Assert ((Get-Content -LiteralPath (Join-Path $preserved[0].FullName 'autogui-control.exe') -Raw) -match 'modified') 'Preserved file changed'
& (Join-Path $leftover 'autogui-control.exe') --help | Out-Null
Assert ($LASTEXITCODE -eq 0) 'Reinstalled launcher --help failed'
$code=Run-Setup "$leftover.setup\unins000.exe" @()
Assert ($code -eq 0) "Leftover fixture uninstall exited $code"

# Failure path: a pre-existing file makes install.ps1 refuse; Setup must exit non-zero
# and leave that file untouched.
$collision=Join-Path $fixture 'program-collision'
New-Item -ItemType Directory -Path $collision -Force | Out-Null
Set-Content -LiteralPath (Join-Path $collision 'user-file.txt') -Value 'keep' -Encoding ASCII
$code=Run-Setup $setup @("/DIR=""$collision""","/LOG=""$(Join-Path $fixture 'install-collision.log')""")
Assert ($code -ne 0) 'Collision install unexpectedly succeeded'
Assert (-not (Test-Path -LiteralPath (Join-Path $collision 'autogui-control.exe'))) 'Collision left program files'
Assert ((Get-Content -LiteralPath (Join-Path $collision 'user-file.txt') -Raw).Trim() -eq 'keep') 'Collision changed user file'
Write-Host "PASS inno-setup: test AppId $appId, fresh install, upgrade, uninstall, $ps7Result, partial-uninstall leftovers, collision exit $code; isolated fixture $fixture"
