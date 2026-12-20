# libmpv for Windows in C:\build\mpv: shinchiro's mpv-dev build (libmpv-2.dll, headers), and mpv.lib for the MSVC
# linker, made from the DLL's own exports.
param([string]$Url)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
New-Item -ItemType Directory -Force C:\build\mpv | Out-Null
Set-Location C:\build\mpv
if (-not (Test-Path libmpv-2.dll)) {
    Invoke-WebRequest $Url -OutFile mpv-dev.7z
    tar -xf mpv-dev.7z
    Remove-Item mpv-dev.7z
}
$vs = & "${env:ProgramFiles(x86)}\Microsoft Visual Studio\Installer\vswhere.exe" -latest -products * -property installationPath
$vcvars = Join-Path $vs 'VC\Auxiliary\Build\vcvars64.bat'
cmd /c "`"$vcvars`" >nul && dumpbin /nologo /exports libmpv-2.dll > exports.txt"
$names = Get-Content exports.txt | ForEach-Object { if ($_ -match '^\s+\d+\s+[0-9A-F]+\s+[0-9A-F]+\s+(mpv_\w+)') { $Matches[1] } }
@('LIBRARY libmpv-2', 'EXPORTS') + $names | Set-Content mpv.def
cmd /c "`"$vcvars`" >nul && lib /nologo /def:mpv.def /machine:x64 /out:mpv.lib"
"mpv ready: $($names.Count) functions"
Get-ChildItem libmpv-2.dll, mpv.lib | Select-Object Name, Length | Format-Table -AutoSize | Out-String
