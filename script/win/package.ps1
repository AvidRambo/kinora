# The Windows download: Kinora.exe and libmpv-2.dll in a folder, zipped.
param([string]$Version)
$ErrorActionPreference = 'Stop'
Set-Location C:\build\kinora
Remove-Item -Recurse -Force dist -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force dist\Kinora | Out-Null
Copy-Item target\release\kinora.exe dist\Kinora\Kinora.exe
Copy-Item C:\build\mpv\libmpv-2.dll dist\Kinora\
# The licenses, made on the Mac by script/windows: Kinora's, libmpv's, and the Rust crates compiled in.
New-Item -ItemType Directory -Force dist\Kinora\Licenses | Out-Null
tar -xf licenses.tar -C dist\Kinora\Licenses
Get-ChildItem -Recurse -Force dist\Kinora\Licenses -Filter '._*' | Remove-Item -Force
Compress-Archive -Force -Path dist\Kinora -DestinationPath "dist\Kinora-$Version-windows-x64.zip"
"packed: $((Get-Item "dist\Kinora-$Version-windows-x64.zip").Length) bytes"
