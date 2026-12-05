# 掛台神器 · Twitch / YouTube 多視窗

本機執行的 Twitch / YouTube 多視窗掛台工具：一個 node 服務（零 npm 依賴）加上一個 Chromium 面板。
適合一次掛很多台、順手收掉紅利與掉寶的那種用法。

## 功能

- **多視窗 / 單視窗**：2×2、3×3 格線，或一台一視窗（onewin）模式；可切換、翻頁、單台切台。
- **自動領紅利**：輪詢各台的頻道點數按鈕並自動點擊（靠頁面自己算的 integrity token，不偽造請求）。
- **掉寶（Drops）追蹤**：面板顯示各台掉寶進度。
- **開台通知**：輪詢頻道上線狀態，可發 Windows 桌面通知與 Discord 卡片（標題＝直播標題、內文＝實況主名字）。
- **YouTube 也能掛**：Google 登入狀態顯示、離線快取、影片變更通知。
- **中／日介面**：UI 與通知都可切換。
- **廣告處理**（選用）：外掛 TTV LOL PRO 走代理剝廣告；另有「跳廣告」備援鈕（廣告卡 7 秒或畫面凍結 25 秒就重載該台，同台 45 秒冷卻、20 分鐘最多 4 次）。
- **RAID 回原台、音量鎖定、播放器釘尺寸、聊天室自動領紅利**：都在自製擴充 `ext/tw-frames` 裡。

## 需求

- **Windows 10 / 11**（通知用 PowerShell、進程掃描用 Win32_Process；其他平台沒測過）
- **Node.js 18+**（用到全域 `fetch`）
- 一個 **Chromium 系瀏覽器**：Thorium / Chrome / Edge / Brave 都可以（需要支援 `--app` 與 `--user-data-dir`）

## 快速開始

```bash
git clone https://github.com/<your-name>/twitch-multiview.git
cd twitch-multiview
copy notify.example.json notify.json   # 想收 Discord 通知就把 webhook 填進去，不填也能跑
node server.js
```

然後開 <http://127.0.0.1:8799/>，在面板裡登入 Twitch（要掛 YouTube 就再登入 Google），
登入狀態會留在專案目錄的 `profile\\`，下次不用重登。

不想留一個終端機視窗的話，雙擊 `start.bat`（背景起服務 + 開面板），或用 `run-hidden.vbs`。

### 指定瀏覽器

服務啟動時會依序找 Thorium → Chrome → Edge → Brave。要指定就用環境變數或 `config.json`：

```bash
set TW_BROWSER=C:\Program Files\Google\Chrome\Application\chrome.exe
node server.js
```

```json
{ "browser": "C:/Program Files/Google/Chrome/Application/chrome.exe" }
```

## 設定檔

| 檔案 | 作用 | 进 repo？ |
|---|---|---|
| `notify.json` | 通知設定（`toast` 桌面通知、`discord` webhook URL） | 否（有 webhook 憑證） |
| `channels.json` | 你掛的頻道清單 | 否 |
| `state.json` | 目前版面 / 分頁狀態 | 否 |
| `lang.json` | 介面語言（`zh` / `ja`） | 否 |
| `config.json` | 瀏覽器路徑等本機設定 | 否 |
| `profile\\`、`profile-onewin2\\` | 瀏覽器 profile（登入 cookie 在這裡） | 否 |

## 目錄

| 路徑 | 作用 |
|---|---|
| `server.js` | 服務本體（預設 port 8799）：頻道、開窗、掉寶、通知、YouTube |
| `panel.html` / `multiview.html` / `onewin.html` | 面板、多視窗頁、單視窗頁 |
| `i18n.js` / `lang.json` | 介面字串 |
| `ext/tw-frames/` | 自製擴充：RAID 回台、音量鎖定、播放器釘尺寸、自動領紅利、廣告偵測 |
| `ext/ttv-lol-pro/` | **不隨 repo 提供**，見下節 |
| `run-hidden.vbs` / `start.bat` / `toast.ps1` | 無視窗啟動、啟動腳本、桌面通知 |
| `tools/` | 小工具：重啟服務、重開視窗、CDP 狀態查詢、HLS 探測 |

## 去廣告（選用）

主力是 [TTV LOL PRO](https://github.com/younesaassila/ttv-lol-pro)（GPL-3.0）——它把播放清單
經 `api.ttv.lol` 代理改寫、剝掉廣告。**觀看流量會經過第三方伺服器**，自己要清楚這個代價。

本 repo 不 vendoring 它。要用的話：從 release 下載 Chromium 解包版，放進 `ext/ttv-lol-pro/`，
重開播放視窗即可（`server.js` 只會載入存在的那幾個擴充目錄）。想關掉就整個目錄刪掉。

## 已知限制

- 只在 Windows 上驗證過。
- 服務預設綁 `127.0.0.1`；`--remote-debugging-port` 用的 9222 / 9335 也是本機。
- 面板是 `--app` 模式的瀏覽器視窗，不是 Electron；沒有系統匣圖示。

## 為什麼啟動入口是 `.vbs`

自己編的 `.exe` 直接 spawn 瀏覽器時，Chromium 沙盒起不來（約 90 ms 內以 `0x80000003` 退出），
唯一解法是 `--no-sandbox`，但那會多一條警告條。改成由 Explorer 直接啟動 `wscript.exe` 就正常，
所以入口是 `run-hidden.vbs` / `start.bat`。

## 授權

MIT，見 [LICENSE](LICENSE)。`ext/tw-frames` 為本專案自製；TTV LOL PRO 為第三方 GPL-3.0 專案，不使用則無關。
