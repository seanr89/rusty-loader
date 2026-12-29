"use strict";

(() => {
  const STORAGE_KEY = "color-scheme";
  const KPI_REFRESH_STORAGE_KEY = "kpi-refresh-interval-ms";
  const STUDIO_TOPBAR_COLLAPSED_STORAGE_KEY = "studio-topbar-collapsed";
  const DEFAULT_KPI_REFRESH_MS = 5000;
  const VALID_KPI_REFRESH_MS = new Set([0, 5000, 10000]);
  const colorSchemeMql = window.matchMedia("(prefers-color-scheme: dark)");
  const EXAMPLE_URL_PLACEHOLDER = ["https:", "//api.example.com/v1/ping"].join("");
  const DEFAULT_LOCAL_SERVER_URL = ["http:", "//localhost:8080"].join("");
  const SENSITIVE_HEADER_NAMES = new Set([
    "authorization",
    "proxy-authorization",
    "cookie",
    "set-cookie",
    "x-api-key",
    "api-key",
    "x-auth-token",
  ]);

  const HTTP_REASONS = {
    100: "Continue",
    101: "Switching Protocols",
    200: "OK",
    201: "Created",
    202: "Accepted",
    204: "No Content",
    301: "Moved Permanently",
    302: "Found",
    304: "Not Modified",
    307: "Temporary Redirect",
    308: "Permanent Redirect",
    400: "Bad Request",
    401: "Unauthorized",
    403: "Forbidden",
    404: "Not Found",
    405: "Method Not Allowed",
    408: "Request Timeout",
    409: "Conflict",
    413: "Payload Too Large",
    422: "Unprocessable Entity",
    429: "Too Many Requests",
    500: "Internal Server Error",
    502: "Bad Gateway",
    503: "Service Unavailable",
    504: "Gateway Timeout",
  };

  const AUTH_PANEL_PREFIXES = ["cfg-auth", "studio-auth"];

  function createDefaultAuthConfig() {
    return {
      enabled: false,
      source: {
        type: "http_endpoint",
        value: "",
        path: "",
        format: "raw",
        token_source: { type: "json_path", path: "$.access_token" },
        name: "",
      },
      _staticRevealed: false,
      method: "POST",
      url: "",
      headers: [],
      body_mode: "none",
      form_fields: [],
      body: "",
      body_file: "",
      token_source: { type: "json_path", path: "$.access_token" },
      variable_name: "access_token",
      injection: {
        type: "bearer_header",
        header_name: "X-Auth-Token",
        prefix: "Bearer ",
        param_name: "access_token",
      },
      scope: "run_shared",
      expiry: {
        expires_in_path: "",
        fixed_ttl: "",
        refresh_margin: "30s",
        refresh_on_401: true,
      },
      timeout: "",
    };
  }

  const state = {
    mode: "cli",
    system: null,
    meta: null,
    about: null,
    changelog: null,
    aboutChangelogSearch: "",
    aboutChangelogCategory: "all",
    aboutChangelogVersion: "all",
    snapshots: [],
    liveSnapshots: [],
    renderedSnapshots: [],
    finalStats: null,
    liveFinalStats: null,
    liveMeta: null,
    activeRunId: null,
    viewingRunId: null,
    paused: false,
    completed: false,
    stopRequested: false,
    hadDisconnect: false,
    eventSource: null,
    kpiRefreshIntervalMs: DEFAULT_KPI_REFRESH_MS,
    hasRenderedCadencedKpiSample: false,
    lastCadencedKpiElapsedMs: null,
    lastCadencedKpiSnap: null,
    presets: [],
    recent: [],
    selectedPresetId: null,
    presetSaveMode: "create",
    formDirty: false,
    bodyMode: "none",
    headers: [],
    auth: createDefaultAuthConfig(),
    setupSteps: [],
    authTestBusy: false,
    authTestResult: null,
    activeView: "monitor",
    configMode: "single",
    scenario: {
      schema_version: 1,
      name: "",
      base_url: "",
      default_headers: [],
      initial_variables: [],
      steps: [],
    },
    selectedStepId: null,
    studioTab: "edit",
    stepSubTab: "req",
    studioTopbarCollapsed: false,
    studioReview: null,
    dryRunReport: null,
    dryRunBusy: false,
    preflightBusy: false,
    singleTargetTestReport: null,
    stepTestReports: {},
    preflightAsyncReport: null,
    runs: [],
    compareIds: [],
    historyTab: "runs",
    historyRunSearch: "",
    historyStatusFilter: "all",
    historyConfigSearch: "",
    historyConfigKindFilter: "all",
    confirmDeleteRunId: null,
    confirmDeleteConfigKey: null,
    promoteRecentId: null,
    hoverIndex: {
      throughput: null,
      latency: null,
      errors: null,
    },
    openapi: {
      sourcePath: null,
      sourceContent: null,
      sourceFilename: null,
      sourceName: null,
      catalog: null,
      selectedKeys: [],
      focusedKey: null,
      search: "",
      tag: "all",
      method: "all",
      serverIdx: 0,
      serverVars: {},
      baseUrlOverride: "",
      includeOptional: false,
      generateBodies: true,
      authStrategy: "auto",
      authTokenUrl: "",
      authOperation: null,
      busy: false,
    },
  };

  const els = {
    metaColorScheme: document.querySelector('meta[name="color-scheme"]'),
    formLiveAnnouncer: document.getElementById("form-live-announcer"),
    toggleSidebarBtn: document.getElementById("toggle-sidebar-btn"),
    workspaceLayout: document.getElementById("workspace-layout"),
    configSidebar: document.getElementById("config-sidebar"),
    appVersionPill: document.getElementById("app-version-pill"),
    phaseBadge: document.getElementById("phase-badge"),
    metaMethod: document.getElementById("meta-method"),
    metaUrl: document.getElementById("meta-url"),
    timerElapsed: document.getElementById("timer-elapsed"),
    timerDuration: document.getElementById("timer-duration"),
    runProgress: document.getElementById("run-progress"),
    runProgressFill: document.getElementById("run-progress-fill"),
    returnLiveBtn: document.getElementById("return-live-btn"),
    pauseChartsBtn: document.getElementById("pause-charts-btn"),
    exportMenuTrigger: document.getElementById("export-menu-trigger"),
    exportMenu: document.getElementById("export-menu"),
    exportMenuList: document.querySelector("#export-menu [focusgroup]"),
    aboutBtn: document.getElementById("about-btn"),
    aboutDialog: document.getElementById("about-dialog"),
    aboutVersionBadge: document.getElementById("about-version-badge"),
    aboutDescription: document.getElementById("about-description"),
    aboutRuntimeMeta: document.getElementById("about-runtime-meta"),
    aboutLatestMeta: document.getElementById("about-latest-meta"),
    aboutLatestCard: document.getElementById("about-latest-card"),
    aboutChangelogSearch: document.getElementById("about-changelog-search"),
    aboutChangelogCategory: document.getElementById("about-changelog-category"),
    aboutChangelogVersion: document.getElementById("about-changelog-version"),
    aboutChangelogCount: document.getElementById("about-changelog-count"),
    aboutChangelogResetBtn: document.getElementById("about-changelog-reset-btn"),
    aboutChangelogContainer: document.getElementById("about-changelog-container"),
    themeToggleBtn: document.getElementById("theme-toggle"),
    stopRunBtn: document.getElementById("stop-run-btn"),
    connectionBanner: document.getElementById("connection-banner"),
    kpiWindowRps: document.getElementById("kpi-window-rps"),
    kpiAvgRps: document.getElementById("kpi-avg-rps"),
    kpiThroughputCadence: document.getElementById("kpi-throughput-cadence"),
    kpiActiveVus: document.getElementById("kpi-active-vus"),
    kpiRampUp: document.getElementById("kpi-ramp-up"),
    kpiTotalReqs: document.getElementById("kpi-total-reqs"),
    kpiTotalBytes: document.getElementById("kpi-total-bytes"),
    kpiSuccessRate: document.getElementById("kpi-success-rate"),
    kpiErrorRate: document.getElementById("kpi-error-rate"),
    kpiLatencySummary: document.getElementById("kpi-latency-summary"),
    kpiLatencyMax: document.getElementById("kpi-latency-max"),
    kpiLatencyCadence: document.getElementById("kpi-latency-cadence"),
    kpiRefreshRadios: Array.from(document.querySelectorAll('input[name="kpi-refresh-rate"]')),
    kpiTransferRate: document.getElementById("kpi-transfer-rate"),
    kpiTimeout: document.getElementById("kpi-timeout"),
    finalSummaryPanel: document.getElementById("final-summary-panel"),
    finalDurationMeta: document.getElementById("final-duration-meta"),
    finalSummaryGrid: document.getElementById("final-summary-grid"),
    statusTotalMeta: document.getElementById("status-total-meta"),
    statusTableBody: document.getElementById("status-table-body"),
    errorTotalMeta: document.getElementById("error-total-meta"),
    errorTableBody: document.getElementById("error-table-body"),
    metaBodyInfo: document.getElementById("meta-body-info"),
    metaHeadersBody: document.getElementById("meta-headers-body"),
    chartThroughput: document.getElementById("chart-throughput"),
    chartLatency: document.getElementById("chart-latency"),
    chartErrors: document.getElementById("chart-errors"),
    tooltipThroughput: document.getElementById("tooltip-throughput"),
    tooltipLatency: document.getElementById("tooltip-latency"),
    tooltipErrors: document.getElementById("tooltip-errors"),
    presetDirtyPill: document.getElementById("preset-dirty-pill"),
    presetSelect: document.getElementById("preset-select"),
    presetNewBtn: document.getElementById("preset-new-btn"),
    presetSaveBtn: document.getElementById("preset-save-btn"),
    presetSaveAsBtn: document.getElementById("preset-save-as-btn"),
    presetDeleteBtn: document.getElementById("preset-delete-btn"),
    presetDeleteConfirm: document.getElementById("preset-delete-confirm"),
    presetDeleteConfirmBtn: document.getElementById("preset-delete-confirm-btn"),
    presetDeleteCancelBtn: document.getElementById("preset-delete-cancel-btn"),
    sidebarImportOpenapiBtn: document.getElementById("sidebar-import-openapi-btn"),
    presetSavePanel: document.getElementById("preset-save-panel"),
    presetNameInput: document.getElementById("preset-name-input"),
    presetDescInput: document.getElementById("preset-desc-input"),
    presetCommitBtn: document.getElementById("preset-commit-btn"),
    presetCancelBtn: document.getElementById("preset-cancel-btn"),
    configForm: document.getElementById("config-form"),
    cfgMethod: document.getElementById("cfg-method"),
    cfgUrl: document.getElementById("cfg-url"),
    cfgTestRequestBtn: document.getElementById("cfg-test-request-btn"),
    cfgSingleTestResult: document.getElementById("cfg-single-test-result"),
    cfgConcurrency: document.getElementById("cfg-concurrency"),
    cfgDuration: document.getElementById("cfg-duration"),
    cfgRampUp: document.getElementById("cfg-ramp-up"),
    cfgTimeout: document.getElementById("cfg-timeout"),
    addHeaderBtn: document.getElementById("add-header-btn"),
    headersList: document.getElementById("headers-list"),
    bodyTabs: Array.from(document.querySelectorAll('[role="tab"][data-body-mode]')),
    bodyPanels: {
      none: document.getElementById("body-panel-none"),
      raw: document.getElementById("body-panel-raw"),
      file: document.getElementById("body-panel-file"),
    },
    bodyRawBytes: document.getElementById("body-raw-bytes"),
    formatJsonBtn: document.getElementById("format-json-btn"),
    cfgBodyRaw: document.getElementById("cfg-body-raw"),
    cfgBodyFile: document.getElementById("cfg-body-file"),
    chooseBodyFileBtn: document.getElementById("choose-body-file-btn"),
    bodyFileMeta: document.getElementById("body-file-meta"),
    autoExportDetails: document.getElementById("auto-export-details"),
    cfgOutputJson: document.getElementById("cfg-output-json"),
    cfgOutputCsv: document.getElementById("cfg-output-csv"),
    cfgOutputPdf: document.getElementById("cfg-output-pdf"),
    cfgAuthDetails: document.getElementById("cfg-auth-details"),
    studioAuthDetails: document.getElementById("studio-auth-details"),
    cfgSetupDetails: document.getElementById("cfg-setup-details"),
    cfgSetupCount: document.getElementById("cfg-setup-count"),
    cfgAddSetupStepBtn: document.getElementById("cfg-add-setup-step-btn"),
    cfgVarChips: document.getElementById("cfg-var-chips"),
    cfgSetupStepsList: document.getElementById("cfg-setup-steps-list"),
    configOsWarning: document.getElementById("config-os-warning"),
    configFormError: document.getElementById("config-form-error"),
    startRunBtn: document.getElementById("start-run-btn"),
    copyCliBtn: document.getElementById("copy-cli-btn"),
    cliPreviewBox: document.getElementById("cli-preview-box"),
    runHistoryCount: document.getElementById("run-history-count"),
    runComparePanel: document.getElementById("run-compare-panel"),
    runHistoryBody: document.getElementById("run-history-body"),
    workspaceNav: document.getElementById("workspace-nav"),
    navLiveMonitor: document.getElementById("nav-live-monitor"),
    navSequenceStudio: document.getElementById("nav-sequence-studio"),
    navHistoryConfigs: document.getElementById("nav-history-configs"),
    navHistoryCount: document.getElementById("nav-history-count"),
    navStepCount: document.getElementById("nav-step-count"),
    clearViewBtn: document.getElementById("clear-view-btn"),
    historyConfigsView: document.getElementById("history-configs-view"),
    historyReadonlyBanner: document.getElementById("history-readonly-banner"),
    historySubTablist: document.getElementById("history-sub-tablist"),
    historySubTabs: Array.from(document.querySelectorAll('[role="tab"][data-history-tab]')),
    historyPanels: {
      runs: document.getElementById("history-panel-runs"),
      configs: document.getElementById("history-panel-configs"),
    },
    historyRunsTabCount: document.getElementById("history-runs-tab-count"),
    historyConfigsTabCount: document.getElementById("history-configs-tab-count"),
    historyRunSearch: document.getElementById("history-run-search"),
    historyStatusFilter: document.getElementById("history-status-filter"),
    historyRunsSummaryMeta: document.getElementById("history-runs-summary-meta"),
    historyClearRunsBtn: document.getElementById("history-clear-runs-btn"),
    historyClearRunsConfirm: document.getElementById("history-clear-runs-confirm"),
    historyClearRunsConfirmText: document.getElementById("history-clear-runs-confirm-text"),
    historyClearRunsConfirmBtn: document.getElementById("history-clear-runs-confirm-btn"),
    historyClearRunsCancelBtn: document.getElementById("history-clear-runs-cancel-btn"),
    historyConfigSearch: document.getElementById("history-config-search"),
    historyConfigKindFilter: document.getElementById("history-config-kind-filter"),
    historyConfigsSummaryMeta: document.getElementById("history-configs-summary-meta"),
    historyClearRecentBtn: document.getElementById("history-clear-recent-btn"),
    historyClearRecentConfirm: document.getElementById("history-clear-recent-confirm"),
    historyClearRecentConfirmText: document.getElementById("history-clear-recent-confirm-text"),
    historyClearRecentConfirmBtn: document.getElementById("history-clear-recent-confirm-btn"),
    historyClearRecentCancelBtn: document.getElementById("history-clear-recent-cancel-btn"),
    historySavePresetPanel: document.getElementById("history-save-preset-panel"),
    historySavePresetName: document.getElementById("history-save-preset-name"),
    historySavePresetDesc: document.getElementById("history-save-preset-desc"),
    historySavePresetCommitBtn: document.getElementById("history-save-preset-commit-btn"),
    historySavePresetCancelBtn: document.getElementById("history-save-preset-cancel-btn"),
    historySavePresetError: document.getElementById("history-save-preset-error"),
    historyConfigsBody: document.getElementById("history-configs-body"),
    sequenceSidebarSummary: document.getElementById("sequence-sidebar-summary"),
    sidebarSeqTitle: document.getElementById("sidebar-seq-title"),
    sidebarSeqStatus: document.getElementById("sidebar-seq-status"),
    sidebarStepChain: document.getElementById("sidebar-step-chain"),
    sidebarEditSequenceBtn: document.getElementById("sidebar-edit-sequence-btn"),
    sidebarDryRunBtn: document.getElementById("sidebar-dry-run-btn"),
    singleModeFields: document.getElementById("single-mode-fields"),
    singleModeRequestDetails: document.getElementById("single-mode-request-details"),
    convertToSequenceBtn: document.getElementById("convert-to-sequence-btn"),
    journeySummaryPanel: document.getElementById("journey-summary-panel"),
    journeyCompletionMeta: document.getElementById("journey-completion-meta"),
    journeySummaryGrid: document.getElementById("journey-summary-grid"),
    stepBreakdownPanel: document.getElementById("step-breakdown-panel"),
    stepBreakdownMeta: document.getElementById("step-breakdown-meta"),
    stepTableBody: document.getElementById("step-table-body"),
    sequenceStudioView: document.getElementById("sequence-studio-view"),
    studioActiveBanner: document.getElementById("studio-active-banner"),
    studioTopbarPanel: document.getElementById("studio-topbar-panel"),
    studioTopbarCompactBar: document.getElementById("studio-topbar-compact-bar"),
    studioTopbarBody: document.getElementById("studio-topbar-body"),
    studioTopbarToggleBtn: document.getElementById("studio-topbar-toggle-btn"),
    studioTopbarToggleLabel: document.getElementById("studio-topbar-toggle-label"),
    studioTopbarSummaryTitle: document.getElementById("studio-topbar-summary-title"),
    studioTopbarSummaryWorkload: document.getElementById("studio-topbar-summary-workload"),
    studioTopbarSummaryBaseUrl: document.getElementById("studio-topbar-summary-base-url"),
    studioTopbarSummaryAuth: document.getElementById("studio-topbar-summary-auth"),
    studioSharedDetails: document.getElementById("studio-shared-details"),
    studioPresetSelect: document.getElementById("studio-preset-select"),
    studioSeqName: document.getElementById("studio-seq-name"),
    studioNewBtn: document.getElementById("studio-new-btn"),
    studioSaveBtn: document.getElementById("studio-save-btn"),
    studioSaveAsBtn: document.getElementById("studio-save-as-btn"),
    studioImportOpenapiBtn: document.getElementById("studio-import-openapi-btn"),
    openapiDialog: document.getElementById("openapi-dialog"),
    openapiSpecVersionPill: document.getElementById("openapi-spec-version-pill"),
    openapiChooseFileBtn: document.getElementById("openapi-choose-file-btn"),
    openapiTogglePasteBtn: document.getElementById("openapi-toggle-paste-btn"),
    openapiFileInput: document.getElementById("openapi-file-input"),
    openapiSourceMeta: document.getElementById("openapi-source-meta"),
    openapiPastePanel: document.getElementById("openapi-paste-panel"),
    openapiPasteInput: document.getElementById("openapi-paste-input"),
    openapiParsePasteBtn: document.getElementById("openapi-parse-paste-btn"),
    openapiCancelPasteBtn: document.getElementById("openapi-cancel-paste-btn"),
    openapiErrorBanner: document.getElementById("openapi-error-banner"),
    openapiWarningsDetails: document.getElementById("openapi-warnings-details"),
    openapiWarningsCount: document.getElementById("openapi-warnings-count"),
    openapiWarningsList: document.getElementById("openapi-warnings-list"),
    openapiWorkspace: document.getElementById("openapi-workspace"),
    openapiSpecTitle: document.getElementById("openapi-spec-title"),
    openapiSpecAuthSummary: document.getElementById("openapi-spec-auth-summary"),
    openapiOpsCountMeta: document.getElementById("openapi-ops-count-meta"),
    openapiServerSelect: document.getElementById("openapi-server-select"),
    openapiBaseUrlInput: document.getElementById("openapi-base-url-input"),
    openapiIncludeOptional: document.getElementById("openapi-include-optional"),
    openapiGenerateBodies: document.getElementById("openapi-generate-bodies"),
    openapiServerVars: document.getElementById("openapi-server-vars"),
    openapiAuthStrategy: document.getElementById("openapi-auth-strategy"),
    openapiAuthTokenUrlWrap: document.getElementById("openapi-auth-token-url-wrap"),
    openapiAuthTokenUrl: document.getElementById("openapi-auth-token-url"),
    openapiAuthCandidatesWrap: document.getElementById("openapi-auth-candidates-wrap"),
    openapiOpSearch: document.getElementById("openapi-op-search"),
    openapiTagFilter: document.getElementById("openapi-tag-filter"),
    openapiMethodFilter: document.getElementById("openapi-method-filter"),
    openapiFilteredMeta: document.getElementById("openapi-filtered-meta"),
    openapiSelectVisibleBtn: document.getElementById("openapi-select-visible-btn"),
    openapiClearSelectionBtn: document.getElementById("openapi-clear-selection-btn"),
    openapiOpsList: document.getElementById("openapi-ops-list"),
    openapiSelectedCountLabel: document.getElementById("openapi-selected-count-label"),
    openapiSelectedList: document.getElementById("openapi-selected-list"),
    openapiPreviewStatus: document.getElementById("openapi-preview-status"),
    openapiPreviewBox: document.getElementById("openapi-preview-box"),
    openapiFooterHint: document.getElementById("openapi-footer-hint"),
    openapiImportSingleBtn: document.getElementById("openapi-import-single-btn"),
    openapiAppendSeqBtn: document.getElementById("openapi-append-seq-btn"),
    openapiReplaceSeqBtn: document.getElementById("openapi-replace-seq-btn"),
    studioPresetSavePanel: document.getElementById("studio-preset-save-panel"),
    studioPresetNameInput: document.getElementById("studio-preset-name-input"),
    studioPresetDescInput: document.getElementById("studio-preset-desc-input"),
    studioPresetCommitBtn: document.getElementById("studio-preset-commit-btn"),
    studioPresetCancelBtn: document.getElementById("studio-preset-cancel-btn"),
    studioBaseUrl: document.getElementById("studio-base-url"),
    studioConcurrency: document.getElementById("studio-concurrency"),
    studioDuration: document.getElementById("studio-duration"),
    studioRampUp: document.getElementById("studio-ramp-up"),
    studioTimeout: document.getElementById("studio-timeout"),
    studioValidateBtn: document.getElementById("studio-validate-btn"),
    studioDryRunBtn: document.getElementById("studio-dry-run-btn"),
    studioPreflightAsyncBtn: document.getElementById("studio-preflight-async-btn"),
    studioStartBtn: document.getElementById("studio-start-btn"),
    studioAddDefaultHeaderBtn: document.getElementById("studio-add-default-header-btn"),
    studioDefaultHeadersList: document.getElementById("studio-default-headers-list"),
    studioAddInitVarBtn: document.getElementById("studio-add-init-var-btn"),
    studioInitVarsList: document.getElementById("studio-init-vars-list"),
    studioValidationBanner: document.getElementById("studio-validation-banner"),
    studioSetupPipelineCount: document.getElementById("studio-setup-pipeline-count"),
    studioAddSetupStepBtn: document.getElementById("studio-add-setup-step-btn"),
    studioSetupPipelineList: document.getElementById("studio-setup-pipeline-list"),
    studioPipelineCount: document.getElementById("studio-pipeline-count"),
    studioAddStepBtn: document.getElementById("studio-add-step-btn"),
    stepPipelineList: document.getElementById("studio-pipeline-list"),
    studioWorkspaceTablist: document.getElementById("studio-workspace-tablist"),
    studioTabs: Array.from(document.querySelectorAll('[role="tab"][data-studio-tab]')),
    studioPanels: {
      edit: document.getElementById("studio-panel-edit"),
      review: document.getElementById("studio-panel-review"),
    },
    stepEditorEmpty: document.getElementById("step-editor-empty"),
    stepEditorForm: document.getElementById("step-editor-form"),
    stepNameInput: document.getElementById("step-name-input"),
    stepMethodSelect: document.getElementById("step-method-select"),
    stepPhaseSelect: document.getElementById("step-phase-select"),
    stepUseAuthCheckbox: document.getElementById("step-use-auth-checkbox"),
    stepEnabledCheckbox: document.getElementById("step-enabled-checkbox"),
    stepUrlInput: document.getElementById("step-url-input"),
    stepTestIncludeAuth: document.getElementById("step-test-include-auth"),
    stepTestEventBtn: document.getElementById("step-test-event-btn"),
    stepTestResult: document.getElementById("step-test-result"),
    stepPromoteAuthBtn: document.getElementById("step-promote-auth-btn"),
    stepVarChips: document.getElementById("step-var-chips"),
    stepSubTablist: document.getElementById("step-sub-tablist"),
    stepSubTabs: Array.from(document.querySelectorAll('[role="tab"][data-step-subtab]')),
    stepSubPanels: {
      req: document.getElementById("step-panel-req"),
      extract: document.getElementById("step-panel-extract"),
      flow: document.getElementById("step-panel-flow"),
    },
    stepAddHeaderBtn: document.getElementById("step-add-header-btn"),
    stepHeadersList: document.getElementById("step-headers-list"),
    stepInheritedHeadersDetails: document.getElementById("step-inherited-headers-details"),
    stepInheritedHeadersList: document.getElementById("step-inherited-headers-list"),
    stepBodyTabs: Array.from(document.querySelectorAll('[role="tab"][data-step-body-mode]')),
    stepBodyPanels: {
      none: document.getElementById("step-body-panel-none"),
      raw: document.getElementById("step-body-panel-raw"),
      file: document.getElementById("step-body-panel-file"),
    },
    stepBodyRawBytes: document.getElementById("step-body-raw-bytes"),
    stepFormatJsonBtn: document.getElementById("step-format-json-btn"),
    stepBodyRawInput: document.getElementById("step-body-raw-input"),
    stepBodyFileInput: document.getElementById("step-body-file-input"),
    stepChooseBodyFileBtn: document.getElementById("step-choose-body-file-btn"),
    stepAddExtractorBtn: document.getElementById("step-add-extractor-btn"),
    stepExtractorsList: document.getElementById("step-extractors-list"),
    stepStatusMode: document.getElementById("step-status-mode"),
    stepStatusExactWrap: document.getElementById("step-status-exact-wrap"),
    stepStatusExact: document.getElementById("step-status-exact"),
    stepStatusRangeWrap: document.getElementById("step-status-range-wrap"),
    stepStatusMin: document.getElementById("step-status-min"),
    stepStatusMax: document.getElementById("step-status-max"),
    stepOnFailure: document.getElementById("step-on-failure"),
    stepThinkTime: document.getElementById("step-think-time"),
    stepTimeoutOverride: document.getElementById("step-timeout-override"),
    stepAddJsonCheckBtn: document.getElementById("step-add-json-check-btn"),
    stepJsonChecksList: document.getElementById("step-json-checks-list"),
    studioReviewStatusPill: document.getElementById("studio-review-status-pill"),
    studioRefreshReviewBtn: document.getElementById("studio-refresh-review-btn"),
    studioCopyCliBtn: document.getElementById("studio-copy-cli-btn"),
    studioCliPreview: document.getElementById("studio-cli-preview"),
    studioReviewAlerts: document.getElementById("studio-review-alerts"),
    studioReviewTableBody: document.getElementById("studio-review-table-body"),
    preflightAsyncSummaryBadge: document.getElementById("preflight-async-summary-badge"),
    studioRunPreflightAsyncBtn: document.getElementById("studio-run-preflight-async-btn"),
    preflightAsyncResults: document.getElementById("preflight-async-results"),
    dryRunSummaryBadge: document.getElementById("dry-run-summary-badge"),
    studioRunDryRunBtn: document.getElementById("studio-run-dry-run-btn"),
    dryRunTraceList: document.getElementById("dry-run-trace-list"),
  };

  function sessionToken() {
    return typeof window.__RL_SESSION_TOKEN__ === "string" && window.__RL_SESSION_TOKEN__.length > 0
      ? window.__RL_SESSION_TOKEN__
      : null;
  }

  async function apiFetch(url, options = {}) {
    const headers = new Headers(options.headers || {});
    const token = sessionToken();
    if (token) {
      headers.set("X-RL-Session", token);
    }
    return fetch(url, {
      cache: "no-store",
      credentials: "same-origin",
      ...options,
      headers,
    });
  }

  function isSensitiveHeaderName(name) {
    const lower = String(name || "").trim().toLowerCase();
    return (
      SENSITIVE_HEADER_NAMES.has(lower) ||
      lower.includes("token") ||
      lower.includes("secret") ||
      lower.includes("password") ||
      lower.includes("credential") ||
      lower.includes("key")
    );
  }

  function readStoredScheme() {
    try {
      const value = localStorage.getItem(STORAGE_KEY);
      return value === "light" || value === "dark" ? value : null;
    } catch (_) {
      return null;
    }
  }

  function writeStoredScheme(value) {
    try {
      localStorage.setItem(STORAGE_KEY, value);
    } catch (_) {}
  }

  function removeStoredScheme() {
    try {
      localStorage.removeItem(STORAGE_KEY);
    } catch (_) {}
  }

  function systemScheme() {
    return colorSchemeMql.matches ? "dark" : "light";
  }

  function renderedScheme() {
    return readStoredScheme() ?? systemScheme();
  }

  function applyMetaScheme(value) {
    if (els.metaColorScheme) {
      els.metaColorScheme.content = value;
    }
  }

  function initThemeControls() {
    if (els.themeToggleBtn) {
      els.themeToggleBtn.addEventListener("click", () => {
        const target = renderedScheme() === "dark" ? "light" : "dark";
        if (target !== systemScheme()) {
          writeStoredScheme(target);
          applyMetaScheme(target);
        } else {
          removeStoredScheme();
          applyMetaScheme("light dark");
        }
        drawAllCharts();
      });
    }

    colorSchemeMql.addEventListener("change", () => {
      drawAllCharts();
    });

    window.addEventListener("storage", (event) => {
      if (event.key === STORAGE_KEY || event.key === null) {
        applyMetaScheme(readStoredScheme() ?? "light dark");
        drawAllCharts();
      }
    });
  }

  function readStoredKpiRefreshMs() {
    try {
      const raw = localStorage.getItem(KPI_REFRESH_STORAGE_KEY);
      if (raw === null) return DEFAULT_KPI_REFRESH_MS;
      const parsed = Number(raw);
      return VALID_KPI_REFRESH_MS.has(parsed) ? parsed : DEFAULT_KPI_REFRESH_MS;
    } catch (_) {
      return DEFAULT_KPI_REFRESH_MS;
    }
  }

  function writeStoredKpiRefreshMs(ms) {
    try {
      localStorage.setItem(KPI_REFRESH_STORAGE_KEY, String(ms));
    } catch (_) {}
  }

  function formatKpiCadenceLabel(ms) {
    if (ms === 0) return "Live";
    if (ms === 10000) return "10s";
    return "5s";
  }

  function formatKpiCadenceAnnouncement(ms) {
    if (ms === 0) {
      return "Live Throughput and Window Latency refresh set to Live.";
    }
    if (ms === 10000) {
      return "Live Throughput and Window Latency refresh set to 10 seconds.";
    }
    return "Live Throughput and Window Latency refresh set to 5 seconds.";
  }

  function syncKpiRefreshUi() {
    const label = formatKpiCadenceLabel(state.kpiRefreshIntervalMs);
    for (const radio of els.kpiRefreshRadios) {
      radio.checked = Number(radio.value) === state.kpiRefreshIntervalMs;
    }
    if (els.kpiThroughputCadence) {
      els.kpiThroughputCadence.textContent = label;
    }
    if (els.kpiLatencyCadence) {
      els.kpiLatencyCadence.textContent = label;
    }
  }

  function setKpiRefreshIntervalMs(ms, { persist = true, announce = false } = {}) {
    const normalized = VALID_KPI_REFRESH_MS.has(ms) ? ms : DEFAULT_KPI_REFRESH_MS;
    state.kpiRefreshIntervalMs = normalized;
    if (persist) {
      writeStoredKpiRefreshMs(normalized);
    }
    syncKpiRefreshUi();

    if (announce && els.formLiveAnnouncer) {
      els.formLiveAnnouncer.textContent = formatKpiCadenceAnnouncement(normalized);
    }

    const latest = state.snapshots[state.snapshots.length - 1];
    if (latest) {
      updateCadencedKpis(latest, true);
    }
  }

  function initKpiRefreshControls() {
    state.kpiRefreshIntervalMs = readStoredKpiRefreshMs();
    syncKpiRefreshUi();

    for (const radio of els.kpiRefreshRadios) {
      radio.addEventListener("change", () => {
        if (!radio.checked) return;
        setKpiRefreshIntervalMs(Number(radio.value), { persist: true, announce: true });
      });
    }

    window.addEventListener("storage", (event) => {
      if (event.key === KPI_REFRESH_STORAGE_KEY || event.key === null) {
        setKpiRefreshIntervalMs(readStoredKpiRefreshMs(), {
          persist: false,
          announce: false,
        });
      }
    });
  }

  function formatNumber(n) {
    return Number(n || 0).toLocaleString();
  }

  function formatBytes(bytes) {
    const b = Number(bytes || 0);
    const kb = 1024;
    const mb = kb * 1024;
    const gb = mb * 1024;
    if (b < kb) return `${Math.round(b)} B`;
    if (b < mb) return `${(b / kb).toFixed(2)} KB`;
    if (b < gb) return `${(b / mb).toFixed(2)} MB`;
    return `${(b / gb).toFixed(2)} GB`;
  }

  function formatRate(bytesPerSec) {
    const bps = Number(bytesPerSec || 0);
    const kb = 1024;
    const mb = kb * 1024;
    const gb = mb * 1024;
    if (bps < kb) return `${bps.toFixed(2)} B/s`;
    if (bps < mb) return `${(bps / kb).toFixed(2)} KB/s`;
    if (bps < gb) return `${(bps / mb).toFixed(2)} MB/s`;
    return `${(bps / gb).toFixed(2)} GB/s`;
  }

  function formatMs(ms) {
    return `${Number(ms || 0).toFixed(2)} ms`;
  }

  function formatSeconds(secs) {
    return `${Number(secs || 0).toFixed(1)}s`;
  }

  function showBanner(message, isError = false) {
    if (!els.connectionBanner) return;
    els.connectionBanner.textContent = message;
    els.connectionBanner.classList.toggle("notice-error", isError);
    els.connectionBanner.hidden = false;
  }

  function hideBanner() {
    if (!els.connectionBanner) return;
    els.connectionBanner.hidden = true;
    els.connectionBanner.classList.remove("notice-error");
    els.connectionBanner.textContent = "";
  }

  function announceStatus(message) {
    if (els.formLiveAnnouncer) {
      els.formLiveAnnouncer.textContent = message || "";
    }
  }

  function sanitizeDisplayUrl(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return "--";
    try {
      const parsed = new URL(trimmed);
      if (parsed.username) parsed.username = "REDACTED";
      if (parsed.password) parsed.password = "REDACTED";
      return parsed.toString();
    } catch (_) {
      return trimmed;
    }
  }

  function formatTimestampLocal(iso) {
    if (!iso) return "--";
    const d = new Date(iso);
    if (Number.isNaN(d.getTime())) return String(iso);
    return d.toLocaleString([], {
      year: "numeric",
      month: "short",
      day: "2-digit",
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  }

  function phaseLabel(phase) {
    switch (phase) {
      case "idle":
        return "Idle";
      case "ramping_up":
        return "Ramping Up";
      case "draining":
        return "Draining";
      case "completed":
        return "Completed";
      case "stopped":
        return "Stopped";
      case "failed":
        return "Failed";
      case "error":
        return "Disconnected";
      default:
        return "Running";
    }
  }

  function phaseBadgeClass(phase) {
    switch (phase) {
      case "idle":
        return "badge-idle";
      case "ramping_up":
        return "badge-ramping";
      case "draining":
        return "badge-draining";
      case "completed":
        return "badge-completed";
      case "stopped":
        return "badge-stopped";
      case "failed":
        return "badge-failed";
      case "error":
        return "badge-error";
      default:
        return "badge-running";
    }
  }

  function setPhaseBadge(phase) {
    if (!els.phaseBadge) return;
    els.phaseBadge.className = `badge ${phaseBadgeClass(phase)}`;
    els.phaseBadge.textContent = phaseLabel(phase);
  }

  function isActivePhase(phase) {
    return phase === "ramping_up" || phase === "running" || phase === "draining";
  }

  function syncClearViewButton(phase) {
    if (!els.clearViewBtn) return;
    const running =
      isActivePhase(phase) ||
      (state.mode === "cli" && !state.completed && !state.viewingRunId && phase !== "idle");
    els.clearViewBtn.disabled = running;
  }

  function syncRunButtonsForPhase(phase) {
    syncClearViewButton(phase);
    if (state.mode !== "interactive") return;
    const running = isActivePhase(phase);
    if (els.startRunBtn) {
      els.startRunBtn.disabled = running;
      els.startRunBtn.textContent = running ? "Benchmark Running..." : "Start Load Test";
    }
    if (els.studioStartBtn) {
      els.studioStartBtn.disabled = running;
      els.studioStartBtn.textContent = running ? "Benchmark Running..." : "Start Load Test";
    }
    if (els.stopRunBtn) {
      els.stopRunBtn.disabled = !running || phase === "draining";
      els.stopRunBtn.textContent =
        phase === "draining"
          ? "Stopping..."
          : running
            ? "Stop Run"
            : phase === "completed"
              ? "Completed"
              : phase === "stopped"
                ? "Stopped"
                : phase === "failed"
                  ? "Failed"
                  : "Stop Run";
    }
    if (typeof toggleStudioReadOnly === "function") {
      toggleStudioReadOnly(running);
    }
  }

  function updateMetaDisplay(meta) {
    state.meta = meta;
    els.metaMethod.textContent = meta.method || "GET";
    els.metaUrl.textContent = meta.url || (meta.phase === "idle" ? "Configure a target to run" : "--");
    els.metaUrl.title = meta.url || "";
    els.timerDuration.textContent = formatSeconds(meta.duration_secs);
    els.kpiRampUp.textContent = `Ramp-up: ${Number(meta.ramp_up_secs || 0).toFixed(1)}s`;
    els.kpiTimeout.textContent = `Timeout: ${meta.timeout_ms} ms`;

    if (meta.request_mode === "sequence" && meta.scenario) {
      els.metaBodyInfo.textContent = `${meta.scenario.step_count} ordered steps`;
    } else if (meta.has_body) {
      els.metaBodyInfo.textContent = `Request body: ${formatBytes(meta.body_size_bytes)}`;
    } else {
      els.metaBodyInfo.textContent = "No request body";
    }

    if (!state.completed || state.mode === "interactive") {
      setPhaseBadge(meta.phase);
    }

    syncRunButtonsForPhase(meta.phase);
    renderMetaTable(meta);

    if (state.snapshots.length === 0) {
      els.kpiActiveVus.textContent = `0 / ${meta.concurrency}`;
    }
  }

  function renderMetaTable(meta) {
    const tbody = els.metaHeadersBody;
    tbody.replaceChildren();

    const isSeq = meta.request_mode === "sequence" && meta.scenario;
    const rows = isSeq
      ? [
          ["Sequence Name", meta.scenario.name || meta.url || "--"],
          ["Base URL", meta.scenario.base_url || "(per-step absolute URLs)"],
          ["Enabled Steps", String(meta.scenario.step_count)],
          ["Target Concurrency", `${meta.concurrency} VUs`],
          ["Configured Duration", `${Number(meta.duration_secs).toFixed(2)} s`],
          ["Ramp-Up Duration", `${Number(meta.ramp_up_secs).toFixed(2)} s`],
          ["Default Timeout", `${meta.timeout_ms} ms`],
        ]
      : [
          ["Target URL", meta.url || "--"],
          ["HTTP Method", meta.method || "GET"],
          ["Target Concurrency", `${meta.concurrency} VUs`],
          ["Configured Duration", `${Number(meta.duration_secs).toFixed(2)} s`],
          ["Ramp-Up Duration", `${Number(meta.ramp_up_secs).toFixed(2)} s`],
          ["Request Timeout", `${meta.timeout_ms} ms`],
        ];
    if (meta.preset_name) {
      rows.unshift(["Preset", meta.preset_name]);
    }
    if (meta.auth && meta.auth.enabled) {
      rows.push([
        "Auth Token Provider",
        `${meta.auth.method || "POST"} ${meta.auth.target_preview || "--"} (${meta.auth.scope || "run_shared"}, ${meta.auth.injection_summary || "bearer"}, var: ${meta.auth.variable_name || "access_token"})`,
      ]);
    }
    if (Number(meta.setup_step_count || 0) > 0) {
      rows.push(["Pre-Run Setup Steps", String(meta.setup_step_count)]);
    }
    if (isSeq && Array.isArray(meta.scenario.steps)) {
      for (const st of meta.scenario.steps) {
        rows.push([
          `Step #${st.order_number}: ${st.name}`,
          `${st.method} ${st.target_preview} (${st.on_failure})`,
        ]);
      }
    }

    const headerEntries = Object.entries(meta.headers || {}).sort(([a], [b]) => a.localeCompare(b));
    for (const [key, val] of headerEntries) {
      rows.push([`Header: ${key}`, val]);
    }

    for (const [label, value] of rows) {
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = label;
      const td = document.createElement("td");
      td.className = "mono";
      td.textContent = String(value);
      tr.append(th, td);
      tbody.appendChild(tr);
    }
  }

  function renderJourneySummary(journey, isFinal) {
    if (!els.journeySummaryPanel || !els.journeySummaryGrid) return;
    if (!journey) {
      els.journeySummaryPanel.hidden = true;
      els.journeySummaryGrid.replaceChildren();
      return;
    }

    const started = journey.started_iterations || 0;
    const completed = journey.completed_iterations || 0;
    const aborted = journey.aborted_iterations || 0;
    const pct = Number(journey.completion_rate_pct || 0);
    const iterPerSec = Number(journey.iterations_per_sec || 0);
    const dist = isFinal ? journey.duration : journey.window_duration_ms;

    if (els.journeyCompletionMeta) {
      els.journeyCompletionMeta.textContent = `${completed} / ${started} completed (${pct.toFixed(2)}%)`;
    }

    const items = [
      ["Started Iterations", formatNumber(started)],
      ["Completed Iterations", `${formatNumber(completed)} (${pct.toFixed(2)}%)`],
      ["Aborted Iterations", formatNumber(aborted)],
      ["Journeys / sec", `${iterPerSec.toFixed(2)} iter/s`],
      ["Journey p50", formatMs(dist ? (isFinal ? dist.p50_ms : dist.p50) : 0)],
      ["Journey p95", formatMs(dist ? (isFinal ? dist.p95_ms : dist.p95) : 0)],
      ["Journey p99", formatMs(dist ? (isFinal ? dist.p99_ms : dist.p99) : 0)],
      ["Journey Max", formatMs(dist ? (isFinal ? dist.max_ms : dist.max) : 0)],
    ];

    els.journeySummaryGrid.replaceChildren();
    for (const [label, value] of items) {
      const item = document.createElement("div");
      item.className = "summary-stat-item";
      const k = document.createElement("div");
      k.className = "stat-k";
      k.textContent = label;
      const v = document.createElement("div");
      v.className = "stat-v";
      v.textContent = value;
      item.append(k, v);
      els.journeySummaryGrid.appendChild(item);
    }
    els.journeySummaryPanel.hidden = false;
  }

  function renderStepBreakdownTable(steps, isFinal) {
    if (!els.stepBreakdownPanel || !els.stepTableBody) return;
    if (!Array.isArray(steps) || steps.length === 0) {
      els.stepBreakdownPanel.hidden = true;
      return;
    }

    if (els.stepBreakdownMeta) {
      els.stepBreakdownMeta.textContent = `${steps.length} step${steps.length === 1 ? "" : "s"}`;
    }
    els.stepTableBody.replaceChildren();

    for (const step of steps) {
      const tr = document.createElement("tr");
      const thName = document.createElement("th");
      thName.scope = "row";
      thName.textContent = step.step_name || step.step_id;

      const tdOrder = document.createElement("td");
      tdOrder.className = "mono";
      tdOrder.textContent = `#${step.order_number}`;

      const tdMethod = document.createElement("td");
      tdMethod.className = "mono";
      tdMethod.textContent = step.method || "GET";

      const tdTarget = document.createElement("td");
      tdTarget.className = "mono";
      tdTarget.textContent = step.target_preview || "--";

      const tdReqs = document.createElement("td");
      tdReqs.className = "col-num";
      tdReqs.textContent = formatNumber(step.total_requests || 0);

      const rpsVal = isFinal ? step.requests_per_sec : step.avg_rps;
      const tdRps = document.createElement("td");
      tdRps.className = "col-num";
      tdRps.textContent = `${Number(rpsVal || 0).toFixed(1)}`;

      const lat = isFinal ? step.latencies : step.window_latency_ms;
      const p50 = lat ? (isFinal ? lat.p50_ms : lat.p50) : 0;
      const p95 = lat ? (isFinal ? lat.p95_ms : lat.p95) : 0;
      const p99 = lat ? (isFinal ? lat.p99_ms : lat.p99) : 0;

      const tdP50 = document.createElement("td");
      tdP50.className = "col-num";
      tdP50.textContent = formatMs(p50);

      const tdP95 = document.createElement("td");
      tdP95.className = "col-num";
      tdP95.textContent = formatMs(p95);

      const tdP99 = document.createElement("td");
      tdP99.className = "col-num";
      tdP99.textContent = formatMs(p99);

      const errs = isFinal
        ? Math.max(0, (step.total_requests || 0) - (step.successful_requests || 0) - (step.other_statuses || 0))
        : step.error_count || 0;
      const tdErrAbort = document.createElement("td");
      tdErrAbort.className = "mono col-num";
      tdErrAbort.textContent = `${formatNumber(errs)} / ${formatNumber(step.aborted_iterations || 0)}`;

      tr.append(thName, tdOrder, tdMethod, tdTarget, tdReqs, tdRps, tdP50, tdP95, tdP99, tdErrAbort);
      els.stepTableBody.appendChild(tr);
    }

    els.stepBreakdownPanel.hidden = false;
  }

  function resetTelemetryDisplay() {
    state.snapshots = [];
    state.renderedSnapshots = [];
    state.finalStats = null;
    state.completed = false;
    state.stopRequested = false;
    state.hasRenderedCadencedKpiSample = false;
    state.lastCadencedKpiElapsedMs = null;
    state.lastCadencedKpiSnap = null;

    els.kpiWindowRps.textContent = "0.0 req/s";
    els.kpiAvgRps.textContent = "Avg: 0.0 req/s";
    els.kpiActiveVus.textContent = `0 / ${state.meta ? state.meta.concurrency : 0}`;
    els.kpiTotalReqs.textContent = "0";
    els.kpiTotalBytes.textContent = "Transferred: 0 B";
    els.kpiSuccessRate.textContent = "100.00%";
    els.kpiErrorRate.textContent = "Errors: 0 (0.00%)";
    els.kpiLatencySummary.textContent = "0.00 / 0.00 / 0.00 ms";
    els.kpiLatencyMax.textContent = "Window Max: 0.00 ms";
    els.kpiTransferRate.textContent = "0.00 B/s";
    els.timerElapsed.textContent = "0.0s";
    els.runProgress.setAttribute("aria-valuenow", "0");
    els.runProgressFill.style.inlineSize = "0%";
    els.finalSummaryPanel.hidden = true;
    els.finalSummaryGrid.replaceChildren();
    renderJourneySummary(null, false);
    renderStepBreakdownTable(null, false);
    renderStatusTable({}, 0);
    renderErrorTable({}, 0);
    drawAllCharts();
  }

  function updateCadencedKpis(snap, force = false) {
    if (!snap) return;

    const snapElapsedMs = Number.isFinite(snap.elapsed_secs)
      ? snap.elapsed_secs * 1000
      : Number(snap.timestamp_ms || 0);
    const elapsedDeltaMs =
      state.lastCadencedKpiElapsedMs === null
        ? Infinity
        : snapElapsedMs - state.lastCadencedKpiElapsedMs;
    const shouldUpdate =
      force ||
      state.kpiRefreshIntervalMs === 0 ||
      !state.hasRenderedCadencedKpiSample ||
      elapsedDeltaMs < 0 ||
      elapsedDeltaMs >= state.kpiRefreshIntervalMs - 20;

    if (!shouldUpdate) {
      return;
    }

    let displayRps = Number(snap.window_rps || 0);
    if (
      !force &&
      state.kpiRefreshIntervalMs > 0 &&
      state.lastCadencedKpiSnap &&
      Number.isFinite(snap.elapsed_secs) &&
      Number.isFinite(state.lastCadencedKpiSnap.elapsed_secs) &&
      snap.elapsed_secs > state.lastCadencedKpiSnap.elapsed_secs &&
      snap.total_requests >= state.lastCadencedKpiSnap.total_requests
    ) {
      const deltaReqs = snap.total_requests - state.lastCadencedKpiSnap.total_requests;
      const deltaSecs = snap.elapsed_secs - state.lastCadencedKpiSnap.elapsed_secs;
      if (deltaSecs > 0) {
        displayRps = deltaReqs / deltaSecs;
      }
    }

    els.kpiWindowRps.textContent = `${displayRps.toFixed(1)} req/s`;
    if (state.completed && state.finalStats) {
      els.kpiAvgRps.textContent = `Final Avg: ${state.finalStats.requests_per_sec.toFixed(1)} req/s`;
    } else {
      els.kpiAvgRps.textContent = `Avg: ${Number(snap.avg_rps || 0).toFixed(1)} req/s`;
    }

    const w = snap.window_latency_ms || { p50: 0, p95: 0, p99: 0, max: 0 };
    els.kpiLatencySummary.textContent = `${w.p50.toFixed(2)} / ${w.p95.toFixed(2)} / ${w.p99.toFixed(2)} ms`;
    els.kpiLatencyMax.textContent = `Window Max: ${w.max.toFixed(2)} ms`;

    state.hasRenderedCadencedKpiSample = true;
    state.lastCadencedKpiElapsedMs = snapElapsedMs;
    state.lastCadencedKpiSnap = snap;
  }

  function updateKpisFromSnapshot(snap, options = {}) {
    const targetConcurrency = state.meta ? state.meta.concurrency : snap.active_workers;
    const durationSecs = snap.duration_secs || (state.meta ? state.meta.duration_secs : 0);

    updateCadencedKpis(snap, Boolean(options.forceCadenced));
    els.kpiActiveVus.textContent = `${snap.active_workers} / ${targetConcurrency}`;
    els.kpiTotalReqs.textContent = formatNumber(snap.total_requests);
    els.kpiTotalBytes.textContent = `Transferred: ${formatBytes(snap.total_bytes)}`;

    const total = snap.total_requests || 0;
    const totalErrors = Math.max(0, total - (snap.successful_requests || 0) - (snap.other_statuses || 0));
    const successPct = total > 0 ? (snap.successful_requests / total) * 100 : 100;
    const errorPct = total > 0 ? (totalErrors / total) * 100 : 0;

    els.kpiSuccessRate.textContent = `${successPct.toFixed(2)}%`;
    els.kpiErrorRate.textContent = `Errors: ${formatNumber(totalErrors)} (${errorPct.toFixed(2)}%)`;

    els.kpiTransferRate.textContent = formatRate(snap.bytes_per_sec);

    els.timerElapsed.textContent = formatSeconds(snap.elapsed_secs);
    if (durationSecs > 0) {
      els.timerDuration.textContent = formatSeconds(durationSecs);
      const pct = Math.min(100, Math.max(0, (snap.elapsed_secs / durationSecs) * 100));
      els.runProgress.setAttribute("aria-valuenow", Math.round(pct).toString());
      els.runProgressFill.style.inlineSize = `${pct.toFixed(1)}%`;
    }

    if (!state.completed) {
      setPhaseBadge(snap.phase);
      syncRunButtonsForPhase(snap.phase);
    }

    renderJourneySummary(snap.journey_snapshot, false);
    renderStepBreakdownTable(snap.step_snapshots, false);
    renderStatusTable(snap.status_distribution, snap.total_requests);
    renderErrorTable(snap.error_breakdown, snap.total_requests);
  }

  function renderStatusTable(statusDistribution, totalRequests) {
    const tbody = els.statusTableBody;
    tbody.replaceChildren();

    const entries = Object.entries(statusDistribution || {}).sort(
      ([a], [b]) => Number(a) - Number(b)
    );
    els.statusTotalMeta.textContent = `${entries.length} code${entries.length === 1 ? "" : "s"}`;

    if (entries.length === 0) {
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = "--";
      const tdReason = document.createElement("td");
      tdReason.textContent = "No responses recorded yet";
      const tdCount = document.createElement("td");
      tdCount.className = "col-num";
      tdCount.textContent = "0";
      const tdShare = document.createElement("td");
      tdShare.className = "col-num";
      tdShare.textContent = "0.00%";
      tr.append(th, tdReason, tdCount, tdShare);
      tbody.appendChild(tr);
      return;
    }

    for (const [codeStr, count] of entries) {
      const code = Number(codeStr);
      const reason = HTTP_REASONS[code] || "HTTP Status";
      const share = totalRequests > 0 ? (count / totalRequests) * 100 : 0;

      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = codeStr;
      const tdReason = document.createElement("td");
      tdReason.textContent = reason;
      const tdCount = document.createElement("td");
      tdCount.className = "col-num";
      tdCount.textContent = formatNumber(count);
      const tdShare = document.createElement("td");
      tdShare.className = "col-num";
      tdShare.textContent = `${share.toFixed(2)}%`;
      tr.append(th, tdReason, tdCount, tdShare);
      tbody.appendChild(tr);
    }
  }

  function renderErrorTable(errorBreakdown, totalRequests) {
    const tbody = els.errorTableBody;
    tbody.replaceChildren();

    const entries = Object.entries(errorBreakdown || {}).sort((a, b) => b[1] - a[1]);
    const totalErrors = entries.reduce((acc, [, c]) => acc + c, 0);
    els.errorTotalMeta.textContent = `${formatNumber(totalErrors)} error${totalErrors === 1 ? "" : "s"}`;

    if (entries.length === 0) {
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = "None";
      const tdCount = document.createElement("td");
      tdCount.className = "col-num";
      tdCount.textContent = "0";
      const tdShare = document.createElement("td");
      tdShare.className = "col-num";
      tdShare.textContent = "0.00%";
      tr.append(th, tdCount, tdShare);
      tbody.appendChild(tr);
      return;
    }

    for (const [category, count] of entries) {
      const share = totalRequests > 0 ? (count / totalRequests) * 100 : 0;
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = category;
      const tdCount = document.createElement("td");
      tdCount.className = "col-num";
      tdCount.textContent = formatNumber(count);
      const tdShare = document.createElement("td");
      tdShare.className = "col-num";
      tdShare.textContent = `${share.toFixed(2)}%`;
      tr.append(th, tdCount, tdShare);
      tbody.appendChild(tr);
    }
  }

  function applyFinalStats(stats) {
    const finalPhase = state.meta?.phase === "stopped" ? "stopped" : "completed";
    state.completed = true;
    state.finalStats = stats;
    setPhaseBadge(finalPhase);
    syncRunButtonsForPhase(finalPhase);

    if (!state.viewingRunId) {
      hideBanner();
    }

    if (state.mode === "cli" && els.stopRunBtn) {
      els.stopRunBtn.disabled = true;
      els.stopRunBtn.textContent = finalPhase === "stopped" ? "Stopped" : "Completed";
    }

    const latestSnap = state.snapshots[state.snapshots.length - 1];
    if (latestSnap) {
      updateCadencedKpis(latestSnap, true);
    } else if (stats.latencies) {
      els.kpiWindowRps.textContent = `${stats.requests_per_sec.toFixed(1)} req/s`;
      els.kpiLatencySummary.textContent = `${stats.latencies.p50_ms.toFixed(2)} / ${stats.latencies.p95_ms.toFixed(2)} / ${stats.latencies.p99_ms.toFixed(2)} ms`;
      els.kpiLatencyMax.textContent = `Window Max: ${stats.latencies.max_ms.toFixed(2)} ms`;
    }

    els.kpiAvgRps.textContent = `Final Avg: ${stats.requests_per_sec.toFixed(1)} req/s`;
    els.kpiTotalReqs.textContent = formatNumber(stats.total_requests);
    els.kpiTotalBytes.textContent = `Transferred: ${formatBytes(stats.total_bytes)}`;
    els.kpiTransferRate.textContent = formatRate(stats.bytes_per_sec);
    els.kpiActiveVus.textContent = `0 / ${state.meta ? state.meta.concurrency : 0}`;

    const total = stats.total_requests || 0;
    const totalErrors = Math.max(0, total - (stats.successful_requests || 0) - (stats.other_statuses || 0));
    const successPct = total > 0 ? (stats.successful_requests / total) * 100 : 100;
    const errorPct = total > 0 ? (totalErrors / total) * 100 : 0;
    els.kpiSuccessRate.textContent = `${successPct.toFixed(2)}%`;
    els.kpiErrorRate.textContent = `Errors: ${formatNumber(totalErrors)} (${errorPct.toFixed(2)}%)`;

    els.timerElapsed.textContent = formatSeconds(stats.total_duration_secs);
    els.runProgress.setAttribute("aria-valuenow", "100");
    els.runProgressFill.style.inlineSize = "100%";

    renderStatusTable(stats.status_distribution, stats.total_requests);
    renderErrorTable(stats.error_breakdown, stats.total_requests);
    if (stats.scenario_stats) {
      renderJourneySummary(stats.scenario_stats.journeys, true);
      renderStepBreakdownTable(stats.scenario_stats.steps, true);
    }

    const lat = stats.latencies;
    const summaryItems = [
      ["Total Requests", formatNumber(stats.total_requests)],
      ["Avg RPS", `${stats.requests_per_sec.toFixed(1)} req/s`],
      ["Min", formatMs(lat.min_ms)],
      ["Mean", formatMs(lat.mean_ms)],
      ["Median (p50)", formatMs(lat.p50_ms)],
      ["p90", formatMs(lat.p90_ms)],
      ["p95", formatMs(lat.p95_ms)],
      ["p99", formatMs(lat.p99_ms)],
      ["p99.9", formatMs(lat.p99_9_ms)],
      ["Max", formatMs(lat.max_ms)],
      ["Std Dev", formatMs(lat.std_dev_ms)],
      ["Transfer Rate", formatRate(stats.bytes_per_sec)],
    ];
    if (
      (stats.auth_acquisitions || 0) > 0 ||
      (stats.auth_refreshes || 0) > 0 ||
      (stats.auth_failures || 0) > 0
    ) {
      summaryItems.push(
        ["Auth Acquisitions", formatNumber(stats.auth_acquisitions || 0)],
        ["Auth Refreshes", formatNumber(stats.auth_refreshes || 0)],
        ["Auth Failures", formatNumber(stats.auth_failures || 0)]
      );
    }
    if ((stats.setup_steps_executed || 0) > 0) {
      summaryItems.push(["Setup Steps Executed", formatNumber(stats.setup_steps_executed || 0)]);
    }

    els.finalDurationMeta.textContent = `Completed in ${stats.total_duration_secs.toFixed(2)}s`;
    els.finalSummaryGrid.replaceChildren();

    for (const [label, value] of summaryItems) {
      const item = document.createElement("div");
      item.className = "summary-stat-item";
      const k = document.createElement("div");
      k.className = "stat-k";
      k.textContent = label;
      const v = document.createElement("div");
      v.className = "stat-v";
      v.textContent = value;
      item.append(k, v);
      els.finalSummaryGrid.appendChild(item);
    }

    els.finalSummaryPanel.hidden = false;
  }

  function mergeSnapshots(incoming) {
    if (!Array.isArray(incoming) || incoming.length === 0) return;

    const byElapsed = new Map();
    for (const snap of state.snapshots) {
      byElapsed.set(`${snap.timestamp_ms}_${snap.elapsed_secs.toFixed(4)}`, snap);
    }
    for (const snap of incoming) {
      byElapsed.set(`${snap.timestamp_ms}_${snap.elapsed_secs.toFixed(4)}`, snap);
    }
    state.snapshots = Array.from(byElapsed.values()).sort(
      (a, b) => a.elapsed_secs - b.elapsed_secs
    );
    if (!state.viewingRunId) {
      state.liveSnapshots = state.snapshots.slice();
    }
    if (!state.paused) {
      state.renderedSnapshots = state.snapshots.slice();
    }
    const latest = state.snapshots[state.snapshots.length - 1];
    if (latest) {
      updateKpisFromSnapshot(latest, { forceCadenced: true });
    }
    if (!state.paused) {
      drawAllCharts();
    }
  }

  function appendSnapshot(snap) {
    state.liveSnapshots.push(snap);
    if (state.liveSnapshots.length > 3600) {
      state.liveSnapshots.shift();
    }
    if (state.viewingRunId) {
      return;
    }

    state.snapshots.push(snap);
    if (state.snapshots.length > 3600) {
      state.snapshots.shift();
    }
    updateKpisFromSnapshot(snap, { forceCadenced: false });
    if (!state.paused) {
      state.renderedSnapshots = state.snapshots.slice();
      drawAllCharts();
    }
  }

  function computePerTickSeries(snaps) {
    const rows = [];
    for (let i = 0; i < snaps.length; i += 1) {
      const cur = snaps[i];
      const prev = i > 0 ? snaps[i - 1] : null;
      rows.push({
        elapsed_secs: cur.elapsed_secs,
        ok2xx: Math.max(0, cur.successful_requests - (prev ? prev.successful_requests : 0)),
        err4xx: Math.max(0, cur.client_errors - (prev ? prev.client_errors : 0)),
        err5xx: Math.max(0, cur.server_errors - (prev ? prev.server_errors : 0)),
        errNet: Math.max(0, cur.transport_errors - (prev ? prev.transport_errors : 0)),
      });
    }
    return rows;
  }

  function getCssToken(name, fallback) {
    const val = getComputedStyle(document.documentElement).getPropertyValue(name).trim();
    return val || fallback;
  }

  function drawChartCanvas(canvas, hoverIdx, spec) {
    if (!canvas) return;
    const rect = canvas.getBoundingClientRect();
    if (rect.width <= 10 || rect.height <= 10) return;

    const dpr = window.devicePixelRatio || 1;
    const width = Math.round(rect.width);
    const height = Math.round(rect.height);
    if (canvas.width !== Math.round(width * dpr) || canvas.height !== Math.round(height * dpr)) {
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
    }

    const ctx = canvas.getContext("2d");
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const isDark = renderedScheme() === "dark";
    const textMuted = getCssToken(
      isDark ? "--text-muted-dark" : "--text-muted-light",
      isDark ? "#94a3b8" : "#64748b"
    );
    const gridColor = getCssToken(
      isDark ? "--grid-line-dark" : "--grid-line-light",
      isDark ? "rgba(241, 245, 249, 0.09)" : "rgba(15, 23, 42, 0.08)"
    );
    const pad = { top: 14, right: spec.rightAxis ? 48 : 14, bottom: 26, left: 56 };
    const plotW = Math.max(20, width - pad.left - pad.right);
    const plotH = Math.max(20, height - pad.top - pad.bottom);

    const data = spec.data;
    if (!data || data.length === 0) {
      ctx.fillStyle = textMuted;
      ctx.font = "12px sans-serif";
      ctx.textAlign = "center";
      ctx.fillText(
        state.mode === "interactive" && state.meta && state.meta.phase === "idle"
          ? "Configure a target and start a benchmark run"
          : "Waiting for telemetry snapshots...",
        width / 2,
        height / 2
      );
      return;
    }

    let maxLeft = 1;
    let maxRight = 1;
    for (const row of data) {
      for (const s of spec.series) {
        const val = s.getValue(row);
        if (s.axis === "right") {
          if (val > maxRight) maxRight = val;
        } else if (val > maxLeft) {
          maxLeft = val;
        }
      }
    }
    maxLeft = maxLeft * 1.12 || 1;
    maxRight = Math.max(maxRight * 1.12, 1);

    const xMin = data[0].elapsed_secs;
    const xMax = Math.max(data[data.length - 1].elapsed_secs, xMin + 0.25);
    const xSpan = xMax - xMin || 1;

    const toX = (elapsed) => pad.left + ((elapsed - xMin) / xSpan) * plotW;
    const toYLeft = (v) => pad.top + plotH - (Math.min(v, maxLeft) / maxLeft) * plotH;
    const toYRight = (v) => pad.top + plotH - (Math.min(v, maxRight) / maxRight) * plotH;

    ctx.strokeStyle = gridColor;
    ctx.lineWidth = 1;
    ctx.fillStyle = textMuted;
    ctx.font = "11px ui-monospace, SFMono-Regular, Menlo, monospace";

    const yTicks = 4;
    for (let i = 0; i <= yTicks; i += 1) {
      const frac = i / yTicks;
      const y = pad.top + plotH - frac * plotH;
      ctx.beginPath();
      ctx.moveTo(pad.left, y);
      ctx.lineTo(pad.left + plotW, y);
      ctx.stroke();

      const leftLabelVal = maxLeft * frac;
      ctx.textAlign = "right";
      ctx.textBaseline = "middle";
      ctx.fillText(spec.formatLeft(leftLabelVal), pad.left - 8, y);

      if (spec.rightAxis) {
        const rightLabelVal = maxRight * frac;
        ctx.textAlign = "left";
        ctx.fillText(spec.formatRight(rightLabelVal), pad.left + plotW + 8, y);
      }
    }

    const xTicks = Math.min(5, Math.max(2, Math.floor(plotW / 110)));
    ctx.textBaseline = "top";
    for (let i = 0; i <= xTicks; i += 1) {
      const frac = i / xTicks;
      const elapsed = xMin + xSpan * frac;
      const x = pad.left + plotW * frac;
      ctx.textAlign = i === 0 ? "left" : i === xTicks ? "right" : "center";
      ctx.fillText(`${elapsed.toFixed(1)}s`, x, pad.top + plotH + 8);
    }

    for (const s of spec.series) {
      const color = getCssToken(s.colorVar, s.fallbackColor);
      const getY = s.axis === "right" ? toYRight : toYLeft;

      ctx.save();
      ctx.strokeStyle = color;
      ctx.lineWidth = s.lineWidth || 2;
      if (s.dashed) {
        ctx.setLineDash([5, 4]);
      }

      ctx.beginPath();
      for (let i = 0; i < data.length; i += 1) {
        const x = data.length === 1 ? pad.left + plotW / 2 : toX(data[i].elapsed_secs);
        const y = getY(s.getValue(data[i]));
        if (i === 0) ctx.moveTo(x, y);
        else ctx.lineTo(x, y);
      }
      ctx.stroke();

      if (s.fillAlpha && data.length > 1) {
        ctx.setLineDash([]);
        ctx.lineTo(toX(data[data.length - 1].elapsed_secs), pad.top + plotH);
        ctx.lineTo(toX(data[0].elapsed_secs), pad.top + plotH);
        ctx.closePath();
        ctx.globalAlpha = s.fillAlpha;
        ctx.fillStyle = color;
        ctx.fill();
      }
      ctx.restore();
    }

    if (hoverIdx !== null && hoverIdx >= 0 && hoverIdx < data.length) {
      const row = data[hoverIdx];
      const hx = data.length === 1 ? pad.left + plotW / 2 : toX(row.elapsed_secs);

      ctx.save();
      ctx.strokeStyle = textMuted;
      ctx.lineWidth = 1;
      ctx.setLineDash([3, 3]);
      ctx.beginPath();
      ctx.moveTo(hx, pad.top);
      ctx.lineTo(hx, pad.top + plotH);
      ctx.stroke();
      ctx.restore();

      for (const s of spec.series) {
        const color = getCssToken(s.colorVar, s.fallbackColor);
        const getY = s.axis === "right" ? toYRight : toYLeft;
        const hy = getY(s.getValue(row));
        ctx.fillStyle = color;
        ctx.beginPath();
        ctx.arc(hx, hy, 3.5, 0, Math.PI * 2);
        ctx.fill();
      }
    }
  }

  function buildChartSpecs() {
    const snaps = state.renderedSnapshots;
    const perTick = computePerTickSeries(snaps);

    return {
      throughput: {
        canvas: els.chartThroughput,
        tooltip: els.tooltipThroughput,
        data: snaps,
        rightAxis: true,
        formatLeft: (v) => (v >= 1000 ? `${(v / 1000).toFixed(1)}k` : v.toFixed(0)),
        formatRight: (v) => Math.round(v).toString(),
        series: [
          {
            label: "Window RPS",
            colorVar: "--series-rps",
            fallbackColor: "#0ea5e9",
            axis: "left",
            fillAlpha: 0.12,
            getValue: (r) => r.window_rps,
            formatValue: (v) => `${v.toFixed(1)} req/s`,
          },
          {
            label: "Avg RPS",
            colorVar: "--series-avg",
            fallbackColor: "#6366f1",
            axis: "left",
            dashed: true,
            getValue: (r) => r.avg_rps,
            formatValue: (v) => `${v.toFixed(1)} req/s`,
          },
          {
            label: "Active VUs",
            colorVar: "--series-vus",
            fallbackColor: "#f59e0b",
            axis: "right",
            getValue: (r) => r.active_workers,
            formatValue: (v) => `${v} VUs`,
          },
        ],
      },
      latency: {
        canvas: els.chartLatency,
        tooltip: els.tooltipLatency,
        data: snaps,
        rightAxis: false,
        formatLeft: (v) => (v >= 100 ? v.toFixed(0) : v.toFixed(1)),
        series: [
          {
            label: "p50",
            colorVar: "--series-p50",
            fallbackColor: "#10b981",
            getValue: (r) => r.window_latency_ms.p50,
            formatValue: (v) => `${v.toFixed(2)} ms`,
          },
          {
            label: "p90",
            colorVar: "--series-p90",
            fallbackColor: "#38bdf8",
            getValue: (r) => r.window_latency_ms.p90,
            formatValue: (v) => `${v.toFixed(2)} ms`,
          },
          {
            label: "p95",
            colorVar: "--series-p95",
            fallbackColor: "#f59e0b",
            getValue: (r) => r.window_latency_ms.p95,
            formatValue: (v) => `${v.toFixed(2)} ms`,
          },
          {
            label: "p99",
            colorVar: "--series-p99",
            fallbackColor: "#f43f5e",
            getValue: (r) => r.window_latency_ms.p99,
            formatValue: (v) => `${v.toFixed(2)} ms`,
          },
          {
            label: "max",
            colorVar: "--series-max",
            fallbackColor: "#a855f7",
            dashed: true,
            getValue: (r) => r.window_latency_ms.max,
            formatValue: (v) => `${v.toFixed(2)} ms`,
          },
        ],
      },
      errors: {
        canvas: els.chartErrors,
        tooltip: els.tooltipErrors,
        data: perTick,
        rightAxis: false,
        formatLeft: (v) => (v >= 1000 ? `${(v / 1000).toFixed(1)}k` : Math.round(v).toString()),
        series: [
          {
            label: "2xx",
            colorVar: "--series-2xx",
            fallbackColor: "#10b981",
            fillAlpha: 0.1,
            getValue: (r) => r.ok2xx,
            formatValue: (v) => `${formatNumber(v)} reqs`,
          },
          {
            label: "4xx",
            colorVar: "--series-4xx",
            fallbackColor: "#f59e0b",
            getValue: (r) => r.err4xx,
            formatValue: (v) => `${formatNumber(v)} reqs`,
          },
          {
            label: "5xx",
            colorVar: "--series-5xx",
            fallbackColor: "#ef4444",
            getValue: (r) => r.err5xx,
            formatValue: (v) => `${formatNumber(v)} reqs`,
          },
          {
            label: "Transport",
            colorVar: "--series-net",
            fallbackColor: "#ec4899",
            getValue: (r) => r.errNet,
            formatValue: (v) => `${formatNumber(v)} errs`,
          },
        ],
      },
    };
  }

  function drawAllCharts() {
    const specs = buildChartSpecs();
    for (const [key, spec] of Object.entries(specs)) {
      drawChartCanvas(spec.canvas, state.hoverIndex[key], spec);
    }
  }

  function bindChartHover(key, canvas, tooltipEl) {
    if (!canvas || !tooltipEl) return;

    canvas.addEventListener("mousemove", (event) => {
      const specs = buildChartSpecs();
      const spec = specs[key];
      const data = spec.data;
      if (!data || data.length === 0) {
        tooltipEl.hidden = true;
        return;
      }

      const rect = canvas.getBoundingClientRect();
      const padLeft = 56;
      const padRight = spec.rightAxis ? 48 : 14;
      const plotW = Math.max(20, rect.width - padLeft - padRight);
      const relX = Math.min(plotW, Math.max(0, event.clientX - rect.left - padLeft));
      const idx =
        data.length === 1
          ? 0
          : Math.min(data.length - 1, Math.round((relX / plotW) * (data.length - 1)));

      state.hoverIndex[key] = idx;
      drawChartCanvas(canvas, idx, spec);

      const row = data[idx];
      const lines = [`t = ${row.elapsed_secs.toFixed(2)}s`];
      for (const s of spec.series) {
        lines.push(`${s.label}: ${s.formatValue(s.getValue(row))}`);
      }
      tooltipEl.textContent = lines.join("\n");
      tooltipEl.style.whiteSpace = "pre";
      tooltipEl.hidden = false;

      const tipLeft = Math.min(rect.width - 170, Math.max(8, event.clientX - rect.left + 12));
      tooltipEl.style.left = `${tipLeft}px`;
      tooltipEl.style.top = "10px";
    });

    canvas.addEventListener("mouseleave", () => {
      state.hoverIndex[key] = null;
      tooltipEl.hidden = true;
      drawAllCharts();
    });
  }

  // Accessible validation & live announcement synchronized with :user-invalid
  const FormValidationController = (() => {
    const dirtyState = new WeakMap();
    const flagged = new WeakSet();
    const announced = new WeakSet();
    const supportsUserInvalid = typeof CSS !== "undefined" && CSS.supports("selector(:user-invalid)");
    let announceTimer = null;
    let announcedField = null;

    function linkError(el, shown) {
      const errorId = el.dataset.error;
      if (!errorId) return;
      const ids = (el.getAttribute("aria-describedby") || "")
        .split(/\s+/)
        .filter((id) => id && id !== errorId);
      if (shown) ids.push(errorId);
      if (ids.length) el.setAttribute("aria-describedby", ids.join(" "));
      else el.removeAttribute("aria-describedby");
    }

    function spokenText(node) {
      const copy = node.cloneNode(true);
      copy.querySelectorAll('[aria-hidden="true"]').forEach((n) => n.remove());
      copy
        .querySelectorAll('[role="img"][aria-label]')
        .forEach((n) => n.replaceWith(`${n.getAttribute("aria-label")}: `));
      return copy.textContent.replace(/\s+/g, " ").trim();
    }

    function announceError(el) {
      if (!els.formLiveAnnouncer) return;
      const errorEl = document.getElementById(el.dataset.error);
      if (!errorEl) return;
      const labelEl = el.labels && el.labels[0];
      const label = labelEl ? `${spokenText(labelEl)}: ` : "";
      clearTimeout(announceTimer);
      els.formLiveAnnouncer.textContent = "";
      announcedField = el;
      announceTimer = setTimeout(() => {
        els.formLiveAnnouncer.textContent = label + spokenText(errorEl);
      }, 500);
    }

    function isElInvalid(el) {
      if (supportsUserInvalid) {
        return el.matches(":user-invalid") || el.classList.contains("user-invalid-fallback");
      }
      return el.classList.contains("user-invalid-fallback");
    }

    function syncAria(el, announce = false) {
      if (!el.matches || !el.matches("input, select, textarea")) return;
      const invalid = isElInvalid(el);
      if (invalid) {
        if (announce && !announced.has(el)) {
          announceError(el);
          announced.add(el);
        }
        el.setAttribute("aria-invalid", "true");
        linkError(el, true);
        flagged.add(el);
      } else if (flagged.has(el) || el.getAttribute("aria-invalid") !== "true") {
        el.setAttribute("aria-invalid", "false");
        linkError(el, false);
        flagged.delete(el);
        announced.delete(el);
        if (announcedField === el) {
          clearTimeout(announceTimer);
          if (els.formLiveAnnouncer) els.formLiveAnnouncer.textContent = "";
        }
      }
    }

    function updateFallbackState(input) {
      if (supportsUserInvalid || !input.validity) return;
      const isValid = input.validity.valid;
      input.classList.toggle("user-invalid-fallback", !isValid);
      input.classList.toggle("user-valid-fallback", isValid);
    }

    function setFieldError(el, message) {
      if (!el) return;
      const errId = el.dataset.error;
      const errEl = errId ? document.getElementById(errId) : null;
      if (message) {
        el.setCustomValidity(message);
        if (errEl) {
          errEl.replaceChildren();
          const icon = document.createElement("span");
          icon.setAttribute("role", "img");
          icon.setAttribute("aria-label", "Error");
          icon.textContent = "! ";
          errEl.append(icon, document.createTextNode(message));
        }
        el.classList.add("user-invalid-fallback");
        if (!supportsUserInvalid) {
          dirtyState.set(el, { hasInteracted: true, hasBlurred: true });
          updateFallbackState(el);
        }
      } else {
        el.setCustomValidity("");
        el.classList.remove("user-invalid-fallback");
        if (!supportsUserInvalid) {
          updateFallbackState(el);
        }
      }
      syncAria(el, false);
    }

    function clearFieldError(el) {
      setFieldError(el, "");
    }

    function init(root) {
      if (!root) return;
      root.querySelectorAll("input, select, textarea").forEach((el) => {
        if (!el.hasAttribute("aria-invalid")) el.setAttribute("aria-invalid", "false");
      });

      root.addEventListener(
        "blur",
        (e) => {
          const el = e.target;
          if (!el.checkValidity) return;
          if (!supportsUserInvalid) {
            const st = dirtyState.get(el) || { hasInteracted: false, hasBlurred: false };
            st.hasBlurred = true;
            dirtyState.set(el, st);
            if (st.hasInteracted) updateFallbackState(el);
          }
          syncAria(el, true);
        },
        true
      );

      root.addEventListener("input", (e) => {
        const el = e.target;
        if (!el.checkValidity) return;
        el.setCustomValidity("");
        el.classList.remove("user-invalid-fallback");
        if (!supportsUserInvalid) {
          const st = dirtyState.get(el) || { hasInteracted: false, hasBlurred: false };
          st.hasInteracted = true;
          dirtyState.set(el, st);
          if (st.hasBlurred) updateFallbackState(el);
        }
        if (el.hasAttribute("aria-invalid")) syncAria(el, false);
      });

      root.addEventListener(
        "change",
        (e) => {
          const el = e.target;
          if (!el.checkValidity) return;
          if (!supportsUserInvalid) {
            const st = dirtyState.get(el) || { hasInteracted: false, hasBlurred: false };
            st.hasInteracted = true;
            dirtyState.set(el, st);
            if (st.hasBlurred) updateFallbackState(el);
          }
          syncAria(el, true);
        },
        true
      );

      root.addEventListener(
        "invalid",
        (e) => {
          const el = e.target;
          if (!supportsUserInvalid) {
            dirtyState.set(el, { hasInteracted: true, hasBlurred: true });
            updateFallbackState(el);
          }
          announced.add(el);
          syncAria(el, false);
        },
        true
      );

      root.addEventListener(
        "reset",
        (e) => {
          setTimeout(() => {
            for (const el of e.target.elements || []) {
              dirtyState.delete(el);
              el.classList.remove("user-invalid-fallback", "user-valid-fallback");
              if (el.setCustomValidity) el.setCustomValidity("");
              syncAria(el, false);
            }
          });
        },
        true
      );
    }

    return { init, setFieldError, clearFieldError, syncAria };
  })();

  function parseDurationClientMs(raw, defaultUnit) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return null;
    let mult = defaultUnit === "ms" ? 1 : 1000;
    let numStr = trimmed;
    if (trimmed.endsWith("ms")) {
      mult = 1;
      numStr = trimmed.slice(0, -2).trim();
    } else if (trimmed.endsWith("s")) {
      mult = 1000;
      numStr = trimmed.slice(0, -1).trim();
    } else if (trimmed.endsWith("m")) {
      mult = 60_000;
      numStr = trimmed.slice(0, -1).trim();
    } else if (trimmed.endsWith("h")) {
      mult = 3_600_000;
      numStr = trimmed.slice(0, -1).trim();
    }
    if (!/^\d+$/.test(numStr)) return null;
    return Number(numStr) * mult;
  }

  function validateFormBoundsClient() {
    if (!els.configForm) return true;
    FormValidationController.setFieldError(els.cfgDuration, "");
    FormValidationController.setFieldError(els.cfgRampUp, "");
    FormValidationController.setFieldError(els.cfgTimeout, "");
    if (els.cfgUrl) FormValidationController.setFieldError(els.cfgUrl, "");
    if (els.cfgBodyFile) FormValidationController.setFieldError(els.cfgBodyFile, "");

    if (state.configMode === "single") {
      const rawUrl = els.cfgUrl.value.trim();
      if (!rawUrl) {
        FormValidationController.setFieldError(els.cfgUrl, "Enter a target URL.");
      } else {
        try {
          const parsed = new URL(rawUrl);
          if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
            FormValidationController.setFieldError(
              els.cfgUrl,
              "Only http and https URLs are supported."
            );
          }
        } catch (_) {
          FormValidationController.setFieldError(
            els.cfgUrl,
            "Enter a valid HTTP or HTTPS URL."
          );
        }
      }

      if (state.bodyMode === "file" && !els.cfgBodyFile.value.trim()) {
        FormValidationController.setFieldError(
          els.cfgBodyFile,
          "Select or enter a payload file path."
        );
      }
    }

    const durMs = parseDurationClientMs(els.cfgDuration.value, "s");
    if (durMs === null || durMs <= 0) {
      FormValidationController.setFieldError(
        els.cfgDuration,
        "Duration must be greater than 0ms (e.g. 30s)."
      );
    }

    const timeoutMs = parseDurationClientMs(els.cfgTimeout.value, "ms");
    if (timeoutMs === null || timeoutMs <= 0) {
      FormValidationController.setFieldError(
        els.cfgTimeout,
        "Timeout must be greater than 0ms (e.g. 5000ms)."
      );
    }

    const rampMs = parseDurationClientMs(els.cfgRampUp.value, "s");
    if (rampMs === null) {
      FormValidationController.setFieldError(
        els.cfgRampUp,
        "Invalid ramp-up duration (e.g. 0s or 10s)."
      );
    } else if (durMs !== null && rampMs > durMs) {
      FormValidationController.setFieldError(
        els.cfgRampUp,
        "Ramp-up cannot exceed total benchmark duration."
      );
    }

    if (state.configMode === "sequence") {
      return durMs !== null && durMs > 0 && timeoutMs !== null && timeoutMs > 0 && rampMs !== null && rampMs <= durMs;
    }

    return els.configForm.checkValidity();
  }

  function updateOsWarningBanner() {
    if (!els.configOsWarning || !state.system || !state.system.limits) return;
    const limits = state.system.limits;
    const conc = Math.max(0, Number(els.cfgConcurrency?.value || 0));
    const estFds = conc * 2 + 128;
    if (limits.soft_limit < limits.recommended_min || estFds > limits.soft_limit) {
      els.configOsWarning.textContent = `OS open file limit is ${limits.soft_limit} (concurrency ${conc} needs ~${estFds} FDs). Lower concurrency or raise ulimit -n if socket errors occur.`;
      els.configOsWarning.hidden = false;
    } else {
      els.configOsWarning.hidden = true;
      els.configOsWarning.textContent = "";
    }
  }

  function markFormDirty(dirty = true) {
    state.formDirty = dirty;
    if (els.presetDirtyPill) {
      els.presetDirtyPill.hidden = !dirty;
    }
  }

  function setBodyMode(mode, markDirty = false) {
    const normalized = mode === "raw" || mode === "file" ? mode : "none";
    state.bodyMode = normalized;
    for (const tab of els.bodyTabs) {
      const selected = tab.dataset.bodyMode === normalized;
      tab.setAttribute("aria-selected", selected ? "true" : "false");
      tab.tabIndex = selected ? 0 : -1;
    }
    for (const [key, panel] of Object.entries(els.bodyPanels)) {
      if (!panel) continue;
      panel.hidden = key !== normalized;
    }
    if (markDirty) {
      markFormDirty(true);
    }
  }

  function initBodyTabs() {
    if (els.bodyTabs.length === 0) return;
    els.bodyTabs.forEach((tab, idx) => {
      tab.addEventListener("click", () => {
        setBodyMode(tab.dataset.bodyMode, true);
      });
      tab.addEventListener("keydown", (event) => {
        let nextIdx = null;
        if (event.key === "ArrowRight") {
          nextIdx = (idx + 1) % els.bodyTabs.length;
        } else if (event.key === "ArrowLeft") {
          nextIdx = (idx - 1 + els.bodyTabs.length) % els.bodyTabs.length;
        } else if (event.key === "Home") {
          nextIdx = 0;
        } else if (event.key === "End") {
          nextIdx = els.bodyTabs.length - 1;
        }
        if (nextIdx !== null) {
          event.preventDefault();
          const target = els.bodyTabs[nextIdx];
          target.focus();
          setBodyMode(target.dataset.bodyMode, true);
        }
      });
    });
  }

  function createRepeatRowHeader(variantClass, labels) {
    const hdr = document.createElement("div");
    hdr.className = `repeat-row-header ${variantClass}`;
    hdr.setAttribute("aria-hidden", "true");
    for (const text of labels) {
      const cell = document.createElement("span");
      cell.textContent = text;
      hdr.appendChild(cell);
    }
    return hdr;
  }

  function renderHeaderRows() {
    if (!els.headersList) return;
    els.headersList.replaceChildren();
    if (state.headers.length > 0) {
      els.headersList.appendChild(
        createRepeatRowHeader("repeat-row-header-headers", ["", "Name", "Value", ""])
      );
    }

    state.headers.forEach((entry, idx) => {
      const row = document.createElement("div");
      row.className = "header-row";

      const enabledCb = document.createElement("input");
      enabledCb.type = "checkbox";
      enabledCb.checked = entry.enabled !== false;
      enabledCb.setAttribute("aria-label", `Enable header ${idx + 1}`);
      enabledCb.addEventListener("change", () => {
        entry.enabled = enabledCb.checked;
        markFormDirty(true);
      });

      const nameInput = document.createElement("input");
      nameInput.type = "text";
      nameInput.className = "control-input mono";
      nameInput.placeholder = "Header-Name";
      nameInput.value = entry.name || "";
      nameInput.setAttribute("aria-label", `Header ${idx + 1} name`);

      const valInput = document.createElement("input");
      valInput.className = "control-input mono";
      valInput.placeholder = "Value";
      valInput.value = entry.value || "";
      valInput.setAttribute("aria-label", `Header ${idx + 1} value`);
      valInput.addEventListener("focus", () => {
        lastFocusedSingleInput = valInput;
      });

      const syncSensitiveType = () => {
        const sensitive = isSensitiveHeaderName(nameInput.value);
        if (sensitive && !entry._revealed) {
          valInput.type = "password";
          revealBtn.hidden = false;
        } else if (sensitive) {
          valInput.type = "text";
          revealBtn.hidden = false;
        } else {
          valInput.type = "text";
          revealBtn.hidden = true;
        }
      };

      const revealBtn = document.createElement("button");
      revealBtn.type = "button";
      revealBtn.className = "btn btn-secondary btn-sm";
      revealBtn.textContent = entry._revealed ? "Hide" : "Show";
      revealBtn.addEventListener("click", () => {
        entry._revealed = !entry._revealed;
        revealBtn.textContent = entry._revealed ? "Hide" : "Show";
        syncSensitiveType();
      });

      nameInput.addEventListener("input", () => {
        entry.name = nameInput.value;
        syncSensitiveType();
        syncAuthConflictBanners();
        markFormDirty(true);
      });

      valInput.addEventListener("input", () => {
        entry.value = valInput.value;
        markFormDirty(true);
      });

      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "btn btn-secondary btn-sm";
      removeBtn.textContent = "×";
      removeBtn.setAttribute("aria-label", `Remove header ${idx + 1}`);
      removeBtn.addEventListener("click", () => {
        state.headers.splice(idx, 1);
        renderHeaderRows();
        syncAuthConflictBanners();
        markFormDirty(true);
      });

      syncSensitiveType();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revealBtn, removeBtn);
      row.append(enabledCb, nameInput, valInput, actions);
      els.headersList.appendChild(row);
    });
  }

  let lastFocusedSingleInput = null;

  function isSensitiveAuthFieldKey(key) {
    const lower = String(key || "").trim().toLowerCase();
    return (
      lower.includes("secret") ||
      lower.includes("password") ||
      lower.includes("token") ||
      lower.includes("key") ||
      lower.includes("credential") ||
      lower.includes("pass")
    );
  }

  function normalizeRegexTarget(target) {
    if (!target || typeof target !== "object") return { type: "body" };
    if (target.type === "header") return { type: "header", name: target.name || "" };
    if (target.type === "json_path") return { type: "json_path", path: target.path || "" };
    return { type: "body" };
  }

  function serializeRegexTarget(target) {
    if (!target || target.type === "body") return { type: "body" };
    if (target.type === "header") return { type: "header", name: (target.name || "").trim() };
    if (target.type === "json_path") return { type: "json_path", path: (target.path || "").trim() };
    return { type: "body" };
  }

  function normalizeListSelection(sel) {
    if (!sel) return { type: "first" };
    if (typeof sel === "string") {
      if (sel === "by_vu_id" || sel === "round_robin" || sel === "random") return { type: sel };
      return { type: "first" };
    }
    if (sel.type === "index") return { type: "index", index: Math.max(0, Number(sel.index || 0)) };
    if (sel.type === "by_vu_id" || sel.type === "round_robin" || sel.type === "random") {
      return { type: sel.type };
    }
    return { type: "first" };
  }

  function serializeListSelection(sel) {
    if (!sel || !sel.type || sel.type === "first") return { type: "first" };
    if (sel.type === "index") return { type: "index", index: Math.max(0, Math.floor(Number(sel.index || 0))) };
    if (sel.type === "by_vu_id" || sel.type === "round_robin" || sel.type === "random") {
      return { type: sel.type };
    }
    return { type: "first" };
  }

  function serializeExtractorSource(src) {
    if (!src || !src.type) return { type: "json_path", path: "$.data" };
    if (src.type === "json_path") return { type: "json_path", path: src.path || "" };
    if (src.type === "header") return { type: "header", name: src.name || "" };
    if (src.type === "cookie") return { type: "cookie", name: src.name || "" };
    if (src.type === "regex") {
      const parsedGroup = Number(src.group);
      return {
        type: "regex",
        target: serializeRegexTarget(src.target),
        pattern: src.pattern || "",
        group: Number.isInteger(parsedGroup) && parsedGroup >= 0 ? parsedGroup : 1,
      };
    }
    if (src.type === "json_list") {
      return {
        type: "json_list",
        path: src.path || "",
        select: serializeListSelection(src.select),
      };
    }
    return { type: "status_code" };
  }

  function isTemplateOnlyValue(raw) {
    const trimmed = String(raw || "").trim();
    if (!trimmed) return false;
    return /^\{\{\s*[A-Za-z_][A-Za-z0-9_]*\s*\}\}$/.test(trimmed)
      || /^(?:bearer|basic|token|apikey|api-key|jwt|oauth|digest|hawk|mac)\s+\{\{\s*[A-Za-z_][A-Za-z0-9_]*\s*\}\}$/i.test(trimmed);
  }

  function syncAuthConflictBanners() {
    const showConflict = hasRedundantAuthorizationHeaders();
    for (const prefix of AUTH_PANEL_PREFIXES) {
      const conflictBanner = document.getElementById(`${prefix}-conflict-banner`);
      if (!conflictBanner) continue;
      if (showConflict) {
        conflictBanner.hidden = false;
        conflictBanner.replaceChildren();
        const msg = document.createElement("span");
        msg.textContent =
          "Manual Authorization header duplicates BearerHeader auth injection.";
        const fixBtn = document.createElement("button");
        fixBtn.type = "button";
        fixBtn.className = "btn btn-secondary btn-sm";
        fixBtn.textContent = "Remove redundant Authorization header";
        fixBtn.addEventListener("click", removeRedundantAuthorizationHeaders);
        conflictBanner.append(msg, fixBtn);
      } else {
        conflictBanner.hidden = true;
        conflictBanner.replaceChildren();
      }
    }
  }

  function hasRedundantAuthorizationHeaders() {
    if (!state.auth?.enabled || (state.auth.injection?.type || "bearer_header") !== "bearer_header") {
      return false;
    }
    const isAuthHdr = (h) =>
      h.enabled !== false && String(h.name || "").trim().toLowerCase() === "authorization";
    if (state.configMode === "sequence") {
      if ((state.scenario?.default_headers || []).some(isAuthHdr)) return true;
      for (const st of [...(state.setupSteps || []), ...(state.scenario?.steps || [])]) {
        if (st.enabled !== false && st.use_auth !== false && (st.headers || []).some(isAuthHdr)) {
          return true;
        }
      }
      return false;
    }
    return (state.headers || []).some(isAuthHdr);
  }

  function removeRedundantAuthorizationHeaders() {
    const keepHeader = (h) =>
      !(h.enabled !== false && String(h.name || "").trim().toLowerCase() === "authorization");
    let removed = false;

    if (state.configMode === "sequence") {
      const prevDef = state.scenario.default_headers.length;
      state.scenario.default_headers = state.scenario.default_headers.filter(keepHeader);
      if (state.scenario.default_headers.length !== prevDef) removed = true;

      for (const st of [...(state.setupSteps || []), ...(state.scenario?.steps || [])]) {
        if (st.enabled !== false && st.use_auth !== false && Array.isArray(st.headers)) {
          const prev = st.headers.length;
          st.headers = st.headers.filter(keepHeader);
          if (st.headers.length !== prev) removed = true;
        }
      }

      // Drop orphaned bearer_token initial variable if nothing references it anymore.
      const serializedRest = JSON.stringify({
        dh: state.scenario.default_headers,
        ss: state.setupSteps,
        st: state.scenario.steps,
        au: state.auth,
      });
      if (!serializedRest.includes("{{bearer_token}}")) {
        const prevVars = state.scenario.initial_variables.length;
        state.scenario.initial_variables = state.scenario.initial_variables.filter(
          (v) => v.name !== "bearer_token"
        );
        if (state.scenario.initial_variables.length !== prevVars) removed = true;
      }
    } else {
      const prev = state.headers.length;
      state.headers = state.headers.filter(keepHeader);
      if (state.headers.length !== prev) removed = true;
    }

    if (removed) {
      markFormDirty(true);
      renderHeaderRows();
      renderStudioDefaultHeaders();
      renderStudioInitialVars();
      renderPipelineCards();
      renderStepEditor();
      syncAuthPanels();
      if (state.configMode === "sequence") {
        runSequenceValidation(false);
      }
    }
    return removed;
  }

  function normalizeAuthConfig(rawAuth) {
    const def = createDefaultAuthConfig();
    if (!rawAuth || typeof rawAuth !== "object") return def;
    const inj = rawAuth.injection || {};
    const exp = rawAuth.expiry || {};
    const rawSrc = rawAuth.source && typeof rawAuth.source === "object" ? rawAuth.source : {};
    const srcType = rawSrc.type || "http_endpoint";
    return {
      enabled: Boolean(rawAuth.enabled),
      source: {
        type: srcType,
        value: srcType === "static_token" ? rawSrc.value || "" : "",
        path: srcType === "file" ? rawSrc.path || "" : "",
        format: srcType === "file" && rawSrc.format === "json" ? "json" : "raw",
        token_source: normalizeExtractorSource(
          (srcType === "file" && rawSrc.token_source) || { type: "json_path", path: "$.access_token" }
        ),
        name: srcType === "env_var" ? rawSrc.name || "" : "",
      },
      _staticRevealed: false,
      method: String(rawAuth.method || "POST").toUpperCase(),
      url: rawAuth.url || "",
      headers: Array.isArray(rawAuth.headers)
        ? rawAuth.headers.map((h) => ({
            name: h.name || "",
            value: h.value || "",
            enabled: h.enabled !== false,
            _revealed: false,
          }))
        : [],
      body_mode: rawAuth.body_mode || "none",
      form_fields: Array.isArray(rawAuth.form_fields)
        ? rawAuth.form_fields.map((f) => ({
            key: f.key || "",
            value: f.value || "",
            sensitive: Boolean(f.sensitive),
            enabled: f.enabled !== false,
            _revealed: false,
          }))
        : [],
      body: rawAuth.body || "",
      body_file: rawAuth.body_file || "",
      token_source: normalizeExtractorSource(rawAuth.token_source || { type: "json_path", path: "$.access_token" }),
      variable_name: rawAuth.variable_name || "access_token",
      injection: {
        type: inj.type || "bearer_header",
        header_name: inj.header_name || "X-Auth-Token",
        prefix: inj.prefix ?? "Bearer ",
        param_name: inj.param_name || "access_token",
      },
      scope: rawAuth.scope === "per_vu" ? "per_vu" : "run_shared",
      expiry: {
        expires_in_path: exp.expires_in_path || "",
        fixed_ttl: exp.fixed_ttl || "",
        refresh_margin: exp.refresh_margin || "30s",
        refresh_on_401: exp.refresh_on_401 !== false,
      },
      timeout: rawAuth.timeout || "",
    };
  }

  function serializeAuthSource(src) {
    const t = src?.type || "http_endpoint";
    if (t === "static_token") {
      return {
        type: "static_token",
        value: src.value || "",
      };
    }
    if (t === "file") {
      return {
        type: "file",
        path: (src.path || "").trim(),
        format: src.format === "json" ? "json" : "raw",
        token_source: serializeExtractorSource(
          src.token_source || { type: "json_path", path: "$.access_token" }
        ),
      };
    }
    if (t === "env_var") {
      return {
        type: "env_var",
        name: (src.name || "").trim(),
      };
    }
    return { type: "http_endpoint" };
  }

  function serializeAuthInjection(inj) {
    const t = inj?.type || "bearer_header";
    if (t === "custom_header") {
      return {
        type: "custom_header",
        header_name: (inj.header_name || "").trim() || "X-Auth-Token",
        prefix: inj.prefix ?? "",
      };
    }
    if (t === "query_param") {
      return {
        type: "query_param",
        param_name: (inj.param_name || "").trim() || "access_token",
      };
    }
    if (t === "variable_only") {
      return { type: "variable_only" };
    }
    return { type: "bearer_header" };
  }

  function serializeAuthConfig() {
    const a = state.auth || createDefaultAuthConfig();
    const srcType = a.source?.type || "http_endpoint";
    if (
      !a.enabled &&
      srcType === "http_endpoint" &&
      !(a.url || "").trim()
    ) {
      return null;
    }
    return {
      enabled: Boolean(a.enabled),
      source: serializeAuthSource(a.source),
      method: a.method || "POST",
      url: (a.url || "").trim(),
      headers: (a.headers || [])
        .filter((h) => h.name.trim().length > 0 || h.value.trim().length > 0)
        .map((h) => ({
          name: h.name,
          value: h.value,
          enabled: h.enabled !== false,
        })),
      body_mode: a.body_mode || "none",
      form_fields:
        a.body_mode === "form_urlencoded"
          ? (a.form_fields || [])
              .filter((f) => f.key.trim().length > 0 || f.value.length > 0)
              .map((f) => ({
                key: f.key.trim(),
                value: f.value,
                sensitive: Boolean(f.sensitive),
                enabled: f.enabled !== false,
              }))
          : [],
      body: a.body_mode === "raw_json" ? a.body || "" : null,
      body_file: a.body_mode === "file" ? (a.body_file || "").trim() || null : null,
      token_source: serializeExtractorSource(a.token_source),
      variable_name: (a.variable_name || "").trim() || "access_token",
      injection: serializeAuthInjection(a.injection),
      scope: a.scope === "per_vu" ? "per_vu" : "run_shared",
      expiry: {
        expires_in_path: (a.expiry?.expires_in_path || "").trim() || null,
        fixed_ttl: (a.expiry?.fixed_ttl || "").trim() || null,
        refresh_margin: (a.expiry?.refresh_margin || "").trim() || "30s",
        refresh_on_401: a.expiry?.refresh_on_401 !== false,
      },
      timeout: (a.timeout || "").trim() || null,
    };
  }

  function renderAuthHeadersList(container) {
    if (!container) return;
    container.replaceChildren();
    const list = state.auth.headers || [];
    if (list.length > 0) {
      container.appendChild(
        createRepeatRowHeader("repeat-row-header-headers", ["", "Name", "Value", ""])
      );
    }
    list.forEach((entry, idx) => {
      const row = document.createElement("div");
      row.className = "header-row";

      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = entry.enabled !== false;
      cb.addEventListener("change", () => {
        entry.enabled = cb.checked;
        markFormDirty(true);
      });

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input mono";
      nameIn.placeholder = "Header-Name";
      nameIn.value = entry.name || "";

      const valIn = document.createElement("input");
      valIn.className = "control-input mono";
      valIn.placeholder = "Value";
      valIn.value = entry.value || "";

      const revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn btn-secondary btn-sm";
      const syncSensitive = () => {
        const sens = isSensitiveHeaderName(nameIn.value);
        valIn.type = sens && !entry._revealed ? "password" : "text";
        revBtn.hidden = !sens;
        revBtn.textContent = entry._revealed ? "Hide" : "Show";
      };
      revBtn.addEventListener("click", () => {
        entry._revealed = !entry._revealed;
        syncSensitive();
      });

      nameIn.addEventListener("input", () => {
        entry.name = nameIn.value;
        syncSensitive();
        markFormDirty(true);
      });
      valIn.addEventListener("input", () => {
        entry.value = valIn.value;
        markFormDirty(true);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.setAttribute("aria-label", `Remove auth header ${idx + 1}`);
      delBtn.addEventListener("click", () => {
        state.auth.headers.splice(idx, 1);
        markFormDirty(true);
        syncAuthPanels();
      });

      syncSensitive();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revBtn, delBtn);
      row.append(cb, nameIn, valIn, actions);
      container.appendChild(row);
    });
  }

  function renderAuthFormFieldsList(container) {
    if (!container) return;
    container.replaceChildren();
    const fields = state.auth.form_fields || [];
    if (fields.length > 0) {
      container.appendChild(
        createRepeatRowHeader("repeat-row-header-auth-form", ["", "Key", "Value", "Secret", ""])
      );
    }
    fields.forEach((field, idx) => {
      const row = document.createElement("div");
      row.className = "auth-form-field-row";

      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = field.enabled !== false;
      cb.setAttribute("aria-label", `Enable form field ${idx + 1}`);
      cb.addEventListener("change", () => {
        field.enabled = cb.checked;
        markFormDirty(true);
      });

      const keyIn = document.createElement("input");
      keyIn.type = "text";
      keyIn.className = "control-input mono";
      keyIn.placeholder = "grant_type";
      keyIn.value = field.key || "";

      const valIn = document.createElement("input");
      valIn.className = "control-input mono";
      valIn.placeholder = "value";
      valIn.value = field.value || "";

      const sensLbl = document.createElement("label");
      sensLbl.className = "check-toggle-label";
      const sensCb = document.createElement("input");
      sensCb.type = "checkbox";
      sensCb.checked = Boolean(field.sensitive);
      sensLbl.append(sensCb, document.createTextNode("Secret"));

      const revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn btn-secondary btn-sm";
      const syncType = () => {
        valIn.type = field.sensitive && !field._revealed ? "password" : "text";
        revBtn.hidden = !field.sensitive;
        revBtn.textContent = field._revealed ? "Hide" : "Show";
      };
      revBtn.addEventListener("click", () => {
        field._revealed = !field._revealed;
        syncType();
      });

      keyIn.addEventListener("input", () => {
        field.key = keyIn.value;
        if (isSensitiveAuthFieldKey(field.key) && !field.sensitive) {
          field.sensitive = true;
          sensCb.checked = true;
          syncType();
        }
        markFormDirty(true);
      });
      valIn.addEventListener("input", () => {
        field.value = valIn.value;
        markFormDirty(true);
      });
      sensCb.addEventListener("change", () => {
        field.sensitive = sensCb.checked;
        syncType();
        markFormDirty(true);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.setAttribute("aria-label", `Remove form field ${idx + 1}`);
      delBtn.addEventListener("click", () => {
        state.auth.form_fields.splice(idx, 1);
        markFormDirty(true);
        syncAuthPanels();
      });

      syncType();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revBtn, delBtn);
      row.append(cb, keyIn, valIn, sensLbl, actions);
      container.appendChild(row);
    });
  }

  function renderAuthTestResultInto(box) {
    if (!box) return;
    const res = state.authTestResult;
    if (!res) {
      box.hidden = true;
      box.textContent = "";
      box.className = "notice-banner auth-test-result";
      return;
    }
    box.hidden = false;
    if (res.busy) {
      box.className = "notice-banner auth-test-result";
      box.textContent = "Testing token request...";
      return;
    }
    if (res.passed) {
      box.className = "notice-banner auth-test-result is-pass";
      const statusPart =
        res.status_code !== null && res.status_code !== undefined
          ? `HTTP ${res.status_code} `
          : "";
      const ttlPart =
        res.expires_in_secs !== null && res.expires_in_secs !== undefined
          ? ` | expires_in: ${res.expires_in_secs}s`
          : "";
      const preview = res.token_preview_redacted || `[REDACTED (len=${res.token_length ?? 0})]`;
      box.textContent = `PASS ${statusPart}(${Number(res.latency_ms || 0).toFixed(1)} ms) | ${preview}${ttlPart} | ${res.injection_summary || "Bearer"}`;
    } else {
      box.className = "notice-banner notice-error auth-test-result";
      const statusPart = res.status_code ? `HTTP ${res.status_code}: ` : "";
      box.textContent = `FAIL ${statusPart}${res.error || "Token acquisition failed"}`;
    }
  }

  function syncAuthPanel(prefix, skipSourceInput = false) {
    const a = state.auth || createDefaultAuthConfig();
    const srcType = a.source?.type || "http_endpoint";
    const get = (suffix) => document.getElementById(`${prefix}-${suffix}`);
    const summaryPill = get("summary-pill");
    if (summaryPill) {
      summaryPill.className = "badge";
      if (a.enabled) {
        if (srcType === "static_token") summaryPill.textContent = "Static";
        else if (srcType === "file") summaryPill.textContent = "File";
        else if (srcType === "env_var") summaryPill.textContent = "Env Var";
        else summaryPill.textContent = a.scope === "per_vu" ? "Per-VU" : "Shared";
        summaryPill.classList.add("badge-running");
      } else {
        summaryPill.textContent = "Off";
        summaryPill.classList.add("badge-idle");
      }
    }

    const enabledEl = get("enabled");
    if (enabledEl && !skipSourceInput) enabledEl.checked = Boolean(a.enabled);
    const sourceTypeEl = get("source-type");
    if (sourceTypeEl && !skipSourceInput) sourceTypeEl.value = srcType;

    const httpWrap = get("source-http-wrap");
    const staticWrap = get("source-static-wrap");
    const fileSrcWrap = get("source-file-wrap");
    const envWrap = get("source-env-wrap");
    if (httpWrap) httpWrap.hidden = srcType !== "http_endpoint";
    if (staticWrap) staticWrap.hidden = srcType !== "static_token";
    if (fileSrcWrap) fileSrcWrap.hidden = srcType !== "file";
    if (envWrap) envWrap.hidden = srcType !== "env_var";

    const staticValEl = get("static-value");
    const staticRevealBtn = get("static-reveal-btn");
    if (staticValEl) {
      if (!skipSourceInput) staticValEl.value = a.source?.value || "";
      const isTpl = isTemplateOnlyValue(a.source?.value || "");
      staticValEl.type = isTpl || a._staticRevealed ? "text" : "password";
      if (staticRevealBtn) {
        staticRevealBtn.hidden = isTpl;
        staticRevealBtn.textContent = a._staticRevealed ? "Hide" : "Show";
      }
    }

    const filePathEl = get("file-path");
    if (filePathEl && !skipSourceInput) filePathEl.value = a.source?.path || "";
    const fileFmtEl = get("file-format");
    if (fileFmtEl && !skipSourceInput) fileFmtEl.value = a.source?.format || "raw";
    const fileJsonWrap = get("file-json-path-wrap");
    if (fileJsonWrap) fileJsonWrap.hidden = (a.source?.format || "raw") !== "json";
    const fileJsonPathEl = get("file-json-path");
    if (fileJsonPathEl && !skipSourceInput) {
      fileJsonPathEl.value = a.source?.token_source?.path || "$.access_token";
    }

    const envNameEl = get("env-name");
    if (envNameEl && !skipSourceInput) envNameEl.value = a.source?.name || "";

    syncAuthConflictBanners();
    const scopeEl = get("scope");
    if (scopeEl && !skipSourceInput) scopeEl.value = a.scope || "run_shared";
    const methodEl = get("method");
    if (methodEl && !skipSourceInput) methodEl.value = a.method || "POST";
    const urlEl = get("url");
    if (urlEl && !skipSourceInput) urlEl.value = a.url || "";
    const bodyModeEl = get("body-mode");
    if (bodyModeEl && !skipSourceInput) bodyModeEl.value = a.body_mode || "none";

    const formWrap = get("form-fields-wrap");
    const rawWrap = get("body-raw-wrap");
    const fileWrap = get("body-file-wrap");
    if (formWrap) formWrap.hidden = a.body_mode !== "form_urlencoded";
    if (rawWrap) rawWrap.hidden = a.body_mode !== "raw_json";
    if (fileWrap) fileWrap.hidden = a.body_mode !== "file";

    const bodyEl = get("body");
    if (bodyEl && !skipSourceInput) bodyEl.value = a.body || "";
    const bodyFileEl = get("body-file");
    if (bodyFileEl && !skipSourceInput) bodyFileEl.value = a.body_file || "";

    if (!skipSourceInput) {
      renderAuthHeadersList(get("headers-list"));
      renderAuthFormFieldsList(get("form-fields-list"));
    }

    const src = a.token_source || { type: "json_path", path: "$.access_token" };
    const tokenTypeEl = get("token-type");
    if (tokenTypeEl && !skipSourceInput) tokenTypeEl.value = src.type || "json_path";
    const varNameEl = get("var-name");
    if (varNameEl && !skipSourceInput) varNameEl.value = a.variable_name || "access_token";

    const exprWrap = get("token-expr-wrap");
    const exprEl = get("token-expr");
    const regexOpts = get("token-regex-opts");
    const regexTargetEl = get("token-regex-target");
    const regexTargetKeyWrap = get("token-regex-target-key-wrap");
    const regexTargetKeyEl = get("token-regex-target-key");
    const regexGroupEl = get("token-regex-group");

    if (exprWrap) exprWrap.hidden = false;
    if (regexOpts) regexOpts.hidden = src.type !== "regex";
    if (exprEl && !skipSourceInput) {
      if (src.type === "json_path") {
        exprEl.placeholder = "$.access_token";
        exprEl.value = src.path || "";
      } else if (src.type === "header") {
        exprEl.placeholder = "x-auth-token";
        exprEl.value = src.name || "";
      } else if (src.type === "cookie") {
        exprEl.placeholder = "session_token";
        exprEl.value = src.name || "";
      } else if (src.type === "regex") {
        exprEl.placeholder = "token=([A-Za-z0-9._-]+)";
        exprEl.value = src.pattern || "";
      }
    }
    if (src.type === "regex") {
      const rt = src.target?.type || "body";
      if (regexTargetEl && !skipSourceInput) regexTargetEl.value = rt;
      if (regexTargetKeyWrap) regexTargetKeyWrap.hidden = rt === "body";
      if (regexTargetKeyEl && !skipSourceInput) {
        regexTargetKeyEl.placeholder = rt === "header" ? "authorization" : "$.data.token";
        regexTargetKeyEl.value = rt === "header" ? src.target?.name || "" : src.target?.path || "";
      }
      if (regexGroupEl && !skipSourceInput) {
        regexGroupEl.value = String(src.group ?? 1);
      }
    }

    const inj = a.injection || { type: "bearer_header" };
    const injTypeEl = get("injection-type");
    if (injTypeEl && !skipSourceInput) injTypeEl.value = inj.type || "bearer_header";
    const injCustomWrap = get("injection-custom-wrap");
    const injQueryWrap = get("injection-query-wrap");
    if (injCustomWrap) injCustomWrap.hidden = inj.type !== "custom_header";
    if (injQueryWrap) injQueryWrap.hidden = inj.type !== "query_param";
    const injHeaderEl = get("injection-header-name");
    if (injHeaderEl && !skipSourceInput) injHeaderEl.value = inj.header_name || "";
    const injPrefixEl = get("injection-prefix");
    if (injPrefixEl && !skipSourceInput) injPrefixEl.value = inj.prefix ?? "";
    const injParamEl = get("injection-param-name");
    if (injParamEl && !skipSourceInput) injParamEl.value = inj.param_name || "";

    const exp = a.expiry || {};
    const expPathEl = get("expires-in-path");
    if (expPathEl && !skipSourceInput) expPathEl.value = exp.expires_in_path || "";
    const fixedTtlEl = get("fixed-ttl");
    if (fixedTtlEl && !skipSourceInput) fixedTtlEl.value = exp.fixed_ttl || "";
    const marginEl = get("refresh-margin");
    if (marginEl && !skipSourceInput) marginEl.value = exp.refresh_margin || "30s";
    const timeoutEl = get("timeout");
    if (timeoutEl && !skipSourceInput) timeoutEl.value = a.timeout || "";
    const refresh401El = get("refresh-on-401");
    if (refresh401El && !skipSourceInput) refresh401El.checked = exp.refresh_on_401 !== false;

    renderAuthTestResultInto(get("test-result"));
  }

  function syncAuthPanels(exceptPrefix = null) {
    for (const prefix of AUTH_PANEL_PREFIXES) {
      syncAuthPanel(prefix, prefix === exceptPrefix);
    }
    syncStudioTopbarSummary();
  }

  async function runAuthTest() {
    if (state.authTestBusy) return;
    const srcType = state.auth?.source?.type || "http_endpoint";
    if (srcType === "http_endpoint" && !(state.auth?.url || "").trim()) {
      state.authTestResult = {
        passed: false,
        error: "Enter a Token Endpoint URL before testing.",
      };
      syncAuthPanels();
      return;
    }
    if (srcType === "static_token" && !(state.auth?.source?.value || "").trim()) {
      state.authTestResult = {
        passed: false,
        error: "Enter a static token or {{var}} template before testing.",
      };
      syncAuthPanels();
      return;
    }
    if (srcType === "file" && !(state.auth?.source?.path || "").trim()) {
      state.authTestResult = {
        passed: false,
        error: "Enter a token file path before testing.",
      };
      syncAuthPanels();
      return;
    }
    if (srcType === "env_var" && !(state.auth?.source?.name || "").trim()) {
      state.authTestResult = {
        passed: false,
        error: "Enter an environment variable name before testing.",
      };
      syncAuthPanels();
      return;
    }
    state.authTestBusy = true;
    state.authTestResult = { busy: true };
    syncAuthPanels();
    for (const prefix of AUTH_PANEL_PREFIXES) {
      const btn = document.getElementById(`${prefix}-test-btn`);
      if (btn) btn.disabled = true;
    }

    try {
      const cfg = readFormConfig();
      const resp = await apiFetch("/api/auth/test", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(cfg),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok && data.passed === undefined) {
        state.authTestResult = {
          passed: false,
          status_code: resp.status,
          error: data.error || `Auth test failed (${resp.status})`,
        };
      } else {
        state.authTestResult = data;
      }
    } catch (err) {
      state.authTestResult = {
        passed: false,
        error: err.message,
      };
    } finally {
      state.authTestBusy = false;
      for (const prefix of AUTH_PANEL_PREFIXES) {
        const btn = document.getElementById(`${prefix}-test-btn`);
        if (btn) btn.disabled = false;
      }
      syncAuthPanels();
    }
  }

  function bindAuthPanel(prefix) {
    const get = (suffix) => document.getElementById(`${prefix}-${suffix}`);
    const notifyChanged = (reRenderLists = false) => {
      markFormDirty(true);
      syncAuthPanels(reRenderLists ? null : prefix);
      renderSingleVarChips();
      renderVarChips();
      renderPipelineCards();
    };

    get("enabled")?.addEventListener("change", (e) => {
      state.auth.enabled = e.target.checked;
      notifyChanged(true);
    });
    get("source-type")?.addEventListener("change", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.type = e.target.value;
      state.authTestResult = null;
      notifyChanged(true);
    });
    get("static-value")?.addEventListener("input", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.value = e.target.value;
      const isTpl = isTemplateOnlyValue(e.target.value);
      e.target.type = isTpl || state.auth._staticRevealed ? "text" : "password";
      const revBtn = get("static-reveal-btn");
      if (revBtn) revBtn.hidden = isTpl;
      notifyChanged(false);
    });
    get("static-reveal-btn")?.addEventListener("click", () => {
      state.auth._staticRevealed = !state.auth._staticRevealed;
      notifyChanged(true);
    });
    get("file-path")?.addEventListener("input", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.path = e.target.value;
      notifyChanged(false);
    });
    get("choose-token-file-btn")?.addEventListener("click", async () => {
      try {
        const resp = await apiFetch("/api/dialog/open-body-file", { method: "POST" });
        const data = await resp.json();
        if (resp.ok && !data.cancelled && data.path) {
          if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
          state.auth.source.path = data.path;
          notifyChanged(true);
        }
      } catch (err) {
        showBanner(`Unable to open file picker: ${err.message}`, true);
      }
    });
    get("file-format")?.addEventListener("change", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.format = e.target.value === "json" ? "json" : "raw";
      notifyChanged(true);
    });
    get("file-json-path")?.addEventListener("input", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.token_source = { type: "json_path", path: e.target.value };
      notifyChanged(false);
    });
    get("env-name")?.addEventListener("input", (e) => {
      if (!state.auth.source) state.auth.source = createDefaultAuthConfig().source;
      state.auth.source.name = e.target.value;
      notifyChanged(false);
    });
    get("scope")?.addEventListener("change", (e) => {
      state.auth.scope = e.target.value === "per_vu" ? "per_vu" : "run_shared";
      notifyChanged(true);
    });
    get("method")?.addEventListener("change", (e) => {
      state.auth.method = e.target.value;
      notifyChanged(false);
    });
    get("url")?.addEventListener("input", (e) => {
      state.auth.url = e.target.value;
      notifyChanged(false);
    });
    get("body-mode")?.addEventListener("change", (e) => {
      state.auth.body_mode = e.target.value;
      notifyChanged(true);
    });
    get("add-header-btn")?.addEventListener("click", () => {
      state.auth.headers.push({ name: "", value: "", enabled: true, _revealed: false });
      notifyChanged(true);
    });
    get("add-form-field-btn")?.addEventListener("click", () => {
      state.auth.form_fields.push({ key: "", value: "", sensitive: false, enabled: true, _revealed: false });
      notifyChanged(true);
    });
    get("body")?.addEventListener("input", (e) => {
      state.auth.body = e.target.value;
      notifyChanged(false);
    });
    get("body-file")?.addEventListener("input", (e) => {
      state.auth.body_file = e.target.value;
      notifyChanged(false);
    });
    get("choose-body-file-btn")?.addEventListener("click", async () => {
      try {
        const resp = await apiFetch("/api/dialog/open-body-file", { method: "POST" });
        const data = await resp.json();
        if (resp.ok && !data.cancelled && data.path) {
          state.auth.body_file = data.path;
          notifyChanged(true);
        }
      } catch (err) {
        showBanner(`Unable to open file picker: ${err.message}`, true);
      }
    });

    get("token-type")?.addEventListener("change", (e) => {
      const t = e.target.value;
      if (t === "header") state.auth.token_source = { type: "header", name: "x-auth-token" };
      else if (t === "cookie") state.auth.token_source = { type: "cookie", name: "session_token" };
      else if (t === "regex") {
        state.auth.token_source = { type: "regex", target: { type: "body" }, pattern: "token=([A-Za-z0-9._-]+)", group: 1 };
      } else state.auth.token_source = { type: "json_path", path: "$.access_token" };
      notifyChanged(true);
    });
    get("var-name")?.addEventListener("input", (e) => {
      state.auth.variable_name = e.target.value;
      notifyChanged(false);
    });
    get("token-expr")?.addEventListener("input", (e) => {
      const src = state.auth.token_source || { type: "json_path" };
      if (src.type === "header" || src.type === "cookie") src.name = e.target.value;
      else if (src.type === "regex") src.pattern = e.target.value;
      else src.path = e.target.value;
      notifyChanged(false);
    });
    get("token-regex-target")?.addEventListener("change", (e) => {
      const rt = e.target.value;
      if (!state.auth.token_source || state.auth.token_source.type !== "regex") return;
      if (rt === "header") state.auth.token_source.target = { type: "header", name: "authorization" };
      else if (rt === "json_path") state.auth.token_source.target = { type: "json_path", path: "$.data.token" };
      else state.auth.token_source.target = { type: "body" };
      notifyChanged(true);
    });
    get("token-regex-target-key")?.addEventListener("input", (e) => {
      const src = state.auth.token_source;
      if (!src || src.type !== "regex") return;
      if (src.target?.type === "header") src.target.name = e.target.value;
      else if (src.target?.type === "json_path") src.target.path = e.target.value;
      notifyChanged(false);
    });
    get("token-regex-group")?.addEventListener("input", (e) => {
      const src = state.auth.token_source;
      if (!src || src.type !== "regex") return;
      src.group = Math.max(0, Number(e.target.value || 1));
      notifyChanged(false);
    });

    get("injection-type")?.addEventListener("change", (e) => {
      state.auth.injection.type = e.target.value;
      notifyChanged(true);
    });
    get("injection-header-name")?.addEventListener("input", (e) => {
      state.auth.injection.header_name = e.target.value;
      notifyChanged(false);
    });
    get("injection-prefix")?.addEventListener("input", (e) => {
      state.auth.injection.prefix = e.target.value;
      notifyChanged(false);
    });
    get("injection-param-name")?.addEventListener("input", (e) => {
      state.auth.injection.param_name = e.target.value;
      notifyChanged(false);
    });

    get("expires-in-path")?.addEventListener("input", (e) => {
      state.auth.expiry.expires_in_path = e.target.value;
      notifyChanged(false);
    });
    get("fixed-ttl")?.addEventListener("input", (e) => {
      state.auth.expiry.fixed_ttl = e.target.value;
      notifyChanged(false);
    });
    get("refresh-margin")?.addEventListener("input", (e) => {
      state.auth.expiry.refresh_margin = e.target.value;
      notifyChanged(false);
    });
    get("timeout")?.addEventListener("input", (e) => {
      state.auth.timeout = e.target.value;
      notifyChanged(false);
    });
    get("refresh-on-401")?.addEventListener("change", (e) => {
      state.auth.expiry.refresh_on_401 = e.target.checked;
      notifyChanged(false);
    });
    get("test-btn")?.addEventListener("click", runAuthTest);
  }

  function renderSingleVarChips() {
    if (!els.cfgVarChips) return;
    els.cfgVarChips.replaceChildren();
    const lbl = document.createElement("span");
    lbl.className = "var-chip-label";
    lbl.textContent = "Insert {{var}}:";
    els.cfgVarChips.appendChild(lbl);

    const vars = [];
    const seen = new Set();
    const pushVar = (name, source) => {
      const trimmed = String(name || "").trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      vars.push({ name: trimmed, source });
    };

    if (state.auth?.enabled) {
      pushVar(state.auth.variable_name || "access_token", "auth");
    }
    for (const st of state.setupSteps || []) {
      if (st.enabled === false) continue;
      for (const ex of st.extractors || []) {
        pushVar(ex.name, st.phase === "vu_setup" ? "vu_setup" : "run_setup");
      }
    }
    pushVar("__vu_id", "built-in");
    pushVar("__iteration", "built-in");
    pushVar("__timestamp_ms", "built-in");

    for (const item of vars) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "var-chip-btn";
      btn.textContent = `{{${item.name}}}`;
      btn.title = `Insert {{${item.name}}} (${item.source}) into Target URL, headers, or body`;
      btn.addEventListener("click", () => {
        const target =
          lastFocusedSingleInput && document.contains(lastFocusedSingleInput)
            ? lastFocusedSingleInput
            : els.cfgUrl;
        insertTextAtCursor(target, `{{${item.name}}}`);
        markFormDirty(true);
      });
      els.cfgVarChips.appendChild(btn);
    }
  }

  function renderSingleSetupSteps() {
    if (!els.cfgSetupStepsList) return;
    const steps = state.setupSteps || [];
    if (els.cfgSetupCount) {
      els.cfgSetupCount.textContent = String(steps.length);
    }
    els.cfgSetupStepsList.replaceChildren();

    steps.forEach((step, idx) => {
      const card = document.createElement("div");
      card.className = "setup-step-card";

      const head = document.createElement("div");
      head.className = "setup-step-head";

      const enabledCb = document.createElement("input");
      enabledCb.type = "checkbox";
      enabledCb.checked = step.enabled !== false;
      enabledCb.setAttribute("aria-label", `Enable setup step ${idx + 1}`);
      enabledCb.addEventListener("change", () => {
        step.enabled = enabledCb.checked;
        markFormDirty(true);
        renderSingleVarChips();
        renderPipelineCards();
      });

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input";
      nameIn.placeholder = "Setup Step Name";
      nameIn.value = step.name || "";
      nameIn.addEventListener("input", () => {
        step.name = nameIn.value;
        markFormDirty(true);
        renderPipelineCards();
      });

      const phaseSel = document.createElement("select");
      phaseSel.className = "control-input";
      for (const [val, label] of [
        ["run_setup", "Run Setup"],
        ["vu_setup", "Per-VU"],
      ]) {
        const opt = document.createElement("option");
        opt.value = val;
        opt.textContent = label;
        phaseSel.appendChild(opt);
      }
      phaseSel.value = step.phase === "vu_setup" ? "vu_setup" : "run_setup";
      phaseSel.addEventListener("change", () => {
        step.phase = phaseSel.value;
        markFormDirty(true);
        renderSingleVarChips();
        renderPipelineCards();
      });

      const removeBtn = document.createElement("button");
      removeBtn.type = "button";
      removeBtn.className = "btn btn-secondary btn-sm";
      removeBtn.textContent = "×";
      removeBtn.setAttribute("aria-label", `Remove setup step ${idx + 1}`);
      removeBtn.addEventListener("click", () => {
        state.setupSteps.splice(idx, 1);
        markFormDirty(true);
        renderSingleSetupSteps();
        renderSingleVarChips();
        renderPipelineCards();
      });

      head.append(enabledCb, nameIn, phaseSel, removeBtn);

      const targetRow = document.createElement("div");
      targetRow.className = "setup-step-target-row";
      const methodSel = document.createElement("select");
      methodSel.className = "control-input";
      for (const m of ["GET", "POST", "PUT", "PATCH", "DELETE"]) {
        const opt = document.createElement("option");
        opt.value = m;
        opt.textContent = m;
        methodSel.appendChild(opt);
      }
      methodSel.value = step.method || "POST";
      methodSel.addEventListener("change", () => {
        step.method = methodSel.value;
        markFormDirty(true);
        renderPipelineCards();
      });

      const urlIn = document.createElement("input");
      urlIn.type = "text";
      urlIn.className = "control-input mono";
      urlIn.placeholder = "api.example.com/v1/projects";
      urlIn.value = step.url || "";
      urlIn.addEventListener("input", () => {
        step.url = urlIn.value;
        markFormDirty(true);
        renderPipelineCards();
      });
      targetRow.append(methodSel, urlIn);

      const bodyWrap = document.createElement("div");
      bodyWrap.className = "field";
      const bodyToggle = document.createElement("label");
      bodyToggle.className = "check-toggle-label";
      const bodyCb = document.createElement("input");
      bodyCb.type = "checkbox";
      bodyCb.checked = step.body_mode === "raw";
      bodyToggle.append(bodyCb, document.createTextNode("JSON Body"));

      const bodyArea = document.createElement("textarea");
      bodyArea.rows = 2;
      bodyArea.className = "control-input mono";
      bodyArea.placeholder = '{"name":"bench-project"}';
      bodyArea.value = step.body || "";
      bodyArea.hidden = step.body_mode !== "raw";
      bodyCb.addEventListener("change", () => {
        step.body_mode = bodyCb.checked ? "raw" : "none";
        bodyArea.hidden = !bodyCb.checked;
        markFormDirty(true);
      });
      bodyArea.addEventListener("input", () => {
        step.body = bodyArea.value;
        markFormDirty(true);
      });
      bodyWrap.append(bodyToggle, bodyArea);

      const exWrap = document.createElement("div");
      exWrap.className = "inline-list-rows";
      const exHeader = document.createElement("div");
      exHeader.className = "field-header-row";
      const exTitle = document.createElement("span");
      exTitle.className = "hint";
      exTitle.textContent = "Extracted Variables";
      const addExBtn = document.createElement("button");
      addExBtn.type = "button";
      addExBtn.className = "btn btn-secondary btn-sm";
      addExBtn.textContent = "+ Extract";
      addExBtn.addEventListener("click", () => {
        step.extractors.push({
          name: "",
          source: { type: "json_path", path: "$.id" },
          required: true,
          sensitive: false,
          fallback: "",
        });
        markFormDirty(true);
        renderSingleSetupSteps();
        renderSingleVarChips();
      });
      exHeader.append(exTitle, addExBtn);
      exWrap.appendChild(exHeader);

      (step.extractors || []).forEach((ex, exIdx) => {
        const exRow = document.createElement("div");
        exRow.className = "setup-extractor-row";

        const exName = document.createElement("input");
        exName.type = "text";
        exName.className = "control-input mono";
        exName.placeholder = "project_id";
        exName.value = ex.name || "";
        exName.addEventListener("input", () => {
          ex.name = exName.value;
          markFormDirty(true);
          renderSingleVarChips();
          renderPipelineCards();
        });

        const exType = document.createElement("select");
        exType.className = "control-input";
        for (const [val, label] of [
          ["json_path", "JSON Path"],
          ["header", "Header"],
          ["regex", "Regex"],
          ["json_list", "JSON List"],
        ]) {
          const opt = document.createElement("option");
          opt.value = val;
          opt.textContent = label;
          exType.appendChild(opt);
        }
        exType.value = ex.source?.type || "json_path";

        const exExpr = document.createElement("input");
        exExpr.type = "text";
        exExpr.className = "control-input mono";
        const syncExExpr = () => {
          const t = exType.value;
          if (t === "json_path") {
            exExpr.placeholder = "$.id";
            exExpr.value = ex.source?.path || "";
          } else if (t === "header") {
            exExpr.placeholder = "location";
            exExpr.value = ex.source?.name || "";
          } else if (t === "regex") {
            exExpr.placeholder = "ord_([A-Za-z0-9]+)";
            exExpr.value = ex.source?.pattern || "";
          } else if (t === "json_list") {
            exExpr.placeholder = "$.items[*].id";
            exExpr.value = ex.source?.path || "";
          }
        };
        exType.addEventListener("change", () => {
          const t = exType.value;
          if (t === "header") ex.source = { type: "header", name: "location" };
          else if (t === "regex") ex.source = { type: "regex", target: { type: "body" }, pattern: "([A-Za-z0-9_-]+)", group: 1 };
          else if (t === "json_list") ex.source = { type: "json_list", path: "$.items[*].id", select: { type: "by_vu_id" } };
          else ex.source = { type: "json_path", path: "$.id" };
          syncExExpr();
          markFormDirty(true);
        });
        exExpr.addEventListener("input", () => {
          const t = exType.value;
          if (t === "header") ex.source = { type: "header", name: exExpr.value };
          else if (t === "regex") {
            ex.source = {
              type: "regex",
              target: ex.source?.target || { type: "body" },
              pattern: exExpr.value,
              group: ex.source?.group ?? 1,
            };
          } else if (t === "json_list") {
            ex.source = {
              type: "json_list",
              path: exExpr.value,
              select: ex.source?.select || { type: "by_vu_id" },
            };
          } else ex.source = { type: "json_path", path: exExpr.value };
          markFormDirty(true);
        });

        const sensLbl = document.createElement("label");
        sensLbl.className = "check-toggle-label";
        const sensCb = document.createElement("input");
        sensCb.type = "checkbox";
        sensCb.checked = Boolean(ex.sensitive);
        sensCb.addEventListener("change", () => {
          ex.sensitive = sensCb.checked;
          markFormDirty(true);
        });
        sensLbl.append(sensCb, document.createTextNode("Secret"));

        const exDelBtn = document.createElement("button");
        exDelBtn.type = "button";
        exDelBtn.className = "btn btn-secondary btn-sm";
        exDelBtn.textContent = "×";
        exDelBtn.addEventListener("click", () => {
          step.extractors.splice(exIdx, 1);
          markFormDirty(true);
          renderSingleSetupSteps();
          renderSingleVarChips();
        });

        syncExExpr();
        exRow.append(exName, exType, exExpr, sensLbl, exDelBtn);
        exWrap.appendChild(exRow);
      });

      card.append(head, targetRow, bodyWrap, exWrap);
      els.cfgSetupStepsList.appendChild(card);
    });
  }

  function serializeStepPayload(st) {
    return {
      id: st.id,
      name: st.name,
      enabled: st.enabled !== false,
      phase: st.phase || "iteration",
      use_auth: st.use_auth !== false,
      method: st.method || "GET",
      url: st.url || "",
      headers: (st.headers || [])
        .filter((h) => h.name.trim().length > 0 || h.value.trim().length > 0)
        .map((h) => ({
          name: h.name,
          value: h.value,
          enabled: h.enabled !== false,
        })),
      body_mode: st.body_mode || "none",
      body: st.body_mode === "raw" ? st.body || "" : null,
      body_file: st.body_mode === "file" ? (st.body_file || "").trim() || null : null,
      timeout: (st.timeout || "").trim() || null,
      think_time: (st.think_time || "").trim() || null,
      extractors: (st.extractors || [])
        .filter((ex) => ex.name.trim().length > 0)
        .map((ex) => ({
          name: ex.name.trim(),
          source: serializeExtractorSource(ex.source),
          required: ex.required !== false,
          sensitive: Boolean(ex.sensitive),
          fallback: (ex.fallback || "").trim() || null,
        })),
      assertions: {
        status: st.assertions?.status || { type: "any_2xx" },
        json_checks: (st.assertions?.json_checks || [])
          .filter((chk) => chk.path.trim().length > 0)
          .map((chk) => {
            const item = {
              path: chk.path.trim(),
              op: chk.op || "exists",
            };
            if (item.op === "equals") {
              item.expected =
                chk.expected_raw !== undefined
                  ? parseExpectedJsonValue(chk.expected_raw)
                  : chk.expected ?? null;
            }
            return item;
          }),
      },
      on_failure: st.on_failure || "abort_iteration",
    };
  }

  function serializeSetupStepsPayload() {
    return (state.setupSteps || []).map((st) => ({
      ...serializeStepPayload(st),
      phase: st.phase === "vu_setup" ? "vu_setup" : "run_setup",
    }));
  }

  function updateRawBodyByteCount() {
    if (!els.bodyRawBytes || !els.cfgBodyRaw) return;
    const bytes = new TextEncoder().encode(els.cfgBodyRaw.value || "").length;
    els.bodyRawBytes.textContent = formatBytes(bytes);
  }

  function serializeScenarioPayload() {
    const sc = state.scenario || {};
    return {
      schema_version: 1,
      name: (sc.name || "").trim() || null,
      base_url: (sc.base_url || "").trim() || null,
      default_headers: (sc.default_headers || [])
        .filter((h) => h.name.trim().length > 0 || h.value.trim().length > 0)
        .map((h) => ({
          name: h.name,
          value: h.value,
          enabled: h.enabled !== false,
        })),
      initial_variables: (sc.initial_variables || [])
        .filter((v) => v.name.trim().length > 0 || v.value.length > 0)
        .map((v) => ({
          name: v.name.trim(),
          value: v.value,
          sensitive: Boolean(v.sensitive),
        })),
      setup_steps: serializeSetupStepsPayload(),
      steps: (sc.steps || []).map((st) => serializeStepPayload(st)),
    };
  }

  function readFormConfig() {
    const outJson = els.cfgOutputJson?.value.trim() || null;
    const outCsv = els.cfgOutputCsv?.value.trim() || null;
    const outPdf = els.cfgOutputPdf?.value.trim() || null;
    const concurrency = Math.max(1, Number(els.cfgConcurrency.value || 50));
    const duration = els.cfgDuration.value.trim();
    const rampUp = els.cfgRampUp.value.trim();
    const timeout = els.cfgTimeout.value.trim();
    const authPayload = serializeAuthConfig();

    if (state.configMode === "sequence") {
      return {
        mode: "sequence",
        url: "",
        method: "GET",
        concurrency,
        duration,
        ramp_up: rampUp,
        timeout,
        headers: [],
        body_mode: "none",
        body: null,
        body_file: null,
        output_json: outJson,
        output_csv: outCsv,
        output_pdf: outPdf,
        auth: authPayload,
        setup_steps: [],
        scenario: serializeScenarioPayload(),
      };
    }

    const bodyFile = els.cfgBodyFile?.value.trim() || null;
    const bodyRaw = els.cfgBodyRaw?.value || "";
    return {
      mode: "single",
      url: els.cfgUrl.value.trim(),
      method: els.cfgMethod.value,
      concurrency,
      duration,
      ramp_up: rampUp,
      timeout,
      headers: state.headers
        .filter((h) => h.name.trim().length > 0 || h.value.trim().length > 0)
        .map((h) => ({
          name: h.name,
          value: h.value,
          enabled: h.enabled !== false,
        })),
      body_mode: state.bodyMode,
      body: state.bodyMode === "raw" ? bodyRaw : null,
      body_file: state.bodyMode === "file" ? bodyFile : null,
      output_json: outJson,
      output_csv: outCsv,
      output_pdf: outPdf,
      auth: authPayload,
      setup_steps: serializeSetupStepsPayload(),
      scenario: null,
    };
  }

  function populateFormConfig(cfg, presetId = null, dirty = false) {
    const c = cfg || {};
    const isSeq = c.mode === "sequence" || Boolean(c.scenario);
    els.cfgMethod.value = String(c.method || "GET").toUpperCase();
    els.cfgUrl.value = c.url || "";
    els.cfgConcurrency.value = String(c.concurrency || 50);
    els.cfgDuration.value = c.duration || "30s";
    els.cfgRampUp.value = c.ramp_up || "0s";
    els.cfgTimeout.value = c.timeout || "5000ms";
    if (els.cfgOutputJson) els.cfgOutputJson.value = c.output_json || "";
    if (els.cfgOutputCsv) els.cfgOutputCsv.value = c.output_csv || "";
    if (els.cfgOutputPdf) els.cfgOutputPdf.value = c.output_pdf || "";
    if (els.autoExportDetails && (c.output_json || c.output_csv || c.output_pdf)) {
      els.autoExportDetails.open = true;
    }
    els.cfgBodyRaw.value = c.body || "";
    els.cfgBodyFile.value = c.body_file || "";
    if (els.bodyFileMeta) els.bodyFileMeta.textContent = "";

    state.headers = Array.isArray(c.headers)
      ? c.headers.map((h) => ({
          name: h.name || "",
          value: h.value || "",
          enabled: h.enabled !== false,
          _revealed: false,
        }))
      : [];
    renderHeaderRows();
    setBodyMode(c.body_mode || "none", false);
    updateRawBodyByteCount();

    state.auth = normalizeAuthConfig(c.auth || c.scenario?.auth || null);
    state.authTestResult = null;
    if (els.cfgAuthDetails && state.auth.enabled) {
      els.cfgAuthDetails.open = true;
    }
    if (els.studioAuthDetails && state.auth.enabled) {
      els.studioAuthDetails.open = true;
    }
    syncAuthPanels();

    if (isSeq) {
      hydrateScenarioIntoState(c.scenario || null, c.setup_steps || null, c.auth || null);
      setConfigMode("sequence");
    } else {
      state.setupSteps = Array.isArray(c.setup_steps)
        ? c.setup_steps.map((st, idx) => normalizeStepRecord(st, idx, "run_setup"))
        : [];
      if (els.cfgSetupDetails && state.setupSteps.length > 0) {
        els.cfgSetupDetails.open = true;
      }
      setConfigMode("single");
    }
    renderSingleSetupSteps();
    renderSingleVarChips();
    syncStudioWorkloadInputs();
    updateOsWarningBanner();

    state.selectedPresetId = presetId;
    if (els.presetDeleteBtn) {
      els.presetDeleteBtn.disabled = !presetId;
    }
    if (els.configFormError) {
      els.configFormError.hidden = true;
    }
    if (els.cliPreviewBox) {
      els.cliPreviewBox.hidden = true;
    }
    markFormDirty(dirty);
  }

  function renderPresetSelect() {
    const targets = [els.presetSelect, els.studioPresetSelect].filter(Boolean);
    if (targets.length === 0) return;
    const prevValue = state.selectedPresetId ? `preset:${state.selectedPresetId}` : "";

    for (const selectEl of targets) {
      selectEl.replaceChildren();
      const defaultOpt = document.createElement("option");
      defaultOpt.value = "";
      defaultOpt.textContent = "-- Custom / Unsaved Configuration --";
      selectEl.appendChild(defaultOpt);

      if (state.presets.length > 0) {
        const grp = document.createElement("optgroup");
        grp.label = "Saved Presets";
        for (const preset of state.presets) {
          const opt = document.createElement("option");
          opt.value = `preset:${preset.id}`;
          const isSeq = preset.config?.mode === "sequence" || Boolean(preset.config?.scenario);
          const tag = isSeq
            ? `Sequence ${(preset.config.scenario?.steps || []).length} steps`
            : preset.config.method;
          opt.textContent = `${preset.name} (${tag}, ${preset.config.concurrency} VUs)`;
          grp.appendChild(opt);
        }
        selectEl.appendChild(grp);
      }

      if (state.recent.length > 0) {
        const grp = document.createElement("optgroup");
        grp.label = "Recent Runs";
        for (const rec of state.recent) {
          const opt = document.createElement("option");
          opt.value = `recent:${rec.id}`;
          const label = rec.preset_name ? `[${rec.preset_name}] ` : "";
          const isSeq = rec.config?.mode === "sequence" || Boolean(rec.config?.scenario);
          const desc = isSeq
            ? `${rec.config.scenario?.name || "Sequence"} (${(rec.config.scenario?.steps || []).length} steps)`
            : `${rec.config.method} ${rec.config.url}`;
          opt.textContent = `${label}${desc} (${rec.config.concurrency} VUs)`;
          grp.appendChild(opt);
        }
        selectEl.appendChild(grp);
      }

      selectEl.value = prevValue;
    }

    if (els.presetDeleteBtn) {
      els.presetDeleteBtn.disabled = !state.selectedPresetId;
    }
    syncStudioTopbarSummary();
  }

  async function fetchSystemInfo() {
    const resp = await apiFetch("/api/system");
    if (!resp.ok) throw new Error(`Failed to fetch /api/system (${resp.status})`);
    state.system = await resp.json();

    if (els.chooseBodyFileBtn) {
      els.chooseBodyFileBtn.hidden = !state.system.native_dialogs;
    }
    if (els.stepChooseBodyFileBtn) {
      els.stepChooseBodyFileBtn.hidden = !state.system.native_dialogs;
    }

    if (state.system.initial_config) {
      populateFormConfig(state.system.initial_config, null, true);
      if (state.configMode === "sequence") {
        setWorkspaceView("studio");
      }
    } else {
      updateOsWarningBanner();
    }
  }

  async function fetchPresets() {
    const resp = await apiFetch("/api/presets");
    if (!resp.ok) throw new Error(`Failed to fetch presets (${resp.status})`);
    const payload = await resp.json();
    state.presets = Array.isArray(payload.presets) ? payload.presets : [];
    state.recent = Array.isArray(payload.recent) ? payload.recent : [];
    renderPresetSelect();
    renderHistoryConfigsTable();
    updateHistoryNavCount();
  }

  async function fetchRunHistory() {
    const resp = await apiFetch("/api/runs");
    if (!resp.ok) return;
    state.runs = await resp.json();
    renderRunHistoryTable();
    updateHistoryNavCount();
  }

  function updateHistoryNavCount() {
    const total = state.runs.length + state.presets.length + state.recent.length;
    if (els.navHistoryCount) {
      els.navHistoryCount.textContent = String(total);
      els.navHistoryCount.hidden = total === 0;
    }
    if (els.runHistoryCount) {
      els.runHistoryCount.textContent = `${state.runs.length} run${state.runs.length === 1 ? "" : "s"}`;
    }
    if (els.historyRunsTabCount) {
      els.historyRunsTabCount.textContent = String(state.runs.length);
    }
    if (els.historyConfigsTabCount) {
      els.historyConfigsTabCount.textContent = String(state.presets.length + state.recent.length);
    }
  }

  function setHistoryTab(tab) {
    const next = tab === "configs" ? "configs" : "runs";
    state.historyTab = next;
    for (const t of els.historySubTabs || []) {
      const selected = t.dataset.historyTab === next;
      t.setAttribute("aria-selected", selected ? "true" : "false");
      t.tabIndex = selected ? 0 : -1;
    }
    if (els.historyPanels.runs) els.historyPanels.runs.hidden = next !== "runs";
    if (els.historyPanels.configs) els.historyPanels.configs.hidden = next !== "configs";
  }

  function getFilteredRuns() {
    const q = (state.historyRunSearch || "").trim().toLowerCase();
    const statusFilter = state.historyStatusFilter || "all";
    return state.runs.filter((run) => {
      if (statusFilter !== "all" && run.phase !== statusFilter) {
        return false;
      }
      if (!q) return true;
      const haystack = [
        run.url,
        run.method,
        run.preset_name,
        run.error_message,
        run.phase,
        run.request_mode,
      ]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();
      return haystack.includes(q);
    });
  }

  function renderRunHistoryTable() {
    if (!els.runHistoryBody) return;
    els.runHistoryBody.replaceChildren();
    updateHistoryNavCount();

    const validIds = new Set(state.runs.map((r) => r.run_id));
    state.compareIds = state.compareIds.filter((id) => validIds.has(id));
    if (state.confirmDeleteRunId && !validIds.has(state.confirmDeleteRunId)) {
      state.confirmDeleteRunId = null;
    }

    const isInteractive = state.mode === "interactive";
    if (els.historyClearRunsBtn) {
      els.historyClearRunsBtn.hidden = !isInteractive;
      els.historyClearRunsBtn.disabled = state.runs.length === 0;
    }

    const filtered = getFilteredRuns();
    if (els.historyRunsSummaryMeta) {
      els.historyRunsSummaryMeta.textContent =
        filtered.length === state.runs.length
          ? `${state.runs.length} run${state.runs.length === 1 ? "" : "s"}`
          : `${filtered.length} of ${state.runs.length} runs`;
    }

    if (filtered.length === 0) {
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = "--";
      const tdStatus = document.createElement("td");
      tdStatus.textContent = "--";
      const tdTime = document.createElement("td");
      tdTime.textContent = "--";
      const tdTarget = document.createElement("td");
      tdTarget.textContent =
        state.runs.length === 0 ? "No runs recorded yet" : "No runs match current filter";
      const tdLoad = document.createElement("td");
      tdLoad.textContent = "--";
      const tdRps = document.createElement("td");
      tdRps.className = "col-num";
      tdRps.textContent = "--";
      const tdLat = document.createElement("td");
      tdLat.className = "col-num";
      tdLat.textContent = "--";
      const tdErr = document.createElement("td");
      tdErr.className = "col-num";
      tdErr.textContent = "--";
      const tdAct = document.createElement("td");
      tdAct.className = "col-actions";
      tdAct.textContent = "--";
      tr.append(th, tdStatus, tdTime, tdTarget, tdLoad, tdRps, tdLat, tdErr, tdAct);
      els.runHistoryBody.appendChild(tr);
      renderCompareStrip();
      return;
    }

    for (const run of filtered) {
      const tr = document.createElement("tr");

      const thCmp = document.createElement("th");
      thCmp.scope = "row";
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = state.compareIds.includes(run.run_id);
      cb.disabled = run.has_stats === false || run.phase === "failed";
      cb.setAttribute("aria-label", `Compare run ${run.url}`);
      cb.addEventListener("change", () => {
        if (cb.checked) {
          if (state.compareIds.length >= 2) {
            state.compareIds.shift();
          }
          state.compareIds.push(run.run_id);
        } else {
          state.compareIds = state.compareIds.filter((id) => id !== run.run_id);
        }
        renderRunHistoryTable();
      });
      thCmp.appendChild(cb);

      const tdStatus = document.createElement("td");
      const statusBadge = document.createElement("span");
      statusBadge.className = `badge ${phaseBadgeClass(run.phase)}`;
      statusBadge.textContent = phaseLabel(run.phase);
      if (run.error_message) {
        statusBadge.title = run.error_message;
      }
      tdStatus.appendChild(statusBadge);

      const tdTime = document.createElement("td");
      tdTime.className = "mono";
      tdTime.textContent = formatTimestampLocal(run.timestamp);
      tdTime.title = run.timestamp || "";

      const tdTarget = document.createElement("td");
      const targetWrap = document.createElement("div");
      targetWrap.className = "history-target-cell";
      const badgeRow = document.createElement("div");
      badgeRow.className = "history-target-badges";
      const modeBadge = document.createElement("span");
      modeBadge.className = "badge badge-idle";
      modeBadge.textContent = run.request_mode === "sequence" ? "Sequence" : "Single";
      badgeRow.appendChild(modeBadge);
      if (run.preset_name) {
        const presetBadge = document.createElement("span");
        presetBadge.className = "badge badge-preset";
        presetBadge.textContent = run.preset_name;
        badgeRow.appendChild(presetBadge);
      }
      const targetLine = document.createElement("span");
      targetLine.className = "mono";
      targetLine.textContent = `${run.method} ${sanitizeDisplayUrl(run.url)}`;
      targetWrap.append(badgeRow, targetLine);
      if (run.error_message) {
        const errNote = document.createElement("div");
        errNote.className = "history-error-note";
        errNote.textContent = run.error_message;
        targetWrap.appendChild(errNote);
      }
      tdTarget.appendChild(targetWrap);

      const tdLoad = document.createElement("td");
      tdLoad.className = "mono";
      const durText =
        run.total_duration_secs > 0
          ? `${run.total_duration_secs.toFixed(1)}s`
          : run.configured_duration_secs > 0
            ? `${Number(run.configured_duration_secs).toFixed(1)}s cfg`
            : "--";
      tdLoad.textContent = `${run.concurrency} VUs · ${durText}`;

      const hasMetrics = run.has_stats !== false && run.phase !== "failed";
      const tdRps = document.createElement("td");
      tdRps.className = "mono col-num";
      tdRps.textContent = hasMetrics
        ? `${formatNumber(run.total_requests)} · ${run.requests_per_sec.toFixed(1)}/s`
        : "No stats";

      const tdLat = document.createElement("td");
      tdLat.className = "mono col-num";
      tdLat.textContent = hasMetrics
        ? `${run.p50_ms.toFixed(1)} / ${run.p95_ms.toFixed(1)} / ${run.p99_ms.toFixed(1)} ms`
        : "--";

      const tdErr = document.createElement("td");
      tdErr.className = "mono col-num";
      tdErr.textContent = hasMetrics ? `${run.error_rate_pct.toFixed(2)}%` : "--";

      const tdActions = document.createElement("td");
      tdActions.className = "col-actions";
      const wrap = document.createElement("div");
      wrap.className = "history-actions";

      const inspectBtn = document.createElement("button");
      inspectBtn.type = "button";
      inspectBtn.className = "btn btn-secondary btn-sm";
      inspectBtn.textContent = state.viewingRunId === run.run_id ? "Viewing" : "Inspect";
      inspectBtn.addEventListener("click", () => inspectHistoricalRun(run.run_id));
      wrap.appendChild(inspectBtn);

      if (isInteractive) {
        const loadBtn = document.createElement("button");
        loadBtn.type = "button";
        loadBtn.className = "btn btn-secondary btn-sm";
        loadBtn.textContent = "Load Config";
        loadBtn.addEventListener("click", () => loadRunConfigIntoForm(run.run_id));
        wrap.appendChild(loadBtn);
      }

      for (const fmt of ["json", "csv", "pdf"]) {
        const expBtn = document.createElement("button");
        expBtn.type = "button";
        expBtn.className = "btn btn-secondary btn-sm";
        expBtn.textContent = fmt.toUpperCase();
        expBtn.disabled = !hasMetrics;
        expBtn.title = hasMetrics
          ? `Export ${fmt.toUpperCase()} report for this run`
          : "No benchmark summary available for failed run without stats";
        expBtn.addEventListener("click", () => triggerReportExport(fmt, run.run_id));
        wrap.appendChild(expBtn);
      }

      if (isInteractive) {
        if (state.confirmDeleteRunId === run.run_id) {
          const confirmWrap = document.createElement("div");
          confirmWrap.className = "history-row-confirm";
          const confirmBtn = document.createElement("button");
          confirmBtn.type = "button";
          confirmBtn.className = "btn btn-danger btn-sm";
          confirmBtn.textContent = "Confirm";
          confirmBtn.addEventListener("click", () => deleteRunById(run.run_id));
          const cancelBtn = document.createElement("button");
          cancelBtn.type = "button";
          cancelBtn.className = "btn btn-secondary btn-sm";
          cancelBtn.textContent = "Cancel";
          cancelBtn.addEventListener("click", () => {
            state.confirmDeleteRunId = null;
            renderRunHistoryTable();
          });
          confirmWrap.append(confirmBtn, cancelBtn);
          wrap.appendChild(confirmWrap);
        } else {
          const delBtn = document.createElement("button");
          delBtn.type = "button";
          delBtn.className = "btn btn-secondary btn-sm";
          delBtn.textContent = "Delete";
          delBtn.setAttribute("aria-label", `Delete run ${run.url}`);
          delBtn.addEventListener("click", () => {
            state.confirmDeleteRunId = run.run_id;
            renderRunHistoryTable();
          });
          wrap.appendChild(delBtn);
        }
      }

      tdActions.appendChild(wrap);
      tr.append(thCmp, tdStatus, tdTime, tdTarget, tdLoad, tdRps, tdLat, tdErr, tdActions);
      els.runHistoryBody.appendChild(tr);
    }

    renderCompareStrip();
  }

  function renderCompareStrip() {
    if (!els.runComparePanel) return;
    if (state.compareIds.length !== 2) {
      els.runComparePanel.hidden = true;
      els.runComparePanel.replaceChildren();
      return;
    }

    const runA = state.runs.find((r) => r.run_id === state.compareIds[0]);
    const runB = state.runs.find((r) => r.run_id === state.compareIds[1]);
    if (!runA || !runB) {
      els.runComparePanel.hidden = true;
      return;
    }
    // Compare chronologically: older run as Baseline (A), newer run as Candidate (B)
    const idxA = state.runs.indexOf(runA);
    const idxB = state.runs.indexOf(runB);
    const [a, b] = idxA > idxB ? [runA, runB] : [runB, runA];

    const header = document.createElement("div");
    header.className = "compare-strip-header";
    const titleSpan = document.createElement("span");
    titleSpan.textContent = `Comparing Candidate (B: ${b.method} ${sanitizeDisplayUrl(b.url)}) vs Baseline (A: ${a.method} ${sanitizeDisplayUrl(a.url)})`;
    const clearCmpBtn = document.createElement("button");
    clearCmpBtn.type = "button";
    clearCmpBtn.className = "btn btn-secondary btn-sm";
    clearCmpBtn.textContent = "Clear Comparison";
    clearCmpBtn.addEventListener("click", () => {
      state.compareIds = [];
      renderRunHistoryTable();
    });
    header.append(titleSpan, clearCmpBtn);

    const metrics = [
      {
        label: "Avg RPS (B vs A)",
        val: `${b.requests_per_sec.toFixed(1)} vs ${a.requests_per_sec.toFixed(1)}`,
        delta: b.requests_per_sec - a.requests_per_sec,
        pct: a.requests_per_sec > 0 ? ((b.requests_per_sec - a.requests_per_sec) / a.requests_per_sec) * 100 : 0,
        higherIsBetter: true,
        unit: "req/s",
      },
      {
        label: "p50 Latency",
        val: `${b.p50_ms.toFixed(2)} vs ${a.p50_ms.toFixed(2)} ms`,
        delta: b.p50_ms - a.p50_ms,
        pct: a.p50_ms > 0 ? ((b.p50_ms - a.p50_ms) / a.p50_ms) * 100 : 0,
        higherIsBetter: false,
        unit: "ms",
      },
      {
        label: "p95 Latency",
        val: `${b.p95_ms.toFixed(2)} vs ${a.p95_ms.toFixed(2)} ms`,
        delta: b.p95_ms - a.p95_ms,
        pct: a.p95_ms > 0 ? ((b.p95_ms - a.p95_ms) / a.p95_ms) * 100 : 0,
        higherIsBetter: false,
        unit: "ms",
      },
      {
        label: "p99 Latency",
        val: `${b.p99_ms.toFixed(2)} vs ${a.p99_ms.toFixed(2)} ms`,
        delta: b.p99_ms - a.p99_ms,
        pct: a.p99_ms > 0 ? ((b.p99_ms - a.p99_ms) / a.p99_ms) * 100 : 0,
        higherIsBetter: false,
        unit: "ms",
      },
      {
        label: "Error Rate",
        val: `${b.error_rate_pct.toFixed(2)}% vs ${a.error_rate_pct.toFixed(2)}%`,
        delta: b.error_rate_pct - a.error_rate_pct,
        pct: null,
        higherIsBetter: false,
        unit: "pp",
      },
    ];

    els.runComparePanel.replaceChildren();
    els.runComparePanel.appendChild(header);
    for (const m of metrics) {
      const card = document.createElement("div");
      card.className = "compare-card";
      const k = document.createElement("div");
      k.className = "stat-k";
      k.textContent = m.label;
      const v = document.createElement("div");
      v.className = "stat-v";
      v.textContent = m.val;
      const d = document.createElement("div");
      const sign = m.delta >= 0 ? "+" : "";
      const pctStr = m.pct !== null ? ` (${sign}${m.pct.toFixed(1)}%)` : "";
      d.textContent = `${sign}${m.delta.toFixed(2)} ${m.unit}${pctStr}`;
      const improved = m.higherIsBetter ? m.delta > 0 : m.delta < 0;
      const regressed = m.higherIsBetter ? m.delta < 0 : m.delta > 0;
      d.className = `stat-delta ${improved ? "delta-better" : regressed ? "delta-worse" : ""}`;
      card.append(k, v, d);
      els.runComparePanel.appendChild(card);
    }
    els.runComparePanel.hidden = false;
  }

  async function inspectHistoricalRun(runId) {
    try {
      const resp = await apiFetch(`/api/runs/${encodeURIComponent(runId)}`);
      if (!resp.ok) throw new Error(`Unable to fetch run (${resp.status})`);
      const record = await resp.json();

      if (!state.viewingRunId) {
        state.liveMeta = state.meta;
        state.liveFinalStats = state.finalStats;
        state.liveSnapshots = state.snapshots.slice();
      }

      state.viewingRunId = record.run_id;
      if (els.returnLiveBtn) els.returnLiveBtn.hidden = false;
      setWorkspaceView("monitor");
      showBanner(`Inspecting archived run (${record.meta.method} ${record.meta.url}).`);

      resetTelemetryDisplay();
      updateMetaDisplay(record.meta);
      if (Array.isArray(record.snapshots) && record.snapshots.length > 0) {
        mergeSnapshots(record.snapshots);
      }
      if (record.stats) {
        applyFinalStats(record.stats);
      } else if (record.error_message) {
        setPhaseBadge("failed");
        syncRunButtonsForPhase("failed");
        showBanner(`Archived run failed: ${record.error_message}`, true);
      }
      renderRunHistoryTable();
      announceStatus(`Inspecting archived run ${record.meta.url}.`);
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  function returnToLiveView() {
    state.viewingRunId = null;
    if (els.returnLiveBtn) els.returnLiveBtn.hidden = true;
    hideBanner();

    resetTelemetryDisplay();
    if (state.liveMeta) {
      updateMetaDisplay(state.liveMeta);
    }
    if (state.liveSnapshots.length > 0) {
      mergeSnapshots(state.liveSnapshots);
    }
    if (state.liveFinalStats) {
      applyFinalStats(state.liveFinalStats);
    }
    renderRunHistoryTable();
    announceStatus("Returned to live monitor view.");
  }

  function clearMonitorView(quiet = false) {
    const phase = state.meta?.phase || "idle";
    if (isActivePhase(phase)) return;
    if (state.mode === "cli" && !state.completed && !state.viewingRunId && phase !== "idle") return;

    state.viewingRunId = null;
    state.activeRunId = null;
    state.liveSnapshots = [];
    state.liveFinalStats = null;
    state.liveMeta = null;
    if (els.returnLiveBtn) els.returnLiveBtn.hidden = true;
    hideBanner();

    resetTelemetryDisplay();
    const idleMeta = {
      url: state.mode === "interactive" ? "Configure a target to run" : "View cleared",
      method: "GET",
      concurrency: Number(els.cfgConcurrency?.value || 50),
      duration_secs: 0,
      ramp_up_secs: 0,
      timeout_ms: 5000,
      headers: {},
      has_body: false,
      body_size_bytes: 0,
      phase: "idle",
      mode: state.mode,
      request_mode: "single",
      scenario: null,
      run_id: null,
      preset_name: null,
      error_message: null,
    };
    state.meta = idleMeta;
    els.metaMethod.textContent = "GET";
    els.metaUrl.textContent = idleMeta.url;
    els.metaUrl.title = "";
    els.timerDuration.textContent = "0.0s";
    els.kpiActiveVus.textContent = "0 / 0";
    els.kpiRampUp.textContent = "Ramp-up: 0s";
    els.kpiTimeout.textContent = "Timeout: -- ms";
    els.metaBodyInfo.textContent = "No body";
    setPhaseBadge("idle");
    syncRunButtonsForPhase("idle");
    if (els.metaHeadersBody) {
      els.metaHeadersBody.replaceChildren();
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = "Status";
      const td = document.createElement("td");
      td.textContent = "View cleared (saved configurations and run history preserved)";
      tr.append(th, td);
      els.metaHeadersBody.appendChild(tr);
    }
    renderRunHistoryTable();
    if (!quiet) {
      announceStatus("Live Monitor view cleared. Stored configurations and run history were preserved.");
    }
  }

  async function loadRunConfigIntoForm(runId) {
    try {
      const resp = await apiFetch(`/api/runs/${encodeURIComponent(runId)}`);
      if (!resp.ok) throw new Error(`Unable to fetch run (${resp.status})`);
      const record = await resp.json();
      populateFormConfig(record.config_redacted, null, true);
      if (els.presetSelect) els.presetSelect.value = "";
      if (els.studioPresetSelect) els.studioPresetSelect.value = "";
      setWorkspaceView(state.configMode === "sequence" ? "studio" : "monitor");
      announceStatus("Loaded configuration from run into editor.");
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  async function deleteRunById(runId) {
    try {
      const resp = await apiFetch(`/api/runs/${encodeURIComponent(runId)}`, {
        method: "DELETE",
      });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Delete run failed (${resp.status})`);
      }
      state.confirmDeleteRunId = null;
      state.compareIds = state.compareIds.filter((id) => id !== runId);
      if (state.viewingRunId === runId) {
        if (state.liveMeta && (isActivePhase(state.liveMeta.phase) || state.liveSnapshots.length > 0 || state.liveFinalStats)) {
          returnToLiveView();
        } else {
          clearMonitorView(true);
        }
      }
      await fetchRunHistory();
      announceStatus("Deleted run from persisted history.");
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  async function clearAllRunHistory() {
    try {
      const resp = await apiFetch("/api/runs", { method: "DELETE" });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Clear history failed (${resp.status})`);
      }
      const data = await resp.json().catch(() => ({}));
      if (els.historyClearRunsConfirm) els.historyClearRunsConfirm.hidden = true;
      state.confirmDeleteRunId = null;
      state.compareIds = [];
      if (state.viewingRunId) {
        if (state.liveMeta && (isActivePhase(state.liveMeta.phase) || state.liveSnapshots.length > 0 || state.liveFinalStats)) {
          returnToLiveView();
        } else {
          clearMonitorView(true);
        }
      }
      await fetchRunHistory();
      announceStatus(`Cleared ${data.deleted ?? 0} run(s) from persisted history.`);
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  function buildConfigRowsList() {
    const items = [];
    for (const preset of state.presets) {
      items.push({
        key: `preset:${preset.id}`,
        kind: "preset",
        id: preset.id,
        name: preset.name,
        notes: preset.description || "",
        timestamp: preset.updated_at || preset.created_at || "",
        config: preset.config || {},
      });
    }
    for (const rec of state.recent) {
      items.push({
        key: `recent:${rec.id}`,
        kind: "recent",
        id: rec.id,
        name: rec.preset_name ? `Recent (${rec.preset_name})` : "Recent Run Config",
        notes: "",
        timestamp: rec.timestamp || "",
        config: rec.config || {},
      });
    }
    return items;
  }

  function getFilteredConfigs() {
    const q = (state.historyConfigSearch || "").trim().toLowerCase();
    const kindFilter = state.historyConfigKindFilter || "all";
    return buildConfigRowsList().filter((item) => {
      if (kindFilter !== "all" && item.kind !== kindFilter) {
        return false;
      }
      if (!q) return true;
      const cfg = item.config || {};
      const seqName = cfg.scenario?.name || "";
      const haystack = [
        item.kind,
        item.name,
        item.notes,
        cfg.url,
        cfg.method,
        seqName,
        cfg.duration,
      ]
        .filter(Boolean)
        .join(" ")
        .toLowerCase();
      return haystack.includes(q);
    });
  }

  function renderHistoryConfigsTable() {
    if (!els.historyConfigsBody) return;
    els.historyConfigsBody.replaceChildren();
    updateHistoryNavCount();

    const allItems = buildConfigRowsList();
    const validKeys = new Set(allItems.map((item) => item.key));
    if (state.confirmDeleteConfigKey && !validKeys.has(state.confirmDeleteConfigKey)) {
      state.confirmDeleteConfigKey = null;
    }

    const isInteractive = state.mode === "interactive";
    if (els.historyClearRecentBtn) {
      els.historyClearRecentBtn.hidden = !isInteractive;
      els.historyClearRecentBtn.disabled = state.recent.length === 0;
    }

    const filtered = getFilteredConfigs();
    if (els.historyConfigsSummaryMeta) {
      els.historyConfigsSummaryMeta.textContent = `${state.presets.length} preset${state.presets.length === 1 ? "" : "s"} · ${state.recent.length} recent`;
    }

    if (filtered.length === 0) {
      const tr = document.createElement("tr");
      const th = document.createElement("th");
      th.scope = "row";
      th.textContent = "--";
      const tdName = document.createElement("td");
      tdName.textContent =
        allItems.length === 0
          ? "No saved presets or recent configurations yet"
          : "No configurations match current filter";
      const tdMode = document.createElement("td");
      tdMode.textContent = "--";
      const tdTarget = document.createElement("td");
      tdTarget.textContent = "--";
      const tdWork = document.createElement("td");
      tdWork.textContent = "--";
      const tdTime = document.createElement("td");
      tdTime.textContent = "--";
      const tdAct = document.createElement("td");
      tdAct.className = "col-actions";
      tdAct.textContent = "--";
      tr.append(th, tdName, tdMode, tdTarget, tdWork, tdTime, tdAct);
      els.historyConfigsBody.appendChild(tr);
      return;
    }

    for (const item of filtered) {
      const tr = document.createElement("tr");
      const cfg = item.config || {};
      const isSeq = cfg.mode === "sequence" || Boolean(cfg.scenario);

      const thType = document.createElement("th");
      thType.scope = "row";
      const kindBadge = document.createElement("span");
      kindBadge.className = `badge ${item.kind === "preset" ? "badge-preset" : "badge-recent"}`;
      kindBadge.textContent = item.kind === "preset" ? "Preset" : "Recent";
      thType.appendChild(kindBadge);

      const tdName = document.createElement("td");
      const nameDiv = document.createElement("div");
      nameDiv.textContent = item.name;
      tdName.appendChild(nameDiv);
      if (item.notes) {
        const notesDiv = document.createElement("div");
        notesDiv.className = "history-meta-sub";
        notesDiv.textContent = item.notes;
        tdName.appendChild(notesDiv);
      }

      const tdMode = document.createElement("td");
      const modeBadge = document.createElement("span");
      modeBadge.className = "badge badge-idle";
      modeBadge.textContent = isSeq ? "Sequence" : "Single";
      tdMode.appendChild(modeBadge);

      const tdTarget = document.createElement("td");
      tdTarget.className = "mono";
      if (isSeq) {
        const steps = cfg.scenario?.steps || [];
        const seqLabel = cfg.scenario?.name || "Sequence";
        const base = cfg.scenario?.base_url ? ` · ${sanitizeDisplayUrl(cfg.scenario.base_url)}` : "";
        tdTarget.textContent = `${seqLabel} (${steps.length} step${steps.length === 1 ? "" : "s"})${base}`;
      } else {
        tdTarget.textContent = `${String(cfg.method || "GET").toUpperCase()} ${sanitizeDisplayUrl(cfg.url)}`;
      }

      const tdWorkload = document.createElement("td");
      tdWorkload.className = "mono";
      tdWorkload.textContent = `${cfg.concurrency || 50} VUs · ${cfg.duration || "30s"}`;

      const tdTime = document.createElement("td");
      tdTime.className = "mono";
      tdTime.textContent = formatTimestampLocal(item.timestamp);
      tdTime.title = item.timestamp || "";

      const tdAct = document.createElement("td");
      tdAct.className = "col-actions";
      const wrap = document.createElement("div");
      wrap.className = "history-actions";

      if (isInteractive) {
        const loadBtn = document.createElement("button");
        loadBtn.type = "button";
        loadBtn.className = "btn btn-secondary btn-sm";
        loadBtn.textContent = "Load Config";
        loadBtn.addEventListener("click", () => {
          const presetId = item.kind === "preset" ? item.id : null;
          populateFormConfig(item.config, presetId, item.kind === "recent");
          const selectVal = `${item.kind}:${item.id}`;
          if (els.presetSelect) els.presetSelect.value = selectVal;
          if (els.studioPresetSelect) els.studioPresetSelect.value = selectVal;
          setWorkspaceView(state.configMode === "sequence" ? "studio" : "monitor");
          announceStatus(`Loaded configuration ${item.name}.`);
        });
        wrap.appendChild(loadBtn);

        if (item.kind === "recent") {
          const saveBtn = document.createElement("button");
          saveBtn.type = "button";
          saveBtn.className = "btn btn-secondary btn-sm";
          saveBtn.textContent = "Save as Preset";
          saveBtn.addEventListener("click", () => openPromoteRecentPanel(item));
          wrap.appendChild(saveBtn);
        }

        if (state.confirmDeleteConfigKey === item.key) {
          const confirmWrap = document.createElement("div");
          confirmWrap.className = "history-row-confirm";
          const confirmBtn = document.createElement("button");
          confirmBtn.type = "button";
          confirmBtn.className = "btn btn-danger btn-sm";
          confirmBtn.textContent = "Confirm";
          confirmBtn.addEventListener("click", () => deleteConfigEntry(item.kind, item.id));
          const cancelBtn = document.createElement("button");
          cancelBtn.type = "button";
          cancelBtn.className = "btn btn-secondary btn-sm";
          cancelBtn.textContent = "Cancel";
          cancelBtn.addEventListener("click", () => {
            state.confirmDeleteConfigKey = null;
            renderHistoryConfigsTable();
          });
          confirmWrap.append(confirmBtn, cancelBtn);
          wrap.appendChild(confirmWrap);
        } else {
          const delBtn = document.createElement("button");
          delBtn.type = "button";
          delBtn.className = "btn btn-secondary btn-sm";
          delBtn.textContent = "Delete";
          delBtn.setAttribute("aria-label", `Delete ${item.kind} ${item.name}`);
          delBtn.addEventListener("click", () => {
            state.confirmDeleteConfigKey = item.key;
            renderHistoryConfigsTable();
          });
          wrap.appendChild(delBtn);
        }
      } else {
        const roSpan = document.createElement("span");
        roSpan.className = "history-meta-sub";
        roSpan.textContent = "Read-only";
        wrap.appendChild(roSpan);
      }

      tdAct.appendChild(wrap);
      tr.append(thType, tdName, tdMode, tdTarget, tdWorkload, tdTime, tdAct);
      els.historyConfigsBody.appendChild(tr);
    }
  }

  function openPromoteRecentPanel(item) {
    if (!els.historySavePresetPanel) return;
    state.promoteRecentId = item.id;
    const cfg = item.config || {};
    const defaultName =
      cfg.scenario?.name ||
      (cfg.url ? `${String(cfg.method || "GET").toUpperCase()} ${sanitizeDisplayUrl(cfg.url)}` : "");
    if (els.historySavePresetName) {
      els.historySavePresetName.value = defaultName;
    }
    if (els.historySavePresetDesc) {
      els.historySavePresetDesc.value = "";
    }
    if (els.historySavePresetError) {
      els.historySavePresetError.hidden = true;
      els.historySavePresetError.textContent = "";
    }
    els.historySavePresetPanel.hidden = false;
    if (els.historySavePresetName) els.historySavePresetName.focus();
  }

  async function promoteRecentToPreset() {
    const rec = state.recent.find((r) => r.id === state.promoteRecentId);
    if (!rec) {
      if (els.historySavePresetPanel) els.historySavePresetPanel.hidden = true;
      return;
    }
    const name = (els.historySavePresetName?.value || "").trim();
    if (!name) {
      if (els.historySavePresetError) {
        els.historySavePresetError.textContent = "Enter a preset name.";
        els.historySavePresetError.hidden = false;
      }
      if (els.historySavePresetName) els.historySavePresetName.focus();
      return;
    }

    try {
      const resp = await apiFetch("/api/presets", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name,
          description: (els.historySavePresetDesc?.value || "").trim() || null,
          config: rec.config,
        }),
      });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Save preset failed (${resp.status})`);
      }
      const saved = await resp.json();
      state.promoteRecentId = null;
      if (els.historySavePresetPanel) els.historySavePresetPanel.hidden = true;
      await fetchPresets();
      announceStatus(`Saved configuration as preset "${saved.name}".`);
    } catch (err) {
      if (els.historySavePresetError) {
        els.historySavePresetError.textContent = err.message;
        els.historySavePresetError.hidden = false;
      } else {
        showBanner(err.message, true);
      }
    }
  }

  async function deleteConfigEntry(kind, id) {
    const endpoint =
      kind === "preset"
        ? `/api/presets/${encodeURIComponent(id)}`
        : `/api/presets/recent/${encodeURIComponent(id)}`;
    try {
      const resp = await apiFetch(endpoint, { method: "DELETE" });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Delete failed (${resp.status})`);
      }
      state.confirmDeleteConfigKey = null;
      if (kind === "preset" && state.selectedPresetId === id) {
        state.selectedPresetId = null;
        markFormDirty(true);
      }
      await fetchPresets();
      announceStatus(
        kind === "preset"
          ? "Deleted saved preset."
          : "Deleted recent run configuration."
      );
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  async function clearAllRecentConfigs() {
    try {
      const resp = await apiFetch("/api/presets/recent", { method: "DELETE" });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Clear recent configurations failed (${resp.status})`);
      }
      const data = await resp.json().catch(() => ({}));
      if (els.historyClearRecentConfirm) els.historyClearRecentConfirm.hidden = true;
      state.confirmDeleteConfigKey = null;
      await fetchPresets();
      announceStatus(`Cleared ${data.deleted ?? 0} recent configuration(s). Saved presets were preserved.`);
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  function initHistoryAndConfigs() {
    bindTabGroup(
      els.historySubTablist,
      els.historySubTabs,
      (t) => t.dataset.historyTab,
      setHistoryTab
    );

    if (els.historyRunSearch) {
      els.historyRunSearch.addEventListener("input", () => {
        state.historyRunSearch = els.historyRunSearch.value;
        renderRunHistoryTable();
      });
    }
    if (els.historyStatusFilter) {
      els.historyStatusFilter.addEventListener("change", () => {
        state.historyStatusFilter = els.historyStatusFilter.value;
        renderRunHistoryTable();
      });
    }
    if (els.historyConfigSearch) {
      els.historyConfigSearch.addEventListener("input", () => {
        state.historyConfigSearch = els.historyConfigSearch.value;
        renderHistoryConfigsTable();
      });
    }
    if (els.historyConfigKindFilter) {
      els.historyConfigKindFilter.addEventListener("change", () => {
        state.historyConfigKindFilter = els.historyConfigKindFilter.value;
        renderHistoryConfigsTable();
      });
    }

    if (els.historyClearRunsBtn && els.historyClearRunsConfirm) {
      els.historyClearRunsBtn.addEventListener("click", () => {
        els.historyClearRunsConfirm.hidden = false;
        if (els.historyClearRunsCancelBtn) els.historyClearRunsCancelBtn.focus();
      });
    }
    if (els.historyClearRunsCancelBtn && els.historyClearRunsConfirm) {
      els.historyClearRunsCancelBtn.addEventListener("click", () => {
        els.historyClearRunsConfirm.hidden = true;
      });
    }
    if (els.historyClearRunsConfirmBtn) {
      els.historyClearRunsConfirmBtn.addEventListener("click", clearAllRunHistory);
    }

    if (els.historyClearRecentBtn && els.historyClearRecentConfirm) {
      els.historyClearRecentBtn.addEventListener("click", () => {
        els.historyClearRecentConfirm.hidden = false;
        if (els.historyClearRecentCancelBtn) els.historyClearRecentCancelBtn.focus();
      });
    }
    if (els.historyClearRecentCancelBtn && els.historyClearRecentConfirm) {
      els.historyClearRecentCancelBtn.addEventListener("click", () => {
        els.historyClearRecentConfirm.hidden = true;
      });
    }
    if (els.historyClearRecentConfirmBtn) {
      els.historyClearRecentConfirmBtn.addEventListener("click", clearAllRecentConfigs);
    }

    if (els.historySavePresetCancelBtn && els.historySavePresetPanel) {
      els.historySavePresetCancelBtn.addEventListener("click", () => {
        state.promoteRecentId = null;
        els.historySavePresetPanel.hidden = true;
      });
    }
    if (els.historySavePresetCommitBtn) {
      els.historySavePresetCommitBtn.addEventListener("click", promoteRecentToPreset);
    }
  }

  async function startInteractiveRun() {
    if (els.configFormError) els.configFormError.hidden = true;
    if (!validateFormBoundsClient()) {
      const firstInvalid = els.configForm.querySelector(":invalid");
      if (firstInvalid) firstInvalid.focus();
      return;
    }

    const cfg = readFormConfig();
    const presetObj = state.presets.find((p) => p.id === state.selectedPresetId);
    const presetName = presetObj ? presetObj.name : null;

    if (els.startRunBtn) {
      els.startRunBtn.disabled = true;
      els.startRunBtn.textContent = "Starting...";
    }

    try {
      const resp = await apiFetch("/api/runs", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ config: cfg, preset_name: presetName }),
      });

      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        if (data.validation && data.validation.field_errors) {
          applyServerFieldErrors(data.validation.field_errors);
        }
        const errText = data.error || `Failed to start run (${resp.status})`;
        if (els.configFormError) {
          els.configFormError.textContent = errText;
          els.configFormError.hidden = false;
        }
        if (state.activeView === "studio" && els.studioValidationBanner) {
          if (data.validation && data.validation.field_errors) {
            expandStudioTopbarForErrors(data.validation.field_errors);
          }
          const firstFieldErr = data.validation?.field_errors
            ? Object.values(data.validation.field_errors)[0]
            : null;
          els.studioValidationBanner.textContent = firstFieldErr ? `${errText}: ${firstFieldErr}` : errText;
          els.studioValidationBanner.classList.add("notice-error");
          els.studioValidationBanner.hidden = false;
        }
        syncRunButtonsForPhase(state.meta?.phase || "idle");
        return;
      }

      if (state.viewingRunId) {
        state.viewingRunId = null;
        if (els.returnLiveBtn) els.returnLiveBtn.hidden = true;
      }
      if (state.activeView !== "monitor") {
        setWorkspaceView("monitor");
      }
      state.activeRunId = data.run_id;
      await fetchPresets().catch(() => {});
    } catch (err) {
      if (els.configFormError) {
        els.configFormError.textContent = `Request failed: ${err.message}`;
        els.configFormError.hidden = false;
      }
      syncRunButtonsForPhase(state.meta?.phase || "idle");
    }
  }

  function applyServerFieldErrors(fieldErrors) {
    const fieldMap = {
      url: els.cfgUrl,
      concurrency: els.cfgConcurrency,
      duration: els.cfgDuration,
      ramp_up: els.cfgRampUp,
      timeout: els.cfgTimeout,
      body_file: els.cfgBodyFile,
    };
    for (const [key, msg] of Object.entries(fieldErrors || {})) {
      if (fieldMap[key]) {
        FormValidationController.setFieldError(fieldMap[key], msg);
      }
    }
  }

  async function stopActiveRun() {
    if (state.stopRequested) return;
    if (state.mode === "cli" && state.completed) return;
    if (state.mode === "interactive" && !isActivePhase(state.meta?.phase)) return;

    state.stopRequested = true;
    if (els.stopRunBtn) {
      els.stopRunBtn.disabled = true;
      els.stopRunBtn.textContent = "Stopping...";
    }
    setPhaseBadge("draining");
    try {
      await apiFetch("/api/stop", { method: "POST" });
    } catch (_) {
      state.stopRequested = false;
      syncRunButtonsForPhase(state.meta?.phase || "running");
    }
  }

  function initInteractiveControls() {
    if (els.cfgUrl) {
      els.cfgUrl.placeholder = EXAMPLE_URL_PLACEHOLDER;
      els.cfgUrl.addEventListener("focus", () => {
        lastFocusedSingleInput = els.cfgUrl;
      });
    }

    FormValidationController.init(els.configForm);
    initBodyTabs();
    AUTH_PANEL_PREFIXES.forEach((prefix) => bindAuthPanel(prefix));
    syncAuthPanels();
    renderSingleSetupSteps();
    renderSingleVarChips();

    if (els.cfgAddSetupStepBtn) {
      els.cfgAddSetupStepBtn.addEventListener("click", () => {
        const next = createDefaultStep(state.setupSteps.length, "run_setup");
        state.setupSteps.push(next);
        if (els.cfgSetupDetails) els.cfgSetupDetails.open = true;
        markFormDirty(true);
        renderSingleSetupSteps();
        renderSingleVarChips();
        renderPipelineCards();
      });
    }

    if (els.toggleSidebarBtn && els.workspaceLayout) {
      els.toggleSidebarBtn.addEventListener("click", () => {
        const collapsed = els.workspaceLayout.classList.toggle("sidebar-collapsed");
        els.toggleSidebarBtn.setAttribute("aria-expanded", collapsed ? "false" : "true");
        drawAllCharts();
      });
    }

    if (els.configForm) {
      els.configForm.addEventListener("submit", (event) => {
        event.preventDefault();
        startInteractiveRun();
      });

      els.configForm.addEventListener("input", () => {
        markFormDirty(true);
        updateOsWarningBanner();
      });
    }

    if (els.cfgBodyRaw) {
      els.cfgBodyRaw.addEventListener("focus", () => {
        lastFocusedSingleInput = els.cfgBodyRaw;
      });
      els.cfgBodyRaw.addEventListener("input", updateRawBodyByteCount);
    }

    if (els.formatJsonBtn && els.cfgBodyRaw) {
      els.formatJsonBtn.addEventListener("click", () => {
        try {
          const parsed = JSON.parse(els.cfgBodyRaw.value);
          els.cfgBodyRaw.value = JSON.stringify(parsed, null, 2);
          updateRawBodyByteCount();
          markFormDirty(true);
        } catch (err) {
          showBanner(`Body is not valid JSON: ${err.message}`, true);
        }
      });
    }

    if (els.addHeaderBtn) {
      els.addHeaderBtn.addEventListener("click", () => {
        state.headers.push({ name: "", value: "", enabled: true, _revealed: false });
        renderHeaderRows();
        markFormDirty(true);
      });
    }

    if (els.chooseBodyFileBtn) {
      els.chooseBodyFileBtn.addEventListener("click", async () => {
        try {
          const resp = await apiFetch("/api/dialog/open-body-file", { method: "POST" });
          const data = await resp.json();
          if (resp.ok && !data.cancelled && data.path) {
            els.cfgBodyFile.value = data.path;
            FormValidationController.setFieldError(els.cfgBodyFile, "");
            if (els.bodyFileMeta) {
              els.bodyFileMeta.textContent = `Selected file (${formatBytes(data.size_bytes)})`;
            }
            markFormDirty(true);
          }
        } catch (err) {
          showBanner(`Unable to open file picker: ${err.message}`, true);
        }
      });
    }

    if (els.copyCliBtn) {
      els.copyCliBtn.addEventListener("click", async () => {
        const cfg = readFormConfig();
        try {
          const resp = await apiFetch("/api/runs/validate", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify(cfg),
          });
          const data = await resp.json();
          const cmd = data.cli_command || "";
          if (els.cliPreviewBox) {
            els.cliPreviewBox.textContent = cmd;
            els.cliPreviewBox.hidden = false;
          }
          if (navigator.clipboard && navigator.clipboard.writeText) {
            await navigator.clipboard.writeText(cmd);
            const orig = els.copyCliBtn.textContent;
            els.copyCliBtn.textContent = "Copied!";
            setTimeout(() => {
              els.copyCliBtn.textContent = orig;
            }, 1400);
          }
        } catch (err) {
          showBanner(`Failed to build CLI command: ${err.message}`, true);
        }
      });
    }

    if (els.presetSelect) {
      els.presetSelect.addEventListener("change", () => {
        const val = els.presetSelect.value;
        if (!val) {
          state.selectedPresetId = null;
          if (els.presetDeleteBtn) els.presetDeleteBtn.disabled = true;
          return;
        }
        if (val.startsWith("preset:")) {
          const id = val.slice(7);
          const preset = state.presets.find((p) => p.id === id);
          if (preset) {
            populateFormConfig(preset.config, preset.id, false);
          }
        } else if (val.startsWith("recent:")) {
          const id = val.slice(7);
          const rec = state.recent.find((r) => r.id === id);
          if (rec) {
            populateFormConfig(rec.config, null, true);
          }
        }
      });
    }

    if (els.presetNewBtn) {
      els.presetNewBtn.addEventListener("click", () => {
        if (els.presetSelect) els.presetSelect.value = "";
        populateFormConfig(null, null, false);
      });
    }

    if (els.presetSaveBtn) {
      els.presetSaveBtn.addEventListener("click", async () => {
        if (!state.selectedPresetId) {
          openSavePresetPanel("create");
          return;
        }
        const existing = state.presets.find((p) => p.id === state.selectedPresetId);
        if (!existing) {
          openSavePresetPanel("create");
          return;
        }
        try {
          const resp = await apiFetch(`/api/presets/${encodeURIComponent(existing.id)}`, {
            method: "PUT",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              name: existing.name,
              description: existing.description,
              config: readFormConfig(),
            }),
          });
          if (!resp.ok) throw new Error(`Save failed (${resp.status})`);
          await fetchPresets();
          markFormDirty(false);
        } catch (err) {
          showBanner(err.message, true);
        }
      });
    }

    if (els.presetSaveAsBtn) {
      els.presetSaveAsBtn.addEventListener("click", () => openSavePresetPanel("create"));
    }

    if (els.presetCancelBtn && els.presetSavePanel) {
      els.presetCancelBtn.addEventListener("click", () => {
        els.presetSavePanel.hidden = true;
      });
    }

    if (els.presetCommitBtn) {
      els.presetCommitBtn.addEventListener("click", commitSavePreset);
    }

    if (els.presetDeleteBtn && els.presetDeleteConfirm) {
      els.presetDeleteBtn.addEventListener("click", () => {
        if (!state.selectedPresetId) return;
        els.presetDeleteConfirm.hidden = false;
      });
    }

    if (els.presetDeleteCancelBtn && els.presetDeleteConfirm) {
      els.presetDeleteCancelBtn.addEventListener("click", () => {
        els.presetDeleteConfirm.hidden = true;
      });
    }

    if (els.presetDeleteConfirmBtn && els.presetDeleteConfirm) {
      els.presetDeleteConfirmBtn.addEventListener("click", async () => {
        if (!state.selectedPresetId) return;
        try {
          const resp = await apiFetch(
            `/api/presets/${encodeURIComponent(state.selectedPresetId)}`,
            { method: "DELETE" }
          );
          if (!resp.ok) throw new Error(`Delete failed (${resp.status})`);
          els.presetDeleteConfirm.hidden = true;
          state.selectedPresetId = null;
          await fetchPresets();
          markFormDirty(true);
        } catch (err) {
          showBanner(err.message, true);
        }
      });
    }

    // Keyboard shortcuts: Cmd+Enter (Start) and Cmd+. (Stop)
    document.addEventListener("keydown", (event) => {
      if (state.mode !== "interactive") return;
      if (event.metaKey && event.key === "Enter") {
        if (!isActivePhase(state.meta?.phase)) {
          event.preventDefault();
          startInteractiveRun();
        }
      } else if (event.metaKey && event.key === ".") {
        if (isActivePhase(state.meta?.phase)) {
          event.preventDefault();
          stopActiveRun();
        }
      }
    });
  }

  function openSavePresetPanel(mode) {
    if (!els.presetSavePanel) return;
    state.presetSaveMode = mode;
    const current = state.presets.find((p) => p.id === state.selectedPresetId);
    els.presetNameInput.value = current ? `${current.name} (Copy)` : "";
    els.presetDescInput.value = current?.description || "";
    FormValidationController.setFieldError(els.presetNameInput, "");
    els.presetSavePanel.hidden = false;
    els.presetNameInput.focus();
  }

  async function commitSavePreset() {
    const name = els.presetNameInput.value.trim();
    if (!name) {
      FormValidationController.setFieldError(els.presetNameInput, "Enter a name for this preset.");
      els.presetNameInput.focus();
      return;
    }

    try {
      const resp = await apiFetch("/api/presets", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          name,
          description: els.presetDescInput.value.trim() || null,
          config: readFormConfig(),
        }),
      });
      if (!resp.ok) {
        const err = await resp.json().catch(() => ({}));
        throw new Error(err.error || `Failed to save preset (${resp.status})`);
      }
      const saved = await resp.json();
      els.presetSavePanel.hidden = true;
      state.selectedPresetId = saved.id;
      await fetchPresets();
      markFormDirty(false);
    } catch (err) {
      showBanner(err.message, true);
    }
  }

  async function fetchMeta() {
    const resp = await apiFetch("/api/meta");
    if (!resp.ok) {
      throw new Error(`Failed to fetch metadata (${resp.status})`);
    }
    const meta = await resp.json();
    state.mode = meta.mode === "interactive" ? "interactive" : "cli";
    state.liveMeta = meta;
    updateMetaDisplay(meta);
    return meta;
  }

  async function fetchAbout() {
    const resp = await apiFetch("/api/about");
    if (!resp.ok) {
      throw new Error(`Failed to fetch about payload (${resp.status})`);
    }
    const about = await resp.json();
    updateAboutDisplay(about);
  }

  async function fetchChangelog() {
    const resp = await apiFetch("/api/changelog");
    if (!resp.ok) {
      throw new Error(`Failed to fetch changelog (${resp.status})`);
    }
    const changelog = await resp.json();
    state.changelog = changelog;
    syncAboutFilterOptions(changelog);
    renderFullChangelog(changelog);
  }

  function categoryPillClass(category) {
    const key = String(category || "").toLowerCase();
    if (key.includes("breaking")) return "cat-breaking";
    if (key.includes("feature")) return "cat-features";
    if (key.includes("highlight")) return "cat-highlights";
    if (key.includes("fix")) return "cat-fixes";
    if (key.includes("perf")) return "cat-perf";
    if (key.includes("doc")) return "cat-docs";
    return "cat-maintenance";
  }

  function appendPlainWithIssueRefs(parent, text) {
    const str = String(text || "");
    const refRegex = /#\d+\b/g;
    let lastIndex = 0;
    let match;
    while ((match = refRegex.exec(str)) !== null) {
      const idx = match.index;
      if (idx > 0 && /[A-Za-z0-9_]/.test(str[idx - 1])) {
        continue;
      }
      if (idx > lastIndex) {
        parent.appendChild(document.createTextNode(str.slice(lastIndex, idx)));
      }
      const refPill = document.createElement("span");
      refPill.className = "changelog-ref-pill";
      refPill.textContent = match[0];
      parent.appendChild(refPill);
      lastIndex = idx + match[0].length;
    }
    if (lastIndex < str.length) {
      parent.appendChild(document.createTextNode(str.slice(lastIndex)));
    }
  }

  function appendBoldAndRefs(parent, text) {
    const str = String(text || "");
    const boldRegex = /\*\*([^*]+)\*\*/g;
    let lastIndex = 0;
    let match;
    while ((match = boldRegex.exec(str)) !== null) {
      if (match.index > lastIndex) {
        appendPlainWithIssueRefs(parent, str.slice(lastIndex, match.index));
      }
      const strong = document.createElement("strong");
      appendPlainWithIssueRefs(strong, match[1]);
      parent.appendChild(strong);
      lastIndex = match.index + match[0].length;
    }
    if (lastIndex < str.length) {
      appendPlainWithIssueRefs(parent, str.slice(lastIndex));
    }
  }

  function appendFormattedInlineText(parent, text) {
    const str = String(text || "");
    const codeRegex = /`([^`]+)`/g;
    let lastIndex = 0;
    let match;
    while ((match = codeRegex.exec(str)) !== null) {
      if (match.index > lastIndex) {
        appendBoldAndRefs(parent, str.slice(lastIndex, match.index));
      }
      const codeEl = document.createElement("code");
      codeEl.className = "changelog-inline-code";
      codeEl.textContent = match[1];
      parent.appendChild(codeEl);
      lastIndex = match.index + match[0].length;
    }
    if (lastIndex < str.length) {
      appendBoldAndRefs(parent, str.slice(lastIndex));
    }
  }

  function renderReleaseNotesInto(container, entry, includeHeader, options = {}) {
    container.replaceChildren();
    if (!entry) {
      const empty = document.createElement("p");
      empty.className = "panel-subtitle";
      empty.textContent = "No release notes available.";
      container.appendChild(empty);
      return;
    }

    if (includeHeader) {
      const headerRow = document.createElement("div");
      headerRow.className = "release-card-header";
      const titleGroup = document.createElement("div");
      titleGroup.className = "release-card-title-group";

      const verTag = document.createElement("span");
      verTag.className = "release-version-tag";
      const isUnreleased = String(entry.version || "").toLowerCase() === "unreleased";
      verTag.textContent = isUnreleased ? "Unreleased" : `v${entry.version}`;
      titleGroup.appendChild(verTag);

      if (options.badgeText) {
        const badge = document.createElement("span");
        badge.className = `badge ${options.badgeClass || "badge-idle"}`;
        badge.textContent = options.badgeText;
        titleGroup.appendChild(badge);
      }

      headerRow.appendChild(titleGroup);
      if (entry.date) {
        const dateTag = document.createElement("span");
        dateTag.className = "release-date-tag";
        dateTag.textContent = entry.date;
        headerRow.appendChild(dateTag);
      }
      container.appendChild(headerRow);
    }

    if (entry.summary) {
      const summaryP = document.createElement("p");
      summaryP.className = "release-summary";
      appendFormattedInlineText(summaryP, entry.summary);
      container.appendChild(summaryP);
    }

    const sections = Array.isArray(entry.sections) ? entry.sections : [];
    if (sections.length > 0) {
      for (const section of sections) {
        const items = Array.isArray(section.items) ? section.items : [];
        if (items.length === 0) continue;

        const block = document.createElement("div");
        block.className = "release-section-block";

        const catHeader = document.createElement("div");
        catHeader.className = "release-category-header";
        const catPill = document.createElement("span");
        catPill.className = `badge release-category-pill ${categoryPillClass(section.category)}`;
        catPill.textContent = section.category || "Changes";
        const catCount = document.createElement("span");
        catCount.className = "panel-meta";
        catCount.textContent = `${items.length}`;
        catHeader.append(catPill, catCount);
        block.appendChild(catHeader);

        const ul = document.createElement("ul");
        ul.className = "release-notes-list";
        for (const item of items) {
          const li = document.createElement("li");
          li.className = "release-note-item";
          if (item.scope) {
            const scopePill = document.createElement("span");
            scopePill.className = "changelog-scope-pill";
            scopePill.textContent = item.scope;
            li.appendChild(scopePill);
          }

          const descSpan = document.createElement("span");
          appendFormattedInlineText(descSpan, item.description || item.raw || "");
          li.appendChild(descSpan);

          const refs = Array.isArray(item.refs) ? item.refs : [];
          for (const ref of refs) {
            if (!(item.description || "").includes(ref)) {
              const refPill = document.createElement("span");
              refPill.className = "changelog-ref-pill";
              refPill.textContent = ref;
              li.appendChild(refPill);
            }
          }

          if (item.commit) {
            const shaEl = document.createElement("code");
            shaEl.className = "changelog-sha-pill";
            shaEl.textContent = item.commit;
            li.appendChild(shaEl);
          }

          ul.appendChild(li);
        }
        block.appendChild(ul);
        container.appendChild(block);
      }
      return;
    }

    const rawLines = Array.isArray(entry.notes)
      ? entry.notes
      : typeof entry.notes === "string"
        ? entry.notes.split(/\r?\n/)
        : [];
    let currentList = null;

    for (const rawLine of rawLines) {
      const line = String(rawLine || "").trim();
      if (!line) continue;
      if (line.startsWith("### ")) {
        const catHeader = document.createElement("div");
        catHeader.className = "release-category-header";
        const catPill = document.createElement("span");
        const catLabel = line.slice(4).trim();
        catPill.className = `badge release-category-pill ${categoryPillClass(catLabel)}`;
        catPill.textContent = catLabel;
        catHeader.appendChild(catPill);
        container.appendChild(catHeader);
        currentList = null;
      } else if (line.startsWith("- ") || line.startsWith("* ")) {
        if (!currentList) {
          currentList = document.createElement("ul");
          currentList.className = "release-notes-list";
          container.appendChild(currentList);
        }
        const li = document.createElement("li");
        li.className = "release-note-item";
        appendFormattedInlineText(li, line.slice(2).trim());
        currentList.appendChild(li);
      } else {
        const p = document.createElement("p");
        p.className = "release-summary";
        appendFormattedInlineText(p, line);
        container.appendChild(p);
        currentList = null;
      }
    }
  }

  function updateAboutDisplay(about) {
    state.about = about;
    const versionText = `v${about.version || "0.2.0"}`;
    if (els.appVersionPill) {
      els.appVersionPill.textContent = versionText;
    }
    if (els.aboutVersionBadge) {
      els.aboutVersionBadge.textContent = versionText;
    }
    if (els.aboutDescription && about.description) {
      els.aboutDescription.textContent = about.description;
    }
    if (els.aboutRuntimeMeta) {
      els.aboutRuntimeMeta.replaceChildren();
      const pills = [];
      if (about.os && about.arch) {
        pills.push(`${about.os} · ${about.arch}`);
      }
      if (Number.isFinite(about.release_count) && about.release_count > 0) {
        pills.push(`${about.release_count} Versioned Release${about.release_count === 1 ? "" : "s"}`);
      }
      if (about.has_unreleased) {
        pills.push("Includes Unreleased Notes");
      }
      pills.push("Offline Embedded");
      for (const text of pills) {
        const badge = document.createElement("span");
        badge.className = "badge badge-idle";
        badge.textContent = text;
        els.aboutRuntimeMeta.appendChild(badge);
      }
    }
    if (els.aboutLatestMeta) {
      if (about.latest_change) {
        const datePart = about.latest_change.date ? ` (${about.latest_change.date})` : "";
        els.aboutLatestMeta.textContent = `v${about.latest_change.version}${datePart}`;
      } else {
        els.aboutLatestMeta.textContent = versionText;
      }
    }
    if (els.aboutLatestCard) {
      renderReleaseNotesInto(els.aboutLatestCard, about.latest_change, false);
    }
  }

  function syncAboutFilterOptions(changelog) {
    if (!els.aboutChangelogVersion || !changelog) return;
    const prev = state.aboutChangelogVersion || "all";
    els.aboutChangelogVersion.replaceChildren();

    const allOpt = document.createElement("option");
    allOpt.value = "all";
    allOpt.textContent = "All Releases";
    els.aboutChangelogVersion.appendChild(allOpt);

    if (changelog.unreleased) {
      const unOpt = document.createElement("option");
      unOpt.value = "unreleased";
      unOpt.textContent = changelog.unreleased.date
        ? `Unreleased (${changelog.unreleased.date})`
        : "Unreleased";
      els.aboutChangelogVersion.appendChild(unOpt);
    }

    for (const rel of changelog.releases || []) {
      const opt = document.createElement("option");
      opt.value = rel.version;
      opt.textContent = rel.date ? `v${rel.version} (${rel.date})` : `v${rel.version}`;
      els.aboutChangelogVersion.appendChild(opt);
    }

    const exists = Array.from(els.aboutChangelogVersion.options).some((o) => o.value === prev);
    state.aboutChangelogVersion = exists ? prev : "all";
    els.aboutChangelogVersion.value = state.aboutChangelogVersion;
  }

  function filterReleaseEntry(entry, isUnreleased) {
    const versionFilter = state.aboutChangelogVersion || "all";
    if (versionFilter !== "all") {
      if (versionFilter === "unreleased") {
        if (!isUnreleased) return null;
      } else if (isUnreleased || entry.version !== versionFilter) {
        return null;
      }
    }

    const catFilter = state.aboutChangelogCategory || "all";
    const query = (state.aboutChangelogSearch || "").trim().toLowerCase();
    const releaseHeaderMatches =
      !query ||
      `${entry.version} ${entry.date || ""} ${entry.summary || ""}`.toLowerCase().includes(query);

    const sections = Array.isArray(entry.sections) ? entry.sections : [];
    if (sections.length === 0) {
      if (catFilter !== "all") return null;
      const hay = `${entry.version} ${entry.date || ""} ${entry.summary || ""} ${entry.notes || ""}`.toLowerCase();
      return !query || hay.includes(query) ? entry : null;
    }

    const filteredSections = [];
    for (const sec of sections) {
      if (catFilter !== "all" && String(sec.category || "").toLowerCase() !== catFilter.toLowerCase()) {
        continue;
      }
      const items = Array.isArray(sec.items) ? sec.items : [];
      if (!query) {
        filteredSections.push(sec);
        continue;
      }
      const matchingItems = items.filter((item) => {
        const hay = [
          entry.version,
          sec.category,
          item.scope,
          item.description,
          item.commit,
          ...(Array.isArray(item.refs) ? item.refs : []),
          item.raw,
        ]
          .filter(Boolean)
          .join(" ")
          .toLowerCase();
        return hay.includes(query);
      });
      if (matchingItems.length > 0) {
        filteredSections.push({ category: sec.category, items: matchingItems });
      }
    }

    if (filteredSections.length > 0) {
      return {
        ...entry,
        sections: filteredSections,
      };
    }

    if (catFilter === "all" && query && releaseHeaderMatches) {
      return entry;
    }

    return null;
  }

  function renderFullChangelog(changelog) {
    if (!els.aboutChangelogContainer) return;
    els.aboutChangelogContainer.replaceChildren();

    const allEntries = [];
    if (changelog?.unreleased) {
      allEntries.push({ entry: changelog.unreleased, isUnreleased: true });
    }
    for (const rel of changelog?.releases || []) {
      allEntries.push({ entry: rel, isUnreleased: false });
    }

    const hasFilters =
      Boolean((state.aboutChangelogSearch || "").trim()) ||
      state.aboutChangelogCategory !== "all" ||
      state.aboutChangelogVersion !== "all";
    if (els.aboutChangelogResetBtn) {
      els.aboutChangelogResetBtn.hidden = !hasFilters;
    }

    if (allEntries.length === 0) {
      if (els.aboutChangelogCount) els.aboutChangelogCount.textContent = "0 releases";
      const card = document.createElement("div");
      card.className = "release-card";
      const pre = document.createElement("pre");
      pre.className = "mono";
      pre.textContent =
        changelog && changelog.raw_markdown ? changelog.raw_markdown : "No changelog entries found.";
      card.appendChild(pre);
      els.aboutChangelogContainer.appendChild(card);
      return;
    }

    const matched = [];
    for (const item of allEntries) {
      const filtered = filterReleaseEntry(item.entry, item.isUnreleased);
      if (filtered) {
        matched.push({ entry: filtered, isUnreleased: item.isUnreleased });
      }
    }

    if (els.aboutChangelogCount) {
      els.aboutChangelogCount.textContent =
        matched.length === allEntries.length
          ? `${allEntries.length} section${allEntries.length === 1 ? "" : "s"}`
          : `${matched.length} of ${allEntries.length} sections`;
    }

    if (matched.length === 0) {
      const emptyCard = document.createElement("div");
      emptyCard.className = "release-card";
      const msg = document.createElement("p");
      msg.className = "panel-subtitle";
      msg.textContent = "No changelog entries match the active search or filter criteria.";
      emptyCard.appendChild(msg);
      els.aboutChangelogContainer.appendChild(emptyCard);
      return;
    }

    const currentVer = changelog?.current_version || state.about?.version;
    for (const item of matched) {
      const card = document.createElement("article");
      card.className = "release-card";
      if (item.isUnreleased) {
        card.id = "about-unreleased-card";
        card.classList.add("release-card-unreleased");
      } else if (item.entry.version === currentVer) {
        card.classList.add("release-card-highlight");
      }

      const badgeText = item.isUnreleased
        ? "Pending Next Release"
        : item.entry.version === currentVer
          ? "Installed"
          : "";
      const badgeClass = item.isUnreleased
        ? "badge-ramping"
        : item.entry.version === currentVer
          ? "badge-running"
          : "badge-idle";

      renderReleaseNotesInto(card, item.entry, true, { badgeText, badgeClass });
      els.aboutChangelogContainer.appendChild(card);
    }
  }

  function initAboutModal() {
    const dialog = els.aboutDialog;
    if (!dialog) return;

    const loadAboutAndChangelog = async () => {
      if (!state.about) {
        fetchAbout().catch(() => {});
      }
      if (!state.changelog) {
        try {
          await fetchChangelog();
        } catch (err) {
          if (els.aboutChangelogContainer) {
            els.aboutChangelogContainer.replaceChildren();
            const errMsg = document.createElement("p");
            errMsg.className = "panel-subtitle";
            errMsg.textContent = `Unable to load changelog: ${err.message}`;
            els.aboutChangelogContainer.appendChild(errMsg);
          }
        }
      } else {
        renderFullChangelog(state.changelog);
      }
    };

    if (els.aboutBtn) {
      els.aboutBtn.addEventListener("click", () => {
        dialog.showModal();
        loadAboutAndChangelog();
      });
    }

    dialog.addEventListener("close", () => {
      dialog.returnValue = "";
    });

    if (!("closedBy" in HTMLDialogElement.prototype)) {
      dialog.addEventListener("click", (event) => {
        if (event.target !== dialog) return;
        const rect = dialog.getBoundingClientRect();
        const isDialogContent =
          rect.top <= event.clientY &&
          event.clientY <= rect.top + rect.height &&
          rect.left <= event.clientX &&
          event.clientX <= rect.left + rect.width;
        if (isDialogContent) return;
        dialog.close();
      });
    }

    if (els.aboutChangelogSearch) {
      els.aboutChangelogSearch.addEventListener("input", () => {
        state.aboutChangelogSearch = els.aboutChangelogSearch.value;
        if (state.changelog) renderFullChangelog(state.changelog);
      });
    }
    if (els.aboutChangelogCategory) {
      els.aboutChangelogCategory.addEventListener("change", () => {
        state.aboutChangelogCategory = els.aboutChangelogCategory.value;
        if (state.changelog) renderFullChangelog(state.changelog);
        announceStatus(`Filtered changelog by category ${state.aboutChangelogCategory}.`);
      });
    }
    if (els.aboutChangelogVersion) {
      els.aboutChangelogVersion.addEventListener("change", () => {
        state.aboutChangelogVersion = els.aboutChangelogVersion.value;
        if (state.changelog) renderFullChangelog(state.changelog);
        announceStatus(`Filtered changelog by release ${state.aboutChangelogVersion}.`);
      });
    }
    if (els.aboutChangelogResetBtn) {
      els.aboutChangelogResetBtn.addEventListener("click", () => {
        state.aboutChangelogSearch = "";
        state.aboutChangelogCategory = "all";
        state.aboutChangelogVersion = "all";
        if (els.aboutChangelogSearch) els.aboutChangelogSearch.value = "";
        if (els.aboutChangelogCategory) els.aboutChangelogCategory.value = "all";
        if (els.aboutChangelogVersion) els.aboutChangelogVersion.value = "all";
        if (state.changelog) renderFullChangelog(state.changelog);
        announceStatus("Cleared changelog filters.");
      });
    }
  }

  async function fetchHistory() {
    const resp = await apiFetch("/api/history");
    if (!resp.ok) {
      throw new Error(`Failed to fetch history (${resp.status})`);
    }
    const history = await resp.json();
    mergeSnapshots(history);
  }

  function connectStream() {
    if (state.eventSource) {
      state.eventSource.close();
    }

    const es = new EventSource("/api/stream");
    state.eventSource = es;

    es.onopen = () => {
      if (!state.viewingRunId) {
        hideBanner();
      }
      if (state.hadDisconnect) {
        state.hadDisconnect = false;
        fetchHistory().catch(() => {});
      }
    };

    es.addEventListener("state", (event) => {
      try {
        const payload = JSON.parse(event.data);
        if (payload.meta) {
          state.liveMeta = payload.meta;
          if (!state.viewingRunId) {
            updateMetaDisplay(payload.meta);
          }
        }
        if (Array.isArray(payload.history) && payload.history.length > 0) {
          if (!state.viewingRunId) {
            mergeSnapshots(payload.history);
          } else {
            state.liveSnapshots = payload.history.slice();
          }
        }
      } catch (_) {}
    });

    es.addEventListener("run_started", (event) => {
      try {
        const payload = JSON.parse(event.data);
        state.activeRunId = payload.run_id || null;
        state.liveMeta = payload.meta || null;
        state.liveSnapshots = [];
        state.liveFinalStats = null;
        state.viewingRunId = null;
        if (els.returnLiveBtn) els.returnLiveBtn.hidden = true;
        hideBanner();
        resetTelemetryDisplay();
        if (payload.meta) {
          updateMetaDisplay(payload.meta);
        }
      } catch (_) {}
    });

    es.addEventListener("snapshot", (event) => {
      try {
        const snap = JSON.parse(event.data);
        appendSnapshot(snap);
      } catch (_) {}
    });

    es.addEventListener("complete", (event) => {
      try {
        const payload = JSON.parse(event.data);
        const stats = payload.stats ? payload.stats : payload;
        state.liveFinalStats = stats;
        if (payload.meta) {
          state.liveMeta = payload.meta;
        }
        if (!state.viewingRunId) {
          if (payload.meta) {
            updateMetaDisplay(payload.meta);
          }
          applyFinalStats(stats);
        }
        fetchRunHistory().catch(() => {});
      } catch (_) {}

      if (state.mode === "cli") {
        es.close();
        state.eventSource = null;
      }
    });

    es.addEventListener("run_failed", (event) => {
      try {
        const payload = JSON.parse(event.data);
        if (payload.meta) {
          state.liveMeta = payload.meta;
        }
        if (!state.viewingRunId) {
          if (payload.meta) {
            updateMetaDisplay(payload.meta);
          }
          setPhaseBadge("failed");
          syncRunButtonsForPhase("failed");
          showBanner(`Benchmark run failed: ${payload.error || "unknown error"}`, true);
        }
        fetchRunHistory().catch(() => {});
      } catch (_) {}
    });

    es.onerror = () => {
      if (state.mode === "cli" && state.completed) {
        es.close();
        return;
      }
      state.hadDisconnect = true;
      showBanner("Telemetry stream interrupted. Reconnecting and catching up from /api/history...");
    };
  }

  async function triggerReportExport(format, overrideRunId) {
    const fmt = format || "json";
    const runId =
      overrideRunId !== undefined
        ? overrideRunId
        : state.viewingRunId || state.activeRunId || state.meta?.run_id || null;

    if (state.mode === "interactive" && state.system && state.system.native_dialogs) {
      try {
        const resp = await apiFetch("/api/dialog/save-report", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ format: fmt, run_id: runId }),
        });
        const data = await resp.json().catch(() => ({}));
        if (!resp.ok) {
          showBanner(data.error || `Export failed (${resp.status})`, true);
        } else if (!data.cancelled && data.path) {
          const msg = `Saved ${fmt.toUpperCase()} report to ${data.path}`;
          showBanner(msg);
          if (els.formLiveAnnouncer) els.formLiveAnnouncer.textContent = msg;
        }
      } catch (err) {
        showBanner(`Export failed: ${err.message}`, true);
      }
      return;
    }

    const url = runId
      ? `/api/export/${fmt}?run_id=${encodeURIComponent(runId)}`
      : `/api/export/${fmt}`;
    const link = document.createElement("a");
    link.href = url;
    link.download = `rusty-loader-report.${fmt}`;
    link.style.display = "none";
    document.body.appendChild(link);
    link.click();
    link.remove();
    if (els.formLiveAnnouncer) {
      els.formLiveAnnouncer.textContent = `Downloading ${fmt.toUpperCase()} report.`;
    }
  }

  function initExportMenu() {
    const trigger = els.exportMenuTrigger;
    const menu = els.exportMenu;
    const group = els.exportMenuList;
    if (!trigger || !menu || !group) return;

    const supportsPopover = "popover" in HTMLElement.prototype;
    const supportsCommand = "command" in HTMLButtonElement.prototype;
    const supportsAnchor =
      typeof CSS !== "undefined" &&
      typeof CSS.supports === "function" &&
      CSS.supports("position-area", "block-end");

    if (supportsPopover && !supportsCommand) {
      trigger.setAttribute("popovertarget", "export-menu");
      trigger.setAttribute("popovertargetaction", "toggle");
    }

    let enterOnOpen = false;
    let pointerActivated = false;

    const getItems = () =>
      Array.from(group.querySelectorAll("button")).filter(
        (b) => !b.disabled && b.getAttribute("aria-disabled") !== "true"
      );

    const isOpen = () =>
      supportsPopover
        ? menu.matches(":popover-open")
        : menu.classList.contains(":popover-open");

    const positionFallback = () => {
      if (supportsAnchor) return;
      const rect = trigger.getBoundingClientRect();
      const menuRect = menu.getBoundingClientRect();
      const vw = window.innerWidth;
      const vh = window.innerHeight;
      const margin = 8;
      let top = rect.bottom + 6;
      if (top + menuRect.height > vh - margin && rect.top - menuRect.height - 6 >= margin) {
        top = rect.top - menuRect.height - 6;
      }
      let left = rect.right - menuRect.width;
      if (left < margin) left = Math.max(margin, rect.left);
      if (left + menuRect.width > vw - margin) {
        left = Math.max(margin, vw - menuRect.width - margin);
      }
      menu.style.left = `${Math.round(left)}px`;
      menu.style.top = `${Math.round(top)}px`;
    };

    const setManualOpen = (open) => {
      if (supportsPopover) {
        if (open && !isOpen()) menu.showPopover();
        else if (!open && isOpen()) menu.hidePopover();
        return;
      }
      menu.classList.toggle(":popover-open", open);
      trigger.setAttribute("aria-expanded", open ? "true" : "false");
      if (open) {
        positionFallback();
        if (enterOnOpen) {
          enterOnOpen = false;
          const first = getItems()[0];
          if (first) first.focus({ preventScroll: true });
        }
      } else if (menu.contains(document.activeElement)) {
        trigger.focus({ preventScroll: true });
      }
    };

    if (!("focusGroup" in HTMLElement.prototype)) {
      group.setAttribute("role", "menu");
      group.querySelectorAll("button:not([role])").forEach((item) => {
        item.setAttribute("role", "menuitem");
      });
      group.addEventListener(
        "keydown",
        (event) => {
          if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) return;
          const items = getItems();
          if (items.length === 0) return;
          const current = items.indexOf(document.activeElement);
          if (current < 0) return;
          const next =
            event.key === "Home"
              ? 0
              : event.key === "End"
                ? items.length - 1
                : (current + (event.key === "ArrowUp" ? -1 : 1) + items.length) %
                  items.length;
          event.preventDefault();
          event.stopImmediatePropagation();
          items[next].focus({ preventScroll: true });
        },
        true
      );
    }

    trigger.addEventListener("pointerdown", () => {
      pointerActivated = true;
      queueMicrotask(() => {
        pointerActivated = false;
      });
    });

    if (!supportsPopover) {
      trigger.addEventListener("click", () => {
        enterOnOpen = !pointerActivated;
        setManualOpen(!isOpen());
      });
      document.addEventListener("pointerdown", (event) => {
        if (isOpen() && !menu.contains(event.target) && !trigger.contains(event.target)) {
          setManualOpen(false);
        }
      });
    } else if (!supportsCommand) {
      trigger.addEventListener("click", () => {
        if (!isOpen() && !pointerActivated) {
          enterOnOpen = true;
        }
      });
    }

    trigger.addEventListener("keydown", (event) => {
      if (event.key === "ArrowDown") {
        event.preventDefault();
        if (!isOpen()) {
          enterOnOpen = true;
          trigger.click();
        } else {
          const first = getItems()[0];
          if (first) first.focus({ preventScroll: true });
        }
      } else if ((event.key === "Enter" || event.key === " ") && !isOpen()) {
        enterOnOpen = true;
      }
    });

    if (supportsPopover) {
      menu.addEventListener("toggle", (event) => {
        const open = event.newState === "open";
        trigger.setAttribute("aria-expanded", open ? "true" : "false");
        if (open) {
          positionFallback();
          if (enterOnOpen) {
            enterOnOpen = false;
            const first = getItems()[0];
            if (first) first.focus({ preventScroll: true });
          } else {
            trigger.focus({ preventScroll: true });
          }
        } else {
          enterOnOpen = false;
          if (menu.contains(document.activeElement)) {
            trigger.focus({ preventScroll: true });
          }
        }
      });
    }

    menu.addEventListener("keydown", (event) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        trigger.focus({ preventScroll: true });
        setManualOpen(false);
      } else if (event.key === "Tab") {
        setManualOpen(false);
      }
    });

    group.addEventListener("pointermove", (event) => {
      const item = event.target.closest("button");
      if (!item || !group.contains(item) || item.disabled) return;
      const hit = document.elementFromPoint(event.clientX, event.clientY);
      if (hit && item.contains(hit)) {
        item.focus({ preventScroll: true });
      }
    });

    group.addEventListener("click", (event) => {
      const item = event.target.closest("button[data-export-format]");
      if (!item || item.disabled) return;
      const format = item.dataset.exportFormat;
      setManualOpen(false);
      trigger.focus({ preventScroll: true });
      triggerReportExport(format);
    });

    document.addEventListener("focusin", (event) => {
      if (isOpen() && !menu.contains(event.target) && !trigger.contains(event.target)) {
        setManualOpen(false);
      }
    });
  }

  function initButtons() {
    if (els.pauseChartsBtn) {
      els.pauseChartsBtn.addEventListener("click", () => {
        state.paused = !state.paused;
        els.pauseChartsBtn.setAttribute("aria-pressed", state.paused ? "true" : "false");
        els.pauseChartsBtn.textContent = state.paused ? "Resume Charts" : "Pause Charts";
        if (!state.paused) {
          state.renderedSnapshots = state.snapshots.slice();
          drawAllCharts();
        }
      });
    }

    if (els.stopRunBtn) {
      els.stopRunBtn.addEventListener("click", stopActiveRun);
    }

    if (els.returnLiveBtn) {
      els.returnLiveBtn.addEventListener("click", returnToLiveView);
    }

    if (els.clearViewBtn) {
      els.clearViewBtn.addEventListener("click", () => clearMonitorView(false));
    }

    if (els.navLiveMonitor) {
      els.navLiveMonitor.addEventListener("click", () => setWorkspaceView("monitor"));
    }
    if (els.navSequenceStudio) {
      els.navSequenceStudio.addEventListener("click", () => setWorkspaceView("studio"));
    }
    if (els.navHistoryConfigs) {
      els.navHistoryConfigs.addEventListener("click", () => setWorkspaceView("history"));
    }

    initExportMenu();
  }

  function initCharts() {
    bindChartHover("throughput", els.chartThroughput, els.tooltipThroughput);
    bindChartHover("latency", els.chartLatency, els.tooltipLatency);
    bindChartHover("errors", els.chartErrors, els.tooltipErrors);

    if (typeof ResizeObserver !== "undefined") {
      const observer = new ResizeObserver(() => drawAllCharts());
      observer.observe(els.chartThroughput);
      observer.observe(els.chartLatency);
      observer.observe(els.chartErrors);
    } else {
      window.addEventListener("resize", drawAllCharts);
    }
  }

  let lastFocusedStepInput = null;

  function parseExpectedJsonValue(raw) {
    const trimmed = String(raw ?? "").trim();
    if (!trimmed) return "";
    try {
      return JSON.parse(trimmed);
    } catch (_) {
      return trimmed;
    }
  }

  function formatExpectedJsonValue(val) {
    if (val === undefined || val === null) return "";
    return typeof val === "string" ? val : JSON.stringify(val);
  }

  function createDefaultStep(index, phase = "iteration") {
    const seq = Date.now().toString(36).slice(-4) + Math.random().toString(36).slice(2, 5);
    const isSetup = phase === "run_setup" || phase === "vu_setup";
    return {
      id: `${isSetup ? "setup" : "step"}_${index + 1}_${seq}`,
      name: isSetup ? `Setup ${index + 1}` : `Step ${index + 1}`,
      enabled: true,
      phase,
      use_auth: true,
      method: isSetup ? "POST" : "GET",
      url: isSetup ? "/v1/projects" : index === 0 ? "/v1/resource" : "/v1/orders",
      headers: [],
      body_mode: "none",
      body: "",
      body_file: "",
      timeout: "",
      think_time: "",
      extractors: [],
      assertions: {
        status: { type: "any_2xx" },
        json_checks: [],
      },
      on_failure: "abort_iteration",
    };
  }

  function normalizeStepRecord(st, idx, defaultPhase = "iteration") {
    const rawPhase = st.phase || defaultPhase;
    const phase =
      rawPhase === "run_setup" || rawPhase === "vu_setup" ? rawPhase : "iteration";
    return {
      id: st.id || `${phase === "iteration" ? "step" : "setup"}_${idx + 1}`,
      name: st.name || `${phase === "iteration" ? "Step" : "Setup"} ${idx + 1}`,
      enabled: st.enabled !== false,
      phase,
      use_auth: st.use_auth !== false,
      method: String(st.method || "GET").toUpperCase(),
      url: st.url || "",
      headers: Array.isArray(st.headers)
        ? st.headers.map((h) => ({
            name: h.name || "",
            value: h.value || "",
            enabled: h.enabled !== false,
            _revealed: false,
          }))
        : [],
      body_mode: st.body_mode || "none",
      body: st.body || "",
      body_file: st.body_file || "",
      timeout: st.timeout || "",
      think_time: st.think_time || "",
      extractors: Array.isArray(st.extractors)
        ? st.extractors.map((ex) => ({
            name: ex.name || "",
            source: normalizeExtractorSource(ex.source),
            required: ex.required !== false,
            sensitive: Boolean(ex.sensitive),
            fallback: ex.fallback || "",
          }))
        : [],
      assertions: {
        status: normalizeStatusExpectation(st.assertions?.status),
        json_checks: Array.isArray(st.assertions?.json_checks)
          ? st.assertions.json_checks.map((chk) => ({
              path: chk.path || "",
              op: chk.op || "exists",
              expected: chk.expected ?? null,
              expected_raw: formatExpectedJsonValue(chk.expected),
            }))
          : [],
      },
      on_failure: st.on_failure || "abort_iteration",
    };
  }

  function hydrateScenarioIntoState(rawScenario, rawTopSetupSteps = null, rawTopAuth = null) {
    const sc = rawScenario || {};
    if (rawTopAuth || sc.auth) {
      state.auth = normalizeAuthConfig(rawTopAuth || sc.auth);
      syncAuthPanels();
    }

    const setupList = [];
    const iterList = [];

    if (Array.isArray(rawTopSetupSteps)) {
      rawTopSetupSteps.forEach((st, idx) => {
        setupList.push(normalizeStepRecord(st, idx, "run_setup"));
      });
    }
    if (Array.isArray(sc.setup_steps)) {
      sc.setup_steps.forEach((st, idx) => {
        setupList.push(normalizeStepRecord(st, setupList.length + idx, "run_setup"));
      });
    }

    if (Array.isArray(sc.steps)) {
      sc.steps.forEach((st, idx) => {
        const normalized = normalizeStepRecord(st, idx, "iteration");
        if (normalized.phase === "run_setup" || normalized.phase === "vu_setup") {
          setupList.push(normalized);
        } else {
          iterList.push(normalized);
        }
      });
    }

    const steps = iterList.length > 0 ? iterList : [createDefaultStep(0, "iteration")];
    state.setupSteps = setupList;

    state.scenario = {
      schema_version: 1,
      name: sc.name || "",
      base_url: sc.base_url || "",
      default_headers: Array.isArray(sc.default_headers)
        ? sc.default_headers.map((h) => ({
            name: h.name || "",
            value: h.value || "",
            enabled: h.enabled !== false,
            _revealed: false,
          }))
        : [],
      initial_variables: Array.isArray(sc.initial_variables)
        ? sc.initial_variables.map((v) => ({
            name: v.name || "",
            value: v.value || "",
            sensitive: Boolean(v.sensitive),
            _revealed: false,
          }))
        : [],
      steps,
    };

    if (!getAllStepsOrdered().some((s) => s.id === state.selectedStepId)) {
      state.selectedStepId = steps[0]?.id || setupList[0]?.id || null;
    }
    state.studioReview = null;
    state.dryRunReport = null;
    state.stepTestReports = {};
    state.preflightAsyncReport = null;
    renderStudioAll();
    renderSidebarSequenceSummary();
  }

  function normalizeExtractorSource(src) {
    if (!src || !src.type) return { type: "json_path", path: "$.data" };
    if (src.type === "json_path") return { type: "json_path", path: src.path || "" };
    if (src.type === "header") return { type: "header", name: src.name || "" };
    if (src.type === "cookie") return { type: "cookie", name: src.name || "" };
    if (src.type === "regex") {
      return {
        type: "regex",
        target: normalizeRegexTarget(src.target),
        pattern: src.pattern || "",
        group: Number.isInteger(src.group) && src.group >= 0 ? src.group : 1,
      };
    }
    if (src.type === "json_list") {
      return {
        type: "json_list",
        path: src.path || "$.items[*].id",
        select: normalizeListSelection(src.select),
      };
    }
    return { type: "status_code" };
  }

  function normalizeStatusExpectation(st) {
    if (!st || !st.type) return { type: "any_2xx" };
    if (st.type === "exact") {
      return { type: "exact", codes: Array.isArray(st.codes) ? st.codes.slice() : [200] };
    }
    if (st.type === "range") {
      return { type: "range", min: Number(st.min || 200), max: Number(st.max || 299) };
    }
    if (st.type === "any") return { type: "any" };
    return { type: "any_2xx" };
  }

  function readStoredStudioTopbarCollapsed() {
    try {
      return localStorage.getItem(STUDIO_TOPBAR_COLLAPSED_STORAGE_KEY) === "true";
    } catch (_) {
      return false;
    }
  }

  function writeStoredStudioTopbarCollapsed(collapsed) {
    try {
      localStorage.setItem(STUDIO_TOPBAR_COLLAPSED_STORAGE_KEY, collapsed ? "true" : "false");
    } catch (_) {}
  }

  function syncStudioTopbarSummary() {
    if (els.studioTopbarSummaryTitle) {
      const selectedPreset = state.selectedPresetId
        ? state.presets.find((p) => p.id === state.selectedPresetId)
        : null;
      const scenarioName = (state.scenario?.name || els.studioSeqName?.value || "").trim();
      const title = selectedPreset?.name || scenarioName || "Unsaved Sequence";
      els.studioTopbarSummaryTitle.textContent = title;
      els.studioTopbarSummaryTitle.title = title;
    }

    if (els.studioTopbarSummaryWorkload) {
      const vus = Math.max(1, Number(els.studioConcurrency?.value || els.cfgConcurrency?.value || 50));
      const dur = (els.studioDuration?.value || els.cfgDuration?.value || "30s").trim() || "30s";
      const ramp = (els.studioRampUp?.value || els.cfgRampUp?.value || "0s").trim();
      const hasRamp = ramp && ramp !== "0s" && ramp !== "0" && ramp !== "0ms";
      els.studioTopbarSummaryWorkload.textContent = hasRamp
        ? `${vus} VUs · ${dur} · ${ramp} ramp`
        : `${vus} VUs · ${dur}`;
    }

    if (els.studioTopbarSummaryBaseUrl) {
      const rawBase = (state.scenario?.base_url || els.studioBaseUrl?.value || "").trim();
      if (rawBase) {
        const safeUrl = sanitizeDisplayUrl(rawBase);
        els.studioTopbarSummaryBaseUrl.textContent = safeUrl;
        els.studioTopbarSummaryBaseUrl.title = safeUrl;
        els.studioTopbarSummaryBaseUrl.hidden = false;
      } else {
        els.studioTopbarSummaryBaseUrl.textContent = "";
        els.studioTopbarSummaryBaseUrl.hidden = true;
      }
    }

    if (els.studioTopbarSummaryAuth) {
      const enabled = Boolean(state.auth?.enabled);
      els.studioTopbarSummaryAuth.textContent = enabled ? "Auth: On" : "Auth: Off";
      els.studioTopbarSummaryAuth.className = enabled ? "badge badge-running" : "badge badge-idle";
    }
  }

  function setStudioTopbarCollapsed(
    collapsed,
    { persist = true, announce = false, immediate = false } = {}
  ) {
    const next = Boolean(collapsed);
    state.studioTopbarCollapsed = next;

    if (persist) {
      writeStoredStudioTopbarCollapsed(next);
    }

    if (els.studioTopbarToggleBtn) {
      els.studioTopbarToggleBtn.setAttribute("aria-expanded", next ? "false" : "true");
    }
    if (els.studioTopbarToggleLabel) {
      els.studioTopbarToggleLabel.textContent = next ? "Expand Config" : "Collapse";
    }

    const panel = els.studioTopbarPanel;
    const body = els.studioTopbarBody;
    if (panel && body) {
      const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (next) {
        panel.classList.add("is-collapsed");
        if (immediate || reducedMotion || typeof body.getAnimations !== "function") {
          body.hidden = true;
        } else {
          const transitions = body
            .getAnimations()
            .filter((anim) => anim instanceof CSSTransition);
          if (transitions.length === 0) {
            body.hidden = true;
          } else {
            Promise.allSettled(transitions.map((t) => t.finished)).then(() => {
              if (state.studioTopbarCollapsed && panel.classList.contains("is-collapsed")) {
                body.hidden = true;
              }
            });
          }
        }
      } else {
        body.hidden = false;
        if (!immediate && !reducedMotion) {
          void body.offsetHeight;
        }
        panel.classList.remove("is-collapsed");
      }
    }

    syncStudioTopbarSummary();

    if (announce) {
      announceStatus(
        next
          ? "Sequence Studio configuration collapsed."
          : "Sequence Studio configuration expanded."
      );
    }
  }

  function expandStudioTopbarForErrors(fieldErrors) {
    const entries = Object.entries(fieldErrors || {});
    if (entries.length === 0) return false;

    const topbarErrorKeys = new Set([
      "concurrency",
      "duration",
      "ramp_up",
      "timeout",
      "scenario.base_url",
    ]);

    let hasTopbarError = false;
    let hasAuthError = false;
    let hasSharedError = false;
    let firstTargetEl = null;

    for (const [key, msg] of entries) {
      const isAuth = key === "auth" || key.startsWith("auth.");
      const isShared =
        key.startsWith("scenario.default_headers") ||
        key.startsWith("scenario.initial_variables");
      if (topbarErrorKeys.has(key) || isAuth || isShared) {
        hasTopbarError = true;
      }
      if (isAuth) hasAuthError = true;
      if (isShared) hasSharedError = true;

      if (key === "scenario.base_url" && els.studioBaseUrl) {
        FormValidationController.setFieldError(els.studioBaseUrl, msg);
        if (!firstTargetEl) firstTargetEl = els.studioBaseUrl;
      } else if (key === "concurrency" && !firstTargetEl) {
        firstTargetEl = els.studioConcurrency;
      } else if (key === "duration" && !firstTargetEl) {
        firstTargetEl = els.studioDuration;
      } else if (key === "ramp_up" && !firstTargetEl) {
        firstTargetEl = els.studioRampUp;
      } else if (key === "timeout" && !firstTargetEl) {
        firstTargetEl = els.studioTimeout;
      } else if (key === "auth.url" && !firstTargetEl) {
        firstTargetEl = document.getElementById("studio-auth-url");
      }
    }

    if (!hasTopbarError) return false;

    if (state.studioTopbarCollapsed) {
      setStudioTopbarCollapsed(false, {
        persist: false,
        announce: true,
        immediate: true,
      });
    }
    if (hasAuthError && els.studioAuthDetails) {
      els.studioAuthDetails.open = true;
    }
    if (hasSharedError && els.studioSharedDetails) {
      els.studioSharedDetails.open = true;
    }
    if (firstTargetEl && typeof firstTargetEl.focus === "function") {
      firstTargetEl.focus();
    }
    return true;
  }

  function initStudioTopbarControls() {
    setStudioTopbarCollapsed(readStoredStudioTopbarCollapsed(), {
      persist: false,
      announce: false,
      immediate: true,
    });

    if (els.studioTopbarToggleBtn) {
      els.studioTopbarToggleBtn.addEventListener("click", () => {
        setStudioTopbarCollapsed(!state.studioTopbarCollapsed, {
          persist: true,
          announce: true,
        });
      });
    }

    window.addEventListener("storage", (event) => {
      if (event.key === STUDIO_TOPBAR_COLLAPSED_STORAGE_KEY || event.key === null) {
        setStudioTopbarCollapsed(readStoredStudioTopbarCollapsed(), {
          persist: false,
          announce: false,
          immediate: true,
        });
      }
    });
  }

  function syncStudioWorkloadInputs() {
    if (els.studioConcurrency && els.cfgConcurrency) {
      els.studioConcurrency.value = els.cfgConcurrency.value;
    }
    if (els.studioDuration && els.cfgDuration) {
      els.studioDuration.value = els.cfgDuration.value;
    }
    if (els.studioRampUp && els.cfgRampUp) {
      els.studioRampUp.value = els.cfgRampUp.value;
    }
    if (els.studioTimeout && els.cfgTimeout) {
      els.studioTimeout.value = els.cfgTimeout.value;
    }
    syncStudioTopbarSummary();
  }

  function setConfigMode(mode) {
    state.configMode = mode === "sequence" ? "sequence" : "single";
    const isSeq = state.configMode === "sequence";
    if (els.singleModeFields) els.singleModeFields.hidden = isSeq;
    if (els.singleModeRequestDetails) els.singleModeRequestDetails.hidden = isSeq;
    if (els.sequenceSidebarSummary) els.sequenceSidebarSummary.hidden = !isSeq;
    if (els.navStepCount) {
      const count = (state.scenario.steps || []).filter((s) => s.enabled !== false).length;
      els.navStepCount.textContent = String(count);
      els.navStepCount.hidden = !isSeq && count === 0;
    }
    if (isSeq) {
      renderSidebarSequenceSummary();
    }
  }

  function setWorkspaceView(view) {
    let next = view === "studio" || view === "history" ? view : "monitor";
    if (state.mode !== "interactive" && next === "studio") {
      next = "monitor";
    }
    state.activeView = next;
    const isMonitor = next === "monitor";
    const isStudio = next === "studio";
    const isHistory = next === "history";

    if (els.workspaceLayout) els.workspaceLayout.hidden = !isMonitor;
    if (els.sequenceStudioView) els.sequenceStudioView.hidden = !isStudio;
    if (els.historyConfigsView) els.historyConfigsView.hidden = !isHistory;
    if (els.toggleSidebarBtn) {
      els.toggleSidebarBtn.hidden = state.mode !== "interactive" || !isMonitor;
    }
    if (els.navLiveMonitor) {
      if (isMonitor) els.navLiveMonitor.setAttribute("aria-current", "page");
      else els.navLiveMonitor.removeAttribute("aria-current");
    }
    if (els.navSequenceStudio) {
      if (isStudio) els.navSequenceStudio.setAttribute("aria-current", "page");
      else els.navSequenceStudio.removeAttribute("aria-current");
    }
    if (els.navHistoryConfigs) {
      if (isHistory) els.navHistoryConfigs.setAttribute("aria-current", "page");
      else els.navHistoryConfigs.removeAttribute("aria-current");
    }
    if (isStudio) {
      if (state.configMode !== "sequence") {
        setConfigMode("sequence");
        if (!state.scenario.steps || state.scenario.steps.length === 0) {
          hydrateScenarioIntoState(null);
        }
      }
      syncStudioWorkloadInputs();
      renderStudioAll();
    } else if (isHistory) {
      renderRunHistoryTable();
      renderHistoryConfigsTable();
      fetchRunHistory().catch(() => {});
      fetchPresets().catch(() => {});
    } else {
      drawAllCharts();
    }
  }

  function toggleStudioReadOnly(running) {
    if (els.studioActiveBanner) {
      els.studioActiveBanner.hidden = !running;
    }
    if (!els.sequenceStudioView) return;
    const controls = els.sequenceStudioView.querySelectorAll(
      "input, select, textarea, button:not([role='tab'])"
    );
    controls.forEach((ctrl) => {
      if (
        ctrl.id === "studio-refresh-review-btn" ||
        ctrl.id === "studio-copy-cli-btn" ||
        ctrl.id === "studio-topbar-toggle-btn"
      ) {
        return;
      }
      ctrl.disabled = running;
    });
  }

  function convertSingleToSequence() {
    const rawUrl = (els.cfgUrl?.value || "").trim();
    let baseUrl = "";
    let stepUrl = rawUrl || "/v1/ping";
    if (rawUrl) {
      try {
        const parsed = new URL(rawUrl);
        baseUrl = parsed.origin;
        stepUrl = `${parsed.pathname || "/"}${parsed.search || ""}`;
      } catch (_) {
        stepUrl = rawUrl;
      }
    }

    const step1 = {
      id: "step_1_request",
      name: "Step 1",
      enabled: true,
      phase: "iteration",
      use_auth: true,
      method: els.cfgMethod?.value || "GET",
      url: stepUrl,
      headers: state.headers.map((h) => ({ ...h })),
      body_mode: state.bodyMode || "none",
      body: els.cfgBodyRaw?.value || "",
      body_file: els.cfgBodyFile?.value || "",
      timeout: "",
      think_time: "",
      extractors: [],
      assertions: { status: { type: "any_2xx" }, json_checks: [] },
      on_failure: "abort_iteration",
    };

    hydrateScenarioIntoState(
      {
        schema_version: 1,
        name: "API Sequence",
        base_url: baseUrl,
        default_headers: [],
        initial_variables: [],
        steps: [step1],
      },
      state.setupSteps.slice(),
      state.auth
    );
    setConfigMode("sequence");
    setWorkspaceView("studio");
    markFormDirty(true);
    if (els.formLiveAnnouncer) {
      els.formLiveAnnouncer.textContent = "Converted single request into Step 1 of an ordered sequence.";
    }
  }

  function renderSidebarSequenceSummary() {
    if (!els.sequenceSidebarSummary) return;
    const steps = state.scenario.steps || [];
    const enabledCount = steps.filter((s) => s.enabled !== false).length;
    if (els.sidebarSeqTitle) {
      els.sidebarSeqTitle.textContent =
        (state.scenario.name || "").trim() || `Ordered Sequence (${enabledCount} steps)`;
    }
    if (els.navStepCount) {
      els.navStepCount.textContent = String(enabledCount);
      els.navStepCount.hidden = state.configMode !== "sequence";
    }
    if (els.sidebarSeqStatus) {
      els.sidebarSeqStatus.className = "badge";
      if (!state.studioReview) {
        els.sidebarSeqStatus.textContent = `${enabledCount} step${enabledCount === 1 ? "" : "s"}`;
        els.sidebarSeqStatus.classList.add("badge-idle");
      } else if (state.studioReview.valid) {
        els.sidebarSeqStatus.textContent = "Valid";
        els.sidebarSeqStatus.classList.add("badge-running");
      } else {
        els.sidebarSeqStatus.textContent = "Needs Fix";
        els.sidebarSeqStatus.classList.add("badge-failed");
      }
    }
    if (els.sidebarStepChain) {
      els.sidebarStepChain.replaceChildren();
      getAllStepsOrdered().forEach((step, idx) => {
        const li = document.createElement("li");
        li.className = `sidebar-step-pill${step.enabled === false ? " is-disabled" : ""}`;
        const m = document.createElement("span");
        m.className = "mono";
        const pPrefix =
          step.phase === "run_setup" ? "R·" : step.phase === "vu_setup" ? "V·" : "";
        m.textContent = `${pPrefix}${idx + 1}. ${step.method}`;
        const n = document.createElement("span");
        n.textContent = step.name || `Step ${idx + 1}`;
        li.append(m, n);
        els.sidebarStepChain.appendChild(li);
      });
    }
  }

  function getOrderedSetupSteps() {
    const setup = state.setupSteps || [];
    return [
      ...setup.filter((s) => s.phase !== "vu_setup"),
      ...setup.filter((s) => s.phase === "vu_setup"),
    ];
  }

  function getAllStepsOrdered() {
    return [...getOrderedSetupSteps(), ...(state.scenario.steps || [])];
  }

  function findStepContainer(stepId) {
    if ((state.setupSteps || []).some((s) => s.id === stepId)) return state.setupSteps;
    if ((state.scenario.steps || []).some((s) => s.id === stepId)) return state.scenario.steps;
    return null;
  }

  function phaseDisplayMeta(phase) {
    switch (String(phase || "iteration").toLowerCase()) {
      case "auth":
        return { label: "AUTH", className: "phase-auth" };
      case "run_setup":
        return { label: "RUN SETUP", className: "phase-run-setup" };
      case "vu_setup":
        return { label: "VU SETUP", className: "phase-vu-setup" };
      default:
        return { label: "ITERATION", className: "phase-iteration" };
    }
  }

  function computeLocalStepDataflow() {
    const orderedSteps = getAllStepsOrdered();
    const available = new Set(["__vu_id", "__iteration", "__timestamp_ms"]);
    if (state.auth?.enabled) {
      const authVar = (state.auth.variable_name || "access_token").trim();
      if (authVar) available.add(authVar);
    }
    for (const v of state.scenario.initial_variables || []) {
      const n = (v.name || "").trim();
      if (n) available.add(n);
    }

    const extractRefs = (text) => {
      const refs = [];
      const seen = new Set();
      const re = /\{\{\s*([A-Za-z_][A-Za-z0-9_]*)\s*\}\}/g;
      let m;
      while ((m = re.exec(String(text || ""))) !== null) {
        if (!seen.has(m[1])) {
          seen.add(m[1]);
          refs.push(m[1]);
        }
      }
      return refs;
    };

    const flowById = new Map();
    for (const step of orderedSteps) {
      const inSet = new Set();
      for (const v of extractRefs(step.url)) inSet.add(v);
      for (const h of state.scenario.default_headers || []) {
        if (h.enabled !== false) {
          for (const v of extractRefs(h.value)) inSet.add(v);
        }
      }
      for (const h of step.headers || []) {
        if (h.enabled !== false) {
          for (const v of extractRefs(h.value)) inSet.add(v);
        }
      }
      if (step.body_mode === "raw") {
        for (const v of extractRefs(step.body)) inSet.add(v);
      }
      const consumes = Array.from(inSet);
      const unresolved =
        step.enabled === false ? [] : consumes.filter((name) => !available.has(name));
      const produces = (step.extractors || [])
        .map((ex) => (ex.name || "").trim())
        .filter(Boolean);
      if (step.enabled !== false) {
        for (const p of produces) available.add(p);
      }
      flowById.set(step.id, { consumes, produces, unresolved });
    }
    return flowById;
  }

  function reorderDomNodes(container, orderedNodes) {
    const move = Object.hasOwn(Element.prototype, "moveBefore")
      ? (node) => container.moveBefore(node, null)
      : (node) => container.append(node);
    const apply = () => {
      for (const node of orderedNodes) move(node);
    };
    if (container.startViewTransition) {
      container.startViewTransition(apply);
    } else if (document.startViewTransition) {
      document.startViewTransition(apply);
    } else {
      apply();
    }
  }

  function updatePipelineCardInPlace(li, step, idx, total, flow) {
    li.dataset.stepId = step.id;
    const card = li.querySelector(".pipeline-card");
    const orderBadge = li.querySelector(".pipeline-order-badge");
    const methodBadge = li.querySelector(".pipeline-method");
    const nameEl = li.querySelector(".pipeline-step-name");
    const enableCb = li.querySelector(".pipeline-enable-cb");
    const targetEl = li.querySelector(".pipeline-target");
    const badgesEl = li.querySelector(".pipeline-badges-row");
    const upBtn = li.querySelector('[data-action="up"]');
    const downBtn = li.querySelector('[data-action="down"]');
    const connEl = li.querySelector(".pipeline-connector");

    if (card) {
      card.classList.toggle("is-selected", step.id === state.selectedStepId);
      card.classList.toggle("is-disabled", step.enabled === false);
      card.style.viewTransitionName = "match-element";
    }
    if (orderBadge) orderBadge.textContent = `#${idx + 1}`;
    if (methodBadge) methodBadge.textContent = step.method || "GET";
    if (nameEl) nameEl.textContent = step.name || `Step ${idx + 1}`;
    if (enableCb) {
      enableCb.checked = step.enabled !== false;
      enableCb.setAttribute("aria-label", `Enable step ${idx + 1}: ${step.name || ""}`);
    }
    if (targetEl) targetEl.textContent = step.url || "(empty path)";

    if (badgesEl) {
      badgesEl.replaceChildren();
      const phaseMeta = phaseDisplayMeta(step.phase || "iteration");
      const phasePill = document.createElement("span");
      phasePill.className = `phase-badge ${phaseMeta.className}`;
      phasePill.textContent = phaseMeta.label;
      badgesEl.appendChild(phasePill);

      const authPill = document.createElement("span");
      const usesAuth = step.use_auth !== false;
      authPill.className = `flow-pill ${usesAuth ? "flow-pill-auth" : "flow-pill-no-auth"}`;
      authPill.textContent = usesAuth ? "Auth" : "No Auth";
      badgesEl.appendChild(authPill);

      const policyPill = document.createElement("span");
      policyPill.className = "flow-pill";
      policyPill.textContent = step.on_failure === "continue" ? "continue" : "abort";
      badgesEl.appendChild(policyPill);

      const lastTest = state.stepTestReports?.[step.id];
      if (lastTest && Array.isArray(lastTest.events) && lastTest.events.length > 0) {
        const lastEv = lastTest.events[lastTest.events.length - 1];
        const testPill = document.createElement("span");
        const isPass = lastEv.status === "passed";
        const isBlocked = lastEv.status === "blocked" || lastEv.status === "skipped";
        testPill.className = `flow-pill mono ${isPass ? "flow-pill-out" : "flow-pill-err"}`;
        testPill.textContent = isPass
          ? `Test ${lastEv.status_code ?? "OK"}`
          : isBlocked
            ? "Test BLOCKED"
            : `Test ${lastEv.status_code ?? "FAIL"}`;
        badgesEl.appendChild(testPill);
      }

      for (const v of flow.consumes.slice(0, 3)) {
        const pill = document.createElement("span");
        const isErr = flow.unresolved.includes(v);
        pill.className = `flow-pill mono ${isErr ? "flow-pill-err" : "flow-pill-in"}`;
        pill.textContent = isErr ? `missing: ${v}` : `in: ${v}`;
        badgesEl.appendChild(pill);
      }
      for (const v of flow.produces.slice(0, 3)) {
        const pill = document.createElement("span");
        pill.className = "flow-pill mono flow-pill-out";
        pill.textContent = `out: ${v}`;
        badgesEl.appendChild(pill);
      }
    }

    if (upBtn) upBtn.disabled = idx === 0;
    if (downBtn) downBtn.disabled = idx === total - 1;
    if (connEl) {
      if (idx === total - 1) {
        connEl.hidden = true;
      } else {
        connEl.hidden = false;
        const think = (step.think_time || "").trim();
        connEl.textContent = think && think !== "0ms" && think !== "0s" ? `↓ think ${think}` : "↓";
      }
    }
  }

  function createPipelineItemNode(step) {
    const li = document.createElement("li");
    li.className = "pipeline-item";
    li.dataset.stepId = step.id;

    const card = document.createElement("div");
    card.className = "pipeline-card";
    card.tabIndex = 0;

    const top = document.createElement("div");
    top.className = "pipeline-card-top";

    const cluster = document.createElement("div");
    cluster.className = "pipeline-title-cluster";
    const orderBadge = document.createElement("span");
    orderBadge.className = "pipeline-order-badge mono";
    const methodBadge = document.createElement("span");
    methodBadge.className = "method-pill pipeline-method";
    const nameEl = document.createElement("span");
    nameEl.className = "pipeline-step-name";
    cluster.append(orderBadge, methodBadge, nameEl);

    const enableCb = document.createElement("input");
    enableCb.type = "checkbox";
    enableCb.className = "pipeline-enable-cb";
    enableCb.addEventListener("click", (e) => e.stopPropagation());
    enableCb.addEventListener("change", () => {
      const list = findStepContainer(li.dataset.stepId);
      const target = list?.find((s) => s.id === li.dataset.stepId);
      if (!target) return;
      target.enabled = enableCb.checked;
      markFormDirty(true);
      renderPipelineCards();
      renderSingleSetupSteps();
      renderStepEditor();
      renderSidebarSequenceSummary();
    });
    top.append(cluster, enableCb);

    const targetEl = document.createElement("div");
    targetEl.className = "pipeline-target mono";

    const badgesEl = document.createElement("div");
    badgesEl.className = "pipeline-badges-row";

    const ctrlRow = document.createElement("div");
    ctrlRow.className = "pipeline-controls-row";
    const moveGroup = document.createElement("div");
    moveGroup.className = "pipeline-btn-group";

    const upBtn = document.createElement("button");
    upBtn.type = "button";
    upBtn.className = "btn btn-secondary btn-sm";
    upBtn.dataset.action = "up";
    upBtn.textContent = "↑";
    upBtn.title = "Move step up";
    upBtn.setAttribute("aria-label", "Move step up");
    upBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const list = findStepContainer(li.dataset.stepId);
      if (!list) return;
      const curIdx = list.findIndex((s) => s.id === li.dataset.stepId);
      if (curIdx > 0) moveStepInList(list, li.parentElement, curIdx, -1, upBtn);
    });

    const downBtn = document.createElement("button");
    downBtn.type = "button";
    downBtn.className = "btn btn-secondary btn-sm";
    downBtn.dataset.action = "down";
    downBtn.textContent = "↓";
    downBtn.title = "Move step down";
    downBtn.setAttribute("aria-label", "Move step down");
    downBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const list = findStepContainer(li.dataset.stepId);
      if (!list) return;
      const curIdx = list.findIndex((s) => s.id === li.dataset.stepId);
      if (curIdx >= 0 && curIdx + 1 < list.length) moveStepInList(list, li.parentElement, curIdx, 1, downBtn);
    });
    moveGroup.append(upBtn, downBtn);

    const actGroup = document.createElement("div");
    actGroup.className = "pipeline-btn-group";

    const testBtn = document.createElement("button");
    testBtn.type = "button";
    testBtn.className = "btn btn-secondary btn-sm";
    testBtn.dataset.action = "test-step";
    testBtn.textContent = "Test";
    testBtn.title = "Run single-event pre-flight test for this step";
    testBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const list = findStepContainer(li.dataset.stepId);
      const target = list?.find((s) => s.id === li.dataset.stepId);
      if (!target) return;
      state.selectedStepId = target.id;
      renderPipelineCards();
      renderStepEditor();
      setStudioTab("edit");
      const includeAuth = els.stepTestIncludeAuth ? els.stepTestIncludeAuth.checked : true;
      runSingleStepTest(target, includeAuth);
    });

    const dupBtn = document.createElement("button");
    dupBtn.type = "button";
    dupBtn.className = "btn btn-secondary btn-sm";
    dupBtn.textContent = "Dup";
    dupBtn.title = "Duplicate step";
    dupBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const list = findStepContainer(li.dataset.stepId);
      if (!list) return;
      const curIdx = list.findIndex((s) => s.id === li.dataset.stepId);
      if (curIdx < 0) return;
      const orig = list[curIdx];
      const copy = JSON.parse(JSON.stringify(orig));
      copy.id = `step_${Date.now().toString(36).slice(-4)}_${Math.random().toString(36).slice(2, 5)}`;
      copy.name = `${orig.name} (Copy)`;
      list.splice(curIdx + 1, 0, copy);
      state.selectedStepId = copy.id;
      markFormDirty(true);
      renderStudioAll();
      renderSingleSetupSteps();
      renderSidebarSequenceSummary();
    });

    const delBtn = document.createElement("button");
    delBtn.type = "button";
    delBtn.className = "btn btn-secondary btn-sm";
    delBtn.textContent = "×";
    delBtn.title = "Remove step";
    delBtn.setAttribute("aria-label", "Remove step");
    delBtn.addEventListener("click", (e) => {
      e.stopPropagation();
      const list = findStepContainer(li.dataset.stepId);
      if (!list) return;
      const curIdx = list.findIndex((s) => s.id === li.dataset.stepId);
      if (curIdx < 0) return;
      list.splice(curIdx, 1);
      if (state.selectedStepId === li.dataset.stepId) {
        const ordered = getAllStepsOrdered();
        state.selectedStepId = ordered[0]?.id || null;
      }
      markFormDirty(true);
      renderStudioAll();
      renderSingleSetupSteps();
      renderSidebarSequenceSummary();
    });
    actGroup.append(testBtn, dupBtn, delBtn);
    ctrlRow.append(moveGroup, actGroup);

    card.append(top, targetEl, badgesEl, ctrlRow);
    card.addEventListener("click", () => {
      state.selectedStepId = li.dataset.stepId;
      renderPipelineCards();
      renderStepEditor();
      setStudioTab("edit");
    });
    card.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === " ") {
        e.preventDefault();
        state.selectedStepId = li.dataset.stepId;
        renderPipelineCards();
        renderStepEditor();
      }
    });

    const conn = document.createElement("div");
    conn.className = "pipeline-connector mono";
    conn.setAttribute("aria-hidden", "true");
    li.append(card, conn);
    return li;
  }

  function moveStepInList(list, listEl, idx, delta, triggerBtn) {
    const nextIdx = idx + delta;
    if (!Array.isArray(list) || nextIdx < 0 || nextIdx >= list.length) return;
    const [moved] = list.splice(idx, 1);
    list.splice(nextIdx, 0, moved);

    const existingById = new Map();
    if (listEl) {
      for (const child of Array.from(listEl.children)) {
        if (child.dataset.stepId) existingById.set(child.dataset.stepId, child);
      }
      const orderedNodes = list.map((s) => existingById.get(s.id)).filter(Boolean);
      if (orderedNodes.length === list.length) {
        reorderDomNodes(listEl, orderedNodes);
      }
    }

    renderPipelineCards();
    renderSingleSetupSteps();
    renderStepEditor();
    renderSidebarSequenceSummary();
    markFormDirty(true);
    if (triggerBtn && document.contains(triggerBtn)) {
      triggerBtn.focus({ preventScroll: true });
    }
    if (els.formLiveAnnouncer) {
      els.formLiveAnnouncer.textContent = `Moved step ${moved.name || moved.id} to position ${nextIdx + 1} of ${list.length}.`;
    }
  }

  function renderPipelineListInto(listEl, steps, flowMap) {
    if (!listEl) return;
    const existingMap = new Map();
    for (const child of Array.from(listEl.children)) {
      existingMap.set(child.dataset.stepId, child);
    }

    const targetIds = new Set(steps.map((s) => s.id));
    for (const [id, node] of existingMap.entries()) {
      if (!targetIds.has(id)) {
        node.remove();
        existingMap.delete(id);
      }
    }

    const orderedNodes = steps.map((step) => existingMap.get(step.id) || createPipelineItemNode(step));
    orderedNodes.forEach((node, idx) => {
      if (!node.parentElement) {
        listEl.appendChild(node);
      }
      const step = steps[idx];
      const flow = flowMap.get(step.id) || { consumes: [], produces: [], unresolved: [] };
      updatePipelineCardInPlace(node, step, idx, steps.length, flow);
    });
  }

  function renderPipelineCards() {
    const flowMap = computeLocalStepDataflow();
    const setupSteps = state.setupSteps || [];
    const iterSteps = state.scenario.steps || [];

    if (els.studioSetupPipelineCount) {
      const enabledSetup = setupSteps.filter((s) => s.enabled !== false).length;
      els.studioSetupPipelineCount.textContent = `${enabledSetup}/${setupSteps.length} setup`;
    }
    renderPipelineListInto(els.studioSetupPipelineList, setupSteps, flowMap);

    const enabledIter = iterSteps.filter((s) => s.enabled !== false).length;
    if (els.studioPipelineCount) {
      els.studioPipelineCount.textContent = `${enabledIter}/${iterSteps.length} enabled`;
    }
    if (els.navStepCount) {
      els.navStepCount.textContent = String(enabledIter);
      els.navStepCount.hidden = state.configMode !== "sequence";
    }
    renderPipelineListInto(els.stepPipelineList, iterSteps, flowMap);
  }

  function getSelectedStep() {
    return getAllStepsOrdered().find((s) => s.id === state.selectedStepId) || null;
  }

  function insertTextAtCursor(el, text) {
    if (!el) return;
    const start = typeof el.selectionStart === "number" ? el.selectionStart : el.value.length;
    const end = typeof el.selectionEnd === "number" ? el.selectionEnd : el.value.length;
    const before = el.value.slice(0, start);
    const after = el.value.slice(end);
    el.value = `${before}${text}${after}`;
    el.focus();
    const pos = start + text.length;
    if (typeof el.setSelectionRange === "function") {
      el.setSelectionRange(pos, pos);
    }
    el.dispatchEvent(new Event("input", { bubbles: true }));
  }

  function renderVarChips() {
    if (!els.stepVarChips) return;
    els.stepVarChips.replaceChildren();
    const label = document.createElement("span");
    label.className = "var-chip-label";
    label.textContent = "Insert {{var}}:";
    els.stepVarChips.appendChild(label);

    const step = getSelectedStep();
    const orderedSteps = getAllStepsOrdered();
    const stepIdx = step ? orderedSteps.indexOf(step) : -1;
    const available = [];
    const seen = new Set();
    const addVar = (name, sourceTag) => {
      const trimmed = String(name || "").trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      available.push({ name: trimmed, sourceTag });
    };

    if (state.auth?.enabled) {
      addVar(state.auth.variable_name || "access_token", "auth");
    }
    for (const v of state.scenario.initial_variables || []) {
      addVar(v.name, "init");
    }
    for (let i = 0; i < stepIdx; i += 1) {
      const prev = orderedSteps[i];
      if (prev.enabled === false) continue;
      for (const ex of prev.extractors || []) {
        addVar(ex.name, prev.phase === "run_setup" ? "run_setup" : prev.phase === "vu_setup" ? "vu_setup" : `#${i + 1}`);
      }
    }
    addVar("__vu_id", "built-in");
    addVar("__iteration", "built-in");
    addVar("__timestamp_ms", "built-in");

    for (const item of available) {
      const btn = document.createElement("button");
      btn.type = "button";
      btn.className = "var-chip-btn";
      btn.textContent = `{{${item.name}}}`;
      btn.title = `Insert {{${item.name}}} (${item.sourceTag})`;
      btn.addEventListener("click", () => {
        const target =
          lastFocusedStepInput && document.contains(lastFocusedStepInput)
            ? lastFocusedStepInput
            : els.stepUrlInput;
        insertTextAtCursor(target, `{{${item.name}}}`);
      });
      els.stepVarChips.appendChild(btn);
    }
  }

  function renderStudioDefaultHeaders() {
    if (!els.studioDefaultHeadersList) return;
    els.studioDefaultHeadersList.replaceChildren();
    const list = state.scenario.default_headers || [];
    if (list.length > 0) {
      els.studioDefaultHeadersList.appendChild(
        createRepeatRowHeader("repeat-row-header-headers", ["", "Name", "Value", ""])
      );
    }
    list.forEach((entry, idx) => {
      const row = document.createElement("div");
      row.className = "header-row";
      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = entry.enabled !== false;
      cb.addEventListener("change", () => {
        entry.enabled = cb.checked;
        markFormDirty(true);
        renderInheritedHeaders();
      });

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input mono";
      nameIn.placeholder = "Header-Name";
      nameIn.value = entry.name || "";

      const valIn = document.createElement("input");
      valIn.className = "control-input mono";
      valIn.placeholder = "Value";
      valIn.value = entry.value || "";

      const revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn btn-secondary btn-sm";
      const syncSensitive = () => {
        const sens = isSensitiveHeaderName(nameIn.value);
        valIn.type = sens && !entry._revealed ? "password" : "text";
        revBtn.hidden = !sens;
        revBtn.textContent = entry._revealed ? "Hide" : "Show";
      };
      revBtn.addEventListener("click", () => {
        entry._revealed = !entry._revealed;
        syncSensitive();
      });

      nameIn.addEventListener("input", () => {
        entry.name = nameIn.value;
        syncSensitive();
        syncAuthConflictBanners();
        markFormDirty(true);
        renderInheritedHeaders();
      });
      valIn.addEventListener("input", () => {
        entry.value = valIn.value;
        markFormDirty(true);
        renderPipelineCards();
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.addEventListener("click", () => {
        list.splice(idx, 1);
        markFormDirty(true);
        renderStudioDefaultHeaders();
        renderInheritedHeaders();
        renderPipelineCards();
        syncAuthConflictBanners();
      });

      syncSensitive();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revBtn, delBtn);
      row.append(cb, nameIn, valIn, actions);
      els.studioDefaultHeadersList.appendChild(row);
    });
  }

  function renderStudioInitialVars() {
    if (!els.studioInitVarsList) return;
    els.studioInitVarsList.replaceChildren();
    const list = state.scenario.initial_variables || [];
    if (list.length > 0) {
      els.studioInitVarsList.appendChild(
        createRepeatRowHeader("repeat-row-header-init-vars", ["Variable", "Initial Value", "Secret", ""])
      );
    }
    list.forEach((v, idx) => {
      const row = document.createElement("div");
      row.className = "studio-repeat-row init-var-row";

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input mono";
      nameIn.placeholder = "var_name";
      nameIn.value = v.name || "";

      const valIn = document.createElement("input");
      valIn.className = "control-input mono";
      valIn.placeholder = "value";
      valIn.value = v.value || "";

      const sensLbl = document.createElement("label");
      sensLbl.className = "check-toggle-label";
      const sensCb = document.createElement("input");
      sensCb.type = "checkbox";
      sensCb.checked = Boolean(v.sensitive);
      sensLbl.append(sensCb, document.createTextNode("Secret"));

      const revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn btn-secondary btn-sm";
      const syncType = () => {
        valIn.type = v.sensitive && !v._revealed ? "password" : "text";
        revBtn.hidden = !v.sensitive;
        revBtn.textContent = v._revealed ? "Hide" : "Show";
      };
      revBtn.addEventListener("click", () => {
        v._revealed = !v._revealed;
        syncType();
      });

      nameIn.addEventListener("input", () => {
        v.name = nameIn.value;
        markFormDirty(true);
        renderVarChips();
        renderPipelineCards();
      });
      valIn.addEventListener("input", () => {
        v.value = valIn.value;
        markFormDirty(true);
      });
      sensCb.addEventListener("change", () => {
        v.sensitive = sensCb.checked;
        syncType();
        markFormDirty(true);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.addEventListener("click", () => {
        list.splice(idx, 1);
        markFormDirty(true);
        renderStudioInitialVars();
        renderVarChips();
        renderPipelineCards();
      });

      syncType();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revBtn, delBtn);
      row.append(nameIn, valIn, sensLbl, actions);
      els.studioInitVarsList.appendChild(row);
    });
  }

  function renderStepHeaders(step) {
    if (!els.stepHeadersList) return;
    els.stepHeadersList.replaceChildren();
    if (step.headers.length > 0) {
      els.stepHeadersList.appendChild(
        createRepeatRowHeader("repeat-row-header-headers", ["", "Name", "Value", ""])
      );
    }
    step.headers.forEach((entry, idx) => {
      const row = document.createElement("div");
      row.className = "header-row";

      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = entry.enabled !== false;
      cb.addEventListener("change", () => {
        entry.enabled = cb.checked;
        markFormDirty(true);
        renderInheritedHeaders();
        renderPipelineCards();
      });

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input mono";
      nameIn.placeholder = "Header-Name";
      nameIn.value = entry.name || "";

      const valIn = document.createElement("input");
      valIn.className = "control-input mono";
      valIn.placeholder = "Bearer {{auth_token}}";
      valIn.value = entry.value || "";
      valIn.addEventListener("focus", () => {
        lastFocusedStepInput = valIn;
      });

      const revBtn = document.createElement("button");
      revBtn.type = "button";
      revBtn.className = "btn btn-secondary btn-sm";
      const syncSensitive = () => {
        const sens = isSensitiveHeaderName(nameIn.value);
        valIn.type = sens && !entry._revealed ? "password" : "text";
        revBtn.hidden = !sens;
        revBtn.textContent = entry._revealed ? "Hide" : "Show";
      };
      revBtn.addEventListener("click", () => {
        entry._revealed = !entry._revealed;
        syncSensitive();
      });

      nameIn.addEventListener("input", () => {
        entry.name = nameIn.value;
        syncSensitive();
        syncAuthConflictBanners();
        markFormDirty(true);
        renderInheritedHeaders();
      });
      valIn.addEventListener("input", () => {
        entry.value = valIn.value;
        markFormDirty(true);
        renderPipelineCards();
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.addEventListener("click", () => {
        step.headers.splice(idx, 1);
        markFormDirty(true);
        renderStepHeaders(step);
        renderInheritedHeaders();
        renderPipelineCards();
        syncAuthConflictBanners();
      });

      syncSensitive();
      const actions = document.createElement("div");
      actions.className = "repeat-row-actions";
      actions.append(revBtn, delBtn);
      row.append(cb, nameIn, valIn, actions);
      els.stepHeadersList.appendChild(row);
    });
  }

  function renderInheritedHeaders() {
    if (!els.stepInheritedHeadersDetails || !els.stepInheritedHeadersList) return;
    const step = getSelectedStep();
    const defaults = (state.scenario.default_headers || []).filter(
      (h) => h.enabled !== false && h.name.trim().length > 0
    );
    if (!step || defaults.length === 0) {
      els.stepInheritedHeadersDetails.hidden = true;
      els.stepInheritedHeadersList.replaceChildren();
      return;
    }

    const stepOverrides = new Set(
      (step.headers || [])
        .filter((h) => h.enabled !== false && h.name.trim().length > 0)
        .map((h) => h.name.trim().toLowerCase())
    );
    els.stepInheritedHeadersList.replaceChildren();
    for (const h of defaults) {
      const p = document.createElement("div");
      p.className = "panel-subtitle mono";
      const overridden = stepOverrides.has(h.name.trim().toLowerCase());
      const valDisplay = isSensitiveHeaderName(h.name) ? "[REDACTED]" : h.value;
      p.textContent = `${h.name}: ${valDisplay}${overridden ? " (overridden by step)" : ""}`;
      els.stepInheritedHeadersList.appendChild(p);
    }
    els.stepInheritedHeadersDetails.hidden = false;
  }

  function setStepBodyMode(mode) {
    const normalized = mode === "raw" || mode === "file" ? mode : "none";
    const step = getSelectedStep();
    if (step) step.body_mode = normalized;
    for (const tab of els.stepBodyTabs) {
      const selected = tab.dataset.stepBodyMode === normalized;
      tab.setAttribute("aria-selected", selected ? "true" : "false");
      tab.tabIndex = selected ? 0 : -1;
      tab.toggleAttribute("focusgroupstart", selected);
    }
    for (const [k, panel] of Object.entries(els.stepBodyPanels)) {
      if (panel) panel.hidden = k !== normalized;
    }
    updateStepBodyByteCount();
  }

  function updateStepBodyByteCount() {
    if (!els.stepBodyRawBytes || !els.stepBodyRawInput) return;
    const bytes = new TextEncoder().encode(els.stepBodyRawInput.value || "").length;
    els.stepBodyRawBytes.textContent = formatBytes(bytes);
  }

  function useExtractorInNextStep(currentStep, extractor) {
    const varName = (extractor?.name || "").trim();
    if (!varName) {
      showBanner("Enter a variable name before wiring it to the next step.", true);
      return;
    }
    const ordered = getAllStepsOrdered();
    const curIdx = ordered.indexOf(currentStep);
    let nextStep = null;
    for (let i = curIdx + 1; i < ordered.length; i += 1) {
      if (ordered[i].enabled !== false) {
        nextStep = ordered[i];
        break;
      }
    }
    if (!nextStep) {
      nextStep = createDefaultStep(state.scenario.steps.length, "iteration");
      state.scenario.steps.push(nextStep);
    }
    const placeholder = `{{${varName}}}`;
    if (!String(nextStep.url || "").includes(placeholder)) {
      const base = String(nextStep.url || "").trim();
      nextStep.url = base ? `${base.replace(/\/+$/, "")}/${placeholder}` : `/${placeholder}`;
    }
    state.selectedStepId = nextStep.id;
    markFormDirty(true);
    renderStudioAll();
    setStudioTab("edit");
    setStepSubTab("req");
    els.stepUrlInput?.focus();
    announceStatus(`Inserted ${placeholder} into ${nextStep.name || nextStep.id}.`);
  }

  function renderStepExtractors(step) {
    if (!els.stepExtractorsList) return;
    els.stepExtractorsList.replaceChildren();
    step.extractors.forEach((ex, idx) => {
      const card = document.createElement("div");
      card.className = "extractor-card";

      const row = document.createElement("div");
      row.className = "extractor-main-row";

      const nameIn = document.createElement("input");
      nameIn.type = "text";
      nameIn.className = "control-input mono";
      nameIn.placeholder = "var_name";
      nameIn.value = ex.name || "";

      const typeSel = document.createElement("select");
      typeSel.className = "control-input";
      for (const [val, label] of [
        ["json_path", "JSON Body"],
        ["header", "Resp Header"],
        ["cookie", "Set-Cookie"],
        ["status_code", "Status Code"],
        ["regex", "Regex Capture"],
        ["json_list", "JSON List / Array"],
      ]) {
        const opt = document.createElement("option");
        opt.value = val;
        opt.textContent = label;
        typeSel.appendChild(opt);
      }
      typeSel.value = ex.source?.type || "json_path";

      const keyIn = document.createElement("input");
      keyIn.type = "text";
      keyIn.className = "control-input mono";

      const extraGrid = document.createElement("div");
      extraGrid.className = "extractor-extra-grid";

      const syncSourceInputs = () => {
        const t = typeSel.value;
        keyIn.hidden = t === "status_code";
        keyIn.placeholder =
          t === "json_path"
            ? "$.data.id"
            : t === "header"
              ? "location"
              : t === "cookie"
                ? "session_id"
                : t === "regex"
                  ? "ord_([A-Za-z0-9]+)"
                  : "$.data.items[*].id";
        keyIn.value =
          t === "json_path" || t === "json_list"
            ? ex.source?.path || ""
            : t === "header" || t === "cookie"
              ? ex.source?.name || ""
              : t === "regex"
                ? ex.source?.pattern || ""
                : "";

        extraGrid.replaceChildren();
        if (t === "regex") {
          const targetSel = document.createElement("select");
          targetSel.className = "control-input";
          for (const [tv, tl] of [
            ["body", "Target: Body"],
            ["header", "Target: Header"],
            ["json_path", "Target: JSON Path"],
          ]) {
            const opt = document.createElement("option");
            opt.value = tv;
            opt.textContent = tl;
            targetSel.appendChild(opt);
          }
          const rt = ex.source?.target?.type || "body";
          targetSel.value = rt;

          const targetKeyIn = document.createElement("input");
          targetKeyIn.type = "text";
          targetKeyIn.className = "control-input mono";
          targetKeyIn.hidden = rt === "body";
          targetKeyIn.placeholder = rt === "header" ? "location" : "$.links.self";
          targetKeyIn.value = rt === "header" ? ex.source?.target?.name || "" : ex.source?.target?.path || "";

          const groupIn = document.createElement("input");
          groupIn.type = "number";
          groupIn.min = "0";
          groupIn.step = "1";
          groupIn.className = "control-input mono";
          groupIn.title = "Capture group index";
          groupIn.value = String(ex.source?.group ?? 1);

          targetSel.addEventListener("change", () => {
            const nrt = targetSel.value;
            if (nrt === "header") ex.source.target = { type: "header", name: "location" };
            else if (nrt === "json_path") ex.source.target = { type: "json_path", path: "$.data" };
            else ex.source.target = { type: "body" };
            markFormDirty(true);
            syncSourceInputs();
          });
          targetKeyIn.addEventListener("input", () => {
            if (ex.source.target?.type === "header") ex.source.target.name = targetKeyIn.value;
            else if (ex.source.target?.type === "json_path") ex.source.target.path = targetKeyIn.value;
            markFormDirty(true);
          });
          groupIn.addEventListener("input", () => {
            ex.source.group = Math.max(0, Number(groupIn.value || 1));
            markFormDirty(true);
          });
          extraGrid.append(targetSel, targetKeyIn, groupIn);
        } else if (t === "json_list") {
          const selMode = document.createElement("select");
          selMode.className = "control-input";
          for (const [sv, sl] of [
            ["first", "Select: First"],
            ["index", "Select: Index"],
            ["by_vu_id", "Select: By VU ID"],
            ["round_robin", "Select: Round Robin"],
            ["random", "Select: Random"],
          ]) {
            const opt = document.createElement("option");
            opt.value = sv;
            opt.textContent = sl;
            selMode.appendChild(opt);
          }
          const curSelType = ex.source?.select?.type || "first";
          selMode.value = curSelType;

          const idxIn = document.createElement("input");
          idxIn.type = "number";
          idxIn.min = "0";
          idxIn.step = "1";
          idxIn.className = "control-input mono";
          idxIn.placeholder = "0";
          idxIn.hidden = curSelType !== "index";
          idxIn.value = String(ex.source?.select?.index ?? 0);

          selMode.addEventListener("change", () => {
            const nv = selMode.value;
            if (nv === "index") ex.source.select = { type: "index", index: Number(idxIn.value || 0) };
            else ex.source.select = { type: nv };
            idxIn.hidden = nv !== "index";
            markFormDirty(true);
          });
          idxIn.addEventListener("input", () => {
            ex.source.select = { type: "index", index: Math.max(0, Number(idxIn.value || 0)) };
            markFormDirty(true);
          });
          extraGrid.append(selMode, idxIn);
        }

        const fallbackIn = document.createElement("input");
        fallbackIn.type = "text";
        fallbackIn.className = "control-input mono";
        fallbackIn.placeholder = "Fallback value (optional)";
        fallbackIn.value = ex.fallback || "";
        fallbackIn.addEventListener("input", () => {
          ex.fallback = fallbackIn.value;
          markFormDirty(true);
        });
        extraGrid.appendChild(fallbackIn);
      };

      const reqLbl = document.createElement("label");
      reqLbl.className = "check-toggle-label";
      const reqCb = document.createElement("input");
      reqCb.type = "checkbox";
      reqCb.checked = ex.required !== false;
      reqLbl.append(reqCb, document.createTextNode("Required"));

      const sensLbl = document.createElement("label");
      sensLbl.className = "check-toggle-label";
      const sensCb = document.createElement("input");
      sensCb.type = "checkbox";
      sensCb.checked = Boolean(ex.sensitive);
      sensLbl.append(sensCb, document.createTextNode("Secret"));

      nameIn.addEventListener("input", () => {
        ex.name = nameIn.value;
        if (isSensitiveHeaderName(ex.name) || ex.name.toLowerCase().includes("jwt") || ex.name.toLowerCase().includes("session")) {
          ex.sensitive = true;
          sensCb.checked = true;
        }
        markFormDirty(true);
        renderPipelineCards();
        renderVarChips();
      });

      typeSel.addEventListener("change", () => {
        const t = typeSel.value;
        if (t === "json_path") ex.source = { type: "json_path", path: "$.data" };
        else if (t === "header") ex.source = { type: "header", name: "location" };
        else if (t === "cookie") ex.source = { type: "cookie", name: "session_id" };
        else if (t === "regex") {
          ex.source = { type: "regex", target: { type: "body" }, pattern: "([A-Za-z0-9_-]+)", group: 1 };
        } else if (t === "json_list") {
          ex.source = { type: "json_list", path: "$.data.items[*].id", select: { type: "by_vu_id" } };
        } else ex.source = { type: "status_code" };
        syncSourceInputs();
        markFormDirty(true);
      });

      keyIn.addEventListener("input", () => {
        const t = typeSel.value;
        if (t === "json_path") ex.source = { type: "json_path", path: keyIn.value };
        else if (t === "header") ex.source = { type: "header", name: keyIn.value };
        else if (t === "cookie") ex.source = { type: "cookie", name: keyIn.value };
        else if (t === "regex") ex.source.pattern = keyIn.value;
        else if (t === "json_list") ex.source.path = keyIn.value;
        markFormDirty(true);
      });

      reqCb.addEventListener("change", () => {
        ex.required = reqCb.checked;
        markFormDirty(true);
      });
      sensCb.addEventListener("change", () => {
        ex.sensitive = sensCb.checked;
        markFormDirty(true);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.setAttribute("aria-label", `Remove extractor ${idx + 1}`);
      delBtn.addEventListener("click", () => {
        step.extractors.splice(idx, 1);
        markFormDirty(true);
        renderStepExtractors(step);
        renderPipelineCards();
        renderVarChips();
      });

      const subRow = document.createElement("div");
      subRow.className = "extractor-sub-row";

      const actionsRow = document.createElement("div");
      actionsRow.className = "extractor-actions-row";
      const nextBtn = document.createElement("button");
      nextBtn.type = "button";
      nextBtn.className = "btn btn-secondary btn-sm use-next-step-btn";
      nextBtn.textContent = "Use in Next Step →";
      nextBtn.addEventListener("click", () => useExtractorInNextStep(step, ex));
      actionsRow.appendChild(nextBtn);

      syncSourceInputs();
      row.append(nameIn, typeSel, keyIn, reqLbl, sensLbl, delBtn);
      subRow.append(extraGrid, actionsRow);
      card.append(row, subRow);
      els.stepExtractorsList.appendChild(card);
    });
  }

  function renderStepJsonChecks(step) {
    if (!els.stepJsonChecksList) return;
    els.stepJsonChecksList.replaceChildren();
    const checks = step.assertions?.json_checks || [];
    if (checks.length > 0) {
      els.stepJsonChecksList.appendChild(
        createRepeatRowHeader("repeat-row-header-json-checks", ["JSON Path", "Check", "Expected Value", ""])
      );
    }
    checks.forEach((chk, idx) => {
      const row = document.createElement("div");
      row.className = "studio-repeat-row json-check-row";

      const pathIn = document.createElement("input");
      pathIn.type = "text";
      pathIn.className = "control-input mono";
      pathIn.placeholder = "$.order.status";
      pathIn.value = chk.path || "";

      const opSel = document.createElement("select");
      opSel.className = "control-input";
      for (const [val, label] of [
        ["exists", "Exists"],
        ["equals", "Equals"],
      ]) {
        const opt = document.createElement("option");
        opt.value = val;
        opt.textContent = label;
        opSel.appendChild(opt);
      }
      opSel.value = chk.op || "exists";

      const expIn = document.createElement("input");
      expIn.type = "text";
      expIn.className = "control-input mono";
      expIn.placeholder = "confirmed";
      expIn.value = chk.expected_raw !== undefined ? chk.expected_raw : formatExpectedJsonValue(chk.expected);
      expIn.hidden = opSel.value !== "equals";

      pathIn.addEventListener("input", () => {
        chk.path = pathIn.value;
        markFormDirty(true);
      });
      opSel.addEventListener("change", () => {
        chk.op = opSel.value;
        expIn.hidden = opSel.value !== "equals";
        markFormDirty(true);
      });
      expIn.addEventListener("input", () => {
        chk.expected_raw = expIn.value;
        markFormDirty(true);
      });

      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.className = "btn btn-secondary btn-sm";
      delBtn.textContent = "×";
      delBtn.addEventListener("click", () => {
        checks.splice(idx, 1);
        markFormDirty(true);
        renderStepJsonChecks(step);
      });

      row.append(pathIn, opSel, expIn, delBtn);
      els.stepJsonChecksList.appendChild(row);
    });
  }

  function syncStepStatusFields(step) {
    const mode = step.assertions?.status?.type || "any_2xx";
    if (els.stepStatusMode) els.stepStatusMode.value = mode;
    if (els.stepStatusExactWrap) els.stepStatusExactWrap.hidden = mode !== "exact";
    if (els.stepStatusRangeWrap) els.stepStatusRangeWrap.hidden = mode !== "range";
    if (mode === "exact" && els.stepStatusExact) {
      els.stepStatusExact.value = (step.assertions.status.codes || [200]).join(", ");
    } else if (mode === "range" && els.stepStatusMin && els.stepStatusMax) {
      els.stepStatusMin.value = String(step.assertions.status.min || 200);
      els.stepStatusMax.value = String(step.assertions.status.max || 299);
    }
  }

  function renderStepEditor() {
    const step = getSelectedStep();
    if (!step) {
      if (els.stepEditorEmpty) els.stepEditorEmpty.hidden = false;
      if (els.stepEditorForm) els.stepEditorForm.hidden = true;
      return;
    }
    if (els.stepEditorEmpty) els.stepEditorEmpty.hidden = true;
    if (els.stepEditorForm) els.stepEditorForm.hidden = false;

    if (els.stepNameInput) els.stepNameInput.value = step.name || "";
    if (els.stepMethodSelect) els.stepMethodSelect.value = step.method || "GET";
    if (els.stepPhaseSelect) els.stepPhaseSelect.value = step.phase || "iteration";
    if (els.stepUseAuthCheckbox) els.stepUseAuthCheckbox.checked = step.use_auth !== false;
    if (els.stepEnabledCheckbox) els.stepEnabledCheckbox.checked = step.enabled !== false;
    if (els.stepUrlInput) els.stepUrlInput.value = step.url || "";
    if (els.stepBodyRawInput) els.stepBodyRawInput.value = step.body || "";
    if (els.stepBodyFileInput) els.stepBodyFileInput.value = step.body_file || "";
    if (els.stepOnFailure) els.stepOnFailure.value = step.on_failure || "abort_iteration";
    if (els.stepThinkTime) els.stepThinkTime.value = step.think_time || "";
    if (els.stepTimeoutOverride) els.stepTimeoutOverride.value = step.timeout || "";

    setStepBodyMode(step.body_mode || "none");
    renderVarChips();
    renderStepHeaders(step);
    renderInheritedHeaders();
    renderStepExtractors(step);
    syncStepStatusFields(step);
    renderStepJsonChecks(step);
    renderSelectedStepTestResult();
  }

  function renderStudioAll() {
    if (els.studioSeqName) els.studioSeqName.value = state.scenario.name || "";
    if (els.studioBaseUrl) els.studioBaseUrl.value = state.scenario.base_url || "";
    renderStudioDefaultHeaders();
    renderStudioInitialVars();
    renderPipelineCards();
    renderStepEditor();
    renderReviewPanel();
    renderDryRunTraces();
    renderPreflightAsyncResults();
    syncStudioTopbarSummary();
  }

  function setStudioTab(tabKey) {
    const key = tabKey === "review" ? "review" : "edit";
    state.studioTab = key;
    for (const tab of els.studioTabs) {
      const selected = tab.dataset.studioTab === key;
      tab.setAttribute("aria-selected", selected ? "true" : "false");
      tab.tabIndex = selected ? 0 : -1;
      tab.toggleAttribute("focusgroupstart", selected);
    }
    for (const [k, panel] of Object.entries(els.studioPanels)) {
      if (panel) panel.hidden = k !== key;
    }
    if (key === "review") {
      runSequenceValidation(false);
    }
  }

  function setStepSubTab(subKey) {
    const key = subKey === "extract" || subKey === "flow" ? subKey : "req";
    state.stepSubTab = key;
    for (const tab of els.stepSubTabs) {
      const selected = tab.dataset.stepSubtab === key;
      tab.setAttribute("aria-selected", selected ? "true" : "false");
      tab.tabIndex = selected ? 0 : -1;
      tab.toggleAttribute("focusgroupstart", selected);
    }
    for (const [k, panel] of Object.entries(els.stepSubPanels)) {
      if (panel) panel.hidden = k !== key;
    }
  }

  function bindTabGroup(tablistEl, tabs, getKey, onSelect) {
    if (!tablistEl || tabs.length === 0) return;
    tabs.forEach((tab, idx) => {
      tab.addEventListener("click", () => onSelect(getKey(tab)));
      tab.addEventListener("keydown", (event) => {
        if ("focusGroup" in HTMLElement.prototype) return;
        let nextIdx = null;
        if (event.key === "ArrowRight") nextIdx = (idx + 1) % tabs.length;
        else if (event.key === "ArrowLeft") nextIdx = (idx - 1 + tabs.length) % tabs.length;
        else if (event.key === "Home") nextIdx = 0;
        else if (event.key === "End") nextIdx = tabs.length - 1;
        if (nextIdx !== null) {
          event.preventDefault();
          const target = tabs[nextIdx];
          target.focus();
          onSelect(getKey(target));
        }
      });
    });
  }

  function renderReviewPanel() {
    const rev = state.studioReview;
    if (els.studioReviewStatusPill) {
      els.studioReviewStatusPill.className = "badge";
      if (!rev) {
        els.studioReviewStatusPill.textContent = "Not Validated";
        els.studioReviewStatusPill.classList.add("badge-idle");
      } else if (rev.valid) {
        els.studioReviewStatusPill.textContent = `Valid (${rev.enabled_step_count} steps)`;
        els.studioReviewStatusPill.classList.add("badge-running");
      } else {
        els.studioReviewStatusPill.textContent = `${rev.errors.length} Error(s)`;
        els.studioReviewStatusPill.classList.add("badge-failed");
      }
    }

    if (els.studioReviewAlerts) {
      els.studioReviewAlerts.replaceChildren();
      if (rev) {
        for (const err of rev.errors || []) {
          const box = document.createElement("div");
          box.className = "notice-banner notice-error";
          box.textContent = err;
          els.studioReviewAlerts.appendChild(box);
        }
        for (const warn of rev.warnings || []) {
          const box = document.createElement("div");
          box.className = "notice-banner";
          if (String(warn).includes("Redundant Authorization header")) {
            box.classList.add("review-alert-with-action");
            const span = document.createElement("span");
            span.textContent = warn;
            const fixBtn = document.createElement("button");
            fixBtn.type = "button";
            fixBtn.className = "btn btn-secondary btn-sm";
            fixBtn.textContent = "Remove redundant Authorization header";
            fixBtn.addEventListener("click", removeRedundantAuthorizationHeaders);
            box.append(span, fixBtn);
          } else {
            box.textContent = warn;
          }
          els.studioReviewAlerts.appendChild(box);
        }
      }
    }

    if (els.studioReviewTableBody) {
      els.studioReviewTableBody.replaceChildren();
      if (!rev || !Array.isArray(rev.steps) || rev.steps.length === 0) {
        const tr = document.createElement("tr");
        const th = document.createElement("th");
        th.scope = "row";
        th.textContent = "--";
        const td = document.createElement("td");
        td.textContent = "Click Validate or Refresh Review";
        tr.append(th, td);
        for (let i = 0; i < 5; i += 1) {
          const empty = document.createElement("td");
          empty.textContent = "--";
          tr.appendChild(empty);
        }
        els.studioReviewTableBody.appendChild(tr);
      } else {
        for (const step of rev.steps) {
          const tr = document.createElement("tr");
          const th = document.createElement("th");
          th.scope = "row";
          const pm = phaseDisplayMeta(step.phase || "iteration");
          const pBadge = document.createElement("span");
          pBadge.className = `phase-badge ${pm.className}`;
          pBadge.textContent = pm.label;
          const nameTxt = document.createTextNode(
            ` ${step.enabled ? step.name : `${step.name} [disabled]`}${step.use_auth === false ? " (No Auth)" : ""}`
          );
          th.append(pBadge, nameTxt);

          const tdIdx = document.createElement("td");
          tdIdx.className = "mono";
          tdIdx.textContent = `#${step.order_number}`;

          const tdTarget = document.createElement("td");
          tdTarget.className = "mono";
          tdTarget.textContent = `${step.method} ${step.target_preview}`;

          const tdConsumes = document.createElement("td");
          tdConsumes.className = "mono";
          tdConsumes.textContent = step.consumes.length ? step.consumes.join(", ") : "-";

          const tdProduces = document.createElement("td");
          tdProduces.className = "mono";
          tdProduces.textContent = step.produces.length ? step.produces.join(", ") : "-";

          const tdExpects = document.createElement("td");
          tdExpects.textContent = step.assertions_summary;

          const tdFail = document.createElement("td");
          tdFail.className = "mono";
          tdFail.textContent = step.on_failure === "continue" ? "continue" : "abort";

          tr.append(th, tdIdx, tdTarget, tdConsumes, tdProduces, tdExpects, tdFail);
          els.studioReviewTableBody.appendChild(tr);
        }
      }
    }
  }

  async function runSequenceValidation(showBannerOnOk) {
    const cfg = readFormConfig();
    try {
      const resp = await apiFetch("/api/runs/validate", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(cfg),
      });
      const data = await resp.json();
      state.studioReview = data.review || {
        valid: data.valid,
        enabled_step_count: 0,
        steps: [],
        warnings: data.warnings || [],
        errors: Object.values(data.field_errors || {}),
      };
      if (els.studioCliPreview && data.cli_command) {
        els.studioCliPreview.textContent = data.cli_command;
        els.studioCliPreview.hidden = false;
      }
      renderReviewPanel();
      renderSidebarSequenceSummary();

      if (els.studioValidationBanner) {
        if (!data.valid) {
          if (
            els.studioBaseUrl &&
            !(data.field_errors && Object.prototype.hasOwnProperty.call(data.field_errors, "scenario.base_url"))
          ) {
            FormValidationController.clearFieldError(els.studioBaseUrl);
          }
          expandStudioTopbarForErrors(data.field_errors);
          const firstErr =
            Object.values(data.field_errors || {})[0] || "Sequence validation failed.";
          els.studioValidationBanner.textContent = firstErr;
          els.studioValidationBanner.className = "notice-banner notice-error";
          els.studioValidationBanner.hidden = false;
        } else if (showBannerOnOk) {
          if (els.studioBaseUrl) {
            FormValidationController.clearFieldError(els.studioBaseUrl);
          }
          els.studioValidationBanner.textContent = `Sequence valid (${state.studioReview.enabled_step_count} steps across ${state.studioReview.unique_hosts || 1} host(s)).`;
          els.studioValidationBanner.className = "notice-banner";
          els.studioValidationBanner.hidden = false;
        } else {
          if (els.studioBaseUrl) {
            FormValidationController.clearFieldError(els.studioBaseUrl);
          }
          els.studioValidationBanner.hidden = true;
        }
      }
      return data;
    } catch (err) {
      if (els.studioValidationBanner) {
        els.studioValidationBanner.textContent = `Validation error: ${err.message}`;
        els.studioValidationBanner.className = "notice-banner notice-error";
        els.studioValidationBanner.hidden = false;
      }
      return null;
    }
  }

  function collectDryRunJsonFields(value, prefix = "$", out = []) {
    if (out.length >= 20 || value === null || value === undefined) return out;
    if (Array.isArray(value)) {
      if (value.length > 0 && typeof value[0] === "object" && value[0] !== null) {
        collectDryRunJsonFields(value[0], `${prefix}[*]`, out);
      }
      return out;
    }
    if (typeof value === "object") {
      for (const [k, v] of Object.entries(value)) {
        if (out.length >= 20) break;
        const nextPath = `${prefix}.${k}`;
        if (v !== null && typeof v === "object") {
          collectDryRunJsonFields(v, nextPath, out);
        } else {
          const suggested = k.replace(/[^A-Za-z0-9_]/g, "_").replace(/^_+/, "") || "extracted_val";
          out.push({
            path: nextPath,
            varName: suggested,
            isList: prefix.includes("[*]"),
          });
        }
      }
    }
    return out;
  }

  function applyDryRunFieldExtraction(traceStep, fieldInfo) {
    if (String(traceStep.phase || "").toLowerCase() === "auth") {
      state.auth.token_source = { type: "json_path", path: fieldInfo.path };
      syncAuthPanels();
      markFormDirty(true);
      announceStatus(`Set auth token extractor to ${fieldInfo.path}.`);
      return;
    }
    const targetStep =
      getAllStepsOrdered().find((s) => s.id === traceStep.step_id) || getSelectedStep();
    if (!targetStep) return;
    const source = fieldInfo.isList
      ? { type: "json_list", path: fieldInfo.path, select: { type: "by_vu_id" } }
      : { type: "json_path", path: fieldInfo.path };
    const exists = targetStep.extractors.some(
      (ex) => ex.name === fieldInfo.varName && ex.source?.path === fieldInfo.path
    );
    if (!exists) {
      targetStep.extractors.push({
        name: fieldInfo.varName,
        source,
        required: true,
        sensitive: isSensitiveAuthFieldKey(fieldInfo.varName),
        fallback: "",
      });
    }
    state.selectedStepId = targetStep.id;
    markFormDirty(true);
    renderStudioAll();
    renderSingleSetupSteps();
    setStudioTab("edit");
    setStepSubTab("extract");
    announceStatus(`Added extractor {{${fieldInfo.varName}}} (${fieldInfo.path}).`);
  }

  function renderDryRunTraces() {
    if (!els.dryRunTraceList || !els.dryRunSummaryBadge) return;
    const report = state.dryRunReport;
    els.dryRunTraceList.replaceChildren();
    els.dryRunSummaryBadge.className = "badge";

    if (!report) {
      els.dryRunSummaryBadge.textContent = state.dryRunBusy ? "Running..." : "Idle";
      els.dryRunSummaryBadge.classList.add(state.dryRunBusy ? "badge-ramping" : "badge-idle");
      return;
    }

    if (report.completed) {
      els.dryRunSummaryBadge.textContent = `Passed (${report.total_duration_ms.toFixed(1)} ms)`;
      els.dryRunSummaryBadge.classList.add("badge-running");
    } else {
      els.dryRunSummaryBadge.textContent = `Failed (${report.total_duration_ms.toFixed(1)} ms)`;
      els.dryRunSummaryBadge.classList.add("badge-failed");
    }

    for (const step of report.steps || []) {
      const card = document.createElement("article");
      card.className = `trace-card ${step.passed ? "is-pass" : "is-fail"}`;

      const head = document.createElement("div");
      head.className = "trace-card-head";
      const titleCluster = document.createElement("div");
      titleCluster.className = "pipeline-title-cluster";
      const phaseMeta = phaseDisplayMeta(step.phase || "iteration");
      const phasePill = document.createElement("span");
      phasePill.className = `phase-badge ${phaseMeta.className}`;
      phasePill.textContent = phaseMeta.label;
      const title = document.createElement("strong");
      title.textContent = `#${step.order_number} ${step.step_name} (${step.method})`;
      titleCluster.append(phasePill, title);

      const badge = document.createElement("span");
      badge.className = `badge ${step.passed ? "badge-running" : "badge-failed"}`;
      badge.textContent = step.passed
        ? `HTTP ${step.status_code ?? "--"} PASS`
        : step.aborted_iteration
          ? "ABORTED"
          : "FAIL";
      head.append(titleCluster, badge);

      const metaLine = document.createElement("div");
      metaLine.className = "trace-meta-line mono";
      metaLine.textContent = `${step.resolved_url} | ${step.latency_ms.toFixed(2)} ms | ${formatBytes(step.bytes_received)}`;

      card.append(head, metaLine);

      if (step.error) {
        const errBox = document.createElement("div");
        errBox.className = "notice-banner notice-error";
        errBox.textContent = step.error;
        card.appendChild(errBox);
      }

      if (Array.isArray(step.assertions) && step.assertions.length > 0) {
        const row = document.createElement("div");
        row.className = "pipeline-badges-row";
        for (const a of step.assertions) {
          const pill = document.createElement("span");
          pill.className = `flow-pill ${a.passed ? "flow-pill-out" : "flow-pill-err"}`;
          pill.textContent = `${a.passed ? "✓" : "✗"} ${a.description}`;
          if (a.detail) pill.title = a.detail;
          row.appendChild(pill);
        }
        card.appendChild(row);
      }

      if (Array.isArray(step.extracted) && step.extracted.length > 0) {
        const row = document.createElement("div");
        row.className = "pipeline-badges-row";
        for (const ex of step.extracted) {
          const pill = document.createElement("span");
          pill.className = `flow-pill mono ${ex.found ? "flow-pill-in" : "flow-pill-err"}`;
          pill.textContent = ex.found
            ? `${ex.name}=${ex.value}`
            : `${ex.name}: MISSING`;
          row.appendChild(pill);
        }
        card.appendChild(row);
      }

      if (step.response_body_preview) {
        let jsonFields = [];
        try {
          const parsedBody = JSON.parse(step.response_body_preview);
          jsonFields = collectDryRunJsonFields(parsedBody);
        } catch (_) {}

        if (jsonFields.length > 0) {
          const extractBar = document.createElement("div");
          extractBar.className = "dry-run-extract-bar";
          const lbl = document.createElement("span");
          lbl.className = "var-chip-label";
          lbl.textContent = "+ Extract Field:";
          extractBar.appendChild(lbl);
          for (const fieldInfo of jsonFields.slice(0, 8)) {
            const chip = document.createElement("button");
            chip.type = "button";
            chip.className = "dry-run-extract-chip";
            chip.textContent = `+ Extract Field ${fieldInfo.path}`;
            chip.title = `Extract ${fieldInfo.path} as {{${fieldInfo.varName}}}`;
            chip.addEventListener("click", () => applyDryRunFieldExtraction(step, fieldInfo));
            extractBar.appendChild(chip);
          }
          card.appendChild(extractBar);
        }

        const det = document.createElement("details");
        det.className = "auto-export-details";
        const sum = document.createElement("summary");
        sum.textContent = `Response Body Preview${step.response_body_truncated ? " (truncated at 4 KB)" : ""}`;
        const pre = document.createElement("pre");
        pre.className = "trace-preview-pre mono";
        pre.textContent = step.response_body_preview;
        det.append(sum, pre);
        card.appendChild(det);
      }

      els.dryRunTraceList.appendChild(card);
    }
  }

  function buildPreflightEventCard(ev, allowExtractChips = true) {
    const status = ev.status || (ev.passed ? "passed" : "failed");
    const isPass = status === "passed";
    const isBlocked = status === "blocked" || status === "skipped";
    const card = document.createElement("article");
    card.className = `trace-card ${isPass ? "is-pass" : isBlocked ? "is-blocked" : "is-fail"}`;

    const head = document.createElement("div");
    head.className = "trace-card-head";
    const titleCluster = document.createElement("div");
    titleCluster.className = "pipeline-title-cluster";
    const phaseMeta = phaseDisplayMeta(ev.phase || "iteration");
    const phasePill = document.createElement("span");
    phasePill.className = `phase-badge ${phaseMeta.className}`;
    phasePill.textContent = ev.phase === "single_target" ? "TARGET" : phaseMeta.label;
    const title = document.createElement("strong");
    title.textContent = `#${ev.order_number} ${ev.step_name} (${ev.method})`;
    titleCluster.append(phasePill, title);

    const badge = document.createElement("span");
    badge.className = `badge ${isPass ? "badge-running" : isBlocked ? "badge-blocked" : "badge-failed"}`;
    if (isPass) {
      badge.textContent = ev.status_code ? `HTTP ${ev.status_code} PASS` : "PASS";
    } else if (isBlocked) {
      badge.textContent = status.toUpperCase();
    } else {
      badge.textContent = ev.status_code ? `HTTP ${ev.status_code} FAIL` : "FAIL";
    }
    head.append(titleCluster, badge);

    const metaLine = document.createElement("div");
    metaLine.className = "trace-meta-line mono";
    metaLine.textContent = `${ev.resolved_url || "--"} | ${(ev.latency_ms || 0).toFixed(2)} ms | ${formatBytes(ev.bytes_received || 0)}`;
    card.append(head, metaLine);

    if (ev.error) {
      const errBox = document.createElement("div");
      errBox.className = "notice-banner notice-error";
      errBox.textContent = ev.error;
      card.appendChild(errBox);
    }

    if (Array.isArray(ev.assertions) && ev.assertions.length > 0) {
      const row = document.createElement("div");
      row.className = "pipeline-badges-row";
      for (const a of ev.assertions) {
        const pill = document.createElement("span");
        pill.className = `flow-pill ${a.passed ? "flow-pill-out" : "flow-pill-err"}`;
        pill.textContent = `${a.passed ? "✓" : "✗"} ${a.description}`;
        if (a.detail) pill.title = a.detail;
        row.appendChild(pill);
      }
      card.appendChild(row);
    }

    if (Array.isArray(ev.extracted) && ev.extracted.length > 0) {
      const row = document.createElement("div");
      row.className = "pipeline-badges-row";
      for (const ex of ev.extracted) {
        const pill = document.createElement("span");
        pill.className = `flow-pill mono ${ex.found ? "flow-pill-in" : "flow-pill-err"}`;
        pill.textContent = ex.found ? `${ex.name}=${ex.value}` : `${ex.name}: MISSING`;
        row.appendChild(pill);
      }
      card.appendChild(row);
    }

    const reqHdrEntries = ev.request_headers ? Object.entries(ev.request_headers) : [];
    const respHdrEntries = ev.response_headers ? Object.entries(ev.response_headers) : [];
    if (reqHdrEntries.length > 0 || respHdrEntries.length > 0) {
      const det = document.createElement("details");
      det.className = "auto-export-details";
      const sum = document.createElement("summary");
      sum.textContent = `Redacted Headers (${reqHdrEntries.length} req / ${respHdrEntries.length} resp)`;
      const dl = document.createElement("dl");
      dl.className = "preflight-headers-list mono";
      for (const [k, v] of reqHdrEntries) {
        const dt = document.createElement("dt");
        dt.textContent = `Req: ${k}`;
        const dd = document.createElement("dd");
        dd.textContent = String(v);
        dl.append(dt, dd);
      }
      for (const [k, v] of respHdrEntries) {
        const dt = document.createElement("dt");
        dt.textContent = `Resp: ${k}`;
        const dd = document.createElement("dd");
        dd.textContent = String(v);
        dl.append(dt, dd);
      }
      det.append(sum, dl);
      card.appendChild(det);
    }

    if (ev.response_body_preview) {
      if (allowExtractChips) {
        let jsonFields = [];
        try {
          const parsedBody = JSON.parse(ev.response_body_preview);
          jsonFields = collectDryRunJsonFields(parsedBody);
        } catch (_) {}
        if (jsonFields.length > 0) {
          const extractBar = document.createElement("div");
          extractBar.className = "dry-run-extract-bar";
          const lbl = document.createElement("span");
          lbl.className = "var-chip-label";
          lbl.textContent = "+ Extract Field:";
          extractBar.appendChild(lbl);
          for (const fieldInfo of jsonFields.slice(0, 8)) {
            const chip = document.createElement("button");
            chip.type = "button";
            chip.className = "dry-run-extract-chip";
            chip.textContent = `+ Extract Field ${fieldInfo.path}`;
            chip.title = `Extract ${fieldInfo.path} as {{${fieldInfo.varName}}}`;
            chip.addEventListener("click", () => applyDryRunFieldExtraction(ev, fieldInfo));
            extractBar.appendChild(chip);
          }
          card.appendChild(extractBar);
        }
      }

      const det = document.createElement("details");
      det.className = "auto-export-details";
      const sum = document.createElement("summary");
      sum.textContent = `Response Body Preview${ev.response_body_truncated ? " (truncated at 4 KB)" : ""}`;
      const pre = document.createElement("pre");
      pre.className = "trace-preview-pre mono";
      pre.textContent = ev.response_body_preview;
      det.append(sum, pre);
      card.appendChild(det);
    }

    return card;
  }

  function renderSingleTargetTestResult() {
    if (!els.cfgSingleTestResult) return;
    const report = state.singleTargetTestReport;
    els.cfgSingleTestResult.replaceChildren();
    if (!report) {
      els.cfgSingleTestResult.hidden = true;
      return;
    }
    els.cfgSingleTestResult.hidden = false;
    if (report.busy) {
      const msg = document.createElement("div");
      msg.className = "notice-banner";
      msg.textContent = "Sending pre-flight test request...";
      els.cfgSingleTestResult.appendChild(msg);
      return;
    }
    if (report.error && !Array.isArray(report.events)) {
      const err = document.createElement("div");
      err.className = "notice-banner notice-error";
      err.textContent = report.error;
      els.cfgSingleTestResult.appendChild(err);
      return;
    }
    for (const ev of report.events || []) {
      els.cfgSingleTestResult.appendChild(buildPreflightEventCard(ev, false));
    }
  }

  function renderSelectedStepTestResult() {
    if (!els.stepTestResult) return;
    const step = getSelectedStep();
    els.stepTestResult.replaceChildren();
    if (!step) {
      els.stepTestResult.hidden = true;
      return;
    }
    const report = state.stepTestReports?.[step.id];
    if (!report) {
      els.stepTestResult.hidden = true;
      return;
    }
    els.stepTestResult.hidden = false;
    if (report.busy) {
      const msg = document.createElement("div");
      msg.className = "notice-banner";
      msg.textContent = `Testing "${step.name || step.id}"...`;
      els.stepTestResult.appendChild(msg);
      return;
    }
    if (report.error && !Array.isArray(report.events)) {
      const err = document.createElement("div");
      err.className = "notice-banner notice-error";
      err.textContent = report.error;
      els.stepTestResult.appendChild(err);
      return;
    }
    for (const ev of report.events || []) {
      els.stepTestResult.appendChild(buildPreflightEventCard(ev, true));
    }
  }

  function renderPreflightAsyncResults() {
    if (!els.preflightAsyncResults || !els.preflightAsyncSummaryBadge) return;
    const report = state.preflightAsyncReport;
    els.preflightAsyncResults.replaceChildren();
    els.preflightAsyncSummaryBadge.className = "badge";

    if (!report) {
      els.preflightAsyncSummaryBadge.textContent = state.preflightBusy ? "Running..." : "Idle";
      els.preflightAsyncSummaryBadge.classList.add(state.preflightBusy ? "badge-ramping" : "badge-idle");
      return;
    }
    if (report.error && !Array.isArray(report.events)) {
      els.preflightAsyncSummaryBadge.textContent = "Error";
      els.preflightAsyncSummaryBadge.classList.add("badge-failed");
      const err = document.createElement("div");
      err.className = "notice-banner notice-error";
      err.textContent = report.error;
      els.preflightAsyncResults.appendChild(err);
      return;
    }

    const summary = `${report.passed_count} passed / ${report.failed_count} failed / ${report.skipped_count} blocked (${(report.total_duration_ms || 0).toFixed(1)} ms)`;
    els.preflightAsyncSummaryBadge.textContent = summary;
    els.preflightAsyncSummaryBadge.classList.add(report.completed ? "badge-running" : "badge-failed");

    for (const ev of report.events || []) {
      els.preflightAsyncResults.appendChild(buildPreflightEventCard(ev, true));
    }
  }

  async function runSingleTargetTest() {
    if (state.preflightBusy) return;
    state.preflightBusy = true;
    state.singleTargetTestReport = { busy: true };
    renderSingleTargetTestResult();
    if (els.cfgTestRequestBtn) els.cfgTestRequestBtn.disabled = true;

    try {
      const resp = await apiFetch("/api/preflight/test", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          config: readFormConfig(),
          target: { mode: "single_event", phase: "single_target" },
          include_auth: true,
          reuse_preview_token: true,
        }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok && !Array.isArray(data.events)) {
        state.singleTargetTestReport = {
          error: data.error || `Pre-flight test failed (${resp.status})`,
        };
      } else {
        state.singleTargetTestReport = data;
      }
    } catch (err) {
      state.singleTargetTestReport = { error: `Pre-flight test failed: ${err.message}` };
    } finally {
      state.preflightBusy = false;
      if (els.cfgTestRequestBtn) els.cfgTestRequestBtn.disabled = false;
      renderSingleTargetTestResult();
    }
  }

  async function runSingleStepTest(step, includeAuth = true) {
    if (!step || state.preflightBusy) return;
    state.preflightBusy = true;
    state.stepTestReports[step.id] = { busy: true };
    renderSelectedStepTestResult();
    if (els.stepTestEventBtn) els.stepTestEventBtn.disabled = true;

    try {
      const phase = step.phase || "iteration";
      const resp = await apiFetch("/api/preflight/test", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          config: readFormConfig(),
          target: { mode: "single_event", phase, step_id: step.id },
          include_auth: Boolean(includeAuth),
          reuse_preview_token: true,
        }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok && !Array.isArray(data.events)) {
        state.stepTestReports[step.id] = {
          error: data.error || `Event test failed (${resp.status})`,
        };
      } else {
        state.stepTestReports[step.id] = data;
      }
    } catch (err) {
      state.stepTestReports[step.id] = { error: `Event test failed: ${err.message}` };
    } finally {
      state.preflightBusy = false;
      if (els.stepTestEventBtn) els.stepTestEventBtn.disabled = false;
      renderSelectedStepTestResult();
      renderPipelineCards();
    }
  }

  async function runPreflightAsync() {
    if (state.preflightBusy) return;
    state.preflightBusy = true;
    state.preflightAsyncReport = null;
    if (state.activeView !== "studio") {
      setWorkspaceView("studio");
    }
    setStudioTab("review");
    renderPreflightAsyncResults();
    if (els.studioPreflightAsyncBtn) els.studioPreflightAsyncBtn.disabled = true;
    if (els.studioRunPreflightAsyncBtn) els.studioRunPreflightAsyncBtn.disabled = true;

    try {
      const resp = await apiFetch("/api/preflight/test", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({
          config: readFormConfig(),
          target: { mode: "all_events_async" },
          include_auth: true,
          reuse_preview_token: false,
        }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok && !Array.isArray(data.events)) {
        state.preflightAsyncReport = {
          error: data.error || `Async pre-flight failed (${resp.status})`,
        };
      } else {
        state.preflightAsyncReport = data;
      }
    } catch (err) {
      state.preflightAsyncReport = { error: `Async pre-flight failed: ${err.message}` };
    } finally {
      state.preflightBusy = false;
      if (els.studioPreflightAsyncBtn) els.studioPreflightAsyncBtn.disabled = false;
      if (els.studioRunPreflightAsyncBtn) els.studioRunPreflightAsyncBtn.disabled = false;
      renderPreflightAsyncResults();
    }
  }

  async function runDryRunTrace() {
    if (state.dryRunBusy) return;
    state.dryRunBusy = true;
    state.dryRunReport = null;
    if (state.activeView !== "studio") {
      setWorkspaceView("studio");
    }
    setStudioTab("review");
    renderDryRunTraces();
    if (els.studioRunDryRunBtn) els.studioRunDryRunBtn.disabled = true;

    try {
      const resp = await apiFetch("/api/scenarios/dry-run", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(readFormConfig()),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        if (data.validation?.field_errors) {
          expandStudioTopbarForErrors(data.validation.field_errors);
        }
        if (els.studioValidationBanner) {
          const msg = data.validation?.field_errors
            ? Object.values(data.validation.field_errors)[0]
            : data.error || `Dry-run failed (${resp.status})`;
          els.studioValidationBanner.textContent = msg;
          els.studioValidationBanner.className = "notice-banner notice-error";
          els.studioValidationBanner.hidden = false;
        }
        state.dryRunReport = null;
      } else {
        state.dryRunReport = data;
      }
    } catch (err) {
      if (els.studioValidationBanner) {
        els.studioValidationBanner.textContent = `Dry-run failed: ${err.message}`;
        els.studioValidationBanner.className = "notice-banner notice-error";
        els.studioValidationBanner.hidden = false;
      }
    } finally {
      state.dryRunBusy = false;
      if (els.studioRunDryRunBtn) els.studioRunDryRunBtn.disabled = false;
      renderDryRunTraces();
    }
  }

  function initSequenceStudio() {
    bindTabGroup(els.studioWorkspaceTablist, els.studioTabs, (t) => t.dataset.studioTab, setStudioTab);
    bindTabGroup(els.stepSubTablist, els.stepSubTabs, (t) => t.dataset.stepSubtab, setStepSubTab);
    bindTabGroup(document.getElementById("step-body-tablist"), els.stepBodyTabs, (t) => t.dataset.stepBodyMode, (mode) => {
      setStepBodyMode(mode);
      markFormDirty(true);
      renderPipelineCards();
    });

    if (els.convertToSequenceBtn) {
      els.convertToSequenceBtn.addEventListener("click", convertSingleToSequence);
    }
    if (els.sidebarEditSequenceBtn) {
      els.sidebarEditSequenceBtn.addEventListener("click", () => {
        setWorkspaceView("studio");
        setStudioTab("edit");
      });
    }
    if (els.sidebarDryRunBtn) {
      els.sidebarDryRunBtn.addEventListener("click", runDryRunTrace);
    }

    if (els.studioPresetSelect && els.presetSelect) {
      els.studioPresetSelect.addEventListener("change", () => {
        els.presetSelect.value = els.studioPresetSelect.value;
        els.presetSelect.dispatchEvent(new Event("change"));
      });
    }

    if (els.studioNewBtn) {
      els.studioNewBtn.addEventListener("click", () => {
        state.selectedPresetId = null;
        if (els.presetSelect) els.presetSelect.value = "";
        if (els.studioPresetSelect) els.studioPresetSelect.value = "";
        state.auth = createDefaultAuthConfig();
        state.authTestResult = null;
        syncAuthPanels();
        hydrateScenarioIntoState(
          {
            schema_version: 1,
            name: "New API Sequence",
            base_url: "",
            default_headers: [],
            initial_variables: [],
            steps: [createDefaultStep(0, "iteration")],
          },
          [],
          state.auth
        );
        renderSingleSetupSteps();
        renderSingleVarChips();
        setConfigMode("sequence");
        markFormDirty(false);
      });
    }

    const openStudioSavePanel = () => {
      if (!els.studioPresetSavePanel) return;
      if (state.studioTopbarCollapsed) {
        setStudioTopbarCollapsed(false, {
          persist: false,
          announce: false,
          immediate: true,
        });
      }
      if (els.studioPresetNameInput) {
        els.studioPresetNameInput.value =
          (state.scenario.name || "").trim() || "Ordered API Sequence";
      }
      if (els.studioPresetDescInput) els.studioPresetDescInput.value = "";
      els.studioPresetSavePanel.hidden = false;
      els.studioPresetNameInput?.focus();
    };

    if (els.studioSaveBtn) {
      els.studioSaveBtn.addEventListener("click", async () => {
        if (!state.selectedPresetId) {
          openStudioSavePanel();
          return;
        }
        const existing = state.presets.find((p) => p.id === state.selectedPresetId);
        if (!existing) {
          openStudioSavePanel();
          return;
        }
        try {
          const resp = await apiFetch(`/api/presets/${encodeURIComponent(existing.id)}`, {
            method: "PUT",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              name: existing.name,
              description: existing.description,
              config: readFormConfig(),
            }),
          });
          if (!resp.ok) throw new Error(`Save failed (${resp.status})`);
          await fetchPresets();
          markFormDirty(false);
        } catch (err) {
          showBanner(err.message, true);
        }
      });
    }
    if (els.studioSaveAsBtn) {
      els.studioSaveAsBtn.addEventListener("click", openStudioSavePanel);
    }
    if (els.studioPresetCancelBtn && els.studioPresetSavePanel) {
      els.studioPresetCancelBtn.addEventListener("click", () => {
        els.studioPresetSavePanel.hidden = true;
      });
    }
    if (els.studioPresetCommitBtn) {
      els.studioPresetCommitBtn.addEventListener("click", async () => {
        const name = (els.studioPresetNameInput?.value || "").trim();
        if (!name) return;
        try {
          const resp = await apiFetch("/api/presets", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              name,
              description: (els.studioPresetDescInput?.value || "").trim() || null,
              config: readFormConfig(),
            }),
          });
          if (!resp.ok) throw new Error(`Failed to save preset (${resp.status})`);
          const saved = await resp.json();
          if (els.studioPresetSavePanel) els.studioPresetSavePanel.hidden = true;
          state.selectedPresetId = saved.id;
          await fetchPresets();
          markFormDirty(false);
        } catch (err) {
          showBanner(err.message, true);
        }
      });
    }

    // Bind Studio workload & top-level fields <-> Sidebar fields
    const bindSync = (studioEl, sidebarEl) => {
      if (!studioEl || !sidebarEl) return;
      studioEl.addEventListener("input", () => {
        sidebarEl.value = studioEl.value;
        markFormDirty(true);
        updateOsWarningBanner();
        syncStudioTopbarSummary();
      });
      sidebarEl.addEventListener("input", () => {
        studioEl.value = sidebarEl.value;
        syncStudioTopbarSummary();
      });
    };
    bindSync(els.studioConcurrency, els.cfgConcurrency);
    bindSync(els.studioDuration, els.cfgDuration);
    bindSync(els.studioRampUp, els.cfgRampUp);
    bindSync(els.studioTimeout, els.cfgTimeout);

    if (els.studioSeqName) {
      els.studioSeqName.addEventListener("input", () => {
        state.scenario.name = els.studioSeqName.value;
        markFormDirty(true);
        renderSidebarSequenceSummary();
        syncStudioTopbarSummary();
      });
    }
    if (els.studioBaseUrl) {
      els.studioBaseUrl.addEventListener("input", () => {
        state.scenario.base_url = els.studioBaseUrl.value;
        FormValidationController.clearFieldError(els.studioBaseUrl);
        markFormDirty(true);
        syncStudioTopbarSummary();
      });
    }

    initStudioTopbarControls();
    FormValidationController.init(els.studioTopbarPanel);

    if (els.studioAddDefaultHeaderBtn) {
      els.studioAddDefaultHeaderBtn.addEventListener("click", () => {
        state.scenario.default_headers.push({ name: "", value: "", enabled: true, _revealed: false });
        markFormDirty(true);
        renderStudioDefaultHeaders();
      });
    }
    if (els.studioAddInitVarBtn) {
      els.studioAddInitVarBtn.addEventListener("click", () => {
        state.scenario.initial_variables.push({ name: "", value: "", sensitive: false, _revealed: false });
        markFormDirty(true);
        renderStudioInitialVars();
        renderVarChips();
      });
    }
    if (els.studioAddSetupStepBtn) {
      els.studioAddSetupStepBtn.addEventListener("click", () => {
        const next = createDefaultStep(state.setupSteps.length, "run_setup");
        state.setupSteps.push(next);
        state.selectedStepId = next.id;
        markFormDirty(true);
        renderStudioAll();
        renderSingleSetupSteps();
        renderSidebarSequenceSummary();
        setStudioTab("edit");
        els.stepNameInput?.focus();
      });
    }
    if (els.studioAddStepBtn) {
      els.studioAddStepBtn.addEventListener("click", () => {
        const next = createDefaultStep(state.scenario.steps.length, "iteration");
        state.scenario.steps.push(next);
        state.selectedStepId = next.id;
        markFormDirty(true);
        renderStudioAll();
        renderSidebarSequenceSummary();
        setStudioTab("edit");
        els.stepNameInput?.focus();
      });
    }

    function promoteStepToAuthProvider(step) {
      if (!step) return;
      const list = findStepContainer(step.id);
      if (!list) return;
      const idx = list.findIndex((s) => s.id === step.id);
      if (idx < 0) return;

      const extractors = Array.isArray(step.extractors) ? step.extractors : [];
      const compatible = extractors.filter((ex) => {
        const t = ex?.source?.type;
        return t === "json_path" || t === "header" || t === "cookie" || t === "regex";
      });
      const tokenEx =
        compatible.find((ex) => /(token|jwt|auth|access)/i.test(ex.name || "")) ||
        compatible[0] ||
        null;

      const rawHeaders = Array.isArray(step.headers) ? step.headers : [];
      const isFormEncoded = rawHeaders.some(
        (h) =>
          h.enabled !== false &&
          String(h.name || "").trim().toLowerCase() === "content-type" &&
          String(h.value || "").toLowerCase().includes("x-www-form-urlencoded")
      );

      let bodyMode = "none";
      let body = "";
      let bodyFile = "";
      let formFields = [];
      if (step.body_mode === "file" && step.body_file) {
        bodyMode = "file";
        bodyFile = step.body_file;
      } else if (step.body_mode === "raw" && (step.body || "").trim()) {
        if (isFormEncoded && String(step.body).includes("=")) {
          bodyMode = "form_urlencoded";
          formFields = String(step.body)
            .split("&")
            .filter(Boolean)
            .map((pair) => {
              const eqIdx = pair.indexOf("=");
              const k = eqIdx >= 0 ? decodeURIComponent(pair.slice(0, eqIdx).replace(/\+/g, " ")) : pair;
              const v = eqIdx >= 0 ? decodeURIComponent(pair.slice(eqIdx + 1).replace(/\+/g, " ")) : "";
              return {
                key: k,
                value: v,
                sensitive: isSensitiveAuthFieldKey(k),
                enabled: true,
                _revealed: false,
              };
            });
        } else {
          bodyMode = "raw_json";
          body = step.body;
        }
      }

      const nextAuth = createDefaultAuthConfig();
      nextAuth.enabled = true;
      nextAuth.source.type = "http_endpoint";
      nextAuth.method = step.method || "POST";
      nextAuth.url = step.url || "";
      nextAuth.headers = rawHeaders.map((h) => ({
        name: h.name || "",
        value: h.value || "",
        enabled: h.enabled !== false,
        _revealed: false,
      }));
      nextAuth.body_mode = bodyMode;
      nextAuth.body = body;
      nextAuth.body_file = bodyFile;
      nextAuth.form_fields = formFields;
      nextAuth.timeout = step.timeout || "";
      nextAuth.token_source = tokenEx
        ? normalizeExtractorSource(tokenEx.source)
        : { type: "json_path", path: "$.access_token" };
      nextAuth.variable_name = tokenEx?.name?.trim() || "access_token";
      state.auth = nextAuth;
      state.authTestResult = null;

      list.splice(idx, 1);
      const remaining = getAllStepsOrdered();
      state.selectedStepId = remaining[0]?.id || null;

      removeRedundantAuthorizationHeaders();
      if (state.studioTopbarCollapsed) {
        setStudioTopbarCollapsed(false, { persist: false, announce: false, immediate: true });
      }
      if (els.studioAuthDetails) els.studioAuthDetails.open = true;
      if (els.cfgAuthDetails) els.cfgAuthDetails.open = true;

      markFormDirty(true);
      syncAuthPanels();
      renderStudioAll();
      renderSingleSetupSteps();
      renderSidebarSequenceSummary();
      runSequenceValidation(false);
      showBanner(`Promoted '${step.name || step.url}' to Auth Provider.`);
    }

    if (els.stepPromoteAuthBtn) {
      els.stepPromoteAuthBtn.addEventListener("click", () => {
        const step = getSelectedStep();
        if (step) promoteStepToAuthProvider(step);
      });
    }

    // Step Editor field bindings
    if (els.stepNameInput) {
      els.stepNameInput.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.name = els.stepNameInput.value;
        markFormDirty(true);
        renderPipelineCards();
        renderSingleSetupSteps();
        renderSidebarSequenceSummary();
      });
    }
    if (els.stepMethodSelect) {
      els.stepMethodSelect.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.method = els.stepMethodSelect.value;
        markFormDirty(true);
        renderPipelineCards();
        renderSingleSetupSteps();
        renderSidebarSequenceSummary();
      });
    }
    if (els.stepPhaseSelect) {
      els.stepPhaseSelect.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        const nextPhase = els.stepPhaseSelect.value;
        const prevContainer = findStepContainer(step.id);
        const isSetupNext = nextPhase === "run_setup" || nextPhase === "vu_setup";
        const targetContainer = isSetupNext ? state.setupSteps : state.scenario.steps;
        step.phase = nextPhase;
        if (prevContainer && prevContainer !== targetContainer) {
          const idx = prevContainer.indexOf(step);
          if (idx >= 0) prevContainer.splice(idx, 1);
          targetContainer.push(step);
        }
        markFormDirty(true);
        renderStudioAll();
        renderSingleSetupSteps();
        renderSingleVarChips();
        renderSidebarSequenceSummary();
      });
    }
    if (els.stepUseAuthCheckbox) {
      els.stepUseAuthCheckbox.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.use_auth = els.stepUseAuthCheckbox.checked;
        markFormDirty(true);
        renderPipelineCards();
        syncAuthConflictBanners();
      });
    }
    if (els.stepEnabledCheckbox) {
      els.stepEnabledCheckbox.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.enabled = els.stepEnabledCheckbox.checked;
        markFormDirty(true);
        renderPipelineCards();
        renderSingleSetupSteps();
        renderSidebarSequenceSummary();
      });
    }
    if (els.stepUrlInput) {
      els.stepUrlInput.addEventListener("focus", () => {
        lastFocusedStepInput = els.stepUrlInput;
      });
      els.stepUrlInput.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.url = els.stepUrlInput.value;
        markFormDirty(true);
        renderPipelineCards();
      });
    }
    if (els.stepAddHeaderBtn) {
      els.stepAddHeaderBtn.addEventListener("click", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.headers.push({ name: "", value: "", enabled: true, _revealed: false });
        markFormDirty(true);
        renderStepHeaders(step);
      });
    }
    if (els.stepBodyRawInput) {
      els.stepBodyRawInput.addEventListener("focus", () => {
        lastFocusedStepInput = els.stepBodyRawInput;
      });
      els.stepBodyRawInput.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.body = els.stepBodyRawInput.value;
        updateStepBodyByteCount();
        markFormDirty(true);
        renderPipelineCards();
      });
    }
    if (els.stepFormatJsonBtn && els.stepBodyRawInput) {
      els.stepFormatJsonBtn.addEventListener("click", () => {
        try {
          const parsed = JSON.parse(els.stepBodyRawInput.value);
          els.stepBodyRawInput.value = JSON.stringify(parsed, null, 2);
          els.stepBodyRawInput.dispatchEvent(new Event("input", { bubbles: true }));
        } catch (err) {
          showBanner(`Step body is not valid JSON: ${err.message}`, true);
        }
      });
    }
    if (els.stepBodyFileInput) {
      els.stepBodyFileInput.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.body_file = els.stepBodyFileInput.value;
        markFormDirty(true);
      });
    }
    if (els.stepChooseBodyFileBtn) {
      els.stepChooseBodyFileBtn.addEventListener("click", async () => {
        const step = getSelectedStep();
        if (!step) return;
        try {
          const resp = await apiFetch("/api/dialog/open-body-file", { method: "POST" });
          const data = await resp.json();
          if (resp.ok && !data.cancelled && data.path) {
            step.body_file = data.path;
            if (els.stepBodyFileInput) els.stepBodyFileInput.value = data.path;
            markFormDirty(true);
          }
        } catch (err) {
          showBanner(`Unable to open file picker: ${err.message}`, true);
        }
      });
    }
    if (els.stepAddExtractorBtn) {
      els.stepAddExtractorBtn.addEventListener("click", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.extractors.push({
          name: "",
          source: { type: "json_path", path: "$.data" },
          required: true,
          sensitive: false,
        });
        markFormDirty(true);
        renderStepExtractors(step);
      });
    }
    if (els.stepStatusMode) {
      els.stepStatusMode.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        const m = els.stepStatusMode.value;
        if (m === "exact") step.assertions.status = { type: "exact", codes: [200] };
        else if (m === "range") step.assertions.status = { type: "range", min: 200, max: 299 };
        else if (m === "any") step.assertions.status = { type: "any" };
        else step.assertions.status = { type: "any_2xx" };
        markFormDirty(true);
        syncStepStatusFields(step);
      });
    }
    if (els.stepStatusExact) {
      els.stepStatusExact.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        const codes = els.stepStatusExact.value
          .split(",")
          .map((s) => Number(s.trim()))
          .filter((n) => Number.isInteger(n) && n >= 100 && n <= 599);
        step.assertions.status = { type: "exact", codes };
        markFormDirty(true);
      });
    }
    const syncRange = () => {
      const step = getSelectedStep();
      if (!step) return;
      step.assertions.status = {
        type: "range",
        min: Number(els.stepStatusMin?.value || 200),
        max: Number(els.stepStatusMax?.value || 299),
      };
      markFormDirty(true);
    };
    if (els.stepStatusMin) els.stepStatusMin.addEventListener("input", syncRange);
    if (els.stepStatusMax) els.stepStatusMax.addEventListener("input", syncRange);
    if (els.stepOnFailure) {
      els.stepOnFailure.addEventListener("change", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.on_failure = els.stepOnFailure.value;
        markFormDirty(true);
        renderPipelineCards();
      });
    }
    if (els.stepThinkTime) {
      els.stepThinkTime.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.think_time = els.stepThinkTime.value;
        markFormDirty(true);
        renderPipelineCards();
      });
    }
    if (els.stepTimeoutOverride) {
      els.stepTimeoutOverride.addEventListener("input", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.timeout = els.stepTimeoutOverride.value;
        markFormDirty(true);
      });
    }
    if (els.stepAddJsonCheckBtn) {
      els.stepAddJsonCheckBtn.addEventListener("click", () => {
        const step = getSelectedStep();
        if (!step) return;
        step.assertions.json_checks.push({
          path: "$.status",
          op: "exists",
          expected: null,
          expected_raw: "",
        });
        markFormDirty(true);
        renderStepJsonChecks(step);
      });
    }

    if (els.studioValidateBtn) {
      els.studioValidateBtn.addEventListener("click", () => runSequenceValidation(true));
    }
    if (els.studioRefreshReviewBtn) {
      els.studioRefreshReviewBtn.addEventListener("click", () => runSequenceValidation(false));
    }
    if (els.studioCopyCliBtn) {
      els.studioCopyCliBtn.addEventListener("click", async () => {
        const res = await runSequenceValidation(false);
        if (res?.cli_command && navigator.clipboard?.writeText) {
          await navigator.clipboard.writeText(res.cli_command).catch(() => {});
          const orig = els.studioCopyCliBtn.textContent;
          els.studioCopyCliBtn.textContent = "Copied!";
          setTimeout(() => {
            els.studioCopyCliBtn.textContent = orig;
          }, 1400);
        }
      });
    }
    if (els.studioDryRunBtn) {
      els.studioDryRunBtn.addEventListener("click", runDryRunTrace);
    }
    if (els.studioPreflightAsyncBtn) {
      els.studioPreflightAsyncBtn.addEventListener("click", runPreflightAsync);
    }
    if (els.studioRunPreflightAsyncBtn) {
      els.studioRunPreflightAsyncBtn.addEventListener("click", runPreflightAsync);
    }
    if (els.cfgTestRequestBtn) {
      els.cfgTestRequestBtn.addEventListener("click", runSingleTargetTest);
    }
    if (els.stepTestEventBtn) {
      els.stepTestEventBtn.addEventListener("click", () => {
        const step = getSelectedStep();
        if (!step) return;
        const includeAuth = els.stepTestIncludeAuth ? els.stepTestIncludeAuth.checked : true;
        runSingleStepTest(step, includeAuth);
      });
    }
    if (els.studioRunDryRunBtn) {
      els.studioRunDryRunBtn.addEventListener("click", runDryRunTrace);
    }
    if (els.studioStartBtn) {
      els.studioStartBtn.addEventListener("click", startInteractiveRun);
    }
  }

  function resolveOpenApiServerUrl(server, varsMap) {
    if (!server) return "";
    let url = String(server.raw_url || server.resolved_url || "");
    for (const v of server.variables || []) {
      const val = varsMap[v.name] !== undefined ? varsMap[v.name] : v.default_value;
      url = url.replaceAll(`{${v.name}}`, val);
    }
    return url;
  }

  function getFilteredOpenApiOperations() {
    const catalog = state.openapi.catalog;
    if (!catalog || !Array.isArray(catalog.operations)) return [];
    const query = state.openapi.search.trim().toLowerCase();
    const tag = state.openapi.tag;
    const methodFilter = state.openapi.method;

    return catalog.operations.filter((op) => {
      if (tag !== "all" && !(op.tags || []).some((t) => t === tag)) {
        return false;
      }
      if (methodFilter !== "all" && String(op.method || "").toUpperCase() !== methodFilter) {
        return false;
      }
      if (!query) return true;
      const hay = [op.key, op.path, op.name, op.operation_id || "", (op.tags || []).join(" ")]
        .join(" ")
        .toLowerCase();
      return hay.includes(query);
    });
  }

  function renderOpenApiServerControls() {
    const catalog = state.openapi.catalog;
    if (!catalog || !els.openapiServerSelect) return;
    const servers = catalog.servers || [];
    els.openapiServerSelect.replaceChildren();

    if (servers.length === 0) {
      const opt = document.createElement("option");
      opt.value = "0";
      opt.textContent = `Default (${DEFAULT_LOCAL_SERVER_URL})`;
      els.openapiServerSelect.appendChild(opt);
      els.openapiServerSelect.disabled = true;
      if (els.openapiServerVars) els.openapiServerVars.hidden = true;
      if (els.openapiBaseUrlInput && !state.openapi.baseUrlOverride) {
        els.openapiBaseUrlInput.value = DEFAULT_LOCAL_SERVER_URL;
        state.openapi.baseUrlOverride = DEFAULT_LOCAL_SERVER_URL;
      }
      return;
    }

    els.openapiServerSelect.disabled = false;
    servers.forEach((srv, idx) => {
      const opt = document.createElement("option");
      opt.value = String(idx);
      opt.textContent = srv.description ? `${srv.resolved_url} — ${srv.description}` : srv.resolved_url;
      els.openapiServerSelect.appendChild(opt);
    });

    const idx = Math.min(state.openapi.serverIdx, servers.length - 1);
    state.openapi.serverIdx = idx;
    els.openapiServerSelect.value = String(idx);
    const activeServer = servers[idx];

    if (els.openapiServerVars) {
      const vars = activeServer.variables || [];
      els.openapiServerVars.replaceChildren();
      if (vars.length === 0) {
        els.openapiServerVars.hidden = true;
      } else {
        els.openapiServerVars.hidden = false;
        for (const v of vars) {
          const field = document.createElement("div");
          field.className = "field";
          const label = document.createElement("label");
          label.textContent = `Server {${v.name}}`;
          let inputEl;
          if (Array.isArray(v.enum_values) && v.enum_values.length > 0) {
            inputEl = document.createElement("select");
            inputEl.className = "control-input mono";
            for (const ev of v.enum_values) {
              const opt = document.createElement("option");
              opt.value = ev;
              opt.textContent = ev;
              inputEl.appendChild(opt);
            }
          } else {
            inputEl = document.createElement("input");
            inputEl.type = "text";
            inputEl.className = "control-input mono";
          }
          const curVal =
            state.openapi.serverVars[v.name] !== undefined
              ? state.openapi.serverVars[v.name]
              : v.default_value;
          state.openapi.serverVars[v.name] = curVal;
          inputEl.value = curVal;
          inputEl.addEventListener("input", () => {
            state.openapi.serverVars[v.name] = inputEl.value;
            const resolved = resolveOpenApiServerUrl(activeServer, state.openapi.serverVars);
            state.openapi.baseUrlOverride = resolved;
            if (els.openapiBaseUrlInput) els.openapiBaseUrlInput.value = resolved;
            renderOpenApiPreview();
          });
          inputEl.addEventListener("change", () => {
            state.openapi.serverVars[v.name] = inputEl.value;
            const resolved = resolveOpenApiServerUrl(activeServer, state.openapi.serverVars);
            state.openapi.baseUrlOverride = resolved;
            if (els.openapiBaseUrlInput) els.openapiBaseUrlInput.value = resolved;
            renderOpenApiPreview();
          });
          field.append(label, inputEl);
          els.openapiServerVars.appendChild(field);
        }
      }
    }

    if (els.openapiBaseUrlInput) {
      els.openapiBaseUrlInput.value = state.openapi.baseUrlOverride || activeServer.resolved_url;
    }
  }

  function renderOpenApiOperationList() {
    if (!els.openapiOpsList) return;
    const filtered = getFilteredOpenApiOperations();
    const total = state.openapi.catalog?.operations?.length || 0;
    if (els.openapiFilteredMeta) {
      els.openapiFilteredMeta.textContent = `${filtered.length} of ${total} shown`;
    }
    els.openapiOpsList.replaceChildren();

    if (filtered.length === 0) {
      const empty = document.createElement("p");
      empty.className = "panel-subtitle";
      empty.textContent = "No operations match your current search or filter.";
      els.openapiOpsList.appendChild(empty);
      return;
    }

    const selectedSet = new Set(state.openapi.selectedKeys);
    for (const op of filtered) {
      const row = document.createElement("div");
      row.className = "openapi-op-row";
      if (state.openapi.focusedKey === op.key) {
        row.classList.add("is-focused");
      }
      row.setAttribute("role", "listitem");

      const cb = document.createElement("input");
      cb.type = "checkbox";
      cb.checked = selectedSet.has(op.key);
      cb.setAttribute("aria-label", `Select ${op.key}`);
      cb.addEventListener("change", () => {
        if (cb.checked) {
          if (!state.openapi.selectedKeys.includes(op.key)) {
            state.openapi.selectedKeys.push(op.key);
          }
        } else {
          state.openapi.selectedKeys = state.openapi.selectedKeys.filter((k) => k !== op.key);
        }
        state.openapi.focusedKey = op.key;
        renderOpenApiSelectedList();
        renderOpenApiOperationList();
        renderOpenApiPreview();
        syncOpenApiImportButtons();
      });

      const methodBadge = document.createElement("span");
      methodBadge.className = "method-pill";
      methodBadge.textContent = op.method;

      const main = document.createElement("div");
      main.className = "openapi-op-main";
      const pathEl = document.createElement("div");
      pathEl.className = "openapi-op-path mono";
      pathEl.textContent = op.path;
      const sub = document.createElement("div");
      sub.className = "openapi-op-sub";
      const titleText = document.createElement("span");
      titleText.textContent = op.name || op.operation_id || op.key;
      sub.appendChild(titleText);
      if (op.deprecated) {
        const dep = document.createElement("span");
        dep.className = "badge badge-ramping";
        dep.textContent = "deprecated";
        sub.appendChild(dep);
      }
      if (op.request_body_media_type) {
        const bodyPill = document.createElement("span");
        bodyPill.className = "badge badge-idle";
        bodyPill.textContent = op.request_body_media_type;
        sub.appendChild(bodyPill);
      }
      if (!op.auth_disabled && (op.auth_schemes || []).length > 0) {
        const authPill = document.createElement("span");
        authPill.className = "badge badge-running";
        authPill.textContent = `auth: ${op.auth_schemes.join(",")}`;
        sub.appendChild(authPill);
      }
      main.append(pathEl, sub);

      row.addEventListener("click", (ev) => {
        if (ev.target === cb) return;
        state.openapi.focusedKey = op.key;
        renderOpenApiOperationList();
        renderOpenApiPreview();
      });

      row.append(cb, methodBadge, main);
      els.openapiOpsList.appendChild(row);
    }
  }

  function renderOpenApiSelectedList() {
    if (!els.openapiSelectedList) return;
    const opsByKey = new Map(
      (state.openapi.catalog?.operations || []).map((op) => [op.key, op])
    );
    const keys = state.openapi.selectedKeys;
    if (els.openapiSelectedCountLabel) {
      els.openapiSelectedCountLabel.textContent = `Selected Operations (${keys.length})`;
    }
    els.openapiSelectedList.replaceChildren();

    if (keys.length === 0) {
      const empty = document.createElement("li");
      empty.className = "panel-subtitle";
      empty.textContent = "Check one or more operations to populate Single Request or Sequence Studio.";
      els.openapiSelectedList.appendChild(empty);
      return;
    }

    keys.forEach((key, idx) => {
      const op = opsByKey.get(key);
      const li = document.createElement("li");
      li.className = "openapi-selected-row";

      const labelWrap = document.createElement("div");
      labelWrap.className = "openapi-selected-label";
      const orderNum = document.createElement("strong");
      orderNum.className = "mono";
      orderNum.textContent = `#${idx + 1}`;
      const pill = document.createElement("span");
      pill.className = "method-pill";
      pill.textContent = op?.method || "";
      const txt = document.createElement("span");
      txt.className = "mono";
      txt.textContent = op ? op.path : key;
      labelWrap.append(orderNum, pill, txt);
      labelWrap.addEventListener("click", () => {
        state.openapi.focusedKey = key;
        renderOpenApiOperationList();
        renderOpenApiPreview();
      });

      const controls = document.createElement("div");
      controls.className = "button-group";

      const upBtn = document.createElement("button");
      upBtn.type = "button";
      upBtn.className = "btn btn-secondary btn-sm";
      upBtn.textContent = "↑";
      upBtn.title = "Move step up";
      upBtn.disabled = idx === 0;
      upBtn.addEventListener("click", () => {
        if (idx === 0) return;
        const arr = state.openapi.selectedKeys;
        [arr[idx - 1], arr[idx]] = [arr[idx], arr[idx - 1]];
        renderOpenApiSelectedList();
        syncOpenApiImportButtons();
      });

      const downBtn = document.createElement("button");
      downBtn.type = "button";
      downBtn.className = "btn btn-secondary btn-sm";
      downBtn.textContent = "↓";
      downBtn.title = "Move step down";
      downBtn.disabled = idx === keys.length - 1;
      downBtn.addEventListener("click", () => {
        const arr = state.openapi.selectedKeys;
        if (idx >= arr.length - 1) return;
        [arr[idx], arr[idx + 1]] = [arr[idx + 1], arr[idx]];
        renderOpenApiSelectedList();
        syncOpenApiImportButtons();
      });

      const rmBtn = document.createElement("button");
      rmBtn.type = "button";
      rmBtn.className = "btn btn-secondary btn-sm";
      rmBtn.textContent = "×";
      rmBtn.title = "Remove operation";
      rmBtn.addEventListener("click", () => {
        state.openapi.selectedKeys.splice(idx, 1);
        renderOpenApiSelectedList();
        renderOpenApiOperationList();
        syncOpenApiImportButtons();
      });

      controls.append(upBtn, downBtn, rmBtn);
      li.append(labelWrap, controls);
      els.openapiSelectedList.appendChild(li);
    });
  }

  function renderOpenApiPreview() {
    if (!els.openapiPreviewBox) return;
    const ops = state.openapi.catalog?.operations || [];
    const targetKey = state.openapi.focusedKey || state.openapi.selectedKeys[0] || ops[0]?.key;
    const op = ops.find((item) => item.key === targetKey);
    els.openapiPreviewBox.replaceChildren();

    if (!op) {
      if (els.openapiPreviewStatus) els.openapiPreviewStatus.textContent = "--";
      const p = document.createElement("p");
      p.className = "panel-subtitle";
      p.textContent = "Select an operation to inspect its parameters, auth headers, and body preview.";
      els.openapiPreviewBox.appendChild(p);
      return;
    }

    if (els.openapiPreviewStatus) {
      const exp = op.expected_status;
      let statusTxt = "2xx";
      if (exp?.type === "exact" && Array.isArray(exp.codes)) {
        statusTxt = `HTTP ${exp.codes.join(", ")}`;
      }
      els.openapiPreviewStatus.textContent = `Expected: ${statusTxt}`;
    }

    const head = document.createElement("div");
    head.className = "mono";
    const base = (state.openapi.baseUrlOverride || "").trim().replace(/\/+$/, "");
    head.textContent = `${op.method} ${base ? base : ""}${op.path}`;
    els.openapiPreviewBox.appendChild(head);

    if (op.parameters && op.parameters.length > 0) {
      const paramsLine = document.createElement("div");
      paramsLine.className = "panel-subtitle";
      const activeParams = op.parameters.filter(
        (p) => p.required || state.openapi.includeOptional || p.location === "path"
      );
      paramsLine.textContent =
        activeParams.length > 0
          ? `Params: ${activeParams.map((p) => `${p.location}:${p.name}=${p.example_value}`).join(", ")}`
          : "Params: (optional params excluded)";
      els.openapiPreviewBox.appendChild(paramsLine);
    }

    if (op.auth_disabled) {
      const authLine = document.createElement("div");
      authLine.className = "panel-subtitle";
      authLine.textContent = "Security: public endpoint (auth disabled)";
      els.openapiPreviewBox.appendChild(authLine);
    } else if (op.auth_schemes && op.auth_schemes.length > 0) {
      const authLine = document.createElement("div");
      authLine.className = "panel-subtitle";
      const strat = state.openapi.authStrategy || "auto";
      if (strat === "none") {
        authLine.textContent = `Security: ${op.auth_schemes.join(", ")} (ignored — auth strategy: none)`;
      } else if (strat === "dynamic_endpoint") {
        authLine.textContent = `Security: ${op.auth_schemes.join(", ")} (Auth Provider: HTTP Endpoint)`;
      } else if (strat === "static_token") {
        authLine.textContent = `Security: ${op.auth_schemes.join(", ")} (Auth Provider: Static Token)`;
      } else {
        authLine.textContent = `Security: ${op.auth_schemes.join(", ")} (auto-mapped to Auth Provider)`;
      }
      els.openapiPreviewBox.appendChild(authLine);
    }

    if (state.openapi.generateBodies && op.request_body_preview) {
      const pre = document.createElement("pre");
      pre.className = "trace-preview-pre mono";
      pre.textContent = op.request_body_preview;
      els.openapiPreviewBox.appendChild(pre);
    }
  }

  function syncOpenApiImportButtons() {
    const count = state.openapi.selectedKeys.length;
    const busy = state.openapi.busy;
    const hasExistingSeq =
      state.configMode === "sequence" &&
      Array.isArray(state.scenario?.steps) &&
      state.scenario.steps.length > 0;

    if (els.openapiImportSingleBtn) {
      els.openapiImportSingleBtn.disabled = busy || count !== 1;
    }
    if (els.openapiAppendSeqBtn) {
      els.openapiAppendSeqBtn.disabled = busy || count === 0 || !hasExistingSeq;
    }
    if (els.openapiReplaceSeqBtn) {
      els.openapiReplaceSeqBtn.disabled = busy || count === 0;
    }
    if (els.openapiFooterHint) {
      if (count === 0) {
        els.openapiFooterHint.textContent = "Select 1 operation for Single Request, or 1+ operations for Sequence Studio.";
      } else if (count === 1) {
        els.openapiFooterHint.textContent = "1 operation selected: load into Single Request or Sequence Studio.";
      } else {
        els.openapiFooterHint.textContent = `${count} operations selected in order for Sequence Studio.`;
      }
    }
  }

  function renderOpenApiAuthControls() {
    const strat = state.openapi.authStrategy || "auto";
    if (els.openapiAuthStrategy) els.openapiAuthStrategy.value = strat;
    if (els.openapiAuthTokenUrlWrap) {
      els.openapiAuthTokenUrlWrap.hidden = strat !== "dynamic_endpoint";
    }
    if (els.openapiAuthTokenUrl) {
      els.openapiAuthTokenUrl.value = state.openapi.authTokenUrl || "";
    }
    if (els.openapiAuthCandidatesWrap) {
      const candidates = state.openapi.catalog?.auth_candidates || [];
      els.openapiAuthCandidatesWrap.replaceChildren();
      if (candidates.length === 0) {
        els.openapiAuthCandidatesWrap.hidden = true;
      } else {
        els.openapiAuthCandidatesWrap.hidden = false;
        const lbl = document.createElement("span");
        lbl.textContent = "Detected login endpoint(s):";
        els.openapiAuthCandidatesWrap.appendChild(lbl);
        for (const cand of candidates) {
          const btn = document.createElement("button");
          btn.type = "button";
          btn.className = "btn btn-secondary btn-sm";
          if (state.openapi.authOperation === cand.operation_key) {
            btn.classList.add("is-active");
          }
          btn.textContent = `Use ${cand.method} ${cand.path} as Dynamic Auth`;
          btn.addEventListener("click", () => {
            state.openapi.authOperation = cand.operation_key;
            state.openapi.authStrategy = "dynamic_endpoint";
            state.openapi.authTokenUrl = cand.path;
            renderOpenApiAuthControls();
            renderOpenApiPreview();
          });
          els.openapiAuthCandidatesWrap.appendChild(btn);
        }
      }
    }
  }

  function applyInspectedOpenApiCatalog(catalog, sourceName, sourcePath = null, sourceContent = null, sourceFilename = null) {
    state.openapi.catalog = catalog;
    state.openapi.sourceName = sourceName;
    state.openapi.sourcePath = sourcePath;
    state.openapi.sourceContent = sourceContent;
    state.openapi.sourceFilename = sourceFilename;
    state.openapi.selectedKeys = [];
    state.openapi.focusedKey = catalog.operations?.[0]?.key || null;
    state.openapi.search = "";
    state.openapi.tag = "all";
    state.openapi.method = "all";
    state.openapi.serverIdx = 0;
    state.openapi.serverVars = {};
    state.openapi.baseUrlOverride = catalog.servers?.[0]?.resolved_url || DEFAULT_LOCAL_SERVER_URL;
    const oauthUrl = (catalog.security_schemes || []).find((s) => s.oauth_token_url)?.oauth_token_url || "";
    state.openapi.authStrategy = "auto";
    state.openapi.authTokenUrl = oauthUrl;
    state.openapi.authOperation = null;

    if (els.openapiOpSearch) els.openapiOpSearch.value = "";
    if (els.openapiMethodFilter) els.openapiMethodFilter.value = "all";
    if (els.openapiErrorBanner) els.openapiErrorBanner.hidden = true;
    if (els.openapiSourceMeta) els.openapiSourceMeta.textContent = sourcePath || sourceName || "Loaded";
    if (els.openapiSpecVersionPill) {
      els.openapiSpecVersionPill.textContent = `OpenAPI ${catalog.spec_version}`;
      els.openapiSpecVersionPill.className = "badge badge-running";
    }
    if (els.openapiSpecTitle) {
      els.openapiSpecTitle.textContent = catalog.version
        ? `${catalog.title} (${catalog.version})`
        : catalog.title;
    }
    if (els.openapiSpecAuthSummary) {
      const schemes = catalog.security_schemes || [];
      els.openapiSpecAuthSummary.textContent =
        schemes.length > 0
          ? `Auth schemes: ${schemes.map((s) => `${s.key} (${s.kind}${s.oauth_token_url ? `, tokenUrl: ${s.oauth_token_url}` : ""})`).join(", ")}`
          : "No security schemes declared";
    }
    if (els.openapiOpsCountMeta) {
      els.openapiOpsCountMeta.textContent = `${(catalog.operations || []).length} operations`;
    }

    if (els.openapiTagFilter) {
      els.openapiTagFilter.replaceChildren();
      const allOpt = document.createElement("option");
      allOpt.value = "all";
      allOpt.textContent = "All Tags";
      els.openapiTagFilter.appendChild(allOpt);
      for (const tag of catalog.tags || []) {
        const opt = document.createElement("option");
        opt.value = tag;
        opt.textContent = tag;
        els.openapiTagFilter.appendChild(opt);
      }
      els.openapiTagFilter.value = "all";
    }

    if (els.openapiWarningsDetails && els.openapiWarningsList && els.openapiWarningsCount) {
      const warns = catalog.warnings || [];
      els.openapiWarningsList.replaceChildren();
      if (warns.length > 0) {
        els.openapiWarningsDetails.hidden = false;
        els.openapiWarningsCount.textContent = String(warns.length);
        for (const w of warns) {
          const li = document.createElement("li");
          li.textContent = `[${w.location}] ${w.message}`;
          els.openapiWarningsList.appendChild(li);
        }
      } else {
        els.openapiWarningsDetails.hidden = true;
      }
    }

    if (els.openapiWorkspace) els.openapiWorkspace.hidden = false;
    if (els.openapiPastePanel) els.openapiPastePanel.hidden = true;
    if (els.openapiTogglePasteBtn) els.openapiTogglePasteBtn.setAttribute("aria-expanded", "false");

    renderOpenApiServerControls();
    renderOpenApiAuthControls();
    renderOpenApiOperationList();
    renderOpenApiSelectedList();
    renderOpenApiPreview();
    syncOpenApiImportButtons();
  }

  function showOpenApiError(msg) {
    if (!els.openapiErrorBanner) return;
    els.openapiErrorBanner.textContent = msg;
    els.openapiErrorBanner.hidden = false;
  }

  async function inspectOpenApiPayload(payload, sourceName, sourcePath = null) {
    state.openapi.busy = true;
    syncOpenApiImportButtons();
    if (els.openapiErrorBanner) els.openapiErrorBanner.hidden = true;
    try {
      const resp = await apiFetch("/api/openapi/inspect", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(payload),
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `OpenAPI inspect failed (${resp.status})`);
      applyInspectedOpenApiCatalog(
        data.catalog,
        data.source_name || sourceName,
        data.source_path || sourcePath,
        payload.content || null,
        payload.filename || null
      );
    } catch (err) {
      showOpenApiError(err.message);
    } finally {
      state.openapi.busy = false;
      syncOpenApiImportButtons();
    }
  }

  function mergeWorkloadSettings(targetCfg, currentCfg) {
    return {
      ...targetCfg,
      concurrency: currentCfg.concurrency || targetCfg.concurrency || 50,
      duration: currentCfg.duration || targetCfg.duration || "30s",
      ramp_up: currentCfg.ramp_up || targetCfg.ramp_up || "0s",
      timeout: currentCfg.timeout || targetCfg.timeout || "5000ms",
      output_json: currentCfg.output_json || targetCfg.output_json || null,
      output_csv: currentCfg.output_csv || targetCfg.output_csv || null,
      output_pdf: currentCfg.output_pdf || targetCfg.output_pdf || null,
    };
  }

  function appendGeneratedSequenceConfig(currentCfg, generatedCfg) {
    const existingSc = currentCfg.scenario || {
      schema_version: 1,
      name: "",
      base_url: null,
      default_headers: [],
      initial_variables: [],
      steps: [],
    };
    const genSc = generatedCfg.scenario || { steps: [] };

    const mergedBaseUrl =
      existingSc.base_url && String(existingSc.base_url).trim().length > 0
        ? existingSc.base_url
        : genSc.base_url || null;

    const mergedHeaders = [...(existingSc.default_headers || [])];
    for (const hdr of genSc.default_headers || []) {
      if (!mergedHeaders.some((h) => h.name.toLowerCase() === hdr.name.toLowerCase())) {
        mergedHeaders.push(hdr);
      }
    }

    const mergedVars = [...(existingSc.initial_variables || [])];
    const varNames = new Set(mergedVars.map((v) => v.name));
    for (const v of genSc.initial_variables || []) {
      if (!varNames.has(v.name)) {
        varNames.add(v.name);
        mergedVars.push(v);
      }
    }

    const usedStepIds = new Set((existingSc.steps || []).map((st) => st.id));
    const appendedSteps = (genSc.steps || []).map((st) => {
      let id = st.id || "step";
      if (usedStepIds.has(id)) {
        let suffix = 2;
        while (usedStepIds.has(`${id}_${suffix}`)) suffix += 1;
        id = `${id}_${suffix}`;
      }
      usedStepIds.add(id);
      return { ...st, id };
    });

    return {
      ...currentCfg,
      mode: "sequence",
      auth:
        !currentCfg.auth?.enabled && generatedCfg.auth?.enabled
          ? generatedCfg.auth
          : currentCfg.auth,
      scenario: {
        ...existingSc,
        name: existingSc.name || genSc.name || null,
        base_url: mergedBaseUrl,
        default_headers: mergedHeaders,
        initial_variables: mergedVars,
        steps: [...(existingSc.steps || []), ...appendedSteps],
      },
    };
  }

  async function executeOpenApiImport(modeAction) {
    if (!state.openapi.catalog || state.openapi.selectedKeys.length === 0) return;
    state.openapi.busy = true;
    syncOpenApiImportButtons();
    if (els.openapiErrorBanner) els.openapiErrorBanner.hidden = true;

    const targetMode = modeAction === "single" ? "single" : "sequence";
    const strat = state.openapi.authStrategy || "auto";
    let authStrategyPayload = { type: "auto" };
    if (strat === "dynamic_endpoint") {
      authStrategyPayload = {
        type: "dynamic_endpoint",
        token_url: state.openapi.authTokenUrl.trim() || null,
      };
    } else if (strat === "static_token") {
      authStrategyPayload = { type: "static_token" };
    } else if (strat === "none") {
      authStrategyPayload = { type: "none" };
    }
    const reqBody = {
      path: state.openapi.sourcePath,
      content: state.openapi.sourceContent,
      filename: state.openapi.sourceFilename,
      options: {
        target_mode: targetMode,
        selected_operations: state.openapi.selectedKeys,
        filter_tags: [],
        server_url: state.openapi.baseUrlOverride.trim() || null,
        include_optional_params: state.openapi.includeOptional,
        generate_example_bodies: state.openapi.generateBodies,
        auth_strategy: authStrategyPayload,
        auth_operation: state.openapi.authOperation || null,
      },
    };

    try {
      const resp = await apiFetch("/api/openapi/generate", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(reqBody),
      });
      const data = await resp.json();
      if (!resp.ok) throw new Error(data.error || `OpenAPI import failed (${resp.status})`);

      const currentCfg = readFormConfig();
      if (modeAction === "single") {
        const merged = mergeWorkloadSettings(data.config, currentCfg);
        populateFormConfig(merged, null, true);
        setWorkspaceView("monitor");
        els.openapiDialog?.close("imported");
        showBanner(`Loaded ${data.config.method} ${data.config.url} from OpenAPI specification.`);
      } else if (modeAction === "append") {
        const merged = appendGeneratedSequenceConfig(currentCfg, data.config);
        populateFormConfig(merged, state.selectedPresetId, true);
        setWorkspaceView("studio");
        setStudioTab("edit");
        els.openapiDialog?.close("imported");
        showBanner(`Appended ${(data.config.scenario?.steps || []).length} OpenAPI step(s) to Sequence Studio.`);
        runSequenceValidation(false);
      } else {
        const merged = mergeWorkloadSettings(data.config, currentCfg);
        populateFormConfig(merged, null, true);
        setWorkspaceView("studio");
        setStudioTab("edit");
        els.openapiDialog?.close("imported");
        showBanner(`Imported ${(data.config.scenario?.steps || []).length} OpenAPI step(s) into Sequence Studio.`);
        runSequenceValidation(false);
      }
    } catch (err) {
      showOpenApiError(err.message);
    } finally {
      state.openapi.busy = false;
      syncOpenApiImportButtons();
    }
  }

  function initOpenApiImporter() {
    const dialog = els.openapiDialog;
    if (!dialog) return;

    const openModal = () => {
      if (els.openapiErrorBanner) els.openapiErrorBanner.hidden = true;
      syncOpenApiImportButtons();
      dialog.showModal();
    };

    if (els.sidebarImportOpenapiBtn) {
      els.sidebarImportOpenapiBtn.addEventListener("click", openModal);
    }
    if (els.studioImportOpenapiBtn) {
      els.studioImportOpenapiBtn.addEventListener("click", openModal);
    }

    dialog.addEventListener("close", () => {
      dialog.returnValue = "";
    });

    if (!("closedBy" in HTMLDialogElement.prototype)) {
      dialog.addEventListener("click", (event) => {
        if (event.target !== dialog) return;
        const rect = dialog.getBoundingClientRect();
        const isDialogContent =
          rect.top <= event.clientY &&
          event.clientY <= rect.top + rect.height &&
          rect.left <= event.clientX &&
          event.clientX <= rect.left + rect.width;
        if (isDialogContent) return;
        dialog.close();
      });
    }

    if (els.openapiChooseFileBtn) {
      els.openapiChooseFileBtn.addEventListener("click", async () => {
        if (state.system?.native_dialogs) {
          state.openapi.busy = true;
          syncOpenApiImportButtons();
          if (els.openapiErrorBanner) els.openapiErrorBanner.hidden = true;
          try {
            const resp = await apiFetch("/api/dialog/open-openapi", { method: "POST" });
            const data = await resp.json();
            if (!resp.ok) throw new Error(data.error || `Failed to open OpenAPI spec (${resp.status})`);
            if (!data.cancelled && data.catalog) {
              applyInspectedOpenApiCatalog(
                data.catalog,
                data.source_name || data.path,
                data.path || null,
                null,
                null
              );
            }
          } catch (err) {
            showOpenApiError(err.message);
          } finally {
            state.openapi.busy = false;
            syncOpenApiImportButtons();
          }
          return;
        }
        els.openapiFileInput?.click();
      });
    }

    if (els.openapiFileInput) {
      els.openapiFileInput.addEventListener("change", async () => {
        const file = els.openapiFileInput.files?.[0];
        if (!file) return;
        try {
          const text = await file.text();
          await inspectOpenApiPayload(
            { content: text, filename: file.name },
            file.name
          );
        } catch (err) {
          showOpenApiError(`Failed to read file: ${err.message}`);
        } finally {
          els.openapiFileInput.value = "";
        }
      });
    }

    if (els.openapiTogglePasteBtn && els.openapiPastePanel) {
      els.openapiTogglePasteBtn.addEventListener("click", () => {
        const nextHidden = !els.openapiPastePanel.hidden;
        els.openapiPastePanel.hidden = nextHidden;
        els.openapiTogglePasteBtn.setAttribute("aria-expanded", String(!nextHidden));
        if (!nextHidden) els.openapiPasteInput?.focus();
      });
    }
    if (els.openapiCancelPasteBtn && els.openapiPastePanel) {
      els.openapiCancelPasteBtn.addEventListener("click", () => {
        els.openapiPastePanel.hidden = true;
        els.openapiTogglePasteBtn?.setAttribute("aria-expanded", "false");
      });
    }
    if (els.openapiParsePasteBtn) {
      els.openapiParsePasteBtn.addEventListener("click", async () => {
        const raw = els.openapiPasteInput?.value || "";
        if (!raw.trim()) {
          showOpenApiError("Paste an OpenAPI 3.0 / 3.1 JSON or YAML specification first.");
          return;
        }
        await inspectOpenApiPayload({ content: raw, filename: "pasted-spec.yaml" }, "Pasted Spec");
      });
    }

    if (els.openapiServerSelect) {
      els.openapiServerSelect.addEventListener("change", () => {
        const idx = Number(els.openapiServerSelect.value || 0);
        state.openapi.serverIdx = idx;
        state.openapi.serverVars = {};
        const srv = state.openapi.catalog?.servers?.[idx];
        state.openapi.baseUrlOverride = srv?.resolved_url || DEFAULT_LOCAL_SERVER_URL;
        renderOpenApiServerControls();
        renderOpenApiPreview();
      });
    }

    if (els.openapiBaseUrlInput) {
      els.openapiBaseUrlInput.addEventListener("input", () => {
        state.openapi.baseUrlOverride = els.openapiBaseUrlInput.value;
        renderOpenApiPreview();
      });
    }

    if (els.openapiIncludeOptional) {
      els.openapiIncludeOptional.addEventListener("change", () => {
        state.openapi.includeOptional = els.openapiIncludeOptional.checked;
        renderOpenApiPreview();
      });
    }

    if (els.openapiGenerateBodies) {
      els.openapiGenerateBodies.addEventListener("change", () => {
        state.openapi.generateBodies = els.openapiGenerateBodies.checked;
        renderOpenApiPreview();
      });
    }

    if (els.openapiAuthStrategy) {
      els.openapiAuthStrategy.addEventListener("change", () => {
        state.openapi.authStrategy = els.openapiAuthStrategy.value;
        if (state.openapi.authStrategy !== "dynamic_endpoint") {
          state.openapi.authOperation = null;
        }
        renderOpenApiAuthControls();
        renderOpenApiPreview();
      });
    }

    if (els.openapiAuthTokenUrl) {
      els.openapiAuthTokenUrl.addEventListener("input", () => {
        state.openapi.authTokenUrl = els.openapiAuthTokenUrl.value;
        state.openapi.authOperation = null;
        renderOpenApiPreview();
      });
    }

    if (els.openapiOpSearch) {
      els.openapiOpSearch.addEventListener("input", () => {
        state.openapi.search = els.openapiOpSearch.value;
        renderOpenApiOperationList();
      });
    }

    if (els.openapiTagFilter) {
      els.openapiTagFilter.addEventListener("change", () => {
        state.openapi.tag = els.openapiTagFilter.value;
        renderOpenApiOperationList();
      });
    }

    if (els.openapiMethodFilter) {
      els.openapiMethodFilter.addEventListener("change", () => {
        state.openapi.method = els.openapiMethodFilter.value;
        renderOpenApiOperationList();
      });
    }

    if (els.openapiSelectVisibleBtn) {
      els.openapiSelectVisibleBtn.addEventListener("click", () => {
        const visible = getFilteredOpenApiOperations();
        for (const op of visible) {
          if (!state.openapi.selectedKeys.includes(op.key)) {
            state.openapi.selectedKeys.push(op.key);
          }
        }
        renderOpenApiSelectedList();
        renderOpenApiOperationList();
        syncOpenApiImportButtons();
      });
    }

    if (els.openapiClearSelectionBtn) {
      els.openapiClearSelectionBtn.addEventListener("click", () => {
        state.openapi.selectedKeys = [];
        renderOpenApiSelectedList();
        renderOpenApiOperationList();
        syncOpenApiImportButtons();
      });
    }

    if (els.openapiImportSingleBtn) {
      els.openapiImportSingleBtn.addEventListener("click", () => executeOpenApiImport("single"));
    }
    if (els.openapiAppendSeqBtn) {
      els.openapiAppendSeqBtn.addEventListener("click", () => executeOpenApiImport("append"));
    }
    if (els.openapiReplaceSeqBtn) {
      els.openapiReplaceSeqBtn.addEventListener("click", () => executeOpenApiImport("replace"));
    }
  }

  async function boot() {
    initThemeControls();
    initKpiRefreshControls();
    initButtons();
    initAboutModal();
    initCharts();

    fetchAbout().catch(() => {});

    try {
      const meta = await fetchMeta();
      if (els.workspaceNav) els.workspaceNav.hidden = false;
      initHistoryAndConfigs();

      if (meta.mode === "interactive") {
        if (els.navSequenceStudio) els.navSequenceStudio.hidden = false;
        if (els.historyReadonlyBanner) els.historyReadonlyBanner.hidden = true;
        if (els.toggleSidebarBtn) els.toggleSidebarBtn.hidden = false;
        if (els.configSidebar) els.configSidebar.hidden = false;
        initInteractiveControls();
        initSequenceStudio();
        initOpenApiImporter();
        await Promise.all([
          fetchSystemInfo(),
          fetchPresets(),
          fetchRunHistory(),
          fetchHistory(),
        ]);
        syncRunButtonsForPhase(meta.phase || "idle");
      } else {
        if (els.navSequenceStudio) els.navSequenceStudio.hidden = true;
        if (els.historyReadonlyBanner) els.historyReadonlyBanner.hidden = false;
        if (els.historyClearRunsBtn) els.historyClearRunsBtn.hidden = true;
        if (els.historyClearRecentBtn) els.historyClearRecentBtn.hidden = true;
        await Promise.all([
          fetchHistory(),
          fetchPresets().catch(() => {}),
          fetchRunHistory().catch(() => {}),
        ]);
        syncClearViewButton(meta.phase || "running");
      }
    } catch (err) {
      showBanner(`Unable to load initial telemetry: ${err.message}`, true);
    }

    connectStream();
    drawAllCharts();
  }

  boot();
})();
