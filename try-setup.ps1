$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing, UIAutomationClient, UIAutomationTypes
New-Item -ItemType Directory -Force shots | Out-Null
$A = [Windows.Automation.AutomationElement]; $T = [Windows.Automation.TreeScope]
$N = $A::NameProperty; $C = $A::ControlTypeProperty; $CT = [Windows.Automation.ControlType]
Add-Type @'
using System; using System.Runtime.InteropServices;
public static class U {
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(uint f, uint x, uint y, uint d, UIntPtr e);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
}
'@
function Press($e) { # a real mouse click in the middle of a control
  [U]::SetForegroundWindow([IntPtr](Win).Current.NativeWindowHandle) | Out-Null; Start-Sleep -Milliseconds 300
  $q = $e.Current.BoundingRectangle
  [U]::SetCursorPos([int]($q.X + $q.Width / 2), [int]($q.Y + $q.Height / 2)) | Out-Null; Start-Sleep -Milliseconds 200
  [U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); [U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 300 }
function Shot($name) {
  $b = [Windows.Forms.Screen]::PrimaryScreen.Bounds
  $i = New-Object Drawing.Bitmap $b.Width, $b.Height
  [Drawing.Graphics]::FromImage($i).CopyFromScreen($b.Location, [Drawing.Point]::Empty, $b.Size)
  $i.Save("$PWD\shots\$name.png")
}
function Win() { $A::RootElement.FindAll($T::Children, [Windows.Automation.Condition]::TrueCondition) | Where-Object { $_.Current.Name -like 'Marsa*Setup*' } | Select-Object -First 1 }
function Find($pattern, $secs = 30) {
  for ($k = 0; $k -lt $secs * 2; $k++) {
    $w = Win
    if ($w) { foreach ($e in $w.FindAll($T::Descendants, [Windows.Automation.Condition]::TrueCondition)) {
      if ($e.Current.IsEnabled -and ($e.Current.Name -replace '&') -match $pattern -and $e.Current.ClassName -match 'Button') { return $e } } }
    Start-Sleep -Milliseconds 500 }
  Shot 'stuck'; if ($w) { $w.FindAll($T::Descendants, [Windows.Automation.Condition]::TrueCondition) | % { "$($_.Current.ClassName) $($_.Current.IsEnabled) '$($_.Current.Name)'" } | Write-Host }
  throw "no control $pattern" }
function Click($pattern) { Press (Find $pattern); Start-Sleep 2 }
function Msi($a) { $p = Start-Process msiexec -Wait -PassThru -ArgumentList "$a /qn"; if ($p.ExitCode) { throw "msiexec $a $($p.ExitCode)" } }
$msi = "$PWD\marsa-windows-x86_64.msi"; $desk = "$env:PUBLIC\Desktop\Marsa.lnk"
$cond = [Windows.Automation.Condition]::TrueCondition

# 1. Over v0.2.0, through the pages, into another folder.
Invoke-WebRequest -UseBasicParsing https://github.com/majidninja/marsa/releases/download/v0.2.0/marsa-windows-x86_64.msi -OutFile old.msi
Msi "/i `"$PWD\old.msi`""
$p = Start-Process msiexec -PassThru -ArgumentList "/i `"$msi`" /l*v ui.log"
Find '^Next' | Out-Null; Start-Sleep 1; Shot '1-welcome'
Click '^Next'; Shot '2-folder'
$all = (Win).FindAll($T::Descendants, $cond); $all | % { "  $($_.Current.ClassName) '$($_.Current.Name)'" } | Write-Host
$edit = $all | ? { $_.Current.ClassName -match 'Edit' } | Select-Object -First 1
Press $edit; [Windows.Forms.SendKeys]::SendWait('^a'); [Windows.Forms.SendKeys]::SendWait('C:\Tools\Marsa\'); Start-Sleep 1; Shot '2b-folder-typed'
Click '^Next'; Shot '3-shortcuts'
Click '^Back'; Click '^Next'
$box = Find 'desktop'; Write-Host "desktop box: $([U]::SendMessage([IntPtr]$box.Current.NativeWindowHandle, 0xF0, [IntPtr]::Zero, [IntPtr]::Zero))"
Click '^Next'; Shot '4-ready'
Click '^Install'; Find '^Finish' 120 | Out-Null; Start-Sleep 1; Shot '5-done'
Click '^Finish'; $p.WaitForExit(60000) | Out-Null
Write-Host "setup exit: $($p.ExitCode)"
if (-not (Test-Path 'C:\Tools\Marsa\marsa.exe')) { throw 'not in the chosen folder' }
if (Test-Path "$env:ProgramFiles\Marsa\marsa.exe") { throw 'v0.2.0 left behind' }
if (-not (Test-Path $desk)) { throw 'no desktop shortcut' }

# 2. The app from the desktop shortcut: no console may appear with it.
$before = @(Get-Process conhost, OpenConsole, WindowsTerminal -ErrorAction SilentlyContinue).Id
Invoke-Item $desk; Start-Sleep 12; Shot '6-app'
$titles = $A::RootElement.FindAll($T::Children, $cond) | % { "$($_.Current.ClassName) | $($_.Current.Name) | $((Get-Process -Id $_.Current.ProcessId).Name)" }
$titles | Write-Host
$new = @(Get-Process conhost, OpenConsole, WindowsTerminal -ErrorAction SilentlyContinue | ? { $_.Id -notin $before })
"new console processes: $($new.Count) $($new.Name)" | Write-Host
# A local shell in a tab: New tab is the first button of the toolbar after Sessions.
$w = $A::RootElement.FindAll($T::Children, $cond) | ? { $_.Current.Name -eq 'Marsa' } | Select-Object -First 1
$q = $w.Current.BoundingRectangle; [U]::SetForegroundWindow([IntPtr]$w.Current.NativeWindowHandle) | Out-Null
[U]::SetCursorPos([int]$q.X + 165, [int]$q.Y + 80) | Out-Null; Start-Sleep 1
[U]::mouse_event(2, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep -Milliseconds 100; [U]::mouse_event(4, 0, 0, 0, [UIntPtr]::Zero); Start-Sleep 6
[Windows.Forms.SendKeys]::SendWait('echo shell-works{ENTER}'); Start-Sleep 3; Shot '6b-shell'
"windows with a shell open:" | Write-Host
$A::RootElement.FindAll($T::Children, $cond) | % { "  $($_.Current.ClassName) | $($_.Current.Name) | $((Get-Process -Id $_.Current.ProcessId).Name)" } | Write-Host
$m = Get-Process marsa -ErrorAction SilentlyContinue; "marsa running: $([bool]$m)" | Write-Host
$m | Stop-Process -Force; Start-Sleep 1

# 3. The same file again: maintenance pages; then a quiet reinstall remembers the folder.
$p = Start-Process msiexec -PassThru -ArgumentList "/i `"$msi`""
Find '^Next' | Out-Null; Click '^Next'; Shot '7-maintenance'
Click '^Remove'; Shot '8-remove'; Click '^Remove'; Find '^Finish' 60 | Out-Null; Click '^Finish'
if ((Test-Path 'C:\Tools\Marsa\marsa.exe') -or (Test-Path $desk)) { throw 'not removed' }
Write-Host 'all done'
