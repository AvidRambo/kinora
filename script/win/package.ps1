# The Windows download: Kinora.exe and libmpv-2.dll in a folder, zipped.
param([string]$Version)
$ErrorActionPreference = 'Stop'
Set-Location C:\build\kinora
# Through the long-path form, which also removes names the usual commands cannot (one ending in a dot, say).
if (Test-Path dist) { cmd /c 'rd /s /q "\\?\C:\build\kinora\dist"' }
New-Item -ItemType Directory -Force dist\Kinora | Out-Null
Copy-Item target\release\kinora.exe dist\Kinora\Kinora.exe
Copy-Item C:\build\mpv\libmpv-2.dll dist\Kinora\
# The licenses, made on the Mac by script/windows: Kinora's, libmpv's, and the Rust crates compiled in.
New-Item -ItemType Directory -Force dist\Kinora\Licenses | Out-Null
tar -xf licenses.tar -C dist\Kinora\Licenses
Compress-Archive -Force -Path dist\Kinora -DestinationPath "dist\Kinora-$Version-windows-x64.zip"
"packed: $((Get-Item "dist\Kinora-$Version-windows-x64.zip").Length) bytes"
