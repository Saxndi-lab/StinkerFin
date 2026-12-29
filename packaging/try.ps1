# Installs, starts and uninstalls StinkerFin on real Windows, before a version is published. Wine is
# more forgiving: 0.5.0 and 0.5.1 started there, but on no Windows PC.
param([Parameter(Mandatory)] [string] $Setup)
$ErrorActionPreference = 'Stop'
$program = "$env:LOCALAPPDATA\Programs\StinkerFin"
$data = "$env:LOCALAPPDATA\StinkerFin"
$exe = "$program\stinkerfin.exe"

$install = Start-Process $Setup '/S' -Wait -PassThru
if ($install.ExitCode -ne 0 -or -not (Test-Path $exe)) { throw "The setup failed with $($install.ExitCode)" }

$app = Start-Process $exe -PassThru
$null = $app.Handle  # Otherwise its exit code is lost.
foreach ($i in 1..60) {
  Start-Sleep 1
  $log = (Get-Content "$data\start.txt" -Raw -ErrorAction Ignore)
  if ($app.HasExited -or $log -match ' Started') { break }
}
Write-Host "start.txt:`n$log"
if ($app.HasExited) { throw ('The app ended with 0x{0:X8}' -f $app.ExitCode) }
if ($log -notmatch ' Started') { throw 'The app did not get as far as showing its window' }
Stop-Process $app
$app.WaitForExit()

# A notification, as for a request that can be watched.
$toast = Start-Process $exe '--notify' -Wait -PassThru -RedirectStandardError "$env:TEMP\notify.txt"
$name = 'HKCU:\Software\Classes\AppUserModelId\StinkerFin'
if (-not (Test-Path $name)) { throw 'The app did not note its name for notifications' }
# The service for them may be off on a server, so this alone doesn't stop anything.
if ($toast.ExitCode -eq 0) { Write-Host 'Windows took the notification' }
else { Write-Host "::warning::The notification failed: $(Get-Content "$env:TEMP\notify.txt" -Raw)" }

# What Windows notes about a program over time, together with another program's.
$other = 'C:\Program Files\Other\other.exe'
$link = [Environment]::GetFolderPath('Programs') + '\StinkerFin.lnk'
$windows = 'HKCU:\Software\Microsoft\Windows\CurrentVersion'
$notes = @(
  @("$windows\Explorer\FeatureUsage\AppSwitched", $exe, $other, 'DWord', 1, 1),
  @("$windows\Explorer\FeatureUsage\ShowJumpView", $exe, $other, 'DWord', 1, 1),
  @('HKCU:\Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\MuiCache', "$exe.FriendlyAppName", "$other.FriendlyAppName", 'String', 'StinkerFin', 'Other'),
  @('HKCU:\Software\Microsoft\Windows NT\CurrentVersion\AppCompatFlags\Compatibility Assistant\Store', $exe, $other, 'String', 'x', 'x'),
  @("$windows\UFH\SHC", '9037', '9036', 'MultiString', @($link, $exe), @('C:\Other.lnk', $other)),
  @("$windows\UFH\SHC", '9038', '9039', 'MultiString', @($link, $exe), @('C:\Else.lnk', $other))
)
foreach ($n in $notes) {
  if (-not (Test-Path $n[0])) { $null = New-Item $n[0] -Force }
  $null = New-ItemProperty $n[0] -Name $n[1] -PropertyType $n[3] -Value $n[4] -Force
  $null = New-ItemProperty $n[0] -Name $n[2] -PropertyType $n[3] -Value $n[5] -Force
}

# It goes on in a copy of itself, and deletes the folder of the settings last.
Start-Process "$program\uninstall.exe" '/S' -Wait
foreach ($i in 1..60) { if (-not (Test-Path $program) -and -not (Test-Path $data)) { break }; Start-Sleep 1 }
Start-Sleep 1
foreach ($path in $program, $data, $link, "$windows\Uninstall\StinkerFin", $name, "$windows\Notifications\Settings\StinkerFin") {
  if (Test-Path $path) { Get-ChildItem $path -Recurse -ErrorAction Ignore | Out-Host; throw "Uninstalling left $path" }
}
foreach ($n in $notes) {
  $names = (Get-Item $n[0]).GetValueNames()
  if ($names -contains $n[1]) { throw "Uninstalling left $($n[1]) in $($n[0])" }
  if ($names -notcontains $n[2]) { throw "Uninstalling removed $($n[2]) in $($n[0]), which is another program's" }
}
Write-Host 'Installed, started and uninstalled without a trace.'
