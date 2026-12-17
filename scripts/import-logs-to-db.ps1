<#
.SYNOPSIS
    Importa o histórico de quotas dos arquivos de log do AI Quota Tray para o banco SQLite local.

.DESCRIPTION
    Lê os eventos PROVIDER_FETCH_OK em %APPDATA%\AIQuotaTray\logs\app*.log e insere
    os registros históricos em %APPDATA%\AIQuotaTray\quota_history.db sem duplicar dados
    já salvos pelo aplicativo.

.EXAMPLE
    .\scripts\import-logs-to-db.ps1
    Importa todos os logs disponíveis para o banco SQLite.

.EXAMPLE
    .\scripts\import-logs-to-db.ps1 -DryRun
    Simula a importação mostrando quantos registros seriam adicionados sem alterar o banco.

.EXAMPLE
    .\scripts\import-logs-to-db.ps1 -Days 7
    Importa apenas os últimos 7 dias de logs.
#>

[CmdletBinding()]
param(
    [switch]$DryRun,
    [int]$Days = 0,
    [string]$LogsDir = "",
    [string]$DbPath = ""
)

$ErrorActionPreference = "Stop"

$ScriptPath = Join-Path $PSScriptRoot "import-logs-to-db.mjs"
if (-not (Test-Path $ScriptPath)) {
    throw "Script não encontrado em: $ScriptPath"
}

$nodeCmd = Get-Command node -ErrorAction SilentlyContinue
if (-not $nodeCmd) {
    throw "Node.js não encontrado no PATH (necessário Node 22.5+ com suporte a node:sqlite)."
}

$argsList = @($ScriptPath)
if ($DryRun) { $argsList += "--dry-run" }
if ($Days -gt 0) { $argsList += "--days=$Days" }
if (-not [string]::IsNullOrWhiteSpace($LogsDir)) { $argsList += "--logs-dir=$LogsDir" }
if (-not [string]::IsNullOrWhiteSpace($DbPath)) { $argsList += "--db=$DbPath" }

& $nodeCmd.Source @argsList
exit $LASTEXITCODE
