$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
$version = ([regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "(\d+\.\d+\.\d+)"')).Groups[1].Value
if (!$version) { throw 'Expected a stable version in Cargo.toml' }
if ((& .\target\release\easyssh.exe version) -notlike "EasySSH $version *") { throw 'Wrong standard build' }
if ((& .\target\release\EasySSH-Local.exe version) -notlike "EasySSH Local $version *") { throw 'Wrong local build' }
$dir = 'target/dist'
New-Item -ItemType Directory -Force $dir | Out-Null
$files = [ordered]@{
    "EasySSH-$version-Setup-x64.exe" = "target/installer/EasySSH-$version-Setup-x64.exe"
    "EasySSH-$version-x64.exe" = 'target/release/easyssh.exe'
    "EasySSH-Local-$version-x64.exe" = 'target/release/EasySSH-Local.exe'
}
$hashes = foreach ($name in $files.Keys) {
    Copy-Item -LiteralPath $files[$name] -Destination "$dir/$name"
    $hash = (Get-FileHash -LiteralPath "$dir/$name" -Algorithm SHA256).Hash.ToLowerInvariant()
    "$hash  $name"
}
($hashes -join "`n") + "`n" | Set-Content "$dir/SHA256SUMS.txt" -Encoding ascii -NoNewline
