// Jalankan panel tambahan (ctsd-panel.js) di Chromium dengan jembatan KernelSU palsu.
//   node tools/panel_probe.js <webroot> <config.json>
// Skenario: buka Status, buka Auto-mode, ubah isian, Simpan, buka Log. Cetak hasil sebagai JSON.
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

(async () => {
  const [webroot, configPath] = process.argv.slice(2);
  const cfg = fs.readFileSync(configPath, 'utf8');
  const status = JSON.stringify({
    version: '0.1.0', pid: 1234, started_unix: 1, config_name: 't', config_version: 1,
    mode: 'balance', app_mode: null, effective_mode: 'powersave', reasons: ['layar mati'],
    foreground_app: null, boost: false, snapshot_nodes: 12,
    last_apply_unix: 1700000000, last_apply_written: 5, last_apply_failed: 0,
  });
  const logText = '[INFO] layar: nyala -> mati\n[INFO] auto-mode: balance -> powersave (layar mati)\n';
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 400, height: 800 } });
  const out = { commands: [], saved: null, errors: [] };
  page.on('pageerror', e => out.errors.push(e.message));
  await page.exposeFunction('__reply', c => {
    out.commands.push(c);
    if (c.includes('CTSD_EOF_7f3a')) {
      const m = /<<'CTSD_EOF_7f3a'\n([\s\S]*?)\nCTSD_EOF_7f3a/.exec(c);
      out.saved = m ? m[1] : null;
      return [0, 'SAVED\n', ''];
    }
    if (c.includes('##PID')) {
      return [0, '##PID\n1234\n##STATUS\n' + status + '\n##PANEL\npanel0-backlight bl_power=4 brightness=0\n', ''];
    }
    if (/cat .*config\.json/.test(c)) return [0, cfg, ''];
    if (/log\.txt/.test(c)) return [0, logText, ''];
    return [0, '', ''];
  });
  await page.addInitScript(() => {
    window.ksu = {
      exec: (cmd, opts, cb) => { window.__reply(cmd).then(([e, o, s]) => setTimeout(() => window[cb](e, o, s), 5)); },
      spawn() {}, toast() {}, fullScreen() {}, moduleInfo: () => '{}',
    };
  });
  await page.goto('file://' + path.resolve(webroot, 'index.html'));
  await page.waitForTimeout(800);
  // Bagian WebUI bawaan yang fungsinya dihapus harus tersembunyi; knob yang masih bekerja tetap tampil.
  out.legacy = await page.evaluate(() => {
    const shown = el => !!el && getComputedStyle(el.closest(el.id === 'core-settings' ? '.config-card' : '.config-item')).display !== 'none';
    const ids = ['core-settings', 'scheduler-latency_ns', 'scheduler-migration_cost_ns', 'scheduler-min_granularity_ns',
      'scheduler-wakeup_granularity_ns', 'scheduler-nr_migrate', 'scheduler-util_clamp_min', 'scheduler-util_clamp_max'];
    const res = {};
    ids.forEach(id => { res[id] = shown(document.getElementById(id)); });
    return res;
  });
  await page.click('#ctsd-fab');
  await page.waitForTimeout(400);
  out.status = await page.innerText('#ctsd-body');
  await page.click('#ctsd-tabs [data-tab="auto"]');
  await page.waitForTimeout(400);
  out.auto = await page.innerText('#ctsd-body');
  // Nyalakan baterai rendah (ambang 30, mode balance) dan satu profil aplikasi, ubah mode layar-off.
  const boxes = await page.$$('#ctsd-body input[type=checkbox]');
  out.checkboxCount = boxes.length;
  const selects = await page.$$('#ctsd-body select');
  const numbers = await page.$$('#ctsd-body input[type=number]');
  // urutan: enable, soEnable, lbEnable, htEnable, apEnable
  if (!(await boxes[2].isChecked())) await boxes[2].click();
  await numbers[1].fill('30');
  await selects[1].selectOption('balance');
  await selects[3].selectOption('2');
  await numbers[3].fill('0');
  await page.fill('#ctsd-body textarea', 'com.contoh.game=fast\ncom.contoh.baca=powersave');
  if (!(await boxes[4].isChecked())) await boxes[4].click();
  await page.click('#ctsd-body button.pri');
  await page.waitForTimeout(300);
  out.msgAfterSave = await page.innerText('#ctsd-msg');
  // buka ulang sebelum reload otomatis (1,5 dtk) supaya penanda sessionStorage dipakai halaman baru
  await page.goto('file://' + path.resolve(webroot, 'index.html'));
  await page.waitForTimeout(800);
  out.reopened = await page.evaluate(() => document.getElementById('ctsd-sheet').className);
  await page.click('#ctsd-tabs [data-tab="log"]');
  await page.waitForTimeout(400);
  out.log = await page.innerText('#ctsd-body');
  await browser.close();
  console.log(JSON.stringify(out));
})();
