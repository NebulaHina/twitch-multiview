const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');
const { spawn, execFile } = require('node:child_process');

const PORT = Number(process.env.TW_PORT || 8799);
const CDP_PORT = 9222;
const ROOT = __dirname;
const CH_FILE = path.join(ROOT, 'channels.json');
const ST_FILE = path.join(ROOT, 'state.json');
const loadState = () => { try { return JSON.parse(fs.readFileSync(ST_FILE, 'utf8')); } catch { return null; } };
const saveState = (o) => { try { fs.writeFileSync(ST_FILE, JSON.stringify(o, null, 2), 'utf8'); } catch (e) {} };
const clearState = () => { try { fs.unlinkSync(ST_FILE); } catch (e) {} };
// 瀏覽器執行檔：TW_BROWSER 環境變數 → config.json 的 browser → 自動偵測常見 Chromium 系。
// 任何 Chromium 系（Thorium / Chrome / Edge / Brave / Chromium）都能用，只要求支援 --app 與 --user-data-dir。
const CONFIG_FILE = path.join(ROOT, 'config.json');
const CONFIG = (() => { try { return JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8')); } catch (e) { return {}; } })();
const BROWSER_CANDIDATES = [
  'C:/Program Files/Thorium/Application/thorium.exe',
  process.env.LOCALAPPDATA ? path.join(process.env.LOCALAPPDATA, 'Thorium/Application/thorium.exe') : '',
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  'C:/Program Files (x86)/Google/Chrome/Application/chrome.exe',
  'C:/Program Files/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/BraveSoftware/Brave-Browser/Application/brave.exe',
].filter(Boolean);
function resolveBrowser() {
  const explicit = process.env.TW_BROWSER || CONFIG.browser;
  if (explicit) return explicit;
  for (const p of BROWSER_CANDIDATES) { try { if (fs.existsSync(p)) return p; } catch (e) {} }
  return BROWSER_CANDIDATES[0];
}
const THORIUM = resolveBrowser();
const BROWSER_NAME = path.basename(THORIUM);
const PROFILE = path.join(ROOT, 'profile');

const children = [];
let panelPid = null;
let browserStarted = false;
let lastClaim = { at: null, result: [] };
let autoOn = true;

const loadChannels = () => { try { const j = JSON.parse(fs.readFileSync(CH_FILE, 'utf8')); return Array.isArray(j) ? j : []; } catch { return []; } };
const saveChannels = (l) => fs.writeFileSync(CH_FILE, JSON.stringify(l, null, 2), 'utf8');
const NF_FILE = path.join(ROOT, 'notify.json');
const DEFAULT_NOTIFY = { toast: true, discord: '' };
const loadNotify = () => { try { const j = JSON.parse(fs.readFileSync(NF_FILE, 'utf8')); return Object.assign({}, DEFAULT_NOTIFY, j); } catch (e) { return Object.assign({}, DEFAULT_NOTIFY); } };
const saveNotify = (c) => fs.writeFileSync(NF_FILE, JSON.stringify(c, null, 2), 'utf8');
const LF_FILE = path.join(ROOT, 'lang.json');
let LANG = (() => { try { return JSON.parse(fs.readFileSync(LF_FILE, 'utf8')).lang === 'ja' ? 'ja' : 'zh'; } catch (e) { return 'zh'; } })();
const getLang = () => LANG;
const setLang = (l) => { LANG = l === 'ja' ? 'ja' : 'zh'; try { fs.writeFileSync(LF_FILE, JSON.stringify({ lang: LANG }, null, 2), 'utf8'); } catch (e) {} return LANG; };
const NN = (zh, ja) => (LANG === 'ja' ? ja : zh);
const I18N_FILE = path.join(ROOT, 'i18n.js');
const send = (res, code, body, type) => { res.writeHead(code, { 'content-type': type || 'text/plain; charset=utf-8' }); res.end(body); };
const readBody = (req) => new Promise((r) => { let b = ''; req.on('data', (c) => (b += c)); req.on('end', () => r(b)); });

const CLAIM_SCRIPT = "(() => { const RE = /(領取|領取獎勵|Claim|Claim Now|受け取る|受け取り|受取)/i; const BAD = /(訂閱|追蹤|購買|捐贈|Subscribe|Follow|Buy|Donate|残高|リンク|プラス)/i; const isClaim = (el) => { const t = ((el.textContent || '') + ' ' + (el.getAttribute('aria-label') || '')).trim(); if (!RE.test(t) || BAD.test(t)) return false; const r = el.getBoundingClientRect(); return r.width > 0 && r.height > 0; }; let np = 0, nd = 0; const now = Date.now(); const PT = /(點數|ポイント|ボーナス|bonus|points)/i; for (const el of document.querySelectorAll('button, [role=button], a')) { if (!isClaim(el)) continue; const tt = ((el.textContent || '') + ' ' + (el.getAttribute('aria-label') || '')); const last = Number(el.dataset.claimToolAt || 0); if (now - last < 6000) continue; try { el.click(); el.dataset.claimToolAt = String(now); if (PT.test(tt)) np++; else nd++; } catch (e) {} } return { points: np, drops: nd, url: location.href }; })()";

function evalInPage(wsUrl, expression) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    const timer = setTimeout(() => { try { ws.close(); } catch (e) {} reject(new Error('timeout')); }, 8000);
    ws.addEventListener('open', () => {
      ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression, returnByValue: true, awaitPromise: false } }));
    });
    ws.addEventListener('message', (ev) => {
      try {
        const m = JSON.parse(typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString());
        if (m.id !== 1) return;
        clearTimeout(timer);
        try { ws.close(); } catch (e) {}
        if (m.error) return reject(new Error(m.error.message || 'cdp error'));
        const r = m.result && m.result.result;
        resolve(r && 'value' in r ? r.value : null);
      } catch (e) { clearTimeout(timer); try { ws.close(); } catch (e2) {} reject(e); }
    });
    ws.addEventListener('error', () => { clearTimeout(timer); reject(new Error('ws error')); });
  });
}

function cdpCall(wsUrl, method, params) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(wsUrl);
    const timer = setTimeout(() => { try { ws.close(); } catch (e) {} reject(new Error('timeout')); }, 8000);
    ws.addEventListener('open', () => ws.send(JSON.stringify({ id: 1, method, params: params || {} })));
    ws.addEventListener('message', (ev) => {
      try {
        const m = JSON.parse(typeof ev.data === 'string' ? ev.data : Buffer.from(ev.data).toString());
        if (m.id !== 1) return;
        clearTimeout(timer);
        try { ws.close(); } catch (e) {}
        if (m.error) return reject(new Error(m.error.message || 'cdp error'));
        resolve(m.result || {});
      } catch (e) { clearTimeout(timer); try { ws.close(); } catch (e2) {} reject(e); }
    });
    ws.addEventListener('error', () => { clearTimeout(timer); reject(new Error('ws error')); });
  });
}

const KICK_SCRIPT = "(function(){var vs=document.querySelectorAll('video');for(var i=0;i<vs.length;i++){if(!vs[i].paused)return 'playing';}var tx=((document.body&&document.body.innerText)||'');if(/\u30aa\u30d5\u30e9\u30a4\u30f3|offline/i.test(tx))return 'offline';var bs=document.querySelectorAll('button');for(var j=0;j<bs.length;j++){var lbl=(bs[j].getAttribute('aria-label')||'')+' '+(bs[j].textContent||'');if(/\u518d\u751f|Play|\u64ad\u653e/i.test(lbl)){bs[j].click();return 'clicked';}}for(var k=0;k<vs.length;k++){if(vs[k].readyState>0){try{var pr=vs[k].play();if(pr&&pr.catch)pr.catch(function(){});return 'played';}catch(e){}}}return 'none';})()";

async function kickEmbeds(opts) {
  const deep = !!(opts && opts.deep);
  let targets = [];
  try { targets = await (await fetch('http://127.0.0.1:' + CDP_PORT + '/json')).json(); } catch (e) { return { ok: false, error: 'browser-not-running', clicked: 0 }; }
  const ifr = (targets || []).filter((x) => x.webSocketDebuggerUrl && /player\.twitch\.tv/.test(x.url || ''));
  let clicked = 0, playing = 0, none = 0, offline = 0, failed = 0, reloaded = 0;
  const stuck = [];
  for (const t of ifr) {
    try {
      const r = await cdpCall(t.webSocketDebuggerUrl, 'Runtime.evaluate', { expression: KICK_SCRIPT, returnByValue: true, userGesture: true });
      const v = r && r.result ? r.result.value : '';
      if (v === 'clicked' || v === 'played') clicked++;
      else if (v === 'playing') playing++;
      else if (v === 'offline') offline++;
      else { none++; const m = /[?&]channel=([^&]+)/.exec(t.url || ''); if (m) stuck.push(decodeURIComponent(m[1])); }
    } catch (e) { failed++; }
  }
  if (deep && stuck.length) {
    const pages = (targets || []).filter((x) => x.webSocketDebuggerUrl && x.type === 'page' && /\/multiview/.test(x.url || ''));
    for (const pg of pages) {
      for (const ch of stuck) {
        try {
          await cdpCall(pg.webSocketDebuggerUrl, 'Runtime.evaluate', { expression: "window.__forceReload && window.__forceReload('" + ch + "')", returnByValue: true });
          reloaded++;
        } catch (e) {}
      }
    }
    if (reloaded) {
      await new Promise((r) => setTimeout(r, 9000));
      const r2 = await kickEmbeds();
      r2.reloaded = reloaded;
      return r2;
    }
  }
  return { ok: true, embeds: ifr.length, clicked, playing, none, offline, failed, stuck, reloaded };
}

const ACCT_CACHE = path.join(ROOT, 'account-cache.json');
const acctCache = () => { try { return JSON.parse(fs.readFileSync(ACCT_CACHE, 'utf8')); } catch { return {}; } };
const acctSave = (k, v) => { try { const c = acctCache(); c[k] = { at: Date.now(), v }; fs.writeFileSync(ACCT_CACHE, JSON.stringify(c, null, 2), 'utf8'); } catch (e) {} };

async function whoamiLive() {
  let lastErr = 'browser-not-running';
  for (const port of [CDP_PORT, ONEWIN_CDP]) {
    let targets = [];
    try {
      targets = await (await fetch('http://127.0.0.1:' + port + '/json')).json();
    } catch (e) { lastErr = 'browser-not-running'; continue; }
    const t = (targets || []).find((x) => x.webSocketDebuggerUrl && (x.type === 'page' || x.type === 'iframe'));
    if (!t) { lastErr = 'no-window'; continue; }
    try {
      const r = await cdpCall(t.webSocketDebuggerUrl, 'Network.getCookies', { urls: ['https://www.twitch.tv'] });
      const ck = (r && r.cookies) || [];
      const tu = ck.find((c) => c.name === 'twilight-user');
      if (tu) {
        const j = JSON.parse(decodeURIComponent(tu.value));
        if (j && j.login) return { loggedIn: true, login: j.login, displayName: j.displayName || j.login, id: j.id || '', lastLogin: j.lastLogin || null, via: port };
      }
      const login = (ck.find((c) => c.name === 'login') || {}).value;
      if (login) return { loggedIn: true, login, displayName: login, id: '', via: port };
    } catch (e) { lastErr = e.message; }
  }
  return { loggedIn: false, error: lastErr };
}

// 有瀏覽器就問真的，沒有就用上次的結果（標 stale），不要顯示成未登入
async function whoami() {
  let r;
  try { r = await whoamiLive(); } catch (e) { r = { loggedIn: false, error: e.message }; }
  const noBrowser = /browser-not-running|no-window/.test(String(r.error || ''));
  if (r.loggedIn) { acctSave('tw', r); return r; }
  if (noBrowser) {
    const c = acctCache().tw;
    if (c && c.v && c.v.loggedIn) return Object.assign({}, c.v, { stale: true, at: c.at });
  } else {
    acctSave('tw', r);
  }
  return r;
}

async function claimAll() {
  // 多視窗（CDP_PORT 9222）與單一視窗（ONEWIN_CDP 9335）都要掃：只認 9222 時，
  // 單一視窗模式下 claimAll 永遠回 "browser not running"，自動領取等於不存在。
  const ports = [CDP_PORT, ONEWIN_CDP];
  const seen = new Set();
  const pages = [];
  const errs = [];
  for (const port of ports) {
    let targets = [];
    try {
      targets = await (await fetch('http://127.0.0.1:' + port + '/json')).json();
    } catch (e) { errs.push(port + ': ' + e.message); continue; }
    for (const t of (targets || [])) {
      if (!(t.type === 'page' || t.type === 'iframe')) continue;
      if (!/^https:\/\/www\.twitch\.tv\//.test(t.url || '')) continue;
      if (!t.webSocketDebuggerUrl || seen.has(t.webSocketDebuggerUrl)) continue;
      seen.add(t.webSocketDebuggerUrl);
      pages.push(t);
    }
  }
  const out = [];
  for (const p of pages) {
    try {
      const v = await evalInPage(p.webSocketDebuggerUrl, CLAIM_SCRIPT);
      if (v && (v.points || v.drops)) out.push({ url: v.url, points: v.points, drops: v.drops });
    } catch (e) {}
  }
  lastClaim = { at: Date.now(), pages: pages.length, result: out };
  if (!pages.length) return { error: 'no twitch pages (' + (errs.join('; ') || 'both ports closed') + ')', ports };
  return { pages: pages.length, claimed: out, ports };
}

function debugPortAlive() {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), 1500);
    fetch('http://127.0.0.1:' + CDP_PORT + '/json/version')
      .then((r) => { clearTimeout(timer); resolve(!!r.ok); })
      .catch(() => { clearTimeout(timer); resolve(false); });
  });
}

function listProfilePids() {
  return new Promise((resolve) => {
    const ps = 'Get-CimInstance Win32_Process -Filter "Name=\'' + BROWSER_NAME + '\'" | Where-Object { $_.CommandLine -like \'*' + PROFILE + '*\' } | Select-Object -ExpandProperty ProcessId';
    execFile('powershell', ['-NoProfile', '-NonInteractive', '-Command', ps], { timeout: 20000, windowsHide: true }, (err, stdout) => {
      if (err) return resolve([]);
      resolve(String(stdout).split(/\r?\n/).map((s) => Number(s.trim())).filter((n) => n > 0));
    });
  });
}

async function prepareBrowser() {
  if (await debugPortAlive()) return 0;
  const pids = await listProfilePids();
  if (!pids.length) return 0;
  for (const pid of pids) {
    try { execFile('taskkill', ['/PID', String(pid), '/F'], { windowsHide: true }, () => {}); } catch (e) {}
  }
  await new Promise((r) => setTimeout(r, 1200));
  browserStarted = false;
  return pids.length;
}

const liveState = new Map();
const lastNotifyAt = new Map(); // 同一頻道開台通知的最小間隔
const lastReloadAt = new Map();
let autoReload = true;
let lastLiveCheck = { at: null, live: [], reloaded: [] };

// ── 通知去重／紀錄（2026-11-21）────────────────────────────────────────
// 同一個影片（videoId）只通知一次：server 重啟、YouTube 偶爾回非直播頁造成的抖動，都不會再彈第二次。
const YTLAST_FILE = path.join(ROOT, 'ytlast.json');
const NOTIFY_LOG = path.join(ROOT, 'notify.log');
let ytLastVid = (() => { try { const j = JSON.parse(fs.readFileSync(YTLAST_FILE, 'utf8')); return (j && typeof j === 'object') ? j : {}; } catch (e) { return {}; } })();
const ytVidKey = (c) => String(c).toLowerCase();
function ytLastVidGet(c) { const v = ytLastVid[ytVidKey(c)]; return (v && v.vid) ? String(v.vid) : ''; }
function ytLastRec(c) { const v = ytLastVid[ytVidKey(c)]; return (v && typeof v === 'object') ? v : null; }
function ytLastVidSet(c, vid, title) {
  ytLastVid[ytVidKey(c)] = { vid: String(vid), title: String(title || ''), at: new Date().toISOString() };
  try { fs.writeFileSync(YTLAST_FILE, JSON.stringify(ytLastVid, null, 1), 'utf8'); } catch (e) {}
}
function notifyLog(rec) {
  try { fs.appendFileSync(NOTIFY_LOG, JSON.stringify(Object.assign({ at: new Date().toISOString() }, rec)) + '\n', 'utf8'); } catch (e) {}
}

function notifyToast(title, body) {
  return new Promise((resolve) => {
    try {
      execFile('powershell', ['-NoProfile', '-NonInteractive', '-WindowStyle', 'Hidden', '-ExecutionPolicy', 'Bypass', '-File', path.join(ROOT, 'toast.ps1')], {
        env: Object.assign({}, process.env, { TW_TITLE: String(title || ''), TW_BODY: String(body || '') }),
        timeout: 20000,
      }, (err) => resolve(!err));
    } catch (e) { resolve(false); }
  });
}

async function notifyDiscord(title, body, url, extra) {
  if (!url) return false;
  const ex = extra || {};
  const emb = {
    author: { name: String(title || '通知') },
    description: String(body || '').slice(0, 3800),
    color: /YouTube/i.test(title) ? 0xff0033 : (/Twitch/i.test(title) ? 0x9146ff : 0x5865f2),
    footer: { text: NN('掛台神器', '配信ウォッチ') },
    timestamp: new Date().toISOString(),
  };
  if (ex.subject) emb.title = String(ex.subject).slice(0, 250);
  if (ex.link) emb.url = String(ex.link);
  if (ex.image) emb.image = { url: String(ex.image) };
  try {
    const r = await fetch(url, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ embeds: [emb] }) });
    return r.ok;
  } catch (e) { return false; }
}

async function notifySend(title, body, extra) {
  const cfg = loadNotify();
  const out = { toast: false, discord: false };
  const ex = extra || {};
  const toastBody = ex.link ? (String(body) + '\n' + ex.link) : String(body);
  if (cfg.toast) { try { out.toast = await notifyToast(title, toastBody); } catch (e) {} }
  if (cfg.discord) { try { out.discord = await notifyDiscord(title, toastBody, cfg.discord, ex); } catch (e) {} }
  return out;
}

async function gqlLive(logins) {
  const body = {
    query: 'query($logins:[String!]){users(logins:$logins){login stream{id type}}}',
    variables: { logins },
  };
  const r = await fetch('https://gql.twitch.tv/gql', {
    method: 'POST',
    headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!r.ok) throw new Error('gql http ' + r.status);
  const j = await r.json();
  if (j.errors) throw new Error('gql ' + JSON.stringify(j.errors[0] && j.errors[0].message));
  const out = {};
  for (const u of (j.data && j.data.users) || []) out[String(u.login || '').toLowerCase()] = !!(u.stream && u.stream.id);
  return out;
}

async function gqlInfo(logins) {
  const body = {
    query: 'query($logins:[String!]){users(logins:$logins){login displayName profileImageURL(width:70) stream{id title viewersCount createdAt game{name}}}}',
    variables: { logins },
  };
  const r = await fetch('https://gql.twitch.tv/gql', {
    method: 'POST',
    headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  if (!r.ok) throw new Error('gql http ' + r.status);
  const j = await r.json();
  if (j.errors) throw new Error('gql ' + JSON.stringify(j.errors[0] && j.errors[0].message));
  const out = {};
  for (const u of (j.data && j.data.users) || []) {
    const s = u.stream;
    out[String(u.login || '').toLowerCase()] = {
      live: !!(s && s.id),
      title: (s && s.title) || '',
      game: (s && s.game && s.game.name) || '',
      viewers: (s && s.viewersCount) || 0,
      startedAt: (s && s.createdAt) || '',
      name: u.displayName || '',
      avatar: u.profileImageURL || '',
    };
  }
  return out;
}

let _twTok = { v: '', at: 0 };
async function twitchToken() {
  if (_twTok.v && Date.now() - _twTok.at < 300000) return _twTok.v;
  const cookies = await cdpCookies();
  const c = cookies.find((x) => x.name === 'auth-token' && String(x.domain).includes('twitch'));
  if (!c || !c.value) throw new Error('need-login');
  _twTok = { v: c.value, at: Date.now() };
  return c.value;
}

// 頻道點數：拿瀏覽器已登入的 auth-token，一次問所有頻道的 communityPoints.balance
async function gqlPoints(logins) {
  const chs = logins.map((x) => String(x).toLowerCase()).filter(Boolean).slice(0, 40);
  const out = {};
  if (!chs.length) return out;
  const token = await twitchToken();
  const parts = chs.map((c, i) => 'a' + i + ':channel(name:' + JSON.stringify(c) + '){self{communityPoints{balance}}}').join(' ');
  const r = await fetch('https://gql.twitch.tv/gql', {
    method: 'POST',
    headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', Authorization: 'OAuth ' + token, 'Content-Type': 'application/json' },
    body: JSON.stringify({ query: '{' + parts + '}' }),
  });
  if (!r.ok) throw new Error('gql http ' + r.status);
  const j = await r.json();
  if (j.errors) throw new Error('gql ' + JSON.stringify(j.errors[0] && j.errors[0].message));
  chs.forEach((c, i) => {
    const n = j.data && j.data['a' + i];
    out[c] = (n && n.self && n.self.communityPoints) ? n.self.communityPoints.balance : null;
  });
  return out;
}

// ---- 沒開的頻道也能領紅利 ----
// 原理：紅利按鈕只在「該頻道頁面」的 DOM 裡，且領取要 Twitch 頁面自己算的 integrity token
// （直接打 gql mutation 會被 IntegrityCheckFailed 擋）。所以：先問哪些頻道「現在有可領取的」，
// 只對那幾台開一個背景分頁載入頻道頁 → 點按鈕 → 關掉。不影響畫面上正在看的台。
async function gqlClaims(logins) {
  const chs = logins.map((x) => String(x).toLowerCase()).filter(Boolean).slice(0, 40);
  const out = {};
  if (!chs.length) return out;
  const token = await twitchToken();
  const parts = chs.map((c, i) => 'a' + i + ':channel(name:' + JSON.stringify(c) + '){self{communityPoints{balance availableClaim{id}}}}').join(' ');
  const r = await fetch('https://gql.twitch.tv/gql', {
    method: 'POST',
    headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', Authorization: 'OAuth ' + token, 'Content-Type': 'application/json' },
    body: JSON.stringify({ query: '{' + parts + '}' }),
  });
  if (!r.ok) throw new Error('gql http ' + r.status);
  const j = await r.json();
  if (j.errors) throw new Error('gql ' + JSON.stringify(j.errors[0] && j.errors[0].message));
  chs.forEach((c, i) => {
    const n = j.data && j.data['a' + i];
    const cp = n && n.self && n.self.communityPoints;
    out[c] = cp ? { balance: cp.balance, claim: (cp.availableClaim && cp.availableClaim.id) || null } : null;
  });
  return out;
}

const CLAIM_BTN_JS = "(function(){var n=0;document.querySelectorAll('.community-points-summary button').forEach(function(b){var t=(b.getAttribute('aria-label')||'')+' '+(b.textContent||'');if(/bonus|ボーナス|보너스|claim|領取/i.test(t)){b.click();n++;}});return n;})()";

function cdpOpen(url) {
  return new Promise((res, rej) => {
    const ws = new WebSocket(url);
    ws.addEventListener('open', () => res(ws));
    ws.addEventListener('error', () => rej(new Error('cdp-connect')));
  });
}
// 注意：不能叫 cdpCall —— 同名函式宣告會整個蓋掉上面那支 cdpCall(wsUrl, method, params)，
// 害 /api/me、補播放、自動刷新、排版、登出全部壞掉（2026-12-03 修正）。
function cdpSession(ws) {
  let id = 0; const pend = new Map();
  ws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id && pend.has(m.id)) { pend.get(m.id)(m); pend.delete(m.id); } });
  return (method, params) => new Promise((res) => { const i = ++id; pend.set(i, res); ws.send(JSON.stringify({ id: i, method: method, params: params || {} })); });
}

let _claimBusy = false;
let _claimLast = null;   // { at, todo, claimed:[{ch,ok}], err }
async function claimSweep(chsIn) {
  if (_claimBusy) return { ok: false, why: 'busy' };
  _claimBusy = true;
  const t0 = Date.now();
  const out = { ok: true, checked: 0, todo: [], claimed: [], ms: 0 };
  let bws = null;
  try {
    const chs = ((chsIn && chsIn.length) ? chsIn : loadChannels().map((c) => String(c)))
      .map((c) => String(c).toLowerCase()).filter((c) => c && !isYtChan(c)).slice(0, 40);
    out.checked = chs.length;
    if (!chs.length) { out.ms = Date.now() - t0; return out; }
    const avail = await gqlClaims(chs);
    const todo = chs.filter((c) => avail[c] && avail[c].claim);
    out.todo = todo;
    if (!todo.length) { out.ms = Date.now() - t0; return out; }

    const ver = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/version')).json();
    bws = await cdpOpen(ver.webSocketDebuggerUrl);
    const bcmd = cdpSession(bws);

    for (const ch of todo) {
      let tid = null, tws = null;
      try {
        const cr = await bcmd('Target.createTarget', { url: 'about:blank', background: true });
        tid = cr && cr.result && cr.result.targetId;
        if (!tid) throw new Error('no-target');
        const list = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/list')).json();
        const tgt = list.find((x) => x.id === tid);
        if (!tgt) throw new Error('no-ws');
        tws = await cdpOpen(tgt.webSocketDebuggerUrl);
        const cmd = cdpSession(tws);
        await cmd('Page.enable');
        await cmd('Runtime.enable');
        await cmd('Page.navigate', { url: 'https://www.twitch.tv/' + ch });
        let clicked = 0;
        for (let i = 0; i < 18 && !clicked; i++) {
          await new Promise((r) => setTimeout(r, 700));
          const r = await cmd('Runtime.evaluate', { expression: CLAIM_BTN_JS, returnByValue: true });
          clicked = Number((r && r.result && r.result.result && r.result.result.value) || 0);
        }
        // 點完要等 Twitch 後端記帳；立刻查幾乎都還是「可領取」，會被誤判成失敗
        let after = {};
        for (let k = 0; k < 3; k++) {
          await new Promise((r) => setTimeout(r, 1500));
          after = await gqlClaims([ch]);
          if (after[ch] && !after[ch].claim) break;
        }
        const okNow = !!(after[ch] && !after[ch].claim);
        out.claimed.push({ ch: ch, ok: okNow, clicked: clicked });
        try { if (tws) tws.close(); } catch (e) {}
        tws = null;
        try { await bcmd('Target.closeTarget', { targetId: tid }); } catch (e) {}
        tid = null;
      } catch (e) {
        out.claimed.push({ ch: ch, ok: false, err: String((e && e.message) || e) });
        try { if (tws) tws.close(); } catch (e2) {}
        try { if (tid) await bcmd('Target.closeTarget', { targetId: tid }); } catch (e3) {}
      }
    }
    out.ms = Date.now() - t0;
    return out;
  } catch (e) {
    out.ok = false; out.err = String((e && e.message) || e); out.ms = Date.now() - t0;
    return out;
  } finally {
    try { if (bws) bws.close(); } catch (e) {}
    _claimBusy = false;
    _claimLast = { at: Date.now(), todo: out.todo, claimed: out.claimed, err: out.err || '' };
    console.log('[claim] checked=' + out.checked + ' todo=' + (out.todo || []).length + ' claimed=' + JSON.stringify(out.claimed) + ' ms=' + out.ms);
  }
}

const YT_CACHE = new Map();
function isYtChan(c) { return /^yt:/i.test(String(c)); }
async function ytLiveOne(key) {
  const k = String(key).toLowerCase();
  const hit = YT_CACHE.get(k);
  if (hit && Date.now() - hit.at < 20000) return hit.v;
  const url = k.charAt(0) === '@'
    ? 'https://www.youtube.com/' + k + '/live'
    : 'https://www.youtube.com/channel/' + k + '/live';
  let out = { live: false, videoId: '', title: '' };
  try {
    const ctl = new AbortController();
    const timer = setTimeout(() => ctl.abort(), 9000);
    const r = await fetch(url, {
      headers: {
        'user-agent': 'Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0 Safari/537.36',
        'accept-language': 'ja,en;q=0.8',
      },
      signal: ctl.signal,
      redirect: 'follow',
    });
    clearTimeout(timer);
    const html = await r.text();
    const canon = (html.match(/<link rel="canonical" href="([^"]+)"/) || [])[1] || '';
    const vid = (canon.match(/[?&]v=([A-Za-z0-9_-]{11})/) || [])[1] || '';
    const ogt = (html.match(/<meta property="og:title" content="([^"]*)"/) || [])[1] || '';
    const isLive = /"isLive":true/.test(html);
    // 真正的開播時刻（不是上架時間）：用來判斷「這是剛開台還是幾小時前就在播了」
    const st = (html.match(/"startTimestamp":"([^"]+)"/) || [])[1] || '';
    const startedAt = st ? Date.parse(st) : 0;
    const nm = (html.match(/"ownerChannelName":"([^"]+)"/) || [])[1]
      || (html.match(/"channelMetadataRenderer":\{"title":"([^"]+)"/) || [])[1]
      || (html.match(/<meta itemprop="author" content="([^"]+)"/) || [])[1]
      || '';
    out = { live: !!vid && isLive, videoId: vid, title: ogt.replace(/\s*-\s*YouTube$/, ''), name: nm, startedAt: Number.isFinite(startedAt) ? startedAt : 0 };
  } catch (e) {
    out = { live: false, videoId: '', title: '', error: e.message };
  }
  YT_CACHE.set(k, { at: Date.now(), v: out });
  return out;
}
async function ytLive(list) {
  const out = {};
  await Promise.all(list.map(async (c) => {
    out[String(c).toLowerCase()] = await ytLiveOne(String(c).replace(/^yt:/i, ''));
  }));
  return out;
}


// 讀面板瀏覽器（onewin profile）裡的所有 cookie —— 給 twitchToken / YouTube 登入狀態共用
async function cdpCookies() {
  const v = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/version')).json();
  const r = await cdpCall(v.webSocketDebuggerUrl, 'Storage.getCookies', {});
  return (r && r.cookies) || [];
}

// YouTube 登入狀態：直接問 YouTube 頁面（ytcfg 的 LOGGED_IN / USER_ACCOUNT_NAME），最準
let _ytMe = { at: 0, v: null };
// 只讀「已經開著的」YouTube 頁面（不開新 target、新視窗）：問 ytcfg 的登入狀態與帳號名
async function ytPageInfo() {
  let list;
  try { list = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/list')).json(); } catch (e) { return null; }
  const t = (list || []).find((x) => x.type === 'page' && /^https:\/\/www\.youtube\.com\//.test(String(x.url)) && String(x.url).indexOf('/embed/') < 0);
  if (!t || !t.webSocketDebuggerUrl) return null;
  const ws = new WebSocket(t.webSocketDebuggerUrl);
  try {
    await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', () => rej(new Error('cdp-connect'))); setTimeout(() => rej(new Error('cdp-timeout')), 6000); });
    const raw = await new Promise((res, rej) => {
      ws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id === 1) res(m.result); });
      ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { returnByValue: true, expression: "JSON.stringify({logged:(window.ytcfg&&window.ytcfg.get)?window.ytcfg.get('LOGGED_IN'):null,name:(window.ytcfg&&window.ytcfg.get)?(window.ytcfg.get('USER_ACCOUNT_NAME')||''):'',handle:(window.ytcfg&&window.ytcfg.get)?(window.ytcfg.get('CHANNEL_HANDLE')||''):''})" } }));
      setTimeout(() => rej(new Error('cdp-timeout')), 6000);
    });
    const j = JSON.parse((raw && raw.result && raw.result.value) || '{}');
    return { loggedIn: !!j.logged, name: String(j.name || ''), handle: String(j.handle || '') };
  } catch (e) { return null; } finally { try { ws.close(); } catch (e) {} }
}
async function ytAccount() {
  if (_ytMe.v && Date.now() - _ytMe.at < 60000) return _ytMe.v;
  let out = { loggedIn: false, name: '' };
  try {
    // 完全不開新視窗：①若剛好有開著的 YouTube 頁面，直接問它（最準）②否則只讀 cookie 判斷有沒有登入
    const live = await ytPageInfo();
    if (live) { out = live; if (out.loggedIn) acctSave('yt', out); _ytMe = { at: Date.now(), v: out }; return out; }
    const ck = await cdpCookies();
    const names = new Set((ck || []).map((c) => c.name));
    const logged = names.has('SID') || names.has('SAPISID') || names.has('__Secure-1PSID') || names.has('LOGIN_INFO');
    if (!logged) {
      out = { loggedIn: false, name: '' };
    } else {
      const c = acctCache().yt;
      out = { loggedIn: true, name: (c && c.v && c.v.name) || '', handle: (c && c.v && c.v.handle) || '' };
    }
    if (out.loggedIn) acctSave('yt', out);
  } catch (e) {
    const m = String(e && (e.cause && e.cause.code || e.message) || '');
    const noBrowser = /fetch failed|ECONNREFUSED|cdp-connect|cdp-timeout|ws error|^timeout$/.test(m);
    if (noBrowser) {
      const c = acctCache().yt;
      if (c && c.v && c.v.loggedIn) { _ytMe = { at: Date.now(), v: Object.assign({}, c.v, { stale: true, at: c.at }) }; return _ytMe.v; }
    }
    out = { loggedIn: false, name: '', needBrowser: noBrowser, error: m };
  }
  _ytMe = { at: Date.now(), v: out };
  return out;
}

// YouTube 開台監看：server 端自己抓（不需要開播放視窗），開台就發通知（跟 Twitch 同一套 toast／Discord）
const ytState = new Map();
let lastYtAt = 0, lastYtNotify = [];
async function ytWatch(force) {
  const chans = loadChannels().map((c) => String(c)).filter((c) => c.toLowerCase().startsWith('yt:'));
  if (!chans.length) return { live: [] };
  if (!force && Date.now() - lastYtAt < 20000) return { live: chans.filter((c) => ytState.get(c) === true) };
  lastYtAt = Date.now();
  let res = {};
  try { res = await ytLive(chans); } catch (e) { return { error: e.message, live: [] }; }
  const now = Date.now();
  const wentLive = [];
  for (const c of chans) {
    const inf = res[c.toLowerCase()] || res[c];
    // 查詢失敗（超時／被 YouTube 擋）不算「離線」：保留上一輪狀態。
    // 舊版這裡直接 set(false)，下一輪抓到直播就變成 false→true，同一支直播被當成「剛開台」再通知一次。
    if (!inf || inf.error) { notifyLog({ kind: 'yt-err', ch: c, err: (inf && inf.error) || 'no-data' }); continue; }
    const isLive = !!inf.live;
    const prev = ytState.get(c);
    const vid = String(inf.videoId || '');
    const seen = !!vid && ytLastVidGet(c) === vid; // 同一支影片已通知過（連重啟前的也記在 ytlast.json）
    if (isLive && prev === false && !seen) {
      const title = String((inf && inf.title) || '');
      const rec = ytLastRec(c);
      const recAt = rec && rec.at ? Date.parse(rec.at) : 0;
      const sameTitle = !!(rec && title && rec.title === title);
      const startedAt = Number((inf && inf.startedAt) || 0);
      const ageMin = startedAt ? Math.round((now - startedAt) / 60000) : 0;
      if (sameTitle && recAt && now - recAt < 3600000) {
        // 同一個標題一小時內又「開台」＝同一個人重開（斷線／改設定），別再彈一次
        if (vid) ytLastVidSet(c, vid, title);
        notifyLog({ kind: 'yt-restart', ch: c, vid: vid, title: title, ageMin: ageMin });
      } else if (startedAt && now - startedAt > 1800000) {
        // 其實半小時前就在播了（剛好被我們漏看／抖動補抓到），不是「剛開台」→ 只記錄不通知
        if (vid) ytLastVidSet(c, vid, title);
        notifyLog({ kind: 'yt-late', ch: c, vid: vid, title: title, ageMin: ageMin });
      } else if (now - (lastNotifyAt.get(c) || 0) > 300000) {
        wentLive.push({ ch: c, inf: inf });
        lastNotifyAt.set(c, now);
        if (vid) ytLastVidSet(c, vid, title);
      }
    }
    ytState.set(c, isLive);
  }
  if (wentLive.length) {
    lastYtNotify = wentLive.map((x) => x.ch);
    const nm = (x) => (x.inf && x.inf.name) ? x.inf.name : String(x.ch).replace(/^yt:/i, '').replace(/^@/, '');
    const line = wentLive.map((x) => nm(x) + NN(' 開台了', ' が配信を開始しました')).join('\n');
    const first = wentLive[0];
    const url = (first.inf && first.inf.videoId) ? 'https://www.youtube.com/watch?v=' + first.inf.videoId : 'https://www.youtube.com/' + String(first.ch).replace(/^yt:/i, '');
    try {
      const vid = first.inf && first.inf.videoId;
      const extra = { subject: (first.inf && first.inf.title) || '', link: url, image: vid ? ('https://i.ytimg.com/vi/' + vid + '/hqdefault.jpg') : '' };
      const r = await notifySend(NN('YouTube 開台通知', 'YouTube ライブ通知'), line, extra);
      lastYtNotify = wentLive.map((x) => ({ ch: x.ch, toast: !!r.toast, discord: !!r.discord }));
      notifyLog({ kind: 'yt-send', chs: wentLive.map((x) => x.ch), vid: vid || '', title: extra.subject, toast: !!r.toast, discord: !!r.discord });
    } catch (e) {
      notifyLog({ kind: 'yt-send-err', chs: wentLive.map((x) => x.ch), err: String((e && e.message) || e) });
      notifySend(NN('YouTube 開台通知', 'YouTube ライブ通知'), line, { link: url }).catch(() => {});
    }
  }
  return { live: chans.filter((c) => ytState.get(c) === true), notified: lastYtNotify };
}
async function liveWatch() {
  const chans = loadChannels().map((c) => String(c).toLowerCase()).filter((c) => !c.startsWith('yt:'));
  if (!chans.length) return { pages: 0, live: [], reloaded: [] };
  let live = {};
  try { live = await gqlLive(chans); } catch (e) { return { error: e.message, pages: 0, live: lastLiveCheck.live || [], reloaded: [] }; }
  let targets = [];
  try {
    targets = await (await fetch('http://127.0.0.1:' + CDP_PORT + '/json')).json();
  } catch (e) {
    targets = [];
  }
  const pages = (targets || []).filter((t) => t.type === 'page' && /^https:\/\/www\.twitch\.tv\/[A-Za-z0-9_]+$/.test(t.url || ''));
  const multis = (targets || []).filter((t) => t.type === 'page' && /\/multiview/.test(t.url || ''));
  const reloaded = [];
  const notifyNow = Date.now();
  const wentLive = chans.filter((c) => !!live[c] && liveState.get(c) === false && notifyNow - (lastNotifyAt.get(c) || 0) > 600000);
  if (wentLive.length) {
    for (const c of wentLive) lastNotifyAt.set(c, notifyNow);
    const line = wentLive.map((c) => c + NN(' 開台了', ' が配信を開始しました')).join('\n');
    let tinfo = {};
    try { tinfo = await gqlInfo(wentLive); } catch (e) {}
    const tsub = (tinfo[wentLive[0]] && tinfo[wentLive[0]].title) || '';
    notifySend(NN('Twitch 開台通知', 'Twitch ライブ通知'), line, { subject: tsub, link: 'https://www.twitch.tv/' + wentLive[0], image: 'https://static-cdn.jtvnw.net/previews-ttv/live_user_' + wentLive[0] + '-640x360.jpg' })
      .then((r) => notifyLog({ kind: 'tw-send', chs: wentLive.slice(), title: tsub, toast: !!r.toast, discord: !!r.discord }))
      .catch(() => {});
  }
  for (const t of multis) {
    const m = /[?&]ch=([^&]*)/.exec(t.url || '');
    if (!m) continue;
    const list = decodeURIComponent(m[1]).split(',').filter(Boolean).map((x) => x.toLowerCase());
    for (const ch of list) {
      const now = !!live[ch];
      const prev = liveState.get(ch);
      if (autoReload && now && prev === false && Date.now() - (lastReloadAt.get(ch) || 0) > 90000) {
        try {
          const ok = await evalInPage(t.webSocketDebuggerUrl, 'window.__forceReload && window.__forceReload(' + JSON.stringify(ch) + ')');
          if (ok) { lastReloadAt.set(ch, Date.now()); reloaded.push(ch); }
        } catch (e) {}
      }
      liveState.set(ch, now);
    }
  }
  for (const t of pages) {
    const ch = t.url.replace('https://www.twitch.tv/', '').toLowerCase();
    const now = !!live[ch];
    const prev = liveState.get(ch);
    let st = 'unknown';
    try {
      st = await evalInPage(t.webSocketDebuggerUrl, "(() => { const v = document.querySelector('video'); return v ? (v.paused ? 'paused' : 'playing') : 'novideo'; })()");
    } catch (e) {}
    const need = now && (prev === false || (prev === undefined && st === 'novideo'));
    const cool = Date.now() - (lastReloadAt.get(ch) || 0) > 90000;
    if (autoReload && need && cool) {
      try {
        await cdpCall(t.webSocketDebuggerUrl, 'Page.reload', {});
        lastReloadAt.set(ch, Date.now());
        reloaded.push(ch);
      } catch (e) {}
    }
    liveState.set(ch, now);
  }
  // 修正：不管當下有沒有抓到 Twitch 頁面，每次成功查詢都要更新所有頻道狀態。
  // 舊版只在 CDP 有頁面時才 set，瀏覽器關閉後 liveState 凍結在 false，
  // wentLive 每分鐘都成立 → 同一則開台通知無限重複。
  for (const c of chans) liveState.set(c, !!live[c]);
  lastLiveCheck = { at: Date.now(), live: chans.filter((c) => live[c]), reloaded };
  return { pages: pages.length + multis.length, live: lastLiveCheck.live, reloaded };
}

function alive(pid) { try { process.kill(pid, 0); return true; } catch (e) { return false; } }

function spawnWindow(url, opts) {
  const { w = 520, h = 320, x, y, muted = true } = opts || {};
  const live = children.filter(alive);
  if (live.length !== children.length) { children.length = 0; for (const pid of live) children.push(pid); browserStarted = live.length > 0; }
  const args = ['--app=' + url, '--window-size=' + w + ',' + h];
  if (typeof x === 'number' && typeof y === 'number') args.push('--window-position=' + x + ',' + y);
  args.push('--user-data-dir=' + PROFILE, '--autoplay-policy=no-user-gesture-required',
    '--disable-features=CalculateNativeWinOcclusion', '--no-first-run', '--no-default-browser-check',
    '--disk-cache-size=67108864');
  if (muted) args.push('--mute-audio');
  if (!browserStarted) { args.push('--remote-debugging-port=' + CDP_PORT); browserStarted = true; }
  try {
    const p = spawn(THORIUM, args, { detached: false, stdio: 'ignore' });
    children.push(p.pid);
    return p.pid;
  } catch (e) { console.error('spawn failed', url, e.message); return null; }
}

const ONEWIN_PROFILE = path.join(ROOT, 'profile-onewin2');
const ONEWIN_CDP = Number(process.env.TW_CDP_PORT || 9335);
const ONEWIN_EXT = path.join(ROOT, 'ext', 'tw-frames');
// 去廣告擴充（TTV LOL PRO 2.6.3，GPL-3.0，解包版）。移除目錄或刪掉這行 = 關掉去廣告。
const ONEWIN_EXT_AD = path.join(ROOT, 'ext', 'ttv-lol-pro');
const ONEWIN_EXTS = [ONEWIN_EXT, ONEWIN_EXT_AD].filter((p) => fs.existsSync(p)).join(',');

async function onewinAlive() {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), 1500);
    fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/version')
      .then((r) => { clearTimeout(timer); resolve(!!r.ok); })
      .catch(() => { clearTimeout(timer); resolve(false); });
  });
}

function spawnOneWin(url) {
  const args = ['--app=' + url, '--window-size=1300,780',
    '--user-data-dir=' + ONEWIN_PROFILE,
    '--load-extension=' + ONEWIN_EXTS,
    '--disable-extensions-except=' + ONEWIN_EXTS,
    '--disable-features=CalculateNativeWinOcclusion',
    '--autoplay-policy=no-user-gesture-required',
    '--no-first-run', '--no-default-browser-check',
    '--disk-cache-size=67108864',
    '--remote-debugging-port=' + ONEWIN_CDP];
  try { const p = spawn(THORIUM, args, { detached: false, stdio: 'ignore' }); return p.pid; } catch (e) { return null; }
}

async function openOrReuseOneWin(url) {
  if (await onewinAlive()) {
    try {
      const list = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/list')).json();
      const ones = (list || []).filter((x) => x.type === 'page' && /\/onewin/.test(x.url || '') && x.webSocketDebuggerUrl);
      if (ones.length) {
        const keep = ones[0];
        for (let i = 1; i < ones.length; i++) {
          try { await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/close/' + ones[i].id); } catch (e) {}
        }
        try {
          const w = await cdpCall(keep.webSocketDebuggerUrl, 'Browser.getWindowForTarget', { targetId: keep.id });
          if (w && w.windowId) await cdpCall(keep.webSocketDebuggerUrl, 'Browser.setWindowBounds', { windowId: w.windowId, bounds: { windowState: 'normal' } });
        } catch (e) {}
        await cdpCall(keep.webSocketDebuggerUrl, 'Page.navigate', { url });
        await cdpCall(keep.webSocketDebuggerUrl, 'Page.bringToFront', {});
        return { ok: true, reused: true };
      }
    } catch (e) {}
  }
  const pid = spawnOneWin(url);
  return { ok: !!pid, pid };
}

async function closeOneWin() {
  if (!(await onewinAlive())) return false;
  try {
    const v = await (await fetch('http://127.0.0.1:' + ONEWIN_CDP + '/json/version')).json();
    if (v && v.webSocketDebuggerUrl) {
      await cdpCall(v.webSocketDebuggerUrl, 'Browser.close', {});
      return true;
    }
  } catch (e) {}
  return false;
}

const PORTRAIT = { w: 760, h: 1300 };
const LANDSCAPE = { w: 1280, h: 760, x: 640, y: 340 };

async function listTargets() {
  const r = await fetch('http://127.0.0.1:' + CDP_PORT + '/json');
  return await r.json();
}

async function layoutMultiview(portrait) {
  const targets = await listTargets();
  const t = targets.filter(x => x.type === 'page' && /\/multiview/.test(x.url || '')).pop();
  if (!t) return { ok: false, error: 'no-multiview-window' };
  const win = await cdpCall(t.webSocketDebuggerUrl, 'Browser.getWindowForTarget', {});
  const windowId = win && win.windowId;
  if (!windowId) return { ok: false, error: 'no-window-id' };
  const src = portrait ? PORTRAIT : LANDSCAPE;
  const bounds = { left: src.x, top: src.y, width: src.w, height: src.h, windowState: 'normal' };
  await cdpCall(t.webSocketDebuggerUrl, 'Browser.setWindowBounds', { windowId, bounds });
  return { ok: true, windowId, bounds };
}

let screenCache = null;
async function screenSize() {
  if (screenCache) return screenCache;
  try {
    const out = await new Promise((res) => {
      execFile('powershell', ['-NoProfile', '-NonInteractive', '-Command',
        "Add-Type -AssemblyName System.Windows.Forms; $a=[System.Windows.Forms.Screen]::PrimaryScreen.WorkingArea; Write-Output ($a.Width.ToString()+'x'+$a.Height.ToString())"],
        { timeout: 10000 }, (err, stdout) => res(String(stdout || '').trim()));
    });
    const m = /^(\d+)x(\d+)$/.exec(out);
    if (m) { screenCache = { w: Number(m[1]), h: Number(m[2]) }; return screenCache; }
  } catch (e) {}
  screenCache = { w: 1920, h: 1040 };
  return screenCache;
}

async function autoFit(channels, cols, w, h) {
  const s = await screenSize();
  const gap = 6;
  const rows = Math.max(1, Math.ceil(channels.length / cols));
  let cw = w, ch = h;
  const maxW = s.w - 30, maxH = s.h - 30;
  if (cols * (cw + gap) > maxW) cw = Math.floor(maxW / cols) - gap;
  if (rows * (ch + gap) > maxH) ch = Math.floor(maxH / rows) - gap;
  return { w: Math.max(220, cw), h: Math.max(130, ch), screen: s };
}

async function layoutDirect(chs, cols, w, h) {
  const gap = 6;
  const targets = await listTargets();
  const pages = targets.filter((t) => t.type === 'page' && /^https:\/\/www\.twitch\.tv\//.test(t.url || ''));
  const map = {};
  for (const p of pages) {
    const m = /^https:\/\/www\.twitch\.tv\/([^/?#]+)/.exec(p.url || '');
    if (!m) continue;
    map[decodeURIComponent(m[1]).toLowerCase()] = p;
  }
  const done = [];
  for (let i = 0; i < chs.length; i++) {
    const key = String(chs[i]).toLowerCase();
    const p = map[key];
    if (!p) continue;
    try {
      const win = await cdpCall(p.webSocketDebuggerUrl, 'Browser.getWindowForTarget', {});
      const windowId = win && win.windowId;
      if (!windowId) continue;
      const col = i % cols, row = Math.floor(i / cols);
      const bounds = { left: 20 + col * (w + gap), top: 20 + row * (h + gap), width: w, height: h };
      await cdpCall(p.webSocketDebuggerUrl, 'Browser.setWindowBounds', { windowId, bounds: { windowState: 'normal' } });
      await cdpCall(p.webSocketDebuggerUrl, 'Browser.setWindowBounds', { windowId, bounds });
      done.push(key);
    } catch (e) {}
  }
  return { ok: true, arranged: done.length, channels: done };
}

async function arrangeDirect(chs, cols, w, h) {
  const fit = await autoFit(chs, cols, w, h);
  const r = await layoutDirect(chs, cols, fit.w, fit.h);
  return { ...r, w: fit.w, h: fit.h, screen: fit.screen };
}

function openChannels(channels, cols, w, h, muted) {
  const gap = 6;
  channels.forEach((ch, i) => {
    const col = i % cols, row = Math.floor(i / cols);
    spawnWindow('https://www.twitch.tv/' + encodeURIComponent(ch), { w, h, x: 20 + col * (w + gap), y: 20 + row * (h + gap), muted });
  });
  setTimeout(() => { arrangeDirect(channels, cols, w, h).catch(() => {}); }, 4500);
  setTimeout(() => { arrangeDirect(channels, cols, w, h).catch(() => {}); }, 10000);
  return { ok: true, opened: channels.length };
}

const panelHtml = () => fs.readFileSync(path.join(ROOT, 'panel.html'), 'utf8');
const multiviewHtml = () => fs.readFileSync(path.join(ROOT, 'multiview.html'), 'utf8');

async function hasOpenWindows() {
  try {
    const list = await (await fetch('http://127.0.0.1:' + CDP_PORT + '/json')).json();
    return list.some((t) => t.type === 'page' && /127\.0\.0\.1:\d+\/multiview|^https:\/\/www\.twitch\.tv\//.test(t.url));
  } catch (e) { return false; }
}

async function restoreLast() {
  const st = loadState();
  if (!st || st.restore === false) return null;
  const chs = Array.isArray(st.channels) ? st.channels.filter(Boolean) : [];
  if (!chs.length) return null;
  if (await hasOpenWindows()) return { skipped: 'windows-already-open' };
  if (st.mode === 'onewin') {
    const cols = Number(st.cols) || 2;
    const url = 'http://127.0.0.1:' + PORT + '/onewin?ch=' + chs.map(encodeURIComponent).join(',') + '&cols=' + cols;
    spawnOneWin(url);
    return { restored: 'onewin', channels: chs.length, cols };
  }
  if (st.mode === 'multi') {
    const cols = Number(st.cols) || 2;
    const url = 'http://127.0.0.1:' + PORT + '/multiview?ch=' + encodeURIComponent(chs.join(',')) + '&cols=' + cols + '&orient=' + (st.portrait ? 'v' : 'h') + (st.portrait ? '&fit=1' : '');
    const autoW = st.portrait ? PORTRAIT.w : Math.min(2400, Math.max(1280, 340 * Math.min(cols, chs.length)));
    spawnWindow(url, { w: autoW, h: st.portrait ? PORTRAIT.h : LANDSCAPE.h, x: st.portrait ? undefined : 40, y: st.portrait ? undefined : 40, muted: false });
    setTimeout(() => { kickEmbeds().catch(() => {}); }, 7000);
    setTimeout(() => { kickEmbeds().catch(() => {}); }, 16000);
    return { restored: 'multi', channels: chs.length, cols };
  }
  openChannels(chs, Number(st.cols) || 2, Number(st.w) || 520, Number(st.h) || 320, st.muted !== false);
  return { restored: 'direct', channels: chs.length };
}

// 只接受來自本機面板的請求：擋掉「一般瀏覽器裡的任意網站對 127.0.0.1:8799 發 POST」（CSRF）
// 與 DNS rebinding（Host 不是本機）。沒有 Origin 的請求（PowerShell / curl / tools 腳本）照常放行。
const OK_HOSTS = new Set(['127.0.0.1:' + PORT, 'localhost:' + PORT]);
function allowed(req) {
  const host = String(req.headers.host || '').toLowerCase();
  if (!OK_HOSTS.has(host)) return false;
  const origin = req.headers.origin;
  if (req.method === 'GET' || req.method === 'HEAD') return true;
  if (!origin) return true;
  try { return OK_HOSTS.has(new URL(origin).host.toLowerCase()); } catch (e) { return false; }
}

// notify.log 超過 1 MB 就輪替一份 .1（啟動時檢查一次、之後每小時一次）
function rotateLog(file, max) {
  try { if (fs.statSync(file).size > max) { try { fs.unlinkSync(file + '.1'); } catch (e) {} fs.renameSync(file, file + '.1'); } } catch (e) {}
}
rotateLog(NOTIFY_LOG, 1048576);
setInterval(() => rotateLog(NOTIFY_LOG, 1048576), 3600000);

const server = http.createServer(async (req, res) => {
  if (!allowed(req)) return send(res, 403, 'forbidden');
  const u = new URL(req.url, 'http://127.0.0.1:' + PORT);
  const p = u.pathname;
  if (req.method === 'GET' && p === '/') return send(res, 200, panelHtml(), 'text/html; charset=utf-8');
  if (req.method === 'GET' && p === '/onewin') return send(res, 200, fs.readFileSync(path.join(ROOT, 'onewin.html'), 'utf8'), 'text/html; charset=utf-8');
  if (req.method === 'GET' && p === '/i18n.js') return send(res, 200, fs.readFileSync(I18N_FILE, 'utf8'), 'application/javascript; charset=utf-8');
  if (p === '/api/lang' && req.method === 'GET') return send(res, 200, JSON.stringify({ lang: getLang() }), 'application/json');
  if (p === '/api/lang' && req.method === 'POST') {
    try { const b = JSON.parse(await readBody(req)); return send(res, 200, JSON.stringify({ ok: true, lang: setLang(b.lang) }), 'application/json'); } catch (e) {}
    return send(res, 400, 'bad json');
  }
  if (p === '/api/channels' && req.method === 'GET') return send(res, 200, JSON.stringify(loadChannels()), 'application/json');
  if (p === '/api/channels' && req.method === 'POST') {
    try { const l = JSON.parse(await readBody(req)); if (Array.isArray(l)) { saveChannels(l); return send(res, 200, '{"ok":true}', 'application/json'); } } catch (e) {}
    return send(res, 400, 'bad json');
  }
  if (p === '/api/open' && req.method === 'POST') {
    try {
      const b = JSON.parse(await readBody(req));
      const chs = (Array.isArray(b.channels) ? b.channels.filter(Boolean) : []).filter((c) => !String(c).toLowerCase().startsWith('yt:'));
      if (!chs.length) return send(res, 400, 'no twitch channels');
      await prepareBrowser();
      const lcols = Number(b.cols) || 2, lw = Number(b.w) || 520, lh = Number(b.h) || 320, lmu = b.muted !== false;
      openChannels(chs, lcols, lw, lh, lmu);
      saveState({ mode: 'direct', channels: chs, cols: lcols, w: lw, h: lh, muted: lmu });
      return send(res, 200, JSON.stringify({ ok: true, opened: chs.length }), 'application/json');
    } catch (e) { return send(res, 500, String(e.message)); }
  }
  if (req.method === 'GET' && p === '/multiview') return send(res, 200, multiviewHtml(), 'text/html; charset=utf-8');
  if (p === '/api/openmulti' && req.method === 'POST') {
    try {
      const b = JSON.parse(await readBody(req));
      const chs = (Array.isArray(b.channels) ? b.channels.filter(Boolean) : []).filter((c) => !String(c).toLowerCase().startsWith('yt:'));
      if (!chs.length) return send(res, 400, 'no twitch channels');
      await prepareBrowser();
      const portrait = b.portrait === true;
      const cols = Number(b.cols) || 2;
      const url = 'http://127.0.0.1:' + PORT + '/multiview?ch=' + encodeURIComponent(chs.join(',')) + '&cols=' + cols + '&orient=' + (portrait ? 'v' : 'h') + (portrait ? '&fit=1' : '');
      const autoW = portrait ? PORTRAIT.w : Math.min(2400, Math.max(1280, 340 * Math.min(cols, chs.length)));
      const autoH = portrait ? PORTRAIT.h : LANDSCAPE.h;
      saveState({ mode: 'multi', channels: chs, cols, portrait });
      const pid = spawnWindow(url, { w: Number(b.w) || autoW, h: Number(b.h) || autoH, x: portrait ? undefined : 40, y: portrait ? undefined : 40, muted: false });
      setTimeout(() => { kickEmbeds().catch(() => {}); }, 7000);
      setTimeout(() => { kickEmbeds().catch(() => {}); }, 15000);
      return send(res, 200, JSON.stringify({ ok: !!pid, channels: chs.length }), 'application/json');
    } catch (e) { return send(res, 500, String(e.message)); }
  }
  if (p === '/api/openone' && req.method === 'POST') {
    try {
      const b = JSON.parse(await readBody(req));
      const chs = Array.isArray(b.channels) && b.channels.length ? b.channels.filter(Boolean) : loadChannels();
      if (!chs.length) return send(res, 400, 'no channels');
      const cols = Math.max(1, Math.min(4, Number(b.cols) || 2));
      const url = 'http://127.0.0.1:' + PORT + '/onewin?ch=' + chs.map(encodeURIComponent).join(',') + '&cols=' + cols;
      const r = await openOrReuseOneWin(url);
      saveState({ mode: 'onewin', channels: chs, cols });
      return send(res, 200, JSON.stringify({ ok: !!r.ok, reused: !!r.reused, channels: chs.length, cols }), 'application/json');
    } catch (e) { return send(res, 400, 'bad json'); }
  }
  if (p === '/api/openonelogin' && req.method === 'POST') {
    const pid = spawnOneWin('https://www.twitch.tv/login');
    return send(res, 200, JSON.stringify({ ok: !!pid }), 'application/json');
  }
  if (p === '/api/winlayout' && req.method === 'POST') {
    try {
      const b = JSON.parse(await readBody(req));
      const r = await layoutMultiview(b.portrait === true);
      return send(res, 200, JSON.stringify(r), 'application/json');
    } catch (e) { return send(res, 500, String(e.message)); }
  }
  if (p === '/api/login' && req.method === 'POST') {
    await prepareBrowser();
    const pid = spawnWindow('https://www.twitch.tv/login', { w: 620, h: 760, x: 120, y: 80, muted: true });
    return send(res, 200, JSON.stringify({ ok: !!pid }), 'application/json');
  }
  if (p === '/api/drops' && req.method === 'POST') {
    await prepareBrowser();
    const pid = spawnWindow('https://www.twitch.tv/drops/inventory', { w: 720, h: 520, x: 200, y: 100, muted: true });
    return send(res, 200, JSON.stringify({ ok: !!pid }), 'application/json');
  }
  if (p === '/api/claim' && req.method === 'POST') {
    const r = await claimAll();
    return send(res, 200, JSON.stringify(r), 'application/json');
  }
  if (p === '/api/playembed' && req.method === 'POST') {
    const r = await kickEmbeds({ deep: true });
    return send(res, 200, JSON.stringify(r), 'application/json');
  }
  if (p === '/api/live' && req.method === 'GET') {
    return send(res, 200, JSON.stringify({ autoReload, at: lastLiveCheck.at, live: lastLiveCheck.live, reloaded: lastLiveCheck.reloaded }), 'application/json');
  }
  if (p === '/api/livecheck' && req.method === 'POST') {
    const tw = await liveWatch();
    const yt = await ytWatch(true);
    return send(res, 200, JSON.stringify(Object.assign({}, tw, { yt: yt })), 'application/json');
  }
  if (p === '/api/autoreload' && req.method === 'POST') {
    try { const b = JSON.parse(await readBody(req)); autoReload = b.on !== false; } catch (e) { autoReload = true; }
    return send(res, 200, JSON.stringify({ ok: true, autoReload }), 'application/json');
  }
  if (p === '/api/livestatus' && req.method === 'GET') {
    const chs = (u.searchParams.get('ch') || '').split(',').map((x) => x.trim().toLowerCase()).filter(Boolean);
    if (!chs.length) return send(res, 200, '{}', 'application/json');
    try { return send(res, 200, JSON.stringify(await gqlLive(chs)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message }), 'application/json'); }
  }
  if (p === '/api/ytme' && req.method === 'GET') {
    try { return send(res, 200, JSON.stringify(await ytAccount()), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message }), 'application/json'); }
  }
  if (p === '/api/ytopen' && req.method === 'POST') {
    const pid = spawnOneWin('https://www.youtube.com/');
    return send(res, 200, JSON.stringify({ ok: !!pid }), 'application/json');
  }
  if (p === '/api/googlelogin' && req.method === 'POST') {
    const pid = spawnOneWin('https://accounts.google.com/ServiceLogin?hl=zh-TW&continue=https%3A%2F%2Fwww.youtube.com%2F');
    return send(res, 200, JSON.stringify({ ok: !!pid }), 'application/json');
  }
  if (p === '/api/ylive' && req.method === 'GET') {
    const chs = (u.searchParams.get('ch') || '').split(',').map((x) => x.trim()).filter(Boolean).slice(0, 40);
    if (!chs.length) return send(res, 200, '{}', 'application/json');
    try { return send(res, 200, JSON.stringify(await ytLive(chs)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message }), 'application/json'); }
  }
  if (p === '/api/claim') {
    const q = (u.searchParams.get('ch') || '').split(',').map((x) => x.trim()).filter(Boolean);
    try { return send(res, 200, JSON.stringify(await claimSweep(q)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ ok: false, err: String(e.message || e) }), 'application/json'); }
  }
  if (p === '/api/claim/status' && req.method === 'GET') {
    return send(res, 200, JSON.stringify({ busy: _claimBusy, last: _claimLast }), 'application/json');
  }
  if (p === '/api/points' && req.method === 'GET') {
    const q = (u.searchParams.get('ch') || '').split(',').map((x) => x.trim().toLowerCase()).filter(Boolean);
    const chs = (q.length ? q : loadChannels().map((c) => String(c).toLowerCase())).filter((c) => !c.startsWith('yt:')).slice(0, 40);
    try { return send(res, 200, JSON.stringify(await gqlPoints(chs)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message, cause: String((e && e.cause && (e.cause.code || e.cause.message)) || ''), stack: String(e.stack || '').split('\n').slice(0, 4) }), 'application/json'); }
  }
  if (p === '/api/streaminfo' && req.method === 'GET') {
    const chs = (u.searchParams.get('ch') || '').split(',').map((x) => x.trim().toLowerCase()).filter(Boolean).slice(0, 40);
    if (!chs.length) return send(res, 200, '{}', 'application/json');
    try { return send(res, 200, JSON.stringify(await gqlInfo(chs)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message }), 'application/json'); }
  }
  if (p === '/api/notify' && req.method === 'GET') {
    return send(res, 200, JSON.stringify(loadNotify()), 'application/json');
  }
  if (p === '/api/notify' && req.method === 'POST') {
    try {
      const b = JSON.parse(await readBody(req));
      const cfg = loadNotify();
      if (typeof b.toast === 'boolean') cfg.toast = b.toast;
      if (typeof b.discord === 'string') cfg.discord = b.discord.trim();
      saveNotify(cfg);
      return send(res, 200, JSON.stringify({ ok: true, cfg }), 'application/json');
    } catch (e) { return send(res, 400, 'bad json'); }
  }
  if (p === '/api/notifylog' && req.method === 'GET') {
    const n = Math.min(200, Math.max(1, Number(u.searchParams.get('n') || 30)));
    let lines = [];
    try { lines = fs.readFileSync(NOTIFY_LOG, 'utf8').split('\n').filter(Boolean).slice(-n); } catch (e) {}
    return send(res, 200, lines.join('\n'), 'application/json');
  }
  if (p === '/api/testnotify' && req.method === 'POST') {
    return send(res, 200, JSON.stringify({ ok: true, result: await notifySend(NN('Twitch 開台通知測試', 'Twitch ライブ通知テスト'), NN('這是一則測試通知，收到就代表設定正常。', 'これはテスト通知です。届けば設定は正常です。')) }), 'application/json');
  }
  if (p === '/api/logout' && req.method === 'POST') {
    let ts = [];
    try { ts = await (await fetch('http://127.0.0.1:' + CDP_PORT + '/json')).json(); } catch (e) { return send(res, 200, JSON.stringify({ ok: false, error: 'browser-not-running' }), 'application/json'); }
    const t = (ts || []).find((x) => x.webSocketDebuggerUrl && (x.type === 'page' || x.type === 'iframe'));
    if (!t) return send(res, 200, JSON.stringify({ ok: false, error: 'no-window' }), 'application/json');
    try {
      await cdpCall(t.webSocketDebuggerUrl, 'Storage.clearDataForOrigin', { origin: 'https://www.twitch.tv', storageTypes: 'cookies' });
      await cdpCall(t.webSocketDebuggerUrl, 'Storage.clearDataForOrigin', { origin: 'https://twitch.tv', storageTypes: 'cookies' });
    } catch (e) { return send(res, 200, JSON.stringify({ ok: false, error: e.message }), 'application/json'); }
    const pages = (ts || []).filter((x) => x.type === 'page' && /^https:\/\/www\.twitch\.tv\//.test(x.url || ''));
    for (const pg of pages) { try { await cdpCall(pg.webSocketDebuggerUrl, 'Page.reload', {}); } catch (e) {} }
    return send(res, 200, JSON.stringify({ ok: true, reloaded: pages.length }), 'application/json');
  }
  if (p === '/api/me' && req.method === 'GET') {
    return send(res, 200, JSON.stringify(await whoami()), 'application/json');
  }
  if (p === '/api/state' && req.method === 'GET') {
    return send(res, 200, JSON.stringify(loadState() || {}), 'application/json');
  }
  if (p === '/api/state' && req.method === 'DELETE') {
    clearState();
    return send(res, 200, '{"ok":true}', 'application/json');
  }
  if (p === '/api/restore' && req.method === 'POST') {
    return send(res, 200, JSON.stringify(await restoreLast()), 'application/json');
  }
  if (p === '/api/openpanel' && req.method === 'POST') {
    try {
      if (panelPid && alive(panelPid)) {
        return send(res, 200, JSON.stringify({ ok: true, reused: true, pid: panelPid }), 'application/json');
      }
      const args = ['--app=http://127.0.0.1:' + PORT + '/', '--window-size=1500,950',
        '--user-data-dir=' + PROFILE, '--autoplay-policy=no-user-gesture-required',
        '--disable-features=CalculateNativeWinOcclusion', '--no-first-run', '--no-default-browser-check'];
      // detached:false on purpose - a detached (breakaway) child is the one case
      // where chromium's sandbox fails to start here; the play windows use the same.
      const proc = spawn(THORIUM, args, { detached: false, stdio: 'ignore' });
      proc.on('error', (e) => console.error('openpanel spawn error', e.message));
      proc.on('exit', (code) => console.error('openpanel exited', code));
      panelPid = proc.pid;
      return send(res, 200, JSON.stringify({ ok: true, pid: proc.pid }), 'application/json');
    } catch (e) { return send(res, 500, JSON.stringify({ ok: false, error: e.message }), 'application/json'); }
  }
  if (p === '/api/status' && req.method === 'GET') {
    return send(res, 200, JSON.stringify({ chain: process.env.TW_CHAIN || 'direct', pid: process.pid, windows: children.length, autoOn, lastClaim, ytlive: [...ytState.entries()].filter((x) => x[1]).map((x) => x[0]) }), 'application/json');
  }
  if (p === '/api/ytcheck' && req.method === 'POST') {
    const f = u.searchParams.get('forget');
    if (f) ytState.set(f, false);
    try { return send(res, 200, JSON.stringify(await ytWatch(true)), 'application/json'); }
    catch (e) { return send(res, 500, JSON.stringify({ error: e.message }), 'application/json'); }
  }
  if (p === '/api/close' && req.method === 'POST') {
    const pids = children.splice(0);
    browserStarted = false;
    for (const pid of pids) { try { spawn('taskkill', ['/PID', String(pid), '/T', '/F'], { stdio: 'ignore' }); } catch (e) {} }
    const oneClosed = await closeOneWin();
    return send(res, 200, JSON.stringify({ ok: true, closed: pids.length, onewin: oneClosed }), 'application/json');
  }
  return send(res, 404, 'not found');
});

setInterval(() => { if (autoOn) claimAll().catch(() => {}); }, 30000);
// 沒開著的台：每 5 分鐘問一次「有沒有可領取的」，有才開背景分頁去點（沒有就 20ms 結束、不開任何視窗）
setInterval(() => { if (autoOn) claimSweep().catch(() => {}); }, 300000);
setTimeout(() => { if (autoOn) claimSweep().catch(() => {}); }, 90000);
setInterval(() => { liveWatch().catch(() => {}); ytWatch().catch(() => {}); }, 60000);
setTimeout(() => { ytWatch().catch(() => {}); }, 8000);

server.listen(PORT, '127.0.0.1', () => {
  console.log('twitch-multiview v2: http://127.0.0.1:' + PORT);
  prepareBrowser()
    .then((n) => { if (n) console.log('cleaned ' + n + ' stale browser procs'); })
    .then(() => (process.env.TW_RESTORE === '1' ? restoreLast() : null))
    .then((r) => { if (r) console.log('restored ' + JSON.stringify(r)); })
    .catch(() => {});
});
