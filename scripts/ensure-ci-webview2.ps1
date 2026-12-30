$ErrorActionPreference = 'Stop'

# UI tests launch the app directly, before the NSIS WebView2 bootstrap step.
function Get-DalZipWebViewVersion {
    $client = 'Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    foreach ($key in "HKLM:\SOFTWARE\WOW6432Node\$client", "HKCU:\SOFTWARE\$client") {
        $version = Get-ItemPropertyValue -LiteralPath $key -Name pv -ErrorAction SilentlyContinue
        if ($version -and $version -ne '0.0.0.0') { return $version }
    }
}

$version = Get-DalZipWebViewVersion
if (!$version) {
    if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
        throw 'WebView2 Runtime is required for the Windows UI test.'
    }
    Write-Output 'Installing WebView2 Runtime on the hosted runner'
    $bootstrapper = Join-Path $env:RUNNER_TEMP 'MicrosoftEdgeWebview2Setup.exe'
    Invoke-WebRequest -Uri 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' -OutFile $bootstrapper
    $signature = Get-AuthenticodeSignature -LiteralPath $bootstrapper
    if ($signature.Status -ne 'Valid' -or $signature.SignerCertificate.Subject -notmatch '(^|, )CN=Microsoft Corporation(,|$)') {
        throw 'Invalid Microsoft WebView2 bootstrapper signature'
    }
    $process = Start-Process -FilePath $bootstrapper -ArgumentList '/silent', '/install' -WindowStyle Hidden -Wait -PassThru
    $version = Get-DalZipWebViewVersion
    if (!$version) { throw "WebView2 installation failed ($($process.ExitCode))" }
}
Write-Output "WebView2 Runtime $version"
