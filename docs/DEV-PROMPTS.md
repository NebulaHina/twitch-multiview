# 給 Gemini 的施工 prompt 包（M2–M5）

專案：`twitch-multiview-rs`（路徑 C:\Users\NebulaHina\Documents\deepseek-harness\default-workspace\twitch-multiview-rs）
現況：M0–M1 已完成（可編譯、能開視窗、mpv 已裝在 C:\Users\NebulaHina\Tools\mpv\mpv.exe）。
用法：**一次只貼一個區塊**，貼完等它做完、你跑過驗收，再貼下一塊。前兩塊彼此獨立，可任意順序；第三塊（OAuth/點數）與第四塊（i18n）建議最後。

---

## 通用規則（每一塊開頭都先貼這段）

```
【硬性規則，違反就算失敗】
1. 只改這份專案內的檔案，不要碰 C:\Users\NebulaHina\Tools\mpv\ 與其他專案。
2. 不准留 TODO / unimplemented!() / 空函式 / 假資料。做不完的部分要在最後回報「未完成：原因」，不要用註解假裝做了。
3. 不准引入 Tauri、WebView2、任何嵌入 Chromium / Electron 的方案。播放一律用外部 mpv.exe。
4. 不准改動既有 playback/、twitch/gql.rs 的行為（可以加新函式，不要改簽名）。
5. 每塊做完必須：cargo build --release 成功（0 error）、執行 exe 不 panic，並貼出你新增/修改的檔案清單與每個檔案行數。
6. 網路路徑上不准 unwrap()/expect()，錯誤一律走 UI 顯示或 tracing 記錄。
7. 繁體中文註解，識別字英文。
```

---

## 區塊 1：聊天面板（M2 → src/chat.rs）

```
[貼上面通用規則]

任務：新增 Twitch IRC 聊天功能，右側做成可開關的聊天面板。

檔案：
- 新增 src/chat.rs（IRC client，約 300–450 行），IRC 行解析建議獨立成純函式方便測試
- 修改 src/app.rs（右側面板 UI）、src/main.rs（mod chat;）

技術要求：
1. 連線 wss://irc-ws.chat.twitch.tv:443（tokio-tungstenite 已在 Cargo.toml）。
   匿名：送 "NICK justinfan<隨機五位數>"、"PASS SCHMOOZE"、"CAP REQ :twitch.tv/tags twitch.tv/commands"，再 "JOIN #<login>"。
2. 收到 PING 必須回 PONG，否則會被踢線。
3. 解析 PRIVMSG 的 IRC tags：display-name、color、emotes、badges、tmi-sent-ts。
   - emotes 格式 "25:0-4,12-16/1902:6-10"，要把文字中對應區段換成圖片。
   - 表情圖 URL：https://static-cdn.jtvnw.net/emoticons/v2/<id>/default/dark/1.0
   - egui 畫圖：egui_extras 加 feature "image"，搭配 image crate 的 png/jpeg/gif；圖片非阻塞下載、HashMap<emote_id, TextureHandle> 快取，下載中先用文字。
4. 顯示：<顯示名> 用該使用者 color（缺則白）+ 訊息；自動滾到底；最多保留 300 則，超過丟最舊。
5. 每個開著的頻道一個連線；頻道關閉要斷線並清資源。
6. 面板要有頻道切換（多頻道時 tab 或下拉）與輸入框；匿名模式輸入框 disable 並提示「未登入，只能看」。
7. 收到 CLEARCHAT（單則刪除 / 整頻道清空）要對應移除訊息。

驗收（自己跑過並回報）：
- 開一個確定在播的頻道 → 3 秒內看到訊息滾動。
- 連續 100+ 則訊息不掉幀、不重複連線。
- 至少 3 種不同 emote 正確顯示成圖片。
- 關掉頻道 → websocket 真的斷開（log 有紀錄）。
- cargo build --release 0 error。
```

---

## 區塊 2：開台偵測 + 通知（M3 → src/notify.rs、src/twitch/live.rs）

```
[貼上面通用規則]

任務：定時偵測頻道開台/關台，變更時發通知。

檔案：
- 新增 src/twitch/live.rs（線上狀態查詢）
- 新增 src/notify.rs（通知派送）
- 修改 src/app.rs（通知設定 UI、狀態列）、src/main.rs、src/config.rs（notify 區塊）

技術要求：
1. 線上狀態用 GQL（不引入 Helix/OAuth）：
   POST https://gql.twitch.tv/gql，Client-Id: kimne78kx3ncx6brgo4mv6wki5h1ko，Content-Type: text/plain
   query($login:String!){ user(login:$login){ stream { id title game { name } viewersCount createdAt } } }
   stream 為 null = 沒開台。一次查多個頻道用 aliases：u1:user(login:"a"){...} u2:user(login:"b"){...}
2. 預設每 60 秒輪詢（可設 30–300），失敗退避（連續失敗拉長到 5 分鐘），不要洗 log。
3. 開台通知內容：頻道名、標題、遊戲、觀看數。
4. 派送管道（都要做）：
   a. Windows 原生通知（winrt-notification）：標題=頻道名，內容=標題。
   b. Discord webhook（reqwest POST JSON {"content": "..."}），URL 存在 config，空白=停用。
5. last_live: HashMap<login,bool> 存進 state.json，重開程式不重複通知；首次啟動不把「本來就在播」的頻道當成剛開台。
6. UI：啟用開台通知開關、測試通知按鈕、webhook 輸入框、上次檢查時間。

驗收（自己跑過並回報）：
- 對正在直播的頻道按「測試通知」→ 桌面通知 + Discord 訊息都收到。
- 把 last_live 對應值設成 false 後等一輪 → 只觸發一次開台通知。
- 斷網 30 秒 → log 顯示退避，恢復後自動繼續，不 panic。
- cargo build --release 0 error。
```

---

## 區塊 3：OAuth 登入 + 頻道點數 + 掉寶（M4 → src/twitch/oauth.rs、points.rs、drops.rs）

> 最難也最有風險的一塊，先讀完再動手。

```
[貼上面通用規則]

背景（重要）：舊版是內嵌 Twitch 網頁、用 JS 點「領取」按鈕領點數（ext/tw-frames/inject.js）。
新架構沒有網頁，只能走官方 GQL mutation，所以必須有使用者 OAuth token。不要試圖用模擬點擊繞過。

任務：實作 Twitch OAuth Device Code 登入，並能查餘額、領頻道點數、領掉寶。

檔案：
- 新增 src/twitch/oauth.rs（device flow + token 儲存 + refresh）
- 新增 src/twitch/points.rs（ChannelPointsContext + ClaimCommunityPoints）
- 新增 src/twitch/drops.rs（掉寶庫存 + 領取）
- 修改 src/app.rs（帳號區塊）、src/config.rs（client_id、scopes）、src/main.rs

技術要求：
1. Device Code Flow（RFC 8628）：
   POST https://id.twitch.tv/oauth2/device
     body: client_id=<config>&scopes=user:read:email chat:read chat:edit channel:read:redemptions
   → 回 device_code / user_code / verification_uri / interval / expires_in
   顯示 user_code 與 https://www.twitch.tv/activate，之後每 interval 秒
   POST https://id.twitch.tv/oauth2/token
     grant_type=urn:ietf:params:oauth:grant-type:device_code&device_code=..&client_id=..
   處理 400 authorization_pending（繼續等）、slow_down（加間隔）、expired_token（失敗）。
2. client_id 來自 config（使用者自己在 dev.twitch.tv 建 app）。沒有 client_id 時帳號區塊顯示說明，不要 crash。
3. token 存 %LOCALAPPDATA%\twitch-multiview-rs\token.bin，用 DPAPI（CryptProtectData/CryptUnprotectData，windows crate 的 Win32_Security_Cryptography）加密後落盤。不准明文存。
4. 到期前 5 分鐘用 refresh_token 換新；失敗就要求重新登入。
5. 查點數（GQL，Authorization: OAuth <user token>）：
   query($login:String!){ user(login:$login){ id channel{ self{ communityPoints{ balance availableClaim{ id } } } } } }
   先送完整 query 文字；若回 400 表示只吃 persistedQuery，就把 hash 放 config 讓使用者可改。
6. 領取：mutation($input:ClaimCommunityPointsInput!){ claimCommunityPoints(input:$input){ claim{ id } error{ code } } }
   input = { channelID: <頻道數字 id>, claimID: <availableClaim.id> }；error.code 要對應顯示（NOT_ELIGIBLE / ALREADY_CLAIMED 等）。
7. 「全部領取」：對所有已加入且線上的頻道跑 5→6，逐頻道回報（頻道名 + 增加點數或錯誤原因）。
8. 掉寶：先查 query{ currentUser{ inventory{ dropCampaignsInProgress{ id name } } } }，
   領取用 DropsPage_ClaimDropRewards(input:{ dropInstanceID: "..." })。
   查不到結構時回報「已登入但沒有進行中的掉寶」，不要 panic。
9. UI：顯示名稱、餘額（60 秒更新）、立即領取全部、登出。

驗收（自己跑過並回報；做不到的寫「未驗證：原因」）：
- 沒有 client_id → UI 顯示說明，程式正常運作。
- 有 client_id → 顯示 user_code，授權完成後顯示 Twitch 名稱。
- 關掉程式重開 → 仍是登入狀態（DPAPI 解密成功）。
- 對有 bonus 的頻道領取 → 餘額增加，log 有記錄。
- cargo build --release 0 error。
```

---

## 區塊 4：多語系 + 收尾（M5 → src/i18n.rs）

```
[貼上面通用規則]

任務：介面字串全部抽成多語系，並做收尾。

檔案：
- 新增 src/i18n.rs（200–300 行）
- 新增 assets/i18n/zh-TW.json、ja.json、en.json
- 修改 src/app.rs（硬編字串改 t("key")）、src/config.rs（lang 欄位）

技術要求：
1. 啟動讀 config.lang（zh-TW / ja / en），缺檔退回 zh-TW；缺 key 顯示 key 本身並記 warn，不 panic。
2. 右上角下拉切換語言，立即重繪並寫回 config。
3. 三份語言檔 key 必須完全一致；啟動時比對差異並記 log。
4. 收尾：
   a. 托盤圖示（tray-icon）：顯示/隱藏、開台通知開關、結束；關視窗=縮到托盤（可設定）。
   b. 記住視窗位置與大小（state.json）；螢幕拔掉時回退主螢幕不超出邊界。
   c. 錯誤訊息統一走狀態列/toast，不要彈 modal。

驗收（自己跑過並回報）：
- 切 ja → 介面全部日文（列出檢查過的 key 數量）。
- 故意刪掉 ja.json 一個 key → 顯示 key 本身，log 有 warn，不 panic。
- 縮到托盤再叫回來，位置大小不變。
- cargo build --release 0 error。
```

---

## 貼完之後你要做的三件事

1. 在專案目錄跑 `cargo build --release`，確認 0 error。
2. 開一個正在直播的頻道實測對應功能。
3. 回來告訴我結果（成功 / 失敗訊息原文），我判斷它是不是又在敷衍。

## 已實測（我剛剛跑過，這些查詢直接照用，不要改寫成 persistedQuery）

- 線上狀態（單頻道）：`query($login:String!){ user(login:$login){ id stream { id title viewersCount game { name } } } }` → 200；`stream` 為 `null` 表示沒開台。
- 多頻道 alias：`query($a:String!,$b:String!){ u1:user(login:$a){ stream { id } } u2:user(login:$b){ stream { id } } }` → 200，逐個回（實測 u1 有值、u2 null）。
- 點數查詢：`query($login:String!){ user(login:$login){ id channel{ self{ communityPoints{ balance availableClaim{ id } } } } } }` → 200，但**未帶 Authorization 時 `communityPoints` 回 `null`**（正常，代表要登入）。
- 以上三種都**不需要** persistedQuery，Client-Id 用網站那組 `kimne78kx3ncx6brgo4mv6wki5h1ko` 即可。
- 播放用 token 的 PQ hash 目前有效（實測回得出 token）；usher 404 通常只是頻道沒開台。

## 現實限制（先講清楚）

- **頻道點數**：舊版靠點網頁按鈕；Rust 版必須走 OAuth，等於你要先在 Twitch 開發者後台建一個 app 拿 client_id，這是唯一正路。
- **掉寶**：GQL 結構 Twitch 常改，區塊 3 若掉寶失敗不代表整個專案壞掉，其他功能照用。
