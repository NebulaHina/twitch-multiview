// tools/_cdp.js — 極簡 CDP 客戶端（開著播放視窗才有效）
// 用法:
//   node tools\_cdp.js list                列出 target
//   node tools\_cdp.js shot <檔名.png>      截目前頁面
//   node tools\_cdp.js eval "<js 表達式>"    在頁面執行並印出結果
const PORT = Number(process.env.TW_CDP_PORT || 9222);
const [, , cmd, ...rest] = process.argv;

async function targets() {
  const r = await fetch('http://127.0.0.1:' + PORT + '/json');
  return await r.json();
}

function pick(ts) {
  return (ts || []).find((t) => t.type === 'page' && t.webSocketDebuggerUrl) || (ts || [])[0];
}

function connect(url) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    let id = 0;
    const waiting = new Map();
    ws.onopen = () => resolve({
      send(method, params) {
        return new Promise((res2, rej2) => {
          const myId = ++id;
          waiting.set(myId, { res2, rej2 });
          ws.send(JSON.stringify({ id: myId, method, params: params || {} }));
        });
      },
      close() { ws.close(); },
    });
    ws.onerror = (e) => reject(new Error('ws error'));
    ws.onmessage = (ev) => {
      let msg; try { msg = JSON.parse(ev.data); } catch (e) { return; }
      const w = waiting.get(msg.id);
      if (!w) return;
      waiting.delete(msg.id);
      if (msg.error) w.rej2(new Error(msg.error.message)); else w.res2(msg.result);
    };
  });
}

(async () => {
  const ts = await targets();
  if (cmd === 'list' || !cmd) {
    for (const t of ts) console.log(t.type + '\t' + (t.url || '') + '\t' + (t.title || ''));
    return;
  }
  const t = pick(ts);
  if (!t) { console.error('no target on port ' + PORT + ' — 播放視窗沒開？'); process.exit(1); }
  const c = await connect(t.webSocketDebuggerUrl);
  try {
    if (cmd === 'shot') {
      const out = rest[0] || 'shot.png';
      const r = await c.send('Page.captureScreenshot', { format: 'png' });
      require('fs').writeFileSync(out, Buffer.from(r.data, 'base64'));
      console.log('saved ' + out);
    } else if (cmd === 'eval') {
      const expr = rest.join(' ');
      const r = await c.send('Runtime.evaluate', { expression: expr, returnByValue: true, awaitPromise: true });
      console.log(JSON.stringify(r.result ? r.result.value : r, null, 2));
    } else {
      console.error('unknown command: ' + cmd);
      process.exitCode = 1;
    }
  } finally { c.close(); }
})().catch((e) => { console.error(e.message); process.exit(1); });
