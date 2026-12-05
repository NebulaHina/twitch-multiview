const CDP = 9335;
async function token() {
  const v = await (await fetch('http://127.0.0.1:' + CDP + '/json/version')).json();
  const ws = new WebSocket(v.webSocketDebuggerUrl);
  await new Promise((res, rej) => { ws.addEventListener('open', res); ws.addEventListener('error', () => rej(new Error('cdp'))); setTimeout(() => rej(new Error('cdp-timeout')), 8000); });
  const r = await new Promise((res, rej) => { ws.addEventListener('message', (e) => { const m = JSON.parse(e.data); if (m.id === 1) res(m.result); }); ws.send(JSON.stringify({ id: 1, method: 'Storage.getCookies', params: {} })); setTimeout(() => rej(new Error('t')), 8000); });
  try { ws.close(); } catch (e) {}
  const c = (r.cookies || []).find((x) => x.name === 'auth-token' && String(x.domain).includes('twitch'));
  return c && c.value;
}
const H = (t) => ({ 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', Authorization: 'OAuth ' + t, 'Content-Type': 'application/json' });
async function gql(t, body) {
  const r = await fetch('https://gql.twitch.tv/gql', { method: 'POST', headers: H(t), body: JSON.stringify(body) });
  const txt = await r.text();
  return { status: r.status, txt: txt.slice(0, 1200) };
}
const t = await token();
console.log('token?', !!t);
console.log('Q1', JSON.stringify(await gql(t, { query: '{a:channel(name:"namifell"){id self{communityPoints{balance availableClaim{id __typename}}}}}' })));
console.log('Q2', JSON.stringify(await gql(t, { query: '{u:user(login:"namifell"){id}}' })));
process.exit(0);
