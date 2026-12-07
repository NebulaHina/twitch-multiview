# twitch-multiview-rs

Twitch 多視窗掛台器，**Rust 重寫版**（舊的 Node + Chromium 版留在分支 `v1-node-web`）。

單一 exe、不內嵌 Chromium／WebView2，直播畫面交給外部的 **mpv**，記憶體佔用從 1.2 GB 降到約 190 MB。

## 功能

- 多頻道同時掛台（Twitch ＋ YouTube），可選擇嵌入同一視窗、單一視窗、直立或並排
- 虛擬螢幕／實際播放分離，聊天走 IRC WebSocket（匿名可讀）
- 開台通知（Windows 通知 ＋ Discord webhook）
- 頻道點數／掉寶的 GQL 介面（見下方限制）
- 中日英三語介面

## 需求

- Windows 10 1809+ / Windows 11 x64
- [mpv](https://mpv.io/)（建議用 [shinchiro 的 Windows build](https://github.com/shinchiro/mpv-winbuild-cmake/releases)），在設定裡填 `mpv.exe` 路徑
- 選用：OBS 虛擬攝影機不需要；只是掛台不用其他東西

## 使用

1. 下載 Release 的 `twitch-multiview-rs.exe`，放到任意資料夾
2. 第一次啟動到「設定」把 mpv 路徑填好（例如 `C:\Tools\mpv\mpv.exe`）
3. 貼頻道網址、按「加入」

設定檔：`%APPDATA%\twitch-multiview-rs\config.json`
登入憑證（選用）：`%LOCALAPPDATA%\twitch-multiview-rs\token.bin`（DPAPI 加密，只有本機使用者能解）

## 從原始碼建置

```
cargo build --release
```

需要 Rust 1.80+ 與 MSVC toolchain。

## 已知限制

- **頻道點數與掉寶領取目前不可用**：Twitch GQL 只接受第一方網頁 client（`kimne78kx3ncx6brgo4mv6wki5h1ko`）發出的 token；自建 app 的 token 帶這個 client id 會被 401，帶自己的 client id 只回空資料。要能領只能改用網頁版 token 或回到內嵌網頁點按鈕。
- 嵌入模式靠外部 mpv 視窗定位，不是真的把畫面畫進 egui 裡；移動視窗時偶爾會有 1–2 幀延遲。
- 只測試過 Windows 11。

## 授權

MIT，見 [LICENSE](LICENSE)。