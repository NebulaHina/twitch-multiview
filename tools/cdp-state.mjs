const list = await (await fetch('http://127.0.0.1:9335/json/list')).json();
const t = list.find(x => x.type === 'page' && x.url.includes('/onewin'));
if (!t) { console.log('no page'); process.exit(1); }
const ws = new WebSocket(t.webSocketDebuggerUrl);
const expr = process.argv[2] || "JSON.stringify(items.map(x=>({ch:x.ch,live:!!x.live,ad:!!x.twAd,t:x.twT,blank:!!x.blanked,adN:(x.adReloads||[]).length})))";
ws.onopen = () => ws.send(JSON.stringify({ id: 1, method: 'Runtime.evaluate', params: { expression: expr, returnByValue: true } }));
ws.onmessage = (e) => { const m = JSON.parse(e.data); if (m.id === 1) { console.log(JSON.stringify(m.result && m.result.result && m.result.result.value)); ws.close(); } };
setTimeout(() => { console.log('timeout'); process.exit(2); }, 8000);
