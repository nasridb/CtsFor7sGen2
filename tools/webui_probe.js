// Jalankan WebUI di Chromium dengan jembatan KernelSU palsu dan cetak perintah shell yang dikirimnya (JSON).
//   node tools/webui_probe.js <webroot> <config.json>
// Skenario: buka halaman, klik mode "fast", buka tab Config lalu Save.
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

(async () => {
  const [webroot, configPath] = process.argv.slice(2);
  const cfg = fs.readFileSync(configPath, 'utf8');
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 420, height: 900 } });
  const commands = [];
  const errors = [];
  page.on('pageerror', e => errors.push(e.message));
  await page.exposeFunction('__log', c => { commands.push(c); });
  await page.exposeFunction('__reply', c => {
    if (/cat .*mode\.txt/.test(c)) return [0, 'balance\n', ''];
    if (/cat .*config\.json/.test(c)) return [0, cfg, ''];
    if (/cat .*log\.txt|tail .*log\.txt/.test(c)) return [0, '[INFO] hello\n', ''];
    if (/pidof/.test(c)) return [0, '1234\n', ''];
    return [0, '', ''];
  });
  await page.addInitScript(() => {
    window.ksu = {
      exec: (cmd, opts, cb) => {
        window.__log(cmd);
        window.__reply(cmd).then(([e, o, s]) => setTimeout(() => window[cb](e, o, s), 5));
      },
      spawn() {}, toast() {}, fullScreen() {}, moduleInfo: () => '{}',
    };
  });
  await page.goto('file://' + path.resolve(webroot, 'index.html'));
  await page.waitForTimeout(2000);
  const afterLoad = commands.length;
  await page.click('[data-mode="fast"]');
  await page.waitForTimeout(500);
  const afterMode = commands.length;
  await page.evaluate(() => {
    const el = [...document.querySelectorAll('nav *, .nav *, [data-page], [data-tab]')]
      .find(e => /^config$/i.test((e.textContent || '').trim()));
    if (el) el.click();
  });
  await page.waitForTimeout(500);
  await page.evaluate(() => document.getElementById('save-config').click());
  await page.waitForTimeout(1000);
  await browser.close();
  console.log(JSON.stringify({ commands, afterLoad, afterMode, errors }));
})();
