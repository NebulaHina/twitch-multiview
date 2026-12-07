use crate::twitch::gql::TWITCH_WEB_CLIENT_ID;
use anyhow::{anyhow, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};
use tracing::{info, warn};

const TWITCH_GQL_URL: &str = "https://gql.twitch.tv/gql";

/// 進行中的掉寶活動摘要
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DropCampaignSummary {
    pub id: String,
    pub name: String,
    pub claimable_instance_ids: Vec<String>,
}

/// 掉寶庫存查詢結果（查詢不到結構時回傳明確提示而不 panic）
#[derive(Debug, Clone)]
pub struct DropsInventoryReport {
    pub campaigns: Vec<DropCampaignSummary>,
    pub message: String,
}

/// 查詢目前登入帳號進行中的掉寶庫存
pub async fn query_drops_inventory(
    client: &Client,
    access_token: &str,
) -> Result<DropsInventoryReport> {
    // 先送包含可領取 dropInstanceID 的詳細查詢；若 schema 變動則退回基本欄位查詢
    let detailed_query = "query{ currentUser{ inventory{ dropCampaignsInProgress{ id name timeBasedDrops{ self{ dropInstanceID isClaimed } } } } } }";
    let basic_query = "query{ currentUser{ inventory{ dropCampaignsInProgress{ id name } } } }";

    let mut val = run_drops_gql(client, access_token, detailed_query).await;
    if val
        .as_ref()
        .ok()
        .and_then(|v| v.get("errors"))
        .is_some()
        || val.is_err()
    {
        warn!("掉寶詳細查詢失敗或 schema 異動，改用基本結構查詢");
        val = run_drops_gql(client, access_token, basic_query).await;
    }

    let root = match val {
        Ok(v) => v,
        Err(e) => {
            warn!("掉寶查詢無法連線或回應異常: {e:#}");
            return Ok(DropsInventoryReport {
                campaigns: Vec::new(),
                message: format!("已登入，但無法取得掉寶資訊：{e}"),
            });
        }
    };

    let Some(list) = root
        .get("data")
        .and_then(|d| d.get("currentUser"))
        .and_then(|u| u.get("inventory"))
        .and_then(|inv| inv.get("dropCampaignsInProgress"))
        .and_then(Value::as_array)
    else {
        return Ok(DropsInventoryReport {
            campaigns: Vec::new(),
            message: "已登入但沒有進行中的掉寶".to_string(),
        });
    };

    let mut campaigns = Vec::new();
    for item in list {
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let name = item
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("(未命名掉寶活動)")
            .to_string();
        let mut claimable = Vec::new();
        if let Some(drops) = item.get("timeBasedDrops").and_then(Value::as_array) {
            for d in drops {
                let s = d.get("self");
                let claimed = s
                    .and_then(|x| x.get("isClaimed"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if !claimed {
                    if let Some(inst_id) = s
                        .and_then(|x| x.get("dropInstanceID"))
                        .and_then(Value::as_str)
                        .filter(|v| !v.is_empty())
                    {
                        claimable.push(inst_id.to_string());
                    }
                }
            }
        }
        campaigns.push(DropCampaignSummary {
            id,
            name,
            claimable_instance_ids: claimable,
        });
    }

    let message = if campaigns.is_empty() {
        "已登入但沒有進行中的掉寶".to_string()
    } else {
        let claimable_cnt: usize = campaigns
            .iter()
            .map(|c| c.claimable_instance_ids.len())
            .sum();
        format!(
            "進行中掉寶 {} 個（可領取 {} 項）",
            campaigns.len(),
            claimable_cnt
        )
    };

    Ok(DropsInventoryReport { campaigns, message })
}

/// 呼叫 DropsPage_ClaimDropRewards mutation 領取單一掉寶獎勵
pub async fn claim_drop_reward(
    client: &Client,
    access_token: &str,
    drop_instance_id: &str,
) -> Result<String> {
    let body = serde_json::to_string(&json!({
        "operationName": "DropsPage_ClaimDropRewards",
        "query": "mutation DropsPage_ClaimDropRewards($input: ClaimDropRewardsInput!){ claimDropRewards(input: $input){ status isUserAccountConnected } }",
        "variables": {
            "input": {
                "dropInstanceID": drop_instance_id
            }
        }
    }))
    .context("序列化掉寶領取請求失敗")?;

    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Authorization", format!("OAuth {access_token}"))
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(body)
        .send()
        .await
        .context("送出掉寶領取請求失敗")?;

    let status = resp.status();
    let text = resp.text().await.context("讀取掉寶領取回應失敗")?;
    if !status.is_success() {
        return Err(anyhow!(
            "領取掉寶失敗 (HTTP {}): {}",
            status.as_u16(),
            text.chars().take(160).collect::<String>()
        ));
    }

    let val: Value = serde_json::from_str(&text).context("解析掉寶領取 JSON 失敗")?;
    if let Some(errs) = val.get("errors").and_then(Value::as_array) {
        let joined = errs
            .iter()
            .filter_map(|e| e.get("message").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("; ");
        if !joined.is_empty() {
            return Err(anyhow!("掉寶領取失敗: {joined}"));
        }
    }

    let claim_status = val
        .get("data")
        .and_then(|d| d.get("claimDropRewards"))
        .and_then(|r| r.get("status"))
        .and_then(Value::as_str)
        .unwrap_or("CLAIMED")
        .to_string();

    info!("掉寶領取結果: id={drop_instance_id} status={claim_status}");
    Ok(claim_status)
}

async fn run_drops_gql(client: &Client, access_token: &str, query: &str) -> Result<Value> {
    let body = serde_json::to_string(&json!({ "query": query }))
        .context("序列化掉寶 GQL 失敗")?;
    let resp = client
        .post(TWITCH_GQL_URL)
        .header("Client-Id", TWITCH_WEB_CLIENT_ID)
        .header("Authorization", format!("OAuth {access_token}"))
        .header("Content-Type", "text/plain; charset=UTF-8")
        .body(body)
        .send()
        .await
        .context("連線 Twitch 掉寶 GQL 失敗")?;

    if !resp.status().is_success() {
        return Err(anyhow!("掉寶 GQL 回應 HTTP {}", resp.status().as_u16()));
    }
    resp.json::<Value>().await.context("解析掉寶 GQL JSON 失敗")
}
