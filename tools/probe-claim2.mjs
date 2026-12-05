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
async function gql(body) {
  const r = await fetch('https://gql.twitch.tv/gql', { method: 'POST', headers: { 'Client-ID': 'kimne78kx3ncx6brgo4mv6wki5h1ko', Authorization: 'OAuth ' + t, 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
  return (await r.text()).slice(0, 800);
}
const ch = 'namifell';
const q = await gql({ query: '{a:channel(name:"' + ch + '"){id self{communityPoints{balance availableClaim{id}}}}}' });
const d = JSON.parse(q).data.a;
const cid = d.id, claim = d.self.communityPoints.availableClaim;
console.log('before', d.self.communityPoints.balance, 'claim', claim && claim.id);
if (claim && claim.id) {
  const m = await gql({ operationName: 'ClaimCommunityPoints', variables: { input: { channelID: cid, claimID: claim.id } }, query: 'mutation ClaimCommunityPoints($input:ClaimCommunityPointsInput!){claimCommunityPoints(input:$input){__typename}}' });
  console.log('mut', m);
}
await new Promise(r => setTimeout(r, 2500));
console.log('after', await gql({ query: '{a:channel(name:"' + ch + '"){self{communityPoints{balance availableClaim{id}}}}}' }));
process.exit(0);
