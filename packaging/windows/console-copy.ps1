# Make marsa.com from marsa.exe: the same program, marked as a console program.
# Windows shows no terminal for marsa.exe; typing `marsa` in a terminal finds
# marsa.com first, which prints there and is waited for.
#   console-copy.ps1 <folder with marsa.exe>
param([Parameter(Mandatory)][string]$Dir)
$ErrorActionPreference = 'Stop'
$Dir = (Resolve-Path $Dir).Path
$bytes = [IO.File]::ReadAllBytes("$Dir\marsa.exe")
$pe = [BitConverter]::ToInt32($bytes, 0x3c)
if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x4550) { throw 'marsa.exe: not a PE file' }
# The Subsystem field of the optional header: 2 is a window program, 3 a console one.
$field = $pe + 0x5c
$subsystem = [BitConverter]::ToUInt16($bytes, $field)
if ($subsystem -ne 2) { throw "marsa.exe: subsystem $subsystem, so Windows would open a terminal with it" }
$bytes[$field] = 3
[IO.File]::WriteAllBytes("$Dir\marsa.com", $bytes)
