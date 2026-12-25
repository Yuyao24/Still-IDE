<#
  Checks on Windows, with the installer that was just built, that uninstalling from Windows' own
  Installed Apps takes away the still command and the File Explorer entries, that an update doesn't,
  and what happens to saved passwords. It installs and removes Still for the current user, so it only
  runs on GitHub's machines. The test "the_real_script_..." in src-tauri/src/uninstall.rs comes after
  it, and needs the copy of Still and the made-up entries this leaves behind.
#>
$ErrorActionPreference = "Stop"
if (-not $env:GITHUB_ACTIONS) { Write-Output "This installs and uninstalls Still, so it only runs on GitHub's machines."; exit 1 }

$installer = @(Get-ChildItem "$PSScriptRoot\..\src-tauri\target\release\bundle\nsis\*-setup.exe")
if ($installer.Count -ne 1) { throw "Expected one installer, found $($installer.Count)." }
$dir = "$env:LOCALAPPDATA\Still"
$exe = "$dir\still-ide.exe"
$command = "$env:LOCALAPPDATA\Microsoft\WindowsApps\still.cmd"
$entries = @("Directory\shell\Still", "Directory\Background\shell\Still", "Still.Source", "Applications\still-ide.exe") | ForEach-Object { "HKCU:\Software\Classes\$_" }
$credentials = @("openai-api-key.dev.still.editor", "runenv:v2:0011.dev.still.editor")
$others = "openai-api-key.dev.still.editor.other"

function Check([string]$Name, [bool]$Ok) { if ($Ok) { Write-Output "PASS $Name" } else { throw "FAIL $Name" } }
function Wait-Until([scriptblock]$Done) { for ($i = 0; $i -lt 120; $i++) { if (& $Done) { return $true }; Start-Sleep -Milliseconds 500 }; return $false }
function Test-Credential([string]$Name) { [bool](& cmdkey.exe /list | Select-String -SimpleMatch -Pattern "target=$Name" | Where-Object { $_.Line.Trim().EndsWith($Name) }) }
function Test-ListedForPython { $key = Get-Item "HKCU:\Software\Classes\.py\OpenWithProgids" -ErrorAction SilentlyContinue; [bool]($key -and $key.Property -contains "Still.Source") }
function Install {
  $done = Start-Process -FilePath $installer[0].FullName -ArgumentList "/S" -Wait -PassThru
  Check "Still installs" ($done.ExitCode -eq 0 -and (Test-Path -LiteralPath $exe))
  # Still adds the command and the entries itself when it starts.
  $app = Start-Process -FilePath $exe -PassThru
  Check "starting Still adds the command and the entries" (Wait-Until { (Test-Path -LiteralPath $command) -and -not ($entries | Where-Object { -not (Test-Path -LiteralPath $_) }) -and (Test-ListedForPython) })
  Stop-Process -Id $app.Id -Force; $app.WaitForExit()
}
function Uninstall([string]$Options) {
  # _?= keeps the uninstaller in place, so it can be waited for.
  $done = Start-Process -FilePath "$dir\uninstall.exe" -ArgumentList "/S $Options _?=$dir" -Wait -PassThru
  Check "Windows' uninstaller finishes" ($done.ExitCode -eq 0 -and -not (Test-Path -LiteralPath $exe))
}

foreach ($name in $credentials + $others) { & cmdkey.exe "/generic:$name" /user:made-up /pass:made-up | Out-Null; Check "a made-up entry is saved" (Test-Credential $name) }

Install
Uninstall ""
Check "the still command is gone" (-not (Test-Path -LiteralPath $command))
foreach ($entry in $entries) { Check "$entry is gone" (-not (Test-Path -LiteralPath $entry)) }
Check "Still is not listed for .py files" (-not (Test-ListedForPython))
Check "saved passwords stay when the box isn't ticked" (Test-Credential $credentials[0])

Install
Uninstall "/UPDATE"
Check "an update leaves the command and the entries" ((Test-Path -LiteralPath $command) -and (Test-Path -LiteralPath $entries[0]))

Install
# What the uninstaller runs when the box is ticked (a silent run can't tick it).
$done = Start-Process -FilePath $exe -ArgumentList "--before-uninstall --saved-secrets" -Wait -PassThru
Check "the ticked box removes saved passwords" ($done.ExitCode -eq 0 -and -not ($credentials | Where-Object { Test-Credential $_ }))
Check "and nobody else's" (Test-Credential $others)

# For the Rust test that follows.
Install
foreach ($name in $credentials) { & cmdkey.exe "/generic:$name" /user:made-up /pass:made-up | Out-Null }
