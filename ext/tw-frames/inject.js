function isInFrame() {
  try { return window.top !== window; } catch (e) { return true; }
}
function isChatFrame() {
  return location.pathname.indexOf("/embed/") === 0;
}
function mark() {
  if (!isInFrame()) return;
  if (isChatFrame()) { document.documentElement.classList.add("chatifr"); return; }
  document.documentElement.classList.add("ifr");
}
mark();
document.addEventListener("DOMContentLoaded", mark);

// 聊天室 embed（www.twitch.tv/embed/<ch>/chat）也在這個 match 範圍內，
// 但它不該套用「1280x720 整頁縮放」——否則聊天室被縮成 ~72%，右邊/下面留一大片空白，
// 拉動視窗時比例還會變。
var __CHAT = isChatFrame();
function __clearFit() {
  try {
    var s = document.documentElement.style;
    s.removeProperty("transform");
    s.removeProperty("transform-origin");
  } catch (e) {}
}
if (__CHAT) __clearFit();

// ── RAID 之後自動返回 ─────────────────────────────────────────────
// 實況主 raid 出去時，這個 frame 會被帶到對方頻道；這裡把它拉回原本指定的頻道。
// 原頻道來源：iframe src 的 ?twslot=<ch>，或 iframe 的 name="twslot:<ch>"
// （window.name 在同一個 frame 的跨頁導覽會保留；SPA 換頁時這個變數本身也會保留）。
var __SLOT = (function () {
  var s = "";
  try { s = new URLSearchParams(location.search).get("twslot") || ""; } catch (e) {}
  if (!s) { try { var n = String(window.name || ""); if (n.indexOf("twslot:") === 0) s = n.slice(7); } catch (e) {} }
  return s ? s.toLowerCase() : "";
})();
// ── 省 RAM：強制最低畫質 160p30 ───────────────────────────────────────
var __LOWQ = (function () {
  try { return new URLSearchParams(location.search).get("lowq") === "1"; } catch (e) { return false; }
})();
function __applyLowQ(on) {
  if (!isInFrame() || __CHAT) return;
  try {
    if (on) {
      localStorage.setItem("video-quality", JSON.stringify({ default: "160p30" }));
      localStorage.setItem("s-qs-ts", String(Date.now()));
    } else {
      localStorage.setItem("video-quality", JSON.stringify({ default: "auto" }));
    }
  } catch (e) {}
}
if (__LOWQ) __applyLowQ(true);
var __RESERVED = { embed: 1, directory: 1, search: 1, settings: 1, subscriptions: 1, inventory: 1, wallet: 1, drops: 1, friends: 1, downloads: 1, jobs: 1, turbo: 1, store: 1, videos: 1, p: 1 };
function __curCh() {
  var m = /^\/([A-Za-z0-9_]{1,40})\/?$/.exec(location.pathname);
  if (!m) return "";
  var s = m[1].toLowerCase();
  return __RESERVED[s] ? "" : s;
}
var __raidAt = 0;
function __raidBack() {
  if (__CHAT || !__SLOT) return;
  var cur = __curCh();
  if (!cur || cur === __SLOT) return;
  var now = Date.now();
  if (now - __raidAt < 8000) return;
  __raidAt = now;
  try { window.parent.postMessage({ __twraid: true, from: cur, slot: __SLOT }, "*"); } catch (e) {}
  try { location.replace("/" + __SLOT + "?twslot=" + encodeURIComponent(__SLOT)); } catch (e) {}
}

var lastVol = 0.4, lastMute = true, lastFit = false;

try {
  var __md = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "muted");
  var __vd = Object.getOwnPropertyDescriptor(HTMLMediaElement.prototype, "volume");
  if (__md && __vd) {
    Object.defineProperty(HTMLMediaElement.prototype, "muted", {
      configurable: true,
      get: function () { return __md.get.call(this); },
      set: function (v) { try { __md.set.call(this, lastMute ? true : v); } catch (e) {} }
    });
    Object.defineProperty(HTMLMediaElement.prototype, "volume", {
      configurable: true,
      get: function () { return __vd.get.call(this); },
      set: function (v) { try { __vd.set.call(this, lastVol); } catch (e) {} }
    });
  }
} catch (e) {}

function pick() {
  var vs = document.querySelectorAll("video"), best = null;
  for (var i = 0; i < vs.length; i++) { if (!best || vs[i].clientWidth > best.clientWidth) best = vs[i]; }
  return best;
}
function kick() {
  var vs = document.querySelectorAll("video");
  for (var i = 0; i < vs.length; i++) {
    var v = vs[i];
    if (v.paused && v.readyState > 0 && v.clientWidth > 100) { var p = v.play(); if (p && p.catch) p.catch(function () {}); }
  }
}
function tidy() {
  var els = document.querySelectorAll('[data-a-target="ax-overlay"]');
  for (var i = 0; i < els.length; i++) {
    var r = els[i].getBoundingClientRect();
    if (r.height > 0 && r.height < 70) els[i].style.display = "none";
  }
}
function forceBox() {
  var c = document.querySelector(".video-player__container") || document.querySelector('[data-a-target="video-player"]');
  if (!c) return;
  var s = c.style;
  // 已經是目標狀態就不要再寫 style（每次寫都可能觸發 style recalc）
  if (s.getPropertyValue("position") === "fixed" && s.getPropertyValue("width") === "1280px" && s.getPropertyValue("height") === "720px" && s.getPropertyValue("transform") === "none") return;
  try {
    s.setProperty("position", "fixed", "important");
    s.setProperty("top", "0", "important");
    s.setProperty("left", "0", "important");
    s.setProperty("width", "1280px", "important");
    s.setProperty("height", "720px", "important");
    s.setProperty("min-height", "720px", "important");
    s.setProperty("max-height", "none", "important");
    s.setProperty("transform", "none", "important");
  } catch (e) {}
}
function __hide(el) {
  var s = el.style;
  if (s.getPropertyValue("display") === "none" && s.getPropertyPriority("display") === "important") return false;
  s.setProperty("display", "none", "important");
  return true;
}
function __setIf(el, prop, val) {
  var s = el.style;
  if (s.getPropertyValue(prop) === val && s.getPropertyPriority(prop) === "important") return;
  s.setProperty(prop, val, "important");
}
function isolate() {
  var c = document.querySelector(".video-player__container") || document.querySelector('[data-a-target="video-player"]');
  if (!c) return;
  var n = c, guard = 0;
  while (n && n !== document.body && guard++ < 40) {
    var p = n.parentElement;
    if (!p) break;
    var kids = p.children;
    for (var i = 0; i < kids.length; i++) {
      var k = kids[i];
      if (k === n) continue;
      // 不再對每個兄弟節點呼叫 getComputedStyle（每 400ms × 每格會強制 style 計算）；只看 inline style
      try { __hide(k); } catch (e) {}
    }
    if (p !== document.body) {
      try {
        __setIf(p, "overflow", "visible");
        __setIf(p, "transform", "none");
        __setIf(p, "clip-path", "none");
      } catch (e) {}
    }
    n = p;
  }
}
var __lastK = 0;
function fitPage() {
  if (!isInFrame()) return;
  var W = 1280, H = 720;
  var iw = window.innerWidth, ih = window.innerHeight;
  if (!iw || !ih) return;
  if (__CHAT) { __clearFit(); return; }
  var k = Math.max(iw / W, ih / H);
  if (k === __lastK && document.documentElement.style.getPropertyValue("transform")) return;
  __lastK = k;
  try {
    document.documentElement.style.setProperty("transform", "scale(" + k + ")", "important");
    document.documentElement.style.setProperty("transform-origin", "top left", "important");
  } catch (e) {}
}
window.addEventListener("resize", function () { fitPage(); });
function shake() {
  if (__CHAT || !isInFrame()) return;
  var c = document.querySelector(".video-player__container") || document.querySelector('[data-a-target="video-player"]');
  if (!c) return;
  try {
    c.style.setProperty("position", "static", "important");
    c.style.setProperty("height", "auto", "important");
    c.style.setProperty("min-height", "0", "important");
    void c.offsetHeight;
  } catch (e) {}
  setTimeout(function () {
    try {
      c.style.setProperty("position", "fixed", "important");
      c.style.setProperty("height", "720px", "important");
      c.style.setProperty("min-height", "720px", "important");
    } catch (e) {}
  }, 60);
}
window.addEventListener("resize", function () { shake(); setTimeout(shake, 350); });
function report() {
  var v = pick();
  if (!v) return;
  try { window.parent.postMessage({ __twstate: true, muted: !!v.muted, volume: Number(v.volume) || 0, paused: !!v.paused, time: Number(v.currentTime) || 0, ad: __adFlag, w: v.clientWidth, live: !isFinite(v.duration), dur: isFinite(v.duration) ? Math.round(v.duration) : -1 }, "*"); } catch (e) {}
}
// ── 廣告偵測（2026-12-03）────────────────────────────────────────────
// Twitch 的「Commercial break in progress」卡片是站內 DOM，content script 讀得到。
// 母頁面收到 ad:true 後等幾秒重載這台（賭一次沒有廣告）。
var __adFlag = false;
function __adState() {
  if (__CHAT || !isInFrame()) return false;
  var c = document.querySelector(".video-player__container") || document.querySelector('[data-a-target="video-player"]');
  if (!c) return false;
  try {
    if (c.querySelector('[data-a-target="video-ad-countdown"], [data-a-target="ad-overlay"], .video-ad-overlay, [data-test-selector="ad-overlay"], [data-test-selector="ad-banner"]')) return true;
    var txt = c.innerText || "";
    if (txt && /Commercial break|広告|广告|廣告|광고|Anzeige|Publicité/i.test(txt)) return true;
  } catch (e) {}
  return false;
}
function isMainVideo(v) {
  var p = v.parentElement;
  return !!(p && p.getAttribute && p.getAttribute("data-a-target") === "video-ref");
}
var __lastState = "";
function apply() {
  try {
    var st = JSON.stringify({ m: lastMute ? 1 : 0, v: lastVol });
    if (st !== __lastState) { __lastState = st; document.documentElement.setAttribute("data-twstate", st); }
  } catch (e) {}
  var vs = document.querySelectorAll("video");
  var vol = Math.max(0, Math.min(1, lastVol));
  for (var i = 0; i < vs.length; i++) {
    try {
      if (isMainVideo(vs[i])) { vs[i].volume = vol; vs[i].muted = !!lastMute; }
      else { vs[i].muted = true; vs[i].volume = 0; }
    } catch (e) {}
  }
}
document.addEventListener("volumechange", function (e) {
  var v = e.target;
  if (!v || v.tagName !== "VIDEO") return;
  try {
    if (isMainVideo(v)) {
      if (!!v.muted !== !!lastMute) v.muted = !!lastMute;
      if (Math.abs((v.volume || 0) - lastVol) > 0.01) v.volume = lastVol;
    } else {
      if (!v.muted) v.muted = true;
    }
  } catch (err) {}
}, true);
window.addEventListener("message", function (e) {
  var d = e.data;
  if (!d || d.__twctl !== true) return;
  if (d.type === "volume") { lastVol = Math.max(0, Math.min(1, Number(d.value) || 0)); }
  else if (d.type === "mute") { lastMute = !!d.value; }
  else if (d.type === "fit") { lastFit = !!d.value; document.documentElement.classList.toggle("ifrf", lastFit); }
  else if (d.type === "lowq") { __LOWQ = !!d.value; __applyLowQ(__LOWQ); }
  else if (d.type === "sync") { __boost(6000); try { window.dispatchEvent(new Event("resize")); } catch (e) {} }
  apply();
  report();
});
// ── 聊天室：自動領取頻道紅利（チャンネルポイントのボーナス）─────────────
// 只作用在聊天室 embed。按鈕是 Twitch 動態生成的，沒有穩定的 data-test-selector，
// 所以用「community-points-summary 容器裡、可見、aria-label 像領取」的條件找，
// 並且排除餘額那顆（aria-label 含 残高/balance/ビッツ）。
var __claimN = 0;
function __twClaim() {
  if (!__CHAT) return;
  var box = document.querySelector('[data-test-selector="community-points-summary"]');
  if (!box) return;
  var btns = box.querySelectorAll("button");
  for (var i = 0; i < btns.length; i++) {
    var b = btns[i];
    var al = b.getAttribute("aria-label") || "";
    if (/残高|balance|ビッツ|Bits/i.test(al)) continue;
    var r = b.getBoundingClientRect();
    if (!r.width || !r.height) continue;
    // 只認 aria-label 命中「領取紅利」字樣的按鈕；不用「文字為空」當備援，
    // 免得在「紅利還沒到」的狀態下點到旁邊那顆（會彈出積分面板）。
    if (!/ボーナス|bonus|claim|보너스|領取|领取|받기/i.test(al)) continue;
    if (b.__twAt && Date.now() - b.__twAt < 5000) continue;
    b.__twAt = Date.now();
    __claimN++;
    // 給外部（CDP / 除錯）看得見的痕跡：content script 跑在 isolated world，
    // 從頁面主世界讀不到 __claimN，所以同步寫回 documentElement 的屬性。
    try { document.documentElement.setAttribute("data-twclaim", String(__claimN)); } catch (e0) {}
    try {
      var seq = ["pointerdown", "mousedown", "pointerup", "mouseup", "click"];
      for (var k = 0; k < seq.length; k++) {
        var t = seq[k];
        var ev = (t.indexOf("pointer") === 0 && window.PointerEvent)
          ? new PointerEvent(t, { bubbles: true, cancelable: true, view: window, pointerId: 1, pointerType: "mouse", isPrimary: true, button: 0 })
          : new MouseEvent(t, { bubbles: true, cancelable: true, view: window, button: 0 });
        b.dispatchEvent(ev);
      }
    } catch (e) { try { b.click(); } catch (e2) {} }
    try { window.top.postMessage({ __twclaim: true, n: __claimN, ch: (location.pathname.split("/")[2] || ""), label: al }, "*"); } catch (e) {}
    return;
  }
}
if (__CHAT) { setInterval(__twClaim, 3000); setTimeout(__twClaim, 2500); }

// ── 主迴圈（2026-12-03 改為分級節流）──────────────────────────────────
// 舊版每 400ms 把 8 個函式全跑一次，7 格 ≈ 每秒 140 次 DOM 掃描。現在：
//   · 剛載入／換頁／resize／收到 sync 後的「暖機期」：排版類每 400ms 跑（跟舊版一樣快，避免閃版）
//   · 穩定後：排版類每 2.5 秒補一次；kick/apply 每 1 秒；report 每 2 秒
//   · 只在 iframe 裡跑：最上層的 twitch 分頁（登入窗、背景領紅利分頁）不再被 isolate 藏掉聊天室
var __fastUntil = Date.now() + 20000, __lastLayout = 0, __lastKick = 0, __lastReport = 0, __lastAd = 0, __lastPath = location.pathname;
function __boost(ms) { __fastUntil = Math.max(__fastUntil, Date.now() + (ms || 8000)); }
window.addEventListener("resize", function () { __boost(4000); });
function __tick() {
  var now = Date.now();
  if (location.pathname !== __lastPath) { __lastPath = location.pathname; __boost(20000); }
  __raidBack();
  if (now < __fastUntil || now - __lastLayout >= 2500) { __lastLayout = now; tidy(); fitPage(); isolate(); forceBox(); }
  if (now - __lastKick >= 1000) { __lastKick = now; kick(); apply(); }
  if (now - __lastAd >= 4000) { __lastAd = now; __adFlag = __adState(); }
  if (now - __lastReport >= 2000) { __lastReport = now; report(); }
}
if (!__CHAT && isInFrame()) setInterval(__tick, 400);
window.addEventListener("load", function () { setTimeout(report, 1500); });