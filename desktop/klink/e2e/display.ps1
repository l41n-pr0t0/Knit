# The second monitor's driver on a throwaway Windows machine, as an administrator (ADR-075):
# display.ps1 <folder with klink.exe, display\ and the klink-win tests>. It installs a display driver.
param([Parameter(Mandatory)][string]$Dir)
$ErrorActionPreference = 'Stop'
function Check($What, $Ok) { if (-not $Ok) { throw "FAIL: $What" }; Write-Host "ok: $What" }
function Devices { @(Get-PnpDevice -Class Display -ErrorAction SilentlyContinue | Where-Object { $_.HardwareID -contains 'Root\MttVDD' }) }

# Nobody is here to answer Windows' question about the publisher. On people's own computers Knit never does this.
$Signer = (Get-AuthenticodeSignature "$Dir\display\MttVDD.cat").SignerCertificate
Check 'the driver is signed' ($null -ne $Signer)
$Store = [Security.Cryptography.X509Certificates.X509Store]::new('TrustedPublisher', 'LocalMachine')
$Store.Open('ReadWrite'); $Store.Add($Signer); $Store.Close()

Check 'off at first' ((& "$Dir\klink.exe" display status) -eq 'off')
foreach ($Round in 'first', 'again') {
    & "$Dir\klink.exe" display on
    Check "${Round}: turned on" ($LASTEXITCODE -eq 0 -and (& "$Dir\klink.exe" display status) -eq 'on')
    Check "${Round}: one device, working" ((Devices).Count -eq 1 -and (Devices)[0].Status -eq 'OK')
}
# Attaches the screen, takes its picture, encodes it, and looks that it is gone afterwards.
& "$Dir\klink-win-tests.exe" --ignored --nocapture the_extra_screen
Check 'the extra screen comes and goes' ($LASTEXITCODE -eq 0)
& "$Dir\klink.exe" display off
Check 'turned off' ($LASTEXITCODE -eq 0 -and (& "$Dir\klink.exe" display status) -eq 'off')
Check 'no device left' ((Devices).Count -eq 0)
Check 'no files left' (-not (Test-Path "$env:ProgramFiles\Knit\display"))
Check 'no driver left' (-not ((pnputil /enum-drivers) -match 'mttvdd'))
