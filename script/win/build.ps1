# cargo build --release of Kinora in C:\build\kinora, linked against C:\build\mpv.
$env:MPV_DIR = 'C:\build\mpv'
Set-Location C:\build\kinora
& "$env:USERPROFILE\.cargo\bin\cargo.exe" build --release 2>&1 | ForEach-Object { "$_" } | Select-Object -Last 30
"exit: $LASTEXITCODE"
