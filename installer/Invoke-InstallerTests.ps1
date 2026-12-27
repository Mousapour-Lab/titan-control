<#
Automated installer tests for TITAN Control (private prototype).
Runs on a GitHub-hosted Windows runner. Each test is recorded; the script exits 1 if any test fails.
Scope: silent install, launch from Start Menu, settings preservation, upgrade over an existing install,
optional desktop shortcut, uninstall. It is NOT a physical Windows 11 laptop validation.
#>
param(
  [Parameter(Mandatory)] [string] $Installer,
  [Parameter(Mandatory)] [string] $UpgradeInstaller,
  [Parameter(Mandatory)] [string] $ExpectedVersion,
  [Parameter(Mandatory)] [string] $UpgradeVersion,
  [Parameter(Mandatory)] [string] $ResultsPath,
  [Parameter(Mandatory)] [string] $LogDir
)

$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Force -Path $LogDir | Out-Null
$LogDir = (Resolve-Path -LiteralPath $LogDir).Path  # absolute: the uninstaller may resolve relative /LOG paths differently
$AppId = '{E72541E5-1C64-4455-AE82-8DA4EF533559}_is1'
$AppName = 'TITAN Control'
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\TITAN Control'
$exe = Join-Path $installDir 'TITAN Control.exe'
$startLnk = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\TITAN Control\TITAN Control.lnk'
$desktopLnk = Join-Path ([Environment]::GetFolderPath('Desktop')) 'TITAN Control.lnk'
$settingsDir = Join-Path $env:APPDATA 'TITAN Control'
$settings = Join-Path $settingsDir 'settings.toml'
$uninstallKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\$AppId"

$results = New-Object System.Collections.Generic.List[object]
$script:lastApp = $null

# GitHub shows at most 10 notice annotations per step, so all report text is buffered and
# flushed as at most 9 chunked annotations at the end of the run.
$script:report = New-Object System.Collections.Generic.List[string]
function Add-Report([string]$Line) { $script:report.Add($Line) }
trap { Add-Report ("FATAL: " + $_.Exception.Message); Flush-Report; exit 1 }
function Flush-Report {
  $text = $script:report -join "`n"
  $size = 3000
  $chunks = @()
  for ($off = 0; $off -lt $text.Length; $off += $size) {
    $len = [Math]::Min($size, $text.Length - $off)
    $chunks += $text.Substring($off, $len)
  }
  if ($chunks.Count -gt 9) { $chunks = $chunks[0..8] + '[report truncated]' }
  $n = 0
  foreach ($c in $chunks) {
    $n++
    $esc = ($c -replace '%', '%25' -replace "`r", '%0D' -replace "`n", '%0A')
    Write-Output "::notice title=installer-report-$n::$esc"
  }
}

function Add-Result([string]$Name, [bool]$Pass, [string]$Detail) {
  $status = if ($Pass) { 'PASS' } else { 'FAIL' }
  Write-Host ("[{0}] {1} - {2}" -f $status, $Name, $Detail)
  $results.Add([pscustomobject]@{ name = $Name; status = $status; detail = $Detail })
  Add-Report ("[{0}] {1} - {2}" -f $status, $Name, $Detail)
}

function Test-Step([string]$Name, [scriptblock]$Body) {
  try {
    $detail = & $Body
    if ($null -eq $detail) { $detail = 'ok' }
    Add-Result $Name $true ([string]$detail)
  } catch {
    Add-Result $Name $false $_.Exception.Message
  }
}

function Emit-Note([string]$Title, [string]$Text) { Add-Report "--- $Title ---"; Add-Report $Text }

function Invoke-Setup([string]$Path, [string[]]$Extra, [string]$LogName) {
  $args = @('/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-', "/LOG=$(Join-Path $LogDir $LogName)") + $Extra
  $p = Start-Process -FilePath $Path -ArgumentList $args -Wait -PassThru
  if ($p.ExitCode -ne 0) {
    $log = Join-Path $LogDir $LogName
    if (Test-Path $log) { Emit-Note "log-tail-$LogName" ((Get-Content $log -Tail 40) -join "`n") }
  }
  return $p.ExitCode
}

function Get-Hash([string]$Path) { (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash }

function Get-InstalledVersion {
  $item = Get-ItemProperty -Path $uninstallKey -ErrorAction SilentlyContinue
  if ($item) { return [string]$item.DisplayVersion } else { return $null }
}

function Start-AppFromStartMenu {
  $before = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe }).Count
  Start-Process -FilePath $startLnk
  $proc = $null
  for ($i = 0; $i -lt 60 -and -not $proc; $i++) {
    Start-Sleep -Milliseconds 500
    $proc = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -eq $exe } | Select-Object -First 1
  }
  if (-not $proc) { throw 'process did not start from Start Menu shortcut' }
  $script:lastApp = $proc
  # Wait for the main window (GUI started) for up to 30 s.
  for ($i = 0; $i -lt 60; $i++) {
    $proc.Refresh()
    if ($proc.MainWindowHandle -ne 0) { break }
    Start-Sleep -Milliseconds 500
  }
  return $proc
}

function Stop-AppGracefully {
  if ($script:lastApp) {
    $p = $script:lastApp
    $p.Refresh()
    if (-not $p.HasExited) {
      $null = $p.CloseMainWindow()
      if (-not $p.WaitForExit(10000)) { $p.Kill(); $p.WaitForExit(5000) | Out-Null; return 'forced' }
      return 'graceful'
    }
  }
  return 'already-exited'
}

# ---------- Pre-state ----------
Test-Step 'T00 clean pre-state (not installed, no settings)' {
  if (Test-Path $exe) { throw "already installed at $exe" }
  if (Test-Path $settings) { throw 'settings already exist' }
  'not installed; no settings file'
}

# ---------- T01-T04 install ----------
$code1 = Invoke-Setup $Installer @() 'install-1.log'
Test-Step 'T01 silent per-user install exits 0' {
  if ($code1 -ne 0) { throw "exit code $code1" }
  "exit 0 (installer $((Split-Path $Installer -Leaf)))"
}
Test-Step 'T02 installed files and uninstall registration' {
  if (-not (Test-Path $exe)) { throw "missing $exe" }
  if (-not (Test-Path (Join-Path $installDir 'THIRD_PARTY_NOTICES.md'))) { throw 'missing notices' }
  $v = Get-InstalledVersion
  if ($v -ne $ExpectedVersion) { throw "DisplayVersion '$v' != '$ExpectedVersion'" }
  "exe present; DisplayVersion $v; per-user HKCU key"
}
Test-Step 'T03 Start Menu shortcut targets installed exe' {
  if (-not (Test-Path $startLnk)) { throw "missing $startLnk" }
  $target = (New-Object -ComObject WScript.Shell).CreateShortcut($startLnk).TargetPath
  if ($target -ne $exe) { throw "target '$target'" }
  "target ok"
}
Test-Step 'T04 desktop shortcut absent by default' {
  if (Test-Path $desktopLnk) { throw 'desktop shortcut created without selecting the task' }
  'absent (default)'
}

# ---------- T05-T07 launch and first-run settings ----------
Test-Step 'T05 app launches from Start Menu and stays running 15 s' {
  $proc = Start-AppFromStartMenu
  Start-Sleep -Seconds 15
  $proc.Refresh()
  if ($proc.HasExited) { throw "exited with code $($proc.ExitCode)" }
  $title = $proc.MainWindowTitle
  if ($proc.MainWindowHandle -eq 0) { throw 'no main window handle after 30 s' }
  "running pid $($proc.Id); window title '$title'"
}
Test-Step 'T06 app closes gracefully (or is reported)' {
  $how = Stop-AppGracefully
  if ($how -eq 'forced') { throw 'did not exit after CloseMainWindow; forced kill' }
  $how
}
Test-Step 'T07 first run created settings in %APPDATA%\TITAN Control' {
  if (-not (Test-Path $settings)) { throw "missing $settings" }
  'settings.toml created by app'
}

# ---------- T08 sentinel user settings ----------
$sentinel = "# installer-test-sentinel`nlanguage = `"en`"`nstart_minimized = false`nlaunch_at_startup = false`n"
Test-Step 'T08 write user-settings sentinel' {
  Set-Content -LiteralPath $settings -Value $sentinel -Encoding UTF8 -NoNewline
  $script:hashBefore = Get-Hash $settings
  "sha256 $script:hashBefore"
}

# ---------- T09-T11 upgrade over existing install ----------
$codeU = Invoke-Setup $UpgradeInstaller @() 'upgrade-1.log'
Test-Step 'T09 upgrade install over existing version exits 0' {
  if ($codeU -ne 0) { throw "exit code $codeU" }
  $v = Get-InstalledVersion
  if ($v -ne $UpgradeVersion) { throw "DisplayVersion '$v' != '$UpgradeVersion'" }
  $count = @(Get-ChildItem 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall' | Where-Object { $_.PSChildName -eq $AppId }).Count
  if ($count -ne 1) { throw "uninstall entries: $count" }
  "upgraded to $v; single uninstall entry"
}
Test-Step 'T10 user settings preserved across upgrade (sha256 unchanged)' {
  $h = Get-Hash $settings
  if ($h -ne $script:hashBefore) { throw "hash changed $script:hashBefore -> $h" }
  'unchanged'
}
Test-Step 'T11 desktop shortcut still absent after upgrade (default)' {
  if (Test-Path $desktopLnk) { throw 'desktop shortcut appeared' }
  'absent'
}

# ---------- T12 optional desktop shortcut ----------
$codeD = Invoke-Setup $UpgradeInstaller @('/TASKS=desktopicon') 'upgrade-desktop.log'
Test-Step 'T12 selecting desktopicon task creates desktop shortcut' {
  if ($codeD -ne 0) { throw "exit code $codeD" }
  if (-not (Test-Path $desktopLnk)) { throw 'desktop shortcut missing after selecting task' }
  'present when selected'
}

# ---------- T13 launch after upgrade ----------
Test-Step 'T13 app launches after upgrade and stays running 10 s' {
  $proc = Start-AppFromStartMenu
  Start-Sleep -Seconds 10
  $proc.Refresh()
  if ($proc.HasExited) { throw "exited with code $($proc.ExitCode)" }
  $how = Stop-AppGracefully
  if ($how -eq 'forced') { throw 'forced kill after upgrade' }
  "running after upgrade; close $how"
}

# ---------- T14-T16 uninstall ----------
$uninst = Get-ChildItem -Path $installDir -Filter 'unins*.exe' -ErrorAction SilentlyContinue | Select-Object -First 1
Add-Report ("pre-uninstall: installDir files = " + ((Get-ChildItem -Path $installDir -Recurse -ErrorAction SilentlyContinue | ForEach-Object { $_.FullName.Substring($installDir.Length) }) -join '; '))
$running = @(Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.Path -and $_.Path.StartsWith($installDir, [StringComparison]::OrdinalIgnoreCase) } | ForEach-Object { "$($_.ProcessName)#$($_.Id)" })
Add-Report ("pre-uninstall: processes under installDir = " + ($running -join ', '))
Add-Report ("pre-uninstall: uninstaller = " + $(if ($uninst) { $uninst.FullName } else { 'NOT FOUND' }))
$codeX = if ($uninst) { Invoke-Setup $uninst.FullName @() 'uninstall.log' } else { -1 }
Test-Step 'T14 silent uninstall exits 0 and removes program files' {
  if ($codeX -ne 0) { throw "exit code $codeX" }
  if (Test-Path $exe) { throw 'exe still present' }
  if (Test-Path $installDir) { throw 'install directory still present' }
  'program files removed'
}
Test-Step 'T15 uninstall removes shortcuts and registration' {
  if (Test-Path $startLnk) { throw 'Start Menu shortcut remains' }
  if (Test-Path $desktopLnk) { throw 'desktop shortcut remains' }
  if (Test-Path $uninstallKey) { throw 'uninstall registration remains' }
  'shortcuts and registration removed'
}
Test-Step 'T16 uninstall preserves user settings (sha256 unchanged)' {
  if (-not (Test-Path $settings)) { throw "settings were deleted: $settings" }
  $h = Get-Hash $settings
  if ($h -ne $script:hashBefore) { throw "hash changed $script:hashBefore -> $h" }
  'settings.toml preserved'
}

# ---------- Environment evidence ----------
$nvidia = Get-Command nvidia-smi -ErrorAction SilentlyContinue
$env_info = [pscustomobject]@{
  os = (Get-CimInstance Win32_OperatingSystem).Caption
  osVersion = (Get-CimInstance Win32_OperatingSystem).Version
  nvidiaSmiPresent = [bool]$nvidia
  gpus = @(Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name })
}

$failed = @($results | Where-Object { $_.status -eq 'FAIL' }).Count
Add-Report '--- summary ---'
Add-Report ("total=$($results.Count) failed=$failed")
Flush-Report
$summary = [pscustomobject]@{
  total = $results.Count
  passed = $results.Count - $failed
  failed = $failed
  environment = $env_info
  tests = $results
}
$summary | ConvertTo-Json -Depth 6 | Set-Content -LiteralPath $ResultsPath -Encoding UTF8
Write-Host "Installer tests: $($results.Count) total, $failed failed"
if ($failed -gt 0) { exit 1 }
exit 0
