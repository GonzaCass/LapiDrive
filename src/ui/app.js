const $ = (sel) => document.querySelector(sel);
const $$ = (sel) => Array.from(document.querySelectorAll(sel));

let appState = null;
let toastTimer = null;
let sseRefreshTimer = null;
let searchTimer = null;
let activityFilter = 'all';
let explorerSource = 'unified';
let explorerLocFilter = 'all';
let explorerPath = '';
let explorerItems = [];

function showToast(msg) {
  const el = $('#toast');
  el.textContent = msg;
  el.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { el.hidden = true; }, 3400);
}

function setTheme(theme) {
  document.documentElement.dataset.theme = theme;
  localStorage.setItem('lapidrive-theme', theme);
  $$('[data-set-theme]').forEach((b) => b.classList.toggle('is-active', b.dataset.setTheme === theme));
}

function switchTab(tabName) {
  $$('.nav-btn').forEach((b) => b.setAttribute('aria-selected', String(b.dataset.tab === tabName)));
  $$('.view').forEach((p) => {
    const active = p.dataset.panel === tabName;
    p.hidden = !active;
    p.classList.toggle('is-active', active);
  });
  if (tabName === 'explorer') loadExplorer(explorerPath);
  if (tabName === 'settings') loadRawToml();
}

function formatTime(unixSecs) {
  if (!unixSecs) return 'Nunca';
  return new Date(unixSecs * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function formatBytes(bytes) {
  if (!bytes) return '0 B';
  const u = ['B', 'KB', 'MB', 'GB', 'TB'];
  let i = 0;
  let v = bytes;
  while (v >= 1024 && i < u.length - 1) { v /= 1024; i++; }
  return `${v.toFixed(i >= 2 ? 1 : 0)} ${u[i]}`;
}

function escapeHtml(s) {
  return String(s ?? '').replaceAll('&', '&amp;').replaceAll('<', '&lt;').replaceAll('>', '&gt;').replaceAll('"', '&quot;');
}

function splitCsv(str) {
  return str.split(',').map((s) => s.trim()).filter(Boolean);
}

function fileBaseName(relPath) {
  const clean = String(relPath ?? '').replaceAll('\\', '/');
  const idx = clean.lastIndexOf('/');
  return idx >= 0 ? clean.slice(idx + 1) : clean;
}

function renderStatus(status, label) {
  const pill = $('#status-pill');
  const kind = status?.kind || 'idle';
  pill.dataset.state = kind;
  $('#status-text').textContent = label || 'Sincronizado';
  $('#btn-toggle-pause').textContent = kind === 'paused' ? 'Reanudar' : 'Pausar';

  const bust = `/favicon.svg?s=${kind}&t=${Date.now()}`;
  $('#brand-icon').src = bust;
  $('#hero-icon').src = bust;
  $('#favicon').href = bust;
}

function renderProgress(p) {
  if (!p) return;
  $('#hero-phase').textContent = p.phase || 'Todo al día';
  $('#hero-file').textContent = p.current_file
    ? p.current_file
    : (p.active ? 'Sincronizando con Microsoft OneDrive...' : 'Vigilando cambios locales y remotos automáticamente');

  const wrap = $('#sync-progress-wrap');
  const bar = $('#sync-progress-bar');
  const countEl = $('#sync-progress-count');

  if (p.active) {
    wrap.hidden = false;
    if (p.total > 0) {
      const pct = Math.min(100, Math.round((p.completed / p.total) * 100));
      bar.value = pct;
      bar.max = 100;
      countEl.textContent = `${p.completed} / ${p.total} (${pct}%)`;
      $('#status-text').textContent = `Sincronizando ${pct}%`;
    } else {
      bar.removeAttribute('value');
      countEl.textContent = 'Analizando...';
    }
  } else {
    wrap.hidden = true;
  }

  $('#stat-up').textContent = p.uploaded ?? 0;
  $('#stat-down').textContent = p.downloaded ?? 0;

  if (p.completed > 0 && $('#recent-files-list')?.textContent?.includes('Aún no hay archivos')) {
    loadRecentFiles();
  }
}

function renderOfficialOneDrive(od) {
  const navBtn = $('#nav-onedrive-btn');
  const card = $('#official-od-card');
  if (!od || !od.installed) {
    if (navBtn) navBtn.hidden = true;
    if (card) card.hidden = true;
    return;
  }
  if (navBtn) navBtn.hidden = false;
  if (card) card.hidden = false;

  $('#official-od-badges').innerHTML = `
    <span class="badge ${od.running ? 'badge-warn' : 'badge-ok'}">${od.running ? 'En ejecución' : 'Detenido'}</span>
    <span class="badge ${od.autostart_enabled ? 'badge-warn' : 'badge-ok'}">${od.autostart_enabled ? 'Inicio automático: Sí' : 'Inicio automático: No'}</span>
  `;

  const toggleBtn = $('#btn-toggle-od');
  const active = od.running || od.autostart_enabled;
  toggleBtn.dataset.mode = active ? 'disable' : 'enable';
  toggleBtn.textContent = active ? 'Desactivar OneDrive oficial' : 'Reactivar OneDrive oficial';
  toggleBtn.className = active ? 'btn btn-danger btn-sm' : 'btn btn-secondary btn-sm';

  const list = $('#official-od-accounts');
  list.innerHTML = '';
  for (const acc of od.accounts || []) {
    const div = document.createElement('div');
    div.className = 'account-card';
    div.innerHTML = `
      <div class="card-bar">
        <strong>${escapeHtml(acc.email || acc.display_name || acc.key_name)}</strong>
        <span class="badge">${acc.is_business ? 'Microsoft 365' : 'Personal'}</span>
      </div>
      <span class="mono-xs truncate" title="${escapeHtml(acc.user_folder || '')}">${escapeHtml(acc.user_folder || 'Sin carpeta')}</span>
    `;
    list.appendChild(div);
  }
}

function renderConflicts(conflicts) {
  const count = (conflicts || []).length;
  const badge = $('#nav-conflicts-badge');
  badge.textContent = String(count);
  badge.hidden = count === 0;
  $('#stat-conflicts').textContent = String(count);

  const box = $('#conflicts-list');
  box.innerHTML = '';
  if (count === 0) {
    box.innerHTML = '<p class="muted-sm">No hay conflictos pendientes. Todos tus archivos están en orden.</p>';
    return;
  }

  for (const c of conflicts) {
    const row = document.createElement('div');
    row.className = 'account-card';
    row.innerHTML = `
      <div class="card-bar">
        <strong class="truncate">${escapeHtml(c.rel_path)}</strong>
        <div class="badges">
          <span class="badge badge-warn">${escapeHtml(c.account)}</span>
          <span class="badge">${formatTime(c.detected_at)}</span>
        </div>
      </div>
      <span class="mono-xs truncate">${c.conflict_copy ? `Copia local: ${escapeHtml(c.conflict_copy)}` : `Política: ${escapeHtml(c.policy)}`}</span>
      <div class="bar-actions">
        <button class="btn btn-secondary btn-sm" data-open-conflict="${c.id}">Abrir archivo</button>
        <button class="btn btn-primary btn-sm" data-resolve-conflict="${c.id}" data-action="keep_local">Usar local (subir)</button>
        <button class="btn btn-secondary btn-sm" data-resolve-conflict="${c.id}" data-action="keep_remote">Usar remoto</button>
        <button class="btn btn-ghost btn-sm" data-resolve-conflict="${c.id}" data-action="dismiss">Descartar</button>
      </div>
    `;
    box.appendChild(row);
  }

  $$('[data-open-conflict]').forEach((btn) => {
    btn.addEventListener('click', async () => {
      const r = await fetch('/api/conflicts/open', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id: Number(btn.dataset.openConflict) }) });
      showToast((await r.json()).message);
    });
  });

  $$('[data-resolve-conflict]').forEach((btn) => {
    btn.addEventListener('click', async () => {
      const r = await fetch('/api/conflicts/resolve', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ id: Number(btn.dataset.resolveConflict), action: btn.dataset.action }) });
      showToast((await r.json()).message);
      await fetchState();
    });
  });
}

function renderActivity(events) {
  const feed = $('#activity-feed');
  feed.innerHTML = '';
  const list = (events || []).slice().reverse().filter((e) => activityFilter === 'all' || e.level === activityFilter);
  if (!list.length) {
    feed.innerHTML = '<li class="muted-xs">Sin eventos recientes.</li>';
    return;
  }
  for (const ev of list.slice(0, 60)) {
    const li = document.createElement('li');
    li.className = 'feed-item';
    li.dataset.level = ev.level || 'info';
    li.innerHTML = `
      <span class="mono-xs">${formatTime(ev.timestamp)}</span>
      <strong>[${escapeHtml(ev.account)}]</strong>
      <span>${escapeHtml(ev.message)}</span>
    `;
    feed.appendChild(li);
  }
}

function renderOverview(data) {
  const onPrem = data.accounts_runtime.reduce((a, x) => a + (x.on_prem_items || 0), 0);
  const onCloud = data.accounts_runtime.reduce((a, x) => a + (x.on_cloud_items || 0), 0);
  const hasUnauth = data.accounts_runtime.some((a) => a.enabled && !a.authenticated);

  $('#login-banner').hidden = !hasUnauth;
  $('#battery-chip').hidden = !data.on_battery;
  $('#kpi-onprem').textContent = onPrem.toLocaleString();
  $('#kpi-oncloud').textContent = onCloud.toLocaleString();
  $('#side-onprem').textContent = onPrem.toLocaleString();
  $('#side-oncloud').textContent = onCloud.toLocaleString();

  $('#sys-autostart').checked = Boolean(data.lapidrive_autostart);
  $('#sys-context-menu').checked = Boolean(data.context_menu_enabled);
  $('#sys-cloud-filter').checked = Boolean(data.cloud_filter_active);

  renderOfficialOneDrive(data.official_onedrive);
  renderConflicts(data.conflicts);
  renderProgress(data.progress);
  renderActivity(data.recent_activity);
}

function renderSettings(cfg, runtime) {
  $('#f-exclude-patterns').value = (cfg.filters.exclude_patterns || []).join('\n');
  $('#f-exclude-ext').value = (cfg.filters.exclude_extensions || []).join(', ');
  $('#f-include-ext').value = (cfg.filters.include_extensions || []).join(', ');
  $('#f-max-size').value = cfg.filters.max_file_size_mb ?? 0;
  $('#f-ignore-hidden').checked = Boolean(cfg.filters.ignore_hidden);
  $('#f-respect-ignore').checked = Boolean(cfg.filters.respect_ignore_files);

  $('#g-poll').value = cfg.general.poll_interval_secs;
  $('#g-debounce').value = cfg.general.debounce_ms;
  $('#g-concurrent').value = cfg.general.max_concurrent_transfers;
  $('#g-max-up').value = cfg.general.max_upload_kbps ?? 0;
  $('#g-max-down').value = cfg.general.max_download_kbps ?? 0;
  $('#g-verify-hashes').checked = Boolean(cfg.general.verify_hashes);
  $('#g-pause-battery').checked = Boolean(cfg.general.pause_on_battery);
  $('#g-auto-updates').checked = cfg.general.auto_check_updates !== false;
  $('#s-recycle-bin').checked = Boolean(cfg.sync.use_recycle_bin);
  $('#s-auto-download').checked = Boolean(cfg.sync.auto_download_new_remote);
  $('#s-conflict').value = cfg.sync.conflict_policy;

  const box = $('#accounts-editor');
  box.innerHTML = '';
  cfg.accounts.forEach((acc, idx) => {
    const rt = (runtime || []).find((r) => r.name === acc.name);
    const isAuth = Boolean(rt?.authenticated);
    const card = document.createElement('div');
    card.className = 'account-card';
    card.dataset.accIdx = String(idx);
    card.innerHTML = `
      <div class="card-bar">
        <div class="badges">
          <strong>${escapeHtml(acc.name)}</strong>
          <span class="badge ${isAuth ? 'badge-ok' : 'badge-warn'}">${isAuth ? 'Conectada' : 'Sin sesión'}</span>
        </div>
        <div class="bar-actions">
          <label class="check"><input type="checkbox" data-field="enabled" ${acc.enabled ? 'checked' : ''}><span>Habilitada</span></label>
          ${isAuth
            ? `<button type="button" class="btn btn-ghost btn-sm" data-logout-acc="${escapeHtml(acc.name)}">Cerrar sesión</button>`
            : `<button type="button" class="btn btn-primary btn-sm" data-login-acc="${escapeHtml(acc.name)}">Iniciar sesión</button>`
          }
        </div>
      </div>
      <div class="grid-2">
        <div class="field"><label>Carpeta local</label><input type="text" class="input" data-field="local_dir" value="${escapeHtml(acc.local_dir)}"></div>
        <div class="field"><label>Tenant</label><input type="text" class="input" data-field="tenant" value="${escapeHtml(acc.tenant)}"></div>
      </div>
      <div class="grid-2">
        <div class="field"><label>Carpetas selectivas (vacío = todo)</label><input type="text" class="input" data-field="selective_folders" value="${escapeHtml((acc.selective_folders || []).join(', '))}"></div>
        <div class="field"><label>Client ID</label><input type="text" class="input" data-field="client_id" value="${escapeHtml(acc.client_id)}"></div>
      </div>
    `;
    box.appendChild(card);
  });

  $$('#accounts-editor [data-login-acc]').forEach((b) => b.addEventListener('click', () => openLoginDialog(b.dataset.loginAcc)));
  $$('#accounts-editor [data-logout-acc]').forEach((b) => b.addEventListener('click', () => logoutAccount(b.dataset.logoutAcc)));
}

/* EXPLORADOR */
function renderBreadcrumbs(path) {
  const nav = $('#exp-breadcrumbs');
  nav.innerHTML = '';
  const root = document.createElement('button');
  root.className = 'crumb-btn';
  root.textContent = explorerSource === 'unified' ? 'OneDrive' : 'Nube';
  root.addEventListener('click', () => loadExplorer(''));
  nav.appendChild(root);

  if (!path) return;
  let accum = '';
  path.split('/').filter(Boolean).forEach((part) => {
    accum = accum ? `${accum}/${part}` : part;
    const sep = document.createElement('span');
    sep.className = 'crumb-sep';
    sep.textContent = '/';
    nav.appendChild(sep);
    const target = accum;
    const b = document.createElement('button');
    b.className = 'crumb-btn';
    b.textContent = part;
    b.addEventListener('click', () => loadExplorer(target));
    nav.appendChild(b);
  });
}

function renderExplorerItems() {
  const box = $('#explorer-list');
  const q = ($('#exp-search')?.value || '').trim().toLowerCase();
  const filtered = explorerItems.filter((it) => {
    if (q && !it.name.toLowerCase().includes(q)) return false;
    if (explorerLocFilter === 'on_prem') return it.location === 'on_prem' || it.location === 'local_only';
    if (explorerLocFilter === 'on_cloud') return it.location === 'on_cloud';
    if (explorerLocFilter === 'excluded') return it.excluded;
    return true;
  });

  box.innerHTML = '';
  if (!filtered.length) {
    box.innerHTML = '<p class="muted-sm" style="padding:1rem;">No hay elementos en esta vista.</p>';
    return;
  }

  for (const it of filtered) {
    const row = document.createElement('div');
    row.className = `exp-row ${it.excluded ? 'is-excluded' : ''}`;

    const nameCell = it.is_dir
      ? `<button type="button" class="folder-btn" data-enter="${escapeHtml(it.path)}">📁 ${escapeHtml(it.name)}</button>`
      : `<span class="truncate" title="${escapeHtml(it.path)}">📄 ${escapeHtml(it.name)}</span>`;

    let badge = '';
    if (it.excluded) badge = '<span class="badge badge-err">✕ Excluido</span>';
    else if (it.location === 'on_prem') badge = '<span class="badge badge-ok">● On-Prem</span>';
    else if (it.location === 'on_cloud') badge = '<span class="badge badge-cloud">☁ On-Cloud</span>';
    else badge = '<span class="badge badge-warn">↑ Local</span>';

    const acts = [];
    if (it.is_dir && !it.excluded) {
      acts.push(`<button class="btn btn-secondary btn-xs" data-dl-folder="${escapeHtml(it.path)}" title="Descargar todos los archivos de esta carpeta">↓ Bajar</button>`);
      acts.push(`<button class="btn btn-ghost btn-xs" data-free-folder="${escapeHtml(it.path)}" title="Liberar espacio local de esta carpeta">☁ Liberar</button>`);
    } else if (!it.is_dir) {
      if (it.location === 'on_cloud' && !it.excluded) {
        acts.push(`<button class="btn btn-primary btn-xs" data-dl-file="${escapeHtml(it.path)}">↓ Descargar</button>`);
      }
      if (it.local_exists) {
        acts.push(`<button class="btn btn-ghost btn-xs" data-open-file="${escapeHtml(it.path)}">Abrir</button>`);
      }
      if (it.location === 'on_prem' && it.remote_id) {
        acts.push(`<button class="btn btn-ghost btn-xs" data-free-file="${escapeHtml(it.path)}" title="Dejar solo en la nube">☁ Liberar</button>`);
      }
      if (it.remote_id) {
        acts.push(`<button class="btn btn-ghost btn-xs" data-share="${escapeHtml(it.path)}" title="Copiar enlace compartido">🔗</button>`);
        acts.push(`<button class="btn btn-ghost btn-xs" data-versions="${escapeHtml(it.path)}" title="Historial de versiones">◷</button>`);
      }
    }
    acts.push(`<button class="btn ${it.excluded ? 'btn-secondary' : 'btn-danger'} btn-xs" data-excl="${escapeHtml(it.path)}" data-dir="${it.is_dir ? '1' : '0'}" data-val="${it.excluded ? '0' : '1'}">${it.excluded ? 'Incluir' : 'Excluir'}</button>`);

    row.innerHTML = `
      <div class="exp-name-cell">${nameCell}</div>
      <span class="mono-xs">${it.is_dir ? 'Carpeta' : formatBytes(it.size)}</span>
      <div>${badge}</div>
      <div class="bar-actions" style="justify-content:flex-end;">${acts.join('')}</div>
    `;
    box.appendChild(row);
  }

  $$('[data-enter]').forEach((b) => b.addEventListener('click', () => loadExplorer(b.dataset.enter)));
  $$('[data-open-file]').forEach((b) => b.addEventListener('click', () => postJson('/api/explorer/open', { path: b.dataset.openFile })));
  $$('[data-dl-file]').forEach((b) => b.addEventListener('click', async () => {
    b.disabled = true; b.textContent = 'Bajando...';
    await postJson('/api/explorer/download', { path: b.dataset.dlFile });
    await loadExplorer(explorerPath); await fetchState();
  }));
  $$('[data-free-file]').forEach((b) => b.addEventListener('click', async () => {
    await postJson('/api/explorer/free-space', { path: b.dataset.freeFile });
    await loadExplorer(explorerPath); await fetchState();
  }));
  $$('[data-dl-folder]').forEach((b) => b.addEventListener('click', async () => {
    await postJson('/api/explorer/download-folder', { path: b.dataset.dlFolder });
  }));
  $$('[data-free-folder]').forEach((b) => b.addEventListener('click', async () => {
    await postJson('/api/explorer/free-folder', { path: b.dataset.freeFolder });
    await loadExplorer(explorerPath); await fetchState();
  }));
  $$('[data-share]').forEach((b) => b.addEventListener('click', async () => {
    const res = await fetch('/api/explorer/share', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ path: b.dataset.share, edit: false }) });
    const data = await res.json();
    if (data.ok && data.url) {
      try { await navigator.clipboard.writeText(data.url); showToast('Enlace compartido copiado al portapapeles'); }
      catch (_) { showToast(data.url); }
    } else {
      showToast(data.message || 'No se pudo generar el enlace');
    }
  }));
  $$('[data-versions]').forEach((b) => b.addEventListener('click', () => openVersionsDialog(b.dataset.versions)));
  $$('[data-excl]').forEach((b) => b.addEventListener('click', async () => {
    await postJson('/api/explorer/toggle-exclude', { path: b.dataset.excl, is_dir: b.dataset.dir === '1', exclude: b.dataset.val === '1' });
    await loadExplorer(explorerPath); await fetchState();
  }));
}

async function loadExplorer(path = '') {
  explorerPath = path;
  renderBreadcrumbs(path);
  $('#btn-exp-up').disabled = !path;
  const box = $('#explorer-list');
  box.innerHTML = '<p class="muted-xs" style="padding:1rem;">Cargando...</p>';
  try {
    const res = await fetch(`/api/explorer/list?source=${encodeURIComponent(explorerSource)}&path=${encodeURIComponent(path)}`);
    const data = await res.json();
    if (!res.ok) { box.innerHTML = `<p class="muted-sm" style="padding:1rem;">${escapeHtml(data.error || 'Error')}</p>`; return; }
    explorerItems = data.items || [];
    renderExplorerItems();
  } catch (e) {
    box.innerHTML = `<p class="muted-sm" style="padding:1rem;">${escapeHtml(e.message)}</p>`;
  }
}

async function openVersionsDialog(path) {
  $('#versions-path').textContent = path;
  const list = $('#versions-list');
  list.innerHTML = '<p class="muted-xs">Consultando historial en OneDrive...</p>';
  $('#versions-dialog').showModal();

  const res = await fetch(`/api/explorer/versions?path=${encodeURIComponent(path)}`);
  const data = await res.json();
  list.innerHTML = '';
  if (!res.ok || !(data.versions || []).length) {
    list.innerHTML = `<p class="muted-sm">${escapeHtml(data.error || 'No hay versiones anteriores disponibles.')}</p>`;
    return;
  }
  for (const v of data.versions) {
    const row = document.createElement('div');
    row.className = 'recent-row';
    const dt = v.lastModifiedDateTime ? new Date(v.lastModifiedDateTime).toLocaleString() : '—';
    row.innerHTML = `
      <div>
        <strong>Versión ${escapeHtml(v.id)}</strong>
        <div class="mono-xs">${escapeHtml(dt)} · ${formatBytes(v.size || 0)}</div>
      </div>
      <button class="btn btn-secondary btn-xs" data-restore-v="${escapeHtml(v.id)}">Restaurar</button>
    `;
    list.appendChild(row);
  }
  $$('[data-restore-v]').forEach((b) => {
    b.addEventListener('click', async () => {
      await postJson('/api/explorer/restore-version', { path, version_id: b.dataset.restoreV });
      $('#versions-dialog').close();
    });
  });
}

/* BÚSQUEDA GLOBAL CTRL+K */
function openCmdPalette() {
  const dlg = $('#cmd-dialog');
  dlg.showModal();
  const inp = $('#cmd-input');
  inp.value = '';
  inp.focus();
  $('#cmd-results').innerHTML = '<p class="muted-sm cmd-empty">Busca al instante en todo tu OneDrive (On-Prem y On-Cloud).</p>';
}

async function runGlobalSearch(q) {
  const box = $('#cmd-results');
  if (!q.trim()) {
    box.innerHTML = '<p class="muted-sm cmd-empty">Escribe al menos 1 carácter...</p>';
    return;
  }
  const res = await fetch(`/api/search?q=${encodeURIComponent(q)}`);
  const items = await res.json();
  box.innerHTML = '';
  if (!items.length) {
    box.innerHTML = '<p class="muted-sm cmd-empty">Sin resultados en el índice local.</p>';
    return;
  }
  for (const it of items) {
    const row = document.createElement('div');
    row.className = 'cmd-item';
    const base = fileBaseName(it.rel_path);
    const loc = it.local_present
      ? '<span class="badge badge-ok">● On-Prem</span>'
      : '<span class="badge badge-cloud">☁ On-Cloud</span>';
    row.innerHTML = `
      <div style="min-width:0;flex:1;">
        <button type="button" class="file-name-btn" title="${escapeHtml(it.rel_path)}" data-reveal-path>${it.is_dir ? '📁' : '📄'} ${escapeHtml(base)}</button>
        <div class="file-path-reveal" hidden>${escapeHtml(it.rel_path)}</div>
      </div>
      <div class="bar-actions">
        ${loc}
        ${!it.is_dir && !it.local_present ? `<button class="btn btn-primary btn-xs" data-cmd-dl="${escapeHtml(it.rel_path)}">↓ Descargar</button>` : ''}
        ${it.local_present ? `<button class="btn btn-secondary btn-xs" data-cmd-open="${escapeHtml(it.rel_path)}">Abrir</button>` : ''}
      </div>
    `;
    box.appendChild(row);
  }
  $$('#cmd-results [data-reveal-path]').forEach((b) => {
    b.addEventListener('click', () => {
      const p = b.nextElementSibling;
      if (p) p.hidden = !p.hidden;
    });
  });
  $$('[data-cmd-open]').forEach((b) => b.addEventListener('click', () => postJson('/api/explorer/open', { path: b.dataset.cmdOpen })));
  $$('[data-cmd-dl]').forEach((b) => b.addEventListener('click', async () => {
    b.disabled = true; b.textContent = '...';
    await postJson('/api/explorer/download', { path: b.dataset.cmdDl });
    runGlobalSearch($('#cmd-input').value);
    fetchState();
  }));
}

async function postJson(url, payload = {}) {
  const res = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(payload) });
  const body = await res.json();
  if (body.message) showToast(body.message);
  return body;
}

async function loadQuota() {
  try {
    const res = await fetch('/api/onedrive/quota');
    if (!res.ok) return;
    const q = await res.json();
    if (q.total > 0) {
      $('#quota-bar').value = Math.min(100, Math.round((q.used / q.total) * 100));
      $('#quota-text').textContent = `${formatBytes(q.used)} / ${formatBytes(q.total)}`;
    }
  } catch (_) {}
}

async function loadRecentFiles() {
  try {
    const res = await fetch('/api/sync/recent-files');
    const items = await res.json();
    const list = $('#recent-files-list');
    list.innerHTML = '';
    if (!items.length) {
      list.innerHTML = '<li class="muted-xs">Aún no hay archivos indexados.</li>';
      return;
    }
    for (const it of items.slice(0, 30)) {
      const li = document.createElement('li');
      li.className = 'recent-row-wrap';
      const base = fileBaseName(it.rel_path);
      li.innerHTML = `
        <div class="recent-row-main">
          <button type="button" class="file-name-btn" title="${escapeHtml(it.rel_path)}" data-reveal-path>📄 ${escapeHtml(base)}</button>
          <div class="bar-actions">
            <span class="badge ${it.local_present ? 'badge-ok' : 'badge-cloud'}">${it.local_present ? '● On-Prem' : '☁ On-Cloud'}</span>
            <span class="mono-xs">${formatBytes(it.size)}</span>
            ${it.local_present
              ? `<button type="button" class="btn btn-ghost btn-xs" data-rec-open="${escapeHtml(it.rel_path)}">Abrir</button>`
              : `<button type="button" class="btn btn-primary btn-xs" data-rec-dl="${escapeHtml(it.rel_path)}">↓ Descargar</button>`
            }
          </div>
        </div>
        <div class="file-path-reveal" hidden>${escapeHtml(it.rel_path)}</div>
      `;
      list.appendChild(li);
    }
    $$('#recent-files-list [data-reveal-path]').forEach((b) => {
      b.addEventListener('click', () => {
        const rev = b.closest('.recent-row-wrap')?.querySelector('.file-path-reveal');
        if (rev) rev.hidden = !rev.hidden;
      });
    });
    $$('[data-rec-open]').forEach((b) => b.addEventListener('click', () => postJson('/api/explorer/open', { path: b.dataset.recOpen })));
    $$('[data-rec-dl]').forEach((b) => b.addEventListener('click', async () => {
      b.disabled = true; b.textContent = '...';
      await postJson('/api/explorer/download', { path: b.dataset.recDl });
      await loadRecentFiles();
      await fetchState();
    }));
  } catch (_) {}
}

function openLoginDialog(preferred = null) {
  if (!appState?.config?.accounts?.length) { showToast('Primero agrega una cuenta.'); return; }
  const sel = $('#login-account');
  sel.innerHTML = '';
  for (const acc of appState.config.accounts) {
    const opt = document.createElement('option');
    opt.value = acc.name;
    opt.textContent = `${acc.name} (${acc.tenant})`;
    sel.appendChild(opt);
  }
  if (preferred) sel.value = preferred;
  const syncCid = () => {
    const cur = appState.config.accounts.find((a) => a.name === sel.value);
    const cid = cur?.client_id || '';
    $('#login-client-id').value = cid === 'TU_CLIENT_ID_AQUI' || cid === '14d82eec-204b-4c2f-b7e8-296a70dab67e' ? '' : cid;
  };
  sel.onchange = syncCid;
  syncCid();
  $('#login-dialog').showModal();
}

async function logoutAccount(account) {
  await postJson('/api/auth/logout', { account });
  await fetchState();
}

async function fetchState() {
  const res = await fetch('/api/state');
  const data = await res.json();
  appState = data;
  renderStatus(data.status, data.status_label);
  renderOverview(data);
  renderSettings(data.config, data.accounts_runtime);
}

async function saveConfigObject(cfg) {
  const body = await postJson('/api/config', cfg);
  if (body.ok) await fetchState();
}

async function loadRawToml() {
  const res = await fetch('/api/config/raw');
  $('#raw-toml').value = (await res.json()).toml || '';
}

function connectSSE() {
  const es = new EventSource('/api/events');
  es.addEventListener('progress', (m) => { try { renderProgress(JSON.parse(m.data)); } catch (_) {} });
  es.addEventListener('activity', () => {
    clearTimeout(sseRefreshTimer);
    sseRefreshTimer = setTimeout(() => { fetchState(); loadRecentFiles(); }, 400);
  });
}

function bindEvents() {
  $$('.nav-btn').forEach((b) => b.addEventListener('click', () => switchTab(b.dataset.tab)));
  $$('[data-set-theme]').forEach((b) => b.addEventListener('click', () => setTheme(b.dataset.setTheme)));
  $$('[data-close-dialog]').forEach((b) => b.addEventListener('click', () => $(`#${b.dataset.closeDialog}`).close()));

  document.addEventListener('keydown', (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      openCmdPalette();
    }
  });
  $('#btn-open-cmd').addEventListener('click', openCmdPalette);
  $('#cmd-dialog').addEventListener('click', (e) => { if (e.target === $('#cmd-dialog')) $('#cmd-dialog').close(); });
  $('#cmd-input').addEventListener('input', (e) => {
    clearTimeout(searchTimer);
    searchTimer = setTimeout(() => runGlobalSearch(e.target.value), 120);
  });

  $$('[data-act-filter]').forEach((b) => b.addEventListener('click', () => {
    activityFilter = b.dataset.actFilter;
    $$('[data-act-filter]').forEach((x) => x.classList.toggle('is-active', x === b));
    if (appState) renderActivity(appState.recent_activity);
  }));

  $$('[data-exp-source]').forEach((b) => b.addEventListener('click', () => {
    explorerSource = b.dataset.expSource;
    $$('[data-exp-source]').forEach((x) => x.classList.toggle('is-active', x === b));
    loadExplorer('');
  }));

  $$('[data-exp-loc]').forEach((b) => b.addEventListener('click', () => {
    explorerLocFilter = b.dataset.expLoc;
    $$('[data-exp-loc]').forEach((x) => x.classList.toggle('is-active', x === b));
    renderExplorerItems();
  }));

  $('#exp-search').addEventListener('input', renderExplorerItems);
  $('#btn-reload-explorer').addEventListener('click', () => loadExplorer(explorerPath));
  $('#btn-exp-up').addEventListener('click', () => {
    if (!explorerPath) return;
    const parts = explorerPath.split('/').filter(Boolean);
    parts.pop();
    loadExplorer(parts.join('/'));
  });

  $('#btn-sync-now').addEventListener('click', () => postJson('/api/action/sync'));
  $('#btn-toggle-pause').addEventListener('click', async () => {
    const isPaused = appState?.status?.kind === 'paused';
    await postJson(isPaused ? '/api/action/resume' : '/api/action/pause');
    await fetchState();
  });
  $('#btn-open-folder').addEventListener('click', () => postJson('/api/action/open-folder', {}));
  $('#btn-banner-login').addEventListener('click', () => openLoginDialog());
  $('#btn-refresh-files').addEventListener('click', loadRecentFiles);
  $('#btn-refresh-conflicts').addEventListener('click', fetchState);

  $('#btn-import-od').addEventListener('click', async () => { await postJson('/api/onedrive/import'); await fetchState(); });
  $('#btn-toggle-od').addEventListener('click', async () => {
    const mode = $('#btn-toggle-od').dataset.mode;
    await postJson(mode === 'disable' ? '/api/onedrive/disable' : '/api/onedrive/enable');
    await fetchState();
  });

  $('#sys-autostart').addEventListener('change', async (e) => {
    const body = await postJson('/api/system/autostart', { enabled: e.target.checked });
    if (!body.ok) e.target.checked = !e.target.checked;
  });
  $('#sys-context-menu').addEventListener('change', async (e) => {
    const body = await postJson('/api/system/context-menu', { enabled: e.target.checked });
    if (!body.ok) e.target.checked = !e.target.checked;
  });
  $('#sys-cloud-filter').addEventListener('change', async (e) => {
    const body = await postJson('/api/system/cloud-filter', { enabled: e.target.checked });
    if (!body.ok) e.target.checked = !e.target.checked;
    await fetchState();
  });

  $('#login-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const body = await postJson('/api/auth/login', { account: $('#login-account').value, client_id: $('#login-client-id').value.trim() });
    if (body.ok) $('#login-dialog').close();
  });

  $('#btn-save-filters').addEventListener('click', async () => {
    if (!appState) return;
    const cfg = structuredClone(appState.config);
    cfg.filters.exclude_patterns = $('#f-exclude-patterns').value.split('\n').map((s) => s.trim()).filter(Boolean);
    cfg.filters.exclude_extensions = splitCsv($('#f-exclude-ext').value);
    cfg.filters.include_extensions = splitCsv($('#f-include-ext').value);
    cfg.filters.max_file_size_mb = Number($('#f-max-size').value) || 0;
    cfg.filters.ignore_hidden = $('#f-ignore-hidden').checked;
    cfg.filters.respect_ignore_files = $('#f-respect-ignore').checked;
    await saveConfigObject(cfg);
  });

  $('#filter-test-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    const res = await fetch('/api/filter/test', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ path: $('#test-path').value, is_dir: $('#test-is-dir').checked, size_mb: Number($('#test-size').value) || 0 }),
    });
    const d = await res.json();
    const out = $('#filter-test-result');
    out.hidden = false;
    out.className = `test-pill ${d.allowed ? 'allowed' : 'blocked'}`;
    out.textContent = `${d.allowed ? '✓ PERMITIDO' : '✕ EXCLUIDO'}: ${d.reason}`;
  });

  $('#btn-save-sync').addEventListener('click', async () => {
    if (!appState) return;
    const cfg = structuredClone(appState.config);
    cfg.general.poll_interval_secs = Number($('#g-poll').value) || 60;
    cfg.general.debounce_ms = Number($('#g-debounce').value) || 1500;
    cfg.general.max_concurrent_transfers = Number($('#g-concurrent').value) || 4;
    cfg.general.max_upload_kbps = Number($('#g-max-up').value) || 0;
    cfg.general.max_download_kbps = Number($('#g-max-down').value) || 0;
    cfg.general.verify_hashes = $('#g-verify-hashes').checked;
    cfg.general.pause_on_battery = $('#g-pause-battery').checked;
    cfg.general.auto_check_updates = $('#g-auto-updates').checked;
    cfg.sync.use_recycle_bin = $('#s-recycle-bin').checked;
    cfg.sync.auto_download_new_remote = $('#s-auto-download').checked;
    cfg.sync.conflict_policy = $('#s-conflict').value;

    $$('#accounts-editor [data-acc-idx]').forEach((row) => {
      const acc = cfg.accounts[Number(row.dataset.accIdx)];
      if (!acc) return;
      acc.enabled = row.querySelector('[data-field="enabled"]').checked;
      acc.client_id = row.querySelector('[data-field="client_id"]').value.trim();
      acc.tenant = row.querySelector('[data-field="tenant"]').value.trim() || 'common';
      acc.local_dir = row.querySelector('[data-field="local_dir"]').value.trim();
      acc.selective_folders = splitCsv(row.querySelector('[data-field="selective_folders"]').value);
    });
    await saveConfigObject(cfg);
  });

  $('#btn-add-account').addEventListener('click', () => $('#add-account-dialog').showModal());
  $('#add-account-form').addEventListener('submit', async (e) => {
    e.preventDefault();
    if (!appState) return;
    const cfg = structuredClone(appState.config);
    cfg.accounts.push({
      name: $('#na-name').value.trim(),
      enabled: true,
      client_id: $('#na-client-id').value.trim(),
      tenant: $('#na-tenant').value,
      local_dir: $('#na-local-dir').value.trim(),
      remote_root: '',
      selective_folders: [],
      extra_exclude_patterns: [],
    });
    $('#add-account-dialog').close();
    e.target.reset();
    await saveConfigObject(cfg);
  });

  $('#btn-reload-toml').addEventListener('click', loadRawToml);
  $('#btn-save-toml').addEventListener('click', async () => {
    const b = await postJson('/api/config/raw', { toml: $('#raw-toml').value });
    if (b.ok) await fetchState();
  });

  $('#btn-check-updates').addEventListener('click', triggerUpdateCheck);
  $('#btn-install-update').addEventListener('click', triggerUpdateInstall);
  $('#btn-banner-update').addEventListener('click', triggerUpdateInstall);
  $('#btn-banner-dismiss').addEventListener('click', () => {
    $('#update-banner').hidden = true;
  });
}

let updateDismissed = false;

function renderUpdateInfo(info) {
  if (!info) return;
  const cur = info.current_version ? `v${info.current_version}` : 'v0.2.0';
  $('#app-version-chip').textContent = cur;
  $('#upd-current-ver').textContent = cur;

  const statusEl = $('#upd-status-text');
  const installBtn = $('#btn-install-update');
  const banner = $('#update-banner');

  if (info.error) {
    statusEl.textContent = info.error;
    installBtn.hidden = true;
    banner.hidden = true;
    return;
  }

  if (info.update_available && info.latest_version) {
    const latest = `v${info.latest_version}`;
    const sizeTxt = info.asset_size ? ` (${formatBytes(info.asset_size)})` : '';
    statusEl.textContent = `Disponible ${latest}${sizeTxt}`;
    installBtn.hidden = false;
    installBtn.textContent = `Instalar ${latest}`;
    $('#update-banner-ver').textContent = latest;
    $('#update-banner-notes').textContent = info.release_notes
      ? info.release_notes.split('\n')[0].slice(0, 140)
      : 'Descarga e instala la actualización automáticamente sin perder tu configuración.';
    if (!updateDismissed) banner.hidden = false;
  } else if (info.checked_at) {
    statusEl.textContent = `Todo al día (comprobado ${formatTime(info.checked_at)})`;
    installBtn.hidden = true;
    banner.hidden = true;
  } else {
    statusEl.textContent = 'Listo para comprobar';
    installBtn.hidden = true;
  }
}

async function fetchUpdateStatus() {
  try {
    const res = await fetch('/api/update/status');
    if (res.ok) renderUpdateInfo(await res.json());
  } catch { /* ignore */ }
}

async function triggerUpdateCheck() {
  const btn = $('#btn-check-updates');
  btn.disabled = true;
  $('#upd-status-text').textContent = 'Buscando en GitHub Releases...';
  try {
    const res = await fetch('/api/update/check', { method: 'POST' });
    const info = await res.json();
    updateDismissed = false;
    renderUpdateInfo(info);
    if (info.update_available && info.latest_version) {
      showToast(`Nueva versión disponible: v${info.latest_version}`);
    } else if (!info.error) {
      showToast(`Ya tienes la última versión (v${info.current_version})`);
    }
  } catch (e) {
    showToast(`No se pudo verificar actualizaciones: ${e.message}`);
  } finally {
    btn.disabled = false;
  }
}

async function triggerUpdateInstall() {
  const btns = [$('#btn-install-update'), $('#btn-banner-update')];
  btns.forEach((b) => { if (b) { b.disabled = true; b.textContent = 'Descargando...'; } });
  showToast('Descargando actualización de LapiDrive...');
  try {
    const res = await fetch('/api/update/install', { method: 'POST' });
    const d = await res.json();
    showToast(d.message || (d.ok ? 'Reiniciando LapiDrive...' : 'Error instalando actualización'));
    if (!d.ok) {
      btns.forEach((b) => { if (b) { b.disabled = false; b.textContent = 'Actualizar ahora'; } });
    }
  } catch {
    showToast('Actualizando y reiniciando LapiDrive...');
  }
}

setTheme(localStorage.getItem('lapidrive-theme') || 'dark');
bindEvents();
fetchState().then(() => {
  connectSSE();
  loadQuota();
  loadRecentFiles();
  fetchUpdateStatus();
  setTimeout(fetchUpdateStatus, 8500);
});
