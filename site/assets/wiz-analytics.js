(() => {
  "use strict";

  const measurementId = document.currentScript?.dataset.measurementId?.trim();
  if (!/^G-[A-Z0-9]{6,20}$/.test(measurementId ?? "") || /^G-X+$/.test(measurementId)) return;

  const origin = "https://batchrouter.github.io";
  const products = [
    "CoreWiz", "StartWiz", "SpaceWiz", "SearchWiz", "CopyWiz", "ZipWiz", "McpWiz",
    "DiskWiz", "ApiWiz", "GrepWiz", "HashWiz", "WatchWiz", "BenchWiz", "DocWiz",
  ];
  const productByName = new Map(products.map(name => [name, name.toLowerCase()]));
  const routes = new Map(products.map(name => [`/${name}/`, name]));
  routes.set("/", "Wiz tools");
  for (const [name, key] of productByName) {
    if (name !== "DocWiz") routes.set(`/DocWiz/${key}/`, name);
  }
  for (const name of ["FileWiz", "KeyWiz", "ShellWiz"]) {
    routes.set("/" + name + "/", name);
    productByName.set(name, name.toLowerCase());
  }
  routes.set("/CopyWiz/research.html", "CopyWiz");
  for (const route of [
    "/ZipWiz/research/",
    "/ZipWiz/research/release/",
    "/ZipWiz/research/lab/combinations/benchmarks.html",
    "/ZipWiz/research/lab/combinations/combinations.html",
    "/ZipWiz/research/lab/combinations/scores.html",
    "/ZipWiz/research/lab/combinations/software.html",
    "/ZipWiz/research/lab/combinations/top5.html",
  ]) {
    routes.set(route, "ZipWiz");
  }

  function canonicalPath(pathname) {
    const indexSuffix = "/index.html";
    const canonical = pathname.endsWith(indexSuffix) ? `${pathname.slice(0, -indexSuffix.length)}/` : pathname;
    return routes.has(canonical) ? canonical : null;
  }

  const path = canonicalPath(location.pathname);
  const pageName = location.origin === origin && routes.get(path);
  if (!pageName) return;
  const pageProduct = path === "/" ? "wiz" : productByName.get(pageName);
  const site = path.startsWith("/DocWiz/") ? "docwiz" : pageProduct;
  const settingsSlot = document.querySelector("[data-wiz-analytics-footer]")
    ?? document.querySelector(".wiz-footer-identity")
    ?? document.querySelector("footer");
  const instance = Symbol.for("wiz.analytics.v1");
  if (!settingsSlot || window[instance] || hasPrivacySignal() || navigator.onLine === false) return;
  window[instance] = true;

  const choiceKey = "wiz.analytics.choice.v1";
  const privacyUrl = `${origin}/DocWiz/privacy/`;
  const layerName = "wizAnalyticsLayer";
  const disableFlag = `ga-disable-${measurementId}`;
  const choicePrefix = `${measurementId}:`;
  const pageLocation = origin + path;
  const pageTitle = site === "docwiz" && pageName !== "DocWiz" ? `DocWiz · ${pageName}` : pageName;
  const platforms = new Set(["windows", "macos", "linux", "cross-platform", "unspecified"]);
  const methods = new Set(["script", "quick-install", "scoop", "cargo"]);
  const productKeys = new Set(productByName.values());
  const lastActions = new WeakMap();
  let choice = readChoice();
  let pageOnlyChoice = false;
  let tagRequested = false;
  let tagLoaded = false;
  let tagConfigured = false;
  let pageViewSent = false;
  let settingsOpen = false;
  const pendingActions = [];

  function parseChoice(value) {
    if (value === choicePrefix + "accepted") return "accepted";
    if (value === choicePrefix + "declined") return "declined";
    return null;
  }

  function readChoice() {
    try {
      return parseChoice(window.localStorage.getItem(choiceKey));
    } catch {
      return null;
    }
  }

  function persistChoice() {
    try {
      window.localStorage.setItem(choiceKey, choicePrefix + choice);
      pageOnlyChoice = false;
    } catch {
      pageOnlyChoice = true;
    }
  }

  function hasPrivacySignal() {
    const dnt = value => ["1", "yes", "true"].includes(String(value).toLowerCase().trim());
    return navigator.globalPrivacyControl === true
      || dnt(navigator.doNotTrack)
      || dnt(navigator.msDoNotTrack)
      || dnt(window.doNotTrack);
  }

  function available() {
    return navigator.onLine !== false && !hasPrivacySignal()
      && location.origin === origin && canonicalPath(location.pathname) === path;
  }

  function mayCollect() {
    return choice === "accepted" && available();
  }

  function clearAnalyticsCookies() {
    try {
      for (const cookie of document.cookie.split(";")) {
        const name = cookie.trim().split("=", 1)[0];
        if (/^wiz__?ga(?:_[A-Z0-9]+)?$/i.test(name)) {
          document.cookie = `${name}=; Path=/; Max-Age=0; SameSite=Lax; Secure`;
        }
      }
    } catch {
      // Analytics still stops if the browser blocks cookie access.
    }
  }

  function gtag() {
    window[layerName].push(arguments);
  }

  // Keep the tag's page context independent of the address bar and document.
  const pageContext = {
    page_location: pageLocation,
    page_title: pageTitle,
    page_referrer: "about:blank",
    ignore_referrer: true,
  };
  const tagDefaults = {
    ...pageContext,
    send_page_view: false,
    allow_google_signals: false,
    allow_ad_personalization_signals: false,
    cookie_prefix: "wiz",
    cookie_domain: "none",
    cookie_path: "/",
    cookie_expires: 90 * 24 * 60 * 60,
    cookie_update: false,
    cookie_flags: "SameSite=Lax;Secure",
  };

  function send(name, fields) {
    if (!mayCollect()) return;
    gtag("event", name, {
      ...pageContext,
      send_to: measurementId,
      wiz_site: site,
      wiz_page: path,
      ...fields,
    });
  }

  function startCollection() {
    if (!mayCollect()) return;
    if (!tagRequested) {
      tagRequested = true;
      window[layerName] = [];
      // The loader may initialize its destination before the load event.
      gtag("consent", "default", {
        analytics_storage: "denied",
        ad_storage: "denied",
        ad_user_data: "denied",
        ad_personalization: "denied",
      });
      gtag("set", "ads_data_redaction", true);
      gtag("set", "url_passthrough", false);
      gtag("set", tagDefaults);
      const tag = document.createElement("script");
      tag.async = true;
      tag.referrerPolicy = "no-referrer";
      tag.src = `https://www.googletagmanager.com/gtag/js?id=${measurementId}&l=${layerName}`;
      tag.addEventListener("load", () => {
        tagLoaded = true;
        refresh();
      }, { once: true });
      document.head.append(tag);
    }
    if (!tagLoaded) return;
    if (!tagConfigured) {
      tagConfigured = true;
      gtag("consent", "update", { analytics_storage: "granted" });
      gtag("js", new Date());
      gtag("config", measurementId, tagDefaults);
    }
    if (!pageViewSent) {
      pageViewSent = true;
      send("page_view", { wiz_product: pageProduct });
    }
    for (const [name, fields] of pendingActions.splice(0)) send(name, fields);
  }

  function action(name, fields, target) {
    if (!mayCollect()) return;
    const key = [name, ...Object.values(fields)].join(":");
    const now = performance.now();
    const previous = lastActions.get(target);
    if (previous?.key === key && now - previous.time < 750) return;
    lastActions.set(target, { key, time: now });
    if (tagConfigured) {
      send(name, fields);
    } else if (pendingActions.length < 20) {
      pendingActions.push([name, fields]);
    }
  }

  function downloadFields(link) {
    let url;
    try {
      url = new URL(link.getAttribute("href"), pageLocation);
    } catch {
      return null;
    }
    if (url.origin !== "https://github.com" || url.username || url.password) return null;
    const asset = url.pathname.match(
      /^\/BatchRouter\/([A-Za-z]+Wiz)\/releases\/download\/v[0-9][A-Za-z0-9.+-]{0,48}\/([A-Za-z0-9._+-]{1,160})$/,
    );
    if (!asset || !productByName.has(asset[1])) return null;

    const filename = asset[2].toLowerCase();
    const format = filename.match(/\.(tar\.gz|tar\.xz|tgz|zip|dmg|pkg|exe|msi|deb|rpm|mcpb|crate)$/)?.[1]
      ?? ({ "install.sh": "sh", "install.ps1": "ps1" })[filename];
    if (typeof format !== "string") return null;

    let platform = "unspecified";
    if (/(?:^|[._-])(?:windows|win32|win64|msvc)(?=$|[._-])/.test(filename) || ["exe", "msi", "ps1"].includes(format)) {
      platform = "windows";
    } else if (/(?:^|[._-])(?:macos|darwin)(?=$|[._-])/.test(filename) || ["dmg", "pkg"].includes(format)) {
      platform = "macos";
    } else if (/(?:^|[._-])linux(?=$|[._-])/.test(filename) || ["deb", "rpm"].includes(format)) {
      platform = "linux";
    } else if (["mcpb", "crate", "sh"].includes(format)) {
      platform = "cross-platform";
    }
    return { wiz_product: productByName.get(asset[1]), wiz_platform: platform, wiz_format: format };
  }

  document.addEventListener("click", event => {
    if (!event.isTrusted || !mayCollect()) return;
    const link = event.target?.closest?.("a[href]");
    if (!link) return;
    const fields = downloadFields(link);
    if (fields) action("download_click", fields, link);
  }, true);

  document.addEventListener("wiz:install-copy", event => {
    if (!mayCollect()) return;
    const button = event.target;
    if (!button?.matches?.("button[data-wiz-install-copy]")) return;
    const product = button.dataset.wizProduct;
    const platform = button.dataset.wizOs ?? "unspecified";
    const method = button.dataset.wizMethod;
    if (!productKeys.has(product) || !platforms.has(platform) || !methods.has(method)) return;
    action("install_copy", { wiz_product: product, wiz_platform: platform, wiz_method: method }, button);
  });

  function element(tag, className, text) {
    const node = document.createElement(tag);
    node.className = className;
    if (text) node.textContent = text;
    return node;
  }

  function button(className, label, activate) {
    const node = element("button", className, label);
    node.type = "button";
    node.addEventListener("click", event => {
      if (event.isTrusted) activate();
    });
    return node;
  }

  function explain(container, titleId) {
    const heading = element("h2", "wiz-analytics-heading", "Optional website analytics");
    heading.id = titleId;
    heading.tabIndex = -1;
    const description = element(
      "p", "wiz-analytics-text",
      "Allow Google Analytics to count Wiz page visits, release download clicks and copies of install commands. Change your choice anytime in the footer.",
    );
    const privacy = element("a", "wiz-analytics-policy", "Read our analytics privacy notice");
    privacy.href = privacyUrl;
    container.setAttribute("aria-labelledby", titleId);
    container.append(heading, description, privacy);
    return heading;
  }

  function choices() {
    const row = element("div", "wiz-analytics-choices");
    row.append(
      button("wiz-analytics-choice", "Accept", () => decide("accepted")),
      button("wiz-analytics-choice", "Decline", () => decide("declined")),
    );
    return row;
  }

  const prompt = element("aside", "wiz-analytics wiz-analytics-prompt");
  prompt.hidden = true;
  explain(prompt, "wiz-analytics-prompt-title");
  prompt.append(choices());
  let beforePrompt;
  prompt.addEventListener("focusin", event => {
    if (!prompt.contains(event.relatedTarget)) beforePrompt = event.relatedTarget;
  });

  const settings = element("dialog", "wiz-analytics wiz-analytics-dialog");
  settings.id = "wiz-analytics-settings";
  const settingsHeading = explain(settings, "wiz-analytics-settings-title");
  const status = element("p", "wiz-analytics-status");
  status.setAttribute("role", "status");
  settings.append(status, choices(), button("wiz-analytics-close", "Close", closeSettings));

  const openButton = button("wiz-analytics-settings-button", "Privacy and analytics", () => {
    if (!available() || settingsOpen) return;
    settingsOpen = true;
    if (typeof settings.showModal === "function") {
      settings.showModal();
    } else {
      settings.setAttribute("open", "");
    }
    settingsHeading.focus();
    refresh();
  });
  openButton.hidden = true;
  openButton.setAttribute("aria-haspopup", "dialog");
  openButton.setAttribute("aria-controls", settings.id);
  settingsSlot.append(openButton);
  document.body.append(prompt, settings);

  function closeSettings() {
    if (!settingsOpen) return;
    settingsOpen = false;
    if (typeof settings.close === "function") settings.close();
    else settings.removeAttribute("open");
    if (!openButton.hidden) openButton.focus({ preventScroll: true });
    refresh();
  }

  settings.addEventListener("cancel", event => {
    event.preventDefault();
    closeSettings();
  });

  function decide(next) {
    if (!available()) return;
    choice = next;
    persistChoice();
    refresh();
    if (choice === "declined") clearAnalyticsCookies();
    if (settingsOpen) {
      closeSettings();
    } else {
      const returnFocus = beforePrompt?.isConnected && beforePrompt !== document.body
        ? beforePrompt : document.querySelector("main[tabindex='-1']");
      returnFocus?.focus({ preventScroll: true });
    }
  }

  function refresh() {
    const offered = available();
    const accepted = mayCollect();
    window[disableFlag] = !accepted || !tagLoaded;
    if (!accepted) pendingActions.length = 0;
    openButton.hidden = !offered;
    if (!offered && settingsOpen) closeSettings();
    prompt.hidden = !offered || choice !== null || settingsOpen;
    status.textContent = choice === "accepted" ? "Analytics is on."
      : choice === "declined" ? "Analytics is off." : "Choose whether to allow analytics.";
    startCollection();
  }

  window.addEventListener("online", refresh);
  window.addEventListener("offline", refresh);
  window.addEventListener("pageshow", () => {
    if (!pageOnlyChoice) {
      try {
        choice = parseChoice(window.localStorage.getItem(choiceKey));
      } catch {
        // A choice made in this page remains in memory.
      }
    }
    refresh();
  });
  window.addEventListener("storage", event => {
    if (event.key !== choiceKey && event.key !== null) return;
    pageOnlyChoice = false;
    choice = parseChoice(event.newValue);
    refresh();
    if (choice !== "accepted") clearAnalyticsCookies();
  });
  refresh();
})();
