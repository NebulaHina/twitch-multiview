use crate::config;
use crate::twitch::gql::TWITCH_WEB_CLIENT_ID;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};
use tracing::info;

const TWITCH_DEVICE_URL: &str = "https://id.twitch.tv/oauth2/device";
const TWITCH_TOKEN_URL: &str = "https://id.twitch.tv/oauth2/token";
const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";
const TWITCH_HELIX_USERS_URL: &str = "https://api.twitch.tv/helix/users";

/// 加密落盤於 %LOCALAPPDATA%\twitch-multiview-rs\token.bin 的使用者 OAuth 憑證
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredToken {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_at_unix: u64,
    pub user_id: String,
    pub login: String,
    pub display_name: String,
}

/// RFC 8628 Device Code 啟動回應
#[derive(Debug, Clone)]
pub struct DeviceCodeStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub interval: u64,
    pub expires_in: u64,
}

/// 輪詢 /oauth2/token 的狀態結果
#[derive(Debug, Clone)]
pub enum DevicePollStatus {
    Pending,
    SlowDown,
    Expired,
    Denied(String),
    Authorized(StoredToken),
}

pub fn token_file_path() -> PathBuf {
    config::local_data_dir().join("token.bin")
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 到期前 5 分鐘（300 秒）即視為需要 refresh
pub fn needs_refresh(token: &StoredToken) -> bool {
    if token.expires_at_unix == 0 {
        return false;
    }
    now_unix_secs().saturating_add(300) >= token.expires_at_unix
}

/// 使用 Windows DPAPI 加密位元組（僅目前 Windows 使用者可解密，不准明文落盤）
#[cfg(windows)]
pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut data_in = plain.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: data_in.len() as u32,
        pbData: data_in.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptProtectData(
            &in_blob,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| anyhow!("DPAPI CryptProtectData 加密失敗: {e}"))?;

        if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            return Err(anyhow!("DPAPI 加密回傳空緩衝區"));
        }
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let encrypted = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as *mut _));
        Ok(encrypted)
    }
}

/// 使用 Windows DPAPI 解密 token.bin
#[cfg(windows)]
pub fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    let mut data_in = cipher.to_vec();
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: data_in.len() as u32,
        pbData: data_in.as_mut_ptr(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();

    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| anyhow!("DPAPI CryptUnprotectData 解密失敗: {e}"))?;

        if out_blob.pbData.is_null() || out_blob.cbData == 0 {
            return Err(anyhow!("DPAPI 解密回傳空緩衝區"));
        }
        let slice = std::slice::from_raw_parts(out_blob.pbData, out_blob.cbData as usize);
        let plain = slice.to_vec();
        let _ = LocalFree(HLOCAL(out_blob.pbData as *mut _));
        Ok(plain)
    }
}

#[cfg(not(windows))]
pub fn dpapi_protect(_plain: &[u8]) -> Result<Vec<u8>> {
    Err(anyhow!("非 Windows 環境不支援 DPAPI 加密"))
}

#[cfg(not(windows))]
pub fn dpapi_unprotect(_cipher: &[u8]) -> Result<Vec<u8>> {
    Err(anyhow!("非 Windows 環境不支援 DPAPI 解密"))
}

/// 以 DPAPI 加密儲存 token 至 %LOCALAPPDATA%\twitch-multiview-rs\token.bin
pub fn save_token(token: &StoredToken) -> Result<()> {
    let path = token_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("無法建立本機憑證目錄: {}", parent.display()))?;
    }
    let json_bytes = serde_json::to_vec(token).context("序列化 OAuth token 失敗")?;
    let encrypted = dpapi_protect(&json_bytes)?;
    let tmp = path.with_extension("bin.tmp");
    fs::write(&tmp, &encrypted)
        .with_context(|| format!("寫入暫存加密憑證失敗: {}", tmp.display()))?;
    if fs::rename(&tmp, &path).is_err() {
        fs::write(&path, &encrypted)
            .with_context(|| format!("寫入加密憑證失敗: {}", path.display()))?;
        let _ = fs::remove_file(&tmp);
    }
    info!("已透過 DPAPI 加密儲存 OAuth token: {}", path.display());
    Ok(())
}

/// 從 %LOCALAPPDATA%\twitch-multiview-rs\token.bin 解密讀取 token
pub fn load_token() -> Result<Option<StoredToken>> {
    let path = token_file_path();
    if !path.exists() {
        return Ok(None);
    }
    let encrypted = fs::read(&path)
        .with_context(|| format!("讀取加密憑證檔失敗: {}", path.display()))?;
    if encrypted.is_empty() {
        return Ok(None);
    }
    let plain = dpapi_unprotect(&encrypted)?;
    let token: StoredToken =
        serde_json::from_slice(&plain).context("解析解密後的 OAuth token JSON 失敗")?;
    info!("已從 DPAPI 解密載入 Twitch 登入狀態: {}", token.display_name);
    Ok(Some(token))
}

/// 登出並刪除加密 token.bin
pub fn delete_token() -> Result<()> {
    let path = token_file_path();
    if path.exists() {
        fs::remove_file(&path)
            .with_context(|| format!("刪除憑證檔失敗: {}", path.display()))?;
    }
    info!("已移除本機 OAuth 憑證");
    Ok(())
}

/// 步驟 1：向 Twitch 發起 RFC 8628 Device Code Flow
pub async fn start_device_flow(
    client: &Client,
    client_id: &str,
    scopes: &str,
) -> Result<DeviceCodeStart> {
    let cid = client_id.trim();
    if cid.is_empty() {
        return Err(anyhow!(
            "尚未設定 Twitch Client ID，請先到 dev.twitch.tv 建立應用程式並填入 Client ID"
        ));
    }
    let sc = if scopes.trim().is_empty() {
        config::DEFAULT_OAUTH_SCOPES
    } else {
        scopes.trim()
    };

    let resp = client
        .post(TWITCH_DEVICE_URL)
        .form(&[("client_id", cid), ("scopes", sc)])
        .send()
        .await
        .context("連線 Twitch OAuth Device 端點失敗")?;

    let status = resp.status();
    let text = resp.text().await.context("讀取 Twitch Device 回應失敗")?;
    if !status.is_success() {
        return Err(anyhow!(
            "Twitch Device Code 請求失敗 (HTTP {}): {}",
            status.as_u16(),
            text.chars().take(200).collect::<String>()
        ));
    }

    let val: Value = serde_json::from_str(&text).context("解析 Twitch Device Code JSON 失敗")?;
    let device_code = val
        .get("device_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Twitch 回應缺少 device_code"))?
        .to_string();
    let user_code = val
        .get("user_code")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("Twitch 回應缺少 user_code"))?
        .to_string();
    let verification_uri = val
        .get("verification_uri")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("https://www.twitch.tv/activate")
        .to_string();
    let interval = val.get("interval").and_then(Value::as_u64).unwrap_or(5).max(3);
    let expires_in = val
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(1800);

    Ok(DeviceCodeStart {
        device_code,
        user_code,
        verification_uri,
        interval,
        expires_in,
    })
}

/// 步驟 2：輪詢 Device Code 授權結果（妥善處理 authorization_pending / slow_down / expired_token）
pub async fn poll_device_token(
    client: &Client,
    client_id: &str,
    device_code: &str,
) -> Result<DevicePollStatus> {
    let resp = client
        .post(TWITCH_TOKEN_URL)
        .form(&[
            ("client_id", client_id.trim()),
            ("device_code", device_code),
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:device_code",
            ),
        ])
        .send()
        .await
        .context("輪詢 Twitch OAuth Token 失敗")?;

    let status = resp.status();
    let text = resp.text().await.context("讀取 OAuth Token 回應失敗")?;
    let val: Value = serde_json::from_str(&text).unwrap_or(Value::Null);

    if status.as_u16() == 400 {
        let msg = val
            .get("message")
            .or_else(|| val.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_ascii_lowercase();

        if msg.contains("authorization_pending") {
            return Ok(DevicePollStatus::Pending);
        }
        if msg.contains("slow_down") {
            return Ok(DevicePollStatus::SlowDown);
        }
        if msg.contains("expired_token") || msg.contains("invalid device code") {
            return Ok(DevicePollStatus::Expired);
        }
        return Ok(DevicePollStatus::Denied(if msg.is_empty() {
            text.chars().take(160).collect()
        } else {
            msg
        }));
    }

    if !status.is_success() {
        return Err(anyhow!(
            "OAuth Token 端點回應 HTTP {}: {}",
            status.as_u16(),
            text.chars().take(180).collect::<String>()
        ));
    }

    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("OAuth 回應缺少 access_token"))?
        .to_string();
    let refresh_token = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let expires_in = val.get("expires_in").and_then(Value::as_u64).unwrap_or(14400);
    let expires_at_unix = now_unix_secs().saturating_add(expires_in);

    let (user_id, login, display_name) =
        fetch_user_identity(client, client_id, &access_token).await?;

    let stored = StoredToken {
        access_token,
        refresh_token,
        expires_at_unix,
        user_id,
        login,
        display_name,
    };
    save_token(&stored)?;
    Ok(DevicePollStatus::Authorized(stored))
}

/// 到期前透過 refresh_token 換發新 access_token
pub async fn refresh_access_token(
    client: &Client,
    client_id: &str,
    existing: &StoredToken,
) -> Result<StoredToken> {
    if existing.refresh_token.trim().is_empty() {
        return Err(anyhow!("沒有 refresh_token，請重新登入 Twitch"));
    }

    let resp = client
        .post(TWITCH_TOKEN_URL)
        .form(&[
            ("client_id", client_id.trim()),
            ("grant_type", "refresh_token"),
            ("refresh_token", existing.refresh_token.as_str()),
        ])
        .send()
        .await
        .context("連線 Twitch 換發 refresh_token 失敗")?;

    let status = resp.status();
    let text = resp.text().await.context("讀取 refresh_token 回應失敗")?;
    if !status.is_success() {
        return Err(anyhow!(
            "換發 OAuth token 失敗 (HTTP {})，請重新登入：{}",
            status.as_u16(),
            text.chars().take(160).collect::<String>()
        ));
    }

    let val: Value = serde_json::from_str(&text).context("解析 refresh_token JSON 失敗")?;
    let access_token = val
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| anyhow!("refresh 回應缺少 access_token"))?
        .to_string();
    let refresh_token = val
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&existing.refresh_token)
        .to_string();
    let expires_in = val.get("expires_in").and_then(Value::as_u64).unwrap_or(14400);

    let updated = StoredToken {
        access_token,
        refresh_token,
        expires_at_unix: now_unix_secs().saturating_add(expires_in),
        user_id: existing.user_id.clone(),
        login: existing.login.clone(),
        display_name: existing.display_name.clone(),
    };
    save_token(&updated)?;
    info!("已自動更新 Twitch OAuth access_token");
    Ok(updated)
}

/// 取得已授權使用者的 id / login / display_name（優先 Helix /users，失敗則降級 GQL currentUser）
async fn fetch_user_identity(
    client: &Client,
    client_id: &str,
    access_token: &str,
) -> Result<(String, String, String)> {
    if let Ok(resp) = client
        .get(TWITCH_HELIX_USERS_URL)
        .header("Client-Id", client_id.trim())
        .header("Authorization", format!("Bearer {access_token}"))
        .send()
        .await
    {
        if resp.status().is_success() {
            if let Ok(val) = resp.json::<Value>().await {
                if let Some(u) = val
                    .get("data")
                    .and_then(Value::as_array)
                    .and_then(|arr| arr.first())
                {
                    let id = u.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let login = u
                        .get("login")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let display = u
                        .get("display_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(&login)
                        .to_string();
                    if !login.is_empty() {
                        return Ok((id, login, display));
                    }
                }
            }
        }
    }

    // 備援：透過 GQL currentUser 取得基本帳號資訊
    let body = serde_json::to_string(&json!({
        "query": "query{ currentUser { id login displayName } }"
    }))
    .context("序列化 currentUser 查詢失敗")?;

    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Authorization", format!("OAuth {access_token}"))
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(body)
        .send()
        .await
        .context("查詢 Twitch 使用者資訊失敗")?;

    let val: Value = resp.json().await.context("解析 currentUser JSON 失敗")?;
    let u = val
        .get("data")
        .and_then(|d| d.get("currentUser"))
        .ok_or_else(|| anyhow!("無法取得已授權的 Twitch 使用者資料"))?;

    let id = u.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let login = u
        .get("login")
        .and_then(Value::as_str)
        .unwrap_or("twitch_user")
        .to_string();
    let display = u
        .get("displayName")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or(&login)
        .to_string();

    Ok((id, login, display))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_encrypts_and_decrypts() {
        let sample = br#"{"access_token":"secret_abc","refresh_token":"ref_xyz"}"#;
        let cipher = dpapi_protect(sample).expect("dpapi_protect should succeed");
        assert_ne!(cipher.as_slice(), sample);
        let plain = dpapi_unprotect(&cipher).expect("dpapi_unprotect should succeed");
        assert_eq!(plain.as_slice(), sample);
    }
}
