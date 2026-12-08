/* Panel tambahan ctsd untuk WebUI bawaan: status daemon, Auto-mode (layar-off dkk), profil aplikasi, log.
 * WebUI bawaan tidak punya opsi ini. Skrip ini disuntik oleh tools/build.py dan hanya memakai
 * jembatan KernelSU (ksu.exec); index.js bawaan tidak diubah. */
(function () {
  'use strict';
  var BIN = 'ctsFor8sGen4';
  var DIR = '/storage/emulated/0/Android/ctsFor8sGen4';
  var MODES = ['powersave', 'balance', 'performance', 'fast'];
  var seq = 0;

  function sh(cmd) {
    return new Promise(function (resolve) {
      var cb = '__ctsd_cb_' + (++seq);
      window[cb] = function (code, out, err) {
        try { delete window[cb]; } catch (e) { window[cb] = undefined; }
        resolve({ code: code, out: out || '', err: err || '' });
      };
      try {
        window.ksu.exec(cmd, '{}', cb);
      } catch (e) {
        resolve({ code: -1, out: '', err: String(e) });
      }
    });
  }

  function el(tag, attrs, kids) {
    var n = document.createElement(tag);
    Object.keys(attrs || {}).forEach(function (k) {
      if (k === 'text') n.textContent = attrs[k];
      else if (k === 'class') n.className = attrs[k];
      else if (k.indexOf('on') === 0) n.addEventListener(k.slice(2), attrs[k]);
      else n.setAttribute(k, attrs[k]);
    });
    (kids || []).forEach(function (c) { if (c) n.appendChild(typeof c === 'string' ? document.createTextNode(c) : c); });
    return n;
  }

  var css = [
    ':root{--cp-bg:#fff;--cp-fg:#1b1d21;--cp-mut:#667;--cp-line:#d8dbe2;--cp-acc:#2457d6;--cp-ok:#17803d;--cp-bad:#b3261e;--cp-card:#f4f6fa}',
    '@media (prefers-color-scheme:dark){:root{--cp-bg:#16181d;--cp-fg:#e8eaee;--cp-mut:#9aa3b2;--cp-line:#2d323c;--cp-acc:#7aa2ff;--cp-ok:#5fd18a;--cp-bad:#ff8a80;--cp-card:#1f2229}}',
    '#ctsd-fab{position:fixed;right:16px;bottom:16px;z-index:99998;border:0;border-radius:999px;padding:12px 18px;font:600 14px system-ui,sans-serif;background:var(--cp-acc);color:#fff;box-shadow:0 2px 10px rgba(0,0,0,.35)}',
    '#ctsd-sheet{position:fixed;inset:0;z-index:99999;background:var(--cp-bg);color:var(--cp-fg);font:14px/1.45 system-ui,sans-serif;display:none;flex-direction:column}',
    '#ctsd-sheet.open{display:flex}',
    '#ctsd-sheet header{display:flex;align-items:center;gap:8px;padding:12px 16px;border-bottom:1px solid var(--cp-line)}',
    '#ctsd-sheet header h1{flex:1;margin:0;font-size:16px}',
    '#ctsd-sheet button{font:inherit;color:inherit;background:var(--cp-card);border:1px solid var(--cp-line);border-radius:8px;padding:8px 12px}',
    '#ctsd-sheet button.pri{background:var(--cp-acc);border-color:var(--cp-acc);color:#fff}',
    '#ctsd-tabs{display:flex;gap:6px;padding:8px 16px;border-bottom:1px solid var(--cp-line)}',
    '#ctsd-tabs button.on{border-color:var(--cp-acc);color:var(--cp-acc);font-weight:600}',
    '#ctsd-body{flex:1;overflow:auto;padding:12px 16px 32px}',
    '#ctsd-body section{margin:0 0 16px}',
    '#ctsd-body h2{font-size:13px;text-transform:uppercase;letter-spacing:.04em;color:var(--cp-mut);margin:16px 0 6px}',
    '#ctsd-body .row{display:flex;align-items:center;gap:10px;padding:8px 0;border-bottom:1px solid var(--cp-line)}',
    '#ctsd-body .row>label,#ctsd-body .row>.k{flex:1}',
    '#ctsd-body .k{color:var(--cp-mut)}',
    '#ctsd-body input[type=number],#ctsd-body select,#ctsd-body textarea{font:inherit;color:inherit;background:var(--cp-card);border:1px solid var(--cp-line);border-radius:6px;padding:6px 8px}',
    '#ctsd-body input[type=number]{width:84px}',
    '#ctsd-body textarea{width:100%;box-sizing:border-box;min-height:96px;font-family:ui-monospace,monospace;font-size:12px}',
    '#ctsd-body input[type=checkbox]{width:20px;height:20px}',
    '#ctsd-body pre{margin:0;white-space:pre-wrap;word-break:break-word;font:12px/1.4 ui-monospace,monospace;background:var(--cp-card);border:1px solid var(--cp-line);border-radius:8px;padding:10px}',
    '#ctsd-body .ok{color:var(--cp-ok)}#ctsd-body .bad{color:var(--cp-bad)}',
    '#ctsd-body .hint{color:var(--cp-mut);font-size:12px;margin:6px 0}',
    '#ctsd-msg{padding:8px 16px;font-size:13px}'
  ].join('\n');

  // Bagian WebUI bawaan yang fungsinya sudah dihapus dari daemon (tidak bekerja di garnet/kernel 6.6):
  // kartu "Core Online" dan lima kolom knob CFS. index.js (diobfuskasi) tidak diubah; elemen hanya disembunyikan.
  var DEAD_INPUTS = ['scheduler-latency_ns', 'scheduler-migration_cost_ns', 'scheduler-min_granularity_ns',
    'scheduler-wakeup_granularity_ns', 'scheduler-nr_migrate'];

  function hideLegacy() {
    var core = document.getElementById('core-settings');
    var card = core && core.closest('.config-card');
    if (card) card.style.display = 'none';
    DEAD_INPUTS.forEach(function (id) {
      var input = document.getElementById(id);
      var row = input && input.closest('.config-item');
      if (row) row.style.display = 'none';
    });
  }

  function watchLegacy() {
    hideLegacy();
    try {
      new MutationObserver(hideLegacy).observe(document.body, { childList: true, subtree: true });
    } catch (e) { /* tanpa MutationObserver: cukup sekali */ }
  }

  var fab, sheet, body, msg, tabs, current = 'status', timer = null;

  function say(text, bad) {
    msg.textContent = text || '';
    msg.className = bad ? 'bad' : 'ok';
  }

  function stopTimer() { if (timer) { clearInterval(timer); timer = null; } }

  // ------------------------------------------------------------------ Status
  function parseSections(out) {
    var res = {}, name = null;
    out.split('\n').forEach(function (line) {
      var m = /^##(\w+)$/.exec(line);
      if (m) { name = m[1]; res[name] = []; } else if (name) { res[name].push(line); }
    });
    Object.keys(res).forEach(function (k) { res[k] = res[k].join('\n').trim(); });
    return res;
  }

  function kv(k, v, cls) {
    return el('div', { class: 'row' }, [el('span', { class: 'k', text: k }), el('span', { class: cls || '', text: v })]);
  }

  function renderStatus() {
    var cmd = [
      "echo '##PID'; pidof " + BIN,
      "echo '##STATUS'; cat " + DIR + '/status.json 2>/dev/null',
      "echo '##PANEL'; for b in /sys/class/backlight/*; do echo \"$(basename $b) bl_power=$(cat $b/bl_power 2>/dev/null) brightness=$(cat $b/brightness 2>/dev/null)\"; done"
    ].join('; ');
    return sh(cmd).then(function (r) {
      var s = parseSections(r.out), st = null;
      try { st = s.STATUS ? JSON.parse(s.STATUS) : null; } catch (e) { st = null; }
      body.textContent = '';
      var running = !!s.PID;
      body.appendChild(kv('Daemon', running ? 'berjalan (pid ' + s.PID.split(/\s+/)[0] + ')' : 'tidak berjalan', running ? 'ok' : 'bad'));
      if (st) {
        body.appendChild(kv('Mode pilihan (mode.txt)', st.mode));
        body.appendChild(kv('Mode efektif', st.effective_mode + (st.reasons && st.reasons.length ? ' (' + st.reasons.join(', ') + ')' : '')));
        if (st.app_mode) body.appendChild(kv('Profil aplikasi', (st.foreground_app || '?') + ' -> ' + st.app_mode));
        body.appendChild(kv('Terapan terakhir', st.last_apply_unix ? new Date(st.last_apply_unix * 1000).toLocaleTimeString() + ' (' + st.last_apply_written + ' ditulis, ' + st.last_apply_failed + ' gagal)' : '-', st.last_apply_failed ? 'bad' : ''));
        body.appendChild(kv('Node di snapshot', String(st.snapshot_nodes)));
      } else {
        body.appendChild(kv('status.json', 'tidak ada (daemon belum jalan atau belum menerapkan)', 'bad'));
      }
      body.appendChild(el('h2', { text: 'Layar (sumber deteksi)' }));
      body.appendChild(el('pre', { text: s.PANEL || 'tidak ada /sys/class/backlight' }));
      body.appendChild(el('div', { class: 'hint', text: 'bl_power=0 berarti layar nyala (mati = 4). Daftar transisi layar ada di tab Log.' }));
    });
  }

  // ------------------------------------------------------------------ Auto-mode
  var cfg = null;

  function modeSelect(value) {
    var s = el('select');
    MODES.forEach(function (m) { s.appendChild(el('option', { value: m, text: m })); });
    s.value = MODES.indexOf(value) >= 0 ? value : 'powersave';
    return s;
  }

  function check(label, checked) {
    var c = el('input', { type: 'checkbox' });
    c.checked = !!checked;
    return { box: c, row: el('label', { text: label }) };
  }

  function num(value, min, max) {
    return el('input', { type: 'number', min: String(min), max: String(max), value: String(value) });
  }

  function renderAuto() {
    return sh('cat ' + DIR + '/config.json').then(function (r) {
      body.textContent = '';
      try { cfg = JSON.parse(r.out); } catch (e) {
        body.appendChild(el('pre', { class: 'bad', text: 'config.json tidak terbaca/valid:\n' + (r.err || e.message) }));
        return;
      }
      var a = cfg.AutoMode || {}, so = a.ScreenOff || {}, lb = a.LowBattery || {}, ht = a.HighTemp || {};
      var ap = cfg.AppProfiles || {};
      var f = {};

      function addRow(parent, label, control) {
        parent.appendChild(el('div', { class: 'row' }, [el('span', { class: 'k', text: label }), control]));
      }
      function addCheck(label, v) {
        var c = check(label, v);
        body.appendChild(el('div', { class: 'row' }, [c.row, c.box]));
        return c.box;
      }

      body.appendChild(el('h2', { text: 'Auto-mode' }));
      f.enable = addCheck('Aktifkan Auto-mode (induk semua aturan di bawah)', a.enable === true || a.enable === 1 || a.enable === '1' || a.enable === 'true');
      f.poll = num(a.poll_interval_s || 30, 5, 600);
      addRow(body, 'Cadangan polling (detik)', f.poll);

      body.appendChild(el('h2', { text: 'Saat layar mati' }));
      f.soEnable = addCheck('Turunkan mode saat layar mati', so.enable === true || so.enable === 1 || so.enable === '1' || so.enable === 'true');
      f.soMode = modeSelect(so.mode);
      addRow(body, 'Mode saat layar mati', f.soMode);

      body.appendChild(el('h2', { text: 'Baterai rendah' }));
      f.lbEnable = addCheck('Turunkan mode saat baterai rendah', lb.enable === true || lb.enable === 1 || lb.enable === '1' || lb.enable === 'true');
      f.lbThr = num(lb.threshold != null ? lb.threshold : 20, 1, 99);
      addRow(body, 'Ambang (%)', f.lbThr);
      f.lbMode = modeSelect(lb.mode);
      addRow(body, 'Mode', f.lbMode);

      body.appendChild(el('h2', { text: 'Suhu tinggi' }));
      f.htEnable = addCheck('Turunkan mode saat suhu tinggi', ht.enable === true || ht.enable === 1 || ht.enable === '1' || ht.enable === 'true');
      f.htThr = num(ht.threshold != null ? ht.threshold : 42, 30, 80);
      addRow(body, 'Ambang (°C)', f.htThr);
      f.htMode = modeSelect(ht.mode || 'balance');
      addRow(body, 'Mode', f.htMode);

      body.appendChild(el('h2', { text: 'Profil per-aplikasi' }));
      f.apEnable = addCheck('Aktifkan profil per-aplikasi', ap.enable === true || ap.enable === 1 || ap.enable === '1' || ap.enable === 'true');
      var lines = Object.keys(ap.apps || {}).map(function (k) { return k + '=' + ap.apps[k]; }).join('\n');
      f.apList = el('textarea', { placeholder: 'com.contoh.game=fast\ncom.contoh.baca=powersave' });
      f.apList.value = lines;
      body.appendChild(f.apList);
      body.appendChild(el('div', { class: 'hint', text: 'Satu per baris: paket=mode. Mode: ' + MODES.join(', ') + '. Aturan Auto-mode tetap bisa menurunkannya.' }));

      var sch = (cfg.Function && cfg.Function.Scheduler) || {};
      body.appendChild(el('h2', { text: 'Scheduler (node yang ada di garnet)' }));
      f.pelt = el('select');
      [['', 'tidak diatur'], ['1', '1 (bawaan, half-life 32 ms)'], ['2', '2 (16 ms)'], ['4', '4 (8 ms)']].forEach(function (o) {
        f.pelt.appendChild(el('option', { value: o[0], text: o[1] }));
      });
      f.pelt.value = ['1', '2', '4'].indexOf(String(sch.sched_pelt_multiplier)) >= 0 ? String(sch.sched_pelt_multiplier) : '';
      addRow(body, 'sched_pelt_multiplier', f.pelt);
      f.rtMin = el('input', { type: 'number', min: '0', max: '1024', placeholder: 'kosong = tidak diatur' });
      f.rtMin.value = sch.sched_util_clamp_min_rt_default != null ? String(sch.sched_util_clamp_min_rt_default) : '';
      addRow(body, 'sched_util_clamp_min_rt_default (0-1024)', f.rtMin);
      body.appendChild(el('div', { class: 'hint', text: 'Bawaan kernel: pelt 1, rt_default 1024 (task RT langsung minta frekuensi tertinggi). Menurunkan rt_default menghemat daya, tetapi audio/UI RT bisa kurang responsif. Tidak ada efek bila "Scheduler" di tab Config bawaan dimatikan.' }));

      body.appendChild(el('div', { class: 'row' }, [
        el('button', { class: 'pri', text: 'Simpan & terapkan', onclick: function () { save(f); } })
      ]));
      body.appendChild(el('div', { class: 'hint', text: 'Config divalidasi oleh daemon sebelum dipakai. Halaman dimuat ulang setelah simpan agar tab Config bawaan tidak menimpa perubahan ini.' }));
    });
  }

  function clampInt(input, lo, hi, def) {
    var n = parseInt(input.value, 10);
    if (isNaN(n)) n = def;
    return Math.min(hi, Math.max(lo, n));
  }

  function save(f) {
    var apps = {}, bad = null;
    f.apList.value.split('\n').forEach(function (line) {
      line = line.trim();
      if (!line) return;
      var m = /^([A-Za-z0-9._]+)\s*=\s*(\w+)$/.exec(line);
      if (!m || MODES.indexOf(m[2]) < 0) { bad = bad || line; return; }
      apps[m[1]] = m[2];
    });
    if (bad) { say('Baris profil aplikasi tidak valid: ' + bad, true); return; }

    cfg.AutoMode = Object.assign({}, cfg.AutoMode, {
      enable: f.enable.checked,
      poll_interval_s: clampInt(f.poll, 5, 600, 30),
      ScreenOff: { enable: f.soEnable.checked, mode: f.soMode.value },
      LowBattery: { enable: f.lbEnable.checked, threshold: clampInt(f.lbThr, 1, 99, 20), mode: f.lbMode.value },
      HighTemp: { enable: f.htEnable.checked, threshold: clampInt(f.htThr, 30, 80, 42), mode: f.htMode.value }
    });
    cfg.AppProfiles = { enable: f.apEnable.checked, apps: apps };

    cfg.Function = cfg.Function || {};
    cfg.Function.Scheduler = cfg.Function.Scheduler || {};
    var rt = parseInt(f.rtMin.value, 10);
    [['sched_pelt_multiplier', f.pelt.value], ['sched_util_clamp_min_rt_default', isNaN(rt) ? '' : String(Math.min(1024, Math.max(0, rt)))]].forEach(function (kv) {
      if (kv[1] === '') delete cfg.Function.Scheduler[kv[0]]; else cfg.Function.Scheduler[kv[0]] = kv[1];
    });

    var json = JSON.stringify(cfg, null, 4);
    var tmp = DIR + '/config.json.new';
    var cmd = [
      "cat > '" + tmp + "' <<'CTSD_EOF_7f3a'",
      json,
      'CTSD_EOF_7f3a',
      BIN + " check --config '" + tmp + "' --mode balance",
      'rc=$?',
      "if [ $rc -eq 0 ]; then mv -f '" + tmp + "' '" + DIR + "/config.json' && echo SAVED; else rm -f '" + tmp + "'; echo REJECTED; fi"
    ].join('\n');
    say('Menyimpan…');
    sh(cmd).then(function (r) {
      if (r.out.indexOf('SAVED') >= 0) {
        say('Tersimpan. Daemon memuat ulang otomatis; memuat ulang halaman…');
        try { sessionStorage.setItem('ctsd-panel-open', 'status'); } catch (e) { /* abaikan */ }
        setTimeout(function () { location.reload(); }, 1500);
      } else {
        say('Ditolak daemon, config lama tidak diubah:\n' + (r.out + r.err).replace('REJECTED', '').trim(), true);
      }
    });
  }

  // ------------------------------------------------------------------ Log
  var logFilter = true;

  function renderLog() {
    var re = "layar|auto-mode|profil|memantau|ctsd .* mulai|gagal|ditolak|restore";
    var cmd = logFilter
      ? "tail -n 400 '" + DIR + "/log.txt' 2>/dev/null | grep -E '" + re + "' | tail -n 120"
      : "tail -n 120 '" + DIR + "/log.txt' 2>/dev/null";
    return sh(cmd).then(function (r) {
      var keep = body.scrollTop;
      body.textContent = '';
      body.appendChild(el('div', { class: 'row' }, [
        (function () {
          var c = el('input', { type: 'checkbox' });
          c.checked = logFilter;
          c.addEventListener('change', function () { logFilter = c.checked; renderLog(); });
          return el('label', { text: 'Hanya layar, auto-mode, profil, error' }, [c]);
        })(),
        el('button', { text: 'Segarkan', onclick: renderLog })
      ]));
      body.appendChild(el('pre', { text: r.out.trim() || '(log kosong; daemon belum menulis apa pun atau log.txt belum ada)' }));
      body.scrollTop = keep;
    });
  }

  // ------------------------------------------------------------------ Kerangka
  function show(tab) {
    current = tab;
    stopTimer();
    Array.prototype.forEach.call(tabs.children, function (b) { b.className = b.getAttribute('data-tab') === tab ? 'on' : ''; });
    say('');
    if (tab === 'status') { renderStatus(); timer = setInterval(renderStatus, 4000); }
    else if (tab === 'auto') { renderAuto(); }
    else { renderLog(); timer = setInterval(renderLog, 4000); }
  }

  function open(tab) { sheet.className = 'open'; show(tab || current); }
  function close() { sheet.className = ''; stopTimer(); }

  function build() {
    document.head.appendChild(el('style', { text: css }));
    fab = el('button', { id: 'ctsd-fab', text: 'ctsd', onclick: function () { open(); } });
    tabs = el('div', { id: 'ctsd-tabs' }, [
      el('button', { 'data-tab': 'status', text: 'Status', onclick: function () { show('status'); } }),
      el('button', { 'data-tab': 'auto', text: 'Auto-mode', onclick: function () { show('auto'); } }),
      el('button', { 'data-tab': 'log', text: 'Log', onclick: function () { show('log'); } })
    ]);
    msg = el('div', { id: 'ctsd-msg' });
    body = el('div', { id: 'ctsd-body' });
    sheet = el('div', { id: 'ctsd-sheet' }, [
      el('header', {}, [el('h1', { text: 'ctsd — daemon Rust' }), el('button', { text: 'Tutup', onclick: close })]),
      tabs, msg, body
    ]);
    document.body.appendChild(fab);
    document.body.appendChild(sheet);
    watchLegacy();
    if (!window.ksu || typeof window.ksu.exec !== 'function') {
      fab.textContent = 'ctsd (tanpa KernelSU)';
    }
    try {
      var want = sessionStorage.getItem('ctsd-panel-open');
      if (want) { sessionStorage.removeItem('ctsd-panel-open'); open(want); }
    } catch (e) { /* abaikan */ }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', build);
  else build();
})();
