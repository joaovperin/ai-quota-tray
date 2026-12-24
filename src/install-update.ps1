$ErrorActionPreference = 'Stop'
$target = $env:AIQT_TARGET
$stage = $env:AIQT_STAGING
$candidate = Join-Path $stage 'update.exe'
$backup = Join-Path $stage 'previous.exe'
$verifyOnly = $env:AIQT_VERIFY_ONLY -eq '1'
$exited = $false
$replaced = $false
try {
    if (!$verifyOnly) {
        $app = Get-Process -Id ([int]$env:AIQT_PID) -ErrorAction SilentlyContinue
        if ($app -and !$app.WaitForExit(30000)) { throw 'The application did not exit.' }
        $exited = $true
    }
    if ((Get-FileHash -LiteralPath $candidate -Algorithm SHA256).Hash -ne $env:AIQT_HASH) {
        throw 'The SHA-256 digest does not match the GitHub release.'
    }
    $signature = Get-AuthenticodeSignature -LiteralPath $candidate
    if ($signature.Status -ne 'Valid') { throw "Authenticode status: $($signature.Status)." }
    $sha = [Security.Cryptography.SHA256]::Create()
    try {
        $signer = [BitConverter]::ToString($sha.ComputeHash($signature.SignerCertificate.RawData)).Replace('-', '')
    } finally { $sha.Dispose() }
    if ($signer -ne $env:AIQT_CERT) { throw 'Unexpected signing certificate.' }
    if ((Get-Item -LiteralPath $candidate).VersionInfo.ProductVersion -ne $env:AIQT_VERSION) {
        throw 'The executable version does not match the release tag.'
    }
    if ($verifyOnly) { exit 0 }
    [IO.File]::Replace($candidate, $target, $backup)
    $replaced = $true
    Start-Process -FilePath $target
    Remove-Item -LiteralPath $backup -ErrorAction SilentlyContinue
} catch {
    $message = $_.Exception.Message
    if ($verifyOnly) {
        Write-Output $message
        exit 1
    }
    if ($exited) {
        try {
            if ($replaced) { [IO.File]::Replace($backup, $target, $candidate) }
        } catch { $message += " Rollback failed. Backup: $backup. $($_.Exception.Message)" }
        try {
            Set-Content -LiteralPath $env:AIQT_FAILURE -Value $message -Encoding UTF8
        } catch {}
        Start-Process -FilePath $target -ErrorAction SilentlyContinue
    }
} finally {
    if (!$verifyOnly) {
        Remove-Item -LiteralPath $candidate -ErrorAction SilentlyContinue
        if (!(Test-Path -LiteralPath $backup)) { Remove-Item -LiteralPath $stage -ErrorAction SilentlyContinue }
    }
}
