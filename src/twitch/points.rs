use crate::twitch::gql::TWITCH_WEB_CLIENT_ID;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};
use tracing::info;

const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";

/// 單一頻道的頻道點數餘額與可領取紅利狀態
#[derive(Debug, Clone)]
pub struct ChannelPointsInfo {
    pub login: String,
    pub channel_id: String,
    pub balance: i64,
    pub available_claim_id: Option<String>,
}

/// 單一頻道執行領取後的回報結果
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ClaimOutcome {
    pub login: String,
    pub claimed: bool,
    pub balance: Option<i64>,
    pub delta: Option<i64>,
    pub message: String,
}

/// 查詢指定頻道的頻道點數餘額與可領紅利（優先送完整 query；400 時降級使用設定檔中的 persistedQuery hash）
pub async fn query_channel_points(
    client: &Client,
    access_token: &str,
    login: &str,
    fallback_pq_hash: Option<&str>,
) -> Result<ChannelPointsInfo> {
    let login_lc = login.trim().to_ascii_lowercase();
    let full_body = serde_json::to_string(&json!({
        "query": "query($login:String!){ user(login:$login){ id channel{ self{ communityPoints{ balance availableClaim{ id } } } } } }",
        "variables": { "login": login_lc }
    }))
    .context("序列化點數查詢失敗")?;

    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Authorization", format!("OAuth {access_token}"))
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(full_body)
        .send()
        .await
        .with_context(|| format!("連線 Twitch 查詢 {login_lc} 點數失敗"))?;

    let status = resp.status();
    let text = resp.text().await.context("讀取點數查詢回應失敗")?;

    // 若 Twitch 回 400 且設定檔有提供 persistedQuery hash，改走 persistedQuery 降級
    let val: Value = if status.as_u16() == 400 {
        if let Some(hash) = fallback_pq_hash.map(str::trim).filter(|s| !s.is_empty()) {
            let pq_body = serde_json::to_string(&json!({
                "operationName": "ChannelPointsContext",
                "variables": { "channelLogin": login_lc },
                "extensions": {
                    "persistedQuery": {
                        "version": 1,
                        "sha256Hash": hash
                    }
                }
            }))
            .context("序列化 persistedQuery 點數查詢失敗")?;

            let pq_resp = client
                .post(TWITCH_GQL_URL)
                .header("Client-Id", TWITCH_WEB_CLIENT_ID)
                .header("Authorization", format!("OAuth {access_token}"))
                .header("Content-Type", "text/plain; charset=UTF-8")
                .body(pq_body)
                .send()
                .await
                .with_context(|| format!("persistedQuery 查詢 {login_lc} 點數失敗"))?;

            if !pq_resp.status().is_success() {
                return Err(anyhow!(
                    "點數查詢 persistedQuery 回應 HTTP {}",
                    pq_resp.status().as_u16()
                ));
            }
            pq_resp.json().await.context("解析 persistedQuery JSON 失敗")?
        } else {
            return Err(anyhow!(
                "點數查詢回傳 HTTP 400（可在設定填入 points_pq_hash 備援）：{}",
                text.chars().take(160).collect::<String>()
            ));
        }
    } else if !status.is_success() {
        return Err(anyhow!(
            "點數查詢回應 HTTP {}: {}",
            status.as_u16(),
            text.chars().take(160).collect::<String>()
        ));
    } else {
        serde_json::from_str(&text).context("解析點數查詢 JSON 失敗")?
    };

    // 支援完整 query（data.user）與 ChannelPointsContext（data.community）兩種結構
    let user_obj = val
        .get("data")
        .and_then(|d| d.get("user").or_else(|| d.get("community")))
        .filter(|v| !v.is_null())
        .ok_or_else(|| anyhow!("找不到頻道 {login_lc} 的使用者資料"))?;

    let channel_id = user_obj
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();

    let cp = user_obj
        .get("channel")
        .and_then(|c| c.get("self"))
        .and_then(|s| s.get("communityPoints"))
        .filter(|v| !v.is_null())
        .ok_or_else(|| anyhow!("頻道 {login_lc} 未回傳 communityPoints（請確認 OAuth 權限或該頻道是否開啟點數）"))?;

    let balance = cp.get("balance").and_then(Value::as_i64).unwrap_or(0);
    let available_claim_id = cp
        .get("availableClaim")
        .and_then(|ac| ac.get("id"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from);

    Ok(ChannelPointsInfo {
        login: login_lc,
        channel_id,
        balance,
        available_claim_id,
    })
}

/// 呼叫官方 GQL ClaimCommunityPoints mutation 領取可領紅利寶箱
pub async fn claim_community_points(
    client: &Client,
    access_token: &str,
    login: &str,
    channel_id: &str,
    claim_id: &str,
    before_balance: i64,
) -> Result<ClaimOutcome> {
    let body = serde_json::to_string(&json!({
        "query": "mutation($input:ClaimCommunityPointsInput!){ claimCommunityPoints(input:$input){ claim{ id } currentPoints error{ code } } }",
        "variables": {
            "input": {
                "channelID": channel_id,
                "claimID": claim_id
            }
        }
    }))
    .context("序列化領取點數請求失敗")?;

    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Authorization", format!("OAuth {access_token}"))
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(body)
        .send()
        .await
        .with_context(|| format!("送出 {login} 點數領取請求失敗"))?;

    let status = resp.status();
    let text = resp.text().await.context("讀取領取點數回應失敗")?;
    if !status.is_success() {
        return Err(anyhow!(
            "領取點數 HTTP {}: {}",
            status.as_u16(),
            text.chars().take(160).collect::<String>()
        ));
    }

    let val: Value = serde_json::from_str(&text).context("解析領取點數 JSON 失敗")?;

    if let Some(errs) = val.get("errors").and_then(Value::as_array) {
        let joined = errs
            .iter()
            .filter_map(|e| e.get("message").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            return Ok(ClaimOutcome {
                login: login.to_string(),
                claimed: false,
                balance: Some(before_balance),
                delta: None,
                message: format!("GQL 拒絕: {joined}"),
            });
        }
    }

    let payload = val
        .get("data")
        .and_then(|d| d.get("claimCommunityPoints"))
        .ok_or_else(|| anyhow!("回應缺少 claimCommunityPoints"))?;

    if let Some(code) = payload
        .get("error")
        .and_then(|e| e.get("code"))
        .and_then(Value::as_str)
    {
        let reason = match code {
            "NOT_ELIGIBLE" => "不符合領取資格 (NOT_ELIGIBLE)",
            "ALREADY_CLAIMED" => "此紅利已領取過 (ALREADY_CLAIMED)",
            "NOT_FOUND" => "找不到對應紅利 (NOT_FOUND)",
            other => other,
        };
        return Ok(ClaimOutcome {
            login: login.to_string(),
            claimed: false,
            balance: Some(before_balance),
            delta: None,
            message: reason.to_string(),
        });
    }

    let new_balance = payload.get("currentPoints").and_then(Value::as_i64);
    let delta = new_balance.map(|nb| nb - before_balance);
    info!(
        "已領取頻道點數: login={login} claim_id={claim_id} before={before_balance} after={:?}",
        new_balance
    );
    Ok(ClaimOutcome {
        login: login.to_string(),
        claimed: true,
        balance: new_balance,
        delta,
        message: match delta {
            Some(d) if d > 0 => format!("+{d} 點"),
            _ => "領取成功".to_string(),
        },
    })
}

/// 對全部指定的線上頻道依序查詢並領取可用紅利，逐頻道回報結果
pub async fn claim_all_channels(
    client: &Client,
    access_token: &str,
    logins: &[String],
    fallback_pq_hash: Option<&str>,
) -> Vec<ClaimOutcome> {
    let mut results = Vec::with_capacity(logins.len());
    for login in logins {
        match query_channel_points(client, access_token, login, fallback_pq_hash).await {
            Ok(info) => {
                if let Some(claim_id) = info.available_claim_id {
                    match claim_community_points(
                        client,
                        access_token,
                        &info.login,
                        &info.channel_id,
                        &claim_id,
                        info.balance,
                    )
                    .await
                    {
                        Ok(outcome) => results.push(outcome),
                        Err(e) => results.push(ClaimOutcome {
                            login: info.login,
                            claimed: false,
                            balance: Some(info.balance),
                            delta: None,
                            message: format!("{e}"),
                        }),
                    }
                } else {
                    results.push(ClaimOutcome {
                        login: info.login,
                        claimed: false,
                        balance: Some(info.balance),
                        delta: Some(0),
                        message: format!("餘額 {}（目前無可領紅利）", info.balance),
                    });
                }
            }
            Err(e) => {
                results.push(ClaimOutcome {
                    login: login.clone(),
                    claimed: false,
                    balance: None,
                    delta: None,
                    message: format!("{e}"),
                });
            }
        }
    }
    results
}
