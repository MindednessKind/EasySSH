[CmdletBinding(SupportsShouldProcess)]
param(
    [string]$Executable = "$PSScriptRoot\EasySSH.exe",
    [string]$Preferences = "$env:APPDATA\Listary\UserProfile\Settings\Preferences.json"
)
$ErrorActionPreference = 'Stop'
if ($PSVersionTable.PSVersion.Major -lt 7) { throw 'Use PowerShell 7 (pwsh).' }
$target = (Resolve-Path -LiteralPath $Preferences).ProviderPath
$binary = (Resolve-Path -LiteralPath $Executable).ProviderPath
$entry = Get-Content -Raw -LiteralPath "$PSScriptRoot\Listary-EasySSH-Upload.action.json" | ConvertFrom-Json -AsHashtable
$entry.Item.Parameter = 'new-tab -- "{0}" action-upload "{{action_path}}"' -f $binary
$settings = Get-Content -Raw -LiteralPath $target | ConvertFrom-Json -AsHashtable
if (!$settings.Contains('Actions')) { $settings.Actions = @{ Items = @{Insertions=@(); Deletions=@(); Moves=@(); Updates=@()} } }
$items = $settings.Actions.Items
if ($items.Insertions -isnot [array]) { throw 'Unsupported Listary preference format.' }
$items.Insertions = @($items.Insertions | Where-Object { $_.Item.Id -ne $entry.Item.Id }) + @($entry)
if ($PSCmdlet.ShouldProcess($target, 'Back up preferences and add EasySSH action')) {
    if ((Get-Process Listary -ErrorAction SilentlyContinue) -and $target -eq "$env:APPDATA\Listary\UserProfile\Settings\Preferences.json") { throw 'Exit Listary before importing.' }
    $temp = "$target.$([guid]::NewGuid()).tmp"
    $settings | ConvertTo-Json -Depth 100 -WarningAction Stop | Set-Content -LiteralPath $temp -Encoding utf8NoBOM
    [IO.File]::Replace($temp, $target, "$target.$([guid]::NewGuid()).bak")
}
