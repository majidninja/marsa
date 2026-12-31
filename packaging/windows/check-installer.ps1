# Install the MSI without its pages, check what it did, and remove it again.
#   check-installer.ps1 <file.msi>          (needs administrator rights)
param([Parameter(Mandatory)][string]$Msi)
$ErrorActionPreference = 'Stop'
$Msi = (Resolve-Path $Msi).Path
$desktop = "$env:PUBLIC\Desktop\Wharfterm.lnk"
$menu = "$env:ProgramData\Microsoft\Windows\Start Menu\Programs\Wharfterm.lnk"

function Invoke-Msi([string]$Arguments) {
    $p = Start-Process msiexec.exe -Wait -PassThru -ArgumentList "$Arguments /qn /l*v msi.log"
    if ($p.ExitCode -ne 0) { Get-Content msi.log -Tail 60; throw "msiexec $Arguments`: $($p.ExitCode)" }
}
function Assert([bool]$Ok, [string]$What) {
    if (-not $Ok) { throw "failed: $What" }
    Write-Host "ok: $What"
}

# As it comes: Program Files, with a desktop shortcut.
$folder = "$env:ProgramFiles\Wharfterm"
Invoke-Msi "/i `"$Msi`""
foreach ($name in 'wharfterm.exe', 'wharfterm.com', 'LICENSE.txt', 'THIRD-PARTY-LICENSES.txt', 'README.md') {
    Assert (Test-Path "$folder\$name") "$name installed"
}
Assert (Test-Path $menu) 'Start menu shortcut'
Assert (Test-Path $desktop) 'desktop shortcut'
$target = (New-Object -ComObject WScript.Shell).CreateShortcut($desktop).TargetPath
Assert ($target -eq "$folder\wharfterm.exe") "the desktop shortcut opens wharfterm.exe ($target)"
$version = & "$folder\wharfterm.com" --version
Assert ($LASTEXITCODE -eq 0 -and $version -match '^wharfterm \d') "the command line answers: $version"
$bytes = [IO.File]::ReadAllBytes("$folder\wharfterm.exe")
$subsystem = [BitConverter]::ToUInt16($bytes, [BitConverter]::ToInt32($bytes, 0x3c) + 0x5c)
Assert ($subsystem -eq 2) 'wharfterm.exe opens no terminal'
Invoke-Msi "/x `"$Msi`""
Assert (-not (Test-Path "$folder\wharfterm.exe") -and -not (Test-Path $desktop)) 'removed'

# Another folder, no desktop shortcut.
$folder = "$env:SystemDrive\Wharfterm check"
Invoke-Msi "/i `"$Msi`" INSTALLFOLDER=`"$folder`" DESKTOPSHORTCUT=`"`""
Assert (Test-Path "$folder\wharfterm.exe") 'installed in the chosen folder'
Assert (-not (Test-Path $desktop)) 'no desktop shortcut when not wanted'
Invoke-Msi "/x `"$Msi`""
Assert (-not (Test-Path "$folder\wharfterm.exe")) 'removed from the chosen folder'
