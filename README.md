# AI Quota Tray

Monitor ultra-leve em **Rust** para a bandeja do sistema (System Tray) do Windows, com ícone dinâmico de uso, notificações nativas (Toast), painel de configurações sob demanda e arquitetura extensível para múltiplos provedores de IA.

🌐 **Página do projeto (GitHub Pages):** https://joaovperin.github.io/ai-quota-tray/  
⬇️ **Download direto (última release estável):** [AI.Quota.Tray.exe](https://github.com/joaovperin/ai-quota-tray/releases/latest/download/AI.Quota.Tray.exe) · [Todas as releases](https://github.com/joaovperin/ai-quota-tray/releases)

## Recursos

- **Ícone dinâmico na bandeja do Windows:** anel circular proporcional à quota (configurável entre **0–100% restante** ou **0–100% em uso**) com cor automática de saúde (verde ≥ 60% restante, amarelo 25–59%, vermelho < 25%) e tooltip ao passar o mouse.
- **Modo de exibição por usuário:** em **Configurações → Exibição da Quota** (`quotaDisplayMode` no `config.json`), alterne entre **0–100% Restante** (barra cheia esvaziando) e **0–100% Em uso** (barra vazia preenchendo), aplicado às barras/resumos do painel, ícone/tooltip/menu da bandeja, notificações e modo inicial do gráfico de evolução.
- **Painel recolhível:** Agy e Codex mostram um resumo de 5 horas e semanal mesmo fechados. Quando há várias contas, cada conta tem sua própria seção. Os resumos mostram o menor percentual restante de cada janela.
- **Zero peso em segundo plano:** a janela de Painel/Configurações só é criada quando você clica no ícone e é destruída ao fechar, mantendo o app silencioso na tray.
- **Notificações nativas configuráveis:**
  - Resumo periódico (intervalo em minutos + opção de só notificar se o uso mudou).
  - Alertas de limite baixo (aviso amarelo e alerta crítico configuráveis, sem spam).
  - Aviso automático quando a quota renovar para 100%.
  - Controle de som e botão de teste imediato.
- **Iniciar com o Windows:** toggle direto no menu da tray ou nas configurações (atalho na pasta `Startup` do usuário, sem Admin).
- **Configuração persistida em:** `%APPDATA%\AIQuotaTray\config.json`
- **Atualizador:** consulta as releases estáveis do GitHub a cada 24 horas enquanto o app está aberto. Em **Configurações → Atualizações do aplicativo**, use **Verificar agora** ou **Baixar e atualizar**. A instalação valida o SHA-256, a versão e a assinatura Authenticode do certificado de release confiável no Windows. O aplicativo reinicia após substituir o executável.
- **Histórico local em SQLite:** `%APPDATA%\AIQuotaTray\quota_history.db` — cada atualização (automática ou manual) grava automaticamente as quotas e data/hora locais. Também é possível importar histórico de logs antigos com `.\scripts\import-logs-to-db.ps1` (idempotente, sem duplicar registros).
- **Gráficos interativos de uso (`📈 Gráficos`):**
  - Selecione um provedor, uma conta ou veja o resumo geral. Os filtros se aplicam aos três gráficos.
  - **Uso por Horário do Dia (00h–23h):** barras com gradiente térmico para identificar rapidamente os horários de maior e menor consumo (`Consumo Δ%`, `Média/dia` e `Ocupação %`), com tooltip detalhado ao passar o mouse.
  - **Evolução da Quota no Tempo:** gráfico de área/linha suave com crosshair interativo para inspecionar valores exatos em horários específicos, alternância entre `% Restante` e `% Usado`, filtros de período (`24h`, `7 dias`, `30 dias`, `Tudo`) e legenda clicável por modelo/janela.
  - **Mapa de Calor Semanal (Dia × Horário):** visão 7×24 dos períodos de maior concentração de uso ao longo da semana.
- **Logs rotacionados com data:** `%APPDATA%\AIQuotaTray\logs\app-YYYY-MM-DD.log` (rotação automática por dia e por tamanho de 2 MB, mantendo os últimos 14 arquivos).

## Roadmap / Ideias Futuras

- [ ] **Estatísticas e estimativas de uso com base no histórico SQLite:**
  - Taxa média de consumo (*burn rate* por hora e por dia da semana).
  - Previsão estimada de quando os créditos/quotas irão acabar no ritmo atual de uso (antes do próximo reset).
  - Alertas preditivos (ex.: *"no ritmo atual sua quota de 5h acaba em ~1h 20m"*).
  - Comparativos entre semanas/dias e exportação do histórico (CSV/JSON).
- [ ] **Novos conectores de provedores de IA:** Cursor e GitHub Copilot.

## Provedores suportados & como adicionar novos conectores

Atualmente inclui:
- **Google Antigravity** (`src/providers/antigravity.rs`) — usa o comando oficial `agy usage --json` (ativo por padrão).
- **OpenAI Codex (ChatGPT)** (`src/providers/codex.rs`) — lê `~/.codex/auth.json` (ou `%CODEX_HOME%\auth.json`) em modo **read-only** (seguro para rodar em paralelo com Orca/multi-agents sem rotacionar `refresh_token`) e consulta `https://chatgpt.com/backend-api/wham/usage` via WinHTTP nativo (ativo por padrão). Suporta janelas de 5h, semanal, limites adicionais (ex.: Spark), Code Review e plano (Team/Plus/Pro).
- **Claude Code (Anthropic)** (`src/providers/claude_code.rs`) — pronto para uso via `~/.claude/.credentials.json` (ou `CLAUDE_CONFIG_DIR` / `CLAUDE_CODE_OAUTH_TOKEN`) consultando `https://api.anthropic.com/api/oauth/usage` em modo read-only (desativado por padrão; ative com 1 clique no painel ou nas Configurações quando usar Claude Code).

O conector Codex também detecta automaticamente as contas gerenciadas no perfil ativo do Orca para Windows. Cada conta mostra as últimas leituras das janelas de 5 horas e semanal coletadas pelo Orca. Se a sessão local do Codex estiver indisponível, o painel pode mostrar a última leitura da conta padrão do Orca.

Mantenha o Orca rodando para coletar novas leituras. **Atualizar agora** no AI Quota Tray relê o cache local. Uma janela que já passou do horário de renovação volta a aparecer quando o Orca registra a próxima leitura.

Para adicionar um novo provedor no futuro (ex: **Cursor**, **Copilot**):
1. Crie `src/providers/<provedor>.rs` implementando a trait `QuotaProvider` definida em `src/providers/mod.rs`.
2. Registre o conector em `ProviderRegistry::new()` (`src/providers/mod.rs`).

O ícone da tray, menu, painel visual, alertas de limite baixo, detecção de reset e configurações passam a funcionar automaticamente para o novo conector!

## Compilar e publicar releases

### Automático via GitHub Actions

O workflow [`.github/workflows/release.yml`](.github/workflows/release.yml) executa automaticamente em cada merge/push na branch `main` e também pode ser disparado manualmente em **Actions → Release → Run workflow** (com opções para manter em rascunho ou marcar como pré-lançamento).

Para assinar o executável no CI com o mesmo certificado validado por `src/updater.rs`, configure em **Settings → Secrets and variables → Actions**:
- `WINDOWS_CERT_PFX_BASE64`: arquivo `.pfx` do certificado de Code Signing codificado em Base64.
- `WINDOWS_CERT_PASSWORD`: senha usada ao exportar o `.pfx`.

### Localmente

Para gerar o executável assinado localmente, use `scripts/build-release-signed.ps1`:

```bash
cargo build --release
```

---

## ☕ Autor & Apoio

Criado e mantido de forma independente por **[João V Perin](https://github.com/joaovperin)**.

Se o AI Quota Tray ajuda no seu dia a dia e você quiser apoiar o desenvolvimento:
- **Buy Me a Coffee:** https://buymeacoffee.com/joaovperin_dev
- **Pix (chave aleatória):** `81bed730-e279-4074-bcff-2162ac9391f9`
