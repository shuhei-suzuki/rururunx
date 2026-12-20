// rrx cockpit page.
//
// Every external string (titles, paths, names, reasons) is inserted as text
// through `text`, which shows control characters as escapes. The page holds
// the view token in memory only and keeps no browser storage.
"use strict";

(() => {
  const BUILD = document.querySelector('meta[name="rrx-build"]').getAttribute("content");
  const SUBPROTOCOL = "rrx-cockpit." + BUILD;
  const OVERVIEW_INTERVAL_MS = 2000;
  const OVERVIEW_HIDDEN_INTERVAL_MS = 10000;
  // How often the shown terminal rows are checked against their observation
  // TTL, independently of overview reads.
  const TERMINAL_EXPIRY_CHECK_MS = 1000;
  // The most pages one snapshot can take: the server's snapshot bound
  // (COCKPIT_SNAPSHOT_BYTES) divided by its page bound
  // (COCKPIT_OVERVIEW_PAGE_BYTES), rounded up, plus one.
  const OVERVIEW_PAGES = 129;
  // How long a view kept after logout waits for the outcome of a delivery
  // that was in flight at the click.
  const LOGOUT_LATE_MS = 10000;
  const TARGET_TOKEN = /^[0-9a-f]{64}$/;
  const TERM_FONT = 'Menlo, Monaco, "Courier New", monospace';
  const encoder = new TextEncoder();

  // The tab's authority. Nothing here is written to any storage.
  //
  // `generation` advances whenever the session ends locally (logout,
  // `pagehide`, a refusal that ends it). Every asynchronous continuation
  // (an HTTP reply, a timer) records the generation it started in and
  // changes the page only while that generation is still current, so a late
  // reply never brings back a token, a list or a poll.
  const session = {
    token: null,
    generation: 0,
    label: "",
    inputEligible: false,
    pendingInputBytes: 0,
    inputFrameBytes: 0,
  };

  const $ = (id) => document.getElementById(id);

  // Show control and format characters as escapes so their effect is visible.
  const CONTROL = /[\u0000-\u001f\u007f-\u009f\u061c\u200b-\u200f\u202a-\u202e\u2066-\u2069\ufeff]/g;

  function visible(value) {
    return String(value).replace(CONTROL, (c) => {
      const point = c.charCodeAt(0);
      const hex = point.toString(16);
      return point <= 0xff ? "\\x" + hex.padStart(2, "0") : "\\u{" + hex.padStart(4, "0") + "}";
    });
  }

  function text(node, value) {
    node.textContent = visible(value);
    return node;
  }

  function el(tag, className, value) {
    const node = document.createElement(tag);
    if (className) {
      node.className = className;
    }
    if (value !== undefined) {
      text(node, value);
    }
    return node;
  }

  function setStatus(id, value) {
    text($(id), value);
  }

  function reasonOf(value, status) {
    if (value && typeof value.error === "string") {
      return value.error;
    }
    return "http_" + status;
  }

  function duration(ms) {
    if (typeof ms !== "number" || !Number.isFinite(ms) || ms < 0) {
      return "unknown";
    }
    const seconds = Math.floor(ms / 1000);
    if (seconds < 60) {
      return seconds + "s";
    }
    const minutes = Math.floor(seconds / 60);
    if (minutes < 60) {
      return minutes + "m " + (seconds % 60) + "s";
    }
    const hours = Math.floor(minutes / 60);
    if (hours < 48) {
      return hours + "h " + (minutes % 60) + "m";
    }
    return Math.floor(hours / 24) + "d " + (hours % 24) + "h";
  }

  function clock(ms) {
    if (typeof ms !== "number" || !Number.isFinite(ms)) {
      return "unknown";
    }
    return new Date(ms).toLocaleString();
  }

  // The largest time a JavaScript Date holds, in seconds since the epoch.
  const MAX_DATE_SECONDS = 8.64e12;

  // A time in whole seconds since the epoch as a local clock time; any other
  // value as it is. 0 stays a number: it is no output time, not 1970.
  function epochClock(seconds) {
    return Number.isSafeInteger(seconds) && seconds > 0 && seconds <= MAX_DATE_SECONDS
      ? clock(seconds * 1000) : String(seconds);
  }

  // ---- HTTP ----

  // A request with the token its caller started with, never the token of a
  // later moment.
  async function api(path, body, token, keepalive) {
    const headers = { "Content-Type": "application/json", "X-Rrx-Build": BUILD };
    if (token) {
      headers.Authorization = "Bearer " + token;
    }
    let response;
    try {
      response = await fetch(path, {
        method: "POST",
        headers,
        body: JSON.stringify(body),
        cache: "no-store",
        credentials: "omit",
        redirect: "error",
        referrerPolicy: "no-referrer",
        keepalive: keepalive === true,
      });
    } catch (_) {
      return { status: 0, value: { error: "cockpit_unreachable" } };
    }
    let value = null;
    try {
      value = await response.json();
    } catch (_) {
      value = null;
    }
    return { status: response.status, value };
  }

  // The authority a continuation starts with.
  function started() {
    return { token: session.token, generation: session.generation };
  }

  // Whether the session a continuation started with is still the tab's.
  function current(at) {
    return at.generation === session.generation && session.token !== null;
  }

  // A refusal that ends the tab's session. Callers check `current` first.
  function sessionRefused(status, value) {
    if (status === 401) {
      clearSession("The session ended or was revoked (unauthorized). Run `rrx cockpit open` for a new launch code.");
      return true;
    }
    if (status === 409 && reasonOf(value, status) === "reload_required") {
      clearSession("This page belongs to another cockpit build (reload_required). Run `rrx cockpit open` again.");
      return true;
    }
    return false;
  }

  // ---- Session ----

  async function start() {
    // The code is taken from the fragment and the fragment is removed before
    // page setup runs. The code is never stored.
    const code = location.hash.length > 1 ? location.hash.slice(1) : "";
    if (location.hash) {
      history.replaceState(null, "", location.pathname + location.search);
    }
    installPalette();
    bindPage();
    if (!code) {
      setStatus("status", "No launch code. Run `rrx cockpit open` to open a session.");
      return;
    }
    const generation = session.generation;
    setStatus("status", "Exchanging the launch code.");
    const { status, value } = await api("/api/session", { code }, null);
    if (generation !== session.generation) {
      // The page was hidden during the exchange: the session it opened is
      // ended unused and nothing of it is kept or shown.
      if (status === 200 && value && typeof value.token === "string") {
        endQuietly(value.token);
      }
      return;
    }
    if (status !== 200 || !value || typeof value.token !== "string") {
      setStatus("status", "The launch code was refused (" + reasonOf(value, status) + "). Run `rrx cockpit open` again.");
      return;
    }
    session.token = value.token;
    session.label = typeof value.label === "string" ? value.label : "";
    session.inputEligible = value.input_eligible === true;
    session.pendingInputBytes = Number.isInteger(value.pending_input_bytes) ? value.pending_input_bytes : 0;
    session.inputFrameBytes = Number.isInteger(value.input_frame_bytes) ? value.input_frame_bytes : 0;
    renderSession();
    setStatus("status", "Session open. Match the label with the one `rrx cockpit open` printed.");
    clearInterval(overview.expiry);
    overview.expiry = setInterval(checkTerminals, TERMINAL_EXPIRY_CHECK_MS);
    pollOverview();
  }

  function renderSession() {
    const open = session.token !== null;
    text($("session-label"), open ? session.label : "none");
    text($("session-input"), open ? (session.inputEligible ? "input eligible" : "view only") : "no session");
    $("logout").disabled = !open;
    $("ghostty-discover").disabled = !open;
    updatePaneControls();
  }

  // Ends the tab's authority at once: the token is forgotten, the generation
  // advances, and the lists that open views or send requests are removed.
  function retireSession() {
    session.generation += 1;
    session.token = null;
    session.label = "";
    session.inputEligible = false;
    if (logoutReport) {
      releaseLogoutSocket(logoutReport);
    }
    clearTimeout(overview.timer);
    overview.timer = 0;
    clearInterval(overview.expiry);
    overview.expiry = 0;
    overview.terminals = null;
    overview.live = "";
    overview.focus = null;
    overview.last = null;
    overview.tasks = new Map();
    ghosttyShown.value = null;
    $("overview").replaceChildren();
    $("terminals").replaceChildren();
    $("ghostty-list").replaceChildren();
    $("banner").hidden = true;
    setStatus("overview-freshness", "");
    setStatus("ghostty-status", "");
  }

  function clearSession(message) {
    retireSession();
    endPane("session ended");
    renderSession();
    setStatus("status", message);
  }

  // Ends the session on the server without waiting, as on `pagehide`.
  function endQuietly(token) {
    fetch("/api/session/end", {
      method: "POST",
      keepalive: true,
      headers: { "Content-Type": "application/json", "X-Rrx-Build": BUILD, Authorization: "Bearer " + token },
      body: "{}",
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
    }).catch(() => {});
  }

  // The session is retired locally at the click, so no view, poll or input
  // starts after it. The deliveries in flight in this tab at the click are
  // copied into the logout report first. The connected view is held, not
  // closed: it stops drawing and taking input, and its connection stays
  // until the reply to the end request, so `delivery` and `revoked` on the
  // view can still report outcomes. The view ends after that reply.
  async function logout() {
    if (!session.token) {
      return;
    }
    const token = session.token;
    const report = startLogoutReport();
    retireSession();
    const generation = session.generation;
    holdPane("the session is ending");
    renderSession();
    setStatus("status", "Ending the session; waiting for the deliveries in flight.");
    const { status, value } = await api("/api/session/end", {}, token, true);
    if (generation !== session.generation) {
      return;
    }
    if (status === 200 && value && Array.isArray(value.deliveries)) {
      reportResults(report, value.deliveries);
      report.state = "ended";
      setStatus("status", "Session ended.");
    } else {
      report.state = "unconfirmed";
      report.reason = reasonOf(value, status);
      setStatus("status", "The end of the session could not be confirmed (" + report.reason + "). The token is forgotten; the server may keep the session until it expires or is revoked.");
    }
    keepLogoutSocket(report);
    endPane("session ended");
    renderLogoutReport(report);
  }

  // ---- Logout report ----
  //
  // The deliveries of a logout are the union of those in flight in this tab
  // at the click, those `revoked` lists and those the end reply lists. Each
  // shows its confirmed outcome (a `delivery` or `refused` on the view, an
  // entry of `revoked` or of the reply) or, without one, that it may still
  // arrive. Whatever order the results arrive in, a delivery in flight at the
  // click is never shown as absent. After the view ends, its connection is
  // kept until `revoked` arrives, at most LOGOUT_LATE_MS, and its late
  // results change this report and nothing else.
  let logoutReport = null;

  function startLogoutReport() {
    const report = {
      connection: pane.connectionId,
      entries: new Map(),
      // "waiting", "ended" (the end reply listed the deliveries) or
      // "unconfirmed" (the end request failed, for `reason`).
      state: "waiting",
      reason: "",
      socket: null,
      timer: 0,
      node: el("li"),
    };
    if (pane.inFlight && pane.connectionId !== null) {
      reportEntry(report, pane.connectionId, pane.inFlight.id, null);
    }
    logoutReport = report;
    $("pane-deliveries").append(report.node);
    renderLogoutReport(report);
    return report;
  }

  // Adds a delivery; a confirmed outcome replaces "no outcome yet" only.
  function reportEntry(report, connection, id, outcome) {
    if (typeof connection !== "string" || !Number.isInteger(id)) {
      return;
    }
    const key = connection + " " + id;
    const entry = report.entries.get(key);
    if (!entry) {
      report.entries.set(key, { connection, id, outcome });
    } else if (entry.outcome === null) {
      entry.outcome = outcome;
    }
  }

  function reportResults(report, results) {
    for (const result of results) {
      if (result && typeof result === "object") {
        reportEntry(report, result.connection_id, result.delivery_id, outcomeText(result));
      }
    }
  }

  function renderLogoutReport(report) {
    const lines = [];
    for (const entry of report.entries.values()) {
      const outcome = entry.outcome === null ? "no outcome reported: may still arrive" : entry.outcome;
      lines.push(el("li", "", "delivery " + entry.id + " on connection " + entry.connection + ": " + outcome));
    }
    let head;
    if (report.state === "waiting") {
      head = "Deliveries at logout: waiting for the server.";
    } else if (report.state === "ended" && report.socket !== null) {
      // The view's final list (`revoked`) has not arrived yet.
      head = lines.length > 0 ? "Deliveries at logout (waiting for the view's final list):" : "Deliveries at logout: waiting for the view's final list.";
    } else if (report.state === "ended") {
      head = lines.length > 0 ? "Deliveries at logout:" : "No delivery was in flight at logout.";
    } else {
      const unknown = lines.length > 0 ? ":" : ": a delivery in flight, if any, may still arrive.";
      head = "Deliveries at logout could not be confirmed (" + report.reason + ")" + unknown;
    }
    const list = el("ul");
    list.append(...lines);
    report.node.replaceChildren(el("div", lines.length > 0 ? "" : "muted", head), list);
  }

  // Keeps the held view's connection past the end of the view until its
  // `revoked` arrives (or LOGOUT_LATE_MS), whatever the report holds now: a
  // delivery the server settled before the end request is listed only in
  // `revoked`, so the result must not depend on whether the end reply or
  // `revoked` comes first.
  function keepLogoutSocket(report) {
    const open = pane.socket !== null && pane.socket.readyState === WebSocket.OPEN;
    if (!open) {
      return;
    }
    report.socket = pane.socket;
    report.timer = setTimeout(() => {
      releaseLogoutSocket(report);
      renderLogoutReport(report);
    }, LOGOUT_LATE_MS);
  }

  function releaseLogoutSocket(report) {
    clearTimeout(report.timer);
    report.timer = 0;
    const socket = report.socket;
    report.socket = null;
    if (socket && (socket.readyState === WebSocket.CONNECTING || socket.readyState === WebSocket.OPEN)) {
      socket.close(1000);
    }
  }

  // A message on the kept connection after its view ended. It changes only
  // the report.
  function lateMessage(report, data) {
    let message;
    try {
      message = JSON.parse(data);
    } catch (_) {
      return;
    }
    if (!message || typeof message !== "object") {
      return;
    }
    if (message.type === "delivery" && message.connection_id === report.connection) {
      reportEntry(report, report.connection, message.delivery_id, outcomeText(message));
    } else if (message.type === "refused" && Number.isInteger(message.delivery_id)) {
      const reason = typeof message.reason === "string" ? message.reason : "unknown";
      reportEntry(report, report.connection, message.delivery_id, "refused (" + reason + ")");
    } else if (message.type === "revoked") {
      // Only `revoked` (or LOGOUT_LATE_MS) releases the connection: it may
      // list a delivery that no earlier message named.
      reportResults(report, Array.isArray(message.deliveries) ? message.deliveries : []);
      releaseLogoutSocket(report);
    } else {
      return;
    }
    renderLogoutReport(report);
  }

  // ---- Overview ----

  // `last` is the last snapshot shown, kept to show it with its age when a
  // later read fails. A poll starts only after the previous one has ended
  // (`busy`) and its interval has passed. `terminals` are the terminal items
  // drawn last and `live` how many of their rows were current when drawn;
  // the `expiry` interval redraws them when that number changes, so a row
  // past its TTL loses its inferred state and View even while reads are
  // pending, failing or dropped. `tasks` are the Task items of the snapshot
  // drawn last, by Task ID: a worktree that lists its candidates by Task ID
  // shows them from there.
  const overview = {
    timer: 0, busy: false, focus: null, last: null, expiry: 0, terminals: null, live: "", tasks: new Map(),
  };

  // The Ghostty Discover reply drawn last, apart from the overview state: a
  // Discover reply is never joined with an overview.
  const ghosttyShown = { value: null, refusal: null, live: false, count: 0 };

  function scheduleOverview() {
    clearTimeout(overview.timer);
    overview.timer = setTimeout(pollOverview, document.hidden ? OVERVIEW_HIDDEN_INTERVAL_MS : OVERVIEW_INTERVAL_MS);
  }

  async function pollOverview() {
    if (!session.token || overview.busy) {
      return;
    }
    const at = started();
    overview.busy = true;
    try {
      const result = await readOverview(at);
      if (!current(at)) {
        return;
      }
      if (result.changed) {
        // The snapshot changed during the read: the rows read are dropped
        // and the shown snapshot stays until a later poll reads one whole.
        const kept = overview.last ? freshness(overview.last, null) + " " : "";
        setStatus("overview-freshness", kept + "The latest read was dropped: the snapshot changed while it was read.");
      } else if (result.ok) {
        overview.last = result.page;
        renderOverview(result.page, null);
      } else if (!sessionRefused(result.status, result.value)) {
        renderOverviewRefusal(reasonOf(result.value, result.status));
      }
    } finally {
      overview.busy = false;
      if (current(at)) {
        scheduleOverview();
      }
    }
  }

  // Read one snapshot in one poll, from its first page until a page has no
  // `next`, at most OVERVIEW_PAGES pages; a snapshot with more is shown as
  // partial. No cursor is kept between polls. The server answers a cursor of
  // another revision from its first item, the Projects scope, so a later
  // page that begins with that scope means the snapshot changed during the
  // read: the read is dropped (`changed`) and rows of two revisions are never
  // combined. Each row keeps the time its page arrived.
  async function readOverview(at) {
    const entries = [];
    let cursor = null;
    let banner = null;
    for (let pages = 1; pages <= OVERVIEW_PAGES; pages += 1) {
      const { status, value } = await api("/api/overview", { cursor, focus_project: overview.focus }, at.token);
      if (!current(at)) {
        return { ok: false, status: 0, value: null };
      }
      if (status !== 200 || !value || !Array.isArray(value.items)) {
        return { ok: false, status, value };
      }
      const first = value.items[0];
      if (cursor !== null && first && first.kind === "scope" && first.scope === "projects") {
        return { ok: true, changed: true };
      }
      const received = Date.now();
      if (cursor === null && Array.isArray(value.terminals)) {
        for (const item of value.terminals) {
          entries.push({ item, received });
        }
      }
      for (const item of value.items) {
        entries.push({ item, received });
      }
      banner = typeof value.banner === "string" ? value.banner : null;
      if (typeof value.next !== "string") {
        return { ok: true, page: { banner, entries, complete: true, pages, received } };
      }
      cursor = value.next;
    }
    return { ok: true, page: { banner, entries, complete: false, pages: OVERVIEW_PAGES, received: Date.now() } };
  }

  const BANNERS = {
    rrxd_absent: "rrxd is not running (rrxd_absent). Start it with `rrx serve`; terminals are still listed.",
    rrxd_unavailable: "rrxd is unavailable (rrxd_unavailable): discovery failed or timed out.",
    rrxd_unreachable: "rrxd is unreachable (rrxd_unreachable): a request timed out or failed. Statuses are unknown until they are read again.",
  };

  // A failed read keeps the last page on screen, drawn again so its ages
  // are current, and says when that page was read.
  function renderOverviewRefusal(reason) {
    const failure = { reason, at: Date.now() };
    if (overview.last) {
      renderOverview(overview.last, failure);
      return;
    }
    const banner = $("banner");
    banner.hidden = false;
    text(banner, "The overview is unavailable (" + reason + ").");
    setStatus("overview-freshness", "No overview has been read. The latest read failed at " + new Date(failure.at).toLocaleTimeString() + ".");
  }

  function shown(value) {
    if (value && typeof value === "object") {
      if (value.is === "value") {
        return { ok: true, value: value.value, text: String(value.value) };
      }
      if (value.is === "withheld") {
        return { ok: false, value: null, text: "withheld (" + value.reason + ")" };
      }
      if (value.is === "absent") {
        return { ok: false, value: null, text: "absent" };
      }
    }
    return { ok: false, value: null, text: "unknown" };
  }

  function phaseText(phase) {
    const field = shown(phase);
    if (!field.ok) {
      return field.text;
    }
    const value = field.value;
    if (value && value.stored && typeof value.stored.name === "string") {
      return value.stored.name;
    }
    if (value && value.pipeline_step) {
      return "pipeline " + value.pipeline_step.kind + " (" + value.pipeline_step.state + ")";
    }
    return "unknown";
  }

  function runtimeText(field) {
    return field.ok ? field.text + " (runtime)" : field.text === "unknown" ? "unknown" : "unknown (" + field.text + ")";
  }

  function sourceText(field, format = String) {
    if (!field) {
      return "unknown";
    }
    switch (field.is) {
      case "runtime":
      case "operator_confirmed":
        return format(field.value) + " (" + field.is + ")";
      case "inferred": {
        const time = Number.isFinite(field.observed_at_ms) ? " · " + clock(field.observed_at_ms) : "";
        return format(field.value) + " (inferred · " + field.rule_id + time + ")";
      }
      case "ambiguous": {
        // The count is always sent; the candidates are listed here or the
        // reason says why and where they are not.
        const count = Number.isSafeInteger(field.count) ? field.count + " candidates" : "several candidates";
        if (Array.isArray(field.candidates)) {
          const shownCandidate = (candidate) => candidate === null || candidate === undefined ? "unknown" : format(candidate);
          // A list cut by the byte limit shows the candidates that fit,
          // the full count and the reason.
          const cut = field.candidates.length < field.count && field.reason ? " (" + field.reason + ")" : "";
          return "ambiguous · " + count + ": " + field.candidates.map(shownCandidate).join(", ") + cut;
        }
        return "ambiguous · " + count + (field.reason ? " (" + field.reason + ")" : "");
      }
      case "unregistered":
        return "unregistered";
      case "unknown":
      case "unavailable":
        return field.is + (field.reason ? " (" + field.reason + ")" : "");
      default:
        return "unknown";
    }
  }

  function inferredText(value, rule) {
    return sourceText({ is: "inferred", value, rule_id: rule });
  }

  function scopeKey(scope) {
    if (scope === "projects") {
      return "projects";
    }
    if (scope && typeof scope.goals === "string") {
      return "goals:" + scope.goals;
    }
    if (scope && Array.isArray(scope.tasks)) {
      return "tasks:" + scope.tasks[0] + ":" + scope.tasks[1];
    }
    return "other";
  }

  const STATUS_CLASS = {
    active: "status-active",
    waiting_for_human: "status-waiting_for_human",
    stopped: "status-stopped",
    failed: "status-failed",
    unknown: "status-unknown",
  };

  // When rrxd observed a row, as a clock time. A relative "ago" would freeze
  // between renders (a poll discarded by a revision change does not render),
  // so the age is shown relative to the read instead, with the read's time.
  function observed(ageMs, observedAtMs, received) {
    if (typeof observedAtMs === "number") {
      return "observed at " + clock(observedAtMs);
    }
    if (typeof ageMs !== "number") {
      return "observed: unknown";
    }
    return "observed " + duration(ageMs) + " before the read at " + clock(received);
  }

  // A status cell: the status, its reason and when it was observed.
  function statusCell(status, received) {
    const cell = el("td");
    if (!status || typeof status !== "object") {
      cell.append(el("span", "status-unknown", "unknown"));
      return cell;
    }
    const name = typeof status.status === "string" ? status.status : "unknown";
    cell.append(el("span", Object.hasOwn(STATUS_CLASS, name) ? STATUS_CLASS[name] : "status-unknown", name));
    const source = ["not_read", "unreadable", "changed_since_observed", "read_failed"].includes(status.reason)
      ? "unknown" : "runtime";
    cell.append(el("div", "source", source + " · " + status.reason));
    if (typeof status.age_ms === "number") {
      cell.append(el("div", "source", observed(status.age_ms, status.observed_at_ms, received)));
    }
    return cell;
  }

  function scopeNote(item) {
    if (!item) {
      return null;
    }
    const parts = [];
    if (item.issue) {
      parts.push(item.issue);
    }
    if (item.unknown) {
      parts.push("unknown (" + item.unknown + ")");
    }
    if (typeof item.invalid_rows === "number" && item.invalid_rows > 0) {
      parts.push(item.invalid_rows + " invalid rows not shown");
    }
    return parts.length > 0 ? parts.join(" · ") : null;
  }

  function freshness(page, failure) {
    const partial = page.complete ? "" : " Partial: only the first " + page.pages + " pages of the snapshot were read; later rows are not shown.";
    const read = new Date(page.received).toLocaleTimeString();
    if (!failure) {
      return "Read at " + read + "." + partial;
    }
    return "The latest read failed at " + new Date(failure.at).toLocaleTimeString() + " (" + failure.reason + "). Shown: the last successful read, at " + read + " (" + duration(Date.now() - page.received) + " ago)." + partial;
  }

  function renderOverview(page, failure) {
    const banner = $("banner");
    if (failure) {
      banner.hidden = false;
      text(banner, "The overview is unavailable (" + failure.reason + "). The rows below are from the last successful read.");
    } else if (page.banner) {
      banner.hidden = false;
      text(banner, Object.hasOwn(BANNERS, page.banner) ? BANNERS[page.banner] : page.banner);
    } else {
      banner.hidden = true;
    }
    const scopes = new Map();
    const projects = new Map();
    const goals = new Map();
    const tasks = [];
    const terminals = [];
    // The time each row's page arrived.
    const when = new Map();
    for (const { item, received } of page.entries) {
      if (!item || typeof item !== "object") {
        continue;
      }
      when.set(item, received);
      if (item.kind === "scope") {
        scopes.set(scopeKey(item.scope), item);
      } else if (item.kind === "project") {
        projects.set(item.id, item);
      } else if (item.kind === "goal") {
        goals.set(item.project + ":" + item.id, item);
      } else if (item.kind === "task") {
        tasks.push(item);
      } else if (item.kind === "terminal" || item.kind === "tmux_server" || item.kind === "terminals_partial" ||
          item.kind === "worktree" || item.kind === "terminal_binding") {
        // A closed pane's binding row keeps its stored Goal and Issue on the
        // page, stale or unknown with its reason.
        terminals.push(item);
      }
    }
    const nodes = [];
    const projectsNote = scopeNote(scopes.get("projects"));
    if (projectsNote) {
      nodes.push(el("p", "note", "Projects: " + projectsNote));
    }
    for (const project of projects.values()) {
      nodes.push(renderProject(project, scopes, goals, tasks, when));
    }
    if (projects.size === 0) {
      nodes.push(el("p", "muted", "No Projects have been read."));
    }
    $("overview").replaceChildren(...nodes);
    setStatus("overview-freshness", freshness(page, failure));
    overview.tasks = new Map();
    for (const task of tasks) {
      if (typeof task.id === "string") {
        overview.tasks.set(task.id, task);
      }
    }
    renderTerminals(terminals);
  }

  function renderProject(project, scopes, goals, tasks, when) {
    const box = el("section", "project");
    const details = project.details || {};
    const name = shown(details.name);
    const head = el("div", "project-head");
    head.append(el("h3", "", name.ok ? runtimeText(name) : "Project " + project.id + " · " + runtimeText(name)));
    head.append(el("span", "source", "state " + (project.state ? project.state + " (runtime)" : "unknown")));
    const focus = el("button", "", overview.focus === project.id ? "Reading first" : "Read first");
    focus.type = "button";
    focus.addEventListener("click", (event) => {
      if (!event.isTrusted) {
        return;
      }
      overview.focus = overview.focus === project.id ? null : project.id;
      clearTimeout(overview.timer);
      pollOverview();
    });
    head.append(focus);
    box.append(head);
    box.append(el("p", "meta", "root " + runtimeText(shown(details.root)) + " · base " + runtimeText(shown(details.base_branch))));
    box.append(el("p", "meta", observed(project.age_ms, project.observed_at_ms, when.get(project))));
    if (project.blocked_reason) {
      box.append(el("p", "note", "blocked (runtime) · " + project.blocked_reason));
    }
    if (project.withheld) {
      box.append(el("p", "note", "withheld (" + project.withheld + ")"));
    }
    if (project.unknown) {
      box.append(el("p", "note", "unknown (" + project.unknown + ")"));
    }
    const goalsNote = scopeNote(scopes.get("goals:" + project.id));
    if (goalsNote) {
      box.append(el("p", "note", "Goals: " + goalsNote));
    }

    const projectGoals = [...goals.values()].filter((goal) => goal.project === project.id);
    if (projectGoals.length > 0) {
      const table = el("table");
      table.append(headerRow(["Goal", "Status", "Human waits"]));
      for (const goal of projectGoals) {
        const row = el("tr");
        const title = shown(goal.title);
        const missing = goal.withheld ? "unknown (withheld " + goal.withheld + ")" : runtimeText(title);
        row.append(el("td", "", title.ok ? runtimeText(title) : "Goal " + goal.id + " · " + missing));
        row.append(statusCell(goal.status, when.get(goal)));
        row.append(el("td", "", typeof goal.human_waits === "number" ? goal.human_waits + " (runtime)" : "unknown"));
        table.append(row);
        const tasksNote = scopeNote(scopes.get("tasks:" + project.id + ":" + goal.id));
        if (tasksNote) {
          const noteRow = el("tr");
          const cell = el("td", "note", "Tasks: " + tasksNote);
          cell.colSpan = 3;
          noteRow.append(cell);
          table.append(noteRow);
        }
      }
      box.append(table);
    }

    // Tasks grouped by the worktree their location names. Tasks whose
    // worktree is not known are listed apart, by the reason, and are never
    // candidates for one worktree.
    const worktrees = new Map();
    const unplaced = new Map();
    for (const task of tasks.filter((task) => task.project === project.id)) {
      const worktree = task.details ? shown(task.details.worktree) : shown(null);
      const groups = worktree.ok ? worktrees : unplaced;
      const missing = !task.details && task.withheld ? "withheld (" + task.withheld + ")" : worktree.text;
      const key = worktree.ok ? worktree.text : "Worktree " + missing;
      if (!groups.has(key)) {
        groups.set(key, []);
      }
      groups.get(key).push(task);
    }
    for (const [path, members] of worktrees) {
      box.append(renderWorktree(path, members, goals, when, true));
    }
    for (const [label, members] of unplaced) {
      box.append(renderWorktree(label, members, goals, when, false));
    }
    return box;
  }

  function headerRow(names) {
    const row = el("tr");
    for (const name of names) {
      row.append(el("th", "", name));
    }
    return row;
  }

  // `known` is whether `path` is a worktree the Tasks name. Only then are
  // several Tasks candidates for the same worktree.
  function renderWorktree(path, members, goals, when, known) {
    const box = el("div", "worktree");
    box.append(el("h4", "", known ? path + " (runtime)" : path));
    if (!known) {
      box.append(el("p", "note", "The worktree of these Tasks is not known; they are not attributed to a worktree."));
    } else if (members.length > 1) {
      box.append(el("p", "note", "ambiguous: " + members.length + " Tasks name this worktree; all are listed"));
    }
    const table = el("table");
    table.append(headerRow(["Goal / Task", "Phase", "Issue", "Branch", "Status", "Agent", "Model", "PR", "Last update"]));
    for (const task of members) {
      const details = task.details;
      const goal = goals.get(task.project + ":" + task.goal);
      const goalTitle = goal ? shown(goal.title) : shown(null);
      const row = el("tr");
      const name = el("td");
      name.append(el("div", "", goalTitle.ok ? runtimeText(goalTitle) : "Goal " + task.goal + " (runtime)"));
      const title = details ? shown(details.title) : shown(null);
      const missing = task.withheld ? "withheld " + task.withheld : title.text;
      name.append(el("div", "source", title.ok ? runtimeText(title) : "Task " + task.id + " · unknown (" + missing + ")"));
      row.append(name);
      const phase = details ? phaseText(details.phase) : "unknown";
      row.append(el("td", "", runtimeText({ ok: shown(details && details.phase).ok, text: phase })));
      row.append(el("td", "", details && typeof details.issue === "number" ? "#" + details.issue + " (runtime)" : "unknown"));
      row.append(el("td", "", runtimeText(shown(details && details.branch))));
      row.append(statusCell(task.status, when.get(task)));
      row.append(el("td", "", "unavailable"));
      row.append(el("td", "", "unavailable"));
      row.append(el("td", "", "unavailable"));
      const updated = el("td");
      if (details && typeof details.updated_at === "number") {
        updated.append(el("div", "", clock(details.updated_at) + " (runtime)"));
      } else {
        updated.append(el("div", "", "unknown"));
      }
      if (details) {
        updated.append(el("div", "source", "location (runtime) · " + details.location_source));
      }
      row.append(updated);
      table.append(row);
    }
    box.append(table);
    return box;
  }

  function associatedFields(association) {
    const value = association && typeof association === "object" ? association : {};
    const phase = sourceText(value.phase, (candidate) => {
      const object = typeof candidate === "object" ? candidate : {};
      const name = phaseText(object.value ? { is: "value", value: object.value } : null);
      return value.phase.is === "ambiguous" ? "Task " + object.task + " · " + name : name;
    });
    return [
      ["project", sourceText(value.project)],
      ["worktree", sourceText(value.worktree)],
      ["goal", sourceText(value.goal)],
      ["task", sourceText(value.task)],
      ["phase", phase],
      ["issue", sourceText(value.issue, (issue) => "#" + issue)],
      ["branch", sourceText(value.branch)],
      // Each terminal keeps its own worktree attribution, including the
      // ambiguity and count, even when its group shows another terminal's.
      ["worktree tasks", sourceText(value.worktree_task, (task) => "Task " + (typeof task === "object" ? task.id : task))],
    ];
  }

  function terminalFields(item) {
    if (item.kind === "tmux_server") {
      const state = inferredText(item.state, "tmux_socket_inventory");
      return [
        ["server", inferredText(item.server, "tmux_socket_inventory")],
        ["state", item.reason ? state + " · " + item.reason : state],
      ];
    }
    return [
      ["server", inferredText(item.server, "tmux_socket_inventory")],
      ...["session", "window", "title", "cwd"].map((name) => [name, inferredText(item[name], "tmux_list_panes")]),
      ...associatedFields(item.association),
      ...["agent", "state"].map((name) => [name, sourceText(item[name])]),
      ["last_activity", sourceText(item.last_activity, epochClock)],
      ["elapsed_seconds", sourceText(item.elapsed_seconds)],
      ["model", "unavailable"],
      ["PR", "unavailable"],
    ];
  }

  // An Issue number arrives as a decimal string, so a browser whose Number
  // is f64 shows every u64 exactly.
  function bindingIssue(issue) {
    if (issue === null || issue === undefined) {
      return "none";
    }
    return typeof issue === "string" && /^[0-9]+$/.test(issue) ? "#" + issue : "unknown";
  }

  function bindingText(value) {
    return value === null || value === undefined ? "none" : String(value);
  }

  // The display of a terminal whose observation has expired: what it showed
  // is no longer verified, so a binding becomes stale (or stays unknown) and
  // no binding becomes unknown; it is never shown as having none.
  function expiredBinding(binding, reason = "observation_stale") {
    if (!binding || typeof binding !== "object") {
      return { state: "unknown", reason };
    }
    if (binding.state !== "operator_confirmed" && binding.state !== "stale") {
      return binding;
    }
    return Object.assign({}, binding, {
      state: "stale",
      reason,
      current: { target: "unverified", worktree: null, worktree_key: null },
    });
  }

  // A binding is shown in exactly one state: operator_confirmed, stale (with
  // the stored and current values) or unknown (with its reason). No binding
  // object means a complete list had none for this terminal.
  function showBinding(container, binding, candidate) {
    if (typeof candidate === "string" && /^[A-Z2-7]{8}$/.test(candidate)) {
      container.append(el("div", "meta", "Candidate code · " + candidate));
    }
    if (!binding || typeof binding !== "object") {
      return;
    }
    const known = typeof binding.id === "string" && typeof binding.version === "string" &&
      /^[0-9]+$/.test(binding.version);
    const head = known ? "Binding " + binding.id + " · version " + binding.version : "Binding";
    const reason = typeof binding.reason === "string" ? binding.reason : "unknown";
    const old = binding.old && typeof binding.old === "object" ? binding.old : null;
    const current = binding.current && typeof binding.current === "object" ? binding.current : null;
    if (binding.state === "operator_confirmed" && known) {
      container.append(el("div", "meta", head + " · operator_confirmed"));
    } else if (binding.state === "stale" && known) {
      container.append(
        el("div", "meta", head + " · stale"),
        el("div", "meta", reason + " · target " + bindingText(current?.target ?? "unknown")),
      );
    } else {
      // An unknown state, or a row that does not read as one of the states.
      const why = binding.state === "unknown" ? reason : "unrecognized_binding";
      container.append(el("div", "meta", head + " · unknown (" + why + ")"));
    }
    if (old) {
      const prefix = binding.state === "operator_confirmed" ? "Bound " : "Previous ";
      if (typeof old.worktree === "string") {
        container.append(el("div", "meta", prefix + "worktree · " + old.worktree));
      }
      if (binding.state === "stale") {
        container.append(el("div", "meta", "Current worktree · " + bindingText(current?.worktree ?? "unknown")));
      }
      container.append(
        el("div", "meta", prefix + "Project · " + bindingText(old.project)),
        el("div", "meta", prefix + "Goal · " + bindingText(old.goal)),
        el("div", "meta", prefix + "Issue · " + bindingIssue(old.issue)),
      );
    }
    if (binding.detail === "overview_byte_limit") {
      container.append(el("div", "meta", "Binding paths and keys · not in this reply (overview_byte_limit)"));
    }
    if (old?.worktree_key || current?.worktree_key) {
      const details = el("details");
      details.append(
        el("summary", "", "Worktree keys"),
        el("pre", "meta", JSON.stringify({
          previous: old?.worktree_key,
          current: current?.worktree_key,
        }, null, 2)),
      );
      container.append(details);
    }
  }

  // The worktree rows of one reply by worktree identity. A worktree with
  // several candidate Tasks sends them once, on its row, not on each terminal.
  function worktreeRows(items) {
    const rows = new Map();
    for (const entry of Array.isArray(items) ? items : []) {
      if (entry && entry.kind === "worktree" && typeof entry.worktree_id === "string") {
        rows.set(entry.worktree_id, entry);
      }
    }
    return rows;
  }

  function candidateText(task) {
    if (!task || typeof task !== "object") {
      return "unknown";
    }
    const phase = sourceText(task.phase, (value) => phaseText({ is: "value", value }));
    return "Task " + task.id + " (runtime) · Goal " + task.goal + " (runtime) · Phase " + phase +
      " · Issue " + sourceText(task.issue, (issue) => "#" + issue) + " · Branch " + sourceText(task.branch) +
      " · Location " + task.location_source + " (runtime)";
  }

  // A candidate named by its Task ID. `tasks` holds the Tasks of the same
  // reply as the worktree row (the overview that carried it), or is null for
  // a reply that carries no Tasks (Ghostty Discover): then only the ID is
  // shown, never details from another reply.
  function taskIdText(id, tasks) {
    if (tasks === null) {
      return "Task " + id + " · details not in this reply";
    }
    const task = tasks.get(id);
    if (!task) {
      return "Task " + id + " · not in the overview pages read";
    }
    const details = task.details || {};
    const phase = details.phase ? phaseText(details.phase) : "unknown";
    return "Task " + id + " (runtime) · Goal " + task.goal + " (runtime) · Phase " +
      runtimeText({ ok: shown(details.phase).ok, text: phase }) +
      " · Issue " + (typeof details.issue === "number" ? "#" + details.issue + " (runtime)" : "unknown") +
      " · Branch " + runtimeText(shown(details.branch)) +
      (details.location_source ? " · Location " + details.location_source + " (runtime)" : "");
  }

  // The group of terminals in one worktree, keyed by the worktree's
  // server-side identity. Terminals without one are grouped by their labels
  // and reasons, which carry no path. `replyTasks` is the `tasks` of
  // taskIdText: the Tasks of the reply that carried `worktrees`, or null.
  function associationGroup(groups, association, tag, worktrees, replyTasks) {
    const value = association && typeof association === "object" ? association : {};
    const id = typeof value.worktree_id === "string" ? value.worktree_id : null;
    const key = id !== null ? "id:" + id : "none:" + JSON.stringify([value.worktree, value.worktree_task && value.worktree_task.is]);
    const path = value.worktree && typeof value.worktree.value === "string" ? value.worktree.value : null;
    if (groups.has(key)) {
      const group = groups.get(key);
      if (group.path === null && path !== null) {
        group.path = path;
        text(group.title, "Worktree " + sourceText(value.worktree));
      }
      return group;
    }
    const box = el(tag, "worktree");
    const row = id !== null ? worktrees.get(id) : undefined;
    const rowPath = row && typeof row.worktree === "string" ? row.worktree : null;
    const title = el("h4", "", path !== null ? "Worktree " + sourceText(value.worktree)
      : rowPath !== null ? "Worktree " + rowPath + " (inferred · git_worktree_root)"
      : id !== null ? "Worktree " + id + " · path not in this reply (overview_byte_limit)"
      : "Worktree " + sourceText(value.worktree));
    box.append(title);
    const tasks = row ? row.tasks : value.worktree_task;
    if (tasks && tasks.is === "runtime") {
      box.append(el("p", "meta", "Worktree attribution · runtime"));
      const list = el("ul", "plain");
      list.append(el("li", "meta", candidateText(tasks.value)));
      box.append(list);
    } else if (tasks && tasks.is === "ambiguous" && Array.isArray(tasks.candidates)) {
      box.append(el("p", "note", "Worktree attribution · ambiguous · " + tasks.candidates.length + " candidates; all are listed"));
      const list = el("ul", "plain");
      for (const task of tasks.candidates) {
        list.append(el("li", "meta", candidateText(task)));
      }
      box.append(list);
    } else if (row && Array.isArray(row.task_ids)) {
      // The candidates are listed by Task ID, described only from the Tasks
      // of the same reply.
      box.append(el("p", "note", "Worktree attribution · " + sourceText(tasks) + " · all are listed by Task ID"));
      const list = el("ul", "plain");
      for (const taskId of row.task_ids) {
        list.append(el("li", "meta", taskIdText(String(taskId), replyTasks)));
      }
      box.append(list);
    } else if (tasks && tasks.is === "ambiguous") {
      box.append(el("p", "note", "Worktree attribution · " + sourceText(tasks) +
        " · the candidate list exceeds one overview reply; only the count is shown"));
    } else {
      box.append(el("p", "meta", "Worktree attribution · " + sourceText(tasks)));
    }
    const items = el(tag === "li" ? "ul" : "div", tag === "li" ? "plain" : "");
    box.append(items);
    const group = { box, items, title, path };
    groups.set(key, group);
    return group;
  }

  // A terminal row is an observation: once its observation TTL has passed
  // (for example while overview reads keep failing and the last page is
  // drawn again), its inferred values are no longer shown, its binding is
  // shown stale or unknown (expiredBinding) and it cannot be opened. A row
  // without a usable time or TTL is treated as expired.
  function currentTerminal(item, now) {
    const age = now - item.observed_at_ms;
    if (Number.isFinite(item.observed_at_ms) && Number.isFinite(item.observation_ttl_ms) &&
        age >= 0 && age < item.observation_ttl_ms) {
      return item;
    }
    return Object.assign({}, item, {
      association: null,
      binding: expiredBinding(item.binding),
      candidate_code: null,
      agent: { is: "unknown", reason: "observation_stale" },
      state: { is: "unknown", reason: "observation_stale" },
      last_activity: { is: "unavailable", reason: "observation_stale" },
      elapsed_seconds: { is: "unknown", reason: "observation_stale" },
      target_token: null,
    });
  }

  // Which terminal rows of `items` are current at `now`, by position: one
  // row expiring while another becomes current changes this even when the
  // number of current rows stays the same.
  function liveTerminals(items, now) {
    let live = "";
    for (const entry of items) {
      if (entry.kind === "terminal") {
        live += currentTerminal(entry, now) === entry ? "1" : "0";
      }
    }
    return live;
  }

  // Redraws the shown terminal rows (tmux and the last Ghostty Discover)
  // once one of them has expired (or, after a clock change, become current
  // again), without waiting for a read.
  function checkTerminals() {
    if (session.token === null) {
      return;
    }
    if (overview.terminals !== null && liveTerminals(overview.terminals, Date.now()) !== overview.live) {
      renderTerminals(overview.terminals);
    }
    if (ghosttyShown.value !== null && ghosttyShown.refusal === null &&
        ghosttyLive(ghosttyShown.value, Date.now()) !== ghosttyShown.live) {
      renderGhostty(ghosttyShown.value, null);
    }
  }

  function renderTerminals(items) {
    const nodes = [];
    const groups = new Map();
    const worktrees = worktreeRows(items);
    const now = Date.now();
    overview.terminals = items;
    overview.live = liveTerminals(items, now);
    let openFields = null;
    for (const entry of items) {
      if (entry.kind === "worktree") {
        continue;
      }
      if (entry.kind === "terminals_partial") {
        const omitted = Number.isInteger(entry.omitted) ? entry.omitted : "some";
        nodes.push(el("p", "note", "Partial: " + omitted + " tmux entries did not fit in the overview and are not shown."));
        continue;
      }
      const item = entry.kind === "terminal" ? currentTerminal(entry, now) : entry;
      const box = el("div", "terminal");
      showBinding(box, item.binding, item.candidate_code);
      if (item.kind === "terminal_binding") {
        nodes.push(box);
        continue;
      }
      const fields = terminalFields(item);
      for (const [name, value] of fields) {
        if (name !== "worktree") {
          box.append(el("div", "meta", name + " · " + value));
        }
      }
      if (item.kind !== "terminal") {
        nodes.push(box);
        continue;
      }
      associationGroup(groups, item.association, "div", worktrees, overview.tasks).items.append(box);
      if (typeof item.target_token !== "string" || !TARGET_TOKEN.test(item.target_token)) {
        continue;
      }
      if (item.target_token === pane.target) {
        openFields = fields;
      }
      const open = el("button", "", "View");
      open.type = "button";
      const target = item.target_token;
      open.addEventListener("click", (event) => {
        // The row may have expired since it was drawn.
        if (event.isTrusted && currentTerminal(entry, Date.now()).target_token === target) {
          openPane(target, fields);
        }
      });
      box.append(open);
    }
    nodes.push(...[...groups.values()].map((group) => group.box));
    if (nodes.length === 0) {
      nodes.push(el("p", "muted", "No tmux sockets or panes found."));
    }
    $("terminals").replaceChildren(...nodes);
    // The open view's header follows each overview: a cleared wait or a
    // changed Project, worktree or branch leaves it too. A pane missing from
    // this overview, or expired in it, shows no fields.
    if (pane.target !== null) {
      setPaneFields(openFields || []);
    }
  }

  function setPaneFields(fields) {
    pane.fields = fields;
    const shown = fields.length > 0
      ? fields.map(([name, value]) => name + "=" + value).join(" ")
      : "(not current in the latest overview; fields unknown)";
    text($("pane-target"), "Target " + pane.target.slice(0, 12) + "… " + shown);
  }

  // ---- xterm.js palette ----

  const LEVELS = [0, 95, 135, 175, 215, 255];
  const ANSI = [
    [46, 52, 54], [204, 0, 0], [78, 154, 6], [196, 160, 0],
    [52, 101, 164], [117, 80, 123], [6, 152, 154], [211, 215, 207],
    [85, 87, 83], [239, 41, 41], [138, 226, 52], [252, 233, 79],
    [114, 159, 207], [173, 127, 168], [52, 226, 226], [238, 238, 236],
  ];

  function paletteRgb(index) {
    if (index < 16) {
      return ANSI[index];
    }
    if (index < 232) {
      const n = index - 16;
      return [LEVELS[Math.floor(n / 36)], LEVELS[Math.floor(n / 6) % 6], LEVELS[n % 6]];
    }
    const v = 8 + 10 * (index - 232);
    return [v, v, v];
  }

  // xterm.js writes its palette into a <style> element that the style-src
  // policy does not apply. The same classes are built here from numbers only
  // and adopted as a constructed stylesheet.
  function installPalette() {
    if (typeof CSSStyleSheet !== "function" || !("adoptedStyleSheets" in document)) {
      return;
    }
    const sheet = new CSSStyleSheet();
    for (let index = 0; index < 256; index += 1) {
      const [r, g, b] = paletteRgb(index);
      const rgb = r + ", " + g + ", " + b;
      sheet.insertRule(".xterm .xterm-fg-" + index + " { color: rgb(" + rgb + "); }", sheet.cssRules.length);
      sheet.insertRule(".xterm .xterm-fg-" + index + ".xterm-dim { color: rgba(" + rgb + ", 0.5); }", sheet.cssRules.length);
      sheet.insertRule(".xterm .xterm-bg-" + index + " { background-color: rgb(" + rgb + "); }", sheet.cssRules.length);
    }
    document.adoptedStyleSheets = [...document.adoptedStyleSheets, sheet];
  }

  function level(v) {
    if (v < 48) {
      return 0;
    }
    if (v < 115) {
      return 1;
    }
    return Math.min(5, Math.floor((v - 35) / 40));
  }

  function distance(a, b) {
    return (a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2 + (a[2] - b[2]) ** 2;
  }

  function nearest256(rgb) {
    const cube = [level(rgb[0]), level(rgb[1]), level(rgb[2])];
    const cubeIndex = 16 + 36 * cube[0] + 6 * cube[1] + cube[2];
    const average = (rgb[0] + rgb[1] + rgb[2]) / 3;
    const grayIndex = Math.min(23, Math.max(0, Math.round((average - 8) / 10)));
    const gray = 8 + 10 * grayIndex;
    if (distance(rgb, [gray, gray, gray]) < distance(rgb, cube.map((n) => LEVELS[n]))) {
      return 232 + grayIndex;
    }
    return cubeIndex;
  }

  // xterm.js applies a direct (24-bit) colour as an inline style attribute,
  // which the style-src policy refuses. Such colours become the nearest
  // palette colour, which xterm.js applies with a class.
  function paletteSgr(params) {
    const parts = params.split(";");
    const out = [];
    for (let i = 0; i < parts.length; i += 1) {
      const part = parts[i];
      const extended = part === "38" || part === "48" || part === "58";
      if (extended && parts[i + 1] === "2" && i + 4 < parts.length) {
        const rgb = [parts[i + 2], parts[i + 3], parts[i + 4]].map((n) => Math.min(255, Number(n) || 0));
        out.push(part, "5", String(nearest256(rgb)));
        i += 4;
      } else if (extended && parts[i + 1] === "5" && i + 2 < parts.length) {
        out.push(part, "5", parts[i + 2]);
        i += 2;
      } else {
        out.push(part);
      }
    }
    return out.join(";");
  }

  // The server sends only printable text, `\n` and SGR. Anything else that
  // reaches the page is removed again before xterm.js parses it.
  const SCREEN = /(\x1b\[[0-9;]*m)|[\u0000-\u0009\u000b-\u001f\u007f-\u009f]/g;

  function screenText(cells) {
    let value = cells.replace(SCREEN, (match, sgr) => (sgr ? "\x1b[" + paletteSgr(sgr.slice(2, -1)) + "m" : ""));
    if (value.endsWith("\n")) {
      value = value.slice(0, -1);
    }
    return value;
  }

  function clampInt(value, low, high) {
    if (!Number.isInteger(value)) {
      return low;
    }
    return Math.min(high, Math.max(low, value));
  }

  // ---- Pane view ----
  //
  // Each view has a generation. Ending a view (revoked, close, logout,
  // pagehide, another view) bumps it, cancels the scheduled render, drops the
  // queued frame and disposes the terminal with its unparsed writes. Every
  // continuation of a view (a WebSocket event, the scheduled render, the
  // completion callback of a terminal write) checks that its generation is
  // still current before it changes anything, so no frame received before
  // the end, however many were queued, is drawn or counted as shown after it.
  //
  // Grants have their own generation. A revoke, a hold, an ended grant and
  // the end of the view bump it; a `grant` reply is adopted only if the
  // request it answers was sent in the current grant generation.
  //
  // A held view (logout) stays connected so the server can report the
  // deliveries in flight, but it draws nothing and takes no input.

  const pane = {
    generation: 0,
    grantGeneration: 0,
    socket: null,
    terminal: null,
    target: null,
    fields: [],
    connectionId: null,
    queued: null,
    render: 0,
    lastFrameId: null,
    shownFrameId: null,
    grant: null,
    // The grant generation of the outstanding `grant_request`, or null.
    grantRequested: null,
    holding: false,
    revoking: false,
    nextDelivery: 1,
    inFlight: null,
    pending: [],
    pendingBytes: 0,
    dropped: 0,
    refused: 0,
    note: "",
  };

  // A connected view that is neither held nor being revoked.
  function paneLive() {
    return pane.socket !== null && pane.socket.readyState === WebSocket.OPEN && pane.connectionId !== null && !pane.holding && !pane.revoking;
  }

  function grantAllowed() {
    return paneLive() && session.token !== null && session.inputEligible && pane.shownFrameId !== null && !pane.inFlight && pane.grantRequested === null;
  }

  function updatePaneControls() {
    const live = paneLive();
    $("pane-grant").disabled = !grantAllowed();
    $("pane-revoke").disabled = !live;
    $("pane-close").disabled = pane.socket === null || pane.holding;
    const input = $("pane-input");
    input.disabled = !(live && pane.grant !== null);
    if (input.disabled) {
      input.value = "";
    }
    let note = "";
    if (pane.grant !== null) {
      note = "Input granted to this pane.";
    } else if (pane.holding) {
      note = "Input disabled: the session is ending.";
    } else if (pane.revoking) {
      note = "Input disabled: revoking.";
    } else if (pane.socket !== null) {
      note = session.inputEligible ? "Input disabled: no grant." : "Input disabled: this session is view only.";
    }
    if (pane.pendingBytes > 0) {
      note += " Waiting to send " + pane.pendingBytes + " bytes.";
    }
    if (pane.refused > 0) {
      note += " Refused locally (queue full): " + pane.refused + " bytes.";
    }
    if (pane.dropped > 0) {
      note += " Dropped unsent: " + pane.dropped + " bytes.";
    }
    setStatus("pane-input-status", note);
  }

  function openPane(target, fields) {
    if (!session.token || !TARGET_TOKEN.test(target)) {
      return;
    }
    if (typeof Terminal !== "function") {
      setStatus("pane-status", "The terminal renderer did not load.");
      return;
    }
    endPane("another view was opened");
    // Bytes the ended view dropped stay visible after the switch.
    const carried = pane.dropped;
    pane.dropped = 0;
    pane.refused = 0;
    $("pane-deliveries").replaceChildren();
    if (carried > 0) {
      $("pane-deliveries").append(el("li", "", "The previous view dropped " + carried + " unsent bytes."));
    }
    const generation = pane.generation;
    const sessionGeneration = session.generation;
    pane.target = target;
    setPaneFields(fields);
    pane.terminal = newTerminal();
    let socket;
    try {
      socket = new WebSocket("ws://" + location.host + "/ws/pane?target_token=" + target, SUBPROTOCOL);
    } catch (_) {
      endPane("the view could not be opened");
      return;
    }
    pane.socket = socket;
    setStatus("pane-status", "Connecting.");
    socket.addEventListener("open", () => {
      if (generation !== pane.generation) {
        return;
      }
      if (sessionGeneration !== session.generation || !session.token) {
        endPane("session ended");
        return;
      }
      socket.send(JSON.stringify({ type: "auth", token: session.token }));
      sendVisibility();
    });
    socket.addEventListener("message", (event) => {
      if (typeof event.data !== "string") {
        return;
      }
      if (generation === pane.generation) {
        paneMessage(generation, event.data);
      } else if (logoutReport && logoutReport.socket === socket) {
        lateMessage(logoutReport, event.data);
      }
    });
    socket.addEventListener("close", (event) => {
      if (generation === pane.generation) {
        const refusal = pane.note ? ", " + pane.note : "";
        endPane("closed" + (event.reason ? " (" + event.reason + ")" : "") + refusal);
      } else if (logoutReport && logoutReport.socket === socket) {
        releaseLogoutSocket(logoutReport);
        renderLogoutReport(logoutReport);
      }
    });
    updatePaneControls();
  }

  function newTerminal() {
    const screen = $("pane-screen");
    screen.replaceChildren();
    const terminal = new Terminal({
      cols: 80,
      rows: 24,
      disableStdin: true,
      convertEol: true,
      scrollback: 0,
      cursorBlink: false,
      cursorStyle: "block",
      fontFamily: TERM_FONT,
      fontSize: 13,
      minimumContrastRatio: 1,
      allowProposedApi: false,
      linkHandler: { activate() {} },
    });
    terminal.open(screen);
    return terminal;
  }

  function endPane(reason) {
    const active = pane.socket !== null || pane.terminal !== null;
    pane.generation += 1;
    if (pane.render) {
      cancelAnimationFrame(pane.render);
      pane.render = 0;
    }
    pane.queued = null;
    const socket = pane.socket;
    pane.socket = null;
    // A connection the logout report keeps is closed by the report.
    const kept = logoutReport !== null && logoutReport.socket === socket;
    if (socket && !kept && (socket.readyState === WebSocket.CONNECTING || socket.readyState === WebSocket.OPEN)) {
      socket.close(1000);
    }
    if (pane.terminal) {
      pane.terminal.dispose();
      pane.terminal = null;
    }
    $("pane-screen").replaceChildren();
    dropPending();
    pane.grantGeneration += 1;
    pane.grant = null;
    pane.grantRequested = null;
    pane.holding = false;
    pane.revoking = false;
    pane.inFlight = null;
    pane.connectionId = null;
    pane.lastFrameId = null;
    pane.shownFrameId = null;
    pane.nextDelivery = 1;
    pane.target = null;
    pane.fields = [];
    pane.note = "";
    if ($("grant-dialog").open) {
      $("grant-dialog").close();
    }
    if (active) {
      text($("pane-target"), "No pane is open.");
      setStatus("pane-status", "View ended: " + reason + ". The view was cleared.");
    }
    updatePaneControls();
  }

  // The view stops drawing and taking input but stays connected, so the
  // server can still report its deliveries in flight before it ends the
  // view. A view that is not connected yet simply ends.
  function holdPane(reason) {
    if (pane.socket === null || pane.socket.readyState !== WebSocket.OPEN || pane.connectionId === null) {
      endPane(reason);
      return;
    }
    pane.holding = true;
    if (pane.render) {
      cancelAnimationFrame(pane.render);
      pane.render = 0;
    }
    pane.queued = null;
    if (pane.terminal) {
      pane.terminal.dispose();
      pane.terminal = null;
    }
    $("pane-screen").replaceChildren();
    pane.grantGeneration += 1;
    pane.grant = null;
    pane.grantRequested = null;
    dropPending();
    if ($("grant-dialog").open) {
      $("grant-dialog").close();
    }
    setStatus("pane-status", "View held: " + reason + ". The view was cleared; waiting for the server to report the deliveries in flight.");
    updatePaneControls();
  }

  function paneMessage(generation, data) {
    let message;
    try {
      message = JSON.parse(data);
    } catch (_) {
      return;
    }
    if (!message || typeof message !== "object") {
      return;
    }
    switch (message.type) {
      case "ready":
        pane.connectionId = typeof message.connection_id === "string" ? message.connection_id : null;
        setStatus("pane-status", "Connected. Waiting for a frame.");
        break;
      case "frame":
        queueFrame(generation, message);
        break;
      case "grant":
        setGrant(message.grant_id);
        break;
      case "refused":
        refused(message);
        break;
      case "delivery":
        delivered(message);
        break;
      case "revoked": {
        const results = Array.isArray(message.deliveries) ? message.deliveries : [];
        if (logoutReport) {
          reportResults(logoutReport, results);
          renderLogoutReport(logoutReport);
        } else {
          showDeliveries(results, "at revocation");
        }
        endPane("revoked (" + message.reason + ")");
        return;
      }
      default:
        return;
    }
    updatePaneControls();
  }

  // Only the newest frame waits for the next animation frame.
  function queueFrame(generation, frame) {
    if (pane.holding || frame.target_token !== pane.target || !Number.isInteger(frame.frame_id)) {
      return;
    }
    pane.lastFrameId = frame.frame_id;
    pane.queued = { generation, frame };
    if (!pane.render) {
      pane.render = requestAnimationFrame(drawQueued);
    }
  }

  function drawQueued() {
    pane.render = 0;
    const queued = pane.queued;
    pane.queued = null;
    // Checked immediately before drawing: a frame of an ended view is dropped.
    if (!queued || queued.generation !== pane.generation || pane.terminal === null || pane.holding) {
      return;
    }
    const { generation, frame } = queued;
    const terminal = pane.terminal;
    // xterm.js parses a write later. The frame counts as shown, for the grant
    // button and `seen_frame_id`, only once its write is parsed, and only for
    // the view and terminal it was written to.
    drawFrame(terminal, frame, () => {
      if (generation !== pane.generation || terminal !== pane.terminal || pane.holding) {
        return;
      }
      if (pane.shownFrameId === null || frame.frame_id > pane.shownFrameId) {
        pane.shownFrameId = frame.frame_id;
      }
      setStatus("pane-status", "Showing frame " + frame.frame_id + (frame.alternate_on ? " (alternate screen)" : "") + (frame.mode_on ? " (pane in a mode)" : "") + ".");
      updatePaneControls();
    });
  }

  function drawFrame(terminal, frame, parsed) {
    const cols = clampInt(frame.width, 2, 1000);
    const rows = clampInt(frame.height, 1, 500);
    if (terminal.cols !== cols || terminal.rows !== rows) {
      terminal.resize(cols, rows);
    }
    const body = screenText(typeof frame.cells === "string" ? frame.cells : "");
    let cursor = "\x1b[?25l";
    if (Array.isArray(frame.cursor) && frame.cursor.length === 2) {
      const column = clampInt(frame.cursor[0], 0, cols - 1);
      const row = clampInt(frame.cursor[1], 0, rows - 1);
      cursor = "\x1b[" + (row + 1) + ";" + (column + 1) + "H\x1b[?25h";
    }
    terminal.write("\x1b[0m\x1b[H\x1b[2J" + body + "\x1b[0m" + cursor, parsed);
  }

  function sendVisibility() {
    if (pane.socket && pane.socket.readyState === WebSocket.OPEN) {
      pane.socket.send(JSON.stringify({ type: "visibility", hidden: document.hidden }));
    }
  }

  // ---- Grant and input ----

  // A grant is adopted only as the reply to a request sent in the current
  // grant generation; a reply that arrives after a revoke, a hold or the end
  // of a grant is ignored and the input box stays disabled.
  function setGrant(grantId) {
    const requested = pane.grantRequested;
    pane.grantRequested = null;
    if (typeof grantId !== "string" || requested === null || requested !== pane.grantGeneration || !paneLive()) {
      return;
    }
    if (pane.grant !== grantId) {
      dropPending();
    }
    pane.grant = grantId;
    setStatus("pane-status", "Input granted for this view.");
    updatePaneControls();
    if (!$("pane-input").disabled) {
      $("pane-input").focus();
    }
  }

  function dropPending() {
    pane.dropped += pane.pendingBytes;
    pane.pending = [];
    pane.pendingBytes = 0;
  }

  // The grant ends, locally at once; pending bytes are dropped and a grant
  // reply still on its way is not adopted.
  function grantEnded(reason) {
    pane.grantGeneration += 1;
    pane.grant = null;
    pane.grantRequested = null;
    dropPending();
    if (!pane.holding) {
      setStatus("pane-status", "Input disabled: " + reason + ". View a fresh frame and allow input again.");
    }
  }

  const GRANT_KEPT = new Set(["frame_stale", "busy", "replayed", "too_large", "input_bytes_unsupported", "invalid_input", "rate_limited"]);

  function refused(message) {
    const reason = typeof message.reason === "string" ? message.reason : "unknown";
    if (Number.isInteger(message.delivery_id)) {
      if (pane.inFlight && pane.inFlight.id === message.delivery_id) {
        pane.inFlight = null;
      }
      noteDelivery(pane.connectionId, message.delivery_id, "refused (" + reason + ")");
      if (GRANT_KEPT.has(reason)) {
        flush();
      } else {
        grantEnded("refused (" + reason + ")");
      }
      return;
    }
    if (pane.grantRequested !== null) {
      pane.grantRequested = null;
      setStatus("pane-status", "Input was not allowed (" + reason + ").");
      return;
    }
    pane.note = "refused (" + reason + ")";
    setStatus("pane-status", "Refused (" + reason + ").");
  }

  function delivered(message) {
    if (message.connection_id !== pane.connectionId) {
      return;
    }
    if (pane.inFlight && pane.inFlight.id === message.delivery_id) {
      pane.inFlight = null;
    }
    noteDelivery(message.connection_id, message.delivery_id, outcomeText(message));
    if (message.outcome === "accepted_by_tmux") {
      flush();
    } else {
      grantEnded(outcomeText(message));
    }
  }

  function outcomeText(result) {
    if (result.outcome === "accepted_by_tmux") {
      return "arrived";
    }
    if (result.outcome === "unknown") {
      return "unknown: may still arrive";
    }
    return "refused (" + result.reason + ")";
  }

  function addDelivery(id, outcome) {
    $("pane-deliveries").append(el("li", "", "delivery " + id + ": " + outcome));
  }

  // An outcome on the view: in the logout report while a logout is in
  // progress (the view is held), otherwise in the view's list.
  function noteDelivery(connection, id, outcome) {
    if (logoutReport) {
      reportEntry(logoutReport, connection, id, outcome);
      renderLogoutReport(logoutReport);
    } else {
      addDelivery(id, outcome);
    }
  }

  function showDeliveries(results, when) {
    const list = $("pane-deliveries");
    if (results.length === 0) {
      list.append(el("li", "muted", "No delivery was in flight " + when + "."));
      return;
    }
    for (const result of results) {
      list.append(el("li", "", "delivery " + result.delivery_id + " on connection " + result.connection_id + " " + when + ": " + outcomeText(result)));
    }
  }

  function inputOpen() {
    return pane.grant !== null && paneLive();
  }

  // Bytes go out one delivery at a time. While one is in flight, typed bytes
  // wait in memory, tagged with their grant, up to the session's limit.
  function sendBytes(bytes) {
    if (!inputOpen() || bytes.length === 0) {
      return;
    }
    if (pane.pendingBytes + bytes.length > session.pendingInputBytes) {
      pane.refused += bytes.length;
      updatePaneControls();
      return;
    }
    pane.pending.push({ grant: pane.grant, bytes });
    pane.pendingBytes += bytes.length;
    flush();
  }

  function flush() {
    if (!inputOpen() || pane.inFlight || pane.pending.length === 0 || pane.shownFrameId === null) {
      updatePaneControls();
      return;
    }
    const limit = Math.max(1, session.inputFrameBytes);
    const out = [];
    while (pane.pending.length > 0 && out.length < limit) {
      const entry = pane.pending[0];
      if (entry.grant !== pane.grant) {
        pane.pending.shift();
        pane.pendingBytes -= entry.bytes.length;
        pane.dropped += entry.bytes.length;
        continue;
      }
      const take = Math.min(limit - out.length, entry.bytes.length);
      for (let i = 0; i < take; i += 1) {
        out.push(entry.bytes[i]);
      }
      pane.pendingBytes -= take;
      if (take === entry.bytes.length) {
        pane.pending.shift();
      } else {
        entry.bytes = entry.bytes.subarray(take);
      }
    }
    if (out.length === 0) {
      updatePaneControls();
      return;
    }
    const id = pane.nextDelivery;
    pane.nextDelivery += 1;
    pane.inFlight = { id, count: out.length };
    pane.socket.send(JSON.stringify({
      type: "input",
      grant_id: pane.grant,
      delivery_id: id,
      seen_frame_id: pane.shownFrameId,
      bytes: out,
    }));
    updatePaneControls();
  }

  const KEYS = {
    Enter: [13],
    Backspace: [127],
    Tab: [9],
    Escape: [27],
    ArrowUp: [27, 91, 65],
    ArrowDown: [27, 91, 66],
    ArrowRight: [27, 91, 67],
    ArrowLeft: [27, 91, 68],
    Home: [27, 91, 72],
    End: [27, 91, 70],
    Insert: [27, 91, 50, 126],
    Delete: [27, 91, 51, 126],
    PageUp: [27, 91, 53, 126],
    PageDown: [27, 91, 54, 126],
  };

  const CONTROL_KEYS = { "@": 0, " ": 0, "[": 27, "\\": 28, "]": 29, "^": 30, "_": 31 };
  const PASTE_CONTROL = /[\u0000-\u0008\u000a-\u001f\u007f-\u009f]/;

  function keyBytes(event) {
    if (event.ctrlKey && !event.altKey) {
      const key = event.key.length === 1 ? event.key.toLowerCase() : "";
      if (key >= "a" && key <= "z") {
        return Uint8Array.of(key.charCodeAt(0) - 96);
      }
      if (Object.hasOwn(CONTROL_KEYS, event.key)) {
        return Uint8Array.of(CONTROL_KEYS[event.key]);
      }
      return null;
    }
    if (event.key === "Tab" && event.shiftKey) {
      return Uint8Array.of(27, 91, 90);
    }
    if (Object.hasOwn(KEYS, event.key)) {
      return Uint8Array.from(KEYS[event.key]);
    }
    if ([...event.key].length === 1) {
      return encoder.encode(event.key);
    }
    return null;
  }

  function bindInput() {
    const input = $("pane-input");
    input.addEventListener("keydown", (event) => {
      if (!event.isTrusted || event.isComposing || event.keyCode === 229 || event.metaKey) {
        return;
      }
      const bytes = keyBytes(event);
      if (!bytes) {
        return;
      }
      event.preventDefault();
      sendBytes(bytes);
    });
    input.addEventListener("paste", (event) => {
      event.preventDefault();
      if (!event.isTrusted || !inputOpen() || !event.clipboardData) {
        return;
      }
      const pasted = event.clipboardData.getData("text/plain");
      if (!pasted) {
        return;
      }
      if (PASTE_CONTROL.test(pasted) && !window.confirm("The pasted text contains control characters. The pane may treat them as keystrokes or run a command. Send it?")) {
        return;
      }
      sendBytes(encoder.encode(pasted.replace(/\r\n|\r|\n/g, "\r")));
    });
    input.addEventListener("compositionend", (event) => {
      if (event.isTrusted && inputOpen() && event.data) {
        sendBytes(encoder.encode(event.data));
      }
      input.value = "";
    });
    input.addEventListener("input", (event) => {
      if (!event.isComposing) {
        input.value = "";
      }
    });
    input.addEventListener("drop", (event) => event.preventDefault());
  }

  function bindPaneControls() {
    let dialogGeneration = -1;
    let dialogGrantGeneration = -1;
    $("pane-grant").addEventListener("click", (event) => {
      if (!event.isTrusted || !grantAllowed()) {
        return;
      }
      dialogGeneration = pane.generation;
      dialogGrantGeneration = pane.grantGeneration;
      const identity = $("grant-identity");
      identity.replaceChildren();
      identity.append(el("dt", "", "target"), el("dd", "", pane.target));
      for (const [name, value] of pane.fields) {
        identity.append(el("dt", "", name), el("dd", "", value));
      }
      identity.append(el("dt", "", "frame"), el("dd", "", String(pane.shownFrameId)));
      $("grant-dialog").showModal();
    });
    $("grant-confirm").addEventListener("click", (event) => {
      $("grant-dialog").close();
      if (!event.isTrusted || dialogGeneration !== pane.generation || dialogGrantGeneration !== pane.grantGeneration || !grantAllowed()) {
        return;
      }
      pane.grantRequested = pane.grantGeneration;
      pane.socket.send(JSON.stringify({ type: "grant_request", target_token: pane.target }));
      updatePaneControls();
    });
    $("grant-cancel").addEventListener("click", () => $("grant-dialog").close());
    $("pane-revoke").addEventListener("click", (event) => {
      if (!event.isTrusted || !paneLive()) {
        return;
      }
      // Input stops here, before the server reports completion, and no grant
      // reply that arrives before `revoked` is adopted.
      pane.revoking = true;
      grantEnded("revoked locally");
      pane.socket.send(JSON.stringify({ type: "revoke" }));
      setStatus("pane-status", "Revoking: waiting for the deliveries in flight.");
      updatePaneControls();
    });
    $("pane-close").addEventListener("click", (event) => {
      if (event.isTrusted) {
        endPane("closed by the operator");
      }
    });
  }

  // ---- Ghostty ----

  const GHOSTTY_STATES = {
    terminal_disabled: "Ghostty operations are disabled in this build (terminal_disabled).",
    rate_limited: "Wait a second between Ghostty requests (rate_limited).",
    consent_required: "In System Settings → Privacy & Security → Automation, turn on Ghostty under the app that started rrx cockpit serve (consent_required).",
    unreadable_candidate: "Some Ghostty candidates could not be read. Run Discover again before using Focus (unreadable_candidate).",
  };

  function ghosttySkipped(value) {
    const skipped = value?.skipped;
    if (skipped?.reason === "unreadable_candidate" && Number.isSafeInteger(skipped.count) && skipped.count > 0) {
      return " Skipped unreadable Ghostty candidates (" + skipped.count + ").";
    }
    return "";
  }

  function ghosttyPartial(value) {
    return value?.stale_bindings_partial === true
      ? " Some Ghostty bindings were not in this reply (stale_bindings_partial); their last values stay shown."
      : "";
  }

  function ghosttyRefusal(status, value) {
    if (sessionRefused(status, value)) {
      return;
    }
    const reason = reasonOf(value, status);
    const message = Object.hasOwn(GHOSTTY_STATES, reason) ? GHOSTTY_STATES[reason] : "Ghostty request refused (" + reason + ").";
    setStatus("ghostty-status", message + ghosttySkipped(value) + ghosttyPartial(value));
  }

  function ghosttyStaleBindings(value) {
    return Array.isArray(value?.stale_bindings) ? value.stale_bindings.map((binding) => {
      const item = el("li");
      showBinding(item, binding);
      return item;
    }) : [];
  }

  // The stored binding a row names, or null for a row without one.
  function ghosttyBindingId(binding) {
    return binding && typeof binding === "object" && typeof binding.id === "string" ? binding.id : null;
  }

  // Every binding row of a shown Ghostty state: the terminals' and the
  // unobserved ones.
  function ghosttyRows(shown) {
    const terminals = Array.isArray(shown?.terminals) ? shown.terminals : [];
    const stale = Array.isArray(shown?.stale_bindings) ? shown.stale_bindings : [];
    return [...terminals.map((terminal) => terminal?.binding), ...stale];
  }

  // The shown Ghostty state after a Discover that returned no terminal
  // list (a refusal, a failure, unreadable JSON or a rate limit). A binding
  // row the reply carries replaces the shown row of the same binding; every
  // other shown row stays with its stored Goal and Issue, stale or unknown
  // for `reason` (terminal rows are drawn so by `renderGhostty`). Nothing
  // shown is dropped.
  function ghosttyAfterRefusal(shown, value, reason) {
    const rows = Array.isArray(value?.stale_bindings) ? value.stale_bindings : [];
    const carried = new Map();
    for (const binding of rows) {
      const id = ghosttyBindingId(binding);
      if (id !== null && !carried.has(id)) {
        carried.set(id, binding);
      }
    }
    const placed = new Set();
    const take = (binding) => {
      const id = ghosttyBindingId(binding);
      if (id === null || !carried.has(id)) {
        return null;
      }
      placed.add(id);
      return carried.get(id);
    };
    const terminals = (Array.isArray(shown?.terminals) ? shown.terminals : []).map((terminal) => {
      const row = take(terminal?.binding);
      return row === null ? terminal : Object.assign({}, terminal, { binding: row });
    });
    const stale = (Array.isArray(shown?.stale_bindings) ? shown.stale_bindings : [])
      .map((binding) => take(binding) ?? expiredBinding(binding, reason));
    for (const binding of rows) {
      const id = ghosttyBindingId(binding);
      if (id === null || !placed.has(id)) {
        stale.push(binding);
      }
      if (id !== null) {
        placed.add(id);
      }
    }
    return Object.assign({}, shown, { terminals, stale_bindings: stale });
  }

  // The shown Ghostty state after a Discover with a terminal list. A reply
  // whose `stale_bindings` stopped at the byte limit (`stale_bindings_partial`)
  // keeps each shown binding it does not carry, with its stored Goal and
  // Issue, stale or unknown for that reason; a complete reply is the whole
  // list.
  function ghosttyAfterDiscover(shown, value) {
    if (value.stale_bindings_partial !== true) {
      return value;
    }
    const carried = new Set();
    for (const binding of ghosttyRows(value)) {
      const id = ghosttyBindingId(binding);
      if (id !== null) {
        carried.add(id);
      }
    }
    const stale = Array.isArray(value.stale_bindings) ? [...value.stale_bindings] : [];
    for (const binding of ghosttyRows(shown)) {
      const id = ghosttyBindingId(binding);
      if (id !== null && !carried.has(id)) {
        carried.add(id);
        stale.push(expiredBinding(binding, "stale_bindings_partial"));
      }
    }
    return Object.assign({}, value, { stale_bindings: stale });
  }

  async function discoverGhostty() {
    const button = $("ghostty-discover");
    const at = started();
    button.disabled = true;
    try {
      const { status, value } = await api("/api/ghostty/discover", {}, at.token);
      if (!current(at)) {
        return;
      }
      if (status !== 200 || !value || !Array.isArray(value.terminals)) {
        const reason = status === 429 ? "rate_limited" : reasonOf(value, status);
        renderGhostty(ghosttyAfterRefusal(ghosttyShown.value, value, reason), reason);
        ghosttyRefusal(status, value);
        return;
      }
      renderGhostty(ghosttyAfterDiscover(ghosttyShown.value, value), null);
      setStatus("ghostty-status", ghosttyShown.count + " Ghostty terminals." + ghosttySkipped(value) + ghosttyPartial(value));
    } finally {
      button.disabled = session.token === null;
    }
  }

  // Whether the associations and bindings of a Discover reply are current
  // at `now`. A reply without a usable time or TTL is not.
  function ghosttyLive(value, now) {
    const age = now - value.observed_at_ms;
    return Number.isFinite(value.observed_at_ms) && Number.isFinite(value.observation_ttl_ms) &&
      age >= 0 && age < value.observation_ttl_ms;
  }

  // Draws one Discover reply. Once its observation has expired, or when a
  // later Discover was refused (`refusal`), its associations are no longer
  // shown and each binding is stale or unknown, never none.
  function renderGhostty(value, refusal) {
    const live = refusal === null && ghosttyLive(value, Date.now());
    const reason = refusal !== null ? refusal
      : Number.isFinite(value.observed_at_ms) ? "observation_stale" : "observation_unavailable";
    const groups = new Map();
    const worktrees = live ? worktreeRows(value.worktrees) : new Map();
    let count = 0;
    for (const terminal of value.terminals) {
      if (!terminal || typeof terminal.target_token !== "string" || !TARGET_TOKEN.test(terminal.target_token)) {
        continue;
      }
      const association = live ? terminal.association : null;
      const item = el("li");
      const title = typeof terminal.title === "string" ? inferredText(terminal.title, "ghostty_discover") : "unknown";
      const cwd = typeof terminal.working_directory === "string"
        ? inferredText(terminal.working_directory, "ghostty_discover") : "unknown";
      item.append(el("div", "", title));
      item.append(el("div", "meta", "cwd · " + cwd));
      if (live) {
        showBinding(item, terminal.binding, terminal.candidate_code);
      } else {
        showBinding(item, expiredBinding(terminal.binding, reason));
      }
      for (const [name, field] of associatedFields(association)) {
        if (name !== "worktree") {
          item.append(el("div", "meta", name + " · " + field));
        }
      }
      item.append(el("div", "meta", "state · unknown"));
      for (const name of ["agent", "model", "PR", "last_activity", "elapsed_seconds"]) {
        item.append(el("div", "meta", name + " · unavailable"));
      }
      const focus = el("button", "", "Focus");
      focus.type = "button";
      const target = terminal.target_token;
      focus.addEventListener("click", (event) => {
        if (event.isTrusted) {
          focusGhostty(target);
        }
      });
      item.append(focus);
      // Discover carries no Tasks: its candidates show only what this
      // reply carries, never Tasks of an earlier overview.
      associationGroup(groups, association, "li", worktrees, null).items.append(item);
      count += 1;
    }
    $("ghostty-list").replaceChildren(
      ...[...groups.values()].map((group) => group.box), ...ghosttyStaleBindings(value),
    );
    ghosttyShown.value = value;
    ghosttyShown.refusal = refusal;
    ghosttyShown.live = live;
    ghosttyShown.count = count;
  }

  async function focusGhostty(target) {
    const at = started();
    if (!at.token) {
      return;
    }
    const { status, value } = await api("/api/ghostty/focus", { target_token: target }, at.token);
    if (!current(at)) {
      return;
    }
    if (status === 200 && value && value.state === "focused") {
      setStatus("ghostty-status", "Focused.");
      return;
    }
    ghosttyRefusal(status, value);
  }

  // ---- Page lifecycle ----

  function bindPage() {
    $("logout").addEventListener("click", (event) => {
      if (event.isTrusted) {
        logout();
      }
    });
    $("ghostty-discover").addEventListener("click", (event) => {
      if (event.isTrusted && session.token) {
        discoverGhostty();
      }
    });
    document.addEventListener("visibilitychange", () => {
      sendVisibility();
      if (session.token && !overview.busy) {
        scheduleOverview();
      }
    });
    // Leaving the page ends the session and forgets the token.
    window.addEventListener("pagehide", () => {
      const token = session.token;
      clearSession("The page was hidden; the session ended.");
      if (token) {
        endQuietly(token);
      }
    });
    bindInput();
    bindPaneControls();
  }

  start();
})();
