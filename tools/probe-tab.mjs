const CDP = 9335;
const sleep = (ms) => new Promise(r => setTimeout(r, ms));
async function j(p) { const r = await fetch('http://127.0.0.1:' + CDP + p); return r.json(); }
// 1) 開一個背景分頁
const ver = await j('/json/version');
const bws = new WebSocket(ver.webSocketDebuggerUrl);
await new Promise((res, rej) => { bws.addEventListener('open', res); bws.addEventListener('error', () => rej(new Error('bws'))); });
let id = 0; const pend = new Map();
bws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id && pend.has(m.id)) { pend.get(m.id)(m); pend.delete(m.id); } });
const bcmd = (method, params = {}) => new Promise(res => { const i = ++id; pend.set(i, res); bws.send(JSON.stringify({ id: i, method, params })); });
const t = await bcmd('Target.createTarget', { url: 'about:blank', background: true });
console.log('target', JSON.stringify(t.result || t.error));
const tid = t.result.targetId;
const list = await j('/json/list');
const tgt = list.find(x => x.id === tid);
if (!tgt) { console.log('no ws for target'); process.exit(1); }
const ws = new WebSocket(tgt.webSocketDebuggerUrl);
await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', () => rej(new Error('ws'))); });
let id2 = 0; const pend2 = new Map();
ws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id && pend2.has(m.id)) { pend2.get(m.id)(m); pend2.delete(m.id); } });
const cmd = (method, params = {}) => new Promise(res => { const i = ++id2; pend2.set(i, res); ws.send(JSON.stringify({ id: i, method, params })); });
await cmd('Page.enable');
await cmd('Runtime.enable');
await cmd('Page.navigate', { url: 'https://www.twitch.tv/namifell' });
await sleep(9000);
const q = (expr) => cmd('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true }).then(m => m.result && m.result.result ? m.result.result.value : null);
console.log('title', await q('document.title'));
console.log('hasSummary', await q('!!document.querySelector(".community-points-summary")'));
console.log('labels', JSON.stringify(await q('Array.from(document.querySelectorAll(".community-points-summary button,[data-test-selector*=community-points] button")).map(function(b){return (b.getAttribute("aria-label")||b.textContent||"").slice(0,60)}).slice(0,6)')));
console.log('clicked', await q('(function(){var bs=document.querySelectorAll(".community-points-summary button");var n=0;bs.forEach(function(b){var t=(b.getAttribute("aria-label")||"");if(/bonus|ボーナス|Claim|領取/i.test(t)){b.click();n++;}});return n;})()'));
await sleep(3000);
console.log('labels2', JSON.stringify(await q('Array.from(document.querySelectorAll(".community-points-summary button")).map(function(b){return (b.getAttribute("aria-label")||"").slice(0,40)}).slice(0,6)')));
await bcmd('Target.closeTarget', { targetId: tid });
process.exit(0);
