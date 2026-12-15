<#
.SYNOPSIS
    Compila a versão release do AI Quota Tray e assina o executável com Authenticode (SHA-256).

.DESCRIPTION
    1. Localiza o ambiente MSVC (vcvars64.bat) caso link.exe não esteja no PATH.
    2. Compila `cargo build --release`.
    3. Localiza (ou cria) um certificado de Code Signing local em Cert:\CurrentUser\My.
    4. Opcionalmente instala o certificado público em CurrentUser\Root e CurrentUser\TrustedPublisher (-InstallTrust).
    5. Assina `target\release\ai-quota-tray.exe` com SHA-256 e carimbo de data/hora RFC 3161 (quando online).
    6. Copia o executável já assinado para `AI Quota Tray.exe` na raiz do repositório (com -StopRunning fecha instância ativa antes).
    7. Exibe o status final da assinatura Authenticode.

.EXAMPLE
    .\scripts\build-release-signed.ps1 -InstallTrust -StopRunning
    Gera a release, confia no certificado local, assina e substitui `AI Quota Tray.exe`.

.EXAMPLE
    .\scripts\build-release-signed.ps1
    Gera a release e assina usando o certificado já criado.
#>

[CmdletBinding()]
param(
    [string]$CertSubject = "CN=AI Quota Tray (Local Dev)",
    [string]$Thumbprint = "",
    [string]$TimestampServer = "http://timestamp.digicert.com",
    [switch]$InstallTrust,
    [switch]$StopRunning,
    [switch]$SkipBuild,
    [switch]$SkipTimestamp
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TargetExe = Join-Path $RepoRoot "target\release\ai-quota-tray.exe"
$OutputExe = Join-Path $RepoRoot "AI Quota Tray.exe"
$PublicCerPath = Join-Path $PSScriptRoot "ai-quota-tray-dev.cer"

function Find-VcVars64 {
    $candidates = @(
        "C:\Program Files (x86)\Microsoft Visual Studio\18\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\18\Community\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Community\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Professional\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files\Microsoft Visual Studio\2022\Enterprise\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools\VC\Auxiliary\Build\vcvars64.bat",
        "C:\Program Files (x86)\Microsoft Visual Studio\2019\BuildTools\VC\Auxiliary\Build\vcvars64.bat"
    )
    foreach ($p in $candidates) {
        if (Test-Path $p) { return $p }
    }
    $roots = @(
        "C:\Program Files\Microsoft Visual Studio",
        "C:\Program Files (x86)\Microsoft Visual Studio"
    )
    foreach ($root in $roots) {
        if (Test-Path $root) {
            $found = Get-ChildItem $root -Recurse -Depth 5 -Filter "vcvars64.bat" -ErrorAction SilentlyContinue | Select-Object -First 1
            if ($found) { return $found.FullName }
        }
    }
    return $null
}

if (-not $SkipBuild) {
    Write-Host "==> [1/4] Compilando release (`cargo build --release`)..." -ForegroundColor Cyan
    Push-Location $RepoRoot
    try {
        if (Get-Command link.exe -ErrorAction SilentlyContinue) {
            cargo build --release
        } else {
            $vcvars = Find-VcVars64
            if (-not $vcvars) {
                throw "link.exe não encontrado e vcvars64.bat não localizado. Instale o Visual Studio Build Tools (C++)."
            }
            Write-Host "    Usando ambiente MSVC: $vcvars" -ForegroundColor DarkGray
            & cmd.exe /c "`"$vcvars`" && cargo build --release"
        }
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release falhou com código $LASTEXITCODE"
        }
    } finally {
        Pop-Location
    }
}

if (-not (Test-Path $TargetExe)) {
    throw "Binário release não encontrado em: $TargetExe"
}

Write-Host "==> [2/4] Obtendo certificado de Code Signing..." -ForegroundColor Cyan
$cert = $null
if (-not [string]::IsNullOrWhiteSpace($Thumbprint)) {
    $cleanThumb = $Thumbprint -replace "\s+", ""
    $cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert | Where-Object { $_.Thumbprint -eq $cleanThumb } | Select-Object -First 1
    if (-not $cert) {
        throw "Certificado com thumbprint '$cleanThumb' não encontrado em Cert:\CurrentUser\My."
    }
} else {
    $cert = Get-ChildItem Cert:\CurrentUser\My -CodeSigningCert |
        Where-Object { $_.Subject -eq $CertSubject -and $_.NotAfter -gt (Get-Date).AddDays(7) } |
        Sort-Object NotAfter -Descending |
        Select-Object -First 1

    if (-not $cert) {
        Write-Host "    Nenhum certificado local encontrado para '$CertSubject'. Criando novo certificado RSA-3072 (5 anos)..." -ForegroundColor Yellow
        $cert = New-SelfSignedCertificate `
            -Type CodeSigningCert `
            -Subject $CertSubject `
            -FriendlyName "AI Quota Tray Local Code Signing" `
            -KeyAlgorithm RSA `
            -KeyLength 3072 `
            -HashAlgorithm SHA256 `
            -NotAfter (Get-Date).AddYears(5) `
            -CertStoreLocation "Cert:\CurrentUser\My"
        Write-Host "    Certificado criado! Thumbprint: $($cert.Thumbprint)" -ForegroundColor Green
    } else {
        Write-Host "    Usando certificado existente: $($cert.Subject) ($($cert.Thumbprint))" -ForegroundColor DarkGray
    }
}

# Exporta apenas a chave pública (.cer) para poder confiar/instalar sem expor chave privada
Export-Certificate -Cert $cert -FilePath $PublicCerPath -Force | Out-Null

$isInRoot = [bool](Get-ChildItem Cert:\CurrentUser\Root -ErrorAction SilentlyContinue | Where-Object { $_.Thumbprint -eq $cert.Thumbprint })
$isInTrustedPub = [bool](Get-ChildItem Cert:\CurrentUser\TrustedPublisher -ErrorAction SilentlyContinue | Where-Object { $_.Thumbprint -eq $cert.Thumbprint })

if ($InstallTrust) {
    if (-not $isInTrustedPub) {
        Write-Host "    Instalando chave pública em Cert:\CurrentUser\TrustedPublisher..." -ForegroundColor Yellow
        Import-Certificate -FilePath $PublicCerPath -CertStoreLocation "Cert:\CurrentUser\TrustedPublisher" | Out-Null
        $isInTrustedPub = $true
    }
    if (-not $isInRoot) {
        Write-Host "    Instalando chave pública em Cert:\CurrentUser\Root (confirme o aviso do Windows se aparecer)..." -ForegroundColor Yellow
        Import-Certificate -FilePath $PublicCerPath -CertStoreLocation "Cert:\CurrentUser\Root" | Out-Null
        $isInRoot = $true
    }
}

Write-Host "==> [3/4] Assinando executável release com SHA-256..." -ForegroundColor Cyan
$signedOk = $false
if (-not $SkipTimestamp -and -not [string]::IsNullOrWhiteSpace($TimestampServer)) {
    try {
        $sig = Set-AuthenticodeSignature -FilePath $TargetExe -Certificate $cert -HashAlgorithm SHA256 -TimestampServer $TimestampServer
        if ($sig.Status -eq "Valid" -or $sig.SignerCertificate) {
            $signedOk = $true
        }
    } catch {
        Write-Host "    Aviso: servidor de timestamp indisponível ($($_.Exception.Message)). Assinando sem timestamp..." -ForegroundColor Yellow
    }
}
if (-not $signedOk) {
    $sig = Set-AuthenticodeSignature -FilePath $TargetExe -Certificate $cert -HashAlgorithm SHA256
}

Write-Host "==> [4/4] Copiando binário assinado para `AI Quota Tray.exe`..." -ForegroundColor Cyan
if ($StopRunning) {
    Get-Process -Name "AI Quota Tray", "ai-quota-tray" -ErrorAction SilentlyContinue | ForEach-Object {
        Write-Host "    Encerrando instância em execução (PID $($_.Id))..." -ForegroundColor Yellow
        Stop-Process -Id $_.Id -Force -ErrorAction SilentlyContinue
    }
    Start-Sleep -Milliseconds 400
}

$finalExe = $OutputExe
try {
    Copy-Item -Path $TargetExe -Destination $OutputExe -Force
} catch {
    Write-Host "    Aviso: '$OutputExe' está em uso (feche o AI Quota Tray na bandeja ou use -StopRunning)." -ForegroundColor Yellow
    Write-Host "    O binário assinado já está pronto em: $TargetExe" -ForegroundColor Yellow
    $finalExe = $TargetExe
}

$verify = Get-AuthenticodeSignature -FilePath $finalExe
Write-Host ""
Write-Host "============================================================" -ForegroundColor DarkGray
Write-Host "Arquivo:      $finalExe"
Write-Host "Status:       $($verify.Status)" -ForegroundColor $(if ($verify.Status -eq "Valid") { "Green" } else { "Yellow" })
Write-Host "Mensagem:     $($verify.StatusMessage)"
Write-Host "Assinante:    $($verify.SignerCertificate.Subject)"
Write-Host "Thumbprint:   $($verify.SignerCertificate.Thumbprint)"
Write-Host "Timestamp:    $(if ($verify.TimeStamperCertificate) { $verify.TimeStamperCertificate.Subject } else { '(sem timestamp externo)' })"
Write-Host "Cert público: $PublicCerPath"
Write-Host "============================================================" -ForegroundColor DarkGray

if ($verify.Status -ne "Valid") {
    Write-Host ""
    Write-Host "PROXIMO PASSO: O executável foi assinado, mas o certificado local ainda precisa ser confiado no Windows." -ForegroundColor Yellow
    Write-Host "Execute:" -ForegroundColor Yellow
    Write-Host "    .\scripts\build-release-signed.ps1 -SkipBuild -InstallTrust" -ForegroundColor White
    Write-Host "(ou dê duplo clique em '$PublicCerPath' -> Instalar Certificado -> Autoridades de Certificação Raiz Confiáveis)." -ForegroundColor DarkGray
}
