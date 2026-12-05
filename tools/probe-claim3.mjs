const CDP = 9335;
async function token() {
  const v = await (await fetch('http://127.0.0.1:' + CDP + '/json/version')).json();
  const ws = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', () => rej(new Error('cdp'))); setTimeout(() => rej(new Error('t')), 8000); });
  const r = await new Promise((res, rej) => { ws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id === 1) res(m.result); }); ws.send(JSON.stringify({ id: 1, method: 'Storage.getCookies', params: {} })); setTimeout(() => rej(new Error('t')), 8000); });
  try { ws.close(); } catch (e) {}
  const c = (r.cookies || []).find((x) => x.name === 'auth-token' && String(x.domain).includes('twitch'));
  return c && c.value;
}
const t = await token();
const r = await fetch('https://gql.twitch.tv/gql', { method: 'POST', headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', Authorization: 'OAuth ' + t, 'Content-Type': 'application/json' }, body: JSON.stringify({ query: '{a:channel(name:"namifell"){self{communityPoints{balance availableClaim{id}}}}}' }) });
console.log((await r.text()).slice(0, 400));
process.exit(0);
