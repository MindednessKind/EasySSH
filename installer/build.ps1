param([switch]$SkipBuild)
$ErrorActionPreference = 'Stop'
Set-Location (Split-Path $PSScriptRoot)
if (!$SkipBuild) {
    cargo build --locked --release
    if ($LASTEXITCODE) { throw 'Rust build failed' }
}
$version = ([regex]::Match((Get-Content Cargo.toml -Raw), '(?m)^version = "([^"]+)"')).Groups[1].Value
$app = "target\release\easyssh.exe"
if ((& ".\$app" version) -notlike "EasySSH $version *") { throw 'Unexpected app version' }
$dir = 'target\installer'
New-Item -ItemType Directory -Force $dir | Out-Null
"[assembly: System.Reflection.AssemblyVersion(""$version"")]" | Set-Content "$dir\Version.cs" -Encoding ASCII
$csc = "$env:windir\Microsoft.NET\Framework64\v4.0.30319\csc.exe"
$common = @('/nologo','/optimize+','/platform:x64','/codepage:65001','/r:System.Web.Extensions.dll',
    '/resource:Listary-EasySSH-Upload.action.json,action')
$sources = @('installer\Setup.cs','installer\Integration.cs',"$dir\Version.cs")
$setup = "$dir\EasySSH-$version-Setup-x64.exe"
& $csc @common /target:winexe /define:UNINSTALL "/out:$dir\Uninstall-EasySSH.exe" @sources
if ($LASTEXITCODE) { throw 'Uninstaller build failed' }
$payload = @("/resource:$app,app","/resource:$dir\Uninstall-EasySSH.exe,helper")
& $csc @common @payload /target:winexe "/out:$setup" @sources
if ($LASTEXITCODE) { throw 'Setup build failed' }
& $csc @common /target:exe /main:Tests "/out:$dir\Tests.exe" @sources installer\Tests.cs
if ($LASTEXITCODE) { throw 'Test build failed' }
& ".\$dir\Tests.exe" $setup $app "$dir\Uninstall-EasySSH.exe"
if ($LASTEXITCODE) { throw 'Installer tests failed' }
Get-FileHash $setup
