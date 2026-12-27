"use strict";
const plSelected = new Set();
const plExpanded = new Set();

const plKind = (r) => (r.skipped ? "skip" : r.error ? "err" : "ok");
const PL_VERDICT = { ok: "已生成", err: "未生成", skip: "已跳过" };
const plVerdict = (r) => statusPill(plKind(r), PL_VERDICT[plKind(r)]);

// Lists carry summaries, so each page loads once per record: undefined while loading, an Error when it failed.
const pelicanPages = new Map();
const pelicanKey = (credentialID, recordID) => JSON.stringify([credentialID, recordID]);
function pelicanPage(credentialID, recordID) {
  const key = pelicanKey(credentialID, recordID);
  if (!pelicanPages.has(key)) {
    pelicanPages.set(key, undefined);
    const settle = (page) => {
      if (!pelicanPages.has(key)) return;
      pelicanPages.set(key, page);
      renderPelican();
    };
    api(`${BASE}/pelican/record?${new URLSearchParams({ auth_id: credentialID, id: recordID })}`)
      .then((r) => settle(r.html), (err) => err instanceof AuthError ? showLogin(err.message) : settle(err));
  }
  return pelicanPages.get(key);
}

// Model pages run sandboxed: their scripts work, but this page's origin and storage stay out of reach, and
// the CSP they inherit from it blocks external assets.
const pelicanFrame = (html) => `<iframe sandbox="allow-scripts" srcdoc="${esc(html)}" title="鹈鹕动画" loading="lazy" tabindex="-1"></iframe>`;
// Previews show a page as it looks a second after it is first drawn, then hold its animations and stop its
// timers, so a long list costs no CPU; only the dialog plays the page. Frames in a hidden tab can load without
// being drawn, and Chrome restarts CSS animations whenever a frame is drawn again, hence the wait for a frame
// and the hold on every animation start.
const PREVIEW_FREEZE = `<script>addEventListener("load", () => requestAnimationFrame(() => setTimeout(() => {
  const hold = () => document.getAnimations().forEach((animation) => { animation.pause(); animation.currentTime = 1000; });
  hold();
  addEventListener("animationstart", hold);
  document.querySelectorAll("svg").forEach((svg) => svg.pauseAnimations());
  for (let id = setTimeout(() => {}); id > 0; id--) { clearTimeout(id); clearInterval(id); }
  window.requestAnimationFrame = window.setTimeout = window.setInterval = () => 0;
}, 1000)));<\/script>`;
function pelicanPreview(credentialID, r) {
  const page = pelicanPage(credentialID, r.id);
  if (page instanceof Error) return `<div class="preview" data-tip="${esc("动画加载失败：" + page.message)}">${icon("circle-alert")}</div>`;
  return `<div class="preview">${page === undefined ? icon("loader-circle", "spin") : pelicanFrame(page + PREVIEW_FREEZE)}
    <button class="preview-open" type="button" data-pl-detail="${esc(r.id)}" data-pl-credential="${esc(credentialID)}" aria-label="${esc(`放大查看 ${fmtTime(r.time)} 的动画`)}"></button></div>`;
}

function pelicanHistory(a, r) {
  // 旧版失败记录的零耗时表示没有计时，不应显示成 0.0s。
  const record = r.error && !r.duration_ms ? { ...r, duration_ms: null } : r;
  return historyCard(record, r.error ? `${plVerdict(r)}<span class="${r.skipped ? "meta" : "detail-warning"}">${esc(r.error)}</span>` : pelicanPreview(a.id, r));
}

const PL_PHASES = {
  waiting: "等待模型输出", thinking: "模型正在推理", writing: "正在生成动画",
  saving: "正在保存结果", cancelling: "正在停止",
};
const plClockBases = new WeakMap();
let plClockTimer = null;

function pelicanTime(ms) {
  const seconds = Math.max(0, Math.floor(ms / 1000));
  return [Math.floor(seconds / 60), seconds % 60].map((n) => String(n).padStart(2, "0")).join(":");
}

// 服务器提供已用时间，本地只在两次状态刷新之间走秒；切换页面后不从零开始。
function pelicanClock(p) {
  if (!Number.isFinite(p.elapsed_ms)) return "";
  if (!plClockBases.has(p)) plClockBases.set(p, performance.now() - p.elapsed_ms);
  const start = plClockBases.get(p);
  return `<span class="pl-clock mono" role="timer" aria-label="已用时间" data-pl-start="${start}">${pelicanTime(performance.now() - start)}</span>`;
}

function pelicanActivity(p) {
  const phase = Object.hasOwn(PL_PHASES, p.phase) ? PL_PHASES[p.phase] : "正在测试";
  const stalled = (p.phase === "writing" || p.phase === "thinking") && p.idle_ms >= 15000;
  const detail = stalled ? `<div class="pl-idle">${Math.floor(p.idle_ms / 1000)} 秒未收到新内容</div>` : "";
  return resultOutcome({
    tone: "pl-live", symbol: "loader-circle",
    titleHTML: `<span role="status">${phase}</span>${pelicanClock(p)}`,
    progressHTML: `<div class="pl-model mono">${esc(p.model || "")}</div>${detail}`,
  });
}

function pelicanOutput(p) {
  if (!Number.isSafeInteger(p.output_chars)) return '<span class="none">—</span>';
  return `<div class="pl-output"><span>已收正文</span><strong class="mono">${fmtNum(p.output_chars)}</strong><span>字符</span></div>`;
}

function renderPelicanRow(a) {
  const history = a.pelicans || [], last = history.at(-1);
  const active = a.pelican_running ? (a.pelican_progress || {}) : null;
  const failed = last?.error && !last.skipped;
  const result = active ? pelicanActivity(active)
    : failed ? `<div class="latest-top">${plVerdict(last)}${modelMeta(last)}</div>
        <div class="pl-error detail-warning">${esc(last.error)}</div>
        ${last.duration_ms > 0 ? metric("clock", "耗时", pelicanTime(last.duration_ms)) : ""}`
    : latestResult(last, plVerdict);
  return credentialRow({
    type: "pl", credential: a, selected: plSelected.has(a.id), open: plExpanded.has(a.id), selectable: runnable("pl-", a),
    button: collectionButton("pl", a, active, "测试"),
    result, tested: !!(last || active),
    meta: active ? pelicanOutput(active) : last && !last.error ? pelicanPreview(a.id, last) : `<span class="none pl-empty">—</span>`,
    history: () => [...history].reverse().map((r) => pelicanHistory(a, r)).join(""),
  });
}

function renderPelican() {
  renderSelection("pl-", plSelected, "测试");
  $("pl-clear").disabled = pending || !credentials.some((a) => a.pelicans?.length);
  renderList("pl-", renderPelicanRow);
  const rows = $("pl-rows");
  if (!rows.querySelector("[data-pl-start]")) {
    clearInterval(plClockTimer);
    plClockTimer = null;
  } else if (plClockTimer === null) {
    plClockTimer = setInterval(() => {
      for (const clock of rows.querySelectorAll("[data-pl-start]")) {
        clock.textContent = pelicanTime(performance.now() - Number(clock.dataset.plStart));
      }
    }, 1000);
  }
}

function runPelican(body) {
  if (!$("pl-toolbar").reportValidity()) return;
  return update("/pelican/run", { method: "POST", body: { ...body, model: $("pl-model").value, effort: $("pl-effort").value } }, "开始测试失败");
}

function showPelicanDetail(r) {
  $("pl-detail-body").innerHTML = `<div class="result-dialog-meta record-meta">${recordMeta(r)}</div>
    <div class="preview pelican-stage">${pelicanFrame(r.html)}</div>`;
  fitPelicanStage();
}
function fitPelicanStage() {
  const stage = $("pl-detail-body").querySelector(".pelican-stage");
  stage?.style.setProperty("--preview-scale", stage.clientWidth / 800);
}

function initializePelican() {
  fillSelect("pl-effort", DEFAULT_EFFORTS, preference("pl-effort", DEFAULT_EFFORT), DEFAULT_EFFORT);
  // Closing the dialog also stops its animation.
  $("pl-detail").addEventListener("close", () => { $("pl-detail-body").innerHTML = ""; });
  addEventListener("resize", fitPelicanStage);
  bindCollectionActions({ type: "pl", scope: "pelican", expanded: plExpanded, renderRows: renderPelican, run: runPelican, showDetail: showPelicanDetail });
}
