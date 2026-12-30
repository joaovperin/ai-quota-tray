(function () {
  "use strict";

  const PIX_KEY = "81bed730-e279-4074-bcff-2162ac9391f9";
  const RELEASE_API = "https://api.github.com/repos/joaovperin/ai-quota-tray/releases/latest";

  const TRANSLATIONS = {
    pt: {
      pageTitle: "AI Quota Tray — Monitor leve de quota de IA na bandeja do Windows",
      skipLink: "Ir para o conteúdo principal",
      navFeatures: "Recursos",
      navProviders: "Provedores",
      navStart: "Como começar",
      navSupport: "Apoie",
      navDownload: "Baixar",
      heroBadge: "Windows 10/11 • Rust • Código Aberto",
      heroTitle: "Sua quota de IA sempre visível na bandeja do Windows.",
      heroSubtitle:
        "Monitor ultra-leve em Rust com ícone dinâmico, notificações nativas, histórico em SQLite e gráficos interativos para Google Antigravity, OpenAI Codex e Claude Code.",
      heroDownload: "Baixar AI.Quota.Tray.exe",
      heroGithub: "Ver no GitHub",
      metaSigned: "Executável assinado",
      metaZeroWeight: "Zero peso em segundo plano",
      metaNoAdmin: "Sem necessidade de Admin",
      previewTitle: "AI Quota Tray",
      modeRemaining: "Restante",
      modeUsed: "Em uso",
      win5h: "5 horas",
      winWeekly: "Semanal",
      trayTooltipPrefix: "Bandeja do Windows:",
      featuresKicker: "Recursos",
      featuresTitle: "Feito para acompanhar seu uso sem atrapalhar seu fluxo",
      featuresDesc:
        "Tudo que você precisa para evitar surpresas no meio de uma sessão de código — leve, nativo e configurável.",
      f1Title: "Ícone dinâmico na bandeja",
      f1Desc:
        "Anel circular proporcional à quota com cor automática de saúde (verde ≥ 60%, amarelo 25–59%, vermelho < 25%) e tooltip instantâneo.",
      f2Title: "Modo Restante ou Em uso",
      f2Desc:
        "Alterne entre 0–100% Restante ou 0–100% Em uso em todo o app: barras do painel, ícone da tray, notificações e gráficos.",
      f3Title: "Zero peso em segundo plano",
      f3Desc:
        "A janela de painel e configurações só é criada quando você clica no ícone e é destruída ao fechar, mantendo o consumo mínimo.",
      f4Title: "Notificações nativas (Toast)",
      f4Desc:
        "Resumo periódico opcional, alertas de limite amarelo e crítico sem spam, além de aviso automático quando a quota renova para 100%.",
      f5Title: "Histórico SQLite & Gráficos",
      f5Desc:
        "Gravação local em SQLite com gráficos de uso por horário (00h–23h), evolução no tempo com crosshair e mapa de calor semanal 7×24.",
      f6Title: "Auto-updater assinado",
      f6Desc:
        "Verifica novas releases estáveis no GitHub com validação de SHA-256 e assinatura Authenticode no Windows. Inicia com o Windows sem Admin.",
      providersKicker: "Conectores",
      providersTitle: "Múltiplos provedores de IA em um só lugar",
      providersDesc:
        "Painel recolhível com resumo de 5 horas e semanal por provedor e por conta — sempre pronto para novos conectores.",
      p1Badge: "Ativo por padrão",
      p1Title: "Google Antigravity",
      p1Desc:
        "Integração direta via comando oficial agy usage --json com leitura automática das janelas de quota.",
      p2Badge: "Ativo por padrão",
      p2Title: "OpenAI Codex & Orca",
      p2Desc:
        "Leitura read-only de ~/.codex/auth.json (sem rotacionar refresh_token) e detecção automática de contas gerenciadas no Orca.",
      p3Badge: "1 clique para ativar",
      p3Title: "Claude Code (Anthropic)",
      p3Desc:
        "Pronto para uso em modo read-only via credenciais locais do Claude Code, ativável diretamente no painel ou nas Configurações.",
      providersNote:
        "Arquitetura extensível em Rust: implemente a trait <code>QuotaProvider</code> para adicionar novos provedores (roadmap: Cursor e GitHub Copilot).",
      startKicker: "Comece em segundos",
      startTitle: "Como instalar e usar",
      startDesc: "Um único executável portátil para Windows, sem instalador complexo e sem privilégios de administrador.",
      s1Title: "Baixe o executável",
      s1Desc: "Faça o download da última release estável (AI.Quota.Tray.exe) diretamente pelo GitHub Releases.",
      s2Title: "Execute na bandeja",
      s2Desc: "Abra o aplicativo para ver o anel dinâmico na bandeja do sistema. Clique para abrir o painel ou clique direito para o menu rápido.",
      s3Title: "Personalize seus alertas",
      s3Desc: "Escolha o modo de exibição, ative provedores, configure notificações e marque “Iniciar com o Windows” se desejar.",
      supportTitle: "Sobre & Apoie o AI Quota Tray",
      supportDescPrefix: "Criado e mantido de forma independente por ",
      supportDescSuffix:
        ". Se o AI Quota Tray ajuda no seu dia a dia e você quiser apoiar o desenvolvimento contínuo:",
      supportCoffee: "Buy Me a Coffee",
      supportPix: "Copiar Pix",
      supportPixCopied: "Chave Pix copiada!",
      pixLabel: "Pix (chave aleatória):",
      footerMadeBy: "Feito por",
      footerReleases: "Releases",
      footerIssues: "Issues",
    },
    en: {
      pageTitle: "AI Quota Tray — Lightweight AI quota monitor for Windows System Tray",
      skipLink: "Skip to main content",
      navFeatures: "Features",
      navProviders: "Providers",
      navStart: "Get Started",
      navSupport: "Support",
      navDownload: "Download",
      heroBadge: "Windows 10/11 • Rust • Open Source",
      heroTitle: "Your AI quota always visible in the Windows system tray.",
      heroSubtitle:
        "Ultra-lightweight Rust monitor with a dynamic tray icon, native Toast notifications, local SQLite history, and interactive charts for Google Antigravity, OpenAI Codex, and Claude Code.",
      heroDownload: "Download AI.Quota.Tray.exe",
      heroGithub: "View on GitHub",
      metaSigned: "Signed executable",
      metaZeroWeight: "Zero background overhead",
      metaNoAdmin: "No Admin required",
      previewTitle: "AI Quota Tray",
      modeRemaining: "Remaining",
      modeUsed: "Used",
      win5h: "5-hour",
      winWeekly: "Weekly",
      trayTooltipPrefix: "Windows Tray:",
      featuresKicker: "Features",
      featuresTitle: "Built to track your usage without getting in your way",
      featuresDesc:
        "Everything you need to avoid surprises mid-coding session — lightweight, native, and customizable.",
      f1Title: "Dynamic tray icon",
      f1Desc:
        "Circular ring proportional to your quota with automatic health colors (green ≥ 60%, yellow 25–59%, red < 25%) and hover tooltip.",
      f2Title: "Remaining or Used mode",
      f2Desc:
        "Switch between 0–100% Remaining or 0–100% Used across the entire app: panel bars, tray icon, notifications, and charts.",
      f3Title: "Zero background weight",
      f3Desc:
        "The panel and settings window is only created when you click the icon and destroyed on close, keeping memory usage tiny.",
      f4Title: "Native Toast notifications",
      f4Desc:
        "Optional periodic summaries, configurable warning and critical threshold alerts without spam, plus automatic 100% reset alerts.",
      f5Title: "SQLite history & Charts",
      f5Desc:
        "Local SQLite logging with hourly usage charts (00h–23h), interactive time evolution with crosshair, and a 7×24 weekly heatmap.",
      f6Title: "Signed auto-updater",
      f6Desc:
        "Checks stable GitHub releases with SHA-256 and Windows Authenticode signature verification. Starts with Windows without Admin.",
      providersKicker: "Connectors",
      providersTitle: "Multiple AI providers in one place",
      providersDesc:
        "Collapsible panel showing 5-hour and weekly summaries per provider and per account — designed for easy expansion.",
      p1Badge: "Enabled by default",
      p1Title: "Google Antigravity",
      p1Desc:
        "Direct integration via the official agy usage --json command with automatic quota window tracking.",
      p2Badge: "Enabled by default",
      p2Title: "OpenAI Codex & Orca",
      p2Desc:
        "Read-only ~/.codex/auth.json support (never rotates refresh_token) plus automatic detection of Orca managed accounts.",
      p3Badge: "1-click opt-in",
      p3Title: "Claude Code (Anthropic)",
      p3Desc:
        "Ready to use in read-only mode via local Claude Code credentials — enable with one click in the panel or Settings.",
      providersNote:
        "Extensible Rust architecture: implement the <code>QuotaProvider</code> trait to add new providers (roadmap: Cursor and GitHub Copilot).",
      startKicker: "Start in seconds",
      startTitle: "How to install & run",
      startDesc: "A single portable Windows executable with no complex installer and no administrator privileges required.",
      s1Title: "Download the executable",
      s1Desc: "Grab the latest stable release (AI.Quota.Tray.exe) directly from GitHub Releases.",
      s2Title: "Run in the system tray",
      s2Desc: "Launch the app to see the dynamic ring in your tray. Click to open the panel or right-click for quick actions.",
      s3Title: "Tune your alerts",
      s3Desc: "Pick your display mode, enable providers, configure notifications, and toggle Start with Windows if you want.",
      supportTitle: "About & Support AI Quota Tray",
      supportDescPrefix: "Independently created and maintained by ",
      supportDescSuffix:
        ". If AI Quota Tray helps your daily workflow and you'd like to support ongoing development:",
      supportCoffee: "Buy Me a Coffee",
      supportPix: "Copy Pix",
      supportPixCopied: "Pix key copied!",
      pixLabel: "Pix (random key):",
      footerMadeBy: "Made by",
      footerReleases: "Releases",
      footerIssues: "Issues",
    },
  };

  let currentLang = "pt";
  let currentMode = "remaining";
  let pixResetTimer = null;

  function detectInitialLang() {
    try {
      const saved = localStorage.getItem("aiqt_lang");
      if (saved === "pt" || saved === "en") return saved;
    } catch (_) {}
    const nav = (navigator.language || "pt").toLowerCase();
    return nav.startsWith("pt") ? "pt" : "en";
  }

  function applyLang(lang) {
    currentLang = lang;
    const dict = TRANSLATIONS[lang] || TRANSLATIONS.pt;
    document.documentElement.lang = lang === "pt" ? "pt-BR" : "en";
    document.title = dict.pageTitle;

    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      if (dict[key] !== undefined) el.textContent = dict[key];
    });

    document.querySelectorAll("[data-i18n-html]").forEach((el) => {
      const key = el.getAttribute("data-i18n-html");
      if (dict[key] !== undefined) el.innerHTML = dict[key];
    });

    document.querySelectorAll(".lang-btn").forEach((btn) => {
      btn.setAttribute("aria-pressed", btn.dataset.lang === lang ? "true" : "false");
    });

    updatePreviewMode(currentMode);

    try {
      localStorage.setItem("aiqt_lang", lang);
    } catch (_) {}
  }

  function updatePreviewMode(mode) {
    currentMode = mode;
    document.querySelectorAll(".mode-btn").forEach((btn) => {
      btn.setAttribute("aria-pressed", btn.dataset.mode === mode ? "true" : "false");
    });

    document.querySelectorAll("[data-rem]").forEach((row) => {
      const rem = Number(row.getAttribute("data-rem"));
      const value = mode === "remaining" ? rem : 100 - rem;
      const fill = row.querySelector(".quota-fill");
      const pct = row.querySelector(".quota-pct");
      if (fill) fill.style.width = value + "%";
      if (pct) pct.textContent = value + "%";
    });

    const trayStatus = document.getElementById("tray-status-text");
    if (trayStatus) {
      const minRem = 42;
      const displayVal = mode === "remaining" ? minRem : 100 - minRem;
      const label =
        currentLang === "pt"
          ? mode === "remaining"
            ? `${displayVal}% restante`
            : `${displayVal}% em uso`
          : mode === "remaining"
            ? `${displayVal}% remaining`
            : `${displayVal}% used`;
      trayStatus.textContent = label;
    }
  }

  async function copyPix() {
    const btn = document.getElementById("copy-pix-btn");
    const btnLabel = document.getElementById("copy-pix-label");
    const reveal = document.getElementById("pix-reveal");
    const dict = TRANSLATIONS[currentLang] || TRANSLATIONS.pt;

    if (reveal) reveal.hidden = false;

    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        await navigator.clipboard.writeText(PIX_KEY);
      }
    } catch (_) {}

    if (btn && btnLabel) {
      btn.classList.add("is-copied");
      btnLabel.textContent = dict.supportPixCopied;
      if (pixResetTimer) clearTimeout(pixResetTimer);
      pixResetTimer = setTimeout(() => {
        const latestDict = TRANSLATIONS[currentLang] || TRANSLATIONS.pt;
        btn.classList.remove("is-copied");
        btnLabel.textContent = latestDict.supportPix;
      }, 2600);
    }
  }

  async function hydrateLatestVersion() {
    try {
      const res = await fetch(RELEASE_API, { headers: { Accept: "application/vnd.github+json" } });
      if (!res.ok) return;
      const data = await res.json();
      if (data && typeof data.tag_name === "string" && data.tag_name.trim()) {
        const el = document.getElementById("release-version");
        if (el) el.textContent = data.tag_name.trim();
      }
    } catch (_) {
      // Silent fallback to static version
    }
  }

  document.addEventListener("DOMContentLoaded", () => {
    const yearEl = document.getElementById("footer-year");
    if (yearEl) yearEl.textContent = String(new Date().getFullYear());

    document.querySelectorAll(".lang-btn").forEach((btn) => {
      btn.addEventListener("click", () => applyLang(btn.dataset.lang));
    });

    document.querySelectorAll(".mode-btn").forEach((btn) => {
      btn.addEventListener("click", () => updatePreviewMode(btn.dataset.mode));
    });

    const pixBtn = document.getElementById("copy-pix-btn");
    if (pixBtn) pixBtn.addEventListener("click", copyPix);

    applyLang(detectInitialLang());
    hydrateLatestVersion();
  });
})();
