# AI Quota Tray

Monitor ultra-leve em **Rust** para a bandeja do sistema (System Tray) do Windows, com ícone dinâmico de uso, notificações nativas (Toast), painel de configurações sob demanda e arquitetura extensível para múltiplos provedores de IA.

## Recursos

- **Ícone dinâmico na bandeja do Windows:** anel circular proporcional à quota restante com cor automática (verde ≥ 60%, amarelo 25–59%, vermelho < 25%) e tooltip ao passar o mouse.
- **Zero peso em segundo plano:** a janela de Painel/Configurações só é criada quando você clica no ícone e é destruída ao fechar, mantendo o app silencioso na tray.
- **Notificações nativas configuráveis:**
  - Resumo periódico (intervalo em minutos + opção de só notificar se o uso mudou).
  - Alertas de limite baixo (aviso amarelo e alerta crítico configuráveis, sem spam).
  - Aviso automático quando a quota renovar para 100%.
  - Controle de som e botão de teste imediato.
- **Iniciar com o Windows:** toggle direto no menu da tray ou nas configurações (atalho na pasta `Startup` do usuário, sem Admin).
- **Configuração persistida em:** `%APPDATA%\AIQuotaTray\config.json`
- **Logs rotacionados com data:** `%APPDATA%\AIQuotaTray\logs\app-YYYY-MM-DD.log` (rotação automática por dia e por tamanho de 2 MB, mantendo os últimos 14 arquivos).

## Provedores suportados & como adicionar novos conectores

Atualmente inclui:
- **Google Antigravity** (`src/providers/antigravity.rs`) — usa o comando oficial `agy usage --json`.

Para adicionar um novo provedor no futuro (ex: **Claude Direct**, **OpenAI / ChatGPT**, **Cursor**, **Copilot**):
1. Crie `src/providers/<provedor>.rs` implementando a trait `QuotaProvider` definida em `src/providers/mod.rs`.
2. Registre o conector em `ProviderRegistry::new()` (`src/providers/mod.rs`).

O ícone da tray, menu, painel visual, alertas de limite baixo, detecção de reset e configurações passam a funcionar automaticamente para o novo conector!

## Compilar

```bash
cargo build --release
```
